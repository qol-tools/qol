pub mod icon;
mod platform;

use crate::plugins::{Plugin, SharedPluginManager};
use crate::shortcuts::model::{Shortcut, ShortcutAction, ShortcutSource};
use icon::{LauncherIcon, MarkFiles, PluginMarks};
use qol_plugin_api::launcher_actions::{self, ActionEntry};
use qol_plugin_api::launcher_flows::{self, FlowEntry};
use qol_plugin_api::manifest::LauncherKind;
use qol_sync::Mutex;
use qol_theme::Mark;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static SYNC_LOCK: Mutex<()> = Mutex::new(());
static SYNC_GENERATION: AtomicU64 = AtomicU64::new(0);

pub type AppWindows = HashSet<(String, String)>;

pub struct LauncherEntry {
    pub file_stem: String,
    pub display_name: String,
    pub description: String,
    pub bundle_id: String,
    pub exec_args: Vec<String>,
    pub shortcut_action: Option<ShortcutAction>,
    pub icon: LauncherIcon,
    pub window_class: Option<String>,
}

pub fn app_window_shortcuts<'a>(plugins: impl IntoIterator<Item = &'a Plugin>) -> AppWindows {
    plugins
        .into_iter()
        .flat_map(|plugin| {
            plugin
                .manifest
                .shortcuts
                .iter()
                .filter(|declared| declared.app_window)
                .map(|declared| (plugin.id.to_string(), declared.id.clone()))
        })
        .collect()
}

fn window_class(shortcut: &Shortcut, app_windows: &AppWindows) -> Option<String> {
    let Some(ShortcutSource::PluginManifest {
        plugin_id,
        shortcut_id,
    }) = &shortcut.source
    else {
        return None;
    };
    app_windows
        .contains(&(plugin_id.clone(), shortcut_id.clone()))
        .then(|| plugin_id.clone())
}

pub fn collect_shortcut_entries(
    shortcuts: &[Shortcut],
    marks: &PluginMarks,
    app_windows: &AppWindows,
) -> Vec<LauncherEntry> {
    shortcuts
        .iter()
        .filter(|s| s.enabled && s.export_to_launcher)
        .map(|s| LauncherEntry {
            file_stem: format!("shortcut-{}", s.id),
            display_name: s.name.clone(),
            description: format!("QoL Shortcut: {}", s.name),
            bundle_id: format!("com.qol-tools.shortcut.{}", s.id),
            exec_args: vec!["exec".into(), "shortcut".into(), s.id.clone()],
            shortcut_action: Some(s.action.clone()),
            icon: icon::shortcut_icon(s, marks),
            window_class: window_class(s, app_windows),
        })
        .collect()
}

pub fn collect_command_entries() -> Vec<LauncherEntry> {
    crate::commands::EXPORTED
        .iter()
        .map(|c| LauncherEntry {
            file_stem: format!("command-{}", c.id),
            display_name: crate::commands::command_label(c),
            description: format!("QoL command: {}", c.label),
            bundle_id: format!("com.qol-tools.command.{}", c.id),
            exec_args: vec![
                "exec".into(),
                qol_conventions::CORE_PANEL_ID.into(),
                c.core_action.into(),
            ],
            shortcut_action: None,
            icon: LauncherIcon::Mark(c.mark),
            window_class: None,
        })
        .collect()
}

pub fn core_settings_entry() -> LauncherEntry {
    LauncherEntry {
        file_stem: format!("plugin-settings-{}", qol_conventions::CORE_PANEL_ID),
        display_name: format!("{}Settings", crate::commands::QOL_COMMAND_PREFIX),
        description: "QoL settings".to_string(),
        bundle_id: format!(
            "com.qol-tools.plugin-settings.{}",
            qol_conventions::CORE_PANEL_ID
        ),
        exec_args: vec![
            "exec".into(),
            qol_conventions::CORE_PANEL_ID.into(),
            "settings".into(),
        ],
        shortcut_action: None,
        icon: LauncherIcon::Mark(Mark::Settings),
        window_class: None,
    }
}

pub fn collect_plugin_settings_entries<'a>(
    plugins: impl IntoIterator<Item = &'a Plugin>,
) -> Vec<LauncherEntry> {
    plugins
        .into_iter()
        .filter_map(|plugin| {
            let action = plugin
                .manifest
                .executable_actions()
                .into_iter()
                .find(|action| action.kind == crate::plugins::ActionType::Settings)?;
            let id = plugin.id.as_str();
            let name = plugin.manifest.plugin.name.as_str();
            Some(LauncherEntry {
                file_stem: format!("plugin-settings-{}", id),
                display_name: format!(
                    "{}Settings \u{203a} {}",
                    crate::commands::QOL_COMMAND_PREFIX,
                    name
                ),
                description: format!("QoL plugin settings: {}", name),
                bundle_id: format!("com.qol-tools.plugin-settings.{}", id),
                exec_args: vec!["exec".into(), id.to_string(), action.id],
                shortcut_action: None,
                icon: LauncherIcon::Mark(icon::settings_mark(plugin)),
                window_class: None,
            })
        })
        .collect()
}

pub fn collect_flow_entries<'a>(
    plugins: impl IntoIterator<Item = &'a Plugin>,
    marks: &MarkFiles,
) -> Vec<FlowEntry> {
    plugins
        .into_iter()
        .filter_map(|plugin| {
            let launcher = plugin.manifest.launcher.as_ref()?;
            if launcher.kind != LauncherKind::Flow {
                return None;
            }
            let runtime =
                match crate::plugins::config::load_runable_contract_from_root(&plugin.path) {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        log::error!(
                            "launcher flow sync: failed to load runtime contract for {}: {}",
                            plugin.id.as_str(),
                            error
                        );
                        return None;
                    }
                };
            let validated = qol_plugin_api::manifest::validate_launcher_runtime(
                &plugin.manifest,
                runtime.as_ref(),
            );
            if let Err(error) = validated {
                log::error!(
                    "launcher flow sync: invalid flow for {}: {}",
                    plugin.id.as_str(),
                    error
                );
                return None;
            }
            let title = launcher.title.clone();
            let prompt = launcher.prompt.clone().unwrap_or_else(|| title.clone());
            let query = launcher.query.clone()?;
            Some(FlowEntry {
                plugin_id: plugin.id.to_string(),
                title,
                prompt,
                query,
                row_actions: launcher.row_actions.clone(),
                icon: Some(marks.path(icon::plugin_mark(plugin))),
                enter: launcher.enter.clone().unwrap_or_default(),
                panel: launcher.panel.unwrap_or_default(),
                detail: launcher.detail.clone(),
            })
        })
        .collect()
}

pub fn collect_action_entries<'a>(
    plugins: impl IntoIterator<Item = &'a Plugin>,
) -> Vec<ActionEntry> {
    plugins
        .into_iter()
        .flat_map(|plugin| {
            plugin
                .manifest
                .launcher_actions()
                .into_iter()
                .map(|action| ActionEntry {
                    plugin_id: plugin.id.to_string(),
                    plugin: plugin.manifest.plugin.name.clone(),
                    action: action.id,
                    label: action.label,
                    picture: action.picture,
                    toggles: action.switch.is_some(),
                })
        })
        .collect()
}

pub fn sync_entries(entries: Vec<LauncherEntry>, binary_path: &Path, marks: &MarkFiles) {
    if let Err(e) = platform::sync(&entries, binary_path, marks) {
        log::error!("Failed to sync launcher apps: {}", e);
    }
}

pub fn trigger_full_sync_with_manager(plugin_manager: &SharedPluginManager) {
    let Some(marks) = MarkFiles::locate() else {
        log::warn!("Skipping launcher sync: no data directory");
        return;
    };
    let (plugin_settings_entries, flows, actions, plugin_marks, app_windows) = {
        let manager = plugin_manager.lock();
        reconcile_plugin_shortcuts(manager.plugins());
        (
            collect_plugin_settings_entries(manager.plugins()),
            collect_flow_entries(manager.plugins(), &marks),
            collect_action_entries(manager.plugins()),
            icon::plugin_marks(manager.plugins()),
            app_window_shortcuts(manager.plugins()),
        )
    };
    sync_launcher_entries(
        plugin_settings_entries,
        flows,
        actions,
        &plugin_marks,
        &app_windows,
        marks,
    );
}

fn reconcile_plugin_shortcuts<'a>(plugins: impl IntoIterator<Item = &'a Plugin>) {
    if let Err(error) = crate::shortcuts::store::reconcile_plugin_shortcuts(plugins) {
        log::warn!(
            "launcher sync: failed to reconcile plugin shortcuts: {}",
            error
        );
    }
}

fn sync_launcher_entries(
    plugin_settings_entries: Vec<LauncherEntry>,
    flows: Vec<FlowEntry>,
    actions: Vec<ActionEntry>,
    plugin_marks: &PluginMarks,
    app_windows: &AppWindows,
    marks: MarkFiles,
) {
    let shortcut_config = match crate::shortcuts::store::load() {
        Ok(c) => c,
        Err(e) => {
            log::warn!("Skipping launcher sync: failed to load shortcuts: {}", e);
            return;
        }
    };
    let mut entries =
        collect_shortcut_entries(&shortcut_config.shortcuts, plugin_marks, app_windows);
    entries.extend(collect_command_entries());
    entries.push(core_settings_entry());
    entries.extend(plugin_settings_entries);
    let gen = SYNC_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let _guard = SYNC_LOCK.lock();
        if SYNC_GENERATION.load(Ordering::SeqCst) != gen {
            return;
        }
        let bin = match crate::installer::stand_in::recorded_binary() {
            Ok(b) => b,
            Err(_) => return,
        };
        if let Err(error) = marks.write() {
            log::error!("Failed to write launcher icons: {}", error);
        }
        sync_entries(entries, &bin, &marks);
        write_flow_entries(&flows);
        write_action_entries(&actions);
        platform::publish_synced();
    });
}

fn write_flow_entries(entries: &[FlowEntry]) {
    let Some(path) = launcher_flows::flows_path() else {
        log::warn!("Skipping launcher flow sync: no data directory");
        return;
    };
    if let Err(error) = launcher_flows::write_flows(&path, entries) {
        log::error!("Failed to write launcher flows: {}", error);
    }
}

fn write_action_entries(entries: &[ActionEntry]) {
    let Some(path) = launcher_actions::actions_path() else {
        log::warn!("Skipping launcher action sync: no data directory");
        return;
    };
    if let Err(error) = launcher_actions::write_actions(&path, entries) {
        log::error!("Failed to write launcher actions: {}", error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{PluginId, PluginManifest};
    use crate::shortcuts::model::{AppRef, Shortcut, ShortcutAction};

    fn manifest(toml: &str) -> PluginManifest {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn core_settings_entry_execs_the_reserved_core_panel() {
        let entry = core_settings_entry();
        assert_eq!(entry.exec_args, ["exec", "core", "settings"]);
        assert!(matches!(entry.icon, LauncherIcon::Mark(Mark::Settings)));
        assert!(entry.display_name.ends_with("Settings"));
    }

    #[test]
    fn collect_plugin_settings_entries_exports_settings_actions_only() {
        let with_settings = manifest(
            "[plugin]\nid = \"foo\"\nname = \"Foo\"\ndescription = \"\"\nversion = \"1.0.0\"\nicon = \"lights\"\n[menu]\nlabel = \"\"\nitems = []\n[action.settings]\nlabel = \"Settings...\"\nkind = \"settings\"\nargs = [\"settings\"]\n",
        );
        let without_settings = manifest(
            "[plugin]\nid = \"bar\"\nname = \"Bar\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n",
        );
        let plugins = [
            Plugin::new(PluginId::new("foo"), with_settings, "/a/b/foo".into()),
            Plugin::new(PluginId::new("bar"), without_settings, "/a/b/bar".into()),
        ];

        let entries = collect_plugin_settings_entries(plugins.iter());

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file_stem, "plugin-settings-foo");
        assert_eq!(
            entries[0].display_name,
            "QoL \u{203a} Settings \u{203a} Foo"
        );
        assert_eq!(entries[0].bundle_id, "com.qol-tools.plugin-settings.foo");
        assert_eq!(entries[0].exec_args, ["exec", "foo", "settings"]);
        assert!(entries[0].shortcut_action.is_none());
        assert!(matches!(entries[0].icon, LauncherIcon::Mark(Mark::Lights)));
    }

    fn url_shortcut(id: &str, enabled: bool, export_to_launcher: bool, url: &str) -> Shortcut {
        Shortcut {
            id: id.to_string(),
            name: format!("Shortcut {}", id),
            enabled,
            export_to_launcher,
            source: None,
            action: ShortcutAction::OpenUrl {
                url: url.to_string(),
                browser_override: None,
            },
        }
    }

    #[test]
    fn collect_shortcut_entries_filters_and_preserves_actions() {
        let shortcuts = vec![
            url_shortcut("alpha", true, true, "https://alpha.example"),
            url_shortcut("beta", true, false, "https://beta.example"),
            url_shortcut("gamma", false, true, "https://gamma.example"),
            Shortcut {
                id: "delta".to_string(),
                name: "Shortcut delta".to_string(),
                enabled: true,
                export_to_launcher: true,
                source: None,
                action: ShortcutAction::LaunchApp {
                    app: AppRef::BundleId {
                        id: "com.apple.Safari".to_string(),
                    },
                },
            },
        ];

        let entries = collect_shortcut_entries(&shortcuts, &PluginMarks::new(), &AppWindows::new());
        let alpha = &entries[0];
        let delta = &entries[1];

        assert_eq!(entries.len(), 2);
        assert_eq!(alpha.file_stem, "shortcut-alpha");
        assert_eq!(alpha.display_name, "Shortcut alpha");
        assert_eq!(
            alpha.exec_args,
            vec![
                "exec".to_string(),
                "shortcut".to_string(),
                "alpha".to_string()
            ]
        );
        assert!(matches!(
            alpha.shortcut_action.as_ref(),
            Some(ShortcutAction::OpenUrl { .. })
        ));
        assert_eq!(delta.file_stem, "shortcut-delta");
        assert!(matches!(
            delta.shortcut_action.as_ref(),
            Some(ShortcutAction::LaunchApp { .. })
        ));
        assert!(matches!(alpha.icon, LauncherIcon::Mark(Mark::Link)));
        assert!(matches!(
            &delta.icon,
            LauncherIcon::TargetApp(AppRef::BundleId { id }) if id == "com.apple.Safari"
        ));
    }

    #[test]
    fn only_the_app_window_shortcut_carries_the_plugin_window_class() {
        let plugin = Plugin::new(
            PluginId::new("qol-explorer"),
            manifest(
                "[plugin]\nid = \"qol-explorer\"\nname = \"Explorer\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n[action.open]\nlabel = \"Open\"\nargs = [\"open\"]\n[action.peek]\nlabel = \"Peek\"\nargs = [\"peek\"]\n[[shortcuts]]\nid = \"open\"\nname = \"Explorer\"\napp_window = true\n[[shortcuts]]\nid = \"peek\"\nname = \"Peek\"\naction = \"peek\"\n",
            ),
            "/a/b/qol-explorer".into(),
        );
        let managed = |shortcut_id: &str| Shortcut {
            source: Some(ShortcutSource::PluginManifest {
                plugin_id: "qol-explorer".to_string(),
                shortcut_id: shortcut_id.to_string(),
            }),
            ..url_shortcut(shortcut_id, true, true, "https://unused.example")
        };
        let shortcuts = [
            managed("open"),
            managed("peek"),
            url_shortcut("open", true, true, "https://open.example"),
        ];

        let app_windows = app_window_shortcuts([&plugin]);
        let entries = collect_shortcut_entries(&shortcuts, &PluginMarks::new(), &app_windows);
        let classes: Vec<_> = entries.iter().map(|e| e.window_class.as_deref()).collect();

        assert_eq!(classes, [Some("qol-explorer"), None, None]);
    }

    #[test]
    fn every_action_a_key_can_run_reaches_the_launcher_with_its_plugin_and_picture() {
        let manifest = manifest(
            "[plugin]\nid = \"qol-sound\"\nname = \"Sound\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n[action.mute]\nlabel = \"Mute output\"\n[action.unmute]\nlabel = \"Unmute output\"\nhotkey = false\n[action.toggle]\nlabel = \"Toggle output mute\"\npicture = \"speaker\"\nswitch = { on = \"mute\", off = \"unmute\" }\n",
        );
        let plugins = [Plugin::new(
            PluginId::new("qol-sound"),
            manifest,
            "/a/b/qol-sound".into(),
        )];
        let entry = |action: &str, label: &str, picture: Option<&str>, toggles| ActionEntry {
            plugin_id: "qol-sound".to_string(),
            plugin: "Sound".to_string(),
            action: action.to_string(),
            label: label.to_string(),
            picture: picture.map(str::to_string),
            toggles,
        };

        assert_eq!(
            collect_action_entries(plugins.iter()),
            [
                entry("mute", "Mute output", Some("speaker"), false),
                entry("toggle", "Toggle output mute", Some("speaker"), true),
            ]
        );
    }

    #[test]
    fn collect_flow_entries_keeps_only_valid_flows() {
        let runtime_toml = "schema_version = 1\n\n[query.rows]\ndescription = \"rows\"\npoll_interval_ms = 1000\ninput = { query = \"q\" }\n";
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        std::fs::write(dir_a.path().join("qol-runtime.toml"), runtime_toml).unwrap();
        std::fs::write(dir_b.path().join("qol-runtime.toml"), runtime_toml).unwrap();
        let manifest_a = manifest(
            "[plugin]\nid = \"a\"\nname = \"A\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n[launcher]\nkind = \"flow\"\ntitle = \"a\"\nquery = \"rows\"\n",
        );
        let manifest_b = manifest(
            "[plugin]\nid = \"b\"\nname = \"B\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n[launcher]\nkind = \"flow\"\ntitle = \"b\"\nquery = \"missing\"\n",
        );
        let plugins = [
            Plugin::new(PluginId::new("a"), manifest_a, dir_a.path().into()),
            Plugin::new(PluginId::new("b"), manifest_b, dir_b.path().into()),
        ];

        let marks = MarkFiles::in_dir("/marks".into(), 0);
        let flows = collect_flow_entries(plugins.iter(), &marks);

        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].plugin_id, "a");
        assert_eq!(flows[0].title, "a");
        assert_eq!(flows[0].prompt, "a");
        assert_eq!(flows[0].query, "rows");
        assert_eq!(flows[0].icon, Some(marks.path(Mark::Qol)));
        assert_eq!(flows[0].enter, launcher_flows::FlowEnter::Detail);
        assert_eq!(flows[0].panel, launcher_flows::FlowPanel::None);
        assert_eq!(flows[0].detail, None);
    }

    #[test]
    fn collect_flow_entries_carries_enter_panel_and_detail() {
        let runtime_toml = "schema_version = 1\n\n[query.rows]\ndescription = \"rows\"\npoll_interval_ms = 1000\ninput = { query = \"q\" }\n\n[query.detail]\ndescription = \"detail\"\npoll_interval_ms = 1000\ninput = { id = \"row id\" }\n";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("qol-runtime.toml"), runtime_toml).unwrap();
        let manifest = manifest(
            "[plugin]\nid = \"c\"\nname = \"C\"\ndescription = \"\"\nversion = \"1.0.0\"\n[menu]\nlabel = \"\"\nitems = []\n[launcher]\nkind = \"flow\"\ntitle = \"c\"\nquery = \"rows\"\nenter = \"copy\"\npanel = \"preview\"\ndetail = \"detail\"\n",
        );
        let plugins = [Plugin::new(PluginId::new("c"), manifest, dir.path().into())];

        let marks = MarkFiles::in_dir("/marks".into(), 0);
        let flows = collect_flow_entries(plugins.iter(), &marks);

        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].enter, launcher_flows::FlowEnter::Copy);
        assert_eq!(flows[0].panel, launcher_flows::FlowPanel::Preview);
        assert_eq!(flows[0].detail.as_deref(), Some("detail"));
    }

    #[test]
    fn collect_command_entries_maps_catalog_to_native_core_actions() {
        let entries = collect_command_entries();
        assert_eq!(entries.len(), crate::commands::EXPORTED.len());
        let add = entries
            .iter()
            .find(|e| e.file_stem == "command-shortcuts-add")
            .expect("add-shortcut command entry");
        assert_eq!(add.display_name, "QoL › Add Shortcut");
        assert_eq!(
            add.exec_args,
            vec![
                "exec".to_string(),
                qol_conventions::CORE_PANEL_ID.to_string(),
                "shortcuts-add".to_string()
            ]
        );
        assert!(add.shortcut_action.is_none());
        assert!(matches!(add.icon, LauncherIcon::Mark(Mark::AddShortcut)));
    }
}
