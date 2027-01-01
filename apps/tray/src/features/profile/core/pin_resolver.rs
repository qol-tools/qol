use super::{ImportPluginResult, PluginLockEntry};
use crate::features::plugin_store::source::{resolve_source_for_plugin, SourceCatalog};
use crate::features::plugin_store::{load_every_platform, substitute_version, IndexLocation};
use anyhow::Result;
use qol_plugin_index::IndexDocument;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;

pub(super) async fn pins_for_this_platform(
    plugins_dir: &Path,
    pinned: &[PluginLockEntry],
) -> (Vec<PluginLockEntry>, HashMap<String, String>) {
    pins_from_indexes(plugins_dir, pinned, |location| async move {
        load_every_platform(&location).await
    })
    .await
}

pub(super) async fn pins_from_indexes<F, Fut>(
    plugins_dir: &Path,
    pinned: &[PluginLockEntry],
    mut load: F,
) -> (Vec<PluginLockEntry>, HashMap<String, String>)
where
    F: FnMut(IndexLocation) -> Fut,
    Fut: Future<Output = Result<IndexDocument>>,
{
    let mut indexes: Vec<(IndexLocation, Option<IndexDocument>)> = Vec::new();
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
        let Some(location) = index_location(&plugin.id) else {
            continue;
        };
        let known = indexes.iter().position(|(known, _)| *known == location);
        let index = match known {
            Some(index) => index,
            None => {
                let document = load(location.clone())
                    .await
                    .inspect_err(|error| {
                        log::warn!("Could not read the plugin index for the profile: {error:#}")
                    })
                    .ok();
                indexes.push((location, document));
                indexes.len() - 1
            }
        };
        let Some(document) = &indexes[index].1 else {
            continue;
        };
        let Ok(Some(substitute)) = substitute_version(document, &plugin.id, &plugin.version) else {
            continue;
        };
        let pin = std::mem::replace(&mut plugin.version, substitute);
        held_back.insert(plugin.id.clone(), pin);
    }
    (plugins, held_back)
}

fn index_location(plugin_id: &str) -> Option<IndexLocation> {
    match resolve_source_for_plugin(plugin_id)?.catalog {
        SourceCatalog::SignedIndex(location) => Some(location),
        SourceCatalog::GitHubReleases => None,
    }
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
