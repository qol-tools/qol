use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use qol_platform::windows_path::strip_verbatim;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::agents::{admit_model, model_admitted_as, model_admitted_for};
use super::context;
use super::fork_state::{self, ForkState};
use super::harness::SwitchboardHarness;
use super::paths::{claude_home, switchboard_dir};
use super::plugin;
use super::resume::FORK_AGENT;

pub(super) const PRE_AGENT: &str = "pre-agent";
pub(super) const FORK_CONTEXT: &str = "fork-context";
pub(super) const AGENT_ROWS: &str = "agent-rows";
pub(super) const FORK_STATES: &str = "fork-states";
pub(super) const FOLD_TRANSCRIPTS: &str = "fold-transcripts";
pub(super) const FORK_SAID: &str = "fork-said";
pub(super) const ROLE_REFRESH: &str = "role-refresh";
pub(super) const ADMIT_MODEL: &str = "admit-model";
pub(super) const ROLE_REFRESH_SLOTS: usize = 3;
pub(super) const ROLE_REFRESH_SOURCES: &str = "resume|compact";
const COMPACT_BOUNDARY: &str = "\"compact_boundary\"";
const ROLE_REFRESH_LEAD: &str = "The switchboard's instructions changed after this conversation started, and a resumed conversation keeps the system prompt it started with. The instructions below are the current ones: where they differ from the switchboard instructions in your system prompt, follow these.\n\n";
pub(super) const RETIRED_POST_AGENT: &str = "post-agent";
pub(super) const RETIRED_WORKTREE_CREATE: &str = "worktree-create";
const RETIRED_PINS: &str = "fork-pins";
const PROJECT_PREFIX: &str = "Project:";
const LAUNCHER_PREFIX: &str = "Launcher: ";
const MODEL_PREFIX: &str = "Model:";
const MODEL_ID_MARKS: &str = "_.[]-";
const BYTE_ORDER_MARK: char = '\u{FEFF}';
const NEXT_LINE: char = '\u{85}';
const FORKS_ONLY: &str = "The switchboard starts only project-forks. A code review runs inside a fork: start a project-fork for it, and that fork starts the review lanes.";
const FORMAT_HELP: &str = "A project-fork's prompt must start with the line `Project: <absolute path of an existing project folder>`, followed by the user's words.";

#[derive(Default, Deserialize)]
#[serde(default)]
struct ToolInput {
    subagent_type: Option<String>,
    prompt: Option<String>,
    model: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Payload {
    cwd: Option<String>,
    tool_input: ToolInput,
    source: Option<String>,
    transcript_path: Option<String>,
    agent_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StatesQuery {
    conversation: String,
    ids: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SaidQuery {
    conversation: String,
    id: String,
    rows: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    Deny(String),
}

fn canonical(path: &Path) -> Result<PathBuf, std::io::Error> {
    fs::canonicalize(path).map(strip_verbatim)
}

pub(super) fn check_project(prompt: &str) -> Result<(), String> {
    let first = prompt.lines().next().unwrap_or_default().trim();
    let Some(written) = first.strip_prefix(PROJECT_PREFIX).map(str::trim) else {
        return Err(format!(
            "The prompt's first line is not a project line. {FORMAT_HELP}"
        ));
    };
    let path = Path::new(written);
    if !path.is_absolute() {
        return Err(format!(
            "`{written}` is not an absolute path. {FORMAT_HELP}"
        ));
    }
    if !path.is_dir() {
        return Err(format!(
            "`{written}` is not an existing directory. {FORMAT_HELP}"
        ));
    }
    let resolved = canonical(path)
        .map_err(|error| format!("`{written}` cannot be resolved ({error}). {FORMAT_HELP}"))?;
    if resolved.as_os_str() != written {
        return Err(format!(
            "`{written}` is not the folder's own spelling, so the fork's memory would not be found. Start the prompt with `Project: {}` instead.",
            resolved.display()
        ));
    }
    Ok(())
}

fn is_plugin_space(one: char) -> bool {
    match one {
        BYTE_ORDER_MARK => true,
        NEXT_LINE => false,
        other => other.is_whitespace(),
    }
}

fn is_model_id(id: &str) -> bool {
    let mut letters = id.chars();
    letters
        .next()
        .is_some_and(|first| first.is_ascii_alphanumeric())
        && letters.all(|one| one.is_ascii_alphanumeric() || MODEL_ID_MARKS.contains(one))
}

fn model_line(prompt: &str) -> Option<&str> {
    let mut lines = prompt.split('\n').skip(1);
    let second = lines.next()?;
    let line = if second.starts_with(LAUNCHER_PREFIX) {
        lines.next()?
    } else {
        second
    };
    let id = line
        .trim_matches(is_plugin_space)
        .strip_prefix(MODEL_PREFIX)?
        .trim_matches(is_plugin_space);
    is_model_id(id).then_some(id)
}

fn model_verdict(model: &str, admit: &dyn Fn(&str) -> Result<String>) -> String {
    let admitted = if is_model_id(model) {
        admit(model)
    } else {
        Err(anyhow!("`{model}` is not a model id"))
    };
    match admitted {
        Ok(id) => json!({ "model": id }).to_string(),
        Err(error) => json!({ "refused": format!("{error:#}") }).to_string(),
    }
}

fn pre_agent(payload: &Payload, admit: &dyn Fn(&str) -> Result<()>) -> Verdict {
    let is_fork = payload.tool_input.subagent_type.as_deref() == Some(FORK_AGENT);
    if !is_fork && payload.agent_id.is_none() {
        return Verdict::Deny(FORKS_ONLY.to_owned());
    }
    let prompt = payload.tool_input.prompt.as_deref().unwrap_or_default();
    if is_fork {
        if let Err(reason) = check_project(prompt) {
            return Verdict::Deny(reason);
        }
    }
    let line = if is_fork { model_line(prompt) } else { None };
    let named = [line, payload.tool_input.model.as_deref()];
    for model in named.into_iter().flatten() {
        if let Err(error) = admit(model) {
            return Verdict::Deny(format!("{error:#}"));
        }
    }
    Verdict::Pass
}

fn unplaced_notice(switchboard: &Path, config_home: &Path) -> String {
    format!(
        "Claude Code started you in the switchboard's own folder, {}, not in your project folder, because the {} plugin, which starts each fork in its project folder, did not run. Work in the folder on the first line of your task all the same: start each Bash command with `cd <that folder> &&` until you make a worktree, and before anything else read that folder's CLAUDE.md files and your memory index, {}, where <key> is that folder's path with each character that is not a letter or digit replaced by `-`. End your final message with the line `The {} plugin did not run.`\n",
        switchboard.display(),
        plugin::NAME,
        config_home
            .join("projects")
            .join("<key>")
            .join("memory")
            .join("MEMORY.md")
            .display(),
        plugin::NAME,
    )
}

fn fork_context(
    part: usize,
    payload: &Payload,
    config_home: &Path,
    switchboard: Option<&Path>,
) -> Result<Option<String>> {
    let cwd = payload
        .cwd
        .as_deref()
        .map(Path::new)
        .ok_or_else(|| anyhow!("the hook payload carries no cwd"))?;
    let cwd = canonical(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let parts = match switchboard {
        Some(own) if own == cwd => vec![unplaced_notice(own, config_home)],
        _ => context::parts(&cwd, config_home, switchboard),
    };
    Ok(parts.get(part).map(|text| {
        let text = format!(
            "[project context part {}/{}]\n{text}",
            part + 1,
            parts.len()
        );
        json!({"hookSpecificOutput": {"hookEventName": "SubagentStart", "additionalContext": text}})
            .to_string()
    }))
}

fn refreshed_since_compaction(transcript: &str, revision: &str) -> bool {
    let rows: Vec<&str> = transcript.lines().collect();
    let start = rows
        .iter()
        .rposition(|row| row.contains(COMPACT_BOUNDARY))
        .map_or(0, |at| at + 1);
    rows[start..].iter().any(|row| row.contains(revision))
}

fn role_refresh(
    part: usize,
    payload: &Payload,
    transcript: &str,
    revision: &str,
    role: &dyn Fn() -> String,
) -> Option<String> {
    if payload.agent_id.is_some() {
        return None;
    }
    let source = payload.source.as_deref()?;
    if !ROLE_REFRESH_SOURCES.split('|').any(|one| one == source) {
        return None;
    }
    if refreshed_since_compaction(transcript, revision) {
        return None;
    }
    let parts = context::split_parts(&format!("{ROLE_REFRESH_LEAD}{}", role()));
    let text = parts.get(part)?;
    let text = format!(
        "[switchboard instructions part {}/{}]\n{text}",
        part + 1,
        parts.len()
    );
    Some(
        json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}})
            .to_string(),
    )
}

pub(super) fn current_role(harness: &dyn SwitchboardHarness, cwd: Option<&str>) -> String {
    let projects = match (crate::spawn::SpawnLedger::system(), cwd) {
        (Ok(ledger), Some(cwd)) => ledger.recent_cwds(super::PROJECTS_SHOWN, Path::new(cwd)),
        _ => Vec::new(),
    };
    super::role_with(harness, &projects)
}

fn state_entry(state: &ForkState) -> Value {
    let mut entry = json!({"state": super::rows::state_word(state)});
    if let ForkState::Waiting(pulls) = state {
        if !pulls.is_empty() {
            entry["pulls"] = json!(pulls);
        }
    }
    entry
}

fn fork_states(raw: &str) -> Result<String> {
    let query: StatesQuery = if raw.trim().is_empty() {
        StatesQuery::default()
    } else {
        serde_json::from_str(raw).context("the fork states payload is not valid JSON")?
    };
    let mut states = Map::new();
    let conversation = query.conversation.trim();
    if conversation.is_empty() {
        return Ok(Value::Object(states).to_string());
    }
    for id in &query.ids {
        let Some(transcript) = fork_state::transcript_of(Path::new(conversation), id) else {
            continue;
        };
        let state = fork_state::state(Some(fork_state::SETTLED_STATUS), Some(transcript.as_path()));
        if let Some(state) = state {
            states.insert(id.clone(), state_entry(&state));
        }
    }
    Ok(Value::Object(states).to_string())
}

fn fork_said(raw: &str) -> Result<String> {
    let query: SaidQuery =
        serde_json::from_str(raw).context("the fork said payload is not valid JSON")?;
    let said = fork_state::transcript_of(Path::new(query.conversation.trim()), &query.id)
        .map(|transcript| super::said::newest(&transcript, query.rows))
        .unwrap_or_default();
    Ok(serde_json::to_string(&said)?)
}

fn deny_json(reason: &str) -> String {
    json!({"hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
    }})
    .to_string()
}

pub(super) fn remove_retired_pins(sessions: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(sessions.join(RETIRED_PINS)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn read_payload() -> Result<Payload> {
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .context("failed to read the hook payload")?;
    if raw.trim().is_empty() {
        return Ok(Payload::default());
    }
    serde_json::from_str(&raw).context("the hook payload is not valid JSON")
}

pub(super) fn pre_agent_hook() -> Result<Vec<String>> {
    let mut lines = Vec::new();
    if let Verdict::Deny(reason) = pre_agent(&read_payload()?, &admit_model) {
        lines.push(deny_json(&reason));
    }
    Ok(lines)
}

pub(super) fn fork_context_hook(part: usize) -> Result<Vec<String>> {
    let payload = read_payload()?;
    let context = fork_context(part, &payload, &claude_home(), switchboard_dir().as_deref())?;
    Ok(context.into_iter().collect())
}

pub(super) fn admit_model_hook(model: &str) -> Result<Vec<String>> {
    Ok(vec![model_verdict(model, &model_admitted_as)])
}

pub(super) fn admit_model_hook_for(
    tool: &str,
    families: &[&str],
    model: &str,
) -> Result<Vec<String>> {
    Ok(vec![model_verdict(model, &|id| {
        model_admitted_for(tool, families, id)
    })])
}

fn usage(harness: &dyn SwitchboardHarness) -> String {
    let shared: [(&str, &str); 5] = [
        (ROLE_REFRESH, " N"),
        (AGENT_ROWS, ""),
        (FORK_STATES, ""),
        (FORK_SAID, ""),
        (FOLD_TRANSCRIPTS, " DIR"),
    ];
    let mut verbs = shared
        .iter()
        .map(|(name, takes)| format!("{name}{takes}"))
        .collect::<Vec<_>>();
    verbs.extend(
        harness
            .hook_names()
            .iter()
            .filter(|name| !shared.iter().any(|(known, _)| known == *name))
            .map(|name| (*name).to_owned()),
    );
    format!("usage: switchboard hook <{} ...>", verbs.join("|"))
}

pub(super) fn run(args: &[OsString], warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
    run_with(super::harness::active_for_env()?, args, warn)
}

pub(super) fn run_with(
    harness: &dyn SwitchboardHarness,
    args: &[OsString],
    warn: &mut dyn FnMut(String),
) -> Result<Vec<String>> {
    let name = args
        .first()
        .and_then(|arg| arg.to_str())
        .ok_or_else(|| anyhow!("{}", usage(harness)))?;
    if let Some(result) = harness.hook(name, &args[1..], warn) {
        return result;
    }
    match name {
        AGENT_ROWS => super::rows::run(),
        FORK_STATES => {
            let mut raw = String::new();
            std::io::stdin()
                .read_to_string(&mut raw)
                .context("failed to read the fork states payload")?;
            Ok(vec![fork_states(&raw)?])
        }
        FORK_SAID => {
            let mut raw = String::new();
            std::io::stdin()
                .read_to_string(&mut raw)
                .context("failed to read the fork said payload")?;
            Ok(vec![fork_said(&raw)?])
        }
        FOLD_TRANSCRIPTS => {
            let conversations = args
                .get(1)
                .map(PathBuf::from)
                .ok_or_else(|| anyhow!("{FOLD_TRANSCRIPTS} takes the conversations folder"))?;
            if !super::adopt::is_switchboards(&conversations, switchboard_dir().as_deref()) {
                bail!(
                    "{} is not the switchboard's conversations folder",
                    conversations.display()
                );
            }
            let folded = serde_json::to_string(&super::fold::fold(&conversations))?;
            Ok(vec![folded])
        }
        ROLE_REFRESH => {
            let part = args
                .get(1)
                .and_then(|arg| arg.to_str())
                .and_then(|arg| arg.parse::<usize>().ok())
                .ok_or_else(|| anyhow!("{ROLE_REFRESH} takes a part number"))?;
            let payload = read_payload()?;
            let transcript = payload
                .transcript_path
                .as_deref()
                .and_then(|path| fs::read_to_string(path).ok())
                .unwrap_or_default();
            let role = || current_role(harness, payload.cwd.as_deref());
            let revision = harness.role_revision();
            let refresh = role_refresh(part, &payload, &transcript, &revision, &role);
            Ok(refresh.into_iter().collect())
        }
        other => bail!("unknown switchboard hook `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        root: tempfile::TempDir,
        project_a: PathBuf,
        project_b: PathBuf,
    }

    fn rig() -> Rig {
        let root = tempfile::tempdir().unwrap();
        let project_a = root.path().join("a");
        let project_b = root.path().join("b");
        fs::create_dir_all(&project_a).unwrap();
        fs::create_dir_all(&project_b).unwrap();
        Rig {
            project_a: canonical(&project_a).unwrap(),
            project_b: canonical(&project_b).unwrap(),
            root,
        }
    }

    fn admit_all(_model: &str) -> Result<()> {
        Ok(())
    }

    fn admit_none(model: &str) -> Result<()> {
        bail!("model {model} is not allowed")
    }

    fn call(subagent: &str, prompt: &str) -> Payload {
        Payload {
            tool_input: ToolInput {
                subagent_type: Some(subagent.to_owned()),
                prompt: Some(prompt.to_owned()),
                model: None,
            },
            ..Payload::default()
        }
    }

    fn fork_call(project: &Path) -> Payload {
        call(
            FORK_AGENT,
            &format!("Project: {}\nfix it", project.display()),
        )
    }

    fn denied(verdict: Verdict) -> String {
        match verdict {
            Verdict::Deny(reason) => reason,
            Verdict::Pass => panic!("expected a denial"),
        }
    }

    #[test]
    fn a_missing_relative_or_nonexistent_project_is_denied_with_the_format() {
        let rig = rig();
        let missing = rig.project_a.join("gone");
        for prompt in [
            "fix it".to_owned(),
            "Project: relative/dir\nfix it".to_owned(),
            format!("Project: {}\nfix it", missing.display()),
            format!("fix it\nProject: {}", rig.project_a.display()),
        ] {
            let reason = denied(pre_agent(&call(FORK_AGENT, &prompt), &admit_all));
            assert!(reason.contains("Project: <absolute path"), "{reason}");
        }
    }

    #[test]
    fn a_project_spelled_otherwise_than_on_disk_is_denied_with_its_own_spelling() {
        let rig = rig();
        let own = rig.project_a.display().to_string();
        for written in [
            format!("{own}{}", std::path::MAIN_SEPARATOR),
            rig.project_a.join(".").display().to_string(),
            rig.project_b.join("..").join("a").display().to_string(),
        ] {
            let prompt = format!("Project: {written}\nfix it");
            let reason = denied(pre_agent(&call(FORK_AGENT, &prompt), &admit_all));
            assert!(
                reason.contains(&format!("Start the prompt with `Project: {own}` instead")),
                "{reason}"
            );
        }
        let spaced = format!("  Project:   {own}  \r\nfix it");
        assert_eq!(
            pre_agent(&call(FORK_AGENT, &spaced), &admit_all),
            Verdict::Pass
        );
    }

    #[test]
    fn the_switchboard_starts_only_forks_and_a_fork_starts_lanes_on_an_admitted_model() {
        let from_lead = call("qol-code-review:correctness-reviewer", "no project line");
        assert!(denied(pre_agent(&from_lead, &admit_all)).contains("starts only project-forks"));
        assert!(denied(pre_agent(&Payload::default(), &admit_all))
            .contains("starts only project-forks"));
        let mut from_fork = call(
            "qol-code-review:correctness-reviewer",
            "Model: opus\nno project line",
        );
        from_fork.agent_id = Some("p1".to_owned());
        assert_eq!(pre_agent(&from_fork, &admit_none), Verdict::Pass);
        from_fork.tool_input.model = Some("opus".to_owned());
        assert!(denied(pre_agent(&from_fork, &admit_none)).contains("model opus is not allowed"));
        let unscoped = call(FORK_AGENT, "no project line");
        assert!(denied(pre_agent(&unscoped, &admit_all)).contains("not a project line"));
    }

    #[test]
    fn a_model_the_policy_does_not_admit_is_denied_and_none_is_always_fine() {
        let rig = rig();
        let mut named = fork_call(&rig.project_a);
        named.tool_input.model = Some("opus".to_owned());
        let reason = denied(pre_agent(&named, &admit_none));
        assert!(reason.contains("model opus is not allowed"), "{reason}");
        assert_eq!(pre_agent(&named, &admit_all), Verdict::Pass);
        let unnamed = fork_call(&rig.project_a);
        assert_eq!(pre_agent(&unnamed, &admit_none), Verdict::Pass);
    }

    #[test]
    fn a_model_line_is_read_as_the_plugin_reads_it() {
        for (prompt, model) in [
            (
                "Project: /work\nModel: claude-mythos-5-1\nreview it",
                Some("claude-mythos-5-1"),
            ),
            (
                "Project: /work\nLauncher: whoever\nModel: claude-opus-5-5[1m]\nfix it",
                Some("claude-opus-5-5[1m]"),
            ),
            (
                "Project: /work\n  Model:gpt_9.turbo \r\nfix it",
                Some("gpt_9.turbo"),
            ),
            ("Project: /work\nModel: fable", Some("fable")),
            (
                "Project: /work\n\u{FEFF}Model:\u{FEFF}\u{2028}gpt-9-turbo\u{A0}\u{FEFF}\nfix it",
                Some("gpt-9-turbo"),
            ),
            ("Project: /work\n\u{85}Model: gpt-9-turbo\nfix it", None),
            ("Project: /work\nModel: gpt-9-turbo\u{85}\nfix it", None),
            ("Project: /work\nfix it\nModel: claude-mythos-5-1", None),
            ("Project: /work\nModel: two words\nfix it", None),
            ("Project: /work\nModel: -dash\nfix it", None),
            ("Project: /work\nModel:\nfix it", None),
            ("Project: /work\nmodel: claude-mythos-5-1\nfix it", None),
            ("Project: /work\nLauncher: whoever", None),
            (
                "Project: /work\nLauncher: whoever\nfix it\nModel: claude-mythos-5-1",
                None,
            ),
            ("Project: /work", None),
            ("", None),
        ] {
            assert_eq!(model_line(prompt), model, "{prompt}");
        }
    }

    #[test]
    fn a_model_line_passes_the_same_policy_as_the_model_parameter() {
        fn only_opus(model: &str) -> Result<()> {
            match model {
                "opus" | "claude-opus-5-5" => Ok(()),
                other => bail!("model {other} is not allowed"),
            }
        }
        let rig = rig();
        let lined = |line: &str, model: Option<&str>| {
            let mut payload = call(
                FORK_AGENT,
                &format!("Project: {}\n{line}\nfix it", rig.project_a.display()),
            );
            payload.tool_input.model = model.map(str::to_owned);
            payload
        };
        let refused = denied(pre_agent(&lined("Model: gpt-9-turbo", None), &only_opus));
        assert!(
            refused.contains("model gpt-9-turbo is not allowed"),
            "{refused}"
        );
        let marked = denied(pre_agent(
            &lined("\u{FEFF}Model: gpt-9-turbo", None),
            &only_opus,
        ));
        assert!(
            marked.contains("model gpt-9-turbo is not allowed"),
            "{marked}"
        );
        let launched = "Launcher: whoever\nModel: gpt-9-turbo";
        let refused = denied(pre_agent(&lined(launched, Some("opus")), &only_opus));
        assert!(
            refused.contains("model gpt-9-turbo is not allowed"),
            "{refused}"
        );
        let refused = denied(pre_agent(
            &lined("Model: claude-opus-5-5", Some("haiku")),
            &only_opus,
        ));
        assert!(refused.contains("model haiku is not allowed"), "{refused}");
        for passing in [
            lined("Model: claude-opus-5-5", None),
            lined("Model: claude-opus-5-5", Some("opus")),
            lined("Model: two words", None),
            lined("fix it\nModel: gpt-9-turbo", None),
        ] {
            assert_eq!(pre_agent(&passing, &only_opus), Verdict::Pass);
        }
        let mut lane = call(
            "qol-code-review:correctness-reviewer",
            "Project: /work\nModel: gpt-9-turbo",
        );
        lane.agent_id = Some("p1".to_owned());
        assert_eq!(pre_agent(&lane, &only_opus), Verdict::Pass);
    }

    fn context_line(line: &str) -> String {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            value["hookSpecificOutput"]["hookEventName"],
            "SubagentStart"
        );
        value["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn fork_context_prints_the_part_as_subagent_start_json_and_nothing_past_the_end() {
        let rig = rig();
        let home = rig.root.path().join("home");
        let board = rig.root.path().join("board");
        let payload = Payload {
            cwd: Some(rig.project_a.join(".").to_string_lossy().into_owned()),
            ..Payload::default()
        };
        let text = context_line(
            &fork_context(0, &payload, &home, Some(&board))
                .unwrap()
                .unwrap(),
        );
        assert!(
            text.starts_with(&format!(
                "[project context part 1/1]\nYour project folder is {}.",
                rig.project_a.display()
            )),
            "{text}"
        );
        assert!(fork_context(0, &Payload::default(), &home, None).is_err());
        assert_eq!(fork_context(9, &payload, &home, None).unwrap(), None);
    }

    #[test]
    fn a_fork_started_in_the_switchboard_folder_is_told_to_work_in_its_project() {
        let rig = rig();
        let home = rig.root.path().join("home");
        let board = rig.project_b.clone();
        let payload = Payload {
            cwd: Some(board.to_string_lossy().into_owned()),
            ..Payload::default()
        };
        let text = context_line(
            &fork_context(0, &payload, &home, Some(&board))
                .unwrap()
                .unwrap(),
        );
        assert!(text.starts_with("[project context part 1/1]\n"), "{text}");
        for needle in [
            format!("the switchboard's own folder, {}", board.display()),
            "the qol-switchboard plugin".to_owned(),
            "`cd <that folder> &&`".to_owned(),
            home.join("projects")
                .join("<key>")
                .join("memory")
                .join("MEMORY.md")
                .display()
                .to_string(),
            "End your final message with the line `The qol-switchboard plugin did not run.`"
                .to_owned(),
        ] {
            assert!(text.contains(&needle), "{needle}: {text}");
        }
        assert_eq!(
            fork_context(1, &payload, &home, Some(&board)).unwrap(),
            None
        );
    }

    #[test]
    fn the_retired_worktree_hooks_tell_an_old_switchboard_to_restart() {
        run(&[OsString::from("post-agent")], &mut |_| {}).unwrap();
        let error = run(&[OsString::from("worktree-create")], &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("close the switchboard and open it again"),
            "{error}"
        );
        let error = run(&[OsString::from("bogus")], &mut |_| {})
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown switchboard hook `bogus`"),
            "{error}"
        );
    }

    #[test]
    fn the_retired_pins_folder_is_removed_and_a_missing_one_is_fine() {
        let root = tempfile::tempdir().unwrap();
        let session = root.path().join(RETIRED_PINS).join("session-1");
        fs::create_dir_all(&session).unwrap();
        fs::write(session.join("agent-a"), "/work/app").unwrap();
        fs::write(root.path().join("kept"), "").unwrap();
        remove_retired_pins(root.path()).unwrap();
        assert!(!root.path().join(RETIRED_PINS).exists());
        assert!(root.path().join("kept").exists());
        remove_retired_pins(root.path()).unwrap();
    }

    #[test]
    fn fork_states_reads_each_fork_from_what_it_left_running() {
        use super::super::background::fixtures::waiting;
        use super::super::background::HOLD_COMMAND;
        let root = tempfile::tempdir().unwrap();
        let conversation = root.path().join("c0ab.jsonl");
        let subagents = root.path().join("c0ab").join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let hold = waiting("bhold", HOLD_COMMAND);
        for (id, transcript) in [
            (
                "a1",
                [
                    hold.clone(),
                    waiting(
                        "bwatch",
                        "node /x/bin/pr-watch.cjs https://github.com/o/r/pull/7 --pretty",
                    ),
                ]
                .concat(),
            ),
            ("a2", hold.clone()),
            ("a3", String::new()),
            (
                "a4",
                [hold, waiting("bci", "gh run watch 42 --repo o/r")].concat(),
            ),
        ] {
            fs::write(subagents.join(format!("agent-{id}.jsonl")), transcript).unwrap();
        }
        let query = json!({
            "conversation": conversation.to_string_lossy(),
            "ids": ["a1", "a2", "a3", "a4", "a5", "../a1", ""],
        });
        let states: serde_json::Value =
            serde_json::from_str(&fork_states(&query.to_string()).unwrap()).unwrap();
        assert_eq!(
            states,
            json!({
                "a1": {"state": "waiting", "pulls": ["https://github.com/o/r/pull/7"]},
                "a2": {"state": "your turn"},
                "a3": {"state": "idle"},
                "a4": {"state": "waiting"},
                "a5": {"state": "idle"},
            })
        );
        assert_eq!(fork_states("").unwrap(), "{}");
        assert_eq!(
            fork_states(&json!({"conversation": " ", "ids": ["a1"]}).to_string()).unwrap(),
            "{}"
        );
        assert!(fork_states("{").is_err());
    }

    #[test]
    fn fork_said_reads_the_newest_words_of_one_fork_from_its_transcript() {
        let root = tempfile::tempdir().unwrap();
        let subagents = root.path().join("c0").join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let rows = [
            json!({"type": "user", "message": {"content": "pick one"}}),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Amber or teal?"}]}}),
        ];
        fs::write(
            subagents.join("agent-a1.jsonl"),
            rows.iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let conversation = root.path().join("c0.jsonl");
        let query =
            |id: &str| json!({"conversation": conversation, "id": id, "rows": 5}).to_string();

        let said: Value = serde_json::from_str(&fork_said(&query("a1")).unwrap()).unwrap();

        assert_eq!(
            said,
            json!([
                {"role": "user", "text": "pick one"},
                {"role": "assistant", "text": "Amber or teal?"},
            ])
        );
        assert_eq!(fork_said(&query("missing")).unwrap(), "[]");
        assert_eq!(fork_said(&query("../a1")).unwrap(), "[]");
        assert!(fork_said("{").is_err());
    }

    #[test]
    fn the_usage_names_every_hook_verb() {
        let error = run(&[], &mut |_| {}).unwrap_err().to_string();
        for verb in [
            PRE_AGENT,
            FORK_CONTEXT,
            ROLE_REFRESH,
            AGENT_ROWS,
            FORK_STATES,
            FORK_SAID,
            FOLD_TRANSCRIPTS,
            super::super::chords::RELEASE,
            ADMIT_MODEL,
            super::super::accounts::ACCOUNTS,
            super::super::accounts::NEW_FORKS_ACCOUNT,
            super::super::turn::FORK_TURN,
        ] {
            assert!(error.contains(verb), "{verb}: {error}");
        }
        assert!(!error.contains(" |"), "{error}");
    }

    #[test]
    fn a_model_is_answered_with_the_id_it_runs_as_or_with_why_it_may_not_run() {
        type Admit<'a> = &'a dyn Fn(&str) -> Result<String>;
        fn as_opus(_model: &str) -> Result<String> {
            Ok("claude-opus-5-5".to_owned())
        }
        fn refuse(model: &str) -> Result<String> {
            bail!("model {model} is not allowed")
        }
        let cases: [(&str, Admit, Value); 4] = [
            ("opus-5.5", &as_opus, json!({ "model": "claude-opus-5-5" })),
            (
                "gpt-9-turbo",
                &refuse,
                json!({ "refused": "model gpt-9-turbo is not allowed" }),
            ),
            (
                "two words",
                &as_opus,
                json!({ "refused": "`two words` is not a model id" }),
            ),
            ("", &as_opus, json!({ "refused": "`` is not a model id" })),
        ];
        for (model, admit, verdict) in cases {
            let answered: Value = serde_json::from_str(&model_verdict(model, admit)).unwrap();
            assert_eq!(answered, verdict, "{model}");
        }
    }

    #[test]
    fn the_deny_output_has_the_pre_tool_use_shape() {
        let value: serde_json::Value = serde_json::from_str(&deny_json("why")).unwrap();
        assert_eq!(value["hookSpecificOutput"]["permissionDecision"], "deny");
        assert_eq!(
            value["hookSpecificOutput"]["permissionDecisionReason"],
            "why"
        );
        assert_eq!(value["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    }

    fn session_start(source: &str) -> Payload {
        Payload {
            source: Some(source.to_owned()),
            ..Payload::default()
        }
    }

    fn refreshed(
        part: usize,
        source: &str,
        transcript: &str,
        role: &str,
    ) -> Option<serde_json::Value> {
        let role = role.to_owned();
        role_refresh(
            part,
            &session_start(source),
            transcript,
            "Switchboard role revision new.",
            &move || role.clone(),
        )
        .map(|line| serde_json::from_str(&line).unwrap())
    }

    #[test]
    fn a_resumed_or_compacted_switchboard_gets_the_current_role_until_it_holds_it() {
        let role = "the role\nSwitchboard role revision new.";
        let stale = "{\"type\":\"attachment\",\"x\":\"Switchboard role revision old.\"}\n";
        for source in ["resume", "compact"] {
            let value = refreshed(0, source, stale, role).unwrap();
            assert_eq!(value["hookSpecificOutput"]["hookEventName"], "SessionStart");
            let text = value["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert!(text.starts_with("[switchboard instructions part 1/1]\n"));
            assert!(text.contains(ROLE_REFRESH_LEAD));
            assert!(text.ends_with(role));
            assert!(refreshed(1, source, stale, role).is_none());
        }
        assert!(refreshed(0, "startup", stale, role).is_none());
        assert!(refreshed(0, "clear", stale, role).is_none());
        let current = format!("{stale}{{\"x\":\"Switchboard role revision new.\"}}\n");
        assert!(refreshed(0, "resume", &current, role).is_none());
        let compacted =
            format!("{current}{{\"type\":\"system\",\"subtype\":\"compact_boundary\"}}\n");
        assert!(refreshed(0, "compact", &compacted, role).is_some());
    }

    #[test]
    fn a_compacted_fork_never_gets_the_switchboard_role() {
        let fork = Payload {
            source: Some("compact".to_owned()),
            agent_id: Some("a98240eac4ac87bac".to_owned()),
            ..Payload::default()
        };
        let role = || "the role".to_owned();
        assert!(role_refresh(0, &fork, "", "Switchboard role revision new.", &role).is_none());
    }

    #[test]
    fn a_long_role_is_split_over_the_refresh_slots() {
        let role = format!("{}\n", "r".repeat(99)).repeat(context::PART_CHARS / 100 + 1);
        let first = refreshed(0, "resume", "", &role).unwrap();
        let second = refreshed(1, "resume", "", &role).unwrap();
        let text = |value: &serde_json::Value| {
            value["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert!(text(&first).starts_with("[switchboard instructions part 1/2]\n"));
        assert!(text(&second).starts_with("[switchboard instructions part 2/2]\n"));
        assert!(refreshed(ROLE_REFRESH_SLOTS - 1, "resume", "", &role).is_none());
        let full = super::super::role(&[]);
        assert!(
            context::split_parts(&format!("{ROLE_REFRESH_LEAD}{full}")).len() <= ROLE_REFRESH_SLOTS
        );
    }
}
