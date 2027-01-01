use anyhow::{Context, Result};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::oneshot;

use crate::daemon::{DaemonEvent, EventBus};
use crate::features::plugin_store::release_integrity::IndexedHostRelease;
use crate::installer::stand_in::current_executable;
use crate::plugins::SharedPluginManager;

use super::super::FoundUpdate;
use super::InstallKind;
use super::{download, unix};
use qol_host_fixes::policy::managed::{CarrierError, DpkgOwnership};

mod installation;
mod package;

pub(super) use unix::install_cli;

pub(super) const CLI_ASSET: &str = "qol-linux-x86_64";
const WORK_FOLDER_PREFIX: &str = "tray-update-";

pub(super) fn recover_interrupted_update() {}

pub(super) fn detect_install_kind() -> InstallKind {
    let executable = current_executable()
        .and_then(|path| std::fs::canonicalize(&path).or(Ok(path)))
        .ok();
    let executable = executable
        .as_deref()
        .and_then(|path| path.to_str())
        .unwrap_or_default();
    let home = crate::paths::user_home_dir()
        .ok()
        .and_then(|path| path.to_str().map(String::from));
    InstallKind::for_path(executable, home.as_deref(), false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateFile {
    Archive,
    Package,
}

impl UpdateFile {
    fn asset_name(self) -> String {
        let extension = match self {
            Self::Archive => "tar.gz",
            Self::Package => "deb",
        };
        format!("qol-tray-linux-{}.{extension}", std::env::consts::ARCH)
    }
}

pub(super) fn can_install(release: &IndexedHostRelease) -> bool {
    installable(release, installed_update_file(InstallKind::detect()))
}

fn installable(release: &IndexedHostRelease, file: Result<UpdateFile>) -> bool {
    match file {
        Ok(file) => release.asset(&file.asset_name()).is_ok(),
        Err(error) => {
            log::warn!("Could not tell which update file this install takes: {error:#}");
            true
        }
    }
}

fn installed_update_file(kind: InstallKind) -> Result<UpdateFile> {
    if kind != InstallKind::SystemWide {
        return Ok(UpdateFile::Archive);
    }
    let current = current_executable().context("current executable")?;
    update_file(qol_host_fixes::policy::managed::dpkg_ownership(
        &current.to_string_lossy(),
        qol_conventions::artifact::TRAY_PACKAGE_NAME,
    ))
}

fn update_file(ownership: Result<DpkgOwnership, CarrierError>) -> Result<UpdateFile> {
    match ownership {
        Ok(DpkgOwnership::PackageOwnsPath) => Ok(UpdateFile::Package),
        Ok(DpkgOwnership::PathNotPackageOwned | DpkgOwnership::NoDpkg) => Ok(UpdateFile::Archive),
        Err(error) => Err(anyhow::anyhow!(
            "cannot determine the qol-tray install ownership: {error}"
        )),
    }
}

pub(super) async fn download_and_install(
    events: Arc<EventBus>,
    _plugin_manager: SharedPluginManager,
    update: Option<FoundUpdate>,
) -> Result<()> {
    let install_kind = InstallKind::detect();
    log::info!("Install kind: {install_kind:?}");
    let dev_url = download::dev_update_url();
    let dev_override = dev_url.is_some();

    if !dev_override && install_kind == InstallKind::Development {
        anyhow::bail!("Self-update is disabled in development builds")
    }
    let file = if dev_override {
        UpdateFile::Archive
    } else {
        tokio::task::spawn_blocking(move || installed_update_file(install_kind))
            .await
            .context("Install ownership check failed")??
    };

    let work_dir = work_folder(&qol_config::cache_dir().context("no cache folder")?)?;
    let dest = work_dir.path().join(match file {
        UpdateFile::Archive => "update.tar.gz",
        UpdateFile::Package => "update.deb",
    });
    let update = if dev_override {
        None
    } else {
        Some(download::resolve_update(update)?)
    };
    let expected_version = update.as_ref().map(|update| update.version().to_owned());
    let digest = download::download_update_asset(
        update.as_ref(),
        dev_url,
        &file.asset_name(),
        &dest,
        &events,
    )
    .await?;

    let installed = current_executable()?;
    let target = installed.clone();
    match file {
        UpdateFile::Archive => tokio::task::spawn_blocking(move || {
            let binary = unix::extract_tar_gz_entry(&dest, "qol-tray", false)?;
            installation::install(&binary, &target, expected_version.as_deref())
        })
        .await
        .context("Update installation task failed")??,
        UpdateFile::Package => {
            let digest = digest.context("the package has no verified digest")?;
            let version = expected_version.context("the package has no known version")?;
            on_a_thread_quit_leaves_behind(move || {
                package::install(&dest, &digest, &target, &version)
            })
            .await??
        }
    }

    drop(work_dir);
    events.send(DaemonEvent::UpdateComplete);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    log::info!("Update installed, restarting...");
    let error = crate::relaunch::restart_into(&installed, std::future::ready(Ok(()))).await;
    anyhow::bail!("exec restart failed: {error}")
}

fn work_folder(cache: &Path) -> Result<tempfile::TempDir> {
    std::fs::create_dir_all(cache).context("the cache folder could not be created")?;
    remove_abandoned_work_folders(cache);
    tempfile::Builder::new()
        .prefix(WORK_FOLDER_PREFIX)
        .tempdir_in(cache)
        .context("the update has no folder to work in")
}

fn remove_abandoned_work_folders(cache: &Path) {
    let entries = std::fs::read_dir(cache).into_iter().flatten().flatten();
    for entry in entries {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(WORK_FOLDER_PREFIX) {
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(entry.path()) {
            log::warn!("[self-update] could not remove {name:?}: {error}");
        }
    }
}

async fn on_a_thread_quit_leaves_behind<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T> {
    let (done, finished) = oneshot::channel();
    std::thread::Builder::new()
        .name("qol-package-update".into())
        .spawn(move || {
            let _ = done.send(work());
        })
        .context("the package update could not start")?;
    finished.await.context("the package update stopped")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    const PATIENCE: Duration = Duration::from_secs(10);

    #[test]
    fn a_debian_install_takes_the_package_and_every_other_the_archive() {
        let cases = [
            (Ok(DpkgOwnership::PackageOwnsPath), Some("deb")),
            (Ok(DpkgOwnership::PathNotPackageOwned), Some("tar.gz")),
            (Ok(DpkgOwnership::NoDpkg), Some("tar.gz")),
            (
                Err(CarrierError::PackageQueryFailed {
                    detail: "injected".to_string(),
                }),
                None,
            ),
        ];
        for (ownership, extension) in cases {
            let case = format!("{ownership:?}");
            let name = update_file(ownership).ok().map(UpdateFile::asset_name);
            let expected = extension
                .map(|extension| format!("qol-tray-linux-{}.{extension}", std::env::consts::ARCH));
            assert_eq!(name, expected, "{case}");
        }
        for kind in [InstallKind::UserLocal, InstallKind::Development] {
            assert_eq!(installed_update_file(kind).unwrap(), UpdateFile::Archive);
        }
    }

    #[test]
    fn an_update_is_unpacked_in_the_cache_folder_and_leaves_nothing_there() {
        let home = tempfile::tempdir().unwrap();
        let cache = home.path().join("new/qol-tray");
        let folder = work_folder(&cache).unwrap();
        assert_eq!(folder.path().parent(), Some(cache.as_path()));
        drop(folder);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn an_update_removes_what_a_killed_one_left_and_nothing_else() {
        let cache = tempfile::tempdir().unwrap();
        let killed = work_folder(cache.path()).unwrap().keep();
        std::fs::write(killed.join("update.deb"), b"package").unwrap();
        let other = cache.path().join("icons");
        std::fs::create_dir(&other).unwrap();
        let folder = work_folder(cache.path()).unwrap();
        assert!(!killed.exists());
        assert!(other.exists());
        assert!(folder.path().exists());
    }

    #[test]
    fn quitting_does_not_wait_for_a_package_install() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (started, running) = mpsc::channel();
        let (finish, held) = mpsc::channel::<()>();
        runtime.spawn(on_a_thread_quit_leaves_behind(move || {
            started.send(()).unwrap();
            let _ = held.recv();
        }));
        running.recv_timeout(PATIENCE).unwrap();
        let (quit, gone) = mpsc::channel();
        std::thread::spawn(move || {
            drop(runtime);
            quit.send(()).unwrap();
        });
        gone.recv_timeout(PATIENCE).unwrap();
        drop(finish);
    }

    #[test]
    fn an_update_is_offered_only_when_this_install_can_take_it() {
        let archive = UpdateFile::Archive.asset_name();
        let package = UpdateFile::Package.asset_name();
        let archive_only = IndexedHostRelease::test_fixture("3.2.0", &[(&archive, b"a")]);
        let both = IndexedHostRelease::test_fixture("3.2.0", &[(&archive, b"a"), (&package, b"p")]);
        assert!(installable(&archive_only, Ok(UpdateFile::Archive)));
        assert!(!installable(&archive_only, Ok(UpdateFile::Package)));
        assert!(installable(&both, Ok(UpdateFile::Package)));
        assert!(installable(
            &archive_only,
            Err(anyhow::anyhow!("dpkg broke"))
        ));
    }
}
