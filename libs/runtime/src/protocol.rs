use std::path::PathBuf;

use qol_connection_health::ConnectionHealth;
use serde::{Deserialize, Serialize};

use crate::hotkey_relay::HotkeyCombo;
use crate::MonitorBounds;

pub use crate::client::peers::PeerAdminClientError;
pub use qol_conventions::dev_health::ReadinessPhase;

// ── Daemon action protocol (qol-tray ↔ plugin daemon) ──────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FencedDaemonRequest {
    pub fence_version: u8,
    pub instance: String,
    pub request: DaemonRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DaemonOperationCapability {
    pub fence_version: u8,
    pub instance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub input: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonResponse {
    Handled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        told: Option<Told>,
    },
    Fallback,
    Error {
        #[serde(default)]
        message: String,
    },
    NotReady {
        phase: ReadinessPhase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

impl DaemonResponse {
    pub fn handled(data: Option<serde_json::Value>) -> Self {
        Self::Handled { data, told: None }
    }

    pub fn told(told: Told) -> Self {
        Self::Handled {
            data: None,
            told: Some(told),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Told {
    Done {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        opens: Option<Opens>,
    },
    Nothing {
        text: String,
    },
    Sent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opens {
    pub label: String,
    pub action: String,
}

impl Told {
    pub fn done() -> Self {
        Self::Done {
            text: None,
            value: None,
            opens: None,
        }
    }

    pub fn says(text: impl Into<String>) -> Self {
        Self::Done {
            text: Some(text.into()),
            value: None,
            opens: None,
        }
    }

    pub fn shows(text: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Done {
            text: Some(text.into()),
            value: Some(value.into()),
            opens: None,
        }
    }

    pub fn nothing(text: impl Into<String>) -> Self {
        Self::Nothing { text: text.into() }
    }

    #[must_use]
    pub fn opening(self, label: impl Into<String>, action: impl Into<String>) -> Self {
        let Self::Done { text, value, .. } = self else {
            return self;
        };
        Self::Done {
            text,
            value,
            opens: Some(Opens {
                label: label.into(),
                action: action.into(),
            }),
        }
    }
}

// ── Runtime state protocol (plugin ↔ qol-tray runtime server) ──────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum RuntimeRequest {
    PeerOperation {
        request: qol_peers::operations::Request,
    },
    PeerAdmin {
        request: qol_peers::admin::Request,
    },
    GetState,
    SetFocus {
        monitor_idx: usize,
    },
    Subscribe {
        #[serde(default)]
        plugin_id: String,
        events: Vec<RuntimeEventKind>,
    },
    Lifeline {
        plugin_id: String,
    },
    ArmedLifelines,
    GetPluginConfig {
        plugin_id: String,
    },
    SetPluginConfig {
        plugin_id: String,
        config: serde_json::Value,
    },
    PushNotification {
        plugin_id: String,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        level: NotificationLevel,
        /// Optional action rendered as a clickable button by the host's
        /// notification surface (notify-send `-A` on Linux). Both fields must
        /// be present for the host to render the action; V1 interprets the
        /// payload as a path it opens with the default app when invoked.
        #[serde(default)]
        action_label: Option<String>,
        #[serde(default)]
        action_payload: Option<String>,
        /// Absolute path of the file this notification is about; the host
        /// previews it and wires the row to open the file and reveal its folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<NotificationLayout>,
        /// Action the host sends back to the pushing plugin when the
        /// notification is clicked, through the same route as any other
        /// plugin action. The plugin decides what "take me there" means.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        activate: Option<Box<DaemonRequest>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    PushStatus {
        plugin_id: String,
        status: serde_json::Value,
    },
    PushQueriesChanged {
        plugin_id: String,
        queries: Vec<String>,
    },
}

/// Severity of a plugin-pushed notification, mapped by the host to its own
/// notification surface (e.g. notify-send urgency on Linux).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    #[default]
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NotificationLayout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl NotificationLayout {
    pub const BANNER: &'static str = "banner";

    pub fn banner(value: Option<&str>) -> Self {
        Self {
            style: Some(Self::BANNER.to_string()),
            value: value.map(str::to_string),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activate_label: Option<String>,
}

/// Ack for the plugin-to-host push requests (`PushNotification`, `PushStatus`).
/// `Handled` means the host accepted the push; `Error` means it rejected it
/// (for example an unknown plugin id).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PushAck {
    Handled,
    Error {
        #[serde(default)]
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginConfigResponse {
    Ok {
        #[serde(default)]
        config: serde_json::Value,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeEventKind {
    ActiveMonitorChanged,
    ConnectionHealthChanged,
    CursorMoved,
    FocusChanged,
    HotkeysChanged,
    LauncherAppsSynced,
    MonitorsChanged,
    WindowListChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RuntimeEvent {
    ActiveMonitorChanged {
        monitor_idx: Option<usize>,
        monitor: Option<MonitorBounds>,
    },
    ConnectionHealthChanged {
        #[serde(default)]
        health: ConnectionHealth,
    },
    CursorMoved {
        x: f32,
        y: f32,
    },
    FocusChanged {
        monitor_idx: Option<usize>,
        monitor: Option<MonitorBounds>,
        #[serde(default)]
        window_id: Option<u32>,
    },
    HotkeysChanged {
        #[serde(default)]
        hotkeys: Vec<HotkeyCombo>,
        #[serde(default)]
        relay: Option<PathBuf>,
    },
    LauncherAppsSynced {
        #[serde(default)]
        dir: PathBuf,
    },
    MonitorsChanged {
        monitors: Vec<MonitorBounds>,
    },
    WindowListChanged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SubscribeAck {
    Subscribed,
    Error { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArmedLifelinesResponse {
    pub plugin_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(event: &RuntimeEvent) -> RuntimeEvent {
        let wire = serde_json::to_string(event).expect("serialize");
        serde_json::from_str(&wire).expect("deserialize")
    }

    #[test]
    fn launcher_apps_synced_round_trips() {
        let event = RuntimeEvent::LauncherAppsSynced {
            dir: PathBuf::from("/home/u/Applications/QoL"),
        };
        let RuntimeEvent::LauncherAppsSynced { dir } = roundtrip(&event) else {
            panic!("variant mismatch");
        };
        assert_eq!(dir, PathBuf::from("/home/u/Applications/QoL"));
    }

    #[test]
    fn launcher_apps_synced_defaults_dir_when_missing() {
        let wire = r#"{"event":"launcher_apps_synced"}"#;
        let event: RuntimeEvent = serde_json::from_str(wire).expect("deserialize");
        let RuntimeEvent::LauncherAppsSynced { dir } = event else {
            panic!("variant mismatch");
        };
        assert_eq!(dir, PathBuf::new());
    }

    #[test]
    fn connection_health_changed_round_trips() {
        let health = qol_connection_health::ConnectionHealth {
            level: qol_connection_health::Level::Slow,
            cause: Some(qol_connection_health::Cause::Waiting),
            latency_ms: Some(240),
        };
        let event = RuntimeEvent::ConnectionHealthChanged { health };
        let wire = serde_json::to_value(&event).expect("serialize");
        assert_eq!(
            wire,
            serde_json::json!({
                "event": "connection_health_changed",
                "health": {"level": "slow", "cause": "waiting", "latency_ms": 240}
            })
        );
        let RuntimeEvent::ConnectionHealthChanged { health: parsed } = roundtrip(&event) else {
            panic!("variant mismatch");
        };
        assert_eq!(parsed, health);
    }

    #[test]
    fn connection_health_changed_defaults_health_when_missing() {
        let wire = r#"{"event":"connection_health_changed"}"#;
        let event: RuntimeEvent = serde_json::from_str(wire).expect("deserialize");
        let RuntimeEvent::ConnectionHealthChanged { health } = event else {
            panic!("variant mismatch");
        };
        assert_eq!(health, qol_connection_health::ConnectionHealth::default());
        assert_eq!(
            serde_json::to_string(&RuntimeEventKind::ConnectionHealthChanged).unwrap(),
            "\"connection_health_changed\""
        );
    }

    #[test]
    fn plugin_config_request_round_trips() {
        let request = RuntimeRequest::SetPluginConfig {
            plugin_id: "plugin-foo".to_string(),
            config: serde_json::json!({ "enabled": true }),
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        let RuntimeRequest::SetPluginConfig { plugin_id, config } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(plugin_id, "plugin-foo");
        assert_eq!(config, serde_json::json!({ "enabled": true }));
    }

    #[test]
    fn plugin_config_response_round_trips() {
        let cases = [
            (
                PluginConfigResponse::Ok {
                    config: serde_json::json!({ "n": 1 }),
                },
                "ok",
            ),
            (
                PluginConfigResponse::Error {
                    message: "boom".to_string(),
                },
                "error",
            ),
        ];
        for (response, status) in cases {
            let wire = serde_json::to_string(&response).expect("serialize");
            assert!(wire.contains(status), "status {status} in {wire}");
            let parsed: PluginConfigResponse = serde_json::from_str(&wire).expect("deserialize");
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                wire,
                "round trip for {status}"
            );
        }
    }

    #[test]
    fn event_kind_serializes_in_snake_case() {
        let kind = RuntimeEventKind::LauncherAppsSynced;
        assert_eq!(
            serde_json::to_string(&kind).unwrap(),
            "\"launcher_apps_synced\""
        );
    }

    #[test]
    fn push_notification_round_trips() {
        let request = RuntimeRequest::PushNotification {
            plugin_id: "plugin-foo".to_string(),
            title: "Backup complete".to_string(),
            body: "3 files synced".to_string(),
            level: NotificationLevel::Info,
            action_label: None,
            action_payload: None,
            artifact: None,
            layout: None,
            activate: None,
            duration_ms: None,
            key: None,
            image: None,
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"cmd\":\"push_notification\""));
        assert!(wire.contains("\"level\":\"info\""));

        let RuntimeRequest::PushNotification {
            plugin_id,
            title,
            body,
            level,
            action_label,
            action_payload,
            artifact,
            layout,
            activate,
            duration_ms,
            key,
            image,
        } = serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(plugin_id, "plugin-foo");
        assert_eq!(title, "Backup complete");
        assert_eq!(body, "3 files synced");
        assert_eq!(level, NotificationLevel::Info);
        assert_eq!(action_label, None);
        assert_eq!(action_payload, None);
        assert_eq!(artifact, None);
        assert_eq!(layout, None);
        assert!(activate.is_none());
        assert!(!wire.contains("activate"));
        assert_eq!((duration_ms, key, image), (None, None, None));
        for field in ["duration_ms", "key", "image"] {
            assert!(!wire.contains(field), "{field} in {wire}");
        }
    }

    #[test]
    fn push_notification_with_activate_round_trips() {
        let request = RuntimeRequest::PushNotification {
            plugin_id: "qol-cli-sessions".to_string(),
            title: "lane".to_string(),
            body: "needs you".to_string(),
            level: NotificationLevel::Info,
            action_label: None,
            action_payload: None,
            artifact: None,
            layout: None,
            activate: Some(Box::new(DaemonRequest {
                action: "focus".to_string(),
                input: serde_json::json!({ "session": "kitty:42" }),
            })),
            duration_ms: None,
            key: None,
            image: None,
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains(r#""activate":{"action":"focus","input":{"session":"kitty:42"}}"#));

        let RuntimeRequest::PushNotification { activate, .. } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        let activate = activate.expect("activate survives the round trip");
        assert_eq!(activate.action, "focus");
        assert_eq!(activate.input["session"], "kitty:42");
    }

    #[test]
    fn push_notification_with_action_round_trips() {
        let request = RuntimeRequest::PushNotification {
            plugin_id: "plugin-shot".to_string(),
            title: "Recording saved".to_string(),
            body: "video file".to_string(),
            level: NotificationLevel::Info,
            action_label: Some("Open Folder".to_string()),
            action_payload: Some("/home/u/Videos/qol-shot.mp4".to_string()),
            artifact: None,
            layout: None,
            activate: None,
            duration_ms: None,
            key: None,
            image: None,
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"action_label\":\"Open Folder\""));
        assert!(wire.contains("\"action_payload\":\"/home/u/Videos/qol-shot.mp4\""));
        assert!(!wire.contains("layout"));

        let RuntimeRequest::PushNotification {
            action_label,
            action_payload,
            layout,
            ..
        } = serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(layout, None);
        assert_eq!(action_label.as_deref(), Some("Open Folder"));
        assert_eq!(
            action_payload.as_deref(),
            Some("/home/u/Videos/qol-shot.mp4")
        );
    }

    #[test]
    fn push_notification_with_artifact_round_trips() {
        let request = RuntimeRequest::PushNotification {
            plugin_id: "plugin-shot".to_string(),
            title: "Screenshot saved".to_string(),
            body: "shot.png".to_string(),
            level: NotificationLevel::Info,
            action_label: None,
            action_payload: None,
            artifact: Some("/home/u/Pictures/shot.png".to_string()),
            layout: None,
            activate: None,
            duration_ms: None,
            key: None,
            image: None,
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"artifact\":\"/home/u/Pictures/shot.png\""));

        let RuntimeRequest::PushNotification { artifact, .. } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(artifact.as_deref(), Some("/home/u/Pictures/shot.png"));
    }

    #[test]
    fn push_notification_defaults_body_and_level_when_missing() {
        let wire = r#"{"cmd":"push_notification","plugin_id":"plugin-foo","title":"Hi"}"#;
        let RuntimeRequest::PushNotification {
            body,
            level,
            action_label,
            action_payload,
            artifact,
            layout,
            activate,
            duration_ms,
            key,
            image,
            ..
        } = serde_json::from_str(wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(body, "");
        assert_eq!(level, NotificationLevel::Info);
        assert_eq!(action_label, None);
        assert_eq!(action_payload, None);
        assert_eq!(artifact, None);
        assert_eq!(layout, None);
        assert!(activate.is_none());
        assert_eq!((duration_ms, key, image), (None, None, None));
    }

    #[test]
    fn push_notification_with_meta_round_trips() {
        let cases = [
            (Some(0), Some("copy"), Some("/tmp/a.png")),
            (Some(2500), None, None),
            (None, Some("k"), None),
            (None, None, Some("/tmp/b.png")),
        ];
        for (duration_ms, key, image) in cases {
            let request = RuntimeRequest::PushNotification {
                plugin_id: "plugin-foo".to_string(),
                title: "t".to_string(),
                body: "b".to_string(),
                level: NotificationLevel::Warn,
                action_label: None,
                action_payload: None,
                artifact: None,
                layout: None,
                activate: None,
                duration_ms,
                key: key.map(str::to_string),
                image: image.map(str::to_string),
            };
            let wire = serde_json::to_string(&request).expect("serialize");
            assert_eq!(
                wire.contains("duration_ms"),
                duration_ms.is_some(),
                "{wire}"
            );
            assert_eq!(wire.contains("\"key\""), key.is_some(), "{wire}");
            assert_eq!(wire.contains("\"image\""), image.is_some(), "{wire}");

            let RuntimeRequest::PushNotification {
                duration_ms: parsed_duration,
                key: parsed_key,
                image: parsed_image,
                ..
            } = serde_json::from_str(&wire).expect("deserialize")
            else {
                panic!("variant mismatch");
            };
            assert_eq!(parsed_duration, duration_ms);
            assert_eq!(parsed_key.as_deref(), key);
            assert_eq!(parsed_image.as_deref(), image);
        }
    }

    #[test]
    fn notification_meta_defaults_and_skips_empty_fields() {
        assert_eq!(
            serde_json::to_string(&NotificationMeta::default()).unwrap(),
            "{}"
        );
        let meta: NotificationMeta = serde_json::from_str("{}").unwrap();
        assert_eq!(meta, NotificationMeta::default());
        let meta = NotificationMeta {
            duration_ms: Some(0),
            key: Some("k".to_string()),
            image: Some("/tmp/a.png".to_string()),
            activate_label: Some("Open".to_string()),
        };
        let wire = serde_json::to_string(&meta).unwrap();
        assert_eq!(
            serde_json::from_str::<NotificationMeta>(&wire).unwrap(),
            meta
        );
    }

    #[test]
    fn push_notification_with_layout_round_trips() {
        let request = RuntimeRequest::PushNotification {
            plugin_id: "qol-cli-sessions".to_string(),
            title: "lane".to_string(),
            body: "needs you".to_string(),
            level: NotificationLevel::Info,
            action_label: None,
            action_payload: None,
            artifact: None,
            layout: Some(NotificationLayout {
                anchor: Some("bottom-right".to_string()),
                width: Some(400.0),
                height: Some(84.0),
                style: Some("compact".to_string()),
                value: None,
            }),
            activate: None,
            duration_ms: None,
            key: None,
            image: None,
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"layout\":{\"anchor\":\"bottom-right\""));
        assert!(wire.contains("\"style\":\"compact\""));

        let RuntimeRequest::PushNotification { layout, .. } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(
            layout,
            Some(NotificationLayout {
                anchor: Some("bottom-right".to_string()),
                width: Some(400.0),
                height: Some(84.0),
                style: Some("compact".to_string()),
                value: None,
            })
        );
    }

    #[test]
    fn push_status_round_trips() {
        let request = RuntimeRequest::PushStatus {
            plugin_id: "plugin-foo".to_string(),
            status: serde_json::json!({ "state": "recording", "elapsed_s": 12 }),
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"cmd\":\"push_status\""));

        let RuntimeRequest::PushStatus { plugin_id, status } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(plugin_id, "plugin-foo");
        assert_eq!(
            status,
            serde_json::json!({ "state": "recording", "elapsed_s": 12 })
        );
    }

    #[test]
    fn push_queries_changed_round_trips() {
        let request = RuntimeRequest::PushQueriesChanged {
            plugin_id: "plugin-sound".to_string(),
            queries: vec!["volume".to_string(), "mute_status".to_string()],
        };
        let wire = serde_json::to_string(&request).expect("serialize");
        assert!(wire.contains("\"cmd\":\"push_queries_changed\""));

        let RuntimeRequest::PushQueriesChanged { plugin_id, queries } =
            serde_json::from_str(&wire).expect("deserialize")
        else {
            panic!("variant mismatch");
        };
        assert_eq!(plugin_id, "plugin-sound");
        assert_eq!(queries, ["volume", "mute_status"]);
    }

    #[test]
    fn push_ack_round_trips() {
        let cases = [
            (PushAck::Handled, "handled"),
            (
                PushAck::Error {
                    message: "unknown plugin".to_string(),
                },
                "error",
            ),
        ];
        for (ack, status) in cases {
            let wire = serde_json::to_string(&ack).expect("serialize");
            assert!(wire.contains(status), "status {status} in {wire}");
            let parsed: PushAck = serde_json::from_str(&wire).expect("deserialize");
            assert_eq!(
                serde_json::to_string(&parsed).unwrap(),
                wire,
                "round trip for {status}"
            );
        }
    }

    #[test]
    fn readiness_phase_serializes_in_snake_case() {
        for (phase, expected) in [
            (ReadinessPhase::Starting, "starting"),
            (ReadinessPhase::Warming, "warming"),
            (ReadinessPhase::Failed, "failed"),
        ] {
            assert_eq!(
                serde_json::to_string(&phase).unwrap(),
                format!("\"{expected}\"")
            );
        }
    }

    #[test]
    fn not_ready_round_trips_with_the_not_ready_tag() {
        let response = DaemonResponse::NotReady {
            phase: ReadinessPhase::Warming,
            detail: Some("ingesting transcripts 320/900".to_string()),
        };
        let wire = serde_json::to_string(&response).expect("serialize");
        assert!(wire.contains("\"status\":\"not_ready\""));
        assert!(wire.contains("\"phase\":\"warming\""));
        assert!(wire.contains("\"detail\":\"ingesting transcripts 320/900\""));
        let parsed: DaemonResponse = serde_json::from_str(&wire).expect("deserialize");
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            wire,
            "round trip for not_ready"
        );
    }

    #[test]
    fn not_ready_omits_a_missing_detail() {
        let response = DaemonResponse::NotReady {
            phase: ReadinessPhase::Starting,
            detail: None,
        };
        let wire = serde_json::to_string(&response).expect("serialize");
        assert_eq!(wire, "{\"status\":\"not_ready\",\"phase\":\"starting\"}");
    }

    #[test]
    fn notification_level_serializes_in_snake_case() {
        for (level, expected) in [
            (NotificationLevel::Info, "info"),
            (NotificationLevel::Warn, "warn"),
            (NotificationLevel::Error, "error"),
        ] {
            assert_eq!(
                serde_json::to_string(&level).unwrap(),
                format!("\"{expected}\"")
            );
        }
    }
}
