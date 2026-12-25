use std::path::Path;

use crate::features::plugin_store::installer::PluginInstaller;

use super::super::super::helpers::reload_plugin_and_notify;
use super::super::super::types::AppState;

pub(super) async fn uninstall_plugin(state: &AppState, id: &str) -> Result<(), String> {
    log::info!("Uninstall requested for plugin: {}", id);
    let unlinked_dev = unlink_dev_plugin_if_linked(id).map_err(|error| {
        log::error!("Failed to unlink dev-linked plugin {}: {}", id, error);
        format!("Failed to unlink dev-linked plugin: {}", error)
    })?;
    remove_plugin(&state.plugins_dir, id, unlinked_dev).await?;
    reload_plugin_and_notify(state, id);
    tokio::task::spawn_blocking(crate::settings_surface::plugins_changed);
    log::info!("Plugin {} uninstalled successfully", id);
    Ok(())
}

async fn remove_plugin(plugins_dir: &Path, id: &str, unlinked_dev: bool) -> Result<(), String> {
    let installer = PluginInstaller::new(plugins_dir.to_path_buf());
    if let Err(error) = installer.uninstall(id).await {
        if can_ignore_uninstall_error(&error.to_string(), unlinked_dev) {
            return Ok(());
        }
        log::error!("Failed to uninstall plugin {}: {}", id, error);
        return Err("Uninstall failed".to_string());
    }
    if let Err(error) = crate::features::profile::core::remove_from_plugins_lock(id) {
        log::error!(
            "Failed to remove {} from the profile plugins lock: {}",
            id,
            error
        );
    }
    Ok(())
}

fn can_ignore_uninstall_error(error: &str, unlinked_dev: bool) -> bool {
    unlinked_dev && error.contains("Plugin not installed")
}

#[cfg(feature = "dev")]
fn unlink_dev_plugin_if_linked(plugin_id: &str) -> Result<bool, String> {
    let config_dir = super::super::super::helpers::shared_config_dir()?;
    match crate::dev::remove_link(plugin_id, &config_dir) {
        Ok(()) => Ok(true),
        Err(error) if error.contains("not dev-linked") => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(not(feature = "dev"))]
fn unlink_dev_plugin_if_linked(_plugin_id: &str) -> Result<bool, String> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::remove_plugin;
    use crate::features::profile::core::{
        ensure_profile_dirs, load_plugins_lock, save_plugins_lock, sync_plugins_lock_from_plugins,
        PluginLockEntry, PluginsLock, CURRENT_PROFILE_VERSION,
    };
    use crate::plugins::{Plugin, PluginUid};

    fn entry(id: &str) -> PluginLockEntry {
        PluginLockEntry {
            uid: PluginUid::new(id),
            id: id.to_string(),
            repo_url: format!("https://example.invalid/{id}.git"),
            version: "1.0.0".to_string(),
            platforms: None,
        }
    }

    #[tokio::test]
    async fn an_uninstall_removes_that_entry_and_keeps_the_ones_missing_here() {
        let _env = crate::test_support::env_lock().lock().await;
        let root = tempfile::TempDir::new().unwrap();
        let _path_root = crate::paths::push_test_path_root(root.path());
        ensure_profile_dirs().unwrap();
        let plugins_dir = crate::paths::plugins_dir().unwrap();
        std::fs::create_dir_all(plugins_dir.join("qol-lights")).unwrap();
        save_plugins_lock(&PluginsLock {
            version: CURRENT_PROFILE_VERSION,
            plugins: vec![
                entry("plugin-lights"),
                entry("qol-elsewhere"),
                entry("qol-lights"),
            ],
        })
        .unwrap();

        remove_plugin(&plugins_dir, "qol-lights", false)
            .await
            .unwrap();
        sync_plugins_lock_from_plugins(std::iter::empty::<&Plugin>()).unwrap();

        assert_eq!(
            load_plugins_lock().unwrap().plugins,
            vec![entry("qol-elsewhere")]
        );
    }

    #[tokio::test]
    async fn only_removing_an_installed_copy_takes_the_entry_off_the_profile_list() {
        let _env = crate::test_support::env_lock().lock().await;
        let cases = [
            ("dev link only", false, true, vec![entry("qol-lights")]),
            ("dev link and installed copy", true, true, vec![]),
            ("installed only", true, false, vec![]),
        ];
        for (name, installed, unlinked_dev, expected) in cases {
            let root = tempfile::TempDir::new().unwrap();
            let _path_root = crate::paths::push_test_path_root(root.path());
            ensure_profile_dirs().unwrap();
            let plugins_dir = crate::paths::plugins_dir().unwrap();
            std::fs::create_dir_all(&plugins_dir).unwrap();
            if installed {
                std::fs::create_dir_all(plugins_dir.join("qol-lights")).unwrap();
            }
            save_plugins_lock(&PluginsLock {
                version: CURRENT_PROFILE_VERSION,
                plugins: vec![entry("qol-lights")],
            })
            .unwrap();

            remove_plugin(&plugins_dir, "qol-lights", unlinked_dev)
                .await
                .unwrap();

            assert_eq!(load_plugins_lock().unwrap().plugins, expected, "{name}");
        }
    }
}
