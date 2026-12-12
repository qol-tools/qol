use std::collections::HashMap;
use std::process::Command;
use std::time::Duration;

use qol_process::BoundedCommandOutput;

pub(super) const FRONTEND_BUS: &str = "org.freedesktop.portal.Desktop";
pub(super) const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
const FRONTEND_PATH: &str = "/org/freedesktop/portal/desktop";
const FRONTEND_UNIT: &str = "xdg-desktop-portal.service";
const CURSOR_MODES: &str = "AvailableCursorModes";
const SOURCE_TYPES: &str = "AvailableSourceTypes";
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const SYSTEMCTL: &str = "systemctl";
const BUSCTL: &str = "busctl";
const QUICK: Duration = Duration::from_secs(10);
const RESTART: Duration = Duration::from_secs(60);
const OUTPUT_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Wait {
    Blocking,
    NoBlock,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Offer {
    pub(super) interfaces: Vec<String>,
    pub(super) cursor_modes: Option<u32>,
    pub(super) source_types: Option<u32>,
}

pub(super) trait Host {
    fn manager_environment(&self) -> Result<String, String>;
    fn frontend_environment(&self) -> Result<String, String>;
    fn reload_manager(&self) -> Result<(), String>;
    fn restart_frontend(&self, wait: Wait) -> Result<(), String>;
    fn has_owner(&self, bus_name: &str) -> Result<bool, String>;
    fn offered(&self) -> Result<Offer, String>;
    fn pause(&self, duration: Duration);
}

pub(super) struct Systemd;

impl Host for Systemd {
    fn manager_environment(&self) -> Result<String, String> {
        run(SYSTEMCTL, &["--user", "show-environment"], QUICK)
    }

    fn frontend_environment(&self) -> Result<String, String> {
        run(
            SYSTEMCTL,
            &[
                "--user",
                "show",
                FRONTEND_UNIT,
                "--property=Environment",
                "--value",
            ],
            QUICK,
        )
    }

    fn reload_manager(&self) -> Result<(), String> {
        run(SYSTEMCTL, &["--user", "daemon-reload"], QUICK).map(|_| ())
    }

    fn restart_frontend(&self, wait: Wait) -> Result<(), String> {
        let ran = match wait {
            Wait::Blocking => run(SYSTEMCTL, &["--user", "restart", FRONTEND_UNIT], RESTART),
            Wait::NoBlock => run(
                SYSTEMCTL,
                &["--user", "--no-block", "restart", FRONTEND_UNIT],
                QUICK,
            ),
        };
        ran.map(|_| ())
    }

    fn has_owner(&self, bus_name: &str) -> Result<bool, String> {
        let answer = run(
            BUSCTL,
            &[
                "--user",
                "call",
                BUS,
                BUS_PATH,
                BUS,
                "NameHasOwner",
                "s",
                bus_name,
            ],
            QUICK,
        )?;
        parse_bool(&answer).ok_or_else(|| format!("NameHasOwner answered {}", answer.trim()))
    }

    fn offered(&self) -> Result<Offer, String> {
        let table = run(
            BUSCTL,
            &["--user", "introspect", FRONTEND_BUS, FRONTEND_PATH],
            QUICK,
        )?;
        let interfaces = parse_interfaces(&table);
        if !interfaces.iter().any(|name| name == SCREENCAST) {
            return Ok(Offer {
                interfaces,
                cursor_modes: None,
                source_types: None,
            });
        }
        Ok(Offer {
            cursor_modes: Some(screencast_property(CURSOR_MODES)?),
            source_types: Some(screencast_property(SOURCE_TYPES)?),
            interfaces,
        })
    }

    fn pause(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

fn screencast_property(name: &str) -> Result<u32, String> {
    let answer = run(
        BUSCTL,
        &[
            "--user",
            "get-property",
            FRONTEND_BUS,
            FRONTEND_PATH,
            SCREENCAST,
            name,
        ],
        QUICK,
    )?;
    parse_u32(&answer).ok_or_else(|| format!("{name} answered {}", answer.trim()))
}

fn run(tool: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let line = format!("{tool} {}", args.join(" "));
    let path = qol_process::locate(tool).map_err(|_| format!("{tool} is not installed"))?;
    let mut command = Command::new(&path);
    qol_process::hide_console_window(&mut command);
    command.args(args);
    let output = qol_process::run_owned_with_output_timeout(command, timeout, OUTPUT_LIMIT)
        .map_err(|error| format!("{line} could not run: {error}"))?;
    let completed = match output {
        BoundedCommandOutput::Completed(completed) => completed,
        BoundedCommandOutput::TimedOut { .. } => {
            return Err(format!(
                "{line} did not finish within {}s",
                timeout.as_secs()
            ))
        }
    };
    if !completed.status.success() {
        let stderr = String::from_utf8_lossy(completed.stderr.as_bytes());
        return Err(format!(
            "{line} exited with {}: {}",
            completed.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(completed.stdout.as_bytes()).into_owned())
}

pub(super) fn parse_environment(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| !name.is_empty() && !name.contains(char::is_whitespace))
        .map(|(name, value)| (name.to_string(), unescape_dollar_quoted(value)))
        .collect()
}

fn unescape_dollar_quoted(value: &str) -> String {
    let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|rest| rest.strip_suffix('\''))
    else {
        return value.to_string();
    };
    let mut text = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(next) = chars.next() {
        if next != '\\' {
            text.push(next);
            continue;
        }
        match chars.next() {
            Some('n') => text.push('\n'),
            Some('t') => text.push('\t'),
            Some(escaped) => text.push(escaped),
            None => text.push('\\'),
        }
    }
    text
}

pub(super) fn unit_assignments(text: &str) -> Vec<(String, String)> {
    words(text)
        .into_iter()
        .filter_map(|word| {
            word.split_once('=')
                .map(|(name, value)| (name.to_string(), value.to_string()))
        })
        .collect()
}

fn words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quoted = false;
    let mut chars = text.trim().chars();
    while let Some(next) = chars.next() {
        match next {
            '\\' => {
                if let Some(escaped) = chars.next() {
                    word.push(escaped);
                }
                started = true;
            }
            '"' => {
                quoted = !quoted;
                started = true;
            }
            space if space.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            other => {
                word.push(other);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

pub(super) fn parse_interfaces(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let name = columns.next()?;
            (columns.next() == Some("interface")).then(|| name.to_string())
        })
        .collect()
}

pub(super) fn parse_u32(answer: &str) -> Option<u32> {
    let mut parts = answer.split_whitespace();
    match (parts.next(), parts.next(), parts.next()) {
        (Some("u"), Some(value), None) => value.parse().ok(),
        _ => None,
    }
}

pub(super) fn parse_bool(answer: &str) -> Option<bool> {
    match answer.trim() {
        "b true" => Some(true),
        "b false" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manager_environment_is_read_with_its_quoting() {
        let text = "HOME=/a/home\nXDG_CURRENT_DESKTOP=X-Cinnamon\nODD=$'with space\\nand \\'quote\\''\nEMPTY=\nnot an assignment\nKEY WITH SPACE=x\n=nameless\nURL=a=b\n";
        let environment = parse_environment(text);
        let cases = [
            ("HOME", Some("/a/home")),
            ("XDG_CURRENT_DESKTOP", Some("X-Cinnamon")),
            ("ODD", Some("with space\nand 'quote'")),
            ("EMPTY", Some("")),
            ("URL", Some("a=b")),
            ("KEY WITH SPACE", None),
            ("", None),
            ("not an assignment", None),
        ];
        for (name, value) in cases {
            assert_eq!(
                environment.get(name).map(String::as_str),
                value,
                "name: {name:?}"
            );
        }
        assert_eq!(environment.len(), 5);
    }

    #[test]
    fn the_frontend_unit_environment_splits_into_assignments() {
        let cases: [(&str, &[(&str, &str)]); 6] = [
            ("", &[]),
            ("\n", &[]),
            ("A=1", &[("A", "1")]),
            (
                "A=1 XDG_DESKTOP_PORTAL_DIR=/a/b\n",
                &[("A", "1"), ("XDG_DESKTOP_PORTAL_DIR", "/a/b")],
            ),
            (
                "\"XDG_DESKTOP_PORTAL_DIR=/a/with space\" B=2",
                &[("XDG_DESKTOP_PORTAL_DIR", "/a/with space"), ("B", "2")],
            ),
            ("C=a\\ b loose", &[("C", "a b")]),
        ];
        for (text, expected) in cases {
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            assert_eq!(unit_assignments(text), expected, "text: {text:?}");
        }
    }

    #[test]
    fn introspection_lists_only_interfaces() {
        let table = "NAME                                TYPE      SIGNATURE RESULT/VALUE FLAGS\n\
                     org.freedesktop.DBus.Introspectable interface -         -            -\n\
                     .Introspect                         method    -         s            -\n\
                     org.freedesktop.portal.ScreenCast   interface -         -            -\n\
                     .AvailableCursorModes               property  u         3            emits-change\n\
                     org.freedesktop.portal.Settings     interface -         -            -\n\
                     \n";
        assert_eq!(
            parse_interfaces(table),
            vec![
                "org.freedesktop.DBus.Introspectable".to_string(),
                SCREENCAST.to_string(),
                "org.freedesktop.portal.Settings".to_string(),
            ]
        );
        assert!(parse_interfaces("").is_empty());
    }

    #[test]
    fn property_and_bool_answers_are_read_exactly() {
        let numbers = [
            ("u 3\n", Some(3)),
            ("u 0", Some(0)),
            ("u 7 extra", None),
            ("i 3", None),
            ("u", None),
            ("u x", None),
            ("", None),
        ];
        for (answer, expected) in numbers {
            assert_eq!(parse_u32(answer), expected, "answer: {answer:?}");
        }
        let bools = [
            ("b true\n", Some(true)),
            ("b false", Some(false)),
            ("true", None),
            ("b maybe", None),
            ("", None),
        ];
        for (answer, expected) in bools {
            assert_eq!(parse_bool(answer), expected, "answer: {answer:?}");
        }
    }
}
