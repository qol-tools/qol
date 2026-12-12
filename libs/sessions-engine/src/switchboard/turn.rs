use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, bail, Context, Result};
use qol_agent_launch::account::{self, LaneExecCommand};
use qol_agent_launch::setup::{self, LaunchDefaults};
use qol_terminal_sessions::cli::{CliLaunchProgram, CliSessionInterpreter, CliToolId};
use serde::Serialize;
use serde_json::Value;

use super::accounts::Account;
use super::adopt::is_real_file;
use super::adopt_session::{
    fresh_uuid, is_boundary, mark_sidechain, new_fork_meta, text_of, Row, KEPT_TYPES,
};
use super::fork_state::{is_agent_id, meta_path};
use super::paths::{conversations_dir, projects_dir, switchboard_dir};
use super::{fork_state, LANE_EXEC_PREFIX};
use crate::fork::flag_value;

pub(super) const FORK_TURN: &str = "fork-turn";
const TURNS_DIR: &str = "fork-turns";
const CLAUDE: &str = "claude";
const ARTIFACT_ENV: &str = "CLAUDE_CODE_ARTIFACT";
const HEADLESS_SESSION: &str = "headlessSession";
const ACCOUNT: &str = "account";
const PID_WAIT: Duration = Duration::from_secs(15);
const PID_POLL: Duration = Duration::from_millis(50);
const UNWRITTEN_LOCK_AGE: Duration = Duration::from_secs(30);
const USAGE: &str = "usage: switchboard hook fork-turn --conversations <dir> --conversation <id> --fork <agent id> --account <name> --cwd <project folder> --prompt-file <path> [--model <id>] [--effort <level>] [--description <key-name>]\n       switchboard hook fork-turn --check --fork <agent id>\nA started turn prints {\"pid\", \"log\", \"session\", \"done\"} and exits 0; a turn already running for the fork prints {\"busy\": true, \"log\", \"done\"} and exits 0; --check prints {\"running\": <bool>, \"done\": <bool>}.";

struct TurnArgs {
    conversations: PathBuf,
    conversation: String,
    fork: String,
    account: String,
    cwd: PathBuf,
    prompt_file: PathBuf,
    model: Option<String>,
    effort: Option<String>,
    description: Option<String>,
    wait: Option<Wait>,
}

struct Wait {
    session: String,
    rows: usize,
}

#[derive(Serialize)]
struct Started {
    pid: u32,
    log: String,
    session: String,
    done: String,
}

#[derive(Serialize)]
struct BusyReport {
    busy: bool,
    log: String,
    done: String,
}

#[derive(Serialize)]
struct Checked {
    running: bool,
    done: bool,
}

#[derive(Serialize)]
struct Done {
    exit_code: Option<i32>,
    rows_added: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

struct Prepared {
    session: String,
    rows: usize,
}

#[derive(Debug)]
struct LockBusy(PathBuf);

impl fmt::Display for LockBusy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a turn already runs for this fork ({}); wait for its done file",
            self.0.display()
        )
    }
}

impl std::error::Error for LockBusy {}

struct Lock {
    path: PathBuf,
    armed: bool,
}

impl Lock {
    fn acquire(path: &Path, pid: u32) -> Result<Self> {
        for _ in 0..2 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut file) => {
                    let lock = Self {
                        path: path.to_path_buf(),
                        armed: true,
                    };
                    file.write_all(pid.to_string().as_bytes())
                        .with_context(|| format!("failed to write {}", path.display()))?;
                    return Ok(lock);
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    if holder_alive(path) {
                        return Err(LockBusy(path.to_path_buf()).into());
                    }
                    let _ = fs::remove_file(path);
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("failed to create {}", path.display()))
                }
            }
        }
        bail!("could not take {}", path.display())
    }

    fn adopt(path: &Path, pid: u32) -> Result<Self> {
        if !is_real_file(path) {
            bail!("{} is gone, so this turn was cancelled", path.display());
        }
        qol_fs::atomic_write(path, pid.to_string().as_bytes())
            .with_context(|| format!("failed to write {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            armed: true,
        })
    }

    fn hand_off(mut self) {
        self.armed = false;
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn holder_alive(path: &Path) -> bool {
    let text = fs::read_to_string(path).unwrap_or_default();
    match text.trim().parse::<u32>() {
        Ok(pid) => !qol_process::is_pid_gone(pid),
        Err(_) => fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_none_or(|age| age < UNWRITTEN_LOCK_AGE),
    }
}

fn parse(args: &[OsString]) -> Result<TurnArgs> {
    let mut conversations = None;
    let mut conversation = None;
    let mut fork = None;
    let mut account = None;
    let mut cwd = None;
    let mut prompt_file = None;
    let mut model = None;
    let mut effort = None;
    let mut description = None;
    let mut session = None;
    let mut rows = None;
    let mut is_wait = false;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("fork-turn arguments must be valid UTF-8"))?;
        let slot = match flag {
            "--wait" => {
                is_wait = true;
                index += 1;
                continue;
            }
            "--conversations" => &mut conversations,
            "--conversation" => &mut conversation,
            "--fork" => &mut fork,
            "--account" => &mut account,
            "--cwd" => &mut cwd,
            "--prompt-file" => &mut prompt_file,
            "--model" => &mut model,
            "--effort" => &mut effort,
            "--description" => &mut description,
            "--session" => &mut session,
            "--rows" => &mut rows,
            other => bail!("unknown fork-turn flag `{other}`\n{USAGE}"),
        };
        *slot = Some(flag_value(args, &mut index, flag)?);
        index += 1;
    }
    let wait = match (is_wait, session, rows) {
        (false, None, None) => None,
        (true, Some(session), Some(rows)) => Some(Wait {
            session,
            rows: rows.parse().map_err(|_| anyhow!("--rows is a row count"))?,
        }),
        _ => bail!("{USAGE}"),
    };
    match (conversations, conversation, fork, account, cwd, prompt_file) {
        (
            Some(conversations),
            Some(conversation),
            Some(fork),
            Some(account),
            Some(cwd),
            Some(prompt_file),
        ) => Ok(TurnArgs {
            conversations: PathBuf::from(conversations),
            conversation,
            fork,
            account,
            cwd: PathBuf::from(cwd),
            prompt_file: PathBuf::from(prompt_file),
            model,
            effort,
            description,
            wait,
        }),
        _ => bail!("{USAGE}"),
    }
}

pub(super) fn turns_dir() -> Result<PathBuf> {
    qol_config::data_subdir("sessions")
        .map(|dir| dir.join(TURNS_DIR))
        .context("the sessions data folder is unknown")
}

fn lock_path(dir: &Path, fork: &str) -> PathBuf {
    dir.join(format!("{fork}.lock"))
}

fn log_path(dir: &Path, fork: &str) -> PathBuf {
    dir.join(format!("{fork}.log"))
}

fn done_path(dir: &Path, fork: &str) -> PathBuf {
    dir.join(format!("{fork}.done.json"))
}

fn transcript_path(args: &TurnArgs) -> Result<PathBuf> {
    let switchboard = switchboard_dir();
    if !super::adopt::is_switchboards(&args.conversations, switchboard.as_deref()) {
        bail!(
            "{} is not the switchboard's conversations folder",
            args.conversations.display()
        );
    }
    if !super::adopt::is_id(&args.conversation) {
        bail!("a conversation is named by letters, digits, - and _");
    }
    let conversations = gathered_conversations(
        &args.conversations,
        &args.conversation,
        &super::paths::gather_homes(),
    );
    let transcript = fork_state::transcript_of(
        &conversations.join(format!("{}.jsonl", args.conversation)),
        &args.fork,
    )
    .with_context(|| format!("`{}` is not an agent id", args.fork))?;
    Ok(transcript)
}

fn gathered_conversations(conversations: &Path, conversation: &str, homes: &[PathBuf]) -> PathBuf {
    if conversations.join(conversation).is_dir() {
        return conversations.to_path_buf();
    }
    let Some(name) = conversations.file_name() else {
        return conversations.to_path_buf();
    };
    homes
        .iter()
        .map(|home| projects_dir(home).join(name))
        .find(|dir| dir.join(conversation).is_dir())
        .unwrap_or_else(|| conversations.to_path_buf())
}

fn locate(args: &TurnArgs) -> Result<PathBuf> {
    let transcript = transcript_path(args)?;
    if !is_real_file(&transcript) {
        bail!("{} is not a fork transcript", transcript.display());
    }
    Ok(transcript)
}

fn brought_from_earlier(transcript: &Path, fork: &str) -> Result<bool> {
    let Some(conversation) = transcript.parent().and_then(Path::parent) else {
        return Ok(false);
    };
    let (Some(conversations), Some(current)) = (
        conversation.parent(),
        conversation.file_name().and_then(|name| name.to_str()),
    ) else {
        return Ok(false);
    };
    super::adopt::bring_here(conversations, current, fork).with_context(|| {
        format!(
            "failed to bring {fork} from an earlier switchboard conversation into {}",
            conversation.display()
        )
    })
}

fn ensure_transcript(
    transcript: &Path,
    fork: &str,
    description: Option<&str>,
    cwd: &Path,
    account: &str,
) -> Result<()> {
    match fs::symlink_metadata(transcript) {
        Ok(_) if is_real_file(transcript) => return Ok(()),
        Ok(_) => bail!("{} is not a fork transcript", transcript.display()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("failed to inspect {}", transcript.display()))
        }
    }
    if brought_from_earlier(transcript, fork)? {
        return Ok(());
    }
    let description = description
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .with_context(|| {
            format!(
                "{} does not exist yet, so a new fork needs --description <key-name>",
                transcript.display()
            )
        })?;
    if let Some(folder) = transcript.parent() {
        fs::create_dir_all(folder)
            .with_context(|| format!("failed to create {}", folder.display()))?;
    }
    let mut meta = new_fork_meta(cwd, description, fork);
    meta[ACCOUNT] = Value::String(account.to_owned());
    meta[HEADLESS_SESSION] = Value::String(fresh_uuid(fork));
    let meta_file = meta_path(transcript);
    qol_fs::atomic_write(&meta_file, meta.to_string().as_bytes())
        .with_context(|| format!("failed to write {}", meta_file.display()))?;
    qol_fs::atomic_write(transcript, b"")
        .with_context(|| format!("failed to write {}", transcript.display()))
}

fn whole_rows(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn row_of(line: &str) -> Option<Row> {
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Object(row)) => Some(row),
        _ => None,
    }
}

fn session_rows(transcript: &str, session: &str) -> Vec<String> {
    transcript
        .lines()
        .filter_map(row_of)
        .filter_map(|mut row| {
            row.insert("isSidechain".to_owned(), Value::Bool(false));
            row.remove("agentId");
            row.insert("sessionId".to_owned(), Value::String(session.to_owned()));
            serde_json::to_string(&Value::Object(row)).ok()
        })
        .collect()
}

fn known_uuids(transcript: &str) -> (HashSet<String>, Option<String>) {
    let mut known = HashSet::new();
    let mut last = None;
    for row in transcript.lines().filter_map(row_of) {
        if let Some(uuid) = text_of(&row, "uuid") {
            known.insert(uuid.to_owned());
            last = Some(uuid.to_owned());
        }
    }
    (known, last)
}

fn rows_past(
    session: &str,
    skip: usize,
    transcript: &str,
    agent_id: &str,
    conversation: &str,
) -> Vec<String> {
    let (mut known, mut parent) = known_uuids(transcript);
    let mut lines = Vec::new();
    for mut row in session.lines().skip(skip).filter_map(row_of) {
        let Some(uuid) = text_of(&row, "uuid").map(str::to_owned) else {
            continue;
        };
        if !KEPT_TYPES.contains(&text_of(&row, "type").unwrap_or_default()) {
            continue;
        }
        let boundary = is_boundary(&row);
        let linked = text_of(&row, "parentUuid").is_some_and(|parent| known.contains(parent));
        if !linked && !boundary {
            row.insert(
                "parentUuid".to_owned(),
                parent.clone().map_or(Value::Null, Value::String),
            );
        }
        mark_sidechain(&mut row, agent_id, conversation);
        if !boundary {
            row.remove("logicalParentUuid");
        }
        let Ok(line) = serde_json::to_string(&Value::Object(row)) else {
            continue;
        };
        known.insert(uuid.clone());
        parent = Some(uuid);
        lines.push(line);
    }
    lines
}

fn extended(
    existing: &[u8],
    session: &[u8],
    skip: usize,
    agent_id: &str,
    conversation: &str,
) -> (Vec<u8>, usize) {
    let lines = rows_past(
        &whole_rows(session),
        skip,
        &String::from_utf8_lossy(existing),
        agent_id,
        conversation,
    );
    let mut bytes = existing.to_vec();
    if !lines.is_empty() && !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    for line in &lines {
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
    }
    (bytes, lines.len())
}

fn session_file(config_dir: &Path, cwd: &Path, session: &str) -> PathBuf {
    conversations_dir(config_dir, cwd).join(format!("{session}.jsonl"))
}

fn prepare(
    transcript: &Path,
    fork: &str,
    config_dir: &Path,
    cwd: &Path,
    account: &str,
) -> Result<Prepared> {
    let meta_file = meta_path(transcript);
    let Value::Object(mut meta) = serde_json::from_slice::<Value>(
        &fs::read(&meta_file).with_context(|| format!("failed to read {}", meta_file.display()))?,
    )
    .with_context(|| format!("{} is not JSON", meta_file.display()))?
    else {
        bail!("{} is not a JSON object", meta_file.display());
    };
    let session = text_of(&meta, HEADLESS_SESSION)
        .map(str::to_owned)
        .unwrap_or_else(|| fresh_uuid(fork));
    let changed = text_of(&meta, HEADLESS_SESSION) != Some(session.as_str())
        || text_of(&meta, ACCOUNT) != Some(account);
    if changed {
        meta.insert(ACCOUNT.to_owned(), Value::String(account.to_owned()));
        meta.insert(HEADLESS_SESSION.to_owned(), Value::String(session.clone()));
        qol_fs::atomic_write(
            &meta_file,
            serde_json::to_string(&Value::Object(meta))?.as_bytes(),
        )
        .with_context(|| format!("failed to write {}", meta_file.display()))?;
    }
    let bytes =
        fs::read(transcript).with_context(|| format!("failed to read {}", transcript.display()))?;
    let lines = session_rows(&whole_rows(&bytes), &session);
    let destination = session_file(config_dir, cwd, &session);
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder)
            .with_context(|| format!("failed to create {}", folder.display()))?;
    }
    if lines.is_empty() {
        match fs::remove_file(&destination) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                return Err(error)
                    .with_context(|| format!("failed to remove {}", destination.display()))
            }
            _ => {}
        }
    } else {
        let mut body = String::new();
        for line in &lines {
            body.push_str(line);
            body.push('\n');
        }
        qol_fs::atomic_write(&destination, body.as_bytes())
            .with_context(|| format!("failed to write {}", destination.display()))?;
    }
    Ok(Prepared {
        session,
        rows: lines.len(),
    })
}

fn canonical_cwd(cwd: &Path) -> Result<PathBuf> {
    fs::canonicalize(cwd)
        .map(qol_platform::windows_path::strip_verbatim)
        .ok()
        .filter(|dir| dir.is_dir())
        .with_context(|| format!("{} is not an existing project folder", cwd.display()))
}

fn claude_tool() -> Result<CliToolId> {
    CliToolId::new(CLAUDE.to_owned()).map_err(|error| anyhow!("invalid tool `{CLAUDE}`: {error}"))
}

fn ensure_trusted(account: &Account, cwd: &Path) -> Result<()> {
    let tool = claude_tool()?;
    let interpreter = CliSessionInterpreter::system();
    match interpreter.launch_blocker_for(&tool, cwd, Some(&account.config_dir)) {
        Some(reason) => bail!(
            "refusing a fork turn in {} on the account {}: {reason}",
            cwd.display(),
            account.name
        ),
        None => Ok(()),
    }
}

fn done_error(done: &Path) -> Option<String> {
    let text = fs::read_to_string(done).ok()?;
    let value = serde_json::from_str::<Value>(&text).ok()?;
    value.get("error")?.as_str().map(str::to_owned)
}

fn wait_args(args: &TurnArgs, cwd: &Path, prompt_file: &Path, prepared: &Prepared) -> Vec<String> {
    let mut wait = vec![
        "sessions".to_owned(),
        "switchboard".to_owned(),
        "hook".to_owned(),
        FORK_TURN.to_owned(),
        "--wait".to_owned(),
        "--conversations".to_owned(),
        args.conversations.to_string_lossy().into_owned(),
        "--conversation".to_owned(),
        args.conversation.clone(),
        "--fork".to_owned(),
        args.fork.clone(),
        "--account".to_owned(),
        args.account.clone(),
        "--cwd".to_owned(),
        cwd.to_string_lossy().into_owned(),
        "--prompt-file".to_owned(),
        prompt_file.to_string_lossy().into_owned(),
        "--session".to_owned(),
        prepared.session.clone(),
        "--rows".to_owned(),
        prepared.rows.to_string(),
    ];
    for (flag, value) in [("--model", &args.model), ("--effort", &args.effort)] {
        if let Some(value) = value {
            wait.push(flag.to_owned());
            wait.push(value.clone());
        }
    }
    wait
}

fn holder_pid(path: &Path, own: u32) -> Option<u32> {
    fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid != own)
}

fn start(args: &TurnArgs) -> Result<Started> {
    let transcript = transcript_path(args)?;
    let account = super::accounts::find(&args.account)?;
    let cwd = canonical_cwd(&args.cwd)?;
    ensure_trusted(&account, &cwd)?;
    let prompt_file = fs::canonicalize(&args.prompt_file)
        .map(qol_platform::windows_path::strip_verbatim)
        .ok()
        .filter(|path| is_real_file(path))
        .with_context(|| format!("{} is not a prompt file", args.prompt_file.display()))?;
    let dir = turns_dir()?;
    fs::create_dir_all(&dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let own = std::process::id();
    let lock_file = lock_path(&dir, &args.fork);
    let lock = Lock::acquire(&lock_file, own)?;
    let log = log_path(&dir, &args.fork);
    let done_file = done_path(&dir, &args.fork);
    ensure_transcript(
        &transcript,
        &args.fork,
        args.description.as_deref(),
        &cwd,
        &args.account,
    )?;
    let _ = fs::remove_file(&done_file);
    fs::write(&log, b"").with_context(|| format!("failed to create {}", log.display()))?;
    let prepared = prepare(
        &transcript,
        &args.fork,
        &account.config_dir,
        &cwd,
        &args.account,
    )?;
    let program = std::env::current_exe()
        .map(qol_conventions::artifact::normalized_executable)
        .context("failed to locate this binary")?;
    qol_process::spawn_detached(Command::new(program).args(wait_args(
        args,
        &cwd,
        &prompt_file,
        &prepared,
    )))
    .context("failed to start the fork turn")?;
    let started = Instant::now();
    let pid = loop {
        if let Some(pid) = holder_pid(&lock_file, own) {
            break pid;
        }
        if !lock_file.exists() || done_file.exists() || started.elapsed() > PID_WAIT {
            let reason = done_error(&done_file)
                .map(|error| format!(": {error}"))
                .unwrap_or_default();
            bail!("the fork turn did not start{reason}; see {}", log.display());
        }
        thread::sleep(PID_POLL);
    };
    lock.hand_off();
    Ok(Started {
        pid,
        log: log.to_string_lossy().into_owned(),
        session: prepared.session,
        done: done_file.to_string_lossy().into_owned(),
    })
}

fn claude_args(args: &TurnArgs, wait: &Wait) -> Vec<String> {
    let session_flag = if wait.rows == 0 {
        "--session-id"
    } else {
        "--resume"
    };
    let mut claude = [
        "-p",
        session_flag,
        wait.session.as_str(),
        "--output-format",
        "stream-json",
        "--verbose",
        "--dangerously-skip-permissions",
    ]
    .map(str::to_owned)
    .to_vec();
    for (flag, value) in [("--model", &args.model), ("--effort", &args.effort)] {
        if let Some(value) = value {
            claude.push(flag.to_owned());
            claude.push(value.clone());
        }
    }
    claude
}

fn read_launch_defaults() -> Result<LaunchDefaults> {
    match setup::path() {
        Some(path) => setup::claude_launch_defaults(&path),
        None => Ok(LaunchDefaults::default()),
    }
}

fn defaults_or_note(read: Result<LaunchDefaults>, log: &mut impl Write) -> LaunchDefaults {
    read.unwrap_or_else(|error| {
        let note = format!("the launch defaults were not applied to this fork turn: {error:#}");
        log::warn!("{note}");
        let _ = writeln!(log, "{note}");
        LaunchDefaults::default()
    })
}

fn is_inherited(name: &str, scrubbed: &[OsString]) -> bool {
    std::env::var_os(name).is_some() && !scrubbed.iter().any(|gone| gone == name)
}

fn launch_with_defaults(
    args: &TurnArgs,
    wait: &Wait,
    defaults: &LaunchDefaults,
    is_inherited: impl Fn(&str) -> bool,
) -> CliLaunchProgram {
    let mut launch = CliLaunchProgram::new(CLAUDE);
    launch.args = claude_args(args, wait);
    defaults.apply(&mut launch, is_inherited);
    launch
}

fn child_command(launch: &CliLaunchProgram, cwd: &Path) -> Command {
    let mut command = Command::new(&launch.program);
    qol_agent_homes::scrub_claude_session_env(&mut command);
    command
        .env(ARTIFACT_ENV, "1")
        .args(&launch.args)
        .envs(launch.env.iter().map(|(name, value)| (name, value)))
        .current_dir(cwd);
    command
}

fn run_claude(
    args: &TurnArgs,
    wait: &Wait,
    config_dir: &Path,
    cwd: &Path,
    log: &fs::File,
) -> Result<Option<i32>> {
    let tool = claude_tool()?;
    let defaults = defaults_or_note(read_launch_defaults(), &mut &*log);
    let scrubbed = qol_agent_homes::inherited_claude_session_env();
    let mut launch =
        launch_with_defaults(args, wait, &defaults, |name| is_inherited(name, &scrubbed));
    account::apply(
        &mut launch,
        &tool,
        Some(config_dir),
        &LaneExecCommand::current(LANE_EXEC_PREFIX)?,
    )?;
    let prompt = fs::File::open(&args.prompt_file)
        .with_context(|| format!("failed to open {}", args.prompt_file.display()))?;
    let status = child_command(&launch, cwd)
        .stdin(prompt)
        .stdout(log.try_clone().context("failed to share the turn log")?)
        .stderr(log.try_clone().context("failed to share the turn log")?)
        .status()
        .with_context(|| format!("failed to run {}", launch.program))?;
    Ok(status.code())
}

fn fold_back(
    transcript: &Path,
    config_dir: &Path,
    cwd: &Path,
    wait: &Wait,
    args: &TurnArgs,
) -> Result<usize> {
    let file = session_file(config_dir, cwd, &wait.session);
    let session = fs::read(&file).with_context(|| format!("failed to read {}", file.display()))?;
    let existing =
        fs::read(transcript).with_context(|| format!("failed to read {}", transcript.display()))?;
    let (bytes, added) = extended(
        &existing,
        &session,
        wait.rows,
        &args.fork,
        &args.conversation,
    );
    if added > 0 {
        qol_fs::atomic_write(transcript, &bytes)
            .with_context(|| format!("failed to write {}", transcript.display()))?;
    }
    Ok(added)
}

fn settle(
    transcript: &Path,
    config_dir: &Path,
    cwd: &Path,
    wait: &Wait,
    args: &TurnArgs,
    run: Result<Option<i32>>,
) -> Done {
    let (exit_code, run_error) = match run {
        Ok(code) => (code, None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    let (rows_added, fold_error) = match fold_back(transcript, config_dir, cwd, wait, args) {
        Ok(added) => (added, None),
        Err(error) => (0, Some(format!("{error:#}"))),
    };
    Done {
        exit_code,
        rows_added,
        error: run_error.or(fold_error),
    }
}

fn turn_outcome(args: &TurnArgs, wait: &Wait, dir: &Path, lock: &mut Option<Lock>) -> Result<Done> {
    let transcript = locate(args)?;
    let account = super::accounts::find(&args.account)?;
    let cwd = canonical_cwd(&args.cwd)?;
    *lock = Some(Lock::adopt(
        &lock_path(dir, &args.fork),
        std::process::id(),
    )?);
    let log =
        fs::File::create(log_path(dir, &args.fork)).context("failed to create the turn log")?;
    let run = run_claude(args, wait, &account.config_dir, &cwd, &log);
    if let Err(error) = super::limits::record(dir, &args.account, &log_path(dir, &args.fork)) {
        log::warn!(
            "the limits of account {} were not recorded: {error:#}",
            args.account
        );
    }
    let transcript = locate(args).unwrap_or(transcript);
    Ok(settle(
        &transcript,
        &account.config_dir,
        &cwd,
        wait,
        args,
        run,
    ))
}

fn write_done(dir: &Path, fork: &str, done: &Done) -> Result<()> {
    let done_file = done_path(dir, fork);
    qol_fs::atomic_write(&done_file, serde_json::to_string(done)?.as_bytes())
        .with_context(|| format!("failed to write {}", done_file.display()))
}

fn finish(dir: &Path, args: &TurnArgs, wait: &Wait) -> Result<()> {
    let mut lock = None;
    let done = turn_outcome(args, wait, dir, &mut lock).unwrap_or_else(|error| Done {
        exit_code: None,
        rows_added: 0,
        error: Some(format!("{error:#}")),
    });
    write_done(dir, &args.fork, &done)
}

fn wait_for_turn(args: &TurnArgs, wait: &Wait) -> Result<()> {
    finish(&turns_dir()?, args, wait)
}

fn check(dir: &Path, fork: &str) -> Checked {
    let lock = lock_path(dir, fork);
    Checked {
        running: lock.exists() && holder_alive(&lock),
        done: done_path(dir, fork).exists(),
    }
}

fn busy_report(dir: &Path, fork: &str) -> BusyReport {
    BusyReport {
        busy: true,
        log: log_path(dir, fork).to_string_lossy().into_owned(),
        done: done_path(dir, fork).to_string_lossy().into_owned(),
    }
}

fn parse_check(args: &[OsString]) -> Result<String> {
    let mut fork = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("fork-turn arguments must be valid UTF-8"))?;
        match flag {
            "--check" => {}
            "--fork" => fork = Some(flag_value(args, &mut index, flag)?),
            other => bail!("unknown fork-turn flag `{other}`\n{USAGE}"),
        }
        index += 1;
    }
    let fork = fork.ok_or_else(|| anyhow!("{USAGE}"))?;
    if !is_agent_id(&fork) {
        bail!("`{fork}` is not an agent id");
    }
    Ok(fork)
}

pub(super) fn run(args: &[OsString]) -> Result<Vec<String>> {
    if args.iter().any(|arg| arg.to_str() == Some("--check")) {
        let fork = parse_check(args)?;
        return Ok(vec![serde_json::to_string(&check(&turns_dir()?, &fork))?]);
    }
    let parsed = parse(args)?;
    match &parsed.wait {
        Some(wait) => {
            wait_for_turn(&parsed, wait)?;
            Ok(Vec::new())
        }
        None => match start(&parsed) {
            Ok(started) => Ok(vec![serde_json::to_string(&started)?]),
            Err(error) if error.downcast_ref::<LockBusy>().is_some() => {
                Ok(vec![serde_json::to_string(&busy_report(
                    &turns_dir()?,
                    &parsed.fork,
                ))?])
            }
            Err(error) => Err(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn transcript() -> String {
        [
            json!({"parentUuid": null, "isSidechain": true, "agentId": "a1", "type": "user", "uuid": "h", "sessionId": "conv", "timestamp": "2026-11-01T10:00:00.000Z", "message": {"role": "user", "content": "head"}}),
            json!({"parentUuid": "h", "isSidechain": true, "agentId": "a1", "type": "assistant", "uuid": "r1", "sessionId": "conv", "message": {"role": "assistant", "content": []}}),
            json!({"parentUuid": "r1", "isSidechain": true, "agentId": "a1", "type": "user", "uuid": "u1", "sessionId": "conv", "message": {"role": "user", "content": "more"}}),
        ]
        .iter()
        .map(|row| format!("{row}\n"))
        .collect()
    }

    fn lines(text: &str) -> Vec<Value> {
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn joined(rows: &[String]) -> String {
        rows.iter().map(|row| format!("{row}\n")).collect()
    }

    fn fresh_wait() -> Wait {
        Wait {
            session: "s".to_owned(),
            rows: 0,
        }
    }

    fn fork_defaults() -> LaunchDefaults {
        LaunchDefaults {
            env: vec![("QOL_FORK_TURN_TEST_ENV".to_owned(), "63999".to_owned())],
            args: vec!["--append-system-prompt".to_owned(), "think".to_owned()],
        }
    }

    fn env_of(command: &Command, name: &str) -> Option<OsString> {
        command
            .get_envs()
            .find(|(set, _)| *set == name)
            .and_then(|(_, value)| value.map(OsString::from))
    }

    #[test]
    fn a_fork_turn_command_carries_the_artifact_switch_the_launch_env_and_the_launch_words() {
        let launch = launch_with_defaults(&turn_args(), &fresh_wait(), &fork_defaults(), |_| false);
        assert_eq!(launch.args[..3], ["--append-system-prompt", "think", "-p"]);

        let command = child_command(&launch, Path::new("/p"));

        assert_eq!(env_of(&command, ARTIFACT_ENV), Some(OsString::from("1")));
        assert_eq!(
            env_of(&command, "QOL_FORK_TURN_TEST_ENV"),
            Some(OsString::from("63999"))
        );
        assert_eq!(command.get_current_dir(), Some(Path::new("/p")));
        assert_eq!(
            command.get_args().map(OsString::from).collect::<Vec<_>>(),
            launch.args.iter().map(OsString::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_variable_the_child_inherits_beats_the_launch_env_and_a_scrubbed_one_does_not() {
        let kept = launch_with_defaults(&turn_args(), &fresh_wait(), &fork_defaults(), |_| true);
        assert!(kept.env.is_empty());

        let applied =
            launch_with_defaults(&turn_args(), &fresh_wait(), &fork_defaults(), |_| false);
        assert_eq!(
            applied.env,
            [("QOL_FORK_TURN_TEST_ENV".to_owned(), "63999".to_owned())]
        );

        let scrubbed = [OsString::from("PATH")];
        assert!(is_inherited("PATH", &[]));
        assert!(!is_inherited("PATH", &scrubbed));
        assert!(!is_inherited("QOL_NO_SUCH_VARIABLE_ANYWHERE", &[]));
    }

    #[test]
    fn a_launch_defaults_error_goes_to_the_turn_log_and_the_turn_runs_without_defaults() {
        let mut log = Vec::new();
        let defaults = defaults_or_note(Err(anyhow!("launch.claude needs env as a map")), &mut log);
        assert_eq!(defaults, LaunchDefaults::default());
        let text = String::from_utf8(log).unwrap();
        assert!(text.contains("launch defaults were not applied"), "{text}");
        assert!(text.contains("launch.claude needs env as a map"), "{text}");

        let mut quiet = Vec::new();
        assert_eq!(
            defaults_or_note(Ok(fork_defaults()), &mut quiet),
            fork_defaults()
        );
        assert!(quiet.is_empty());
    }

    #[test]
    fn a_fork_transcript_becomes_a_main_session_and_back() {
        let original = transcript();
        let rows = session_rows(&original, "sess");
        assert_eq!(rows.len(), 3);
        for row in lines(&joined(&rows)) {
            assert_eq!(row["isSidechain"], json!(false));
            assert_eq!(row["sessionId"], json!("sess"));
            assert!(row.get("agentId").is_none());
        }
        let back = rows_past(&joined(&rows), 0, "", "a1", "conv");
        assert_eq!(lines(&joined(&back)), lines(&original));
    }

    #[test]
    fn the_session_rows_are_identical_turn_after_turn() {
        let original = transcript();
        assert_eq!(session_rows(&original, "s"), session_rows(&original, "s"));
        let first = session_rows(&original, "s");
        let grown = format!(
            "{original}{}\n",
            json!({"parentUuid": "u1", "isSidechain": true, "agentId": "a1", "type": "assistant", "uuid": "r2", "sessionId": "conv", "message": {"role": "assistant", "content": []}})
        );
        let second = session_rows(&grown, "s");
        assert_eq!(&second[..first.len()], first.as_slice());
    }

    #[test]
    fn only_the_rows_past_the_count_are_appended() {
        let existing = transcript();
        let mut session = session_rows(&existing, "sess");
        session.push(json!({"parentUuid": "u1", "isSidechain": false, "type": "assistant", "uuid": "r2", "sessionId": "sess", "message": {"role": "assistant", "content": []}}).to_string());
        session.push(json!({"type": "last-prompt", "sessionId": "sess"}).to_string());
        session.push(json!({"parentUuid": "r2", "isSidechain": false, "type": "user", "uuid": "u2", "sessionId": "sess", "message": {"role": "user", "content": "x"}}).to_string());
        let (bytes, added) = extended(
            existing.as_bytes(),
            joined(&session).as_bytes(),
            3,
            "a1",
            "conv",
        );
        assert_eq!(added, 2);
        assert!(bytes.starts_with(existing.as_bytes()));
        let appended = lines(std::str::from_utf8(&bytes[existing.len()..]).unwrap());
        assert_eq!(appended[0]["uuid"], json!("r2"));
        assert_eq!(appended[0]["parentUuid"], json!("u1"));
        assert_eq!(appended[0]["isSidechain"], json!(true));
        assert_eq!(appended[0]["agentId"], json!("a1"));
        assert_eq!(appended[0]["sessionId"], json!("conv"));
        assert_eq!(appended[1]["uuid"], json!("u2"));
        assert_eq!(appended[1]["parentUuid"], json!("r2"));
    }

    #[test]
    fn a_partial_last_row_and_a_session_that_did_not_grow_append_nothing() {
        let existing = transcript();
        let session = joined(&session_rows(&existing, "sess"));
        let (bytes, added) = extended(existing.as_bytes(), session.as_bytes(), 3, "a1", "conv");
        assert_eq!((added, bytes), (0, existing.clone().into_bytes()));
        let partial = format!("{session}{{\"uuid\":\"half\",\"type\":\"user\"");
        let (bytes, added) = extended(existing.as_bytes(), partial.as_bytes(), 3, "a1", "conv");
        assert_eq!((added, bytes), (0, existing.into_bytes()));
    }

    #[test]
    fn an_unknown_parent_is_relinked_to_the_newest_row() {
        let existing = transcript();
        let session = joined(&[json!({"parentUuid": "gone", "type": "user", "uuid": "n1", "message": {"role": "user", "content": "x"}}).to_string()]);
        let (bytes, added) = extended(existing.as_bytes(), session.as_bytes(), 0, "a1", "conv");
        assert_eq!(added, 1);
        let appended = lines(std::str::from_utf8(&bytes[existing.len()..]).unwrap());
        assert_eq!(appended[0]["parentUuid"], json!("u1"));
    }

    #[test]
    fn a_second_turn_for_the_same_fork_is_refused_until_the_first_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "a1");
        let first = Lock::acquire(&path, std::process::id()).unwrap();
        let refused = Lock::acquire(&path, std::process::id()).err().unwrap();
        assert!(
            format!("{refused:#}").contains("already runs"),
            "{refused:#}"
        );
        assert!(Lock::acquire(&lock_path(dir.path(), "a2"), std::process::id()).is_ok());
        drop(first);
        assert!(!path.exists());
        let again = Lock::acquire(&path, std::process::id()).unwrap();
        again.hand_off();
        assert!(path.exists());
    }

    #[test]
    fn the_lock_is_taken_over_by_the_turn_process_and_adopting_a_missing_one_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "a1");
        assert!(Lock::adopt(&path, 7).is_err());
        Lock::acquire(&path, 5).unwrap().hand_off();
        assert_eq!(holder_pid(&path, 5), None);
        let adopted = Lock::adopt(&path, 7).unwrap();
        assert_eq!(holder_pid(&path, 5), Some(7));
        drop(adopted);
        assert!(!path.exists());
    }

    #[test]
    fn preparing_a_turn_writes_the_session_file_and_remembers_the_session_in_the_meta() {
        let root = tempfile::tempdir().unwrap();
        let transcript_file = root.path().join("agent-a1.jsonl");
        fs::write(&transcript_file, format!("{}partial", transcript())).unwrap();
        fs::write(
            meta_path(&transcript_file),
            json!({"agentType": "project-fork"}).to_string(),
        )
        .unwrap();
        let config = root.path().join("account");
        let cwd = Path::new("/work/app");
        let first = prepare(&transcript_file, "a1", &config, cwd, "work").unwrap();
        assert_eq!(first.rows, 3);
        let meta: Value =
            serde_json::from_slice(&fs::read(meta_path(&transcript_file)).unwrap()).unwrap();
        assert_eq!(meta[ACCOUNT], json!("work"));
        assert_eq!(meta[HEADLESS_SESSION], json!(first.session));
        assert_eq!(meta["agentType"], json!("project-fork"));
        let file = config
            .join("projects")
            .join("-work-app")
            .join(format!("{}.jsonl", first.session));
        let before = fs::read(&file).unwrap();
        assert_eq!(before.iter().filter(|byte| **byte == b'\n').count(), 3);
        let second = prepare(&transcript_file, "a1", &config, cwd, "work").unwrap();
        assert_eq!(second.session, first.session);
        assert_eq!(fs::read(&file).unwrap(), before);
    }

    fn turn_args() -> TurnArgs {
        let items = [
            "--conversations",
            "/c",
            "--conversation",
            "c1",
            "--fork",
            "a1",
            "--account",
            "work",
            "--cwd",
            "/p",
            "--prompt-file",
            "/f",
            "--description",
            "fix-it",
        ];
        parse(&items.iter().map(OsString::from).collect::<Vec<_>>()).unwrap()
    }

    fn turn_flag(args: &TurnArgs, prepared: &Prepared) -> String {
        let wait = Wait {
            session: prepared.session.clone(),
            rows: prepared.rows,
        };
        let launched = claude_args(args, &wait);
        let at = launched
            .iter()
            .position(|arg| arg == "--session-id" || arg == "--resume")
            .unwrap();
        assert_eq!(launched[at + 1], prepared.session);
        launched[at].clone()
    }

    #[test]
    fn a_first_turn_creates_the_transcript_and_meta_and_starts_the_session_by_id() {
        let root = tempfile::tempdir().unwrap();
        let transcript_file = root
            .path()
            .join("conv")
            .join("subagents")
            .join("agent-a1.jsonl");
        let cwd = Path::new("/work/app");
        let refused = ensure_transcript(&transcript_file, "a1", None, cwd, "work").unwrap_err();
        assert!(
            format!("{refused:#}").contains("--description"),
            "{refused:#}"
        );
        assert!(!transcript_file.exists());
        ensure_transcript(&transcript_file, "a1", Some("fix-it"), cwd, "work").unwrap();
        assert_eq!(fs::read(&transcript_file).unwrap(), b"");
        let meta: Value =
            serde_json::from_slice(&fs::read(meta_path(&transcript_file)).unwrap()).unwrap();
        assert_eq!(meta["agentType"], json!("project-fork"));
        assert_eq!(meta["description"], json!("fix-it"));
        assert_eq!(meta["cwd"], json!("/work/app"));
        assert_eq!(meta[ACCOUNT], json!("work"));
        let config = root.path().join("account");
        let prepared = prepare(&transcript_file, "a1", &config, cwd, "work").unwrap();
        assert_eq!(prepared.rows, 0);
        assert_eq!(meta[HEADLESS_SESSION], json!(prepared.session));
        assert!(!session_file(&config, cwd, &prepared.session).exists());
        assert_eq!(turn_flag(&turn_args(), &prepared), "--session-id");
        let before = fs::read(meta_path(&transcript_file)).unwrap();
        ensure_transcript(&transcript_file, "a1", Some("other"), cwd, "work").unwrap();
        assert_eq!(fs::read(meta_path(&transcript_file)).unwrap(), before);
    }

    #[test]
    fn a_fork_of_the_switchboard_before_its_restart_is_brought_into_the_new_conversation() {
        let root = tempfile::tempdir().unwrap();
        let older = root.path().join("older").join("subagents");
        fs::create_dir_all(&older).unwrap();
        let row = r#"{"agentId":"a1","type":"user","sessionId":"s1"}"#;
        fs::write(older.join("agent-a1.jsonl"), format!("{row}\n")).unwrap();
        fs::write(
            older.join("agent-a1.meta.json"),
            json!({"agentType": "project-fork", "description": "account-friction", "cwd": "/work/app", "account": "claudedd", "headlessSession": "s1"}).to_string(),
        )
        .unwrap();
        let transcript_file = root
            .path()
            .join("current")
            .join("subagents")
            .join("agent-a1.jsonl");
        ensure_transcript(
            &transcript_file,
            "a1",
            None,
            Path::new("/work/app"),
            "claudedd",
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&transcript_file).unwrap(),
            format!("{row}\n")
        );
        let meta: Value =
            serde_json::from_slice(&fs::read(meta_path(&transcript_file)).unwrap()).unwrap();
        assert_eq!(meta[HEADLESS_SESSION], json!("s1"));
        assert_eq!(meta[ACCOUNT], json!("claudedd"));
    }

    #[test]
    fn a_second_turn_resumes_the_session() {
        let root = tempfile::tempdir().unwrap();
        let transcript_file = root.path().join("agent-a1.jsonl");
        fs::write(&transcript_file, transcript()).unwrap();
        fs::write(
            meta_path(&transcript_file),
            json!({"agentType": "project-fork"}).to_string(),
        )
        .unwrap();
        let config = root.path().join("account");
        let prepared = prepare(
            &transcript_file,
            "a1",
            &config,
            Path::new("/work/app"),
            "work",
        )
        .unwrap();
        assert_eq!(prepared.rows, 3);
        assert_eq!(turn_flag(&turn_args(), &prepared), "--resume");
    }

    #[test]
    fn the_turn_flags_parse_and_the_wait_flags_come_together() {
        let to_args =
            |items: &[&str]| -> Vec<OsString> { items.iter().map(OsString::from).collect() };
        let base = [
            "--conversations",
            "/c",
            "--conversation",
            "c1",
            "--fork",
            "a1",
            "--account",
            "work",
            "--cwd",
            "/p",
            "--prompt-file",
            "/f",
        ];
        let plain = parse(&to_args(&base)).unwrap();
        assert!(plain.wait.is_none() && plain.model.is_none());
        let mut waiting = base.to_vec();
        waiting.extend(["--wait", "--session", "s", "--rows", "4", "--model", "m"]);
        let parsed = parse(&to_args(&waiting)).unwrap();
        let wait = parsed.wait.unwrap();
        assert_eq!((wait.session.as_str(), wait.rows), ("s", 4));
        assert_eq!(parsed.model.as_deref(), Some("m"));
        let mut lonely = base.to_vec();
        lonely.push("--wait");
        assert!(parse(&to_args(&lonely)).is_err());
        assert!(parse(&to_args(&base[..4])).is_err());
    }

    #[test]
    fn a_conversation_moved_to_another_account_is_found_there() {
        let root = tempfile::tempdir().unwrap();
        let personal = root.path().join("personal");
        let deepmind = root.path().join("deepmind");
        let named = root.path().join("personal/projects/-sb");
        let moved = root.path().join("deepmind/projects/-sb");
        fs::create_dir_all(moved.join("c1/subagents")).unwrap();
        let homes = [personal, deepmind];
        assert_eq!(gathered_conversations(&named, "c1", &homes), moved);
        fs::create_dir_all(named.join("c1")).unwrap();
        assert_eq!(gathered_conversations(&named, "c1", &homes), named);
        assert_eq!(gathered_conversations(&named, "c2", &homes), named);
    }

    #[test]
    fn a_lock_whose_holder_is_gone_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "a1");
        fs::write(&path, u32::MAX.to_string()).unwrap();
        let lock = Lock::acquire(&path, 5).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "5");
        drop(lock);
        assert!(!path.exists());
    }

    #[test]
    fn a_fresh_empty_lock_is_refused_and_an_old_one_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = lock_path(dir.path(), "a1");
        fs::write(&path, "").unwrap();
        let refused = Lock::acquire(&path, 5).err().unwrap();
        assert!(refused.downcast_ref::<LockBusy>().is_some(), "{refused:#}");
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - UNWRITTEN_LOCK_AGE - Duration::from_secs(5))
            .unwrap();
        drop(file);
        let lock = Lock::acquire(&path, 5).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "5");
        drop(lock);
    }

    fn folded_fixture(root: &Path) -> (PathBuf, PathBuf, Wait) {
        let transcript_file = root.join("agent-a1.jsonl");
        let existing = transcript();
        fs::write(&transcript_file, &existing).unwrap();
        let config = root.join("account");
        let wait = Wait {
            session: "sess".to_owned(),
            rows: 3,
        };
        let mut session = session_rows(&existing, "sess");
        session.push(json!({"parentUuid": "u1", "isSidechain": false, "type": "assistant", "uuid": "r2", "sessionId": "sess", "message": {"role": "assistant", "content": []}}).to_string());
        session.push(json!({"parentUuid": "r2", "isSidechain": false, "type": "user", "uuid": "u2", "sessionId": "sess", "message": {"role": "user", "content": "x"}}).to_string());
        let file = session_file(&config, Path::new("/work/app"), &wait.session);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, joined(&session)).unwrap();
        (transcript_file, config, wait)
    }

    fn done_json(dir: &Path) -> Value {
        serde_json::from_slice(&fs::read(done_path(dir, "a1")).unwrap()).unwrap()
    }

    #[test]
    fn a_finished_turn_appends_its_rows_and_writes_the_done_fields() {
        let root = tempfile::tempdir().unwrap();
        let (transcript_file, config, wait) = folded_fixture(root.path());
        let cwd = Path::new("/work/app");
        let done = settle(
            &transcript_file,
            &config,
            cwd,
            &wait,
            &turn_args(),
            Ok(Some(0)),
        );
        assert_eq!((done.exit_code, done.rows_added), (Some(0), 2));
        assert!(done.error.is_none());
        let written = lines(&fs::read_to_string(&transcript_file).unwrap());
        assert_eq!(written.len(), 5);
        assert_eq!(written[3]["uuid"], json!("r2"));
        assert_eq!(written[3]["agentId"], json!("a1"));
        assert_eq!(written[3]["sessionId"], json!("c1"));
        assert_eq!(written[4]["parentUuid"], json!("r2"));
        write_done(root.path(), "a1", &done).unwrap();
        assert_eq!(
            done_json(root.path()),
            json!({"exit_code": 0, "rows_added": 2})
        );
    }

    #[test]
    fn a_failed_run_or_fold_is_recorded_in_the_done_file() {
        let root = tempfile::tempdir().unwrap();
        let (transcript_file, config, wait) = folded_fixture(root.path());
        let cwd = Path::new("/work/app");
        let failed = settle(
            &transcript_file,
            &config,
            cwd,
            &wait,
            &turn_args(),
            Err(anyhow!("boom")),
        );
        assert_eq!((failed.exit_code, failed.rows_added), (None, 2));
        assert_eq!(failed.error.as_deref(), Some("boom"));
        write_done(root.path(), "a1", &failed).unwrap();
        let written = done_json(root.path());
        assert_eq!(written["exit_code"], Value::Null);
        assert_eq!(written["error"], json!("boom"));
        let unfolded = settle(
            &transcript_file,
            &root.path().join("missing"),
            cwd,
            &wait,
            &turn_args(),
            Ok(Some(1)),
        );
        assert_eq!((unfolded.exit_code, unfolded.rows_added), (Some(1), 0));
        assert!(unfolded.error.unwrap().contains("failed to read"));
    }

    #[test]
    fn a_child_that_fails_before_it_runs_still_writes_the_done_file() {
        let dir = tempfile::tempdir().unwrap();
        let args = turn_args();
        let wait = Wait {
            session: "s".to_owned(),
            rows: 0,
        };
        finish(dir.path(), &args, &wait).unwrap();
        let written = done_json(dir.path());
        assert_eq!(written["exit_code"], Value::Null);
        assert_eq!(written["rows_added"], json!(0));
        assert!(written["error"]
            .as_str()
            .is_some_and(|text| !text.is_empty()));
        assert_eq!(
            done_error(&done_path(dir.path(), "a1")).as_deref(),
            written["error"].as_str()
        );
        assert_eq!(done_error(&done_path(dir.path(), "a2")), None);
    }

    #[test]
    fn the_check_reports_a_live_lock_and_a_done_file() {
        let dir = tempfile::tempdir().unwrap();
        let report = |dir: &Path| serde_json::to_value(check(dir, "a1")).unwrap();
        assert_eq!(report(dir.path()), json!({"running": false, "done": false}));
        let path = lock_path(dir.path(), "a1");
        Lock::acquire(&path, std::process::id()).unwrap().hand_off();
        assert_eq!(report(dir.path()), json!({"running": true, "done": false}));
        fs::write(done_path(dir.path(), "a1"), "{}").unwrap();
        assert_eq!(report(dir.path()), json!({"running": true, "done": true}));
        fs::write(&path, u32::MAX.to_string()).unwrap();
        assert_eq!(report(dir.path()), json!({"running": false, "done": true}));
    }

    #[test]
    fn the_busy_and_started_lines_carry_the_log_and_the_done_path() {
        let dir = Path::new("/turns");
        let log = log_path(dir, "a1").to_string_lossy().into_owned();
        let done = done_path(dir, "a1").to_string_lossy().into_owned();
        assert_eq!(
            serde_json::to_value(busy_report(dir, "a1")).unwrap(),
            json!({"busy": true, "log": log, "done": done})
        );
        let started = Started {
            pid: 7,
            log: log.clone(),
            session: "s".to_owned(),
            done: done.clone(),
        };
        assert_eq!(
            serde_json::to_value(started).unwrap(),
            json!({"pid": 7, "log": log, "session": "s", "done": done})
        );
    }

    #[test]
    fn the_check_flag_takes_only_a_fork_id() {
        let to_args =
            |items: &[&str]| -> Vec<OsString> { items.iter().map(OsString::from).collect() };
        assert_eq!(
            parse_check(&to_args(&["--check", "--fork", "a1"])).unwrap(),
            "a1"
        );
        assert_eq!(
            parse_check(&to_args(&["--fork", "a1", "--check"])).unwrap(),
            "a1"
        );
        assert!(parse_check(&to_args(&["--check"])).is_err());
        assert!(parse_check(&to_args(&["--check", "--fork", "../x"])).is_err());
        assert!(parse_check(&to_args(&["--check", "--fork", "a1", "--cwd", "/p"])).is_err());
        assert!(USAGE.contains("--check --fork"));
    }

    #[test]
    fn a_folder_the_account_has_not_trusted_is_refused_naming_the_folder_and_the_account() {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join(".claude.json"),
            json!({"projects": {"/work/trusted": {"hasTrustDialogAccepted": true}}}).to_string(),
        )
        .unwrap();
        let account = Account {
            name: "claudedw".to_owned(),
            config_dir: root.path().to_path_buf(),
        };
        assert!(ensure_trusted(&account, Path::new("/work/trusted/sub")).is_ok());
        let refused = ensure_trusted(&account, Path::new("/work/untrusted"))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("/work/untrusted"), "{refused}");
        assert!(refused.contains("claudedw"), "{refused}");
    }

    #[test]
    fn a_compact_boundary_keeps_its_null_parent_and_its_logical_parent() {
        let existing = transcript();
        let session = joined(&[
            json!({"parentUuid": null, "logicalParentUuid": "u1", "type": "system", "subtype": "compact_boundary", "uuid": "b1", "message": {"role": "system", "content": "compacted"}}).to_string(),
            json!({"parentUuid": "b1", "type": "user", "uuid": "n1", "message": {"role": "user", "content": "x"}}).to_string(),
        ]);
        let (bytes, added) = extended(existing.as_bytes(), session.as_bytes(), 0, "a1", "conv");
        assert_eq!(added, 2);
        let appended = lines(std::str::from_utf8(&bytes[existing.len()..]).unwrap());
        assert_eq!(appended[0]["parentUuid"], Value::Null);
        assert_eq!(appended[0]["logicalParentUuid"], json!("u1"));
        assert_eq!(appended[0]["isSidechain"], json!(true));
        assert_eq!(appended[1]["parentUuid"], json!("b1"));
        assert!(appended[1].get("logicalParentUuid").is_none());
    }

    #[test]
    fn the_model_and_effort_reach_the_claude_command_and_the_wait_child_only_when_set() {
        let to_args =
            |items: &[&str]| -> Vec<OsString> { items.iter().map(OsString::from).collect() };
        let mut flags = vec![
            "--conversations",
            "/c",
            "--conversation",
            "c1",
            "--fork",
            "a1",
            "--account",
            "work",
            "--cwd",
            "/p",
            "--prompt-file",
            "/f",
        ];
        let prepared = Prepared {
            session: "s".to_owned(),
            rows: 2,
        };
        let wait = Wait {
            session: "s".to_owned(),
            rows: 2,
        };
        let pair = |args: &[String], flag: &str| {
            let at = args.iter().position(|arg| arg == flag)?;
            args.get(at + 1).cloned()
        };
        let bare = parse(&to_args(&flags)).unwrap();
        let claude = claude_args(&bare, &wait);
        let waiting = wait_args(&bare, Path::new("/p"), Path::new("/f"), &prepared);
        for args in [&claude, &waiting] {
            assert_eq!(pair(args, "--model"), None);
            assert_eq!(pair(args, "--effort"), None);
        }
        flags.extend(["--model", "opus", "--effort", "high"]);
        let set = parse(&to_args(&flags)).unwrap();
        let claude = claude_args(&set, &wait);
        let waiting = wait_args(&set, Path::new("/p"), Path::new("/f"), &prepared);
        for args in [&claude, &waiting] {
            assert_eq!(pair(args, "--model").as_deref(), Some("opus"));
            assert_eq!(pair(args, "--effort").as_deref(), Some("high"));
        }
    }
}
