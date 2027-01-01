use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use qol_process::BoundedCommandOutput;

use super::active;
use super::download::HostAsset;
use crate::features::plugin_store::release_integrity::{self, IndexedHostAsset};
use crate::updates::workspace_build;

const WORK_FOLDER_PREFIX: &str = "cli-update-";
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_OUTPUT_LIMIT: usize = 65536;

static SETTLED_FOR_THIS_RUN: AtomicBool = AtomicBool::new(false);

pub(crate) async fn update_installed_cli(version: &str) -> Result<bool> {
    if SETTLED_FOR_THIS_RUN.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let installed = installed_cli()?;
    let Some(built) = built_at(&installed) else {
        return Ok(false);
    };
    let Some(release) = release_integrity::host_release_of(super::index_os(), version).await?
    else {
        return Ok(false);
    };
    let Ok(asset) = release.asset(active::CLI_ASSET) else {
        return Ok(false);
    };
    if holds(&asset, &installed).await? {
        SETTLED_FOR_THIS_RUN.store(true, Ordering::Relaxed);
        return Ok(false);
    }
    let released = workspace_build::committed_at(&release.revision)
        .await
        .context("the date of the release is unknown")?;
    if built >= released {
        SETTLED_FOR_THIS_RUN.store(true, Ordering::Relaxed);
        return Ok(false);
    }

    let cache = qol_config::cache_dir().context("no cache folder")?;
    std::fs::create_dir_all(&cache).context("the cache folder could not be created")?;
    let work = tempfile::Builder::new()
        .prefix(WORK_FOLDER_PREFIX)
        .tempdir_in(&cache)
        .context("the update has no folder to work in")?;
    let download = work.path().join(active::CLI_ASSET);
    HostAsset::PluginIndex(asset)
        .download(&download, |_| {})
        .await?;
    SETTLED_FOR_THIS_RUN.store(true, Ordering::Relaxed);
    tokio::task::spawn_blocking(move || active::install_cli(&download, &installed, released))
        .await
        .context("the installation stopped")??;
    Ok(true)
}

pub(super) fn installed_cli() -> Result<PathBuf> {
    let cargo_home = qol_apps::cli_install::cargo_home(
        std::env::var_os("CARGO_HOME").as_deref(),
        &crate::paths::user_home_dir()?,
    );
    Ok(qol_apps::cli_install::installed_cli(&cargo_home))
}

fn built_at(installed: &Path) -> Option<SystemTime> {
    let metadata = std::fs::symlink_metadata(installed).ok()?;
    metadata.is_file().then(|| metadata.modified().ok())?
}

async fn holds(asset: &IndexedHostAsset, installed: &Path) -> Result<bool> {
    let asset = asset.clone();
    let installed = installed.to_path_buf();
    tokio::task::spawn_blocking(move || asset.verify_file(&installed).is_ok())
        .await
        .context("the installed qol could not be checked")
}

pub(super) fn date(binary: &Path, built: SystemTime) -> Result<()> {
    std::fs::File::options()
        .write(true)
        .open(binary)
        .and_then(|file| file.set_modified(built))
        .context("the update could not be dated")
}

pub(super) fn probe(binary: &Path) -> Result<()> {
    let mut command = Command::new(binary);
    command.arg("help");
    qol_process::hide_console_window(&mut command);
    let output = qol_process::run_eager_candidate(command, PROBE_TIMEOUT, PROBE_OUTPUT_LIMIT)
        .context("the new qol could not start")?;
    match output {
        BoundedCommandOutput::Completed(output) if output.status.success() => Ok(()),
        BoundedCommandOutput::Completed(output) => bail!(
            "the new qol failed its check ({}): {}",
            output.status,
            String::from_utf8_lossy(output.stderr.as_bytes()).trim()
        ),
        BoundedCommandOutput::TimedOut { .. } => bail!("the new qol did not answer its check"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_regular_file_is_an_installed_command() {
        let folder = tempfile::tempdir().unwrap();
        let installed = folder.path().join("qol");
        assert_eq!(built_at(&installed), None);
        assert_eq!(built_at(folder.path()), None);

        std::fs::write(&installed, "qol").unwrap();
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        date(&installed, built).unwrap();
        assert_eq!(built_at(&installed), Some(built));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_command_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("built");
        let installed = folder.path().join("qol");
        std::fs::write(&target, "qol").unwrap();
        std::os::unix::fs::symlink(&target, &installed).unwrap();
        assert_eq!(built_at(&installed), None);
    }
}
