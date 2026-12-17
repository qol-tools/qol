mod files;

pub use files::MarkFiles;

use crate::plugins::manifest::{icon_name, PluginManifest};
use crate::plugins::Plugin;
use crate::shortcuts::model::{AppRef, Shortcut, ShortcutAction, ShortcutSource};
use qol_theme::Mark;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub enum LauncherIcon {
    Mark(Mark),
    TargetApp(AppRef),
}

pub type PluginMarks = HashMap<String, Mark>;

pub fn plugin_mark(plugin: &Plugin) -> Mark {
    manifest_mark(plugin.id.as_str(), &plugin.manifest)
}

pub fn manifest_mark(plugin_id: &str, manifest: &PluginManifest) -> Mark {
    let Some(name) = icon_name(plugin_id, manifest) else {
        return Mark::Qol;
    };
    Mark::from_name(name).unwrap_or_else(|| {
        log::warn!("plugin {plugin_id} names unknown launcher icon {name:?}; using the qol mark");
        Mark::Qol
    })
}

pub fn plugin_marks<'a>(plugins: impl IntoIterator<Item = &'a Plugin>) -> PluginMarks {
    plugins
        .into_iter()
        .map(|plugin| (plugin.id.to_string(), plugin_mark(plugin)))
        .collect()
}

fn variant(mark: Mark, role: &str) -> Mark {
    Mark::from_name(&format!("{}-{role}", mark.name())).unwrap_or(mark)
}

pub(super) fn settings_mark(plugin: &Plugin) -> Mark {
    variant(plugin_mark(plugin), "settings")
}

pub fn shortcut_icon(shortcut: &Shortcut, marks: &PluginMarks) -> LauncherIcon {
    if let Some(ShortcutSource::PluginManifest {
        plugin_id,
        shortcut_id,
    }) = &shortcut.source
    {
        let mark = marks.get(plugin_id).copied().unwrap_or(Mark::Qol);
        return LauncherIcon::Mark(variant(mark, shortcut_id));
    }
    match &shortcut.action {
        ShortcutAction::LaunchApp { app } => LauncherIcon::TargetApp(app.clone()),
        ShortcutAction::OpenUrl { .. } => LauncherIcon::Mark(Mark::Link),
        ShortcutAction::PluginAction { plugin_id, .. } => {
            LauncherIcon::Mark(marks.get(plugin_id).copied().unwrap_or(Mark::PluginAction))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{PluginId, PluginManifest};

    fn plugin(id: &str, icon: Option<&str>) -> Plugin {
        let icon = icon.map_or(String::new(), |icon| format!("icon = \"{icon}\"\n"));
        let manifest: PluginManifest = toml::from_str(&format!(
            "[plugin]\nid = \"{id}\"\nname = \"{id}\"\ndescription = \"\"\nversion = \"1.0.0\"\n{icon}[menu]\nlabel = \"\"\nitems = []\n"
        ))
        .unwrap();
        Plugin::new(PluginId::new(id), manifest, format!("/p/{id}").into())
    }

    fn shortcut(source: Option<ShortcutSource>, action: ShortcutAction) -> Shortcut {
        Shortcut {
            id: "s".into(),
            name: "S".into(),
            enabled: true,
            export_to_launcher: true,
            source,
            action,
        }
    }

    fn mark_of(icon: LauncherIcon) -> Mark {
        match icon {
            LauncherIcon::Mark(mark) => mark,
            LauncherIcon::TargetApp(app) => panic!("expected a mark, got {app:?}"),
        }
    }

    #[test]
    fn plugin_mark_reads_the_manifest_and_falls_back_to_qol() {
        assert_eq!(
            plugin_mark(&plugin("a", Some("bluetooth"))),
            Mark::Bluetooth
        );
        assert_eq!(plugin_mark(&plugin("b", None)), Mark::Qol);
        assert_eq!(plugin_mark(&plugin("c", Some("no-such-mark"))), Mark::Qol);
    }

    #[test]
    fn old_installed_manifests_use_the_trays_dedicated_marks() {
        use qol_plugin_ids::{image_viewer, performance, template, update_manager};

        for (id, legacy, expected) in [
            (performance::ID, "qol", Mark::Performance),
            (image_viewer::ID, "qol", Mark::ImageViewer),
            (template::ID, "qol", Mark::Template),
            (update_manager::ID, "updates", Mark::UpdateManager),
        ] {
            assert_eq!(plugin_mark(&plugin(id, Some(legacy))), expected);
            assert_eq!(plugin_mark(&plugin(id, None)), expected);
        }
        assert_eq!(
            plugin_mark(&plugin(performance::ID, Some("sound"))),
            Mark::Sound
        );
        assert_eq!(
            plugin_mark(&plugin("external", Some("updates"))),
            Mark::Updates
        );
    }

    fn first_party_plugins() -> Vec<Plugin> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut plugins = Vec::new();
        for entry in std::fs::read_dir(&root).unwrap() {
            let dir = entry.unwrap().path();
            let path = dir.join("plugin.toml");
            if !path.is_file() {
                continue;
            }
            let content = std::fs::read_to_string(&path).unwrap();
            let manifest: PluginManifest = toml::from_str(&content).unwrap();
            let id = manifest
                .plugin
                .id
                .clone()
                .unwrap_or_else(|| panic!("{} has no plugin id", path.display()));
            plugins.push(Plugin::new(id, manifest, dir));
        }
        assert!(
            !plugins.is_empty(),
            "no plugin manifests under {}",
            root.display()
        );
        plugins
    }

    fn claim(owners: &mut HashMap<Mark, String>, mark: Mark, owner: String) {
        assert!(
            !matches!(
                mark,
                Mark::Qol | Mark::App | Mark::Link | Mark::PluginAction
            ),
            "{owner} has no dedicated icon"
        );
        if let Some(previous) = owners.insert(mark, owner.clone()) {
            panic!("{previous} and {owner} both use {}", mark.name());
        }
    }

    #[test]
    fn every_first_party_plugin_has_its_own_mark() {
        let mut owners = HashMap::new();
        for command in crate::commands::EXPORTED {
            claim(&mut owners, command.mark, command.label.into());
        }
        claim(&mut owners, Mark::Settings, "Settings".into());
        for plugin in first_party_plugins() {
            let declared = plugin.manifest.plugin.icon.as_deref().unwrap();
            let mark = Mark::from_name(declared).unwrap();
            assert_eq!(qol_plugin_ids::icon(plugin.id.as_str()), Some(declared));
            claim(&mut owners, mark, plugin.id.to_string());
        }
    }

    #[test]
    fn built_in_launcher_entries_have_distinct_marks() {
        use crate::features::launcher_apps::{
            collect_command_entries, collect_plugin_settings_entries, core_settings_entry,
        };
        let plugins = first_party_plugins();
        let marks = plugin_marks(&plugins);
        let mut owners = HashMap::new();
        for entry in collect_command_entries()
            .into_iter()
            .chain([core_settings_entry()])
            .chain(collect_plugin_settings_entries(&plugins))
        {
            claim(&mut owners, mark_of(entry.icon), entry.display_name);
        }
        for plugin in &plugins {
            if let Some(flow) = &plugin.manifest.launcher {
                claim(&mut owners, plugin_mark(plugin), flow.title.clone());
            }
            for declared in plugin
                .manifest
                .shortcuts
                .iter()
                .filter(|s| s.export_to_launcher)
            {
                let plugin_id = plugin.id.to_string();
                let item = shortcut(
                    Some(ShortcutSource::PluginManifest {
                        plugin_id: plugin_id.clone(),
                        shortcut_id: declared.id.clone(),
                    }),
                    ShortcutAction::PluginAction {
                        plugin_id,
                        action: declared.action.clone(),
                    },
                );
                let mark = mark_of(shortcut_icon(&item, &marks));
                claim(&mut owners, mark, declared.name.clone());
            }
        }
    }

    #[test]
    fn shortcut_icon_picks_by_source_then_action() {
        let marks = plugin_marks(&[plugin("qol-sound", Some("sound"))]);
        let from_manifest = shortcut(
            Some(ShortcutSource::PluginManifest {
                plugin_id: "qol-sound".into(),
                shortcut_id: "open".into(),
            }),
            ShortcutAction::PluginAction {
                plugin_id: "qol-sound".into(),
                action: "open".into(),
            },
        );
        let url = shortcut(
            None,
            ShortcutAction::OpenUrl {
                url: "https://example.com".into(),
                browser_override: None,
            },
        );
        let known_action = shortcut(
            None,
            ShortcutAction::PluginAction {
                plugin_id: "qol-sound".into(),
                action: "open".into(),
            },
        );
        let unknown_action = shortcut(
            None,
            ShortcutAction::PluginAction {
                plugin_id: "gone".into(),
                action: "open".into(),
            },
        );
        let app = shortcut(
            None,
            ShortcutAction::LaunchApp {
                app: AppRef::Name {
                    name: "firefox".into(),
                },
            },
        );

        assert_eq!(mark_of(shortcut_icon(&from_manifest, &marks)), Mark::Sound);
        assert_eq!(mark_of(shortcut_icon(&url, &marks)), Mark::Link);
        assert_eq!(mark_of(shortcut_icon(&known_action, &marks)), Mark::Sound);
        assert_eq!(
            mark_of(shortcut_icon(&unknown_action, &marks)),
            Mark::PluginAction
        );
        assert!(matches!(
            shortcut_icon(&app, &marks),
            LauncherIcon::TargetApp(AppRef::Name { name }) if name == "firefox"
        ));
    }
}
