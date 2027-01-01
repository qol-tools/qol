use anyhow::Result;
use std::sync::Arc;

use crate::daemon::EventBus;
use crate::features::plugin_store::release_integrity::IndexedHostRelease;
use crate::plugins::SharedPluginManager;

use super::super::FoundUpdate;
use super::InstallKind;

pub(super) fn recover_interrupted_update() {}

pub(super) fn can_install(_release: &IndexedHostRelease) -> bool {
    true
}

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

#[allow(clippy::unused_async)]
pub(super) async fn download_and_install(
    _events: Arc<EventBus>,
    _plugin_manager: SharedPluginManager,
    _update: Option<FoundUpdate>,
) -> Result<()> {
    let _ = InstallKind::detect();
    anyhow::bail!("self-update is unavailable on this platform")
}

#[allow(clippy::unused_async)]
pub(crate) async fn update_installed_cli(_version: &str) -> Result<bool> {
    Ok(false)
}
