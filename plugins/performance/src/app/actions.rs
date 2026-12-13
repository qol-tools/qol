use std::collections::BTreeSet;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use qol_plugin_daemon::daemon::ReadResult;
use qol_plugin_daemon::notification::{Notification, NotificationLayout, NotificationLevel};
use qol_runtime::protocol::DaemonRequest;
use qol_sync::Mutex;
use serde_json::{json, Value};

use crate::apps::{self, AppRow};
use crate::host_change::{self, Applied, ChangeError, Plan, Undone};

use super::{notices, settings};

const OUTCOME_SHOWN_FOR: Duration = Duration::from_secs(10);
const CONFIRM_ACTION: &str = "confirm_turn_on";
const OPEN_SETTINGS_ACTION: &str = "open_settings";

static BUSY: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());

pub(super) enum Request {
    Lifecycle,
    Apps,
    OpenSettings,
    TurnOn(&'static AppRow),
    Confirm {
        app: &'static AppRow,
        digest: String,
    },
    TurnOff(&'static AppRow),
}

pub(super) fn handle(request: &DaemonRequest) -> ReadResult<()> {
    match parse(request) {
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

fn consent_key(app: &AppRow) -> String {
    format!("consent-{}", app.id)
}

fn parse(request: &DaemonRequest) -> Result<Request, String> {
    let input = &request.input;
    match request.action.as_str() {
        "ping" | "kill" => Ok(Request::Lifecycle),
        "apps" => Ok(Request::Apps),
        OPEN_SETTINGS_ACTION => Ok(Request::OpenSettings),
        "turn_on" => Ok(Request::TurnOn(app_input(input)?)),
        "turn_off" => Ok(Request::TurnOff(app_input(input)?)),
        CONFIRM_ACTION => Ok(Request::Confirm {
            app: app_input(input)?,
            digest: text(input, "digest")?.to_string(),
        }),
        other => Err(format!("unknown action `{other}`")),
    }
}

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("`{key}` is missing"))
}

fn app_input(input: &Value) -> Result<&'static AppRow, String> {
    let id = text(input, "app")?;
    apps::row(id).ok_or_else(|| format!("no app named `{id}`"))
}

fn run(request: Request) -> ReadResult<()> {
    match request {
        Request::Lifecycle => ReadResult::Handled,
        Request::Apps => ReadResult::HandledWithData(settings::app_rows(host_change::state)),
        Request::OpenSettings => match open_settings() {
            Ok(()) => ReadResult::Handled,
            Err(error) => {
                ReadResult::Error(format!("cannot open the Performance settings: {error}"))
            }
        },
        Request::TurnOn(app) => in_background(app, move || ask_consent(app)),
        Request::Confirm { app, digest } => in_background(app, move || turn_on(app, &digest)),
        Request::TurnOff(app) => in_background(app, move || turn_off(app)),
    }
}

fn open_settings() -> std::io::Result<()> {
    qol_apps::desktop_integration::open_plugin_settings_via_tray(crate::PLUGIN_ID)
}

struct Busy(&'static str);

impl Busy {
    fn take(app: &AppRow) -> Option<Busy> {
        let taken = BUSY.lock().insert(app.id);
        taken.then(|| Busy(app.id))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().remove(self.0);
    }
}

fn in_background(app: &'static AppRow, work: impl FnOnce() + Send + 'static) -> ReadResult<()> {
    let Some(busy) = Busy::take(app) else {
        return ReadResult::Error(format!("{} is already being changed", app.name));
    };
    let spawned = thread::Builder::new()
        .name(format!("performance-{}", app.id))
        .spawn(move || {
            work();
            drop(busy);
        });
    match spawned {
        Ok(_) => ReadResult::Handled,
        Err(error) => {
            ReadResult::Error(format!("cannot start the change for {}: {error}", app.name))
        }
    }
}

fn plugin_binary() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|error| format!("qol cannot find its own program to put in the launcher: {error}"))
}

fn ask_consent(app: &'static AppRow) {
    let notification = match plugin_binary() {
        Ok(binary) => match host_change::plan(app, &binary) {
            Ok(plan) => consent_toast(app, &plan),
            Err(error) => failure_toast(app, "turn on", &error),
        },
        Err(reason) => failure_toast(app, "turn on", &ChangeError::Failed(reason)),
    };
    notices::show(&notification);
}

fn turn_on(app: &'static AppRow, digest: &str) {
    let result = match plugin_binary() {
        Ok(binary) => host_change::apply(app, &binary, digest),
        Err(reason) => Err(ChangeError::Failed(reason)),
    };
    notices::show(&turned_on_toast(app, &result));
}

fn turn_off(app: &'static AppRow) {
    let result = host_change::undo(app);
    notices::show(&turned_off_toast(app, &result));
}

fn consent_body(name: &str, steps: &[String]) -> String {
    let steps: Vec<String> = steps.iter().map(|step| format!("- {step}")).collect();
    format!(
        "{}\nqol asks for your password once. A running {name} restarts, so a call in it ends.\n\
         Click here to turn it on, or dismiss this to leave it off.",
        steps.join("\n")
    )
}

fn consent_toast(app: &AppRow, plan: &Plan) -> Notification {
    Notification::new(
        format!("Turn on the faster path for {}?", app.name),
        consent_body(app.name, &plan.steps),
    )
    .level(NotificationLevel::Info)
    .layout(NotificationLayout::banner(None))
    .key(consent_key(app))
    .until_dismissed()
    .activate(DaemonRequest {
        action: CONFIRM_ACTION.into(),
        input: json!({ "app": app.id, "digest": plan.digest }),
    })
}

fn outcome(app: &AppRow, level: NotificationLevel, title: String, body: String) -> Notification {
    Notification::new(title, body)
        .level(level)
        .layout(NotificationLayout::banner(None))
        .key(consent_key(app))
        .stay(OUTCOME_SHOWN_FOR)
}

fn copies_words(count: usize) -> String {
    match count {
        1 => "A running copy".into(),
        count => format!("{count} running copies"),
    }
}

fn turned_on_toast(app: &AppRow, result: &Result<Applied, ChangeError>) -> Notification {
    let name = app.name;
    match result {
        Ok(Applied::Done) => outcome(
            app,
            NotificationLevel::Info,
            format!("{name} runs on the faster path"),
            format!("Every start of {name} now takes the faster path."),
        ),
        Ok(Applied::DoneAppsStillOld(copies)) => outcome(
            app,
            NotificationLevel::Warn,
            format!("{name} is set up, but needs a restart"),
            format!(
                "{} of {name} could not be restarted and still runs the usual way. Quit {name} \
                 and start it again.",
                copies_words(copies.len())
            ),
        ),
        Err(error) => failure_toast(app, "turn on", error),
    }
}

fn turned_off_toast(app: &AppRow, result: &Result<Undone, ChangeError>) -> Notification {
    let name = app.name;
    match result {
        Ok(Undone::Restored) => outcome(
            app,
            NotificationLevel::Info,
            format!("{name} starts the usual way again"),
            format!("What qol changed to start {name} on the faster path is gone."),
        ),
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

fn failure_toast(app: &AppRow, verb: &str, error: &ChangeError) -> Notification {
    let name = app.name;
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
    use crate::host_change::ChangeId;

    use super::*;

    fn discord() -> &'static AppRow {
        apps::row("discord").expect("the app table has Discord")
    }

    fn request(action: &str, input: Value) -> DaemonRequest {
        DaemonRequest {
            action: action.into(),
            input,
        }
    }

    fn plan() -> Plan {
        Plan {
            id: ChangeId { app: "discord" },
            steps: vec![
                "Move the Discord launcher aside.".into(),
                "Put qol's launcher in its place.".into(),
            ],
            restarts: Vec::new(),
            digest: "abc123".into(),
        }
    }

    #[test]
    fn every_action_the_daemon_knows_parses_to_its_request() {
        let app = json!({ "app": "discord" });
        let confirm = json!({ "app": "discord", "digest": "abc" });
        let cases = [
            ("ping", Value::Null, "lifecycle"),
            ("kill", Value::Null, "lifecycle"),
            ("apps", Value::Null, "apps"),
            ("open_settings", Value::Null, "open_settings"),
            ("turn_on", app.clone(), "turn_on"),
            ("turn_off", app, "turn_off"),
            ("confirm_turn_on", confirm, "confirm"),
        ];
        for (action, input, expected) in cases {
            let parsed = parse(&request(action, input)).unwrap_or_else(|error| {
                panic!("action {action:?} did not parse: {error}");
            });
            let kind = match parsed {
                Request::Lifecycle => "lifecycle",
                Request::Apps => "apps",
                Request::OpenSettings => "open_settings",
                Request::TurnOn(_) => "turn_on",
                Request::TurnOff(_) => "turn_off",
                Request::Confirm { .. } => "confirm",
            };
            assert_eq!(kind, expected, "action: {action:?}");
        }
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
                json!({ "app": "discord" }),
                "`digest` is missing",
            ),
            (
                "confirm_turn_on",
                json!({ "digest": "abc" }),
                "`app` is missing",
            ),
            ("claim", Value::Null, "unknown action `claim`"),
            ("", Value::Null, "unknown action ``"),
            ("PING", Value::Null, "unknown action `PING`"),
        ];
        for (action, input, reason) in cases {
            match parse(&request(action, input)) {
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
        assert!(matches!(&refused, ReadResult::Error(message) if message.contains("claim")));
    }

    #[test]
    fn the_consent_toast_lists_the_steps_and_a_click_confirms_the_plan() {
        let toast = consent_toast(discord(), &plan());

        assert_eq!(toast.title, "Turn on the faster path for Discord?");
        assert_eq!(toast.meta.key.as_deref(), Some("consent-discord"));
        assert_eq!(toast.meta.duration_ms, Some(0));
        for words in [
            "- Move the Discord launcher aside.",
            "- Put qol's launcher in its place.",
            "asks for your password once",
            "A running Discord restarts, so a call in it ends.",
        ] {
            assert!(toast.body.contains(words), "body: {}", toast.body);
        }
        let activate = toast.activate.expect("a click confirms the plan");
        assert_eq!(activate.action, CONFIRM_ACTION);
        assert_eq!(
            activate.input,
            json!({ "app": "discord", "digest": "abc123" })
        );
    }

    #[test]
    fn what_turning_on_ended_in_replaces_the_consent_toast_under_its_key() {
        let cases = [
            (Ok(Applied::Done), "Discord runs on the faster path", None),
            (
                Ok(Applied::DoneAppsStillOld(vec![CopyId {
                    pid: 1,
                    started: 2,
                }])),
                "Discord is set up, but needs a restart",
                Some("A running copy of Discord could not be restarted"),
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
            let toast = turned_on_toast(discord(), &result);

            assert_eq!(toast.title, title);
            assert_eq!(
                toast.meta.key.as_deref(),
                Some("consent-discord"),
                "{title}"
            );
            assert_eq!(
                toast.meta.duration_ms,
                Some(OUTCOME_SHOWN_FOR.as_millis() as u64),
                "{title}"
            );
            if let Some(words) = words {
                assert!(toast.body.contains(words), "body: {}", toast.body);
            }
        }
    }

    #[test]
    fn what_turning_off_ended_in_is_told_under_the_same_key() {
        let cases = [
            (
                Ok(Undone::Restored),
                "Discord starts the usual way again",
                None,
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
            let toast = turned_off_toast(discord(), &result);

            assert_eq!(toast.title, title);
            assert_eq!(
                toast.meta.key.as_deref(),
                Some("consent-discord"),
                "{title}"
            );
            if let Some(words) = words {
                assert!(toast.body.contains(words), "body: {}", toast.body);
            }
        }
    }

    #[test]
    fn a_failure_is_a_warning_and_a_success_is_not() {
        let failed = turned_on_toast(discord(), &Err(ChangeError::Failed("x".into())));
        let done = turned_on_toast(discord(), &Ok(Applied::Done));

        assert_eq!(failed.level, NotificationLevel::Warn);
        assert_eq!(done.level, NotificationLevel::Info);
    }

    #[test]
    fn no_toast_text_holds_an_em_dash() {
        let toasts = [
            consent_toast(discord(), &plan()),
            turned_on_toast(discord(), &Ok(Applied::Done)),
            turned_off_toast(discord(), &Ok(Undone::AlreadyGone)),
            failure_toast(discord(), "turn on", &ChangeError::Dismissed),
        ];
        for toast in toasts {
            assert!(!toast.title.contains('\u{2014}'), "title: {}", toast.title);
            assert!(!toast.body.contains('\u{2014}'), "body: {}", toast.body);
        }
    }

    #[test]
    fn one_change_per_app_runs_at_a_time() {
        let other = apps::APPS
            .iter()
            .find(|app| app.id != discord().id)
            .expect("the table has a second app");

        let first = Busy::take(discord());
        assert!(first.is_some());
        assert!(Busy::take(discord()).is_none());
        let second = Busy::take(other);
        assert!(second.is_some());
        drop(first);
        assert!(Busy::take(discord()).is_some());
    }
}
