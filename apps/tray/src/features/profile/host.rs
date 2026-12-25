use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use anyhow::Result;

use super::registry;
use super::sync::ProfileHost;
use crate::daemon::{ConfigKind, Daemon};
use crate::plugins::{PluginConfigManager, SharedPluginManager};

pub(crate) struct TrayProfileHost {
    pub(crate) plugins_dir: PathBuf,
    pub(crate) plugin_manager: SharedPluginManager,
    pub(crate) daemon: Daemon,
}

impl ProfileHost for TrayProfileHost {
    fn apply(&self) {
        apply_profile(&self.plugin_manager, &self.daemon);
    }

    fn profile_count(&self) -> usize {
        registry::list_profiles().map_or(0, |names| names.len())
    }

    fn switch(&self, name: &str) -> Result<()> {
        registry::switch_active_profile(&self.daemon, name)?;
        materialize_loaded_plugin_configs(&self.plugin_manager);
        drop(crate::plugins::config::profile_config_write_guard());
        Ok(())
    }

    fn install_missing(&self) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + '_>> {
        Box::pin(async move {
            let lock = match super::core::load_plugins_lock() {
                Ok(lock) => lock,
                Err(error) => {
                    log::error!("Failed to read the profile plugin list: {error:#}");
                    return vec!["the profile plugin list".to_string()];
                }
            };
            let loaded: HashSet<String> = self
                .plugin_manager
                .lock()
                .plugins()
                .map(|plugin| plugin.id.to_string())
                .collect();
            let results =
                super::core::install_missing_plugins(&self.plugins_dir, &lock.plugins, &loaded)
                    .await;
            for result in &results {
                log::info!(
                    "Profile plugin {}: {} ({})",
                    result.id,
                    result.status,
                    result.message
                );
            }
            if results.iter().any(|result| result.status != "skipped") {
                self.load_installed();
            }
            results
                .into_iter()
                .filter(|result| result.status == "failed")
                .map(|result| result.id)
                .collect()
        })
    }
}

impl TrayProfileHost {
    fn load_installed(&self) {
        let materialized = PluginConfigManager::new()
            .and_then(|manager| manager.materialize_installed_runtime_configs());
        if let Err(error) = materialized {
            log::error!("Failed to materialize installed plugin configs: {error:#}");
        }
        if let Err(error) = self.plugin_manager.lock().reload_plugins() {
            log::error!("Failed to reload plugins: {error:#}");
        }
        self.daemon.config.config_changed(ConfigKind::Plugins);
        self.daemon.events.send_plugins_changed();
        tokio::task::spawn_blocking(crate::settings_surface::plugins_changed);
    }
}

pub(crate) fn apply_profile(plugin_manager: &SharedPluginManager, daemon: &Daemon) {
    materialize_loaded_plugin_configs(plugin_manager);
    if let Err(error) = plugin_manager.lock().reload_plugins_if_changed() {
        log::error!("Failed to reload plugins: {error:#}");
    }
    daemon.config.config_changed(ConfigKind::Profile);
    daemon.events.send_plugins_changed();
}

fn materialize_loaded_plugin_configs(plugin_manager: &SharedPluginManager) {
    let plugins = plugin_manager
        .lock()
        .plugins()
        .map(|plugin| (plugin.id.to_string(), plugin.manifest.clone()))
        .collect::<Vec<_>>();
    let manager = match PluginConfigManager::new() {
        Ok(manager) => manager,
        Err(error) => {
            log::error!("Failed to initialize plugin config manager: {error:#}");
            return;
        }
    };
    let mut count = 0;
    for (plugin_id, manifest) in plugins {
        if let Err(error) = manager.materialize_runtime_config_for_manifest(&plugin_id, &manifest) {
            log::error!("Failed to materialize runtime config for {plugin_id}: {error:#}");
            continue;
        }
        count += 1;
    }
    log::info!("Materialized runtime config for {count} loaded plugin(s)");
}
