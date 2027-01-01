mod choice;
mod platform;

use std::process::ExitCode;
use std::sync::{mpsc, LazyLock};
use std::time::Duration;

use anyhow::{bail, Context};
use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};
use qol_runtime::protocol::DaemonResponse;
use serde::Serialize;

use crate::config::{self, Config, DotChoice};
use crate::peripherals::{self, session, Level, Switch};
use crate::pointers::cursors::{self, Cursors};
use crate::pointers::Dot;

const DAEMON_CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

const ANSWER_TIMEOUT: Duration = Duration::from_secs(2);

static CURSORS: LazyLock<Cursors> = LazyLock::new(Cursors::new);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Ping,
    Kill,
    Reload,
    Theme,
    Devices,
    Mouse,
    Touchpad,
    Keyboard,
    Cursors,
    CursorMice,
    CursorPerMouse(bool),
    CursorFocus(bool),
    MainMouse,
    DotColor,
    DotSize,
    Set(Level),
    Turn(Switch, bool),
    ToggleTouchpad,
    Settings,
}

enum Command {
    Kill,
}

pub fn run() -> ExitCode {
    session::recover();
    if crate::pointers::supported() {
        if let Err(error) = crate::pointers::recover() {
            log::warn!("could not recover independent cursors: {error:#}");
        }
        follow_choice(config::load());
    }
    let (tx, rx) = mpsc::channel();
    let stop = tx.clone();
    platform::on_stop_request(move || drop(stop.send(Command::Kill)));
    if !core_daemon::start_request_listener(&DAEMON_CONFIG, tx, |request| {
        dispatch(&request.action, &request.input)
    }) {
        log::error!("failed to start the daemon listener");
        return ExitCode::FAILURE;
    }
    match rx.recv() {
        Ok(Command::Kill) | Err(mpsc::RecvError) => core_daemon::cleanup(&DAEMON_CONFIG),
    }
    CURSORS.stop();
    session::release();
    ExitCode::SUCCESS
}

pub(crate) fn request(action: &str, input: serde_json::Value) -> anyhow::Result<()> {
    let answer = core_daemon::send_request(&DAEMON_CONFIG, action, input, ANSWER_TIMEOUT);
    match answer.context("Input is not running, start qol-tray first")? {
        DaemonResponse::Handled { .. } => Ok(()),
        DaemonResponse::Error { message } => bail!(message),
        DaemonResponse::Fallback | DaemonResponse::NotReady { .. } => {
            bail!("Input did not take `{action}`, try again")
        }
    }
}

fn follow_choice(config: Config) {
    if let Err(error) = CURSORS.choose(config) {
        log::error!("the cursor choice was not applied: {error:#}");
    }
}

fn change_cursors(change: impl FnOnce(&mut Config)) -> anyhow::Result<()> {
    choice::change(change, |config| CURSORS.choose(config))
}

fn known_mouse(input: &serde_json::Value) -> anyhow::Result<&str> {
    let id = input
        .get("id")
        .and_then(serde_json::Value::as_str)
        .context("the id of a mouse is missing")?;
    CURSORS.check_known(id)?;
    Ok(id)
}

fn choose_main_mouse(input: &serde_json::Value) -> anyhow::Result<()> {
    let id = known_mouse(input)?;
    change_cursors(|config| config.cursor_main_mouse = id.to_owned())
}

fn choose_dot(
    input: &serde_json::Value,
    change: impl FnOnce(&mut DotChoice),
) -> anyhow::Result<()> {
    let id = known_mouse(input)?;
    change_cursors(|config| change(config.cursor_dots.entry(id.to_owned()).or_default()))
}

fn choose_dot_color(input: &serde_json::Value) -> anyhow::Result<()> {
    let color = input
        .get("value")
        .and_then(serde_json::Value::as_str)
        .and_then(qol_color::normalize_hex)
        .context("a dot color is written as #rrggbb")?;
    choose_dot(input, |dot| dot.color = Some(color))
}

fn choose_dot_size(input: &serde_json::Value) -> anyhow::Result<()> {
    let size = requested_value(input)
        .and_then(|size| u16::try_from(size).ok())
        .filter(|size| Dot::SIZES.contains(size))
        .with_context(|| {
            let (first, last) = (Dot::SIZES.start(), Dot::SIZES.end());
            format!("a dot size is between {first} and {last}")
        })?;
    choose_dot(input, |dot| dot.size = Some(size))
}

fn classify(action: &str) -> Option<Action> {
    let fixed = match action {
        "ping" => Some(Action::Ping),
        "kill" => Some(Action::Kill),
        "reload" => Some(Action::Reload),
        "devices" => Some(Action::Devices),
        "mouse" => Some(Action::Mouse),
        "touchpad" => Some(Action::Touchpad),
        "keyboard" => Some(Action::Keyboard),
        "cursors" => Some(Action::Cursors),
        "cursor_mice" => Some(Action::CursorMice),
        "cursors_on" => Some(Action::CursorPerMouse(true)),
        "cursors_off" => Some(Action::CursorPerMouse(false)),
        "cursor_focus_on" => Some(Action::CursorFocus(true)),
        "cursor_focus_off" => Some(Action::CursorFocus(false)),
        "main_mouse" => Some(Action::MainMouse),
        "cursor_dot_color" => Some(Action::DotColor),
        "cursor_dot_size" => Some(Action::DotSize),
        "toggle_touchpad" => Some(Action::ToggleTouchpad),
        "settings" => Some(Action::Settings),
        theme if theme == "theme" || theme.starts_with("theme ") => Some(Action::Theme),
        _ => None,
    };
    fixed
        .or_else(|| level_action(action))
        .or_else(|| switch_action(action))
}

fn level_action(action: &str) -> Option<Action> {
    let key = action.strip_prefix("set_")?;
    Level::ALL
        .into_iter()
        .find(|level| level.key() == key)
        .map(Action::Set)
}

fn switch_action(action: &str) -> Option<Action> {
    let (key, on) = action
        .strip_suffix("_on")
        .map(|key| (key, true))
        .or_else(|| action.strip_suffix("_off").map(|key| (key, false)))?;
    Switch::ALL
        .into_iter()
        .find(|switch| switch.key() == key)
        .map(|switch| Action::Turn(switch, on))
}

fn dispatch(action: &str, input: &serde_json::Value) -> ReadResult<Command> {
    let Some(parsed) = classify(action) else {
        return ReadResult::Error(format!("unknown action `{action}`"));
    };
    match parsed {
        Action::Ping | Action::Theme => ReadResult::Handled,
        Action::Reload => {
            if crate::pointers::supported() {
                if let Some(config) = choice::stored_elsewhere() {
                    follow_choice(config);
                }
            }
            ReadResult::Handled
        }
        Action::Kill => ReadResult::Command(Command::Kill),
        Action::Devices => query(Ok(peripherals::devices()), "failed to list the devices"),
        Action::Mouse => query(peripherals::mouse(), "failed to read the mouse settings"),
        Action::Touchpad => query(
            peripherals::touchpad(),
            "failed to read the touchpad settings",
        ),
        Action::Keyboard => query(
            peripherals::keyboard(),
            "failed to read the keyboard settings",
        ),
        Action::Cursors => query(
            Ok(cursors::switches(choice::current())),
            "failed to read the cursors",
        ),
        Action::CursorMice => query(Ok(CURSORS.rows()), "failed to list the mice"),
        Action::CursorPerMouse(on) => {
            handled(change_cursors(|config| config.cursor_per_mouse = on))
        }
        Action::CursorFocus(on) => {
            handled(change_cursors(|config| config.cursor_clicks_focus = on))
        }
        Action::MainMouse => handled(choose_main_mouse(input)),
        Action::DotColor => handled(choose_dot_color(input)),
        Action::DotSize => handled(choose_dot_size(input)),
        Action::Set(level) => set_level(action, level, input),
        Action::Turn(switch, on) => handled(peripherals::set_switch(switch, on)),
        Action::ToggleTouchpad => handled(peripherals::toggle_touchpad().map(|_| ())),
        Action::Settings => settings(),
    }
}

fn set_level(action: &str, level: Level, input: &serde_json::Value) -> ReadResult<Command> {
    let Some(value) = requested_value(input) else {
        return ReadResult::Error(format!(
            "{action} requires a value from {}",
            level.accepted()
        ));
    };
    handled(peripherals::set_level(level, value))
}

fn requested_value(input: &serde_json::Value) -> Option<u32> {
    let value = input.get("value")?.as_f64()?.round();
    (0.0..=f64::from(u32::MAX))
        .contains(&value)
        .then_some(value as u32)
}

fn query<T: Serialize>(result: anyhow::Result<T>, failure: &str) -> ReadResult<Command> {
    match result {
        Ok(value) => match serde_json::to_value(value) {
            Ok(data) => ReadResult::HandledWithData(data),
            Err(error) => ReadResult::Error(format!("failed to encode the answer: {error}")),
        },
        Err(error) => ReadResult::Error(format!("{failure}: {error:#}")),
    }
}

fn handled(result: anyhow::Result<()>) -> ReadResult<Command> {
    match result {
        Ok(()) => ReadResult::Handled,
        Err(error) => ReadResult::Error(format!("{error:#}")),
    }
}

fn settings() -> ReadResult<Command> {
    match qol_apps::desktop_integration::open_plugin_settings_via_tray(crate::PLUGIN_ID) {
        Ok(()) => ReadResult::Handled,
        Err(error) => ReadResult::Error(format!("failed to open the Input settings: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_plugin_api::manifest::PluginManifest;

    #[test]
    fn ping_and_kill_are_answered_without_a_backend() {
        assert!(matches!(
            dispatch("ping", &serde_json::Value::Null),
            ReadResult::Handled
        ));
        assert!(matches!(
            dispatch("kill", &serde_json::Value::Null),
            ReadResult::Command(Command::Kill)
        ));
    }

    #[test]
    fn every_declared_action_and_query_maps_to_a_branch() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml must load");
        for action in manifest.plugin_actions() {
            assert!(
                classify(&action.id).is_some(),
                "plugin.toml action `{}` has no daemon branch",
                action.id
            );
        }

        let runtime = qol_config::contract::parse_runtime_spec("qol-runtime.toml")
            .expect("qol-runtime.toml must load");
        for name in runtime.queries.keys() {
            assert!(
                classify(name).is_some(),
                "qol-runtime.toml query `{name}` has no daemon branch"
            );
        }
        let mapped = manifest.executable_action_ids();
        for name in runtime.actions.keys() {
            assert!(
                classify(name).is_some(),
                "qol-runtime.toml action `{name}` has no daemon branch"
            );
            assert!(
                mapped.iter().any(|id| id == name),
                "qol-runtime.toml action `{name}` has no plugin.toml action, so the tray refuses it"
            );
        }
    }

    #[test]
    fn every_setting_keeps_its_own_branches() {
        for level in Level::ALL {
            assert_eq!(
                classify(&format!("set_{}", level.key())),
                Some(Action::Set(level))
            );
        }
        for switch in Switch::ALL {
            assert_eq!(
                classify(&format!("{}_on", switch.key())),
                Some(Action::Turn(switch, true))
            );
            assert_eq!(
                classify(&format!("{}_off", switch.key())),
                Some(Action::Turn(switch, false))
            );
        }
        let cases = [
            ("ping", Action::Ping),
            ("kill", Action::Kill),
            ("reload", Action::Reload),
            ("devices", Action::Devices),
            ("mouse", Action::Mouse),
            ("touchpad", Action::Touchpad),
            ("keyboard", Action::Keyboard),
            ("toggle_touchpad", Action::ToggleTouchpad),
            ("cursors", Action::Cursors),
            ("cursor_mice", Action::CursorMice),
            ("cursors_on", Action::CursorPerMouse(true)),
            ("cursors_off", Action::CursorPerMouse(false)),
            ("cursor_focus_on", Action::CursorFocus(true)),
            ("cursor_focus_off", Action::CursorFocus(false)),
            ("main_mouse", Action::MainMouse),
            ("cursor_dot_color", Action::DotColor),
            ("cursor_dot_size", Action::DotSize),
            ("settings", Action::Settings),
            ("theme", Action::Theme),
            ("theme bone amber", Action::Theme),
        ];
        for (name, expected) in cases {
            assert_eq!(classify(name), Some(expected), "`{name}` keeps its branch");
        }
    }

    #[test]
    fn an_unknown_action_is_an_error_that_names_it() {
        for action in [
            "input",
            "set_",
            "set_speed",
            "_on",
            "touchpad_toggle",
            "themes",
            "acceleration",
            "Mouse",
            "{\"action\":",
        ] {
            match dispatch(action, &serde_json::Value::Null) {
                ReadResult::Error(message) => {
                    assert!(message.contains(action), "the error names `{action}`");
                }
                _ => panic!("`{action}` must be an error, never a handled status"),
            }
        }
    }

    #[test]
    fn a_set_without_a_usable_value_is_an_error_that_names_the_action() {
        for level in Level::ALL {
            let action = format!("set_{}", level.key());
            for input in [
                serde_json::Value::Null,
                serde_json::json!({}),
                serde_json::json!({ "value": "fast" }),
                serde_json::json!({ "value": -5 }),
            ] {
                match dispatch(&action, &input) {
                    ReadResult::Error(message) => {
                        assert!(message.contains(&action), "the error names `{action}`");
                    }
                    _ => panic!("`{action}` without a value must be an error"),
                }
            }
        }
    }

    #[test]
    fn the_panel_value_is_read_whole_from_an_integer_or_a_float() {
        assert_eq!(
            requested_value(&serde_json::json!({ "value": 40 })),
            Some(40)
        );
        assert_eq!(
            requested_value(&serde_json::json!({ "value": 39.6 })),
            Some(40)
        );
        assert_eq!(requested_value(&serde_json::json!({ "value": -1 })), None);
        assert_eq!(requested_value(&serde_json::json!({ "value": 1e12 })), None);
    }

    #[test]
    fn the_contract_groups_its_sections_by_device_and_validates_against_the_runtime() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        let config =
            qol_config::contract::parse_spec("qol-config.toml").expect("qol-config.toml invalid");
        assert_eq!(manifest.plugin.name, "Input");
        assert_eq!(manifest.menu.label, "Input");
        assert_eq!(config.title.as_deref(), Some("Input"));
        let devices = config.devices.as_ref().expect("a [devices] table");
        let kinds: Vec<&str> = devices.kinds.keys().map(String::as_str).collect();
        assert_eq!(kinds, ["mouse", "touchpad", "keyboard"]);
        let listed: Vec<&str> = peripherals::devices()
            .into_iter()
            .map(|device| device.kind)
            .collect();
        assert!(listed.iter().all(|kind| kinds.contains(kind)), "{listed:?}");
        let sections: Vec<(&str, Option<&str>)> = config
            .sections
            .iter()
            .map(|(id, section)| (id.as_str(), section.device_kind.as_deref()))
            .collect();
        assert_eq!(
            sections,
            [
                ("mouse_pointer", Some("mouse")),
                ("mouse_scrolling", Some("mouse")),
                ("mouse_buttons", Some("mouse")),
                ("mouse_cursors", Some("mouse")),
                ("mouse_own_cursors", Some("mouse")),
                ("mouse_cursor_clicks", Some("mouse")),
                ("touchpad_pointer", Some("touchpad")),
                ("touchpad_clicking", Some("touchpad")),
                ("touchpad_scrolling", Some("touchpad")),
                ("keyboard_repeat", Some("keyboard")),
            ]
        );
        assert_eq!(
            qol_config::validation::validate_spec_collect(&config),
            [],
            "qol-config.toml must validate on its own"
        );
        let runtime = qol_config::contract::parse_runtime_spec("qol-runtime.toml")
            .expect("qol-runtime.toml invalid");
        qol_config::contract::validate_contracts(&config, Some(&runtime))
            .expect("qol-config.toml and qol-runtime.toml must validate together");
    }

    #[test]
    fn the_dot_slider_offers_every_size_a_dot_can_have() {
        let config =
            qol_config::contract::parse_spec("qol-config.toml").expect("qol-config.toml invalid");
        let controls = &config.fields["cursor_mice"].row_controls;
        let size = controls
            .iter()
            .find(|control| control.action == "cursor_dot_size")
            .expect("a dot size control");
        let (first, last) = (*Dot::SIZES.start(), *Dot::SIZES.end());
        assert_eq!(size.min, Some(f64::from(first)));
        assert_eq!(size.max, Some(f64::from(last)));
    }

    #[test]
    fn a_dot_refuses_a_color_or_size_it_cannot_draw() {
        for (action, value, reason) in [
            ("cursor_dot_color", serde_json::json!("blue"), "#rrggbb"),
            ("cursor_dot_color", serde_json::Value::Null, "#rrggbb"),
            ("cursor_dot_size", serde_json::json!(7), "between"),
            ("cursor_dot_size", serde_json::json!(33), "between"),
            ("cursor_dot_size", serde_json::json!("big"), "between"),
        ] {
            let input = serde_json::json!({ "id": "A", "value": value });
            match dispatch(action, &input) {
                ReadResult::Error(message) => assert!(message.contains(reason), "{message}"),
                _ => panic!("`{action}` must refuse {input}"),
            }
        }
    }

    #[test]
    fn each_level_slider_spans_its_bounds_and_lands_on_both_ends_this_computer_accepts() {
        let config =
            qol_config::contract::parse_spec("qol-config.toml").expect("qol-config.toml invalid");
        for level in Level::ALL {
            let number = &config.fields[level.key()].number;
            let (min, max, step) = (
                number.min.unwrap(),
                number.max.unwrap(),
                number.step.unwrap(),
            );
            let bounds = level.bounds();
            assert_eq!(min, f64::from(bounds.first), "{level:?}");
            assert_eq!(max, f64::from(bounds.last), "{level:?}");
            let values = level.values();
            for end in [values.first(), values.last()] {
                assert_eq!((f64::from(end) - min) % step, 0.0, "{level:?} {end}");
            }
        }
    }
}
