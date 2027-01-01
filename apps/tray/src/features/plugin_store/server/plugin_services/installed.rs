use crate::features::launcher_apps::icon::manifest_mark;
use crate::plugins::paths as plugin_paths;
use crate::plugins::resolver::{
    PluginSource, PluginUnavailable, ResolutionOrigin, ResolutionReport, ResolvedPlugin,
};
use crate::plugins::{PluginId, PluginManifest};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use super::super::helpers::{
    infer_load_error, listed_actions, read_installed_plugin_dirs, read_manifest_without_validation,
};
use super::super::types::{AppState, InstalledPlugin, InstalledPluginsResponse, PluginAction};

pub(super) fn list_installed(state: &AppState) -> InstalledPluginsResponse {
    let revision = state.daemon.events.plugins_revision();
    if let Some(cached) = cached_response_for_revision(state, revision) {
        return (*cached).clone();
    }
    let response = compute_response(state, revision);
    let arc = Arc::new(response);
    store_cached_response(state, revision, arc.clone());
    (*arc).clone()
}

fn cached_response_for_revision(
    state: &AppState,
    revision: u64,
) -> Option<Arc<InstalledPluginsResponse>> {
    let guard = state.installed_cache.lock();
    let (cached_revision, cached) = guard.as_ref()?;
    if *cached_revision == revision {
        Some(cached.clone())
    } else {
        None
    }
}

fn store_cached_response(state: &AppState, revision: u64, response: Arc<InstalledPluginsResponse>) {
    *state.installed_cache.lock() = Some((revision, response));
}

fn compute_response(state: &AppState, revision: u64) -> InstalledPluginsResponse {
    let manager = state.plugin_manager.lock();
    let cached_versions = cached_versions(state);
    let report = manager.last_resolution_report().clone();
    let mut plugins_by_id = loaded_plugins_by_id(&manager, &report, &cached_versions);
    drop(manager);
    add_unavailable_plugins(&report, &cached_versions, &mut plugins_by_id);
    add_unloaded_plugins(&state.plugins_dir, &cached_versions, &mut plugins_by_id);
    InstalledPluginsResponse {
        revision,
        plugins: plugins_by_id.into_values().collect(),
    }
}

fn cached_versions(state: &AppState) -> HashMap<String, String> {
    let guard = state.plugins_cache.read();
    let Some(cache) = guard.as_ref() else {
        return HashMap::new();
    };
    cache
        .plugins
        .iter()
        .map(|plugin| (plugin.id.clone(), plugin.version.clone()))
        .collect()
}

fn loaded_plugins_by_id(
    manager: &crate::plugins::PluginManager,
    report: &ResolutionReport,
    cached_versions: &HashMap<String, String>,
) -> HashMap<PluginId, InstalledPlugin> {
    manager
        .plugins()
        .map(|plugin| {
            let resolution = find_resolved(report, &plugin.id);
            (
                plugin.id.clone(),
                loaded_plugin_info(plugin, resolution, cached_versions),
            )
        })
        .collect()
}

fn find_resolved<'a>(report: &'a ResolutionReport, id: &PluginId) -> Option<&'a ResolvedPlugin> {
    report.plugins.iter().find(|p| p.id == *id)
}

fn manifest_uid(manifest: Option<&PluginManifest>, id: &PluginId) -> String {
    manifest
        .and_then(|m| m.plugin.uid.as_ref())
        .map(|uid| uid.as_str().to_string())
        .unwrap_or_else(|| id.as_str().to_string())
}

fn plugin_picture(id: &PluginId, manifest: Option<&PluginManifest>) -> String {
    let mark = manifest.map_or(qol_theme::Mark::Qol, |manifest| {
        manifest_mark(id.as_str(), manifest)
    });
    format!("mark:{}", mark.name())
}

fn loaded_plugin_info(
    plugin: &crate::plugins::Plugin,
    resolution: Option<&ResolvedPlugin>,
    cached_versions: &HashMap<String, String>,
) -> InstalledPlugin {
    let dev_linked = resolution.is_some_and(|r| matches!(r.source, PluginSource::DevLinked));
    let (available_version, update_available) = if dev_linked {
        (None, false)
    } else {
        check_update(
            cached_versions,
            plugin.id.as_str(),
            &plugin.manifest.plugin.version,
        )
    };
    InstalledPlugin {
        id: plugin.id.clone(),
        uid: plugin.uid().as_str().to_string(),
        name: plugin.manifest.plugin.name.clone(),
        description: plugin.manifest.plugin.description.clone(),
        version: plugin.manifest.plugin.version.clone(),
        picture: plugin_picture(&plugin.id, Some(&plugin.manifest)),
        loaded: true,
        load_error: None,
        has_cover: plugin.path.join("cover.png").exists(),
        has_config: plugin_paths::has_config(&plugin.path),
        available_version,
        update_available,
        actions: listed_actions(plugin.manifest.executable_actions()),
        elsewhere: listed_actions(plugin.manifest.elsewhere_actions()),
        source: resolution.map(|r| source_label(&r.source)),
        resolved_from: resolution.map(|r| origin_label(r.resolved_from)),
        active_failure_reason: resolution
            .and_then(|r| r.active_failure.as_ref().map(|f| f.reason.clone())),
        unavailable: false,
    }
}

fn source_label(source: &PluginSource) -> &'static str {
    match source {
        PluginSource::Installed => "installed",
        PluginSource::DevLinked => "dev_linked",
    }
}

fn origin_label(origin: ResolutionOrigin) -> &'static str {
    match origin {
        ResolutionOrigin::Active => "active",
        ResolutionOrigin::Fallback => "fallback",
    }
}

fn add_unloaded_plugins(
    plugins_dir: &Path,
    cached_versions: &HashMap<String, String>,
    plugins_by_id: &mut HashMap<PluginId, InstalledPlugin>,
) {
    for (raw_id, _plugin_dir) in read_installed_plugin_dirs(plugins_dir) {
        if plugins_by_id.contains_key(raw_id.as_str()) || superseded(plugins_dir, &raw_id) {
            continue;
        }
        let resolved_root =
            plugin_paths::resolve_plugin_root_from_plugins_dir(plugins_dir, &raw_id);
        if !plugin_paths::has_manifest(&resolved_root) {
            continue;
        }
        let id = PluginId::new(raw_id);
        plugins_by_id.insert(
            id.clone(),
            unloaded_plugin(id, resolved_root, cached_versions),
        );
    }
}

fn superseded(plugins_dir: &Path, id: &str) -> bool {
    qol_migrations::renamed_plugin_id(id).is_some_and(|renamed| plugins_dir.join(renamed).is_dir())
}

fn unloaded_plugin(
    id: PluginId,
    plugin_dir: std::path::PathBuf,
    cached_versions: &HashMap<String, String>,
) -> InstalledPlugin {
    let manifest = read_manifest_without_validation(&plugin_dir);
    let (name, description, version, actions) =
        unloaded_plugin_details(id.as_str(), manifest.as_ref());
    let (available_version, update_available) =
        check_update(cached_versions, id.as_str(), &version);

    let load_error = infer_load_error(id.as_str(), &plugin_dir, manifest.as_ref());
    let uid = manifest_uid(manifest.as_ref(), &id);
    let picture = plugin_picture(&id, manifest.as_ref());
    InstalledPlugin {
        id,
        uid,
        name,
        description,
        version,
        picture,
        loaded: false,
        load_error,
        has_cover: plugin_dir.join("cover.png").exists(),
        has_config: plugin_paths::has_config(&plugin_dir),
        available_version,
        update_available,
        actions,
        elsewhere: Vec::new(),
        source: None,
        resolved_from: None,
        active_failure_reason: None,
        unavailable: false,
    }
}

fn add_unavailable_plugins(
    report: &ResolutionReport,
    cached_versions: &HashMap<String, String>,
    plugins_by_id: &mut HashMap<PluginId, InstalledPlugin>,
) {
    for entry in &report.unavailable {
        let id = PluginId::new(entry.id.clone());
        if plugins_by_id.contains_key(&id) {
            continue;
        }
        plugins_by_id.insert(id.clone(), unavailable_plugin(id, entry, cached_versions));
    }
}

fn unavailable_plugin(
    id: PluginId,
    entry: &PluginUnavailable,
    cached_versions: &HashMap<String, String>,
) -> InstalledPlugin {
    let manifest = read_manifest_without_validation(&entry.active.path).or_else(|| {
        entry
            .fallback
            .as_ref()
            .and_then(|f| read_manifest_without_validation(&f.path))
    });
    let (name, description, version, actions) =
        unloaded_plugin_details(id.as_str(), manifest.as_ref());
    let (available_version, update_available) =
        check_update(cached_versions, id.as_str(), &version);
    let uid = manifest_uid(manifest.as_ref(), &id);
    let picture = plugin_picture(&id, manifest.as_ref());
    InstalledPlugin {
        id,
        uid,
        name,
        description,
        version,
        picture,
        loaded: false,
        load_error: Some(unavailable_reason(entry)),
        has_cover: false,
        has_config: false,
        available_version,
        update_available,
        actions,
        elsewhere: Vec::new(),
        source: None,
        resolved_from: None,
        active_failure_reason: Some(entry.active.reason.clone()),
        unavailable: true,
    }
}

fn unavailable_reason(entry: &PluginUnavailable) -> String {
    match &entry.fallback {
        Some(fallback) => format!(
            "Active slot invalid: {} (fallback also failed: {})",
            entry.active.reason, fallback.reason
        ),
        None => format!("Active slot invalid: {}", entry.active.reason),
    }
}

fn unloaded_plugin_details(
    id: &str,
    manifest: Option<&crate::plugins::PluginManifest>,
) -> (String, String, String, Vec<PluginAction>) {
    let manifest = match manifest {
        Some(manifest) => manifest,
        None => {
            return (
                id.to_string(),
                "Plugin manifest could not be parsed".to_string(),
                "unknown".to_string(),
                Vec::new(),
            )
        }
    };
    (
        manifest.plugin.name.clone(),
        manifest.plugin.description.clone(),
        manifest.plugin.version.clone(),
        listed_actions(manifest.executable_actions()),
    )
}

fn check_update(
    cached_versions: &HashMap<String, String>,
    id: &str,
    installed_version: &str,
) -> (Option<String>, bool) {
    let available = cached_versions.get(id).cloned();
    let update_available = available
        .as_ref()
        .map(|version| {
            installed_version != "unknown"
                && crate::version::is_newer_version(version, installed_version)
        })
        .unwrap_or(false);
    (available, update_available)
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::sync::Mutex;

    type Cache = Mutex<Option<(u64, Arc<InstalledPluginsResponse>)>>;

    fn make_response(revision: u64) -> Arc<InstalledPluginsResponse> {
        Arc::new(InstalledPluginsResponse {
            revision,
            plugins: vec![],
        })
    }

    fn lookup(cache: &Cache, revision: u64) -> Option<Arc<InstalledPluginsResponse>> {
        let guard = cache.lock().ok()?;
        let (cached_rev, cached) = guard.as_ref()?;
        if *cached_rev == revision {
            Some(cached.clone())
        } else {
            None
        }
    }

    fn store(cache: &Cache, revision: u64, response: Arc<InstalledPluginsResponse>) {
        let mut guard = cache.lock().unwrap();
        *guard = Some((revision, response));
    }

    #[test]
    fn miss_on_empty_cache() {
        let cache: Cache = Mutex::new(None);
        assert!(lookup(&cache, 0).is_none());
        assert!(lookup(&cache, 42).is_none());
    }

    #[test]
    fn hit_when_revision_matches() {
        let cache: Cache = Mutex::new(None);
        let response = make_response(7);
        store(&cache, 7, response.clone());
        let hit = lookup(&cache, 7).expect("expected cache hit");
        assert!(Arc::ptr_eq(&hit, &response));
    }

    #[test]
    fn miss_when_revision_advances() {
        let cache: Cache = Mutex::new(None);
        store(&cache, 1, make_response(1));
        assert!(lookup(&cache, 1).is_some());
        assert!(lookup(&cache, 2).is_none());
        assert!(lookup(&cache, 0).is_none());
    }

    #[test]
    fn store_replaces_previous_revision() {
        let cache: Cache = Mutex::new(None);
        store(&cache, 1, make_response(1));
        store(&cache, 2, make_response(2));
        assert!(lookup(&cache, 1).is_none());
        let hit = lookup(&cache, 2).unwrap();
        assert_eq!(hit.revision, 2);
    }

    #[test]
    fn hit_returns_arc_clone_not_realloc() {
        let cache: Cache = Mutex::new(None);
        let original = make_response(5);
        let original_strong_before = Arc::strong_count(&original);
        store(&cache, 5, original.clone());
        let hit = lookup(&cache, 5).unwrap();
        assert!(Arc::ptr_eq(&hit, &original));
        assert!(Arc::strong_count(&original) > original_strong_before);
    }
}

#[cfg(test)]
mod uid_tests {
    use super::*;

    fn manifest(toml: &str) -> PluginManifest {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn manifest_uid_prefers_authored_uid_then_falls_back_to_id() {
        let with_uid = manifest(
            "[plugin]\nid = \"plugin-x\"\nuid = \"u-123\"\nname = \"X\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n",
        );
        let without_uid = manifest(
            "[plugin]\nid = \"plugin-x\"\nname = \"X\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n",
        );
        let id = PluginId::new("plugin-x");
        let cases: [(Option<&PluginManifest>, &str); 3] = [
            (Some(&with_uid), "u-123"),
            (Some(&without_uid), "plugin-x"),
            (None, "plugin-x"),
        ];
        for (input, expected) in cases {
            assert_eq!(manifest_uid(input, &id), expected, "expected {expected}");
        }
    }
}

#[cfg(test)]
mod superseded_tests {
    use super::*;

    #[test]
    fn pre_rename_folder_is_hidden_only_beside_its_renamed_folder() {
        let temp = tempfile::TempDir::new().unwrap();
        for dir in [
            "qol-alt-tab",
            "plugin-alt-tab",
            "plugin-lights",
            "plugin-custom",
        ] {
            std::fs::create_dir_all(temp.path().join(dir)).unwrap();
        }
        let cases = [
            ("plugin-alt-tab", true),
            ("plugin-lights", false),
            ("plugin-custom", false),
            ("qol-alt-tab", false),
        ];
        for (id, expected) in cases {
            assert_eq!(superseded(temp.path(), id), expected, "{id}");
        }
    }
}

#[cfg(test)]
mod availability_tests {
    use super::*;

    #[test]
    fn check_update_uses_semver_precedence() {
        let mut cached = HashMap::new();
        cached.insert("qol-alt-tab".to_string(), "1.2.4-rc.1".to_string());
        let (available, update_available) = check_update(&cached, "qol-alt-tab", "1.2.2");
        assert_eq!(available.as_deref(), Some("1.2.4-rc.1"));
        assert!(update_available);

        cached.insert("qol-alt-tab".to_string(), "3.67.0-rc.9".to_string());
        let (_, update_available) = check_update(&cached, "qol-alt-tab", "3.67.0");
        assert!(!update_available);
    }
}

#[cfg(test)]
mod unloaded_tests {
    use super::*;

    #[test]
    fn config_only_folder_is_not_listed_as_installed() {
        let temp = tempfile::TempDir::new().unwrap();
        let config_only = temp.path().join("qol-unloaded-config-only");
        let broken = temp.path().join("qol-unloaded-broken");
        std::fs::create_dir_all(&config_only).unwrap();
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(config_only.join("config.json"), "{}").unwrap();
        std::fs::write(broken.join("plugin.toml"), "not toml").unwrap();

        let mut plugins_by_id = HashMap::new();
        add_unloaded_plugins(temp.path(), &HashMap::new(), &mut plugins_by_id);

        let ids: Vec<&str> = plugins_by_id.keys().map(PluginId::as_str).collect();
        assert_eq!(ids, ["qol-unloaded-broken"]);
    }
}
