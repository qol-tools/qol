use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Duration;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};
use qol_runtime::protocol::{DaemonRequest, DaemonResponse};
use serde::Deserialize;

const CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub const OPEN_ACTION: &str = "open";
pub const SETTINGS_ACTION: &str = "settings";
const ASK_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Open(Option<PathBuf>),
    Settings,
    Reload,
    Theme(String),
    Kill,
    ResidentReady(u32),
    ResidentGone(u32, String),
}

pub fn start_listener(tx: Sender<Command>) -> bool {
    let started = core_daemon::start_request_listener(&CONFIG, tx, parse_request);
    qol_runtime::probe!("EXPLORER_DISPATCH", "listen started={started}");
    started
}

pub fn cleanup() {
    core_daemon::cleanup(&CONFIG);
}

pub fn answers() -> bool {
    core_daemon::send_ping(&CONFIG)
}

pub fn ask_open(path: Option<&Path>) -> bool {
    let input = path.map_or(
        serde_json::Value::Null,
        |path| serde_json::json!({ "path": path }),
    );
    match core_daemon::send_request(&CONFIG, OPEN_ACTION, input, ASK_TIMEOUT) {
        Ok(DaemonResponse::Handled { .. }) => true,
        Ok(other) => {
            log::warn!("the Explorer daemon did not take the open ({other:?}), so it opens here");
            false
        }
        Err(error) => {
            log::debug!("no Explorer daemon answered ({error}), so it opens here");
            false
        }
    }
}

pub fn parse_request(request: &DaemonRequest) -> ReadResult<Command> {
    match request.action.as_str() {
        OPEN_ACTION => parse_open(&request.input),
        SETTINGS_ACTION => ReadResult::Command(Command::Settings),
        "reload" => ReadResult::Command(Command::Reload),
        "ping" => ReadResult::Handled,
        "kill" => ReadResult::Command(Command::Kill),
        theme if theme == "theme" || theme.starts_with("theme ") => {
            ReadResult::Command(Command::Theme(theme.to_string()))
        }
        other => ReadResult::Error(format!("Explorer does not know the action {other:?}")),
    }
}

#[derive(Deserialize)]
struct OpenInput {
    #[serde(default)]
    path: Option<PathBuf>,
}

fn parse_open(input: &serde_json::Value) -> ReadResult<Command> {
    if input.is_null() {
        return ReadResult::Command(Command::Open(None));
    }
    let Ok(OpenInput { path }) = OpenInput::deserialize(input) else {
        return ReadResult::Error("the open action takes {path} or nothing".to_string());
    };
    match path {
        Some(path) if !path.is_absolute() => ReadResult::Error(format!(
            "the folder to open must be an absolute path: {}",
            path.display()
        )),
        path => ReadResult::Command(Command::Open(path)),
    }
}
