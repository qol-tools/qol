use anyhow::{Context, Result};
use std::sync::Arc;

use crate::daemon::{DaemonEvent, EventBus};
use crate::features::plugin_store::release_integrity::IndexedHostRelease;
use crate::plugins::SharedPluginManager;

use super::super::FoundUpdate;
use super::InstallKind;
use super::{download, unix};
use qol_host_fixes::policy::managed::{CarrierError, DpkgOwnership};

mod installation;
mod package;

pub(super) fn recover_interrupted_update() {}

pub(super) fn detect_install_kind() -> InstallKind {
    let executable = std::env::current_exe()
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
    let current = std::env::current_exe().context("current executable")?;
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

    let work_dir = tempfile::Builder::new()
        .prefix("qol-tray-update-")
        .tempdir()?;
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

    let current_exe = std::env::current_exe()?;
    let target = current_exe.clone();
    tokio::task::spawn_blocking(move || match file {
        UpdateFile::Archive => {
            let binary = unix::extract_tar_gz_entry(&dest, "qol-tray", false)?;
            installation::install(&binary, &target, expected_version.as_deref())
        }
        UpdateFile::Package => {
            let digest = digest.context("the package has no verified digest")?;
            package::install(&dest, &digest, &target, expected_version.as_deref())
        }
    })
    .await
    .context("Update installation task failed")??;

    events.send(DaemonEvent::UpdateComplete);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    log::info!("Update installed, restarting...");
    let error = crate::relaunch::restart_into(&current_exe, std::future::ready(Ok(()))).await;
    anyhow::bail!("exec restart failed: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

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
