use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use qol_agent_homes::{Harness, Registry};
use qol_sync::Mutex;
use serde::Deserialize;

#[derive(Clone)]
pub(super) struct ClaudeSessionLocation {
    pub external_id: String,
    pub transcript_path: PathBuf,
    pub config_dir: Option<PathBuf>,
}

pub(super) trait ClaudeEnvironment: Send + Sync {
    fn session(&self, pid: i32) -> Option<ClaudeSessionLocation>;

    fn remote_control_session(&self, _pid: i32) -> Option<String> {
        None
    }

    fn busy(&self, _pid: i32) -> bool {
        false
    }
}

const CLAUDE_HOMES_TTL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct SystemClaudeEnvironment {
    claude_homes: Mutex<Option<(Instant, Vec<PathBuf>)>>,
}

impl SystemClaudeEnvironment {
    fn located_record(&self, pid: i32) -> Option<(PathBuf, ClaudeSessionRecord)> {
        let (home, record) = self.own_record(pid)?;
        if record.parked_job_id.is_none() {
            return Some((home, record));
        }
        let shown = shown_record(live_records(&home), record);
        Some((home, shown))
    }

    fn own_record(&self, pid: i32) -> Option<(PathBuf, ClaudeSessionRecord)> {
        let current = Registry::load().current(Harness::Claude).path;
        if let Some(record) = read_record(&current, pid) {
            return Some((current, record));
        }
        let others = self.claude_homes(Instant::now(), || {
            Registry::load()
                .every_home()
                .into_iter()
                .filter(|home| home.harness == Harness::Claude)
                .map(|home| home.path)
                .collect()
        });
        held_record(&current, &others, pid)
    }

    fn claude_homes(&self, now: Instant, load: impl FnOnce() -> Vec<PathBuf>) -> Vec<PathBuf> {
        let mut cached = self.claude_homes.lock();
        match cached.as_ref() {
            Some((loaded_at, homes)) if now.duration_since(*loaded_at) < CLAUDE_HOMES_TTL => {
                homes.clone()
            }
            _ => {
                let homes = load();
                *cached = Some((now, homes.clone()));
                homes
            }
        }
    }
}

impl ClaudeEnvironment for SystemClaudeEnvironment {
    fn session(&self, pid: i32) -> Option<ClaudeSessionLocation> {
        let (home, record) = self.located_record(pid)?;
        session_location(&home, record)
    }

    fn remote_control_session(&self, pid: i32) -> Option<String> {
        self.located_record(pid)?
            .1
            .bridge_session_id
            .filter(|id| !id.is_empty())
    }

    fn busy(&self, pid: i32) -> bool {
        self.located_record(pid)
            .is_some_and(|(_, record)| record.busy())
    }
}

fn held_record(
    current: &Path,
    homes: &[PathBuf],
    pid: i32,
) -> Option<(PathBuf, ClaudeSessionRecord)> {
    let held = u32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    homes
        .iter()
        .filter(|home| home.as_path() != current)
        .find_map(|home| {
            read_record(home, pid)
                .filter(|record| record.held_by(held))
                .map(|record| (home.clone(), record))
        })
}

fn session_location(home: &Path, record: ClaudeSessionRecord) -> Option<ClaudeSessionLocation> {
    if record.session_id.is_empty() || record.cwd.is_empty() {
        return None;
    }
    let project = encode_project_dir(&record.cwd);
    let transcript_path = home
        .join("projects")
        .join(project)
        .join(format!("{}.jsonl", record.session_id));
    transcript_path.is_file().then_some(ClaudeSessionLocation {
        external_id: record.session_id,
        transcript_path,
        config_dir: custom_config_dir(home),
    })
}

pub(super) fn custom_config_dir(home: &Path) -> Option<PathBuf> {
    let builtin = dirs::home_dir().map(|user_home| Harness::Claude.default_home(&user_home));
    (builtin.as_deref() != Some(home)).then(|| home.to_path_buf())
}

pub(super) fn client_showing_job(job_dir: &Path) -> Option<i32> {
    let job = job_dir.file_name()?.to_str()?;
    client_of_job(&live_records(job_dir.parent()?.parent()?), job)
}

fn client_of_job(records: &[(i32, ClaudeSessionRecord)], job: &str) -> Option<i32> {
    records
        .iter()
        .find(|(_, record)| record.job_id.as_deref() == Some(job))?;
    records
        .iter()
        .filter(|(_, record)| record.parked_job_id.as_deref() == Some(job))
        .map(|(pid, _)| *pid)
        .min()
}

fn shown_record(
    records: Vec<(i32, ClaudeSessionRecord)>,
    record: ClaudeSessionRecord,
) -> ClaudeSessionRecord {
    records
        .into_iter()
        .map(|(_, candidate)| candidate)
        .find(|candidate| candidate.job_id.is_some() && candidate.job_id == record.parked_job_id)
        .unwrap_or(record)
}

pub(super) fn open_session_ids(home: &Path) -> HashSet<String> {
    live_records(home)
        .into_iter()
        .map(|(_, record)| record.session_id)
        .filter(|session_id| !session_id.is_empty())
        .collect()
}

fn live_records(home: &Path) -> Vec<(i32, ClaudeSessionRecord)> {
    let Ok(entries) = fs::read_dir(home.join("sessions")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .filter_map(|path| path.file_stem()?.to_str()?.parse::<i32>().ok())
        .filter(|pid| *pid > 0)
        .filter_map(|pid| Some((pid, read_record(home, pid)?)))
        .filter(|(pid, record)| record.held_by(pid.unsigned_abs()))
        .collect()
}

fn read_record(home: &Path, pid: i32) -> Option<ClaudeSessionRecord> {
    let path = home.join("sessions").join(format!("{pid}.json"));
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

#[derive(Deserialize)]
struct ClaudeSessionRecord {
    #[serde(rename = "sessionId")]
    session_id: String,
    cwd: String,
    #[serde(rename = "bridgeSessionId", default)]
    bridge_session_id: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(rename = "procStart", default)]
    process_start: Option<String>,
    #[serde(rename = "jobId", default)]
    job_id: Option<String>,
    #[serde(rename = "parkedJobId", default)]
    parked_job_id: Option<String>,
}

impl ClaudeSessionRecord {
    fn held_by(&self, pid: u32) -> bool {
        qol_process::is_pid_alive(pid)
            && self.process_start.as_ref().is_none_or(|recorded| {
                qol_process::process_start_time(pid)
                    .is_some_and(|started| started.to_string() == *recorded)
            })
    }

    fn busy(&self) -> bool {
        self.status
            .as_deref()
            .is_some_and(|status| status != IDLE_STATUS)
    }
}

const IDLE_STATUS: &str = "idle";

fn encode_project_dir(cwd: &str) -> String {
    cwd.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_dir_replaces_every_non_alphanumeric_with_a_dash() {
        assert_eq!(
            encode_project_dir("/home/u/my project/Work (v2)"),
            "-home-u-my-project-Work--v2-"
        );
    }

    #[test]
    fn only_a_live_bridge_session_id_marks_remote_control() {
        let home = tempfile::TempDir::new().unwrap();
        let sessions = home.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let cases = [
            (r#"{"sessionId":"s","cwd":"/w"}"#, false),
            (
                r#"{"sessionId":"s","cwd":"/w","bridgeSessionId":null}"#,
                false,
            ),
            (
                r#"{"sessionId":"s","cwd":"/w","bridgeSessionId":""}"#,
                false,
            ),
            (
                r#"{"sessionId":"s","cwd":"/w","bridgeSessionId":"session_01"}"#,
                true,
            ),
        ];
        for (record, expected) in cases {
            std::fs::write(sessions.join("7.json"), record).unwrap();
            let marked = read_record(home.path(), 7)
                .is_some_and(|record| record.bridge_session_id.is_some_and(|id| !id.is_empty()));
            assert_eq!(marked, expected, "{record}");
        }
        assert!(read_record(home.path(), 8).is_none());
    }

    #[test]
    fn every_status_but_idle_marks_the_session_busy() {
        let home = tempfile::TempDir::new().unwrap();
        let sessions = home.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let cases = [
            (r#"{"sessionId":"s","cwd":"/w"}"#, false),
            (r#"{"sessionId":"s","cwd":"/w","status":"idle"}"#, false),
            (r#"{"sessionId":"s","cwd":"/w","status":"busy"}"#, true),
            (r#"{"sessionId":"s","cwd":"/w","status":"shell"}"#, true),
            (r#"{"sessionId":"s","cwd":"/w","status":"waiting"}"#, true),
        ];
        for (record, expected) in cases {
            std::fs::write(sessions.join("7.json"), record).unwrap();
            let busy = read_record(home.path(), 7).is_some_and(|record| record.busy());
            assert_eq!(busy, expected, "{record}");
        }
    }

    #[test]
    fn a_background_chat_is_shown_by_the_window_that_parked_it() {
        let parse = |text: &str| serde_json::from_str::<ClaudeSessionRecord>(text).unwrap();
        let chat = r#"{"sessionId":"chat","cwd":"/w","jobId":"j1","status":"busy"}"#;
        let window = r#"{"sessionId":"window","cwd":"/w","parkedJobId":"j1","status":"shell"}"#;
        let other = r#"{"sessionId":"other","cwd":"/w","parkedJobId":"j2"}"#;
        let plain = r#"{"sessionId":"plain","cwd":"/w"}"#;
        let cases = [
            (vec![(9, chat), (7, window)], window, Some(7), "chat"),
            (
                vec![(9, chat), (8, window), (7, window)],
                window,
                Some(7),
                "chat",
            ),
            (vec![(9, chat), (7, other)], other, None, "other"),
            (vec![(9, chat), (7, plain)], plain, None, "plain"),
            (vec![(7, window)], window, None, "window"),
        ];
        for (records, own, client, shown) in cases {
            let records = records
                .into_iter()
                .map(|(pid, text)| (pid, parse(text)))
                .collect::<Vec<_>>();
            assert_eq!(client_of_job(&records, "j1"), client, "{own}");
            let record = shown_record(records, parse(own));
            assert_eq!(record.session_id, shown, "{own}");
        }
    }

    #[test]
    fn the_system_environment_resolves_sessions_under_the_registry_home() {
        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = ENV_LOCK.lock().unwrap();
        let root = tempfile::TempDir::new().unwrap();
        let home = root.path().join("claude-home");
        let sessions = home.join("sessions");
        let projects = home.join("projects").join("-work-proj");
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(
            sessions.join("7.json"),
            r#"{"sessionId":"s-7","cwd":"/work/proj"}"#,
        )
        .unwrap();
        std::fs::write(projects.join("s-7.jsonl"), "{}\n").unwrap();
        let previous = std::env::var_os("CLAUDE_CONFIG_DIR");
        std::env::set_var("CLAUDE_CONFIG_DIR", &home);
        let location = SystemClaudeEnvironment::default().session(7);
        match previous {
            Some(value) => std::env::set_var("CLAUDE_CONFIG_DIR", value),
            None => std::env::remove_var("CLAUDE_CONFIG_DIR"),
        }
        let location = location.expect("the registry home holds the session and its transcript");
        assert_eq!(location.external_id, "s-7");
        assert_eq!(
            location.transcript_path,
            home.join("projects").join("-work-proj").join("s-7.jsonl")
        );
        assert_eq!(location.config_dir, Some(home));
    }

    #[test]
    fn the_builtin_claude_home_needs_no_config_dir() {
        let user_home = dirs::home_dir().unwrap();
        assert_eq!(
            custom_config_dir(&Harness::Claude.default_home(&user_home)),
            None
        );
        let work = user_home.join(".claude-work");
        assert_eq!(custom_config_dir(&work), Some(work));
    }

    #[test]
    fn a_live_session_of_another_claude_home_is_found_by_its_own_pid() {
        let user = tempfile::TempDir::new().unwrap();
        let current = user.path().join(".claude");
        let other = user.path().join(".claude-other");
        let stale = user.path().join(".claude-stale");
        for home in [&current, &other, &stale] {
            fs::create_dir_all(home.join("sessions")).unwrap();
        }
        let pid = std::process::id() as i32;
        fs::write(
            other.join("sessions").join(format!("{pid}.json")),
            r#"{"sessionId":"other-chat","cwd":"/work/proj"}"#,
        )
        .unwrap();
        fs::write(
            stale.join("sessions").join(format!("{pid}.json")),
            r#"{"sessionId":"stale-chat","cwd":"/work/proj","procStart":"never"}"#,
        )
        .unwrap();
        let homes = [current.clone(), stale.clone(), other.clone()];

        let (home, record) = held_record(&current, &homes, pid).unwrap();

        assert_eq!(home, other);
        assert_eq!(record.session_id, "other-chat");
        assert!(held_record(&current, &homes, 0).is_none());
        assert!(held_record(&other, std::slice::from_ref(&other), pid).is_none());
    }

    #[test]
    fn the_claude_home_list_is_reloaded_only_once_it_is_older_than_its_ttl() {
        let environment = SystemClaudeEnvironment::default();
        let start = Instant::now();
        let first = vec![PathBuf::from("/home/u/.claude-a")];
        let second = vec![PathBuf::from("/home/u/.claude-b")];

        assert_eq!(environment.claude_homes(start, || first.clone()), first);
        assert_eq!(
            environment.claude_homes(start + CLAUDE_HOMES_TTL / 2, || second.clone()),
            first
        );
        assert_eq!(
            environment.claude_homes(start + CLAUDE_HOMES_TTL, || second.clone()),
            second
        );
    }
}
