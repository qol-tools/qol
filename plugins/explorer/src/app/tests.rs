use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use qol_plugin_daemon::daemon::ReadResult;
use qol_runtime::protocol::DaemonRequest;

use super::daemon::{parse_request, Command};
use super::dispatch::child_process;
use super::route::{
    cli_open, launch, plan_open, plan_reload, restart_after_exit, CliOpen, Launch, OpenPlan,
    Reload, Resident, Route, RESIDENT_COMMAND,
};
use super::wire::{order, Wire};
use super::ENV_DISPATCHED;
use crate::ui::Order;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|arg| (*arg).to_string()).collect()
}

#[test]
fn only_a_daemon_spawn_without_arguments_dispatches_and_only_a_dispatched_resident_serves() {
    let cases = [
        (args(&[]), true, false, Launch::Dispatcher),
        (args(&[]), true, true, Launch::Dispatcher),
        (args(&[]), false, false, Launch::Cli),
        (args(&[]), false, true, Launch::Cli),
        (args(&["open"]), true, false, Launch::Cli),
        (args(&["open", "/a"]), false, true, Launch::Cli),
        (args(&[RESIDENT_COMMAND]), false, true, Launch::Resident),
        (args(&[RESIDENT_COMMAND]), true, true, Launch::Resident),
        (args(&[RESIDENT_COMMAND]), false, false, Launch::Cli),
        (args(&[RESIDENT_COMMAND, "x"]), false, true, Launch::Cli),
        (args(&["help"]), true, true, Launch::Cli),
    ];
    for (given, daemon_spawn, dispatched, expected) in cases {
        assert_eq!(
            launch(&given, daemon_spawn, dispatched),
            expected,
            "args={given:?} daemon_spawn={daemon_spawn} dispatched={dispatched}"
        );
    }
}

#[test]
fn a_window_the_dispatcher_started_never_asks_the_dispatcher_again() {
    let cases = [
        (true, true, CliOpen::InProcess),
        (true, false, CliOpen::InProcess),
        (false, false, CliOpen::InProcess),
        (false, true, CliOpen::AskDispatcher),
    ];
    for (dispatched, keep_ready, expected) in cases {
        assert_eq!(
            cli_open(dispatched, keep_ready),
            expected,
            "dispatched={dispatched} keep_ready={keep_ready}"
        );
    }
}

#[test]
fn every_process_the_dispatcher_starts_carries_the_marker_and_no_daemon_socket() {
    let process = child_process(Path::new("/bin/true"), Some("theme dark amber"));
    let envs: Vec<(&OsStr, Option<&OsStr>)> = process.get_envs().collect();
    let value = |key: &str| {
        envs.iter()
            .find(|(name, _)| *name == OsStr::new(key))
            .map(|(_, value)| *value)
    };
    assert_eq!(value(ENV_DISPATCHED), Some(Some(OsStr::new("1"))));
    assert_eq!(value(qol_conventions::ENV_DAEMON_SOCKET), Some(None));
    assert_eq!(
        value(qol_conventions::ENV_THEME_NAME),
        Some(Some(OsStr::new("dark")))
    );
    assert_eq!(
        value(qol_conventions::ENV_THEME_ACCENT),
        Some(Some(OsStr::new("amber")))
    );
    let plain = child_process(Path::new("/bin/true"), Some("theme - amber"));
    assert!(plain
        .get_envs()
        .all(|(name, _)| name != OsStr::new(qol_conventions::ENV_THEME_NAME)));
}

#[test]
fn an_open_goes_to_the_kept_ready_explorer_only_when_it_is_ready() {
    let cases = [
        (false, Resident::Absent, Route::Cold, false),
        (false, Resident::Starting, Route::Cold, false),
        (false, Resident::Ready, Route::Cold, false),
        (true, Resident::Absent, Route::ColdWhileStarting, true),
        (true, Resident::Starting, Route::ColdWhileStarting, false),
        (true, Resident::Ready, Route::Forward, false),
    ];
    for (keep_ready, resident, route, start) in cases {
        assert_eq!(
            plan_open(keep_ready, resident),
            OpenPlan { route, start },
            "keep_ready={keep_ready} resident={resident:?}"
        );
    }
}

#[test]
fn a_reload_starts_forwards_or_retires_the_kept_ready_explorer() {
    let cases = [
        (true, Resident::Absent, Reload::Start),
        (true, Resident::Starting, Reload::Forward),
        (true, Resident::Ready, Reload::Forward),
        (false, Resident::Absent, Reload::Nothing),
        (false, Resident::Starting, Reload::Retire),
        (false, Resident::Ready, Reload::Retire),
    ];
    for (keep_ready, resident, expected) in cases {
        assert_eq!(
            plan_reload(keep_ready, resident),
            expected,
            "keep_ready={keep_ready} resident={resident:?}"
        );
    }
}

#[test]
fn only_a_kept_ready_explorer_that_was_ready_starts_again_at_once() {
    let cases = [
        (true, true, true),
        (true, false, false),
        (false, true, false),
        (false, false, false),
    ];
    for (keep_ready, was_ready, expected) in cases {
        assert_eq!(
            restart_after_exit(keep_ready, was_ready),
            expected,
            "keep_ready={keep_ready} was_ready={was_ready}"
        );
    }
}

fn request(action: &str, input: serde_json::Value) -> DaemonRequest {
    DaemonRequest {
        action: action.to_string(),
        input,
    }
}

fn command(action: &str, input: serde_json::Value) -> Option<Command> {
    match parse_request(&request(action, input)) {
        ReadResult::Command(command) => Some(command),
        ReadResult::Asked(..)
        | ReadResult::Handled
        | ReadResult::HandledWithData(_)
        | ReadResult::Told(_)
        | ReadResult::ToldWithData(..)
        | ReadResult::Fallback
        | ReadResult::Error(_)
        | ReadResult::Ignore => None,
    }
}

#[test]
fn the_dispatcher_reads_each_action_it_serves() {
    let null = serde_json::Value::Null;
    let folder = std::env::temp_dir().join("a b");
    let cases = [
        ("open", null.clone(), Command::Open(None)),
        (
            "open",
            serde_json::json!({ "path": folder }),
            Command::Open(Some(folder.clone())),
        ),
        ("open", serde_json::json!({}), Command::Open(None)),
        ("settings", null.clone(), Command::Settings),
        ("reload", null.clone(), Command::Reload),
        ("kill", null.clone(), Command::Kill),
        ("theme", null.clone(), Command::Theme("theme".to_string())),
        (
            "theme dark amber",
            null.clone(),
            Command::Theme("theme dark amber".to_string()),
        ),
    ];
    for (action, input, expected) in cases {
        assert_eq!(
            command(action, input.clone()),
            Some(expected),
            "{action} {input}"
        );
    }
    assert!(matches!(
        parse_request(&request("ping", null)),
        ReadResult::Handled
    ));
}

#[test]
fn the_dispatcher_refuses_unknown_actions_and_relative_or_malformed_paths() {
    let cases = [
        ("themes", serde_json::Value::Null),
        ("reloaded", serde_json::Value::Null),
        ("", serde_json::Value::Null),
        ("open", serde_json::json!({ "path": "relative/a" })),
        ("open", serde_json::json!("/a")),
        ("open", serde_json::json!({ "path": 7 })),
    ];
    for (action, input) in cases {
        assert!(
            matches!(
                parse_request(&request(action, input.clone())),
                ReadResult::Error(_)
            ),
            "{action:?} {input}"
        );
    }
}

#[test]
fn every_order_reaches_the_kept_ready_explorer_as_sent() {
    let now = Instant::now();
    let cases = [
        (
            Wire::Open {
                path: Some(PathBuf::from("/srv/a\nb")),
                asked_ms: 900,
            },
            Order::Open {
                path: Some(PathBuf::from("/srv/a\nb")),
                asked: now - Duration::from_millis(100),
            },
        ),
        (
            Wire::Open {
                path: None,
                asked_ms: 1_500,
            },
            Order::Open {
                path: None,
                asked: now,
            },
        ),
        (
            Wire::Theme {
                native: Some("dark".to_string()),
                accent: None,
            },
            Order::Theme {
                native: Some("dark".to_string()),
                accent: None,
            },
        ),
        (Wire::Reload, Order::Reload),
        (Wire::Retire, Order::Retire),
    ];
    for (wire, expected) in cases {
        let line = wire.line();
        assert_eq!(line.matches('\n').count(), 1, "one line: {line:?}");
        assert_eq!(order(line.trim_end(), 1_000, now), Some(expected), "{line}");
    }
    assert_eq!(order("ready", 1_000, now), None);
    assert_eq!(order("{\"order\":\"close\"}", 1_000, now), None);
}

#[test]
fn a_theme_line_becomes_a_theme_order_with_dashes_left_out() {
    let cases = [
        ("theme dark amber", Some((Some("dark"), Some("amber")))),
        ("theme - amber", Some((None, Some("amber")))),
        ("theme", Some((None, None))),
        ("themes dark", None),
    ];
    for (line, expected) in cases {
        let expected = expected.map(
            |(native, accent): (Option<&str>, Option<&str>)| Wire::Theme {
                native: native.map(str::to_string),
                accent: accent.map(str::to_string),
            },
        );
        assert_eq!(Wire::theme(line), expected, "{line}");
    }
}
