use std::sync::mpsc::Sender;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};

use qol_runtime::protocol::Told;

use crate::theme::ColorScheme;

const CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: false,
};

pub enum Command {
    Kill,
    Reload,
}

pub fn send_ping() -> bool {
    core_daemon::send_ping(&CONFIG)
}

pub fn send_kill() -> bool {
    core_daemon::send_kill(&CONFIG)
}

pub fn start_listener(tx: Sender<Command>) -> bool {
    core_daemon::start_listener(&CONFIG, tx, parse_command)
}

pub fn cleanup() {
    core_daemon::cleanup(&CONFIG);
}

fn parse_command(cmd: &str) -> ReadResult<Command> {
    parse_command_with(
        cmd,
        crate::theme::toggle,
        crate::theme::set,
        crate::theme::current,
    )
}

fn parse_command_with<T, S, C>(cmd: &str, toggle: T, set: S, current: C) -> ReadResult<Command>
where
    T: FnOnce() -> anyhow::Result<ColorScheme>,
    S: FnOnce(ColorScheme) -> anyhow::Result<ColorScheme>,
    C: FnOnce() -> anyhow::Result<ColorScheme>,
{
    match cmd {
        "ping" | "open" => ReadResult::Handled,
        "run" => ReadResult::Told(Told::nothing("The cursor grows when you shake the mouse")),
        "kill" => ReadResult::Command(Command::Kill),
        "reload" => ReadResult::Command(Command::Reload),
        "toggle_theme" => answer(toggle()),
        "dark_theme_on" => answer(set(ColorScheme::Dark)),
        "dark_theme_off" => answer(set(ColorScheme::Light)),
        "theme_status" => answer(current()),
        _ => ReadResult::Fallback,
    }
}

fn answer(result: anyhow::Result<ColorScheme>) -> ReadResult<Command> {
    match result {
        Ok(scheme) => ReadResult::HandledWithData(theme_status(scheme)),
        Err(error) => ReadResult::Error(format!("{error:#}")),
    }
}

fn theme_status(scheme: ColorScheme) -> serde_json::Value {
    serde_json::json!({
        "scheme": scheme.as_str(),
        "dark": scheme.is_dark(),
    })
}

#[cfg(test)]
mod tests {
    use super::{parse_command_with, theme_status};
    use crate::theme::ColorScheme;
    use qol_plugin_daemon::daemon::ReadResult;

    #[test]
    fn theme_status_payload_reports_semantic_and_binary_state() {
        let cases = [
            (
                ColorScheme::Light,
                serde_json::json!({ "scheme": "light", "dark": false }),
            ),
            (
                ColorScheme::Dark,
                serde_json::json!({ "scheme": "dark", "dark": true }),
            ),
        ];
        for (scheme, expected) in cases {
            assert_eq!(theme_status(scheme), expected);
        }
    }

    #[test]
    fn toggle_acknowledges_only_after_returning_the_applied_state() {
        let result = parse_command_with(
            "toggle_theme",
            || Ok(ColorScheme::Dark),
            |_| panic!("toggle must not set a named theme"),
            || panic!("toggle must not query current state separately"),
        );

        match result {
            ReadResult::HandledWithData(payload) => {
                assert_eq!(
                    payload,
                    serde_json::json!({ "scheme": "dark", "dark": true })
                );
            }
            ReadResult::Command(_)
            | ReadResult::Asked(..)
            | ReadResult::Told(_)
            | ReadResult::ToldWithData(..)
            | ReadResult::Handled
            | ReadResult::Fallback
            | ReadResult::Error(_)
            | ReadResult::Ignore => {
                panic!("toggle must complete before the daemon acknowledges it")
            }
        }
    }

    #[test]
    fn the_two_sides_set_their_own_theme() {
        for (command, scheme) in [
            ("dark_theme_on", ColorScheme::Dark),
            ("dark_theme_off", ColorScheme::Light),
        ] {
            let result = parse_command_with(
                command,
                || panic!("a side must not toggle"),
                Ok,
                || panic!("a side must not query the current state"),
            );

            assert!(
                matches!(&result, ReadResult::HandledWithData(payload) if *payload == theme_status(scheme)),
                "{command}"
            );
        }
    }

    #[test]
    fn toggle_failure_rejects_the_action() {
        let result = parse_command_with(
            "toggle_theme",
            || anyhow::bail!("theme backend unavailable"),
            |_| panic!("toggle must not set a named theme"),
            || panic!("toggle failure must not query current state"),
        );

        match result {
            ReadResult::Error(message) => assert_eq!(message, "theme backend unavailable"),
            ReadResult::Command(_)
            | ReadResult::Asked(..)
            | ReadResult::Told(_)
            | ReadResult::ToldWithData(..)
            | ReadResult::Handled
            | ReadResult::HandledWithData(_)
            | ReadResult::Fallback
            | ReadResult::Ignore => panic!("toggle failure must be returned to the caller"),
        }
    }
}
