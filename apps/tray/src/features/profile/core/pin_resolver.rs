use super::{ImportPluginResult, PluginLockEntry};
use std::collections::HashMap;
use std::path::Path;

pub(super) async fn pins_for_this_platform(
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

pub(super) fn explain_held_back(
    results: &mut [ImportPluginResult],
    held_back: &HashMap<String, String>,
) {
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
