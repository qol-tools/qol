use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const LIMITS_DIR: &str = "limits";
const RATE_LIMIT_EVENT: &str = "rate_limit_event";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Window {
    pub(super) kind: String,
    pub(super) percent_used: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Limits {
    pub(super) at_ms: u64,
    pub(super) periods: Vec<Window>,
}

fn limits_path(turns: &Path, account: &str) -> PathBuf {
    turns.join(LIMITS_DIR).join(format!("{account}.json"))
}

fn percent(utilization: f64) -> f64 {
    (utilization * 1000.0).round() / 10.0
}

fn windows_of(event: &Value) -> Option<Vec<Window>> {
    let windows = event
        .get("rate_limit_info")?
        .get("unifiedWindows")?
        .as_object()?;
    let mut listed: Vec<Window> = windows
        .iter()
        .filter_map(|(kind, window)| {
            Some(Window {
                kind: kind.clone(),
                percent_used: percent(window.get("utilization")?.as_f64()?),
                resets_at: window.get("resetsAt").and_then(Value::as_i64),
            })
        })
        .collect();
    listed.sort_by(|a, b| a.kind.cmp(&b.kind));
    (!listed.is_empty()).then_some(listed)
}

pub(super) fn last_windows(log: &str) -> Option<Vec<Window>> {
    log.lines()
        .rev()
        .filter(|line| line.contains(RATE_LIMIT_EVENT))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event.get("type").and_then(Value::as_str) == Some(RATE_LIMIT_EVENT))
        .find_map(|event| windows_of(&event))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn record(turns: &Path, account: &str, log: &Path) -> Result<()> {
    let text = match fs::read_to_string(log) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", log.display()))
        }
    };
    let Some(windows) = last_windows(&text) else {
        return Ok(());
    };
    let path = limits_path(turns, account);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let limits = Limits {
        at_ms: now_ms(),
        periods: windows,
    };
    qol_fs::atomic_write(&path, serde_json::to_string(&limits)?.as_bytes())
        .with_context(|| format!("failed to write {}", path.display()))
}

pub(super) fn read(turns: &Path, account: &str) -> Option<Limits> {
    let text = fs::read_to_string(limits_path(turns, account)).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOWED: &str = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1796774400,"rateLimitType":"seven_day","unifiedWindows":{"seven_day":{"utilization":0.01,"resetsAt":1796774400,"status":"allowed"},"five_hour":{"utilization":0.345,"resetsAt":1796720000,"status":"allowed"}}}}"#;
    const REJECTED: &str = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","unifiedWindows":{"seven_day":{"utilization":1,"resetsAt":1796169600,"status":"rejected"}}}}"#;

    #[test]
    fn the_last_rate_limit_event_of_a_turn_log_gives_each_window_in_percent() {
        let log = format!("{{\"type\":\"system\"}}\n{REJECTED}\n{{\"type\":\"assistant\"}}\n{ALLOWED}\n{{\"type\":\"result\"}}\n");

        let windows = last_windows(&log).unwrap();

        assert_eq!(
            windows,
            [
                Window {
                    kind: "five_hour".to_owned(),
                    percent_used: 34.5,
                    resets_at: Some(1_796_720_000)
                },
                Window {
                    kind: "seven_day".to_owned(),
                    percent_used: 1.0,
                    resets_at: Some(1_796_774_400)
                },
            ]
        );
    }

    #[test]
    fn a_log_without_a_rate_limit_event_or_with_a_broken_one_gives_nothing() {
        assert_eq!(last_windows("{\"type\":\"result\"}\n"), None);
        assert_eq!(last_windows("{\"type\":\"rate_limit_event\",\"rate_limit_info\":{}}\nnot json rate_limit_event\n"), None);
    }

    #[test]
    fn a_recorded_turn_is_read_back_per_account_and_a_log_without_limits_keeps_the_last_reading() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("fork.log");
        fs::write(&log, format!("{REJECTED}\n")).unwrap();
        record(dir.path(), "work", &log).unwrap();
        fs::write(&log, "{\"type\":\"result\"}\n").unwrap();
        record(dir.path(), "work", &log).unwrap();
        record(dir.path(), "work", &dir.path().join("gone.log")).unwrap();

        let limits = read(dir.path(), "work").unwrap();

        assert_eq!(
            limits.periods,
            [Window {
                kind: "seven_day".to_owned(),
                percent_used: 100.0,
                resets_at: Some(1_796_169_600)
            }]
        );
        assert!(limits.at_ms > 0);
        assert_eq!(read(dir.path(), "personal"), None);
    }
}
