use std::collections::BTreeSet;
use std::path::PathBuf;
use std::thread;

use qol_plugin_daemon::daemon::ReadResult;
use qol_plugin_daemon::notification::{Notification, NotificationLevel};
use qol_runtime::could_not;
use qol_runtime::protocol::DaemonRequest;
use qol_sync::Mutex;
use serde_json::Value;

use crate::apps::{self, AppRow};
use crate::host_change::{self, Applied, ChangeError, Undone};

use super::picker::{self, Look};
use super::{notices, settings};

const OPEN_SETTINGS_ACTION: &str = "open_settings";

static BUSY: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub(super) enum Request {
    Lifecycle,
    Shutdown,
    Theme(Look),
    Apps,
    OpenSettings,
    TurnOn(AppRow),
    TurnOff(AppRow),
}

pub(super) fn handle(request: &DaemonRequest) -> ReadResult<()> {
    match parse(request, apps::row) {
        Ok(request) => run(request),
        Err(message) => ReadResult::Error(message),
    }
}

pub(super) fn open_settings_request() -> DaemonRequest {
    DaemonRequest {
        action: OPEN_SETTINGS_ACTION.into(),
        input: Value::Null,
    }
}

fn change_key(app: &AppRow) -> String {
    format!("change-{}", app.id)
}

fn parse(
    request: &DaemonRequest,
    find: impl Fn(&str) -> Option<AppRow>,
) -> Result<Request, String> {
    if let Some(look) = theme_look(&request.action) {
        return Ok(Request::Theme(look));
    }
    let input = &request.input;
    match request.action.as_str() {
        "ping" | "reload" => Ok(Request::Lifecycle),
        "kill" => Ok(Request::Shutdown),
        "apps" => Ok(Request::Apps),
        OPEN_SETTINGS_ACTION => Ok(Request::OpenSettings),
        "turn_on" => Ok(Request::TurnOn(app_input(input, find)?)),
        "turn_off" => Ok(Request::TurnOff(app_input(input, find)?)),
        other => Err(format!("unknown action `{other}`")),
    }
}

fn theme_look(action: &str) -> Option<Look> {
    let (native, accent) = qol_plugin_daemon::daemon::theme_override_args(action)?;
    Some((native.map(str::to_owned), accent.map(str::to_owned)))
}

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("`{key}` is missing"))
}

fn app_input(input: &Value, find: impl Fn(&str) -> Option<AppRow>) -> Result<AppRow, String> {
    let id = text(input, "app")?;
    find(id).ok_or_else(|| format!("no app named `{id}`"))
}

fn run(request: Request) -> ReadResult<()> {
    match request {
        Request::Lifecycle => ReadResult::Handled,
        Request::Shutdown => ReadResult::Command(()),
        Request::Theme(look) => {
            picker::follow_look(look);
            ReadResult::Handled
        }
        Request::Apps => ReadResult::HandledWithData(settings::listing()),
        Request::OpenSettings => match open_settings() {
            Ok(()) => ReadResult::Handled,
            Err(error) => {
                ReadResult::Error(format!("cannot open the Performance settings: {error}"))
            }
        },
        Request::TurnOn(app) => in_background(app, turn_on),
        Request::TurnOff(app) => in_background(app, turn_off),
    }
}

fn open_settings() -> std::io::Result<()> {
    qol_apps::desktop_integration::open_plugin_settings_via_tray(crate::PLUGIN_ID)
}

struct Busy(String);

impl Busy {
    fn take(app: &AppRow) -> Option<Busy> {
        let taken = BUSY.lock().insert(app.id.clone());
        taken.then(|| Busy(app.id.clone()))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().remove(&self.0);
    }
}

fn in_background(app: AppRow, work: impl FnOnce(AppRow) + Send + 'static) -> ReadResult<()> {
    let Some(busy) = Busy::take(&app) else {
        return ReadResult::Error(format!("{} is already being changed", app.name));
    };
    let name = app.name.clone();
    let spawned = thread::Builder::new()
        .name(format!("performance-{}", app.id))
        .spawn(move || {
            work(app);
            settings::invalidate_listing();
            drop(busy);
        });
    match spawned {
        Ok(_) => ReadResult::Handled,
        Err(error) => ReadResult::Error(format!("cannot start the change for {name}: {error}")),
    }
}

fn plugin_binary() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|error| format!("qol cannot find its own program to put in the launcher: {error}"))
}

fn turn_on(app: AppRow) {
    let result = match plugin_binary() {
        Ok(binary) => host_change::apply(&app, &binary),
        Err(reason) => Err(ChangeError::Failed(reason)),
    };
    notices::show(&turned_on_toast(&app, &result));
}

fn turn_off(app: AppRow) {
    let result = host_change::undo(&app);
    notices::show(&turned_off_toast(&app, &result));
}

fn outcome(app: &AppRow, level: NotificationLevel, title: String, body: String) -> Notification {
    Notification::new(title, body)
        .level(level)
        .key(change_key(app))
}

fn copies_words(count: usize) -> String {
    match count {
        1 => "a running copy".into(),
        count => format!("{count} running copies"),
    }
}

fn turned_on_toast(app: &AppRow, result: &Result<Applied, ChangeError>) -> Notification {
    let name = &app.name;
    match result {
        Ok(Applied::Done) => outcome(
            app,
            NotificationLevel::Info,
            format!("GPU capture enabled for {name}"),
            format!("Use the usual {name} launcher to start with GPU capture."),
        ),
        Ok(Applied::DoneAppsStillOld(copies)) => outcome(
            app,
            NotificationLevel::Warn,
            format!("{name} is set up, but needs a restart"),
            format!(
                "Could not restart {} of {name}. Quit {name} and start it again.",
                copies_words(copies.len())
            ),
        ),
        Ok(Applied::LeftInBackground(_)) => outcome(
            app,
            NotificationLevel::Info,
            format!("GPU capture starts with {name}'s next start"),
            format!(
                "{name} runs in the background, so qol left it running. It uses GPU capture the \
                 next time it starts."
            ),
        ),
        Ok(Applied::ReopenFailed(reason)) => reopen_failed(app, "enabled", reason),
        Err(error) => failure_toast(app, "turn on", error),
    }
}

fn turned_off_toast(app: &AppRow, result: &Result<Undone, ChangeError>) -> Notification {
    let name = &app.name;
    match result {
        Ok(Undone::Restored(Applied::Done)) => outcome(
            app,
            NotificationLevel::Info,
            format!("GPU capture disabled for {name}"),
            format!("{name} will use its usual screen capture method."),
        ),
        Ok(Undone::Restored(Applied::DoneAppsStillOld(copies))) => outcome(
            app,
            NotificationLevel::Warn,
            format!("Restart {name} to finish turning off GPU capture"),
            format!(
                "Could not restart {} of {name}. Quit {name} and open it again.",
                copies_words(copies.len())
            ),
        ),
        Ok(Undone::Restored(Applied::LeftInBackground(_))) => outcome(
            app,
            NotificationLevel::Info,
            format!("GPU capture stops with {name}'s next start"),
            format!(
                "{name} runs in the background, so qol left it running. It uses its usual \
                 capture the next time it starts."
            ),
        ),
        Ok(Undone::Restored(Applied::ReopenFailed(reason))) => reopen_failed(app, "disabled", reason),
        Ok(Undone::LeftUserChange(why)) => outcome(
            app,
            NotificationLevel::Warn,
            format!("{name} was left as it is"),
            format!(
                "Something else changed qol's launcher for {name} ({why}), so qol did not remove it."
            ),
        ),
        Ok(Undone::AlreadyGone) => outcome(
            app,
            NotificationLevel::Info,
            format!("{name} was already off"),
            format!("There was nothing of qol's to remove for {name}."),
        ),
        Err(error) => failure_toast(app, "turn off", error),
    }
}

fn reopen_failed(app: &AppRow, state: &str, reason: &str) -> Notification {
    let name = &app.name;
    outcome(
        app,
        NotificationLevel::Warn,
        format!("GPU capture {state} for {name}"),
        could_not(format!("reopen {name}"))
            .logged(reason)
            .because("Open it again")
            .into(),
    )
}

fn failure_toast(app: &AppRow, verb: &str, error: &ChangeError) -> Notification {
    let name = &app.name;
    let (title, body) = match error {
        ChangeError::Dismissed => (
            format!("{name} was not changed"),
            "You closed the password prompt, so nothing changed.".to_string(),
        ),
        ChangeError::Unavailable(why) | ChangeError::Refused(why) | ChangeError::Failed(why) => (
            format!("Could not {verb} the faster path for {name}"),
            why.clone(),
        ),
    };
    outcome(app, NotificationLevel::Warn, title, body)
}

#[cfg(test)]
mod tests {
    use crate::apps::CopyId;

    use super::*;
    use serde_json::json;

    fn find(id: &str) -> Option<AppRow> {
        [AppRow::discord(), AppRow::slack()]
            .into_iter()
            .find(|app| app.id == id)
    }

    fn request(action: &str, input: Value) -> DaemonRequest {
        DaemonRequest {
            action: action.into(),
            input,
        }
    }

    #[test]
    fn every_action_the_daemon_knows_parses_to_its_request() {
        let app = json!({ "app": "discord" });
        let cases = [
            ("ping", Value::Null, "lifecycle"),
            ("kill", Value::Null, "shutdown"),
            ("reload", Value::Null, "lifecycle"),
            ("theme slate amber", Value::Null, "theme"),
            ("apps", Value::Null, "apps"),
            ("open_settings", Value::Null, "open_settings"),
            ("turn_on", app.clone(), "turn_on"),
            ("turn_off", app, "turn_off"),
        ];
        for (action, input, expected) in cases {
            let parsed = parse(&request(action, input), find).unwrap_or_else(|error| {
                panic!("action {action:?} did not parse: {error}");
            });
            let kind = match parsed {
                Request::Lifecycle => "lifecycle",
                Request::Shutdown => "shutdown",
                Request::Theme(_) => "theme",
                Request::Apps => "apps",
                Request::OpenSettings => "open_settings",
                Request::TurnOn(_) => "turn_on",
                Request::TurnOff(_) => "turn_off",
            };
            assert_eq!(kind, expected, "action: {action:?}");
        }
    }

    #[test]
    fn a_theme_line_carries_the_look_the_tray_chose() {
        let cases = [
            ("theme", Some((None, None))),
            ("theme slate amber", Some((Some("slate"), Some("amber")))),
            ("theme bone -", Some((Some("bone"), None))),
            ("theme - amber", Some((None, Some("amber")))),
            ("themes", None),
            ("turn_on", None),
        ];
        for (action, expected) in cases {
            let expected = expected
                .map(|(native, accent)| (native.map(str::to_owned), accent.map(str::to_owned)));
            assert_eq!(theme_look(action), expected, "action: {action:?}");
        }
    }

    #[test]
    fn a_turn_on_carries_the_app_it_names() {
        let Ok(Request::TurnOn(app)) = parse(&request("turn_on", json!({ "app": "slack" })), find)
        else {
            panic!("turn_on did not parse");
        };

        assert_eq!(app, AppRow::slack());
    }

    #[test]
    fn a_request_with_a_missing_or_wrong_input_is_refused_with_its_reason() {
        let cases = [
            ("turn_on", Value::Null, "`app` is missing"),
            ("turn_on", json!({ "app": "" }), "`app` is missing"),
            ("turn_on", json!({ "app": 3 }), "`app` is missing"),
            ("turn_off", json!({ "app": "nope" }), "no app named `nope`"),
            (
                "confirm_turn_on",
                json!({ "app": "discord", "digest": "abc" }),
                "unknown action `confirm_turn_on`",
            ),
            ("claim", Value::Null, "unknown action `claim`"),
            ("", Value::Null, "unknown action ``"),
            ("PING", Value::Null, "unknown action `PING`"),
        ];
        for (action, input, reason) in cases {
            match parse(&request(action, input), find) {
                Err(message) => assert_eq!(message, reason, "action: {action:?}"),
                Ok(_) => panic!("action {action:?} should be refused"),
            }
        }
    }

    #[test]
    fn the_daemon_answers_lifecycle_actions_and_refuses_the_rest() {
        let handled = handle(&request("ping", Value::Null));
        let refused = handle(&request("claim", Value::Null));

        assert!(matches!(handled, ReadResult::Handled));
        assert!(matches!(
            handle(&request("kill", Value::Null)),
            ReadResult::Command(())
        ));
        assert!(matches!(&refused, ReadResult::Error(message) if message.contains("claim")));
    }

    #[test]
    fn what_turning_on_ended_in_is_told_under_the_apps_change_key() {
        let app = AppRow::discord();
        let cases = [
            (Ok(Applied::Done), "GPU capture enabled for Discord", None),
            (
                Ok(Applied::DoneAppsStillOld(vec![CopyId {
                    pid: 1,
                    started: 2,
                }])),
                "Discord is set up, but needs a restart",
                Some("Could not restart a running copy of Discord"),
            ),
            (
                Ok(Applied::DoneAppsStillOld(vec![
                    CopyId { pid: 1, started: 2 },
                    CopyId { pid: 3, started: 4 },
                ])),
                "Discord is set up, but needs a restart",
                Some("2 running copies of Discord"),
            ),
            (
                Ok(Applied::LeftInBackground(vec![CopyId {
                    pid: 1,
                    started: 2,
                }])),
                "GPU capture starts with Discord's next start",
                Some(
                    "Discord runs in the background, so qol left it running. It uses GPU \
                     capture the next time it starts.",
                ),
            ),
            (
                Err(ChangeError::Dismissed),
                "Discord was not changed",
                Some("closed the password prompt"),
            ),
            (
                Err(ChangeError::Refused("the plan changed".into())),
                "Could not turn on the faster path for Discord",
                Some("the plan changed"),
            ),
            (
                Err(ChangeError::Unavailable("dpkg is missing".into())),
                "Could not turn on the faster path for Discord",
                Some("dpkg is missing"),
            ),
            (
                Err(ChangeError::Failed("the script failed".into())),
                "Could not turn on the faster path for Discord",
                Some("the script failed"),
            ),
        ];
        for (result, title, words) in cases {
            let toast = turned_on_toast(&app, &result);

            assert_eq!(toast.title, title);
            assert_eq!(toast.meta.key.as_deref(), Some("change-discord"), "{title}");
            assert_eq!(toast.layout, None, "{title}");
            assert_eq!(toast.meta.duration_ms, None, "{title}");
            if let Some(words) = words {
                assert!(toast.body.contains(words), "body: {}", toast.body);
            }
        }
    }

    #[test]
    fn what_turning_off_ended_in_is_told_under_the_same_key() {
        let app = AppRow::discord();
        let cases = [
            (
                Ok(Undone::Restored(Applied::Done)),
                "GPU capture disabled for Discord",
                None,
            ),
            (
                Ok(Undone::Restored(Applied::DoneAppsStillOld(vec![CopyId {
                    pid: 7,
                    started: 1,
                }]))),
                "Restart Discord to finish turning off GPU capture",
                Some("Quit Discord and open it again"),
            ),
            (
                Ok(Undone::Restored(Applied::LeftInBackground(vec![CopyId {
                    pid: 7,
                    started: 1,
                }]))),
                "GPU capture stops with Discord's next start",
                Some(
                    "Discord runs in the background, so qol left it running. It uses its usual \
                     capture the next time it starts.",
                ),
            ),
            (
                Ok(Undone::Restored(Applied::ReopenFailed("failed".into()))),
                "GPU capture disabled for Discord",
                Some("Could not reopen Discord. Open it again."),
            ),
            (
                Ok(Undone::LeftUserChange("the file differs".into())),
                "Discord was left as it is",
                Some("the file differs"),
            ),
            (Ok(Undone::AlreadyGone), "Discord was already off", None),
            (Err(ChangeError::Dismissed), "Discord was not changed", None),
            (
                Err(ChangeError::Failed("no root".into())),
                "Could not turn off the faster path for Discord",
                Some("no root"),
            ),
        ];
        for (result, title, words) in cases {
            let toast = turned_off_toast(&app, &result);

            assert_eq!(toast.title, title);
            assert_eq!(toast.meta.key.as_deref(), Some("change-discord"), "{title}");
            if let Some(words) = words {
                assert!(toast.body.contains(words), "body: {}", toast.body);
            }
        }
    }

    #[test]
    fn a_failure_is_a_warning_and_a_success_is_not() {
        let app = AppRow::discord();
        let failed = turned_on_toast(&app, &Err(ChangeError::Failed("x".into())));
        let done = turned_on_toast(&app, &Ok(Applied::Done));
        let background = turned_on_toast(&app, &Ok(Applied::LeftInBackground(Vec::new())));

        assert_eq!(failed.level, NotificationLevel::Warn);
        assert_eq!(done.level, NotificationLevel::Info);
        assert_eq!(background.level, NotificationLevel::Info);
    }

    #[test]
    fn no_toast_text_holds_an_em_dash() {
        let app = AppRow::discord();
        let toasts = [
            turned_on_toast(&app, &Ok(Applied::Done)),
            turned_on_toast(&app, &Ok(Applied::LeftInBackground(Vec::new()))),
            turned_off_toast(
                &app,
                &Ok(Undone::Restored(Applied::LeftInBackground(Vec::new()))),
            ),
            turned_off_toast(&app, &Ok(Undone::AlreadyGone)),
            failure_toast(&app, "turn on", &ChangeError::Dismissed),
        ];
        for toast in toasts {
            assert!(!toast.title.contains('\u{2014}'), "title: {}", toast.title);
            assert!(!toast.body.contains('\u{2014}'), "body: {}", toast.body);
        }
    }

    #[test]
    fn one_change_per_app_runs_at_a_time() {
        let discord = AppRow::discord();
        let other = AppRow::slack();

        let first = Busy::take(&discord);
        assert!(first.is_some());
        assert!(Busy::take(&discord).is_none());
        let second = Busy::take(&other);
        assert!(second.is_some());
        drop(first);
        assert!(Busy::take(&discord).is_some());
    }
}
