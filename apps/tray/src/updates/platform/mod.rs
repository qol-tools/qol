use anyhow::Result;
use std::sync::Arc;

use super::FoundUpdate;
use crate::daemon::EventBus;
use crate::features::plugin_store::release_integrity::IndexedHostRelease;
use crate::plugins::SharedPluginManager;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod cli;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod download;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
mod install_kind;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(any(target_os = "windows", test))]
mod windows_install_kind;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
use fallback as active;
#[cfg(target_os = "linux")]
use linux as active;
#[cfg(target_os = "macos")]
use macos as active;
#[cfg(target_os = "windows")]
use windows as active;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) use cli::update_installed_cli;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(super) use fallback::update_installed_cli;
pub(crate) use install_kind::InstallKind;

pub(super) async fn download_and_install(
    events: Arc<EventBus>,
    plugin_manager: SharedPluginManager,
    update: Option<FoundUpdate>,
) -> Result<()> {
    active::download_and_install(events, plugin_manager, update).await
}

pub(super) fn index_os() -> &'static str {
    qol_platform::os::current_name()
}

pub(super) async fn can_install(release: &IndexedHostRelease) -> bool {
    let release = release.clone();
    tokio::task::spawn_blocking(move || active::can_install(&release))
        .await
        .unwrap_or(true)
}

pub(crate) fn detect_install_kind() -> InstallKind {
    active::detect_install_kind()
}

pub fn recover_interrupted_update() {
    active::recover_interrupted_update();
}
