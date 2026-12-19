use std::fmt::{Display, Write};
use std::path::{Path, MAIN_SEPARATOR};

use chrono::TimeZone;

use super::entry::{Entry, Event};

pub const NOTHING_YET: &str = "No activity is saved yet.\n";

pub fn newest(entries: &[Entry], count: usize) -> &[Entry] {
    &entries[entries.len().saturating_sub(count)..]
}

pub fn lines<Tz>(entries: &[Entry], home: Option<&Path>, zone: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    if entries.is_empty() {
        return NOTHING_YET.to_string();
    }
    let mut out = String::new();
    for entry in entries {
        let _ = writeln!(
            out,
            "{}  {:>7}  {}",
            time(entry.at_ms, zone),
            owner(entry),
            what(&entry.event, home)
        );
    }
    out
}

fn owner(entry: &Entry) -> String {
    match entry.window {
        Some(window) => format!("{}:{window}", entry.pid),
        None => entry.pid.to_string(),
    }
}

fn time<Tz>(at_ms: u64, zone: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    i64::try_from(at_ms)
        .ok()
        .and_then(|ms| zone.timestamp_millis_opt(ms).single())
        .map_or_else(
            || at_ms.to_string(),
            |at| at.format("%Y-%m-%d %H:%M:%S").to_string(),
        )
}

fn what(event: &Event, home: Option<&Path>) -> String {
    match event {
        Event::Entered { folder, via } => {
            format!("entered {} by {}", shown(folder, home), words(via.key()))
        }
        Event::Acted {
            act,
            mode,
            of,
            outcome,
            items,
            failed,
            folder,
        } => {
            let mut line = words(act.key());
            if let Some(of) = of {
                line.push(' ');
                line.push_str(&words(of.key()));
            }
            if let Some(mode) = mode {
                let _ = write!(line, " ({})", mode.key());
            }
            let noun = if *items == 1 { "item" } else { "items" };
            let _ = write!(
                line,
                ", {items} {noun} in {}, {}",
                shown(folder, home),
                outcome.key()
            );
            if *failed > 0 {
                let _ = write!(line, " ({failed} failed)");
            }
            line
        }
        Event::Opened(phases) => {
            let steps = [
                ("app ready", phases.app_ready_ms),
                ("window", phases.window_ms),
                ("listed", phases.listed_ms),
                ("drawn", phases.drawn_ms),
            ]
            .into_iter()
            .filter_map(|(name, ms)| ms.map(|ms| format!("{name} {ms}")))
            .collect::<Vec<_>>();
            let mut line = format!("window shown after {} ms", phases.shown_ms);
            if phases.kept_ready {
                line.push_str(", kept ready");
            }
            if !steps.is_empty() {
                let _ = write!(line, " ({})", steps.join(", "));
            }
            line
        }
    }
}

fn words(key: &str) -> String {
    key.replace('_', " ")
}

fn shown(folder: &str, home: Option<&Path>) -> String {
    let path = Path::new(folder);
    let Some(rest) = home.and_then(|home| path.strip_prefix(home).ok()) else {
        return folder.to_string();
    };
    let rest = rest.to_string_lossy();
    if rest.is_empty() {
        return "~".to_string();
    }
    let separator = folder
        .strip_suffix(rest.as_ref())
        .and_then(|head| head.chars().next_back())
        .unwrap_or(MAIN_SEPARATOR);
    format!("~{separator}{rest}")
}
