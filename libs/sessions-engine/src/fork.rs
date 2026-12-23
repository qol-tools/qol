use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use qol_terminal_sessions::cli::{ChatRole, ChatTurn, CliSessionInterpreter, CliToolId};
use qol_terminal_sessions::{
    SessionBinding, SessionFacts, SessionInventory, TerminalSessionService,
};
use serde::{Deserialize, Serialize};

use super::agent_policy::{AgentAssignment, AgentDispatch, AgentStatus};
use super::lineage::LineageStore;
use super::spawn::{
    config_dispatch_policy, config_spawn_cap, config_surface, resolve_spawn_cap, spawn_detached,
    SpawnCapConfig, SpawnLedger, SpawnLocks,
};

const BRIEF_MAX_BYTES: usize = 256 * 1024;
pub(super) const REMOTE_CONTROL_URL_WAIT: Duration = Duration::from_secs(5);
const REMOTE_CONTROL_URL_POLL: Duration = Duration::from_millis(250);
pub const FORK_HEADER: &str = "[qol session fork]";
const BRIEF_LEAD: &str = "Your brief is written to ";
const BRIEF_END: &str = ". Read it first";
pub(super) const REPORT_LINE: &str =
    "When you finish or get blocked, tell your parent with session_send kind report.";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct ForkRecord {
    pub(super) key: String,
    pub(super) tool: String,
    pub(super) model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    pub(super) surface: String,
    pub(super) cwd: String,
    pub(super) session: String,
    pub(super) title: String,
    pub(super) brief: String,
    pub(super) created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent_assignment: Option<AgentAssignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) prs: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct ForkOutcome {
    pub(super) session: String,
    pub(super) tool: String,
    pub(super) key: String,
    pub(super) model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) effort: Option<String>,
    pub(super) cwd: String,
    pub(super) surface: String,
    pub(super) title: String,
    pub(super) brief: String,
    pub(super) detached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) chat: Option<String>,
    pub(super) elapsed_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) remote_control_url: Option<String>,
    pub(super) instruction: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) agent_assignment: Option<AgentAssignment>,
    pub(super) agent_status: AgentStatus,
}

pub(super) struct ForkLink<'a> {
    pub(super) lineage: &'a LineageStore,
    pub(super) parent_key: Option<&'a str>,
    pub(super) report: bool,
}

pub(super) struct ForkChat {
    pub(super) source: String,
    pub(super) tool: String,
    pub(super) turns: Vec<ChatTurn>,
}

pub(super) struct ForkStore {
    dir: PathBuf,
}

impl ForkStore {
    pub(super) fn system() -> Result<Self> {
        Ok(Self::with_dir(super::bridge::trace_dir().join("forks")))
    }

    pub(super) fn with_dir(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(super) fn brief_path(&self, key: &str, created_at: u64) -> PathBuf {
        self.dir.join(format!("{}-{created_at}.md", slug(key)))
    }

    fn record_path(&self, key: &str, created_at: u64) -> PathBuf {
        self.dir.join(format!("{}-{created_at}.json", slug(key)))
    }

    pub(super) fn write_brief(&self, key: &str, created_at: u64, brief: &str) -> Result<PathBuf> {
        fs::create_dir_all(&self.dir).context("failed to create the fork directory")?;
        let path = self.brief_path(key, created_at);
        fs::write(&path, brief).context("failed to write the fork brief")?;
        Ok(path)
    }

    pub(super) fn chat_path(&self, key: &str, created_at: u64) -> PathBuf {
        self.dir.join(format!("{}-{created_at}.chat.md", slug(key)))
    }

    pub(super) fn write_chat(&self, key: &str, created_at: u64, chat: &str) -> Result<PathBuf> {
        fs::create_dir_all(&self.dir).context("failed to create the fork directory")?;
        let path = self.chat_path(key, created_at);
        fs::write(&path, chat).context("failed to write the fork chat")?;
        Ok(path)
    }

    pub(super) fn record(&self, record: &ForkRecord) -> Result<()> {
        let path = self.record_path(&record.key, record.created_at);
        let encoded = serde_json::to_string(record)?;
        qol_fs::atomic_write(&path, encoded.as_bytes()).context("failed to publish the fork record")
    }

    pub(super) fn list(&self) -> Result<Vec<ForkRecord>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error).context("failed to read the fork directory"),
        };
        let mut records = Vec::new();
        for entry in entries {
            let path = entry.context("failed to read the fork directory")?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let Ok(encoded) = fs::read_to_string(&path) else {
                continue;
            };
            let Ok(record) = serde_json::from_str::<ForkRecord>(&encoded) else {
                continue;
            };
            records.push(record);
        }
        records.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| left.key.cmp(&right.key))
        });
        Ok(records)
    }

    pub(super) fn find_brief(&self, brief: &str) -> Option<ForkRecord> {
        let path = Path::new(brief);
        if path.parent() != Some(self.dir.as_path()) {
            return None;
        }
        let encoded = fs::read_to_string(path.with_extension("json")).ok()?;
        serde_json::from_str::<ForkRecord>(&encoded)
            .ok()
            .filter(|record| record.brief == brief)
    }

    pub(super) fn find_session(&self, session: &str) -> Result<Option<ForkRecord>> {
        Ok(self
            .list()?
            .into_iter()
            .find(|record| record.session == session))
    }
}

fn slug(key: &str) -> String {
    key.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

pub(super) fn validate_brief(brief: &str) -> Result<()> {
    if brief.trim().is_empty() {
        bail!("a fork brief must not be empty: the detached architect has nothing else to go on");
    }
    if brief.len() > BRIEF_MAX_BYTES {
        bail!("fork brief exceeds {BRIEF_MAX_BYTES} bytes");
    }
    if brief
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\t' | '\r'))
    {
        bail!("fork brief contains unsupported control characters");
    }
    Ok(())
}

fn in_qol_repo(cwd: &str) -> bool {
    Path::new(cwd).components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| name.starts_with("qol-"))
    })
}

fn delivery_line(key: &str, cwd: &str) -> String {
    let (delivery, landed, failure) = match in_qol_repo(cwd) {
        true => (
            format!("When your work leaves commits on a branch, push the branch and open a pull request without asking, then arm auto-merge with `gh pr merge --auto`, unless the change involves design (UI, or architecture such as a new command, a file format or a large refactor): open that as a draft and report that it waits for the user's approval. Put `Session: {key}` as the last line of the pull request body. Never force-push, and never mark a draft ready yourself."),
            "your pull request has merged",
            "report the pull request and what broke",
        ),
        false => (
            "This is not a qol-tools repository: deliver your commits the way its own instructions (CLAUDE.md, AGENTS.md) say, and open a pull request only when they ask for one.".to_owned(),
            "your work has landed",
            "report what broke",
        ),
    };
    format!("{delivery} When {landed}, or nothing is left that anyone must do, send one line to your parent with session_send kind report and done true, then end your turn; your tab closes when that turn ends. When only the user can decide something, send it to your parent with session_send kind ask instead of asking in your own terminal; the answer comes back as a message. When a check fails and you cannot fix it, {failure} to your parent.")
}

pub(super) fn fork_prompt(
    key: &str,
    cwd: &str,
    brief_path: &Path,
    parent: Option<&str>,
    chat_path: Option<&Path>,
    report: bool,
) -> String {
    let lineage = match parent {
        Some(parent) => format!(
            "The session that forked you is `{parent}`. It has already moved on to other work and is not waiting for you."
        ),
        None => "The session that forked you has already moved on to other work and is not waiting for you.".to_owned(),
    };
    let chat = match chat_path {
        Some(path) => format!(
            "\n\nThe chat you were forked from is copied to {}. The brief is authoritative; read the chat only for context the brief lacks.",
            path.display()
        ),
        None => String::new(),
    };
    let contact = if report {
        "Do not bridge to it; report to it only with session_send kind report, as your brief says."
    } else {
        "Do not try to report back to it and do not bridge to it."
    };
    format!(
        "{FORK_HEADER}\nYou are a detached architect and this terminal is the root of a new tree. Nothing collects your result, no round is open on you, and there is no completion marker to print. Own the problem end to end and report to the user in this terminal.\n\n{BRIEF_LEAD}{}{BRIEF_END}, then work the problem.{chat}\n\n{lineage} {contact} Spawn your own lanes if you need them.\n\n{}",
        brief_path.display(),
        delivery_line(key, cwd)
    )
}

pub(super) fn brief_in_prompt(prompt: &str) -> Option<&str> {
    let rest = prompt.strip_prefix(FORK_HEADER)?;
    let start = rest.find(BRIEF_LEAD)? + BRIEF_LEAD.len();
    let rest = &rest[start..];
    Some(&rest[..rest.find(BRIEF_END)?])
}

pub(super) fn render_chat(source: &str, tool: &str, turns: &[ChatTurn]) -> String {
    let mut rendered = format!("# Chat copied from {source} ({tool})");
    for turn in turns {
        let role = match turn.role {
            ChatRole::User => "User",
            ChatRole::Assistant => "Assistant",
        };
        rendered.push_str("\n\n## ");
        rendered.push_str(role);
        rendered.push_str("\n\n");
        rendered.push_str(&turn.text);
    }
    rendered
}

fn parent_facts(terminals: &TerminalSessionService, parent: Option<&str>) -> Option<SessionFacts> {
    let binding = parent?.parse::<SessionBinding>().ok()?;
    super::bridge::resolve_target(terminals, &binding).ok()
}

pub(super) fn parent_model(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    parent: Option<&str>,
) -> Option<String> {
    let facts = parent_facts(terminals, parent)?;
    if super::switchboard::holds_switchboard_key(&facts) {
        return None;
    }
    interpreter.current_model(&facts)
}

pub(super) fn parent_tool(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    parent: Option<&str>,
) -> Option<String> {
    let facts = parent_facts(terminals, parent)?;
    Some(interpreter.describe(&facts).tool.id.to_string())
}

pub(super) fn resolve_chat_source(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    parent: Option<&str>,
) -> Option<ForkChat> {
    let parent = parent?;
    let facts = parent_facts(terminals, Some(parent))?;
    let tool = interpreter.describe(&facts).tool.id.to_string();
    let turns = interpreter.chat_transcript(&facts)?;
    Some(ForkChat {
        source: parent.to_owned(),
        tool,
        turns,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn fork(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    forks: &ForkStore,
    tool: Option<&str>,
    cwd: &str,
    key: &str,
    surface: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    title: Option<&str>,
    brief: Option<&str>,
    parent: Option<&str>,
    chat: Option<&ForkChat>,
    cap: Option<&SpawnCapConfig>,
    dry_run: bool,
    park: bool,
    dispatch: &AgentDispatch,
) -> Result<ForkOutcome> {
    fork_linked(
        terminals,
        interpreter,
        ledger,
        locks,
        forks,
        tool,
        cwd,
        key,
        surface,
        model,
        effort,
        false,
        title,
        brief,
        parent,
        chat,
        cap,
        dry_run,
        park,
        dispatch,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fork_linked(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    forks: &ForkStore,
    tool: Option<&str>,
    cwd: &str,
    key: &str,
    surface: Option<&str>,
    model: Option<&str>,
    effort: Option<&str>,
    remote_control: bool,
    title: Option<&str>,
    brief: Option<&str>,
    parent: Option<&str>,
    chat: Option<&ForkChat>,
    cap: Option<&SpawnCapConfig>,
    dry_run: bool,
    park: bool,
    dispatch: &AgentDispatch,
    link: Option<&ForkLink<'_>>,
) -> Result<ForkOutcome> {
    super::switchboard::refuse_reserved_key(key)?;
    if let Some(brief) = brief {
        validate_brief(brief)?;
    }
    let report = link.is_some_and(|link| link.report);
    if report && brief.is_none() {
        bail!("report needs a brief to carry the standing report line; a blank fork has none");
    }
    if report && link.and_then(|link| link.parent_key).is_none() {
        bail!("report needs a calling session with a spawn key, so the fork has a parent to report to");
    }
    let brief = brief.map(|brief| match report {
        true => format!("{brief}\n\n{REPORT_LINE}"),
        false => brief.to_owned(),
    });
    let brief = brief.as_deref();
    let tool = match tool {
        Some(tool) => tool.to_owned(),
        None => dispatch.resolve_launch_tool(None, model)?,
    };
    let tool_id =
        CliToolId::new(tool.clone()).map_err(|error| anyhow!("invalid tool `{tool}`: {error}"))?;
    super::launch_flags::launch_flags(&tool_id, None, effort)?;
    let remote_control_args = match remote_control {
        true => super::launch_flags::remote_control_flags(&tool_id, key)?,
        false => Vec::new(),
    };
    let admission = dispatch.admit_launch(&tool, model)?;
    let Some(model) = admission.model.as_deref() else {
        bail!(
            "a fork needs --model, a selected profile model, or spawn_model in sessions.toml so the tier is one this host may launch"
        );
    };
    let created_at = now_seconds();
    let brief_path = brief
        .map(|brief| forks.write_brief(key, created_at, brief))
        .transpose()?;
    let chat_path = match chat {
        Some(chat) if brief.is_some() && !chat.turns.is_empty() => {
            let rendered = render_chat(&chat.source, &chat.tool, &chat.turns);
            Some(forks.write_chat(key, created_at, &rendered)?)
        }
        _ => None,
    };
    let resolved_cwd = super::spawn::canonicalize_cwd(cwd)?;
    let resolved_cwd = resolved_cwd.to_string_lossy();
    let prompt = brief_path
        .as_deref()
        .map(|path| {
            fork_prompt(
                key,
                &resolved_cwd,
                path,
                parent,
                chat_path.as_deref(),
                report,
            )
        })
        .unwrap_or_default();
    let mut record = ForkRecord {
        key: key.to_owned(),
        tool: tool.clone(),
        model: model.to_owned(),
        effort: effort.map(str::to_owned),
        surface: surface.unwrap_or(super::spawn::SURFACE_TAB).to_owned(),
        cwd: cwd.to_owned(),
        session: String::new(),
        title: title.unwrap_or(key).to_owned(),
        brief: brief_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        created_at,
        parent: parent.map(str::to_owned),
        chat: chat_path.as_ref().map(|path| path.display().to_string()),
        agent_assignment: admission.assignment.clone(),
        prs: Vec::new(),
    };
    forks.record(&record)?;
    let launched = spawn_detached(
        terminals,
        interpreter,
        ledger,
        locks,
        &tool,
        cwd,
        key,
        surface,
        Some(model),
        effort,
        title,
        config_surface()?,
        cap,
        &remote_control_args,
        &prompt,
        dry_run,
        admission.assignment.as_ref(),
        park,
    )?;
    record.surface = launched.surface.to_owned();
    record.cwd = launched.cwd.clone();
    record.session = launched.session.clone();
    record.title = launched.title.clone();
    forks.record(&record)?;
    if let Some(link) = link {
        link.lineage.record(key, link.parent_key)?;
    }
    let watch = match brief_path.as_deref() {
        Some(brief) if park && !dry_run && interpreter.can_resume(&tool_id) => {
            Some(match super::park::watch_fork(
                &record.session,
                model,
                effort,
                &record.title,
                &brief.with_extension("watching"),
            ) {
                Ok(()) => " Its tab closes when its turn ends, unless the user writes in it or it parks, and its final message reaches the user as a notification.".to_owned(),
                Err(error) => format!(" CLI Sessions could not start watching it ({error:#}), so its tab stays open when its turn ends."),
            })
        }
        _ => None,
    };
    let remote_control_url = match remote_control && !dry_run {
        true => await_remote_control_url(
            terminals,
            interpreter,
            &record.session,
            REMOTE_CONTROL_URL_WAIT,
        ),
        false => None,
    };
    qol_runtime::probe!(
        "CLI_SESSION_FORK",
        "event=forked key={} tool={} model={} effort={} session={}",
        key,
        tool,
        model,
        effort.unwrap_or("default"),
        record.session
    );
    Ok(ForkOutcome {
        session: record.session.clone(),
        tool: record.tool.clone(),
        key: record.key.clone(),
        model: record.model.clone(),
        effort: record.effort.clone(),
        cwd: record.cwd.clone(),
        surface: record.surface.clone(),
        title: record.title.clone(),
        brief: record.brief.clone(),
        detached: true,
        parent: record.parent.clone(),
        chat: record.chat.clone(),
        elapsed_ms: launched.elapsed_ms,
        remote_control_url,
        instruction: format!(
            "{}{}",
            match report {
                true => "The fork is detached: no round is open on it and session_bridge will refuse it. It reports to you with session_send kind report, which you read with session_inbox. Return to your own work.",
                false => "The fork is detached: no round is open on it, session_bridge will refuse it, and it never reports back. Return to your own work.",
            },
            watch.unwrap_or_default()
        ),
        agent_assignment: record.agent_assignment.clone(),
        agent_status: AgentStatus::of(record.agent_assignment.as_ref()),
    })
}

pub(super) fn await_remote_control_url(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    session: &str,
    wait: Duration,
) -> Option<String> {
    let binding = session.parse::<SessionBinding>().ok()?;
    let deadline = Instant::now() + wait;
    loop {
        let url = super::bridge::resolve_target(terminals, &binding)
            .ok()
            .and_then(|facts| interpreter.remote_control_url(&facts));
        if url.is_some() || Instant::now() >= deadline {
            return url;
        }
        std::thread::sleep(REMOTE_CONTROL_URL_POLL);
    }
}

pub(super) fn run(args: &[OsString]) -> Result<String> {
    let parsed = parse_args(args)?;
    if parsed.help {
        return Ok(help());
    }
    let dispatch = AgentDispatch::new(config_dispatch_policy()?, parsed.assignment_request());
    let brief = match (&parsed.brief, &parsed.brief_file) {
        (Some(_), Some(_)) => bail!("pass --brief or --brief-file, not both"),
        _ if parsed.blank => None,
        (Some(brief), None) => Some(brief.clone()),
        (None, Some(path)) => Some(
            fs::read_to_string(path)
                .with_context(|| format!("failed to read the fork brief at {path}"))?,
        ),
        (None, None) => bail!("a fork needs --brief TEXT or --brief-file PATH, or --blank"),
    };
    let key = if parsed.key.is_empty() {
        default_key(brief.as_deref().unwrap_or_default())
    } else {
        parsed.key.clone()
    };
    let terminals = super::service()?;
    let interpreter = CliSessionInterpreter::system();
    let parent = parsed.parent.clone().or_else(|| {
        Some(super::bridge::driver_token(&terminals)).filter(|token| !token.is_empty())
    });
    let chat = if parsed.no_chat || parsed.blank {
        None
    } else {
        resolve_chat_source(&terminals, &interpreter, parent.as_deref())
    };
    let defaults = super::spawn::config_launch_defaults()?;
    let mut choice = super::launch::LaunchChoice {
        tool: parsed.tool.clone(),
        model: parsed.model.clone(),
        effort: parsed.effort.clone(),
        surface: parsed.surface.clone(),
        remote_control: parsed.remote_control.then_some(true),
    };
    super::launch::inherit_model(
        &mut choice,
        parent_model(&terminals, &interpreter, parent.as_deref()),
        &defaults,
        &dispatch,
    );
    let launch = super::launch::resolve(
        super::launch::LaunchKind::Fork,
        choice,
        &defaults,
        &dispatch,
        None,
    )?;
    let lineage = LineageStore::system()?;
    let parent_key = match parsed.dry_run {
        true => super::lineage::session_key(&terminals, parent.as_deref()),
        false => super::adopt::Adoption {
            terminals: &terminals,
            records: &super::record::RecordStore::system()?,
            mail: &super::mailbox::MailboxStore::system()?,
            lineage: &lineage,
            parked_dir: &qol_terminal_sessions::park::parked_dir()
                .ok_or_else(|| anyhow!("sessions data directory is unavailable"))?,
            lock: super::bridge::trace_dir().join(super::adopt::LOCK_FILE),
        }
        .fork_parent(&interpreter, parent.as_deref(), &key),
    };
    let outcome = fork_linked(
        &terminals,
        &interpreter,
        &SpawnLedger::system()?,
        &SpawnLocks::system()?,
        &ForkStore::system()?,
        Some(&launch.tool),
        &parsed.cwd,
        &key,
        launch.surface.as_deref(),
        launch.model.as_deref(),
        launch.effort.as_deref(),
        launch.remote_control,
        parsed.title.as_deref(),
        brief.as_deref(),
        parent.as_deref(),
        chat.as_ref(),
        resolve_spawn_cap(config_spawn_cap()?).as_ref(),
        parsed.dry_run,
        parsed.park,
        &dispatch,
        Some(&ForkLink {
            lineage: &lineage,
            parent_key: parent_key.as_deref(),
            report: false,
        }),
    )?;
    Ok(serde_json::to_string_pretty(&outcome)?)
}

pub(super) fn run_list(_args: &[OsString]) -> Result<Vec<String>> {
    let records = ForkStore::system()?.list()?;
    if records.is_empty() {
        return Ok(vec!["no detached forks recorded".to_owned()]);
    }
    let interpreter = CliSessionInterpreter::system();
    let live = super::service()?
        .discover()
        .unwrap_or_default()
        .iter()
        .filter_map(|session| {
            let token = session.binding().ok()?.token();
            Some((token, interpreter.remote_control_url(session)))
        })
        .collect::<Vec<_>>();
    let mut rows = Vec::with_capacity(records.len());
    for record in records {
        let brief = if record.brief.is_empty() {
            "blank"
        } else {
            record.brief.as_str()
        };
        let mut row = format!(
            "{}\t{}\t{}\t{}\t{}",
            record.key,
            record.tool,
            record.effort.as_deref().unwrap_or(&record.model),
            record.session,
            brief
        );
        let remote_control_url = live
            .iter()
            .find(|(token, _)| *token == record.session)
            .and_then(|(_, url)| url.as_deref());
        let prs = record.prs.join(",");
        for column in [
            record.chat.as_deref(),
            remote_control_url,
            Some(prs.as_str()).filter(|prs| !prs.is_empty()),
        ] {
            row.push('\t');
            row.push_str(column.unwrap_or("-"));
        }
        rows.push(row);
    }
    Ok(rows)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ForkArgs {
    pub(super) help: bool,
    pub(super) tool: Option<String>,
    pub(super) cwd: String,
    pub(super) key: String,
    pub(super) surface: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) title: Option<String>,
    pub(super) brief: Option<String>,
    pub(super) brief_file: Option<String>,
    pub(super) parent: Option<String>,
    pub(super) no_chat: bool,
    pub(super) blank: bool,
    pub(super) dry_run: bool,
    pub(super) park: bool,
    pub(super) remote_control: bool,
    pub(super) agent_profile: Option<String>,
    pub(super) task_role: Option<super::agent_policy::AgentRole>,
    pub(super) requires: Option<Vec<super::agent_policy::AgentRequirement>>,
}

impl ForkArgs {
    fn assignment_request(&self) -> super::agent_policy::AssignmentRequest {
        super::agent_policy::AssignmentRequest {
            agent_profile: self.agent_profile.clone(),
            task_role: self.task_role,
            requires: self.requires.clone(),
        }
    }
}

pub(super) fn help() -> String {
    "qol sessions fork [--tool TOOL] --cwd PATH [--key KEY] [--model MODEL] (--brief TEXT | --brief-file PATH | --blank) [--effort LEVEL] [--title TITLE] [--surface tab|os-window] [--parent SESSION] [--no-chat] [--agent-profile NAME] [--task-role ROLE] [--requires LIST] [--park] [--remote-control] [--dry-run]\n\nLaunch a detached architect: a new terminal that owns the brief end to end and never reports back. No round is opened on it, no completion marker is embedded, and session_bridge refuses it. The brief is written to a file under the sessions data dir and the launch points the new architect at that path, so a long problem statement survives argv limits and stays readable after the screen scrolls.\n\nUse it when a second problem surfaces mid-session and chasing it would cost you the thread you are already holding: fork it away at a tier that can finish it, and carry on.\n\n--tool is optional: an explicit value wins, otherwise a selected agent profile supplies its declared tool, or an unconstrained fork resolves the harness that tool_models declares for the chosen model. A model not declared for the resolved tool is refused.\n--model is optional: an explicit value wins, then the selected profile's declared model, then the model the parent session is running when tool_models and allowed_models admit it (never the switchboard's own control-chat model), then fork_model, then spawn_model in sessions.toml. A value that conflicts with the selected profile is refused, and allowed_models still governs spending, because tiers are billed per token and only the person paying picks one.\n--effort (low, medium, high, xhigh, max) goes to tools that take one: claude as --effort, pi as --thinking.\nA claude fork starts with --dangerously-skip-permissions. A claude fork into a folder Claude Code has not been told to trust (no trust record for it or a parent folder, and always the home folder) is refused before the terminal opens, naming the folder.\nWhen --parent names a live session, that session's chat is copied beside the brief and the path is added to the launch prompt; --no-chat skips the copy.\nThe parent's spawn key is recorded, so the fork can report done to it and close its own tab. An agent tab opened by hand has no key, so its first fork gives it one named after the tab, cut at 24 characters and numbered when taken; a plain shell gets none, and --dry-run gives none.\n--blank launches a fresh session with no brief, no chat copy and no launch prompt, so you type its first message; it refuses --brief and --brief-file.\n--agent-profile selects a named agent_profiles entry; --task-role is one of scout, implement, architect, review, debug; --requires is a comma-separated list drawn from image_input and visual_review, and an empty value means no requirements while an omitted flag means none were declared. The resolved assignment is recorded with the fork.\n--tool, --model, --effort and --surface values pass through [aliases] in sessions.toml (cc = \"claude\"), and fork_model, fork_effort and fork_surface fill what is left out.\n--park lets the fork close its terminal while it is parked on a long wait (qol-cli-sessions park) and reopen in a new tab when the wait ends. A fork with a brief whose tool can resume conversations is also watched from launch: its tab closes once its turn ends, unless the user writes in it or it parks, and its final message is shown in a CLI Sessions notification that reopens the conversation when clicked. Without --park, a fork stays open and a parked fork waits in its own terminal.\n--remote-control starts a claude fork with Remote Control on, named after its key, so the user can follow it from claude.ai; the printed outcome carries its remote_control_url when the session shows it within 5 seconds. fork_remote_control in sessions.toml turns it on for every claude fork, and a tool without Remote Control refuses the flag.\n--dry-run launches the harness with no prompt and types the prompt into its input without submitting, so a launch can be checked without spending tokens.\n--key defaults to the brief's first content words plus a short id, or fork-<id> when the brief has none or the fork is blank; --parent defaults to the calling terminal.\nqol sessions forks lists what has been forked.".to_owned()
}

fn default_key(brief: &str) -> String {
    super::spawn::contextual_key(brief)
        .unwrap_or_else(|| format!("fork-{}", &super::spawn::generate_key()[..8]))
}

pub(super) fn parse_args(args: &[OsString]) -> Result<ForkArgs> {
    let mut parsed = ForkArgs::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("fork arguments must be valid UTF-8"))?;
        match flag {
            "help" | "--help" | "-h" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--tool" => parsed.tool = Some(flag_value(args, &mut index, "--tool")?),
            "--cwd" => parsed.cwd = flag_value(args, &mut index, "--cwd")?,
            "--key" => parsed.key = flag_value(args, &mut index, "--key")?,
            "--surface" => parsed.surface = Some(flag_value(args, &mut index, "--surface")?),
            "--model" => parsed.model = Some(flag_value(args, &mut index, "--model")?),
            "--effort" => parsed.effort = Some(flag_value(args, &mut index, "--effort")?),
            "--title" => parsed.title = Some(flag_value(args, &mut index, "--title")?),
            "--brief" => parsed.brief = Some(flag_value(args, &mut index, "--brief")?),
            "--brief-file" => {
                parsed.brief_file = Some(flag_value(args, &mut index, "--brief-file")?)
            }
            "--parent" => parsed.parent = Some(flag_value(args, &mut index, "--parent")?),
            "--no-chat" => parsed.no_chat = true,
            "--blank" => parsed.blank = true,
            "--dry-run" => parsed.dry_run = true,
            "--park" => parsed.park = true,
            "--remote-control" => parsed.remote_control = true,
            "--agent-profile" => {
                parsed.agent_profile = Some(flag_value(args, &mut index, "--agent-profile")?)
            }
            "--task-role" => {
                let token = flag_value(args, &mut index, "--task-role")?;
                let role = super::agent_policy::AgentRole::from_token(&token).ok_or_else(|| {
                    anyhow!(
                        "unknown task role `{token}`; expected one of {}",
                        super::agent_policy::role_catalog()
                    )
                })?;
                parsed.task_role = Some(role);
            }
            "--requires" => {
                let value = flag_value(args, &mut index, "--requires")?;
                parsed.requires = Some(super::agent_policy::parse_requires(&value)?);
            }
            other => bail!("unknown fork flag `{other}`\n\n{}", help()),
        }
        index += 1;
    }
    if parsed.cwd.is_empty() {
        bail!("fork requires --cwd\n\n{}", help());
    }
    if parsed.blank && (parsed.brief.is_some() || parsed.brief_file.is_some()) {
        bail!("a blank fork takes no brief");
    }
    Ok(parsed)
}

pub(super) fn flag_value(args: &[OsString], index: &mut usize, flag: &str) -> Result<String> {
    *index += 1;
    let value = args
        .get(*index)
        .ok_or_else(|| anyhow!("{flag} requires a value"))?;
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("{flag} value must be valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const QOL_CWD: &str = "/git/worktrees/topic/qol-monorepo/libs";

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn fork_args_leave_the_tool_unset_and_require_cwd() {
        let parsed = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "chase-lockfile",
            "--model",
            "opus",
            "--effort",
            "xhigh",
            "--brief",
            "the lockfile goes stale",
        ]))
        .unwrap();
        assert_eq!(parsed.tool, None);
        assert_eq!(parsed.model.as_deref(), Some("opus"));
        assert_eq!(parsed.effort.as_deref(), Some("xhigh"));
        assert_eq!(parsed.brief.as_deref(), Some("the lockfile goes stale"));

        let profile_only = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "chase-lockfile",
            "--agent-profile",
            "worker",
            "--brief",
            "the lockfile goes stale",
        ]))
        .unwrap();
        assert_eq!(
            profile_only.model, None,
            "a selected profile supplies the model, so the parse must not require one"
        );

        let error = parse_args(&args(&["--key", "k", "--model", "opus"]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--cwd"), "{error}");
    }

    #[test]
    fn a_fork_without_a_key_is_named_after_its_brief() {
        let parsed = parse_args(&args(&["--cwd", "/work", "--brief", "b"])).unwrap();
        assert!(parsed.key.is_empty(), "{}", parsed.key);

        let key = default_key(
            "can you look into ensure all forks and bridges gain proper contextual session names?",
        );
        assert!(
            key.starts_with("forks-bridges-contextual-session-"),
            "{key}"
        );
        let key = default_key("?? !!");
        assert!(key.starts_with("fork-"), "{key}");
    }

    #[test]
    fn the_fork_prompt_points_at_the_brief_and_forbids_reporting_back() {
        let prompt = fork_prompt(
            "chase",
            QOL_CWD,
            Path::new("/data/forks/chase-1.md"),
            Some("v1:kitty:7:100"),
            None,
            false,
        );
        assert!(prompt.starts_with(FORK_HEADER), "{prompt}");
        assert!(prompt.contains("/data/forks/chase-1.md"));
        assert!(prompt.contains("detached architect"));
        assert!(prompt.contains("no completion marker"));
        assert!(prompt.contains("v1:kitty:7:100"));
        assert!(
            prompt.ends_with(&delivery_line("chase", QOL_CWD)),
            "a fork delivers its own pull request instead of asking: {prompt}"
        );
        assert!(prompt.contains("arm auto-merge with `gh pr merge --auto`"));
        assert!(prompt.contains("Put `Session: chase` as the last line"));
        assert!(prompt.contains("kind report and done true"));
        assert!(
            !prompt.contains("Completion fragments"),
            "a fork never carries a completion marker: {prompt}"
        );
        assert!(
            !prompt.contains("The chat you were forked from"),
            "without a chat copy the prompt must not name one: {prompt}"
        );
    }

    #[test]
    fn a_fork_outside_a_qol_repo_follows_that_repo_instead_of_opening_a_pull_request() {
        for cwd in [
            "/git/kcd2-m4a1",
            "/git/worktrees/kcd2-m4a1-probe",
            "/git/qolonly",
        ] {
            let prompt = fork_prompt(
                "chase",
                cwd,
                Path::new("/data/forks/chase-1.md"),
                Some("v1:kitty:7:100"),
                None,
                true,
            );
            assert!(prompt.ends_with(&delivery_line("chase", cwd)), "{prompt}");
            assert!(
                prompt.contains("open a pull request only when they ask for one"),
                "{prompt}"
            );
            assert!(!prompt.contains("gh pr merge --auto"), "{prompt}");
            assert!(!prompt.contains("Session: chase"), "{prompt}");
            assert!(prompt.contains("kind report and done true"), "{prompt}");
        }
        for cwd in [
            "/git/qol-skills",
            "/git/qol-monorepo-worktrees/topic",
            QOL_CWD,
        ] {
            assert!(
                delivery_line("chase", cwd).contains("gh pr merge --auto"),
                "{cwd}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_into_a_qol_repo_keeps_the_pull_request_delivery() {
        let root = tempfile::TempDir::new().unwrap();
        let repo = root.path().join("qol-monorepo");
        std::fs::create_dir(&repo).unwrap();
        let link = root.path().join("checkout");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        let resolved = super::super::spawn::canonicalize_cwd(&link.to_string_lossy()).unwrap();
        assert!(delivery_line("chase", &resolved.to_string_lossy()).contains("gh pr merge --auto"));
        assert!(!delivery_line("chase", &link.to_string_lossy()).contains("gh pr merge --auto"));
    }

    #[test]
    fn a_reporting_fork_prompt_points_at_session_send_instead_of_forbidding_contact() {
        let prompt = fork_prompt(
            "chase",
            QOL_CWD,
            Path::new("/data/forks/chase-1.md"),
            Some("v1:kitty:7:100"),
            None,
            true,
        );
        assert!(prompt.contains("report to it only with session_send kind report"));
        assert!(!prompt.contains("Do not try to report back"), "{prompt}");
        assert!(prompt.contains("Do not bridge to it"));
    }

    #[test]
    fn the_fork_prompt_names_the_chat_copy_when_one_exists() {
        let prompt = fork_prompt(
            "chase",
            QOL_CWD,
            Path::new("/data/forks/chase-1.md"),
            Some("v1:kitty:7:100"),
            Some(Path::new("/data/forks/chase-1.chat.md")),
            false,
        );
        assert!(prompt.contains(
            "Your brief is written to /data/forks/chase-1.md. Read it first, then work the problem."
        ));
        assert!(prompt.contains(
            "The chat you were forked from is copied to /data/forks/chase-1.chat.md. The brief is authoritative; read the chat only for context the brief lacks."
        ));
    }

    #[test]
    fn the_chat_renderer_writes_a_heading_and_one_section_per_turn() {
        let turns = vec![
            ChatTurn {
                role: ChatRole::User,
                text: "what broke?".to_owned(),
            },
            ChatTurn {
                role: ChatRole::Assistant,
                text: "the lockfile went stale".to_owned(),
            },
        ];
        assert_eq!(
            render_chat("v1:kitty:7:100", "claude", &turns),
            "# Chat copied from v1:kitty:7:100 (claude)\n\n## User\n\nwhat broke?\n\n## Assistant\n\nthe lockfile went stale"
        );
    }

    #[test]
    fn an_empty_or_oversized_brief_is_refused() {
        assert!(validate_brief("   \n")
            .unwrap_err()
            .to_string()
            .contains("must not be empty"));
        assert!(validate_brief(&"x".repeat(BRIEF_MAX_BYTES + 1))
            .unwrap_err()
            .to_string()
            .contains("exceeds"));
        validate_brief("chase the stale lockfile").unwrap();
    }

    fn fork_record(key: &str, brief: &Path) -> ForkRecord {
        ForkRecord {
            key: key.to_owned(),
            tool: "claude".to_owned(),
            model: "opus".to_owned(),
            effort: None,
            surface: "tab".to_owned(),
            cwd: "/work".to_owned(),
            session: format!("v1:kitty:{key}:1"),
            title: format!("{key} title"),
            brief: brief.display().to_string(),
            created_at: 7,
            parent: None,
            chat: None,
            agent_assignment: None,
            prs: Vec::new(),
        }
    }

    #[test]
    fn a_fork_prompt_names_its_brief_and_the_store_finds_the_record_behind_it() {
        let root = tempfile::TempDir::new().unwrap();
        let store = ForkStore::with_dir(root.path().join("forks"));
        let brief = store.write_brief("chase", 7, "the brief").unwrap();
        store.record(&fork_record("chase", &brief)).unwrap();
        for chat in [None, Some(Path::new("/data/forks/chase-7.chat.md"))] {
            let prompt = fork_prompt("chase", QOL_CWD, &brief, Some("parent"), chat, true);
            assert_eq!(
                brief_in_prompt(&prompt),
                Some(brief.display().to_string().as_str())
            );
        }
        let named = brief.display().to_string();
        assert_eq!(
            store.find_brief(&named).map(|record| record.key),
            Some("chase".to_owned())
        );
        assert_eq!(
            brief_in_prompt("Your brief is written to /x.md. Read it first"),
            None
        );
        assert_eq!(brief_in_prompt(FORK_HEADER), None);

        let outside = root.path().join("chase-7.md");
        std::fs::write(
            outside.with_extension("json"),
            serde_json::to_string(&fork_record("chase", &outside)).unwrap(),
        )
        .unwrap();
        assert!(store.find_brief(&outside.display().to_string()).is_none());
        store
            .record(&fork_record("other", Path::new("/elsewhere.md")))
            .unwrap();
        let mismatched = root.path().join("forks").join("other-7.md");
        assert!(store
            .find_brief(&mismatched.display().to_string())
            .is_none());
    }

    #[test]
    fn the_store_writes_a_brief_and_lists_records_newest_first() {
        let root = tempfile::TempDir::new().unwrap();
        let store = ForkStore::with_dir(root.path().join("forks"));
        let brief = store
            .write_brief("chase-lockfile", 100, "the lockfile goes stale")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&brief).unwrap(),
            "the lockfile goes stale"
        );
        for (key, created_at) in [("older", 100_u64), ("newer", 200)] {
            store
                .record(&ForkRecord {
                    key: key.to_owned(),
                    tool: "claude".to_owned(),
                    model: "opus".to_owned(),
                    effort: Some("xhigh".to_owned()),
                    surface: "tab".to_owned(),
                    cwd: "/work".to_owned(),
                    session: format!("v1:kitty:{key}:1"),
                    title: key.to_owned(),
                    brief: brief.display().to_string(),
                    created_at,
                    parent: None,
                    chat: None,
                    agent_assignment: None,
                    prs: Vec::new(),
                })
                .unwrap();
        }
        let records = store.list().unwrap();
        assert_eq!(
            records
                .iter()
                .map(|record| record.key.as_str())
                .collect::<Vec<_>>(),
            vec!["newer", "older"]
        );
        assert_eq!(
            store.find_session("v1:kitty:newer:1").unwrap().unwrap().key,
            "newer"
        );
        assert!(store.find_session("v1:kitty:absent:1").unwrap().is_none());
    }

    #[test]
    fn fork_args_read_the_no_chat_opt_out() {
        let parsed = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "chase-chat",
            "--brief",
            "chase it",
            "--parent",
            "v1:kitty:7:100",
            "--no-chat",
        ]))
        .unwrap();
        assert!(parsed.no_chat);
        assert_eq!(parsed.parent.as_deref(), Some("v1:kitty:7:100"));

        let default = parse_args(&args(&["--cwd", "/work", "--key", "k", "--brief", "b"]));
        assert!(!default.unwrap().no_chat, "default must copy");
    }

    #[test]
    fn fork_args_accept_blank_and_refuse_it_with_a_brief() {
        let parsed = parse_args(&args(&["--cwd", "/work", "--blank"])).unwrap();
        assert!(parsed.blank);
        assert_eq!(parsed.brief, None);

        for brief in [["--brief", "chase it"], ["--brief-file", "/work/brief.md"]] {
            let mut values = vec!["--cwd", "/work", "--blank"];
            values.extend(brief);
            let error = parse_args(&args(&values)).unwrap_err().to_string();
            assert!(error.contains("a blank fork takes no brief"), "{error}");
        }
    }

    #[test]
    fn fork_args_read_the_agent_assignment_flags() {
        let parsed = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "chase",
            "--model",
            "opus",
            "--brief",
            "chase it",
            "--agent-profile",
            "worker",
            "--task-role",
            "debug",
            "--requires",
            "image_input,visual_review",
        ]))
        .unwrap();
        let request = parsed.assignment_request();
        assert_eq!(request.agent_profile.as_deref(), Some("worker"));
        assert_eq!(
            request.task_role,
            Some(super::super::agent_policy::AgentRole::Debug)
        );
        assert_eq!(
            request.requires,
            Some(vec![
                super::super::agent_policy::AgentRequirement::ImageInput,
                super::super::agent_policy::AgentRequirement::VisualReview,
            ])
        );

        let empty = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "k",
            "--brief",
            "b",
            "--requires",
            "",
        ]))
        .unwrap();
        assert_eq!(empty.requires, Some(Vec::new()));
        assert!(!empty.assignment_request().is_unconstrained());

        let error = parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "k",
            "--model",
            "opus",
            "--brief",
            "b",
            "--task-role",
            "supervisor",
        ]))
        .unwrap_err()
        .to_string();
        assert!(error.contains("supervisor"), "{error}");
        assert!(parse_args(&args(&[
            "--cwd",
            "/work",
            "--key",
            "k",
            "--model",
            "opus",
            "--brief",
            "b",
            "--requires",
            "sight",
        ]))
        .is_err());
    }
}
