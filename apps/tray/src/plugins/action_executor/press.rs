use super::Ran;
use super::{run_action, ActionExecutionError};
use crate::plugins::{PluginUid, SharedPluginManager};
use qol_plugin_api::manifest::{ActionResult, Seen};
use qol_runtime::protocol::{
    DaemonRequest, NotificationLayout, NotificationLevel, NotificationMeta, Opens, ReadinessPhase,
    Told,
};
use qol_runtime::{could_not, CouldNot};
use serde_json::Value;
use std::io;
use std::process::ExitStatus;
use std::sync::mpsc::channel;
use std::time::Duration;

const FAILED_KEY: &str = "press-failed";
const RESULT_KEY: &str = "press-result";
const RESULT_SHOWN_MS: u64 = 2500;
const KEYS_WAIT: Duration = Duration::from_millis(400);
const UNFINISHED: &str = "Started, not finished yet";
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
    if input.get("phase").is_some() {
        press_plugin(plugin_manager, &plugin_id, action_id, input);
        return;
    }
    let (plugin_manager, action_id) = (plugin_manager.clone(), action_id.to_owned());
    wait_briefly(move || press_plugin(&plugin_manager, &plugin_id, &action_id, input));
}

fn wait_briefly(run: impl FnOnce() + Send + 'static) {
    let (ended, end) = channel::<()>();
    std::thread::spawn(move || {
        run();
        drop(ended);
    });
    let _ = end.recv_timeout(KEYS_WAIT);
}

pub(crate) fn press_plugin(
    plugin_manager: &SharedPluginManager,
    plugin_id: &str,
    action_id: &str,
    input: Value,
) {
    let first = starts_a_press(&input);
    let error = match run_action(plugin_manager, plugin_id, action_id, input) {
        Ok(ran) => return tell(plugin_manager, plugin_id, ran, first),
        Err(error) => error,
    };
    if !first {
        log::debug!("{plugin_id}::{action_id} still fails while its key is held: {error}");
        return;
    }
    show(
        Some(plugin_id),
        &explain(&attempt(plugin_id, action_id), &error),
    );
}

pub(crate) fn run_told(
    plugin_manager: &SharedPluginManager,
    plugin_id: &str,
    action_id: &str,
    input: Value,
) -> Result<Option<Value>, ActionExecutionError> {
    let ran = run_action(plugin_manager, plugin_id, action_id, input)?;
    let data = ran.data.clone();
    tell(plugin_manager, plugin_id, ran, true);
    Ok(data)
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

fn tell(plugin_manager: &SharedPluginManager, plugin_id: &str, ran: Ran, first: bool) {
    let result = plugin_manager
        .lock()
        .get(plugin_id)
        .and_then(|plugin| plugin.manifest.action_result(&ran.action_id));
    let Some(card) = card(ran.told.unwrap_or_else(Told::done), result, first) else {
        return;
    };
    let layout = card
        .opens
        .is_none()
        .then(|| NotificationLayout::banner(card.value.as_deref()));
    let shown_ms = card.opens.is_none().then_some(RESULT_SHOWN_MS);
    let (activate, activate_label) = card
        .opens
        .map(|opens| {
            (
                DaemonRequest {
                    action: opens.action,
                    input: Value::Null,
                },
                opens.label,
            )
        })
        .unzip();
    crate::surfaces::show_plugin_notification(
        Some(plugin_id),
        &card.title,
        card.body,
        NotificationLevel::Info,
        None,
        None,
        layout,
        activate.as_ref(),
        NotificationMeta {
            key: Some(RESULT_KEY.to_string()),
            duration_ms: shown_ms,
            activate_label,
            ..NotificationMeta::default()
        },
    );
}

#[derive(Debug, Default, PartialEq)]
struct Card {
    title: String,
    body: &'static str,
    value: Option<String>,
    opens: Option<Opens>,
}

fn card(told: Told, result: Option<ActionResult>, first: bool) -> Option<Card> {
    let on_screen = result
        .as_ref()
        .is_some_and(|result| result.seen != Seen::Hidden);
    match told {
        Told::Nothing { text } => Some(Card {
            title: text,
            ..Card::default()
        }),
        Told::Done { .. } | Told::Sent if on_screen => None,
        Told::Done { text, value, opens } => {
            let title = text.or_else(|| Some(result.filter(|_| first)?.done))?;
            Some(Card {
                title,
                value,
                opens,
                ..Card::default()
            })
        }
        Told::Sent => Some(Card {
            title: result.filter(|_| first)?.name,
            body: UNFINISHED,
            ..Card::default()
        }),
    }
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
        ActionExecutionError::SwitchStateUnknown { .. } => {
            failure.because("The plugin does not know whether it is on or off")
        }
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
    use super::{
        card, explain, starts_a_press, ActionExecutionError, ActionResult, Card, ReadinessPhase,
        Seen, Told, Value,
    };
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
                ActionExecutionError::SwitchStateUnknown {
                    plugin_id: PluginId::new("qol-sound"),
                    action_id: "mute".to_string(),
                },
                "Could not run \"Mute\". The plugin does not know whether it is on or off.",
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

    fn shown(title: &str) -> Option<Card> {
        Some(Card {
            title: title.to_string(),
            ..Card::default()
        })
    }

    fn clear(seen: Seen) -> Option<ActionResult> {
        Some(ActionResult {
            seen,
            name: "Clear copies".to_string(),
            done: "Cleared copies".to_string(),
        })
    }

    #[test]
    fn a_result_nobody_can_see_is_told_once() {
        let hidden = || clear(Seen::Hidden);
        let on_screen = || clear(Seen::OnScreen);
        let started = Some(Card {
            title: "Clear copies".to_string(),
            body: super::UNFINISHED,
            ..Card::default()
        });
        let with_value = Some(Card {
            title: "Volume 45%".to_string(),
            value: Some("45%".to_string()),
            ..Card::default()
        });
        let cases = [
            (Told::done(), hidden(), true, shown("Cleared copies")),
            (Told::done(), hidden(), false, None),
            (Told::done(), on_screen(), true, None),
            (Told::done(), clear(Seen::IfFound), true, None),
            (
                Told::nothing("No copies"),
                clear(Seen::IfFound),
                true,
                shown("No copies"),
            ),
            (Told::done(), None, true, None),
            (
                Told::says("Cleared 12"),
                hidden(),
                true,
                shown("Cleared 12"),
            ),
            (
                Told::says("Cleared 12"),
                hidden(),
                false,
                shown("Cleared 12"),
            ),
            (Told::says("Cleared 12"), on_screen(), true, None),
            (Told::says("Cleared 12"), None, true, shown("Cleared 12")),
            (
                Told::shows("Volume 45%", "45%"),
                hidden(),
                false,
                with_value,
            ),
            (
                Told::nothing("No copies"),
                hidden(),
                true,
                shown("No copies"),
            ),
            (
                Told::nothing("No copies"),
                on_screen(),
                true,
                shown("No copies"),
            ),
            (Told::Sent, hidden(), true, started),
            (Told::Sent, hidden(), false, None),
            (Told::Sent, on_screen(), true, None),
            (Told::Sent, None, true, None),
        ];
        for (told, result, first, expected) in cases {
            let case = format!("{told:?} {result:?} first={first}");
            assert_eq!(card(told, result, first), expected, "{case}");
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
