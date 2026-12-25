use super::storage::{
    canonicalize_plugin_configs, validate_plugin_config_keys, write_core_settings, PluginUidIndex,
};
use super::{ApplyProfileResult, ImportPluginResult, PluginLockEntry, ProfileImportBundle};
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

pub async fn apply_import_bundle(
    plugins_dir: &Path,
    bundle: &ProfileImportBundle,
) -> Result<ApplyProfileResult> {
    if let Some(plugin_configs) = &bundle.plugin_configs {
        validate_plugin_config_keys(plugin_configs)?;
    }
    if let Some(theme) = &bundle.theme {
        crate::features::theme::validate_import(theme)?;
    }
    if let Some(notifications) = &bundle.notifications {
        crate::features::notifications::validate_import(notifications)?;
    }
    super::ensure_profile_dirs()?;
    let pinned = super::import_plugins(bundle);
    let (plugins, held_back) = pins_for_this_platform(plugins_dir, &pinned).await;
    let stored = super::load_plugins_lock().unwrap_or_else(|_| super::PluginsLock::empty());
    let uid_index = PluginUidIndex::from_plugins(plugins_dir, &plugins, &stored);
    let mut phase_one_configs = bundle
        .plugin_configs
        .as_ref()
        .map(|configs| canonicalize_plugin_configs(configs, &uid_index));
    if let Some(configs) = phase_one_configs.as_mut() {
        normalize_and_validate_imported_plugin_configs(plugins_dir, configs, &plugins, &uid_index)
            .await?;
    }
    let mut plugin_results = reconcile_plugins(plugins_dir, &plugins).await;
    explain_held_back(&mut plugin_results, &held_back);
    write_core_settings(bundle)?;
    super::held_pins::record(&pinned, &plugins)?;
    super::plugins_lock::sync_plugins_lock_from_imported_state(plugins_dir, &pinned)?;
    let synced_lock = super::load_plugins_lock()?;
    let synced_plugins = super::held_pins::as_installed(plugins_dir, &synced_lock.plugins);
    let synced_index =
        PluginUidIndex::from_plugins(plugins_dir, &synced_lock.plugins, &synced_lock);
    let mut plugin_configs = phase_one_configs
        .as_ref()
        .map(|configs| canonicalize_plugin_configs(configs, &synced_index));
    if let Some(plugin_configs) = plugin_configs.as_mut() {
        normalize_and_validate_imported_plugin_configs(
            plugins_dir,
            plugin_configs,
            &synced_plugins,
            &synced_index,
        )
        .await?;
        super::replace_plugin_configs(plugin_configs)?;
    }
    project_plugin_configs_to_dir(plugins_dir, plugin_configs.as_ref(), &synced_index)?;
    if let Some(theme) = &bundle.theme {
        crate::features::theme::import_settings(theme)?;
    }
    if let Some(notifications) = &bundle.notifications {
        crate::features::notifications::import_settings(notifications)?;
    }
    let success = plugin_results
        .iter()
        .all(|result| result.status != "failed");

    Ok(ApplyProfileResult {
        success,
        plugins: plugin_results,
    })
}

async fn pins_for_this_platform(
    plugins_dir: &Path,
    pinned: &[PluginLockEntry],
) -> (Vec<PluginLockEntry>, HashMap<String, String>) {
    let mut held_back = HashMap::new();
    let mut plugins = pinned.to_vec();
    for plugin in &mut plugins {
        if plugin.version.is_empty()
            || !crate::paths::is_safe_path_component(&plugin.id)
            || !crate::plugins::manifest::supports_current_platform(&plugin.platforms)
        {
            continue;
        }
        let plugin_dir = plugins_dir.join(&plugin.id);
        let installed = super::plugins_lock::read_plugin_version(&plugin_dir).ok();
        if installed.as_deref() == Some(plugin.version.as_str()) {
            continue;
        }
        let Some(substitute) = substitute_for(&plugin.id, &plugin.version).await else {
            continue;
        };
        let pin = std::mem::replace(&mut plugin.version, substitute);
        held_back.insert(plugin.id.clone(), pin);
    }
    (plugins, held_back)
}

async fn substitute_for(plugin_id: &str, pinned: &str) -> Option<String> {
    use crate::features::plugin_store::source::{resolve_source_for_plugin, SourceCatalog};
    let source = resolve_source_for_plugin(plugin_id)?;
    let SourceCatalog::SignedIndex(location) = &source.catalog else {
        return None;
    };
    crate::features::plugin_store::substitute_version(location, plugin_id, pinned)
        .await
        .ok()
        .flatten()
}

fn explain_held_back(results: &mut [ImportPluginResult], held_back: &HashMap<String, String>) {
    for result in results {
        if let Some(pinned) = held_back.get(&result.id) {
            result.message = format!(
                "{}; {pinned} has no {} build",
                result.message,
                qol_platform::os::current_label()
            );
        }
    }
}

async fn reconcile_plugins(
    plugins_dir: &Path,
    plugins: &[PluginLockEntry],
) -> Vec<ImportPluginResult> {
    let installer =
        crate::features::plugin_store::installer::PluginInstaller::new(plugins_dir.to_path_buf());
    let mut results = Vec::new();

    for plugin in plugins {
        let mut entry = plugin.clone();
        entry.id = super::plugins_lock::normalized_plugin_id(&entry.id);
        if !crate::paths::is_safe_path_component(&entry.id) {
            results.push(ImportPluginResult {
                id: entry.id.clone(),
                status: "skipped".to_string(),
                message: "invalid plugin id".to_string(),
            });
            continue;
        }

        if !crate::plugins::manifest::supports_current_platform(&entry.platforms) {
            results.push(ImportPluginResult {
                id: entry.id.clone(),
                status: "skipped".to_string(),
                message: "unsupported on this platform".to_string(),
            });
            continue;
        }

        let plugin_dir = plugins_dir.join(&entry.id);
        let current_version = super::plugins_lock::read_plugin_version(&plugin_dir).ok();
        if current_version.as_deref() == Some(entry.version.as_str()) && !entry.version.is_empty() {
            results.push(ImportPluginResult {
                id: entry.id.clone(),
                status: "kept".to_string(),
                message: format!("already at {}", entry.version),
            });
            continue;
        }

        results.push(restore_plugin(&installer, &plugin_dir, &entry).await);
    }

    results
}

async fn restore_plugin(
    installer: &crate::features::plugin_store::installer::PluginInstaller,
    plugin_dir: &Path,
    plugin: &PluginLockEntry,
) -> ImportPluginResult {
    let exists = plugin_dir.exists();
    let action = action_for_install(exists);
    let Some(source) = crate::features::plugin_store::source::resolve_source_for_plugin(&plugin.id)
    else {
        return ImportPluginResult {
            id: plugin.id.clone(),
            status: "failed".to_string(),
            message: format!("{action} failed: no plugin source provides {}", plugin.id),
        };
    };

    let result = if plugin.version.is_empty() {
        restore_latest(installer, &source, &plugin.id, exists).await
    } else {
        restore_exact(installer, &source, &plugin.id, &plugin.version, exists).await
    };

    if let Some(error) = result.err() {
        return ImportPluginResult {
            id: plugin.id.clone(),
            status: "failed".to_string(),
            message: format!("{action} failed: {error:#}"),
        };
    }

    ImportPluginResult {
        id: plugin.id.clone(),
        status: action.to_string(),
        message: plugin_restore_message(plugin, action),
    }
}

fn action_for_install(exists: bool) -> &'static str {
    if exists {
        return "update";
    }
    "install"
}

async fn restore_latest(
    installer: &crate::features::plugin_store::installer::PluginInstaller,
    source: &crate::features::plugin_store::source::PluginSource,
    plugin_id: &str,
    exists: bool,
) -> Result<()> {
    if exists {
        return installer.update(source, plugin_id).await;
    }
    installer.install(source, plugin_id).await
}

async fn restore_exact(
    installer: &crate::features::plugin_store::installer::PluginInstaller,
    source: &crate::features::plugin_store::source::PluginSource,
    plugin_id: &str,
    version: &str,
    exists: bool,
) -> Result<()> {
    let plugin_id = super::plugins_lock::normalized_plugin_id(plugin_id);
    if exists {
        return installer.update_exact(source, &plugin_id, version).await;
    }
    installer.install_exact(source, &plugin_id, version).await
}

fn plugin_restore_message(plugin: &PluginLockEntry, action: &str) -> String {
    let verb = if action == "update" {
        "updated"
    } else {
        "installed"
    };
    if plugin.version.is_empty() {
        return format!("{verb} latest available version");
    }
    format!("{verb} {}", plugin.version)
}

pub(super) fn project_plugin_configs_to_dir(
    plugins_dir: &Path,
    plugin_configs: Option<&HashMap<String, Value>>,
    uid_index: &PluginUidIndex,
) -> Result<()> {
    let Some(plugin_configs) = plugin_configs else {
        return Ok(());
    };
    let manager = crate::plugins::PluginConfigManager::new()?;
    for (key, config) in plugin_configs {
        let plugin_id = uid_index.resolve_plugin_id(key.as_str());
        let target_id = if plugins_dir.join(plugin_id).is_dir() {
            plugin_id
        } else if plugins_dir.join(key).is_dir() {
            key.as_str()
        } else {
            continue;
        };
        manager.set_config(target_id, config.clone())?;
    }
    remove_live_plugin_configs_missing_from_profile(plugins_dir, plugin_configs, uid_index)?;
    Ok(())
}

pub(super) async fn normalize_and_validate_imported_plugin_configs(
    plugins_dir: &Path,
    plugin_configs: &mut HashMap<String, Value>,
    requested_plugins: &[PluginLockEntry],
    uid_index: &PluginUidIndex,
) -> Result<()> {
    let requested_plugins = requested_plugins
        .iter()
        .map(|plugin| (plugin.id.as_str(), plugin))
        .collect::<HashMap<_, _>>();
    let installer =
        crate::features::plugin_store::installer::PluginInstaller::new(plugins_dir.to_path_buf());
    let mut config_keys = plugin_configs.keys().cloned().collect::<Vec<_>>();
    config_keys.sort();
    for key in config_keys {
        let plugin_id = uid_index.resolve_plugin_id(key.as_str());
        let requested_plugin = requested_plugins.get(plugin_id).copied();
        let Some(spec) =
            load_validation_contract(&installer, plugins_dir, plugin_id, requested_plugin).await?
        else {
            continue;
        };
        let config = plugin_configs
            .get_mut(&key)
            .context("missing plugin config")?;
        *config = crate::plugins::config::normalize_config_value(&spec, config);
        let errors = match crate::plugins::config::validate_config_value(&spec, config) {
            Ok(()) => continue,
            Err(errors) => errors,
        };
        anyhow::bail!(
            "Invalid config for {}: {}",
            plugin_id,
            crate::plugins::config::format_validation_errors(errors)
        );
    }
    Ok(())
}

async fn load_validation_contract(
    installer: &crate::features::plugin_store::installer::PluginInstaller,
    plugins_dir: &Path,
    plugin_id: &str,
    requested_plugin: Option<&PluginLockEntry>,
) -> Result<Option<qol_config::contract::ConfigSpec>> {
    let current_version =
        super::plugins_lock::read_plugin_version(&plugins_dir.join(plugin_id)).ok();
    if should_use_installed_contract(current_version.as_deref(), requested_plugin) {
        let spec = crate::plugins::config::load_config_contract(plugin_id)?;
        if spec.is_some() {
            return Ok(spec);
        }
    }
    let Some(requested_plugin) = requested_plugin else {
        return Ok(None);
    };
    let Some(source) =
        crate::features::plugin_store::source::resolve_source_for_plugin(&requested_plugin.id)
    else {
        anyhow::bail!(
            "No plugin source provides {} for contract validation",
            requested_plugin.id
        );
    };
    installer
        .load_source_config_contract(
            &source,
            requested_plugin.id.as_str(),
            requested_plugin.version_option(),
        )
        .await
        .with_context(|| format!("Failed to load config contract for {}", requested_plugin.id))
}

fn should_use_installed_contract(
    current_version: Option<&str>,
    requested_plugin: Option<&PluginLockEntry>,
) -> bool {
    let Some(requested_plugin) = requested_plugin else {
        return true;
    };
    if requested_plugin.version.is_empty() {
        return current_version.is_some();
    }
    current_version == Some(requested_plugin.version.as_str())
}

impl PluginLockEntry {
    fn version_option(&self) -> Option<&str> {
        if self.version.is_empty() {
            return None;
        }
        Some(self.version.as_str())
    }
}

pub(super) fn remove_live_plugin_configs_missing_from_profile(
    plugins_dir: &Path,
    plugin_configs: &HashMap<String, Value>,
    uid_index: &PluginUidIndex,
) -> Result<()> {
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return Ok(());
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let Ok(plugin_id) = entry.file_name().into_string() else {
            continue;
        };
        if !crate::paths::is_safe_path_component(&plugin_id) {
            continue;
        }
        let uid = uid_index.uid_for_id(&plugin_id);
        if plugin_configs.contains_key(uid) || plugin_configs.contains_key(&plugin_id) {
            continue;
        }
        let config_path = crate::plugins::paths::config_path(&path);
        if !config_path.exists() {
            continue;
        }
        std::fs::remove_file(config_path)?;
    }
    Ok(())
}
