pub(crate) mod github;
mod index;
pub mod installer;
mod platform;
pub(crate) use index::{blob_client, load_every_platform, substitute_version, IndexLocation};
mod release_assets;
pub(crate) mod release_integrity;
pub(crate) mod server;
pub(crate) mod source;
mod user_sources;
mod validation;

use crate::daemon::Daemon;
use crate::features::MenuProvider;
use crate::plugins::{MenuItem as PluginMenuItem, SharedPluginManager};
use crate::settings_surface::CoreTool;
use anyhow::Result;
use std::sync::Arc;

const SETTINGS_MENU_ITEM_ID: &str = "settings";
const PROFILES_MENU_ITEM_ID: &str = "profiles";

pub struct Plugins;

impl Default for Plugins {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugins {
    pub fn new() -> Self {
        Self
    }

    pub async fn start_server(
        plugin_manager: SharedPluginManager,
        daemon: &Daemon,
        shutdown_tx: tokio::sync::broadcast::Sender<()>,
        sync_service: Arc<crate::features::profile::sync::SyncService>,
        #[cfg(feature = "dev")] daemon_health: tokio::sync::watch::Receiver<
            crate::plugins::daemon_health::HealthSnapshot,
        >,
        #[cfg(feature = "dev")] core_log_controls: crate::logging::CoreControlsHandle,
    ) -> Result<u16> {
        log::info!("Starting plugin server with embedded UI");
        let port = server::start_ui_server(
            plugin_manager,
            daemon,
            shutdown_tx,
            sync_service,
            #[cfg(feature = "dev")]
            daemon_health,
            #[cfg(feature = "dev")]
            core_log_controls,
        )
        .await?;
        log::info!("Plugin server started at http://127.0.0.1:{}", port);
        Ok(port)
    }
}

impl MenuProvider for Plugins {
    fn menu_items(&self) -> Vec<PluginMenuItem> {
        menu_items_with(crate::settings_surface::native_available())
    }

    fn handle_event(&self, event_id: &str) -> Result<()> {
        log::info!("Plugins feature received event: {}", event_id);
        if let Some(plugin_id) = settings_event_target(event_id) {
            let _ = crate::settings_surface::request(plugin_id);
        }
        Ok(())
    }
}

fn menu_items_with(native_settings: bool) -> Vec<PluginMenuItem> {
    if !native_settings {
        return Vec::new();
    }
    vec![
        menu_action(PROFILES_MENU_ITEM_ID, "Profiles"),
        menu_action(SETTINGS_MENU_ITEM_ID, "⚙️ Settings"),
    ]
}

fn menu_action(id: &str, label: &str) -> PluginMenuItem {
    PluginMenuItem::Action {
        id: id.to_string(),
        label: label.to_string(),
        action: crate::plugins::ActionType::Run,
        config_key: None,
    }
}

fn settings_event_target(event_id: &str) -> Option<&'static str> {
    match event_id.rsplit_once("::")?.1 {
        SETTINGS_MENU_ITEM_ID => Some(qol_conventions::CORE_PANEL_ID),
        PROFILES_MENU_ITEM_ID => Some(CoreTool::Profiles.wire_id()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_lists_profiles_above_settings_only_with_native_surface() {
        let with_native = menu_items_with(true);
        let ids: Vec<&str> = with_native.iter().map(menu_item_id).collect();
        assert_eq!(ids, [PROFILES_MENU_ITEM_ID, SETTINGS_MENU_ITEM_ID]);

        assert!(menu_items_with(false).is_empty());
    }

    fn menu_item_id(item: &PluginMenuItem) -> &str {
        match item {
            PluginMenuItem::Action { id, .. } => id,
            PluginMenuItem::Checkbox { id, .. } => id,
            PluginMenuItem::Submenu { id, .. } => id,
            PluginMenuItem::Separator => panic!("unexpected separator"),
        }
    }

    #[test]
    fn settings_event_routes_to_the_core_panel() {
        assert_eq!(
            settings_event_target("feature_0::settings"),
            Some(qol_conventions::CORE_PANEL_ID)
        );
        assert_eq!(
            settings_event_target("feature_0::profiles"),
            Some("__core-profiles")
        );
        assert_eq!(settings_event_target("feature_0::plugins"), None);
        assert_eq!(settings_event_target("settings"), None);
        assert_eq!(settings_event_target("__quit__"), None);
    }
}
