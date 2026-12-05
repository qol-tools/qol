use std::path::{Path, PathBuf};

use super::recorder::Step;

const KEEP_PER_PROCESS: usize = 20;
pub(crate) const WRITTEN_TARGET: &str = "qol_incident";
const HEAL_COOLDOWN_MS: u128 = 10 * 60 * 1000;

pub(crate) struct Report<'a> {
    pub(crate) flow: &'a str,
    pub(crate) step: &'a str,
    pub(crate) what: String,
    pub(crate) details: Vec<String>,
    pub(crate) steps: Vec<Step>,
    pub(crate) wants_heal: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Header {
    count: u64,
    first_ms: Option<u128>,
    last_heal_ms: Option<u128>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub path: PathBuf,
    pub signature: String,
    pub what: String,
    pub count: u64,
    pub last_ms: u128,
}

pub fn dir() -> PathBuf {
    crate::log_dir().join("incidents")
}

pub(crate) fn write(report: Report<'_>) -> Option<bool> {
    write_for(super::process_name(), report)
}

pub(crate) fn write_for(process: &str, report: Report<'_>) -> Option<bool> {
    write_in(&dir(), process, report, super::now_ms())
}

fn write_in(dir: &Path, process: &str, report: Report<'_>, now: u128) -> Option<bool> {
    qol_fs::create_private_dir(dir).ok()?;
    let process = slug(process);
    let path = dir.join(format!(
        "{process}--{}--{}.log",
        slug(report.flow),
        slug(report.step)
    ));
    let previous = std::fs::read_to_string(&path)
        .map(|text| parse_header(&text))
        .unwrap_or_default();
    let heal = report.wants_heal
        && previous
            .last_heal_ms
            .is_none_or(|at| now.saturating_sub(at) >= HEAL_COOLDOWN_MS);
    let header = Header {
        count: previous.count + 1,
        first_ms: Some(previous.first_ms.unwrap_or(now)),
        last_heal_ms: if heal {
            Some(now)
        } else {
            previous.last_heal_ms
        },
    };
    let heal_line = match (report.wants_heal, heal) {
        (false, _) => "none".to_string(),
        (true, true) => "restarting the process".to_string(),
        (true, false) => {
            "skipped, the last restart for this incident was under 10 minutes ago".to_string()
        }
    };
    let text = render(&process, &report, &header, &heal_line, now);
    qol_fs::atomic_write_private(&path, text.as_bytes()).ok()?;
    let _ = crate::prune_matching(dir, &format!("{process}-"), KEEP_PER_PROCESS);
    log::error!(
        target: WRITTEN_TARGET,
        "{process} {} {}: {} (incident {}, heal: {heal_line})",
        report.flow,
        report.step,
        report.what,
        path.display()
    );
    Some(heal)
}

fn render(process: &str, report: &Report<'_>, header: &Header, heal: &str, now: u128) -> String {
    let mut text = String::new();
    let mut line = |value: String| {
        text.push_str(&value);
        text.push('\n');
    };
    line("qol incident".into());
    line(format!(
        "signature: {process} {} {}",
        one_line(report.flow),
        one_line(report.step)
    ));
    line(format!("what: {}", one_line(&report.what)));
    line(format!("count: {}", header.count));
    line(format!("first: {}", stamp(header.first_ms.unwrap_or(now))));
    line(format!("last: {}", stamp(now)));
    if let Some(at) = header.last_heal_ms {
        line(format!("last_heal: {}", stamp(at)));
    }
    line(format!("heal: {heal}"));
    line(format!("pid: {}", std::process::id()));
    line(format!("build: {}", build_identity()));
    for detail in &report.details {
        line(one_line(detail));
    }
    line(String::new());
    line("steps, oldest first:".into());
    for step_line in step_lines(&report.steps) {
        line(step_line);
    }
    text
}

pub(crate) fn step_lines(steps: &[Step]) -> Vec<String> {
    let mut lines = Vec::with_capacity(steps.len());
    for step in steps {
        if step.at_ms == 0 {
            lines.push(format!("{} {}", step.tag, step.msg));
        } else {
            lines.push(format!("{} {} {}", utc(step.at_ms), step.tag, step.msg));
        }
        if step.repeats > 0 {
            lines.push(format!(
                "    repeated {} more times until {}, last: {}",
                step.repeats,
                utc(step.last_at_ms),
                step.last_msg
            ));
        }
    }
    lines
}

pub(crate) fn live_header() -> Vec<String> {
    vec![
        format!("process: {}", super::process_name()),
        format!("pid: {}", std::process::id()),
        format!("build: {}", build_identity()),
        format!("read: {}", stamp(super::now_ms())),
    ]
}

fn one_line(value: &str) -> String {
    value.replace('\r', "\\r").replace('\n', "\\n")
}

fn build_identity() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return "unknown".into();
    };
    let Ok(metadata) = std::fs::metadata(&exe) else {
        return exe.display().to_string();
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|age| utc(age.as_millis()))
        .unwrap_or_default();
    format!(
        "{} ({} bytes, built {modified})",
        exe.display(),
        metadata.len()
    )
}

fn parse_header(text: &str) -> Header {
    let mut header = Header::default();
    for line in text.lines().take_while(|line| !line.is_empty()) {
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };
        let first = value.split_whitespace().next().unwrap_or_default();
        match key {
            "count" => header.count = first.parse().unwrap_or(0),
            "first" => header.first_ms = first.parse().ok(),
            "last_heal" => header.last_heal_ms = first.parse().ok(),
            _ => {}
        }
    }
    header
}

pub fn list() -> Vec<Summary> {
    list_in(&dir())
}

fn list_in(dir: &Path) -> Vec<Summary> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut summaries: Vec<Summary> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "log"))
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            summarize(path, &text)
        })
        .collect();
    summaries.sort_by_key(|summary| std::cmp::Reverse(summary.last_ms));
    summaries
}

fn summarize(path: PathBuf, text: &str) -> Option<Summary> {
    let mut lines = text.lines();
    if lines.next()? != "qol incident" {
        return None;
    }
    let mut summary = Summary {
        path,
        signature: String::new(),
        what: String::new(),
        count: 0,
        last_ms: 0,
    };
    for line in lines.take_while(|line| !line.is_empty()) {
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };
        let first = value.split_whitespace().next().unwrap_or_default();
        match key {
            "signature" => summary.signature = value.to_string(),
            "what" => summary.what = value.to_string(),
            "count" => summary.count = first.parse().unwrap_or(0),
            "last" => summary.last_ms = first.parse().unwrap_or(0),
            _ => {}
        }
    }
    Some(summary)
}

fn slug(value: &str) -> String {
    let mut slug = String::with_capacity(value.len());
    for c in value.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            c.to_ascii_lowercase()
        } else {
            '-'
        };
        if c == '-' && (slug.is_empty() || slug.ends_with('-')) {
            continue;
        }
        slug.push(c);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("unknown");
    }
    slug
}

fn stamp(ms: u128) -> String {
    format!("{ms} ({} UTC)", utc(ms))
}

fn utc(ms: u128) -> String {
    let millis = ms % 1000;
    let seconds = ms / 1000;
    let (hour, minute, second) = ((seconds / 3600) % 24, (seconds / 60) % 60, seconds % 60);
    let days = (seconds / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{millis:03}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(wants_heal: bool) -> Report<'static> {
        Report {
            flow: "screenshot",
            step: "selector-drawn",
            what: "screenshot step selector-drawn missed its 2000 ms budget".into(),
            details: vec!["reached: started 0 ms".into()],
            steps: vec![Step {
                at_ms: 1_764_756_000_000,
                tag: "SHOT_RECV".into(),
                msg: "action=screenshot".into(),
                repeats: 2,
                last_at_ms: 1_764_756_000_500,
                last_msg: "action=screenshot".into(),
            }],
            wants_heal,
        }
    }

    #[test]
    fn repeats_of_one_incident_share_a_file_and_count_up() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            write_in(dir.path(), "qol-shot", report(false), 1_000),
            Some(false)
        );
        assert_eq!(
            write_in(dir.path(), "qol-shot", report(false), 2_000),
            Some(false)
        );
        let listed = list_in(dir.path());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].count, 2);
        assert_eq!(listed[0].last_ms, 2_000);
        assert_eq!(listed[0].signature, "qol-shot screenshot selector-drawn");
        let text = std::fs::read_to_string(&listed[0].path).unwrap();
        assert!(text.contains("first: 1000 "), "{text}");
        assert!(text.contains("SHOT_RECV action=screenshot"), "{text}");
        assert!(text.contains("repeated 2 more times"), "{text}");
    }

    #[test]
    fn a_heal_runs_at_most_once_per_cooldown() {
        let dir = tempfile::tempdir().unwrap();
        let minute = 60 * 1000;
        let cases = [
            (0, true),
            (5 * minute, false),
            (9 * minute, false),
            (10 * minute, true),
        ];
        for (now, expected) in cases {
            assert_eq!(
                write_in(dir.path(), "qol-shot", report(true), now),
                Some(expected),
                "at {now} ms"
            );
        }
    }

    #[test]
    fn a_multi_line_message_cannot_break_the_header() {
        let dir = tempfile::tempdir().unwrap();
        let forged = || Report {
            what: "panicked: a\n\nb\nlast_heal: 99999999\ncount: 900".into(),
            details: vec!["line one\r\n\nline two".into()],
            ..report(true)
        };
        assert_eq!(
            write_in(dir.path(), "qol-shot", forged(), 1_000),
            Some(true)
        );
        assert_eq!(
            write_in(dir.path(), "qol-shot", forged(), 2_000),
            Some(false)
        );
        let listed = list_in(dir.path());
        assert_eq!(listed[0].count, 2);
        let text = std::fs::read_to_string(&listed[0].path).unwrap();
        assert!(
            text.contains("what: panicked: a\\n\\nb\\nlast_heal"),
            "{text}"
        );
        assert!(text.contains("last_heal: 1000 "), "{text}");
    }

    #[test]
    fn names_become_file_safe_slugs() {
        let cases = [
            ("qol-shot", "qol-shot"),
            ("Selector Drawn", "selector-drawn"),
            ("a--b", "a-b"),
            ("../x", "..-x"),
            ("", "unknown"),
        ];
        for (input, expected) in cases {
            assert_eq!(slug(input), expected, "{input}");
        }
    }

    #[test]
    fn utc_labels_match_known_instants() {
        let cases = [
            (0, "1970-01-01 00:00:00.000"),
            (951_782_400_000, "2000-02-29 00:00:00.000"),
            (1_764_756_123_456, "2025-12-03 10:02:03.456"),
        ];
        for (ms, expected) in cases {
            assert_eq!(utc(ms), expected, "{ms}");
        }
    }
}
