use std::sync::mpsc::Sender;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};
use qol_runtime::protocol::DaemonRequest;
use qol_terminal_sessions::SessionId;

use crate::ui::notify::{FOCUS_ACTION, REOPEN_ACTION, SWITCHBOARD_ACTION};

pub const CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

#[derive(Debug)]
pub enum Command {
    Open,
    NextAttention,
    Focus(SessionId),
    Reopen(String),
    Snapshot,
    Kill,
    Theme {
        native: Option<String>,
        accent: Option<String>,
    },
}

fn parse_request(request: &DaemonRequest) -> ReadResult<Command> {
    if request.action == REOPEN_ACTION {
        return match request.input["park"].as_str() {
            Some(park) => ReadResult::Command(Command::Reopen(park.to_owned())),
            None => ReadResult::Error("reopen requires a park id".to_owned()),
        };
    }
    if request.action != FOCUS_ACTION {
        return parse_command(&request.action);
    }
    match serde_json::from_value(request.input["session"].clone()) {
        Ok(session) => ReadResult::Command(Command::Focus(session)),
        Err(error) => ReadResult::Error(format!("focus requires a session: {error}")),
    }
}

fn parse_command(cmd: &str) -> ReadResult<Command> {
    if cmd == "theme" || cmd.starts_with("theme ") {
        let rest = &cmd[5..];
        let mut tokens = rest.split_whitespace().take(2);
        let native = tokens.next().filter(|t| *t != "-").map(str::to_string);
        let accent = tokens.next().filter(|t| *t != "-").map(str::to_string);
        return ReadResult::Command(Command::Theme { native, accent });
    }
    match cmd {
        "ping" => ReadResult::Handled,
        "open" => ReadResult::Command(Command::Open),
        "next" => ReadResult::Command(Command::NextAttention),
        "snapshot" => ReadResult::Command(Command::Snapshot),
        "kill" => ReadResult::Command(Command::Kill),
        SWITCHBOARD_ACTION => {
            open_switchboard();
            ReadResult::Handled
        }
        "switchboard_claude_models" => ReadResult::HandledWithData(model_select_options("claude")),
        "switchboard_claude_efforts" => {
            let cfg = crate::config::load();
            ReadResult::HandledWithData(effort_select_options("claude", cfg.switchboard_model()))
        }
        "switchboard_pi_models" => ReadResult::HandledWithData(model_select_options("pi")),
        "switchboard_pi_efforts" => {
            let cfg = crate::config::load();
            let model = cfg
                .switchboard_pi_model()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    qol_sessions_engine::switchboard::default_model_for_harness(Some("pi"))
                });
            ReadResult::HandledWithData(effort_select_options("pi", &model))
        }
        "switchboard_agy_models" => ReadResult::HandledWithData(model_select_options("agy")),
        "switchboard_agy_efforts" => {
            let cfg = crate::config::load();
            let model = cfg
                .switchboard_agy_model()
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    qol_sessions_engine::switchboard::default_model_for_harness(Some("agy"))
                });
            ReadResult::HandledWithData(effort_select_options("agy", &model))
        }
        _ => ReadResult::Fallback,
    }
}

fn model_select_options(harness: &str) -> serde_json::Value {
    let options: Vec<serde_json::Value> = qol_sessions_engine::switchboard::model_options(harness)
        .into_iter()
        .map(|model| {
            serde_json::json!({
                "value": model,
                "label": model,
            })
        })
        .collect();
    serde_json::Value::Array(options)
}

fn effort_select_options(harness: &str, model: &str) -> serde_json::Value {
    let options: Vec<serde_json::Value> =
        qol_sessions_engine::switchboard::effort_options(harness, model)
            .into_iter()
            .map(|(value, label)| {
                serde_json::json!({
                    "value": value,
                    "label": label,
                })
            })
            .collect();
    serde_json::Value::Array(options)
}

fn open_switchboard() {
    std::thread::spawn(|| {
        let profile = crate::config::load().switchboard_profile();
        match qol_sessions_engine::switchboard::open(&profile) {
            Ok(opened) => log::info!("{}", opened.summary()),
            Err(error) => {
                log::error!("switchboard: {error:#}");
                qol_plugin_daemon::notification::send_notification(
                    "Switchboard",
                    &format!("{error:#}"),
                );
            }
        }
    });
}

pub fn start_listener(tx: Sender<Command>) -> bool {
    core_daemon::start_request_listener(&CONFIG, tx, parse_request)
}

#[cfg(test)]
mod tests {
    use super::{parse_command, parse_request, Command};
    use qol_plugin_daemon::daemon::ReadResult;
    use qol_runtime::protocol::DaemonRequest;
    use qol_terminal_sessions::SessionId;

    #[test]
    fn focus_carries_the_session_from_the_notice_input() {
        let session = SessionId::new(qol_terminal_sessions::kitty::backend_id().clone(), "42")
            .expect("valid session id");
        let request = DaemonRequest {
            action: "focus".to_string(),
            input: serde_json::json!({ "session": session }),
        };
        match parse_request(&request) {
            ReadResult::Command(Command::Focus(parsed)) => assert_eq!(parsed, session),
            _ => panic!("expected Focus command"),
        }
    }

    #[test]
    fn focus_without_a_session_is_an_error() {
        let request = DaemonRequest {
            action: "focus".to_string(),
            input: serde_json::Value::Null,
        };
        assert!(matches!(parse_request(&request), ReadResult::Error(_)));
    }

    #[test]
    fn reopen_carries_the_park_id_and_requires_it() {
        let request = DaemonRequest {
            action: "reopen".to_string(),
            input: serde_json::json!({ "park": "park-1-2" }),
        };
        match parse_request(&request) {
            ReadResult::Command(Command::Reopen(park)) => assert_eq!(park, "park-1-2"),
            _ => panic!("expected Reopen command"),
        }
        let missing = DaemonRequest {
            action: "reopen".to_string(),
            input: serde_json::Value::Null,
        };
        assert!(matches!(parse_request(&missing), ReadResult::Error(_)));
    }

    #[test]
    fn a_fork_watch_notice_asks_for_the_switchboard() {
        let request = crate::ui::notify::switchboard_request();
        assert_eq!(request.action, super::SWITCHBOARD_ACTION);
        assert!(request.input.is_null());
    }

    #[test]
    fn plain_actions_still_parse_through_the_request_listener() {
        let request = DaemonRequest {
            action: "next".to_string(),
            input: serde_json::Value::Null,
        };
        assert!(matches!(
            parse_request(&request),
            ReadResult::Command(Command::NextAttention)
        ));
    }

    fn theme(cmd: &str) -> (Option<String>, Option<String>) {
        match parse_command(cmd) {
            ReadResult::Command(Command::Theme { native, accent }) => (native, accent),
            _ => panic!("expected Theme command"),
        }
    }

    #[test]
    fn parses_theme_with_native_and_accent() {
        assert_eq!(
            theme("theme slate amber"),
            (Some("slate".to_string()), Some("amber".to_string()))
        );
    }

    #[test]
    fn parses_theme_with_dash_accent_as_none() {
        assert_eq!(theme("theme bone -"), (Some("bone".to_string()), None));
    }

    #[test]
    fn parses_bare_theme_as_all_none() {
        assert_eq!(theme("theme"), (None, None));
    }
}
