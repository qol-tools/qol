use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use qol_plugin_daemon::daemon::{
    self as core_daemon, Answer, DaemonConfig, ReadResult, SocketSource,
};

use crate::capture::actions::ShotAction;

pub enum Command {
    Screenshot,
    Preview,
    Reload,
    Theme,
    Copy(ShotAction, Answer),
    Cli(String),
    Kill,
}

const CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub fn start_listener(tx: Sender<Command>) -> bool {
    let started = core_daemon::start_listener(&CONFIG, tx, parse_command);
    qol_runtime::probe!("SHOT_DAEMON_LISTEN", "started={started}");
    started
}

pub fn cleanup() {
    core_daemon::cleanup(&CONFIG);
}

pub fn wait_and_send_action(action: &str, timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        if core_daemon::send_action(&CONFIG, action, true) {
            qol_runtime::probe!(
                "SHOT_DAEMON_FORWARD",
                "action={action} result=sent ms={}",
                started.elapsed().as_millis()
            );
            return true;
        }
        if started.elapsed() >= timeout {
            qol_runtime::probe!(
                "SHOT_DAEMON_FORWARD",
                "action={action} result=timeout ms={}",
                started.elapsed().as_millis()
            );
            return false;
        }
        thread::sleep(Duration::from_millis(80));
    }
}

fn parse_command(cmd: &str) -> ReadResult<Command> {
    if cmd != "ping" {
        qol_runtime::probe!("CMD_RECV", "cmd={cmd}");
    }
    match cmd {
        "ping" => ReadResult::Handled,
        "kill" => ReadResult::Command(Command::Kill),
        "screenshot" => ReadResult::Command(Command::Screenshot),
        "preview" => ReadResult::Command(Command::Preview),
        "reload" => ReadResult::Command(Command::Reload),
        "copy" => ReadResult::ask(|answer| Command::Copy(ShotAction::Copy, answer)),
        "copy-path" => ReadResult::ask(|answer| Command::Copy(ShotAction::CopyPath, answer)),
        theme if theme == "theme" || theme.starts_with("theme ") => {
            ReadResult::Command(Command::Theme)
        }
        other => match audio_devices(other) {
            Some(devices) => audio_device_payload(devices),
            None => ReadResult::Command(Command::Cli(other.to_string())),
        },
    }
}

pub(crate) fn audio_devices(query: &str) -> Option<Vec<crate::platform::AudioDevice>> {
    match query {
        "audio_sources" => Some(crate::platform::list_audio_sources()),
        "audio_sinks" => Some(crate::platform::list_audio_sinks()),
        "audio_apps" => Some(crate::platform::list_audio_apps()),
        _ => None,
    }
}

fn audio_device_payload(devices: Vec<crate::platform::AudioDevice>) -> ReadResult<Command> {
    match serde_json::to_value(devices) {
        Ok(payload) => ReadResult::HandledWithData(payload),
        Err(_) => ReadResult::HandledWithData(serde_json::json!([])),
    }
}

#[cfg(test)]
mod tests {
    use qol_plugin_daemon::daemon::ReadResult;

    use super::{parse_command, Command};

    #[test]
    fn daemon_parser_preserves_runtime_command_routes() {
        let cases = [
            ("ping", "handled"),
            ("kill", "kill"),
            ("screenshot", "screenshot"),
            ("preview", "preview"),
            ("reload", "reload"),
            ("copy", "copy:Copy"),
            ("copy-path", "copy:Copy Path"),
            ("record", "cli:record"),
            ("screenshot-monitor", "cli:screenshot-monitor"),
            ("record-monitor", "cli:record-monitor"),
            ("screenshot-monitors", "cli:screenshot-monitors"),
            ("screenshot monitor", "cli:screenshot monitor"),
            ("theme bone amber", "theme"),
            ("theme", "theme"),
            ("themes", "cli:themes"),
        ];

        for (input, expected) in cases {
            let actual = match parse_command(input) {
                ReadResult::Handled => "handled".to_string(),
                ReadResult::Command(Command::Kill) => "kill".to_string(),
                ReadResult::Command(Command::Screenshot) => "screenshot".to_string(),
                ReadResult::Command(Command::Preview) => "preview".to_string(),
                ReadResult::Command(Command::Reload) => "reload".to_string(),
                ReadResult::Command(Command::Theme) => "theme".to_string(),
                ReadResult::Command(Command::Cli(action)) => format!("cli:{action}"),
                ReadResult::Asked(Command::Copy(action, _), _) => {
                    format!("copy:{}", action.label())
                }
                ReadResult::Command(Command::Copy(..)) | ReadResult::Asked(..) => {
                    "unexpected".to_string()
                }
                ReadResult::Told(_) | ReadResult::ToldWithData(..) => "told".to_string(),
                ReadResult::HandledWithData(_) => "handled-with-data".to_string(),
                ReadResult::Fallback => "fallback".to_string(),
                ReadResult::Error(_) => "error".to_string(),
                ReadResult::Ignore => "ignore".to_string(),
            };

            assert_eq!(actual, expected, "input: {input}");
        }
    }
}
