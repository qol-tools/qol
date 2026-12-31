use super::{try_execute_action_with_input, ActionExecutionError};
use crate::plugins::{PluginUid, SharedPluginManager};
use qol_runtime::protocol::{NotificationLevel, NotificationMeta, ReadinessPhase};
use qol_runtime::{could_not, CouldNot};
use serde_json::Value;
use std::io;
use std::process::ExitStatus;

const FAILED_KEY: &str = "press-failed";
const UNKNOWN: &str = "run the hotkey";

pub(crate) fn press(
    plugin_manager: &SharedPluginManager,
    plugin_uid: &PluginUid,
    action_id: &str,
    input: Value,
) {
    let plugin_id = plugin_manager
        .lock()
        .identity_index()
        .display_for(plugin_uid)
        .map(|display| display.id.as_str().to_owned());
    let Some(plugin_id) = plugin_id else {
        let failure = could_not(UNKNOWN)
            .because("Its plugin is not installed")
            .logged(format!("no plugin with uid {}", plugin_uid.as_str()));
        if starts_a_press(&input) {
            show(None, &failure);
        }
        return;
    };
    press_plugin(plugin_manager, &plugin_id, action_id, input);
}

pub(crate) fn press_plugin(
    plugin_manager: &SharedPluginManager,
    plugin_id: &str,
    action_id: &str,
    input: Value,
) {
    let told = starts_a_press(&input);
    let Err(error) = try_execute_action_with_input(plugin_manager, plugin_id, action_id, input)
    else {
        return;
    };
    if !told {
        log::debug!("{plugin_id}::{action_id} still fails while its key is held: {error}");
        return;
    }
    show(
        Some(plugin_id),
        &explain(&attempt(plugin_id, action_id), &error),
    );
}

pub(super) fn report_exit(plugin_id: &str, action_id: &str, ended: io::Result<ExitStatus>) {
    let Ok(status) = ended else {
        return;
    };
    if status.success() {
        return;
    }
    let failure = could_not(attempt(plugin_id, action_id))
        .logged(format!("{plugin_id}::{action_id} ended with {status}"));
    show(Some(plugin_id), &failure);
}

fn starts_a_press(input: &Value) -> bool {
    input
        .get("phase")
        .and_then(Value::as_str)
        .is_none_or(|phase| phase == "start")
}

fn attempt(plugin_id: &str, action_id: &str) -> String {
    crate::plugins::action_label(plugin_id, action_id)
        .map_or_else(|| UNKNOWN.to_string(), |label| format!("run \"{label}\""))
}

fn explain(attempt: &str, error: &ActionExecutionError) -> CouldNot {
    let failure = could_not(attempt).logged(error);
    match error {
        ActionExecutionError::PluginNotFound(_) => failure.because("Its plugin is not running"),
        ActionExecutionError::InvalidActionId(_)
        | ActionExecutionError::MissingActionMapping { .. } => {
            failure.because("The plugin no longer has this action. Pick another one in Hotkeys")
        }
        ActionExecutionError::DaemonNotReady {
            phase: ReadinessPhase::Starting | ReadinessPhase::Warming,
            ..
        } => failure.because("It is still starting. Try again in a moment"),
        ActionExecutionError::ActionRejected(reason) if CouldNot::is_told(reason) => {
            failure.because(reason)
        }
        ActionExecutionError::ActionRejected(_)
        | ActionExecutionError::DaemonNotReady {
            phase: ReadinessPhase::Failed,
            ..
        }
        | ActionExecutionError::RuntimeCommandEscapesPluginDir { .. }
        | ActionExecutionError::RuntimeCommandNotFound { .. }
        | ActionExecutionError::NoExecutionTarget { .. }
        | ActionExecutionError::SpawnFailed(_) => failure,
    }
}

fn show(plugin_id: Option<&str>, failure: &CouldNot) {
    crate::surfaces::show_plugin_notification(
        plugin_id,
        failure.title(),
        failure.detail(),
        NotificationLevel::Warn,
        None,
        None,
        None,
        None,
        NotificationMeta {
            key: Some(FAILED_KEY.to_string()),
            ..NotificationMeta::default()
        },
    );
}

#[cfg(test)]
mod tests {
    use super::{explain, starts_a_press, ActionExecutionError, ReadinessPhase, Value};
    use crate::plugins::PluginId;
    use serde_json::json;

    #[test]
    fn a_failed_press_says_what_failed_and_why_in_plain_words() {
        let not_ready = |phase| ActionExecutionError::DaemonNotReady {
            phase,
            detail: Some("socket 7".to_string()),
        };
        let cases = [
            (
                ActionExecutionError::PluginNotFound(PluginId::new("qol-sound")),
                "Could not run \"Mute\". Its plugin is not running.",
            ),
            (
                ActionExecutionError::MissingActionMapping {
                    plugin_id: PluginId::new("qol-sound"),
                    action_id: "mute".to_string(),
                },
                "Could not run \"Mute\". The plugin no longer has this action. Pick another one in Hotkeys.",
            ),
            (
                not_ready(ReadinessPhase::Starting),
                "Could not run \"Mute\". It is still starting. Try again in a moment.",
            ),
            (
                not_ready(ReadinessPhase::Failed),
                "Could not run \"Mute\". Try again.",
            ),
            (
                ActionExecutionError::ActionRejected("os error 2".to_string()),
                "Could not run \"Mute\". Try again.",
            ),
            (
                ActionExecutionError::ActionRejected(
                    "Could not mute the sound. No speaker is connected.".to_string(),
                ),
                "Could not mute the sound. No speaker is connected.",
            ),
            (
                ActionExecutionError::SpawnFailed("exec format error".to_string()),
                "Could not run \"Mute\". Try again.",
            ),
        ];
        for (error, text) in cases {
            assert_eq!(explain("run \"Mute\"", &error).to_string(), text);
        }
    }

    #[test]
    fn a_held_key_is_told_about_once() {
        let cases = [
            (Value::Null, true),
            (json!({ "phase": "start" }), true),
            (json!({ "phase": "heartbeat" }), false),
            (json!({ "phase": "stop" }), false),
            (json!({ "phase": "cancel" }), false),
        ];
        for (input, told) in cases {
            assert_eq!(starts_a_press(&input), told, "{input}");
        }
    }
}
