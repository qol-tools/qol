use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::adopt_session::{adopt_session, ClosedSession};
use super::paths::{claude_home, claude_homes, project_dir_name, switchboard_dir};
use super::resume::{meta_files, AGENT_PREFIX, FORK_AGENT};
use crate::fork::flag_value;

pub(super) const ADOPT: &str = "adopt";
pub(super) const META_SUFFIX: &str = ".meta.json";
pub(super) const TRANSCRIPT_SUFFIX: &str = ".jsonl";
pub(super) const PARTIAL_SUFFIX: &str = ".partial";
const RESUME_BLOCKERS: [&str; 2] = ["stoppedByUser", "finished"];
const AGENT_ID_KEY: &str = "agentId";
const FRESH_ID_HEX: usize = 16;
const USAGE: &str = "usage: switchboard adopt --conversations <dir> --conversation <id> (--fork <agent id or key-name> [--fresh] | --transcript <closed session .jsonl> --cwd <project folder> --description '<key-name>: <friendly description>' [--title <title>] [--launcher <agent id of the fork that asked>])";

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Brought {
    Here,
    Copied,
    Fresh,
    Session,
}

#[derive(Debug, Serialize)]
pub(super) struct Adopted {
    pub(super) agent_id: String,
    pub(super) name: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) brought: Brought,
}

struct Candidate {
    agent_id: String,
    transcript: PathBuf,
    meta_path: PathBuf,
    meta: serde_json::Map<String, Value>,
    is_current: bool,
    modified: SystemTime,
}

impl Candidate {
    fn name(&self) -> Option<String> {
        self.meta
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned)
    }

    fn key_name(&self) -> Option<String> {
        self.name()
            .map(|name| name.split(':').next().unwrap_or_default().trim().to_owned())
            .filter(|key| !key.is_empty())
    }

    fn adopted(&self, agent_id: String, brought: Brought) -> Adopted {
        Adopted {
            agent_id,
            name: self.name(),
            cwd: self
                .meta
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_owned),
            brought,
        }
    }
}

pub(super) fn is_id(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub(super) fn is_real_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
}

fn candidate(meta_path: &Path, is_current: bool) -> Option<Candidate> {
    let name = meta_path.file_name()?.to_str()?;
    let agent_id = name
        .strip_prefix(AGENT_PREFIX)?
        .strip_suffix(META_SUFFIX)?
        .to_owned();
    if !is_id(&agent_id) {
        return None;
    }
    let transcript =
        meta_path.with_file_name(format!("{AGENT_PREFIX}{agent_id}{TRANSCRIPT_SUFFIX}"));
    if !is_real_file(&transcript) {
        return None;
    }
    let Ok(Value::Object(meta)) =
        serde_json::from_str::<Value>(&fs::read_to_string(meta_path).ok()?)
    else {
        return None;
    };
    if meta.get("agentType").and_then(Value::as_str) != Some(FORK_AGENT) {
        return None;
    }
    let modified = fs::metadata(&transcript).ok()?.modified().ok()?;
    Some(Candidate {
        agent_id,
        transcript,
        meta_path: meta_path.to_path_buf(),
        meta,
        is_current,
        modified,
    })
}

fn find(conversations: &Path, current: &str, fork: &str) -> Option<Candidate> {
    fs::read_dir(conversations)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .flat_map(|entry| {
            let is_current = entry.file_name().to_str() == Some(current);
            meta_files(&entry.path().join("subagents"))
                .into_iter()
                .filter_map(move |meta| candidate(&meta, is_current))
        })
        .filter_map(|one| {
            if one.agent_id == fork {
                Some((true, one))
            } else if one.key_name().as_deref() == Some(fork) {
                Some((false, one))
            } else {
                None
            }
        })
        .max_by_key(|(is_id, one)| (*is_id, one.modified, one.is_current))
        .map(|(_, one)| one)
}

fn resumable_meta(meta: &serde_json::Map<String, Value>) -> Value {
    let mut meta = meta.clone();
    for key in RESUME_BLOCKERS {
        meta.remove(key);
    }
    Value::Object(meta)
}

pub(super) fn partial_of(destination: &Path) -> PathBuf {
    destination.with_extension(format!(
        "jsonl.{}{PARTIAL_SUFFIX}",
        fresh_id(&destination.to_string_lossy())
    ))
}

fn ends_on_a_row(transcript: &Path) -> bool {
    let Ok(mut file) = fs::File::open(transcript) else {
        return false;
    };
    let mut last = [0u8; 1];
    match file.seek(SeekFrom::End(-1)) {
        Ok(_) => file.read_exact(&mut last).is_ok() && last[0] == b'\n',
        Err(_) => file.metadata().is_ok_and(|metadata| metadata.len() == 0),
    }
}

fn share_transcript(source: &Path, destination: &Path) -> bool {
    ends_on_a_row(source)
        && crate::file_link::link(source, destination, &partial_of(destination)).is_ok()
}

fn copy_transcript(source: &Path, destination: &Path, from: &str, to: &str) -> Result<()> {
    let partial = partial_of(destination);
    let reader = BufReader::new(
        fs::File::open(source).with_context(|| format!("failed to open {}", source.display()))?,
    );
    let mut writer = BufWriter::new(
        fs::File::create_new(&partial)
            .with_context(|| format!("failed to create {}", partial.display()))?,
    );
    for line in reader.split(b'\n') {
        let line = line.with_context(|| format!("failed to read {}", source.display()))?;
        let parsed = if from == to {
            None
        } else {
            serde_json::from_slice::<Value>(&line).ok()
        };
        let rewritten = parsed.and_then(|row| match row {
            Value::Object(mut row)
                if row.get(AGENT_ID_KEY).and_then(Value::as_str) == Some(from) =>
            {
                row.insert(AGENT_ID_KEY.to_owned(), Value::String(to.to_owned()));
                serde_json::to_vec(&row).ok()
            }
            _ => None,
        });
        writer.write_all(rewritten.as_deref().unwrap_or(line.as_slice()))?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    drop(writer);
    fs::rename(&partial, destination).with_context(|| {
        let _ = fs::remove_file(&partial);
        format!("failed to place {}", destination.display())
    })
}

fn bring(found: &Candidate, subagents: &Path, agent_id: &str) -> Result<()> {
    fs::create_dir_all(subagents)
        .with_context(|| format!("failed to create {}", subagents.display()))?;
    let transcript = subagents.join(format!("{AGENT_PREFIX}{agent_id}{TRANSCRIPT_SUFFIX}"));
    let meta = subagents.join(format!("{AGENT_PREFIX}{agent_id}{META_SUFFIX}"));
    qol_fs::atomic_write(&meta, resumable_meta(&found.meta).to_string().as_bytes())
        .with_context(|| format!("failed to write {}", meta.display()))?;
    if found.agent_id != agent_id || !share_transcript(&found.transcript, &transcript) {
        copy_transcript(&found.transcript, &transcript, &found.agent_id, agent_id)?;
    }
    Ok(())
}

pub(super) fn bring_here(conversations: &Path, current: &str, agent_id: &str) -> Result<bool> {
    let Some(found) = find(conversations, current, agent_id)
        .filter(|found| found.agent_id == agent_id && !found.is_current)
    else {
        return Ok(false);
    };
    bring(
        &found,
        &conversations.join(current).join("subagents"),
        agent_id,
    )?;
    Ok(true)
}

pub(super) fn fresh_id(seed: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let digest = Sha256::digest(format!("{seed}:{nanos}:{}", std::process::id()).as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("a{}", &hex[..FRESH_ID_HEX])
}

pub(super) fn adopt(
    conversations: &Path,
    current: &str,
    fork: &str,
    fresh: Option<String>,
    warn: &mut dyn FnMut(String),
) -> Result<Adopted> {
    if !is_id(current) || !is_id(fork) {
        bail!("a conversation and a fork are named by letters, digits, - and _");
    }
    let found = find(conversations, current, fork)
        .ok_or_else(|| anyhow!("no fork named {fork} has a conversation to bring back"))?;
    if let Err(error) = super::stitch::join_fork(conversations, &found.transcript, &found.agent_id)
    {
        warn(format!(
            "the fork comes back with only its conversation since the last /clear: {error:#}"
        ));
    }
    let subagents = conversations.join(current).join("subagents");
    match fresh {
        None if found.is_current => {
            if RESUME_BLOCKERS
                .iter()
                .any(|key| found.meta.contains_key(*key))
            {
                qol_fs::atomic_write(
                    &found.meta_path,
                    resumable_meta(&found.meta).to_string().as_bytes(),
                )
                .with_context(|| format!("failed to write {}", found.meta_path.display()))?;
            }
            Ok(found.adopted(found.agent_id.clone(), Brought::Here))
        }
        None => {
            bring(&found, &subagents, &found.agent_id)?;
            Ok(found.adopted(found.agent_id.clone(), Brought::Copied))
        }
        Some(agent_id) => {
            if !is_id(&agent_id) {
                bail!("the new agent id {agent_id} is not an id");
            }
            bring(&found, &subagents, &agent_id)?;
            Ok(found.adopted(agent_id, Brought::Fresh))
        }
    }
}

enum Source {
    Fork {
        fork: String,
        is_fresh: bool,
    },
    Session {
        transcript: PathBuf,
        cwd: PathBuf,
        description: String,
        title: String,
        launcher: Option<String>,
    },
}

struct AdoptArgs {
    conversations: PathBuf,
    conversation: String,
    source: Source,
}

#[derive(Default)]
struct Flags {
    conversations: Option<String>,
    conversation: Option<String>,
    fork: Option<String>,
    is_fresh: bool,
    transcript: Option<String>,
    cwd: Option<String>,
    description: Option<String>,
    title: Option<String>,
    launcher: Option<String>,
}

fn parse(args: &[OsString]) -> Result<AdoptArgs> {
    let mut flags = Flags::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index].to_str().ok_or_else(|| anyhow!("{USAGE}"))?;
        let slot = match flag {
            "--fresh" => {
                flags.is_fresh = true;
                index += 1;
                continue;
            }
            "--conversations" => &mut flags.conversations,
            "--conversation" => &mut flags.conversation,
            "--fork" => &mut flags.fork,
            "--transcript" => &mut flags.transcript,
            "--cwd" => &mut flags.cwd,
            "--description" => &mut flags.description,
            "--title" => &mut flags.title,
            "--launcher" => &mut flags.launcher,
            other => bail!("unknown adopt flag `{other}`\n{USAGE}"),
        };
        *slot = Some(flag_value(args, &mut index, flag)?);
        index += 1;
    }
    let source = match (flags.fork, flags.transcript, flags.cwd, flags.description) {
        (Some(fork), None, None, None) if flags.title.is_none() && flags.launcher.is_none() => {
            Source::Fork {
                fork,
                is_fresh: flags.is_fresh,
            }
        }
        (None, Some(transcript), Some(cwd), Some(description)) if !flags.is_fresh => {
            Source::Session {
                transcript: PathBuf::from(transcript),
                cwd: PathBuf::from(cwd),
                description,
                title: flags.title.unwrap_or_default(),
                launcher: flags.launcher,
            }
        }
        _ => bail!("{USAGE}"),
    };
    match (flags.conversations, flags.conversation) {
        (Some(conversations), Some(conversation)) => Ok(AdoptArgs {
            conversations: PathBuf::from(conversations),
            conversation,
            source,
        }),
        _ => bail!("{USAGE}"),
    }
}

pub(super) fn is_switchboards(conversations: &Path, switchboard: Option<&Path>) -> bool {
    conversations.is_absolute()
        && switchboard.is_some_and(|switchboard| {
            conversations.file_name().and_then(|name| name.to_str())
                == Some(project_dir_name(switchboard).as_str())
        })
}

pub(super) fn run(args: &[OsString], warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
    let parsed = parse(args)?;
    let switchboard = switchboard_dir();
    if !is_switchboards(&parsed.conversations, switchboard.as_deref()) {
        bail!(
            "{} is not the switchboard's conversations folder",
            parsed.conversations.display()
        );
    }
    let adopted = match &parsed.source {
        Source::Fork { fork, is_fresh } => adopt(
            &parsed.conversations,
            &parsed.conversation,
            fork,
            is_fresh.then(|| fresh_id(fork)),
            warn,
        )?,
        Source::Session {
            transcript,
            cwd,
            description,
            title,
            launcher,
        } => {
            let cwd = fs::canonicalize(cwd)
                .map(qol_platform::windows_path::strip_verbatim)
                .with_context(|| format!("{} is not an existing folder", cwd.display()))?;
            let context = super::context::whole(&cwd, &claude_home(), switchboard.as_deref());
            adopt_session(
                &parsed.conversations,
                &parsed.conversation,
                &ClosedSession {
                    transcript,
                    cwd: &cwd,
                    title,
                    description,
                    launcher: launcher.as_deref(),
                },
                &claude_homes(),
                &context,
                fresh_id(&transcript.to_string_lossy()),
            )?
        }
    };
    Ok(vec![serde_json::to_string(&adopted)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fork(conversations: &Path, conversation: &str, id: &str, meta: &str, rows: &[String]) {
        let subagents = conversations.join(conversation).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        fs::write(subagents.join(format!("agent-{id}.meta.json")), meta).unwrap();
        fs::write(
            subagents.join(format!("agent-{id}.jsonl")),
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        fs::write(conversations.join(format!("{conversation}.jsonl")), "").unwrap();
    }

    fn rows(id: &str) -> Vec<String> {
        vec![
            format!(
                r#"{{"agentId":"{id}","type":"user","message":{{"content":"remember PINEAPPLE-42"}}}}"#
            ),
            format!(
                r#"{{"agentId":"{id}","type":"assistant","message":{{"content":"agentId {id} noted"}}}}"#
            ),
            "not json".to_owned(),
        ]
    }

    fn meta(description: &str, extra: &str) -> String {
        format!(
            r#"{{"agentType":"project-fork","description":"{description}","cwd":"/work/app"{extra}}}"#
        )
    }

    fn read_meta(path: PathBuf) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn a_fork_split_by_clear_is_brought_back_with_its_earlier_rows() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        let row = |uuid: &str, parent: Option<&str>, at: &str| {
            serde_json::json!({"agentId": "a1", "type": "user", "uuid": uuid, "parentUuid": parent, "timestamp": at}).to_string()
        };
        let described = meta("fix-board: fix it", "");
        fork(
            conversations,
            "older",
            "a1",
            &described,
            &[row("u1", None, "2026-11-02T07:00:00.000Z")],
        );
        fork(
            conversations,
            "current",
            "a1",
            &described,
            &[row("u2", Some("lost"), "2026-11-02T09:00:00.000Z")],
        );
        let adopted = adopt(conversations, "current", "a1", None, &mut |_| {}).unwrap();
        assert_eq!(adopted.brought, Brought::Here);
        let joined =
            fs::read_to_string(conversations.join("current/subagents/agent-a1.jsonl")).unwrap();
        let parents: Vec<(Value, Value)> = joined
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .map(|row| (row["uuid"].clone(), row["parentUuid"].clone()))
            .collect();
        assert_eq!(
            parents,
            vec![
                (Value::from("u1"), Value::Null),
                (Value::from("u2"), Value::from("u1")),
            ]
        );
    }

    #[test]
    fn a_fork_of_an_earlier_conversation_is_copied_in_under_its_own_id_by_id_or_key_name() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "older",
            "a1",
            &meta(
                "kcd2-modding: aim the rifle",
                r#","stoppedByUser":true,"finished":true"#,
            ),
            &rows("a1"),
        );
        fs::create_dir_all(conversations.join("current")).unwrap();
        let adopted = adopt(conversations, "current", "kcd2-modding", None, &mut |_| {}).unwrap();
        assert_eq!(adopted.agent_id, "a1");
        assert_eq!(adopted.brought, Brought::Copied);
        assert_eq!(adopted.name.as_deref(), Some("kcd2-modding: aim the rifle"));
        assert_eq!(adopted.cwd.as_deref(), Some("/work/app"));
        let here = conversations.join("current").join("subagents");
        assert_eq!(
            fs::read_to_string(here.join("agent-a1.jsonl")).unwrap(),
            fs::read_to_string(conversations.join("older/subagents/agent-a1.jsonl")).unwrap(),
            "the same id keeps every row as it was"
        );
        assert_eq!(
            read_meta(here.join("agent-a1.meta.json")),
            serde_json::json!({"agentType": "project-fork", "description": "kcd2-modding: aim the rifle", "cwd": "/work/app"})
        );
        let earlier = conversations.join("older/subagents/agent-a1.jsonl");
        assert!(
            crate::file_link::is_same_file(&earlier, &here.join("agent-a1.jsonl")),
            "the earlier conversation and this one hold one file, so a restart copies nothing"
        );
        let leftovers = fs::read_dir(&here).unwrap().count();
        assert_eq!(leftovers, 2, "no partial file is left behind");
        let again = adopt(conversations, "current", "a1", None, &mut |_| {}).unwrap();
        assert_eq!(
            (again.agent_id.as_str(), again.brought),
            ("a1", Brought::Here)
        );
    }

    #[test]
    fn bringing_here_takes_a_fork_of_an_earlier_conversation_only_by_its_id() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        let headless = r#","account":"claudedd","headlessSession":"s1""#;
        fork(
            conversations,
            "older",
            "a1",
            &meta("account-friction: fix it", headless),
            &rows("a1"),
        );
        fs::create_dir_all(conversations.join("current")).unwrap();
        assert!(!bring_here(conversations, "current", "account-friction").unwrap());
        assert!(!bring_here(conversations, "current", "a2").unwrap());
        assert!(bring_here(conversations, "current", "a1").unwrap());
        let here = conversations.join("current/subagents");
        assert!(crate::file_link::is_same_file(
            &conversations.join("older/subagents/agent-a1.jsonl"),
            &here.join("agent-a1.jsonl")
        ));
        let brought = read_meta(here.join("agent-a1.meta.json"));
        assert_eq!(brought["account"], "claudedd");
        assert_eq!(brought["headlessSession"], "s1");
        assert!(
            !bring_here(conversations, "current", "a1").unwrap(),
            "a fork already in this conversation is left alone"
        );
    }

    #[test]
    fn a_transcript_cut_inside_a_row_is_copied_with_the_row_closed() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "older",
            "a1",
            &meta("fix-board: fix it", ""),
            &rows("a1"),
        );
        let earlier = conversations.join("older/subagents/agent-a1.jsonl");
        fs::write(&earlier, r#"{"agentId":"a1","type":"user"}"#).unwrap();
        fs::create_dir_all(conversations.join("current")).unwrap();

        let adopted = adopt(conversations, "current", "a1", None, &mut |_| {}).unwrap();

        assert_eq!(adopted.brought, Brought::Copied);
        let here = conversations.join("current/subagents/agent-a1.jsonl");
        assert!(!crate::file_link::is_same_file(&earlier, &here));
        assert_eq!(
            fs::read_to_string(&here).unwrap(),
            "{\"agentId\":\"a1\",\"type\":\"user\"}\n",
            "the next row Claude Code appends starts on its own line"
        );
    }

    #[test]
    fn an_empty_transcript_ends_on_a_row_and_a_missing_one_does_not() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("empty.jsonl");
        fs::write(&empty, "").unwrap();
        assert!(ends_on_a_row(&empty));
        assert!(!ends_on_a_row(&root.path().join("missing.jsonl")));
    }

    #[test]
    fn a_fresh_copy_takes_a_new_id_in_every_row_that_named_the_old_one() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "current",
            "a1",
            &meta("fix-board: fix it", r#","stoppedByUser":true"#),
            &rows("a1"),
        );
        let adopted = adopt(
            conversations,
            "current",
            "fix-board",
            Some("a2".to_owned()),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            (adopted.agent_id.as_str(), adopted.brought),
            ("a2", Brought::Fresh)
        );
        let subagents = conversations.join("current/subagents");
        let copied = fs::read_to_string(subagents.join("agent-a2.jsonl")).unwrap();
        let lines: Vec<&str> = copied.lines().collect();
        assert_eq!(lines.len(), 3);
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["agentId"], "a2");
        assert_eq!(first["message"]["content"], "remember PINEAPPLE-42");
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["agentId"], "a2");
        assert_eq!(second["message"]["content"], "agentId a1 noted");
        assert_eq!(lines[2], "not json");
        assert!(read_meta(subagents.join("agent-a2.meta.json"))
            .get("stoppedByUser")
            .is_none());
        assert!(
            subagents.join("agent-a1.jsonl").exists(),
            "the stopped fork keeps its own conversation"
        );
        let partials = fs::read_dir(&subagents)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(PARTIAL_SUFFIX)
            })
            .count();
        assert_eq!(partials, 0);
    }

    #[test]
    fn a_stopped_fork_of_this_conversation_is_made_resumable_again() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "current",
            "a1",
            &meta("fix-board: fix it", r#","stoppedByUser":true"#),
            &rows("a1"),
        );
        let subagents = conversations.join("current/subagents");
        let before = fs::read_to_string(subagents.join("agent-a1.jsonl")).unwrap();
        let adopted = adopt(conversations, "current", "a1", None, &mut |_| {}).unwrap();
        assert_eq!(adopted.brought, Brought::Here);
        assert_eq!(
            read_meta(subagents.join("agent-a1.meta.json")),
            serde_json::json!({"agentType": "project-fork", "description": "fix-board: fix it", "cwd": "/work/app"})
        );
        assert_eq!(
            fs::read_to_string(subagents.join("agent-a1.jsonl")).unwrap(),
            before
        );
    }

    #[test]
    fn the_newest_fork_with_the_key_name_wins_and_an_id_beats_a_name() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "c1",
            "a1",
            &meta("same: one", ""),
            &rows("a1"),
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
        fork(
            conversations,
            "c2",
            "a2",
            &meta("same: two", ""),
            &rows("a2"),
        );
        fork(
            conversations,
            "c2",
            "same",
            &meta("other: three", ""),
            &rows("same"),
        );
        let nested = conversations.join("c1/subagents/agent-a1");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("agent-a9.meta.json"), meta("deep: four", "")).unwrap();
        fs::write(nested.join("agent-a9.jsonl"), "{}\n").unwrap();
        fork(
            conversations,
            "c1",
            "a7",
            r#"{"agentType":"Explore","description":"explore: look"}"#,
            &rows("a7"),
        );
        let pick = |fork: &str| {
            let picked =
                adopt(conversations, "current", fork, None, &mut |_| {}).map(|one| one.agent_id);
            let _ = fs::remove_dir_all(conversations.join("current"));
            picked
        };
        assert_eq!(pick("same").unwrap(), "same");
        fs::remove_file(conversations.join("c2/subagents/agent-same.meta.json")).unwrap();
        assert_eq!(pick("same").unwrap(), "a2");
        assert_eq!(pick("deep").unwrap(), "a9");
        assert!(pick("explore").is_err());
        assert!(pick("missing").is_err());
        assert!(pick("../c1").is_err());
        assert!(adopt(conversations, "../up", "same", None, &mut |_| {}).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_transcript_that_is_a_link_is_never_a_source() {
        let root = tempfile::tempdir().unwrap();
        let conversations = root.path();
        fork(
            conversations,
            "c1",
            "a1",
            &meta("linked: one", ""),
            &rows("a1"),
        );
        let subagents = conversations.join("c1/subagents");
        fs::remove_file(subagents.join("agent-a1.jsonl")).unwrap();
        std::os::unix::fs::symlink(
            root.path().join("elsewhere"),
            subagents.join("agent-a1.jsonl"),
        )
        .unwrap();
        fs::write(root.path().join("elsewhere"), "{}\n").unwrap();
        assert!(adopt(conversations, "current", "a1", None, &mut |_| {}).is_err());
    }

    #[test]
    fn only_the_switchboards_own_conversations_folder_is_accepted() {
        let projects = std::env::temp_dir().join("projects");
        let switchboard = std::env::temp_dir().join("sessions").join("switchboard");
        let own = projects.join(project_dir_name(&switchboard));
        assert!(is_switchboards(&own, Some(&switchboard)));
        assert!(!is_switchboards(
            &projects.join("-other"),
            Some(&switchboard)
        ));
        assert!(!is_switchboards(
            Path::new(&project_dir_name(&switchboard)),
            Some(&switchboard)
        ));
        assert!(!is_switchboards(&own, None));
    }

    #[test]
    fn a_fresh_id_looks_like_a_claude_code_agent_id_and_differs_each_time() {
        let one = fresh_id("a1");
        assert_eq!(one.len(), 17);
        assert!(one.starts_with('a') && is_id(&one));
        assert_ne!(one, fresh_id("a2"));
    }

    #[test]
    fn the_flags_parse_and_a_missing_one_names_the_usage() {
        let args: Vec<OsString> = [
            "--conversations",
            "/c",
            "--conversation",
            "s",
            "--fork",
            "kcd2",
            "--fresh",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let parsed = parse(&args).unwrap();
        assert_eq!(parsed.conversations, PathBuf::from("/c"));
        assert_eq!(parsed.conversation, "s");
        assert!(matches!(
            &parsed.source,
            Source::Fork { fork, is_fresh: true } if fork == "kcd2"
        ));
        let error = parse(&args[..4]).err().unwrap().to_string();
        assert!(error.contains("--fork"), "{error}");
        assert!(parse(&[OsString::from("--bogus")]).is_err());
        let session = |extra: &[&str]| {
            let mut all = vec![
                "--conversations",
                "/c",
                "--conversation",
                "s",
                "--transcript",
                "/p/closed.jsonl",
                "--cwd",
                "/p",
                "--description",
                "kcd2: aim",
            ];
            all.extend_from_slice(extra);
            parse(&all.into_iter().map(OsString::from).collect::<Vec<_>>())
        };
        let parsed = session(&["--title", "kcd2 asldsadsad", "--launcher", "a9"]).unwrap();
        assert!(matches!(
            &parsed.source,
            Source::Session { transcript, cwd, description, title, launcher }
                if transcript == Path::new("/p/closed.jsonl")
                    && cwd == Path::new("/p")
                    && description == "kcd2: aim"
                    && title == "kcd2 asldsadsad"
                    && launcher.as_deref() == Some("a9")
        ));
        assert!(matches!(
            session(&[]).unwrap().source,
            Source::Session { title, .. } if title.is_empty()
        ));
        for refused in [&["--fresh"][..], &["--fork", "kcd2"], &["--cwd"]] {
            assert!(session(refused).is_err(), "{refused:?}");
        }
    }
}
