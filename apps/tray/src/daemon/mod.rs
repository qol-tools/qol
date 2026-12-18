mod config_bus;
mod events;
pub mod reconcile;

pub(crate) const BROADCAST_CAPACITY: usize = 64;

pub use config_bus::ConfigBus;
pub use events::EventBus;

use std::sync::Arc;

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ConfigKind {
    Hotkeys,
    Shortcuts,
    Plugins,
    Profile,
}

#[derive(Clone)]
pub struct Daemon {
    pub events: Arc<EventBus>,
    pub config: Arc<ConfigBus>,
}

impl Daemon {
    pub fn new() -> Self {
        Self {
            events: Arc::new(EventBus::new()),
            config: Arc::new(ConfigBus::new()),
        }
    }
}

impl Default for Daemon {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    PluginsChanged {
        revision: u64,
    },
    StatusChanged {
        plugin_id: String,
        status: serde_json::Value,
    },
    QueriesChanged {
        plugin_id: String,
        queries: Vec<String>,
    },
    ReadinessChanged {
        plugin_id: String,
        runtime_status: Option<crate::plugins::daemon_health::PluginRuntimeStatus>,
    },
    PluginManifestInvalid {
        plugin_id: String,
        path: std::path::PathBuf,
        reason: String,
    },
    PluginResolvedFromFallback {
        plugin_id: String,
        active_path: std::path::PathBuf,
        active_reason: String,
        fallback_path: std::path::PathBuf,
    },
    PluginUnavailable {
        plugin_id: String,
        active_path: std::path::PathBuf,
        active_reason: String,
        fallback_path: Option<std::path::PathBuf>,
        fallback_reason: Option<String>,
    },
    #[cfg(feature = "dev")]
    DiscoveryStarted,
    #[cfg(feature = "dev")]
    DiscoveryComplete {
        plugins: Vec<crate::dev::state::DiscoveredPluginInfo>,
    },
    #[cfg(feature = "dev")]
    BuildStarted,
    #[cfg(feature = "dev")]
    BuildPluginProgress {
        plugin_id: String,
        status: String,
        percent: u8,
        phase: String,
    },
    #[cfg(feature = "dev")]
    BuildComplete {
        results: Vec<crate::dev::state::BuildResultInfo>,
    },
    #[cfg(feature = "dev")]
    PluginCpuSnapshot {
        timestamp_ms: u64,
        plugins: Vec<crate::features::plugin_store::server::dev_plugin_cpu::PluginCpuEntry>,
    },
    #[cfg(feature = "dev")]
    SelfRecompileProgress {
        percent: u8,
        phase: String,
    },
    #[cfg(feature = "dev")]
    SelfRecompileComplete,
    #[cfg(feature = "dev")]
    SelfRecompileFailed {
        message: String,
    },
    UpdateProgress {
        percent: u8,
    },
    UpdateComplete,
    UpdateFailed {
        message: String,
    },
    HotkeyRecorded {
        session_id: u64,
        key: String,
    },
    HotkeyRecordingCanceled {
        session_id: u64,
    },
    #[cfg(feature = "dev")]
    BootTargetHealed {
        report: crate::dev::boot_contract::HealReport,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_changed_serializes_plugin_id_and_queries() {
        let event = DaemonEvent::QueriesChanged {
            plugin_id: "plugin-sound".to_string(),
            queries: vec!["volume".to_string()],
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "queries_changed");
        assert_eq!(json["plugin_id"], "plugin-sound");
        assert_eq!(json["queries"], serde_json::json!(["volume"]));
    }

    #[test]
    fn plugins_changed_serializes_with_revision() {
        let event = DaemonEvent::PluginsChanged { revision: 7 };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "plugins_changed");
        assert_eq!(json["revision"], 7);
    }

    #[test]
    fn status_changed_serializes_plugin_id_and_status() {
        let event = DaemonEvent::StatusChanged {
            plugin_id: "plugin-qol-shot".to_string(),
            status: serde_json::json!({ "state": "recording", "elapsed_s": 12 }),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "status_changed");
        assert_eq!(json["plugin_id"], "plugin-qol-shot");
        assert_eq!(
            json["status"],
            serde_json::json!({ "state": "recording", "elapsed_s": 12 })
        );
    }

    #[test]
    fn hotkey_recorded_serializes_the_native_capture() {
        let event = DaemonEvent::HotkeyRecorded {
            session_id: 42,
            key: "Ctrl+Alt+Shift+Left".to_string(),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "hotkey_recorded");
        assert_eq!(json["session_id"], 42);
        assert_eq!(json["key"], "Ctrl+Alt+Shift+Left");
    }

    #[test]
    fn hotkey_recording_canceled_serializes_the_native_escape() {
        let event = DaemonEvent::HotkeyRecordingCanceled { session_id: 42 };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "hotkey_recording_canceled");
        assert_eq!(json["session_id"], 42);
    }
}

#[cfg(all(test, feature = "dev"))]
mod boot_heal_tests {
    use super::*;
    use crate::dev::boot_contract::HealReport;

    #[test]
    fn boot_target_healed_serializes() {
        let event = DaemonEvent::BootTargetHealed {
            report: HealReport {
                events: vec![],
                actions: vec![],
                failures: vec![],
            },
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "boot_target_healed");
        assert!(json["report"].is_object());
    }
}

#[cfg(all(test, feature = "dev"))]
mod dev_tests {
    use super::*;
    use crate::dev::state::DiscoveredPluginInfo;

    fn plugin(id: &str, name: &str, path: &str) -> DiscoveredPluginInfo {
        DiscoveredPluginInfo {
            id: id.into(),
            name: name.into(),
            path: path.into(),
        }
    }

    fn assert_discovery_event(plugins: Vec<DiscoveredPluginInfo>, expected_count: usize) {
        let event = DaemonEvent::DiscoveryComplete {
            plugins: plugins.clone(),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "discovery_complete");
        assert_eq!(json["plugins"].as_array().unwrap().len(), expected_count);
        for (i, p) in plugins.iter().enumerate() {
            assert_eq!(json["plugins"][i]["id"], p.id, "id at {}", i);
            assert_eq!(json["plugins"][i]["name"], p.name, "name at {}", i);
            assert_eq!(json["plugins"][i]["path"], p.path, "path at {}", i);
        }
    }

    #[test]
    fn discovery_events_serialize_with_type_only() {
        let cases: Vec<(DaemonEvent, &str)> =
            vec![(DaemonEvent::DiscoveryStarted, "discovery_started")];

        for (event, expected_type) in cases {
            let json = serde_json::to_value(&event).unwrap();
            assert_eq!(json["type"], expected_type, "event type mismatch");
            assert_eq!(
                json.as_object().unwrap().len(),
                1,
                "should only have type field"
            );
        }
    }

    #[test]
    fn discovery_complete_serializes_plugin_data() {
        assert_discovery_event(vec![], 0);
        assert_discovery_event(vec![plugin("plugin-a", "Plugin A", "/path/a")], 1);
        assert_discovery_event(
            vec![
                plugin("plugin-a", "Plugin A", "/path/a"),
                plugin("plugin-b", "Plugin B", "/path/b"),
            ],
            2,
        );
    }

    #[test]
    fn plugin_info_fields_serialize_correctly() {
        let cases: Vec<(&str, &str, &str)> = vec![
            ("simple-id", "Simple Name", "/simple/path"),
            (
                "plugin-with-dashes",
                "Name With Spaces",
                "/path/with spaces",
            ),
            ("UPPERCASE", "UPPERCASE NAME", "/UPPERCASE/PATH"),
            ("123numeric", "123 Numeric", "/123/path"),
            ("unicode-tëst", "Ünïcödë", "/path/tö/plügïn"),
            ("", "", ""),
        ];

        for (id, name, path) in cases {
            let info = DiscoveredPluginInfo {
                id: id.into(),
                name: name.into(),
                path: path.into(),
            };
            let json = serde_json::to_value(&info).unwrap();

            assert_eq!(json["id"], id, "id mismatch for {:?}", id);
            assert_eq!(json["name"], name, "name mismatch for {:?}", name);
            assert_eq!(json["path"], path, "path mismatch for {:?}", path);
        }
    }

    #[test]
    fn build_plugin_progress_serializes_fields() {
        let event = DaemonEvent::BuildPluginProgress {
            plugin_id: "plugin-a".to_string(),
            status: "building".to_string(),
            percent: 42,
            phase: "Compiling plugin-a".to_string(),
        };
        let json = serde_json::to_value(&event).unwrap();

        assert_eq!(json["type"], "build_plugin_progress");
        assert_eq!(json["plugin_id"], "plugin-a");
        assert_eq!(json["status"], "building");
        assert_eq!(json["percent"], 42);
        assert_eq!(json["phase"], "Compiling plugin-a");
    }
}
