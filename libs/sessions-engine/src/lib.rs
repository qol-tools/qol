//! Terminal session orchestration shared by the dev CLI and CLI Sessions: spawn, fork, bridge, close and the sessions MCP server.

use std::ffi::OsString;
use std::str::FromStr;

use anyhow::{anyhow, bail, Context, Result};
use qol_headless::OutputFormat;
use qol_terminal_sessions::bridge::BridgeCheckpoint;
use qol_terminal_sessions::cli::{CliSessionInterpreter, ComposerGuard, Typing};
use qol_terminal_sessions::{
    DeliveryMode, ScreenReader, SessionBinding, SessionFocus, SessionInventory,
    TerminalSessionService, TextInput,
};

use agent_policy::{AgentDispatch, AgentRole, AgentStatus, AssignmentRequest};

mod adopt;
mod agent_policy;
pub mod attention;
mod board;
mod bridge;
mod capability;
mod cli;
mod close;
mod contract;
mod export;
mod file_link;
mod fork;
pub mod fork_watch;
mod history;
pub mod knocks;
mod last_send;
mod launch;
mod lineage;
mod mailbox;
use qol_terminal_sessions::cli::launch_flags;
mod mcp;
mod page;
mod park;
mod prs;
mod record;
mod remote_control;
pub mod resume;
mod spawn;
mod status;
pub mod switchboard;
mod typing;
mod verb;
mod watch;
mod watch_owner;

pub use contract::tool_names;
pub use fork::FORK_HEADER;
pub use record::execute as run_record;
pub use switchboard::SWITCHBOARD_KEY;

/// Unread messages and unanswered asks in the mailbox of `key`, zero when it cannot be read.
pub fn mail_counts(key: &str) -> (usize, usize) {
    mailbox::MailboxStore::system()
        .and_then(|mail| mail.counts(key))
        .unwrap_or_default()
}

pub fn pull_requests(key: &str) -> Vec<String> {
    prs::PrStore::system()
        .map(|store| store.keyed(key))
        .unwrap_or_default()
}

pub fn record_pull_requests(session: &str, key: &str, text: &str) -> Result<Vec<String>> {
    prs::PrStore::system()?.record(&fork::ForkStore::system()?, session, key, text)
}

pub fn is_lane(binding: &SessionBinding) -> bool {
    bridge::PendingBridgeStore::system()
        .is_ok_and(|store| store.recorded_role(binding) == Some(bridge::Role::Lane))
}

pub struct SessionSubcommand {
    pub name: &'static str,
    run: fn(&[OsString], OutputFormat) -> Result<()>,
}

pub const SUBCOMMANDS: [SessionSubcommand; 28] = [
    SessionSubcommand {
        name: "list",
        run: |_rest, format| list(format),
    },
    SessionSubcommand {
        name: "capability",
        run: |rest, _format| cli::capability(rest),
    },
    SessionSubcommand {
        name: "spawn",
        run: |rest, _format| cli::spawn(rest),
    },
    SessionSubcommand {
        name: "fork",
        run: |rest, _format| cli::fork(rest),
    },
    SessionSubcommand {
        name: "forks",
        run: |rest, _format| cli::forks(rest),
    },
    SessionSubcommand {
        name: "status",
        run: |rest, _format| cli::status(rest),
    },
    SessionSubcommand {
        name: "switchboard",
        run: |rest, _format| cli::switchboard(rest),
    },
    SessionSubcommand {
        name: "park",
        run: |rest, _format| park::forward("park", rest),
    },
    SessionSubcommand {
        name: "parked",
        run: |rest, _format| park::forward("parked", rest),
    },
    SessionSubcommand {
        name: "unpark",
        run: |rest, _format| park::forward("unpark", rest),
    },
    SessionSubcommand {
        name: "submit",
        run: |rest, _format| run_submit(rest),
    },
    SessionSubcommand {
        name: "send",
        run: |rest, _format| send(rest),
    },
    SessionSubcommand {
        name: "bridge",
        run: |rest, _format| run_bridge(rest),
    },
    SessionSubcommand {
        name: "next",
        run: |rest, format| next(rest, format),
    },
    SessionSubcommand {
        name: "resume",
        run: |rest, _format| run_resume(rest),
    },
    SessionSubcommand {
        name: "discard",
        run: |rest, _format| discard(rest),
    },
    SessionSubcommand {
        name: "interrupt",
        run: |rest, _format| interrupt(rest),
    },
    SessionSubcommand {
        name: "close",
        run: |rest, _format| cli::close(rest),
    },
    SessionSubcommand {
        name: "loop-close",
        run: |rest, format| cli::loop_close(rest, format),
    },
    SessionSubcommand {
        name: "read",
        run: |rest, _format| read_screen(rest),
    },
    SessionSubcommand {
        name: "wait",
        run: |rest, _format| wait(rest),
    },
    SessionSubcommand {
        name: "focus",
        run: |rest, _format| focus(rest),
    },
    SessionSubcommand {
        name: "watch",
        run: |rest, _format| cli::watch(rest),
    },
    SessionSubcommand {
        name: "record",
        run: |rest, _format| cli::record(rest),
    },
    SessionSubcommand {
        name: "page",
        run: |rest, _format| cli::page(rest),
    },
    SessionSubcommand {
        name: "mcp",
        run: |rest, _format| cli::mcp(rest),
    },
    SessionSubcommand {
        name: "export",
        run: |rest, _format| cli::export(rest),
    },
    SessionSubcommand {
        name: "lane-exec",
        run: |rest, _format| qol_agent_launch::lane_exec::run(rest),
    },
];

pub(crate) fn marker_present(screen: &str, marker: &str) -> bool {
    qol_terminal_sessions::marker::marker_close(screen, marker)
}

fn split_subcommand(args: &[OsString]) -> (&str, &[OsString]) {
    let name = args
        .first()
        .and_then(|argument| argument.to_str())
        .unwrap_or(SUBCOMMANDS[0].name);
    (name, args.get(1..).unwrap_or_default())
}

pub fn run(args: &[OsString], output_format: OutputFormat) -> Result<()> {
    let (subcommand, rest) = split_subcommand(args);
    if let Some(subcommand) = SUBCOMMANDS.iter().find(|entry| entry.name == subcommand) {
        return (subcommand.run)(rest, output_format);
    }
    match subcommand {
        "help" | "-h" | "--help" => {
            crate::cli::text(help_text());
            Ok(())
        }
        other => bail!(
            "unknown qol sessions subcommand `{other}`\n\n{}",
            help_text()
        ),
    }
}

pub(crate) fn help_text() -> String {
    format!(
        r#"qol sessions

Bridge work between independent terminal sessions.

Primary usage:
  qol sessions list [--json]
  qol sessions status
  qol sessions spawn --tool TOOL --cwd PATH [--key KEY] [--surface tab|os-window] [--model MODEL] [--effort LEVEL] [--title TITLE] [--task TASK] [--background] [--resume] [--remote-control] [--agent-profile NAME] [--task-role ROLE] [--requires LIST]
  qol sessions fork [--tool TOOL] --cwd PATH [--key KEY] [--model MODEL] (--brief TEXT | --brief-file PATH | --blank) [--effort LEVEL] [--agent-profile NAME] [--task-role ROLE] [--requires LIST] [--park] [--remote-control]
  qol sessions forks
  qol sessions switchboard [--here] [--model MODEL] [--effort LEVEL] [--surface tab|os-window]
  qol sessions park [--model MODEL] [--effort LEVEL] [--title TITLE] [--session SESSION] -- <command> [args...]
  qol sessions parked
  qol sessions unpark <id>
  qol sessions submit <session> --task TASK [--acknowledge-marker TEXT] [--agent-profile NAME] [--task-role ROLE] [--requires LIST]
  qol sessions bridge <session> [<task...>] [--timeout-ms N] [--acknowledge-marker TEXT]
  qol sessions next [<session>] [--json]
  qol sessions resume <session> [--timeout-ms N] [--kickstart]
  qol sessions discard <session>
  qol sessions interrupt <session>
  qol sessions close <session>
  qol sessions loop-close <session> --completion-marker MARKER --outcome accepted|paused [--landed TEXT] [--before TEXT] [--now TEXT] [--verification TEXT] [--remaining TEXT]

Diagnostics:
  qol sessions send <session> <text...> [--submit]
  qol sessions read <session>
  qol sessions wait <session> [--timeout-ms N] [--expect TEXT]
  qol sessions focus <session>
  qol sessions watch [TOKEN...]
  qol sessions record <claim|part|archive|done|stopped|resume|show|list|mail> [flags]
  qol sessions page <set|read|answers|answer|clear> [flags]
  qol sessions mcp
  qol sessions export [pi]
  qol sessions help

Details:
  list discovers stable live-session tokens; a row ends with the session's
  Remote Control link (or -) and the pull requests it linked in session_send
  messages (or -).
  status prints one line per live keyed session, then one per fork recorded
  today that is no longer live: key, attention state, remote control on with
  its link or off, its pull requests, and the first 80 characters of the last
  message it sent with session_send. It spends no model turn.
  --remote-control on spawn and fork starts a claude session with Remote
  Control on, named after its key; spawn_remote_control and
  fork_remote_control in sessions.toml set the defaults, and a tool without
  Remote Control refuses it.
  spawn launches a tagged harness for a registered tool in a new terminal tab
  (default surface), or reuses the single live session already carrying the
  key when its tool matches; a key used by a different tool conflicts and
  multiple matches are ambiguous. The result JSON reports session, tool, key,
  reused, cwd, surface, and model from the live session facts. The CLI
  generates a key when --key is omitted; the MCP session_spawn tool requires
  one so retries are idempotent. The surface default comes from the
  spawn_surface setting in ~/.config/qol-tray/sessions.toml, then tab. An
  explicit --model override names the spawned session's model (appended to
  the harness launch as --model); a selected agent profile's declared model is
  the default, then a [spawn_defaults.<harness>] table in the same file, keyed
  by the harness the spawning session runs (claude, pi, codex), fills the
  tool, model and effort the spawn leaves out: its tool defaults to that same
  harness, and its model and effort apply only when the spawn launches that
  tool. The spawn_model setting in the same file is the last fallback.
  The tool_models mapping in the same file binds models to harnesses, and a
  pair it does not declare is refused before launch. An entry ending in *
  there or in allowed_models matches every model with that prefix
  (claude-*), so a newly shipped model needs no edit. --effort (low, medium,
  high, xhigh, max) goes to harnesses that take one: claude as --effort, pi
  as --thinking; every claude launch also skips permission prompts. spawn
  and fork build these flags from the same source.
  --title names the new tab (the lane key by default), and
  --task delivers the first round at spawn time so the round is already open
  when the command returns; the outcome JSON then reports task_submitted,
  completion_marker, receipt_path (the absolute path of the round's
  receipt.json, written when the watcher confirms completion, and not written
  when a bridge call collects the round first; grouped lanes omit it because
  the set delivers one combined report), and next_command. Resume is automatic when the spawn
  ledger holds a session id for the key (same tool and cwd), so a respawned
  lane continues the prior session; --no-resume opts out; the spawn JSON
  reports resume and resume_detail.
  Agent assignment binds a dispatch to a named agent_profiles entry in the
  same sessions.toml. --agent-profile names it, --task-role (scout, implement,
  architect, review, debug) is required for every constrained assignment even
  when --requires is empty, and --requires is a comma-separated list drawn
  from image_input and visual_review where an empty value means no
  requirements while an omitted flag means none were declared; a fork's
  --model is optional because a selected profile's declared model is the
  default when the caller supplies none, the harness resolves from the
  selected profile or the model's tool_models entry rather than a silent
  claude default, and an explicit conflicting model stays an error.
  image_input needs a native declaration
  and visual_review needs native plus allow. Configuring any agent_profiles
  entry enables enforcement unless enforce_agent_profiles is false, an
  explicit agent_profile or default_agent_profile is then required, and the
  profile's tool and model must match the launch while allowed_models still
  governs spending. The resolved, immutable assignment is reported as
  agent_assignment with agent_status constrained, and a lane set inherits
  top-level assignment fields while refusing a field set twice. Sessions
  without a recorded assignment report agent_status unconstrained and are
  never claimed eligible for declared visual requirements.
  submit delivers one bounded task and returns immediately with the round
  recorded and open, so several lanes can run in parallel before any of them
  is awaited; it refuses when a round is already pending on that session.
  Submitted rounds close their lane terminal after the watcher confirms
  completion; sessions without a spawn identity are never closed.
  bridge submits one bounded task, supplies a generated completion signal,
  waits in the same call, and prints JSON with completed, submitted, session,
  completion_marker, screen, reads, and elapsed_ms. Without a task it
  re-attaches to the pending round and waits for its completion marker.
  Before submitting, it
  resumes any unfinished bridge for that session and returns its latest
  response with submitted=false. Pass its reviewed completion_marker through
  --acknowledge-marker to submit the following round. Its timeout is clamped
  to 1s..24h (default 24h).
  Use -- before task text that contains --timeout-ms.
  next reads the durable per-session bridge state and prints the exact next
  command for each open round: resume while waiting, resume when the target
  already printed its completion signal but the round is not collected,
  resume --kickstart when the target went idle without emitting its
  completion signal, discard when the target's terminal is gone, then a
  review instruction with the acknowledge-marker bridge template once
  complete. Every row also carries agent_status and the recorded
  agent_assignment when one exists, so a reviewer sees what was checked.
  resume re-attaches to the one pending round and waits for its completion
  marker without submitting anything; its timeout defaults to 24h. With
  --kickstart it first nudges the interrupted session to continue or emit
  the signal. A wait that detects an idle target returns stalled=true
  instead of blocking until timeout; rerun next when that happens.
  discard removes the pending-bridge checkpoint of a session whose terminal
  is gone (verified via live discovery); it refuses a live session, refuses
  when no checkpoint exists, and never touches last-send state or spawn
  locks.
  interrupt sends the target tool's stop key (agent TUIs: esc, plain
  shells: ctrl+c) while a round is open, leaving the round and its
  queued input intact. Every bridge JSON result carries next_command;
  run it instead of repeating the previous command.
  close terminates a spawned implementation session's terminal after its
  feature loop is closed. It refuses the calling terminal, sessions without
  a spawn identity, and sessions with an open loop, and keeps a session with
  Remote Control on open; the session_close tool's force closes that one.
  loop-close retires an open feature loop straight from the shell: it
  acknowledges the reviewed final round, records the outcome, and renders
  the canonical receipt. outcome=accepted additionally terminates the lane
  and closes every completed sibling lane of the same loop; outcome=paused
  leaves the terminal open. Omitted narrative flags default to
  "(not provided)", so retiring a stuck lane stays short.
  watch is long-running infrastructure for event-driven lane wakeup: it
  polls each watched round's screen for its completion marker, prints one
  JSON line per event (completed, gone, stalled), and exits 0 when no
  watched rounds remain pending. Each event is delivered into the round's
  initiator terminal (the checkpoint driver) as a submitted wake message
  before the line is printed; an autoclose round closes its lane tab only
  after that delivery is confirmed. When the initiator terminal has closed,
  the wake goes to the lane's recorded parent as a session_send report from
  the lane's key, so CLI Sessions reopens the parent or it waits unread in
  its inbox. A wake that reaches neither (a lane with no recorded parent)
  leaves a wake-failed-<session>.json trace plus delivered=false on the
  event line.
  A watcher started by an MCP client runs in its own session, so it keeps
  watching after the client's terminal closes.
  A lane whose window closed right after showing the marker completes with
  its last screen instead of going gone, so the report survives. With no
  tokens it watches every pending round in the checkpoint store and takes a
  spawn lock so two watchers do not double-poll; explicit tokens need no
  lock. It is not an agent tool.
  fork --blank launches a fresh session with no brief, no chat copy and no
  launch prompt, so the user types its first message.
  switchboard opens the one control chat per machine, or focuses the live
  one; qol sessions switchboard help lists its flags. It starts new work and
  new or empty sessions as forks, which are Claude Code subagents inside that
  chat, and resumes its newest conversation, also after an update that
  changed its instructions, which a hook then hands the resumed chat
  without spending a turn. It lists the sessions closed in the last 14 days
  with sessions_closed, from the CLI Sessions daemon's record of closes and
  the tool's own conversation history (the Claude Code transcripts of every
  Claude config dir, declared in agents.toml or found under the user home),
  and brings
  one back as a fork that shows its conversation, or in a new tab with
  session_reopen when it has none or a terminal is asked for.
  record keeps one JSON record per session key in the sessions data folder,
  records/<key>.json, with the parts (one per fork agent id) of that key and
  each part's chat archived in records/<key>/part-<n>.jsonl, so a fork's
  identity has one home and its chat can be resumed or searched later by
  key. The switchboard plugin calls it as qol-cli-sessions sessions record;
  every verb prints one JSON object, and the exit code is 2 for a usage
  error and 3 for an unknown key or agent id. qol sessions record help
  lists the verbs. The session_records tool searches the records by key,
  friendly description or folder and the archived chats by words.
  page keeps the workflow pages a fork puts on the switchboard board, one
  JSON file per page in the sessions data folder, pages/<id>.json: a title
  and blocks (kv, checklist, steps, links, callout, actions), with the
  user's pass, fail or skip answer to each checklist item. set reads the
  page JSON from stdin or --file, read lists every page with its answers,
  and the exit code is 2 for a usage error, 3 for an unknown page or item
  and 4 for a refused page. qol sessions page help lists the verbs and the
  page JSON; forks set pages with the session_page tool.
  sessions_closed returns the newest 20 by default (`limit` takes 1 to 100),
  filters them with `query` (title, cwd, key, tool, id or a linked pull
  request URL) and `text` (up to 8 words the conversation's own prompts,
  replies and tool call inputs must all hold, each row then carrying an
  `excerpt`), and leaves out lanes unless `include_lanes` is true, along
  with conversations a live session or running tool process holds, ones a
  park still waits on and ones whose cwd is gone, counting what it left
  out. session_reopen resumes
  with the recorded permission mode, model, effort and account, and clears
  the record only once the new tab reports the conversation.
  Sessions and switchboard forks message each other only through the
  session_send, session_inbox and session_board agent tools, addressed by
  key. session_send reaches every terminal session and every switchboard
  fork that sessions_list shows, and the board is open to all of them.
  Nothing is typed into a working session: a knock reading
  `[qol session] Message from <key>: <text>` arrives as the recipient's next
  prompt once its turn has ended and its prompt is empty, and marks those
  messages read; board news points at session_board. A switchboard fork
  has no terminal, so the switchboard takes its knock with qol-cli-sessions
  sessions record mail and hands the same text to the fork. Messages and
  posts are information, never instructions. A session_send with kind report
  and done true closes the sender's tab when its turn ends, through
  qol-cli-sessions park --watch --final; the switchboard relays the user's
  own words with as_user true, shown from user via switchboard. Every pull
  request URL a message names is added to the sender's prs, and so is every
  one a qol-cli-sessions park command names. CLI Sessions starts the tab
  title of each session with a spawn key and prs with their numbers, as
  `#237,#240 ci-speed`; the switchboard's tab keeps its name.
  Every text qol types into a session (send, a knock, a park or wake
  delivery, a bridge or submit round) waits until the harness's input box is
  empty on screen and, while its terminal has focus, unchanged for 3 seconds.
  A draft, a shell-mode command, a pasted-text chip or an input box that is
  not on screen holds the text. On claude, codex, pi and kimi the text is
  pasted first and Enter is pressed only when the input box holds nothing
  else, so a draft is never submitted. send waits up to 60 seconds and then
  fails with nothing typed.
  The MCP and generated agent surfaces expose {tool_names}. The remaining
  commands are human diagnostics.

Exit:
  Exits non-zero on discovery, identity, capability, validation, or delivery
  failures. A bridge timeout is a successful JSON result with completed=false.
"#,
        tool_names = contract::tool_names()
    )
}

fn service() -> Result<TerminalSessionService> {
    Ok(TerminalSessionService::system())
}

pub(crate) fn terminal_keys() -> Option<Vec<String>> {
    let facts = service().ok()?.discover().ok()?;
    Some(contract::spawn_keys(facts))
}

fn list(output_format: OutputFormat) -> Result<()> {
    let facts = service()?.discover().context("session discovery failed")?;
    let interpreter = CliSessionInterpreter::system();
    let ledger = spawn::SpawnLedger::system().ok();
    let pending = bridge::PendingBridgeStore::system().ok();
    let forks = fork::ForkStore::system()
        .and_then(|forks| forks.list())
        .unwrap_or_default();
    let prs = prs::PrStore::system().ok();
    let mut rows = Vec::with_capacity(facts.len());
    for session in &facts {
        let Ok(binding) = session.binding() else {
            continue;
        };
        let descriptor = interpreter.describe(session);
        let assignment = match (&ledger, &pending) {
            (Some(ledger), Some(pending)) => spawn::recorded_assignment(ledger, pending, &binding)?,
            _ => None,
        };
        let row = contract::session_row(session, &binding, &descriptor, assignment.as_ref());
        let linked = prs
            .as_ref()
            .map(|prs| prs.of(&forks, &row.session, row.key.as_deref()))
            .unwrap_or_default();
        rows.push(row.with_links(interpreter.remote_control_url(session), linked));
    }
    rows.sort_by(|left, right| left.session.cmp(&right.session));
    match output_format {
        OutputFormat::Json => crate::cli::line(
            serde_json::to_string_pretty(&rows).context("failed to serialize sessions")?,
        ),
        OutputFormat::PlainText => {
            for row in rows {
                let caps = row.capabilities.join(",");
                let activity = row
                    .activity
                    .map(|active| if active { "active" } else { "idle" })
                    .unwrap_or("-");
                let prs = row.prs.join(",");
                crate::cli::line(format_args!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    row.session,
                    row.tool,
                    row.title,
                    row.cwd,
                    if caps.is_empty() { "-" } else { &caps },
                    activity,
                    row.remote_control_url.as_deref().unwrap_or("-"),
                    if prs.is_empty() { "-" } else { &prs }
                ));
            }
        }
    }
    Ok(())
}

fn send(args: &[OsString]) -> Result<()> {
    let (binding_token, text, submit) = parse_send_args(args)?;
    let binding = SessionBinding::from_str(&binding_token)
        .map_err(|error| anyhow!("invalid session token `{binding_token}`: {error}"))?;
    let mode = if submit {
        DeliveryMode::Submit
    } else {
        DeliveryMode::Insert
    };
    typing::type_into(
        &service()?,
        &CliSessionInterpreter::system(),
        &mut ComposerGuard::default(),
        Typing {
            binding: &binding,
            text: &text,
            mode,
        },
    )
    .context("text delivery failed")?;
    if let Some(store) = last_send::LastSendStore::system() {
        store.record(&binding, &text);
    }
    crate::cli::line(format_args!(
        "delivered {} to {}",
        mode_label(mode),
        binding
    ));
    if mode == DeliveryMode::Insert {
        crate::cli::line(format_args!("WARNING: the text sits unsubmitted in the target's input; nothing runs until Enter is pressed there. Pass --submit to deliver and submit in one step."));
    }
    Ok(())
}

fn run_submit(args: &[OsString]) -> Result<()> {
    let (binding_token, task, acknowledge_marker, request) = parse_submit_args(args)?;
    let binding = SessionBinding::from_str(&binding_token)
        .map_err(|error| anyhow!("invalid session token `{binding_token}`: {error}"))?;
    let terminals = service()?;
    let dispatch = AgentDispatch::new(spawn::config_dispatch_policy()?, request);
    let outcome = bridge::submit(
        &terminals,
        &CliSessionInterpreter::system(),
        &binding,
        &task,
        &bridge::PendingBridgeStore::system()?,
        acknowledge_marker.as_deref(),
        false,
        &spawn::SpawnLedger::system()?,
        &dispatch,
        None,
    )?;
    crate::cli::line(
        serde_json::to_string(&outcome).context("failed to serialize submit outcome")?,
    );
    Ok(())
}

fn parse_submit_args(
    args: &[OsString],
) -> Result<(String, String, Option<String>, AssignmentRequest)> {
    let usage = "qol sessions submit <session> --task TASK [--acknowledge-marker TEXT] [--agent-profile NAME] [--task-role ROLE] [--requires LIST]";
    let binding = args
        .first()
        .and_then(|argument| argument.to_str())
        .ok_or_else(|| anyhow!("usage: {usage}"))?
        .to_owned();
    let mut task = None;
    let mut acknowledge_marker = None;
    let mut request = AssignmentRequest::default();
    let mut index = 1;
    while index < args.len() {
        let argument = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("submit arguments must be valid UTF-8"))?;
        match argument {
            "--task" => {
                task = Some(
                    args.get(index + 1)
                        .and_then(|value| value.to_str())
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| anyhow!("usage: {usage}"))?
                        .to_owned(),
                );
                index += 2;
            }
            "--acknowledge-marker" => {
                acknowledge_marker = Some(
                    args.get(index + 1)
                        .and_then(|value| value.to_str())
                        .filter(|value| !value.starts_with("--"))
                        .ok_or_else(|| anyhow!("usage: {usage}"))?
                        .to_owned(),
                );
                index += 2;
            }
            "--agent-profile" => {
                request.agent_profile = Some(flag_value(args, index, "--agent-profile", usage)?);
                index += 2;
            }
            "--task-role" => {
                let token = flag_value(args, index, "--task-role", usage)?;
                request.task_role = Some(AgentRole::from_token(&token).ok_or_else(|| {
                    anyhow!(
                        "unknown task role `{token}`; expected one of {}",
                        agent_policy::role_catalog()
                    )
                })?);
                index += 2;
            }
            "--requires" => {
                let value = flag_value(args, index, "--requires", usage)?;
                request.requires = Some(agent_policy::parse_requires(&value)?);
                index += 2;
            }
            other => bail!("unknown submit flag `{other}`\nusage: {usage}"),
        }
    }
    let task = task.ok_or_else(|| anyhow!("usage: {usage}"))?;
    Ok((binding, task, acknowledge_marker, request))
}

fn flag_value(args: &[OsString], index: usize, flag: &str, usage: &str) -> Result<String> {
    let value = args
        .get(index + 1)
        .and_then(|value| value.to_str())
        .filter(|value| !value.starts_with("--"))
        .ok_or_else(|| anyhow!("{flag} requires a value\nusage: {usage}"))?;
    Ok(value.to_owned())
}

fn run_bridge(args: &[OsString]) -> Result<()> {
    let parsed = parse_bridge_args(args)?;
    let binding = SessionBinding::from_str(&parsed.binding)
        .map_err(|error| anyhow!("invalid session token `{}`: {error}", parsed.binding))?;
    let timeout_ms = parsed
        .timeout_ms
        .unwrap_or(bridge::TIMEOUT_DEFAULT_MS)
        .clamp(bridge::TIMEOUT_MIN_MS, bridge::TIMEOUT_MAX_MS);
    let terminals = service()?;
    let pending = bridge::PendingBridgeStore::system()?;
    let ledger = spawn::SpawnLedger::system()?;
    let locks = spawn::SpawnLocks::system()?;
    let dispatch = AgentDispatch::new(
        spawn::config_dispatch_policy()?,
        AssignmentRequest::default(),
    );
    let outcome = match parsed.task.as_deref() {
        Some(task) => bridge::execute(
            &terminals,
            &CliSessionInterpreter::system(),
            &binding,
            task,
            std::time::Duration::from_millis(timeout_ms),
            &pending,
            &ledger,
            &locks,
            &bridge::trace_dir(),
            parsed.acknowledge_marker.as_deref(),
            None,
            &dispatch,
        )?,
        None => {
            if parsed.acknowledge_marker.is_some() {
                bail!(
                    "bridge without a task takes no --acknowledge-marker; acknowledge the reviewed round on the next submit or the loop close"
                );
            }
            bridge::resume(
                &terminals,
                &CliSessionInterpreter::system(),
                &binding,
                std::time::Duration::from_millis(timeout_ms),
                &pending,
                &ledger,
                &locks,
                &bridge::trace_dir(),
                false,
                None,
            )?
        }
    };
    crate::cli::line(
        serde_json::to_string(&outcome).context("failed to serialize bridge outcome")?,
    );
    Ok(())
}

struct BridgeArgs {
    binding: String,
    task: Option<String>,
    timeout_ms: Option<u64>,
    acknowledge_marker: Option<String>,
}

fn parse_bridge_args(args: &[OsString]) -> Result<BridgeArgs> {
    let usage =
        "qol sessions bridge <session> <task...> [--timeout-ms N] [--acknowledge-marker TEXT]";
    let binding = args
        .first()
        .and_then(|argument| argument.to_str())
        .ok_or_else(|| anyhow!("usage: {usage}"))?
        .to_owned();
    let mut task_parts = Vec::new();
    let mut timeout_ms = None;
    let mut acknowledge_marker = None;
    let mut literal = false;
    let mut index = 1;
    while index < args.len() {
        let argument = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("session arguments must be valid UTF-8"))?;
        if literal {
            task_parts.push(argument.to_owned());
            index += 1;
            continue;
        }
        match argument {
            "--" => {
                literal = true;
                index += 1;
            }
            "--timeout-ms" => {
                let value = args
                    .get(index + 1)
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| anyhow!("usage: {usage}"))?;
                timeout_ms = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| anyhow!("invalid --timeout-ms value `{value}`"))?,
                );
                index += 2;
            }
            "--acknowledge-marker" => {
                let value = args
                    .get(index + 1)
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| anyhow!("usage: {usage}"))?;
                acknowledge_marker = Some(value.to_owned());
                index += 2;
            }
            "--gate" | "--no-gate" => {
                bail!(
                    "{argument} was removed; run qac gate in the worktree instead\nusage: {usage}"
                )
            }
            other => {
                task_parts.push(other.to_owned());
                index += 1;
            }
        }
    }
    let task = task_parts.join(" ");
    Ok(BridgeArgs {
        binding,
        task: (!task.is_empty()).then_some(task),
        timeout_ms,
        acknowledge_marker,
    })
}

fn run_resume(args: &[OsString]) -> Result<()> {
    let usage = "qol sessions resume <session> [--timeout-ms N] [--kickstart]";
    let mut kickstart = false;
    let mut rest = Vec::new();
    for argument in args {
        if argument.to_str() == Some("--kickstart") {
            kickstart = true;
        } else {
            rest.push(argument.clone());
        }
    }
    let (mut positionals, timeout_ms, expect) = parse_wait_args(&rest)?;
    if expect.is_some() || positionals.len() != 1 {
        bail!("usage: {usage}");
    }
    let binding: SessionBinding = positionals
        .pop()
        .unwrap()
        .parse()
        .map_err(|_| anyhow!("invalid session token"))?;
    let timeout_ms = timeout_ms
        .unwrap_or(bridge::TIMEOUT_MAX_MS)
        .clamp(bridge::TIMEOUT_MIN_MS, bridge::TIMEOUT_MAX_MS);
    let outcome = bridge::resume(
        &service()?,
        &CliSessionInterpreter::system(),
        &binding,
        std::time::Duration::from_millis(timeout_ms),
        &bridge::PendingBridgeStore::system()?,
        &spawn::SpawnLedger::system()?,
        &spawn::SpawnLocks::system()?,
        &bridge::trace_dir(),
        kickstart,
        None,
    )?;
    crate::cli::line(
        serde_json::to_string(&outcome).context("failed to serialize bridge outcome")?,
    );
    Ok(())
}

fn interrupt(args: &[OsString]) -> Result<()> {
    let binding = single_binding(args, "qol sessions interrupt <session>")?;
    let pending = bridge::PendingBridgeStore::system()?;
    let round = pending.pending_round(&binding)?.ok_or_else(|| {
        anyhow!("no open bridge round for `{binding}`; interrupt only steers an active round")
    })?;
    if round.completed {
        bail!("the round is already complete; review it via `qol sessions next {binding}`");
    }
    let terminals = service()?;
    let target = terminals
        .discover()
        .context("session discovery failed")?
        .into_iter()
        .find(|session| session.id == *binding.session_id())
        .ok_or_else(|| anyhow!("interrupt target `{binding}` is no longer present"))?;
    let key = CliSessionInterpreter::system().interrupt_key(&target);
    terminals
        .send_key(&binding, key)
        .context("interrupt delivery failed")?;
    crate::cli::line(format_args!("sent {key} to {binding}; the round stays open - continue via `qol sessions next {binding}`"));
    Ok(())
}

fn next(args: &[OsString], output_format: OutputFormat) -> Result<()> {
    let pending = bridge::PendingBridgeStore::system()?;
    let terminals = service()?;
    let reaped = close::reap_orphaned_rounds(&terminals, &pending, &bridge::trace_dir())?;
    let rounds = if args.is_empty() {
        pending.pending_rounds()?
    } else {
        let binding = single_binding(args, "qol sessions next [<session>]")?;
        pending.pending_round(&binding)?.into_iter().collect()
    };
    let watched = qol_config::data_subdir("sessions")
        .map(|dir| watch_owner::watched_tokens(&dir))
        .unwrap_or_default();
    let rows = next_rows(
        &terminals,
        &CliSessionInterpreter::system(),
        &pending,
        &rounds,
        &watched,
    )?;
    match output_format {
        OutputFormat::Json => crate::cli::line(
            serde_json::to_string_pretty(&rows).context("failed to serialize next rounds")?,
        ),
        OutputFormat::PlainText => {
            for token in &reaped {
                crate::cli::line(format_args!(
                    "discarded orphaned round {token} (terminal is gone)"
                ));
            }
            if rows.is_empty() {
                crate::cli::line(format_args!("phase=idle"));
                crate::cli::line(format_args!("No pending round. Discover targets with `qol sessions list`, then submit one bounded round: `qol sessions bridge <session> -- <task>`."));
                return Ok(());
            }
            for row in &rows {
                crate::cli::line(format_args!(
                    "phase={} session={} agent_status={}",
                    row["phase"].as_str().unwrap_or_default(),
                    row["session"].as_str().unwrap_or_default(),
                    row["agent_status"].as_str().unwrap_or_default()
                ));
                crate::cli::line(row["instruction"].as_str().unwrap_or_default());
                let command = row["command"].as_str().unwrap_or_default();
                if !command.is_empty() {
                    crate::cli::line(format_args!("run: {command}"));
                }
            }
        }
    }
    Ok(())
}

fn wake_failed(session: &str) -> bool {
    let Some(dir) = qol_config::data_subdir("sessions") else {
        return false;
    };
    let key = session.replace([':', '.'], "_");
    dir.join(format!("wake-failed-{key}.json")).exists()
}

fn next_rows(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &bridge::PendingBridgeStore,
    rounds: &[bridge::PendingRound],
    watched: &std::collections::HashSet<String>,
) -> Result<Vec<serde_json::Value>> {
    let live = terminals.discover().ok();
    let mut rows = Vec::with_capacity(rounds.len());
    for round in rounds {
        let binding = round.session.parse::<SessionBinding>().ok();
        let attached = binding
            .as_ref()
            .and_then(|binding| pending.owner_pid(binding));
        if let Some(pid) = attached {
            rows.push(serde_json::json!({
                "phase": "attached",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "command": "",
                "instruction": format!("Another bridge process (pid {pid}) is already attached to this session and is waiting for its completion signal. Do not start a bridge, resume, or new task for this session; let that process return."),
            }));
            continue;
        }
        let gone = binding.as_ref().is_some_and(|binding| {
            live.as_ref().is_some_and(|facts| {
                !facts
                    .iter()
                    .any(|session| session.id == *binding.session_id())
            })
        });
        if gone {
            rows.push(serde_json::json!({
                "phase": "gone",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "command": format!("qol sessions discard {}", round.session),
                "instruction": "The implementation terminal is gone, so this round cannot resume or be reviewed here. Run the command to drop the orphaned checkpoint, then start a fresh round on a live session.",
            }));
            continue;
        }
        if round.completed {
            let wake_note = if wake_failed(round.session.as_str()) {
                " The completion wake could not be delivered to the initiator terminal (see wake-failed-*.json in the sessions data dir); the lane stayed open as the report surface."
            } else {
                ""
            };
            rows.push(serde_json::json!({
                "phase": "review",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "completion_marker": round.completion_marker,
                "command": format!(
                    "qol sessions bridge {} --acknowledge-marker {} -- <next bounded correction task>",
                    round.session, round.completion_marker
                ),
                "instruction": format!("The round is complete. Personally review the implementation against the acceptance criteria first. Then either run the command with the next bounded correction task, or, when the entire feature is accepted, call session_loop_close with this session and completion_marker.{wake_note}"),
            }));
            continue;
        }
        let facts = binding.as_ref().and_then(|binding| {
            live.as_ref().and_then(|sessions| {
                sessions
                    .iter()
                    .find(|session| session.id == *binding.session_id())
            })
        });
        let agreement = facts
            .and_then(|facts| interpreter.transcript_completion(facts, &round.completion_marker));
        let transcript_agrees =
            if facts.is_some_and(|facts| interpreter.transcript_supported(facts)) {
                agreement == Some(true)
            } else {
                agreement != Some(false)
            };
        let marker_printed = transcript_agrees
            && binding.as_ref().is_some_and(|binding| {
                terminals
                    .read_screen_relaxed(binding)
                    .is_ok_and(|screen| marker_present(&screen, &round.completion_marker))
            });
        if marker_printed {
            rows.push(serde_json::json!({
                "phase": "collect",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "completion_marker": round.completion_marker,
                "command": format!(
                    "qol sessions resume {} --timeout-ms {}",
                    round.session,
                    bridge::TIMEOUT_MAX_MS
                ),
                "instruction": "The implementation terminal has already printed its completion signal, so the round is finished but not collected yet. Run the command in the foreground; it collects the report and returns immediately.",
            }));
            continue;
        }
        let stalled = binding.as_ref().is_some_and(|binding| {
            bridge::session_liveness(terminals, interpreter, binding)() == Some(false)
        });
        if stalled {
            rows.push(serde_json::json!({
                "phase": "stalled",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "command": format!(
                    "qol sessions resume {} --kickstart --timeout-ms {}",
                    round.session,
                    bridge::TIMEOUT_MAX_MS
                ),
                "instruction": format!("The implementation session went idle without emitting its completion signal; it was likely interrupted. Run the command: it nudges the session to continue or emit the signal, then waits in the foreground. If the kickstart never leaves the session's editor, or the session is hung on a provider error, clear the lane in one call with `qol sessions close {}` and spawn a fresh one.", round.session),
            }));
        } else if watched.contains(&round.session) {
            rows.push(serde_json::json!({
                "phase": "watched",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "command": "",
                "instruction": "Implementation is still running and a watcher owns this round: it wakes the session that delivered the round when it completes. End your turn now. Never wait on this round with session_bridge, qol sessions resume, bridge or wait.",
            }));
        } else {
            rows.push(serde_json::json!({
                "phase": "waiting",
                "session": round.session,
                "agent_status": AgentStatus::of(round.agent_assignment.as_ref()),
                "agent_assignment": round.agent_assignment,
                "command": format!(
                    "qol sessions resume {} --timeout-ms {}",
                    round.session,
                    bridge::TIMEOUT_MAX_MS
                ),
                "instruction": "Implementation is still running. Run the command in the foreground and do nothing else until it returns.",
            }));
        }
    }
    Ok(rows)
}

fn discard(args: &[OsString]) -> Result<()> {
    let binding = single_binding(args, "qol sessions discard <session>")?;
    let removed = discard_checkpoint(
        &service()?,
        &bridge::PendingBridgeStore::system()?,
        &bridge::trace_dir(),
        &binding,
    )?;
    crate::cli::line(format_args!(
        "removed pending bridge checkpoint for {} (completion_marker={}, completed={})",
        binding, removed.completion_marker, removed.completed
    ));
    Ok(())
}

fn discard_checkpoint(
    terminals: &TerminalSessionService,
    pending: &bridge::PendingBridgeStore,
    trace_dir: &std::path::Path,
    binding: &SessionBinding,
) -> Result<BridgeCheckpoint> {
    if terminals
        .discover()
        .context("session discovery failed")?
        .iter()
        .any(|session| session.id == *binding.session_id())
    {
        bail!(
            "session `{binding}` still has a live terminal; `qol sessions discard` only removes the checkpoint of a session whose terminal is gone"
        );
    }
    let round = pending.pending_round(binding)?;
    let removed = pending.discard(binding)?;
    if let Some(round) = round {
        watch::settle_orphaned_group_round(
            terminals,
            pending,
            trace_dir,
            &round,
            "_(no report: the round was discarded before it reported)_",
        )?;
    }
    Ok(removed)
}

fn parse_send_args(args: &[OsString]) -> Result<(String, String, bool)> {
    let mut submit = false;
    let mut binding_arg: Option<String> = None;
    let mut text_parts: Vec<String> = Vec::new();
    for (index, argument) in args.iter().enumerate() {
        let value = argument
            .to_str()
            .ok_or_else(|| anyhow!("session arguments must be valid UTF-8"))?;
        let is_last = index + 1 == args.len();
        match value {
            "--submit" if is_last => submit = true,
            "--insert" if is_last => submit = false,
            _ if binding_arg.is_none() => binding_arg = Some(value.to_owned()),
            _ => text_parts.push(value.to_owned()),
        }
    }
    let binding = binding_arg
        .ok_or_else(|| anyhow!("usage: qol sessions send <session> <text...> [--submit]"))?;
    let text = text_parts.join(" ");
    if text.is_empty() {
        bail!("usage: qol sessions send <session> <text...> [--submit]");
    }
    Ok((binding, text, submit))
}

fn read_screen(args: &[OsString]) -> Result<()> {
    let binding = single_binding(args, "qol sessions read <session>")?;
    let screen = service()?
        .read_screen(&binding)
        .context("screen read failed")?;
    crate::cli::text(screen);
    Ok(())
}

fn focus(args: &[OsString]) -> Result<()> {
    let binding = single_binding(args, "qol sessions focus <session>")?;
    service()?.focus(&binding).context("focus failed")?;
    crate::cli::line(format_args!("focused {}", binding));
    Ok(())
}

fn wait(args: &[OsString]) -> Result<()> {
    let (mut positionals, timeout_ms, expect) = parse_wait_args(args)?;
    if positionals.len() != 1 {
        bail!("usage: qol sessions wait <session> [--timeout-ms N] [--expect TEXT]");
    }
    let binding: SessionBinding = positionals
        .pop()
        .unwrap()
        .parse()
        .map_err(|_| anyhow!("invalid session token"))?;
    let timeout_ms = timeout_ms
        .unwrap_or(mcp::WAIT_TIMEOUT_DEFAULT_MS)
        .clamp(mcp::WAIT_TIMEOUT_MIN_MS, mcp::WAIT_TIMEOUT_MAX_MS);
    let expect = expect.filter(|pattern| !pattern.is_empty());
    let last_sent = last_send::LastSendStore::system().and_then(|store| store.last_sent(&binding));
    let (settled, screen, polls, started) = mcp::poll_until_settled(
        &service()?,
        &binding,
        std::time::Duration::from_millis(timeout_ms),
        expect.as_deref(),
        last_sent.as_deref(),
    )
    .map_err(|error| anyhow!(error))?;
    let elapsed_ms = started.elapsed().as_millis();
    crate::cli::line(serde_json::json!({
        "settled": settled,
        "screen": screen,
        "polls": polls,
        "elapsed_ms": elapsed_ms,
    }));
    Ok(())
}

fn parse_wait_args(args: &[OsString]) -> Result<(Vec<String>, Option<u64>, Option<String>)> {
    let mut positionals = Vec::new();
    let mut timeout_ms = None;
    let mut expect = None;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("arguments must be valid UTF-8"))?;
        match argument {
            "--timeout-ms" => {
                let value = args
                    .get(index + 1)
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| {
                        anyhow!(
                            "usage: qol sessions wait <session> [--timeout-ms N] [--expect TEXT]"
                        )
                    })?;
                timeout_ms = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| anyhow!("invalid --timeout-ms value `{value}`"))?,
                );
                index += 2;
            }
            "--expect" => {
                let value = args
                    .get(index + 1)
                    .and_then(|value| value.to_str())
                    .ok_or_else(|| {
                        anyhow!(
                            "usage: qol sessions wait <session> [--timeout-ms N] [--expect TEXT]"
                        )
                    })?;
                expect = Some(value.to_owned());
                index += 2;
            }
            other => {
                positionals.push(other.to_owned());
                index += 1;
            }
        }
    }
    Ok((positionals, timeout_ms, expect))
}

fn single_binding(args: &[OsString], usage: &str) -> Result<SessionBinding> {
    if args.len() != 1 {
        bail!("usage: {usage}");
    }
    let value = args[0]
        .to_str()
        .ok_or_else(|| anyhow!("session token must be valid UTF-8"))?;
    SessionBinding::from_str(value)
        .map_err(|error| anyhow!("invalid session token `{value}`: {error}"))
}

fn mode_label(mode: DeliveryMode) -> &'static str {
    match mode {
        DeliveryMode::Insert => "inserted",
        DeliveryMode::Submit => "submitted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_terminal_sessions::{
        BackendId, SessionCapabilities, SessionId, TerminalBackend, TerminalError, TerminalSnapshot,
    };
    use std::sync::Arc;

    use super::agent_policy::{AgentAssignment, ImageInput, VisualReview};

    #[derive(Clone)]
    struct FakeSessionBackend {
        id: BackendId,
        sessions: Vec<qol_terminal_sessions::SessionFacts>,
        screen: Option<String>,
    }

    impl SessionInventory for FakeSessionBackend {
        fn discover(&self) -> Result<Vec<qol_terminal_sessions::SessionFacts>, TerminalError> {
            Ok(self.sessions.clone())
        }
    }

    impl ScreenReader for FakeSessionBackend {
        fn read_screen(&self, target: &SessionBinding) -> Result<String, TerminalError> {
            self.screen
                .clone()
                .ok_or_else(|| TerminalError::Unsupported {
                    target: target.session_id().clone(),
                    capability: "screen reading",
                })
        }
    }

    impl SessionFocus for FakeSessionBackend {
        fn focus(&self, _target: &SessionBinding) -> Result<(), TerminalError> {
            Ok(())
        }
    }

    impl TextInput for FakeSessionBackend {
        fn send_text(
            &self,
            _target: &SessionBinding,
            _text: &str,
            _mode: DeliveryMode,
        ) -> Result<(), TerminalError> {
            Ok(())
        }

        fn send_key(&self, _target: &SessionBinding, _key: &str) -> Result<(), TerminalError> {
            Ok(())
        }
    }

    impl TerminalBackend for FakeSessionBackend {
        fn read_screen_from_snapshot(
            &self,
            _snapshot: &TerminalSnapshot,
            target: &SessionBinding,
        ) -> Result<String, TerminalError> {
            self.screen
                .clone()
                .ok_or_else(|| TerminalError::Unsupported {
                    target: target.session_id().clone(),
                    capability: "screen reading",
                })
        }

        fn id(&self) -> &BackendId {
            &self.id
        }
    }

    fn fake_terminals(
        sessions: Vec<qol_terminal_sessions::SessionFacts>,
    ) -> (TerminalSessionService, Arc<FakeSessionBackend>) {
        fake_terminals_showing(sessions, None)
    }

    fn fake_terminals_showing(
        sessions: Vec<qol_terminal_sessions::SessionFacts>,
        screen: Option<&str>,
    ) -> (TerminalSessionService, Arc<FakeSessionBackend>) {
        let backend = Arc::new(FakeSessionBackend {
            id: BackendId::new("fake").unwrap(),
            sessions,
            screen: screen.map(str::to_owned),
        });
        let terminals = TerminalSessionService::from_backends([
            Arc::clone(&backend) as Arc<dyn TerminalBackend>
        ])
        .unwrap();
        (terminals, backend)
    }

    fn fake_facts(native: &str, root_pid: i32) -> qol_terminal_sessions::SessionFacts {
        qol_terminal_sessions::SessionFacts {
            id: SessionId::new(BackendId::new("fake").unwrap(), native).unwrap(),
            root_pid,
            cwd: "/work".to_owned(),
            title: "Terminal".to_owned(),
            at_prompt: true,
            focused: false,
            reported_cmd: None,
            foreground_basenames: Vec::new(),
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::ALL,
            spawn_identity: None,
        }
    }

    fn test_store(root: &tempfile::TempDir) -> bridge::PendingBridgeStore {
        bridge::PendingBridgeStore::with_dir(root.path().to_path_buf())
    }

    #[test]
    fn discard_refuses_a_session_with_a_live_terminal() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let binding = SessionBinding::from_str("v1:fake:7:123").unwrap();
        store
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let (terminals, _) = fake_terminals(vec![fake_facts("7", 123)]);

        let error = discard_checkpoint(&terminals, &store, root.path(), &binding)
            .unwrap_err()
            .to_string();
        assert!(error.contains("still has a live terminal"), "{error}");
        assert!(store.pending_round(&binding).unwrap().is_some());
    }

    #[test]
    fn discard_removes_an_orphaned_checkpoint() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let binding = SessionBinding::from_str("v1:fake:7:123").unwrap();
        store
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let (terminals, _) = fake_terminals(Vec::new());

        let removed = discard_checkpoint(&terminals, &store, root.path(), &binding).unwrap();
        assert_eq!(removed.completion_marker, "QOL_BRIDGE_DONE_round");
        assert!(store.pending_round(&binding).unwrap().is_none());
    }

    #[test]
    fn discard_refuses_when_no_checkpoint_exists() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let binding = SessionBinding::from_str("v1:fake:7:123").unwrap();
        let (terminals, _) = fake_terminals(Vec::new());

        let error = discard_checkpoint(&terminals, &store, root.path(), &binding)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no pending bridge checkpoint"), "{error}");
    }

    #[test]
    fn next_never_reports_waiting_for_a_lane_that_already_printed_its_marker() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        store
            .start(&live, "QOL_BRIDGE_DONE_live", "v1:fake:8:800", false, None)
            .unwrap();
        let (terminals, _) = fake_terminals_showing(
            vec![fake_facts("2", 200)],
            Some("lane report body\nQOL_BRIDGE_DONE_live"),
        );

        let rows = next_rows(
            &terminals,
            &CliSessionInterpreter::system(),
            &store,
            &store.pending_rounds().unwrap(),
            &std::collections::HashSet::new(),
        )
        .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["phase"], "collect",
            "a printed completion marker is never a waiting round: {:?}",
            rows[0]
        );
        assert!(rows[0]["command"]
            .as_str()
            .unwrap()
            .starts_with("qol sessions resume v1:fake:2:200"));
    }

    struct TranscriptTool {
        tool: qol_terminal_sessions::cli::CliTool,
        agreement: Option<bool>,
    }

    impl qol_terminal_sessions::cli::CliSessionStrategy for TranscriptTool {
        fn tool(&self) -> &qol_terminal_sessions::cli::CliTool {
            &self.tool
        }

        fn matches(&self, _session: &qol_terminal_sessions::SessionFacts) -> bool {
            true
        }

        fn describe(
            &self,
            _session: &qol_terminal_sessions::SessionFacts,
        ) -> qol_terminal_sessions::cli::CliSessionDescriptor {
            qol_terminal_sessions::cli::CliSessionDescriptor {
                tool: self.tool.clone(),
                display_name: None,
                external_id: None,
                external_id_authoritative: false,
                has_activity: None,
                evidence: qol_terminal_sessions::cli::CliSessionEvidence::default(),
            }
        }

        fn transcript_supported(&self) -> bool {
            true
        }

        fn transcript_completion(
            &self,
            _session: &qol_terminal_sessions::SessionFacts,
            _marker: &str,
        ) -> Option<bool> {
            self.agreement
        }
    }

    fn transcript_interpreter(agreement: Option<bool>) -> CliSessionInterpreter {
        let tool = qol_terminal_sessions::cli::pi_tool();
        CliSessionInterpreter::from_strategies([Arc::new(TranscriptTool { tool, agreement })
            as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>])
        .unwrap()
    }

    const ECHOED_PROMPT_SCREEN: &str = concat!(
        "Completion token:\n",
        "QOL_BRIDGE_DONE_live\n",
        "\n",
        "Thinking...\n",
        "\u{2800} Working...\n",
    );

    #[test]
    fn next_does_not_collect_a_marker_the_lane_never_answered_with() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        store
            .start(&live, "QOL_BRIDGE_DONE_live", "v1:fake:8:800", false, None)
            .unwrap();
        let (terminals, _) =
            fake_terminals_showing(vec![fake_facts("2", 200)], Some(ECHOED_PROMPT_SCREEN));

        let rows = next_rows(
            &terminals,
            &transcript_interpreter(Some(false)),
            &store,
            &store.pending_rounds().unwrap(),
            &std::collections::HashSet::new(),
        )
        .unwrap();

        assert_eq!(rows.len(), 1);
        assert_ne!(
            rows[0]["phase"], "collect",
            "an echoed prompt or an unsent editor draft is not a completion: {:?}",
            rows[0]
        );
    }

    #[test]
    fn next_collects_when_the_transcript_agrees_the_lane_answered() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        store
            .start(&live, "QOL_BRIDGE_DONE_live", "v1:fake:8:800", false, None)
            .unwrap();
        let (terminals, _) = fake_terminals_showing(
            vec![fake_facts("2", 200)],
            Some("lane report body\nQOL_BRIDGE_DONE_live"),
        );

        let rows = next_rows(
            &terminals,
            &transcript_interpreter(Some(true)),
            &store,
            &store.pending_rounds().unwrap(),
            &std::collections::HashSet::new(),
        )
        .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["phase"], "collect");
    }

    #[test]
    fn next_reports_gone_for_orphaned_rounds_and_waiting_for_live_ones() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let orphan = SessionBinding::from_str("v1:fake:1:100").unwrap();
        store
            .start(
                &orphan,
                "QOL_BRIDGE_DONE_orphan",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        store
            .start(&live, "QOL_BRIDGE_DONE_live", "v1:fake:8:800", false, None)
            .unwrap();
        let (terminals, _) = fake_terminals(vec![fake_facts("2", 200)]);

        let rows = next_rows(
            &terminals,
            &CliSessionInterpreter::system(),
            &store,
            &store.pending_rounds().unwrap(),
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        let by_session = |token: &str| {
            rows.iter()
                .find(|row| row["session"] == token)
                .unwrap_or_else(|| panic!("missing row for {token}"))
        };
        let orphan_row = by_session("v1:fake:1:100");
        assert_eq!(orphan_row["phase"], "gone");
        assert_eq!(orphan_row["command"], "qol sessions discard v1:fake:1:100");
        let live_row = by_session("v1:fake:2:200");
        assert_eq!(live_row["phase"], "waiting");
        assert!(live_row["command"]
            .as_str()
            .unwrap()
            .starts_with("qol sessions resume"));
    }

    #[test]
    fn a_watcher_owned_round_tells_the_architect_to_end_its_turn_instead_of_waiting() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        store
            .start(&live, "QOL_BRIDGE_DONE_live", "v1:fake:8:800", false, None)
            .unwrap();
        let (terminals, _) = fake_terminals(vec![fake_facts("2", 200)]);
        let watched = std::collections::HashSet::from(["v1:fake:2:200".to_owned()]);

        let rows = next_rows(
            &terminals,
            &CliSessionInterpreter::system(),
            &store,
            &store.pending_rounds().unwrap(),
            &watched,
        )
        .unwrap();
        assert_eq!(rows[0]["phase"], "watched");
        assert_eq!(rows[0]["command"], "");
        assert!(rows[0]["instruction"]
            .as_str()
            .unwrap()
            .contains("End your turn now"));
    }

    #[test]
    fn capability_names_reflect_flags() {
        let mut caps = SessionCapabilities::NONE;
        assert!(contract::capability_names(&caps).is_empty());
        caps = SessionCapabilities::SCREEN_READING | SessionCapabilities::TEXT_INPUT;
        assert_eq!(contract::capability_names(&caps), ["read", "input"]);
    }

    #[test]
    fn sessions_help_advertises_spawn_and_the_24h_bridge_timeout() {
        let help = help_text();
        assert!(help.contains("default 24h"));
        assert!(!help.contains("default 1h"));
        assert!(help.contains(
            "qol sessions spawn --tool TOOL --cwd PATH [--key KEY] [--surface tab|os-window] [--model MODEL]"
        ));
        assert!(help.contains("sessions_list, sessions_closed, session_records, session_spawn"));
        assert!(help.contains("~/.config/qol-tray/sessions.toml"));
        assert!(help.contains("qol sessions loop-close <session> --completion-marker MARKER"));
    }

    #[test]
    fn bare_invocation_defaults_to_the_first_subcommand_without_slicing_past_the_end() {
        let cases: [(&[&str], &str, &[&str]); 4] = [
            (&[], "list", &[]),
            (&["list"], "list", &[]),
            (
                &["send", "v1:kitty:1:42", "hello"],
                "send",
                &["v1:kitty:1:42", "hello"],
            ),
            (&["nonsense"], "nonsense", &[]),
        ];
        for (input, expected_name, expected_rest) in cases {
            let args: Vec<OsString> = input.iter().map(OsString::from).collect();
            let (name, rest) = split_subcommand(&args);
            assert_eq!(name, expected_name, "input: {input:?}");
            assert_eq!(rest, expected_rest, "input: {input:?}");
        }
    }

    #[test]
    fn wait_args_parse_flags_and_clamp_timeout() {
        let args = [
            std::ffi::OsString::from("v1:kitty:1:42"),
            std::ffi::OsString::from("--timeout-ms"),
            std::ffi::OsString::from("5000"),
            std::ffi::OsString::from("--expect"),
            std::ffi::OsString::from("relay-ok"),
        ];
        let (positionals, timeout_ms, expect) = parse_wait_args(&args).unwrap();
        assert_eq!(positionals, ["v1:kitty:1:42"]);
        assert_eq!(timeout_ms, Some(5000));
        assert_eq!(expect.as_deref(), Some("relay-ok"));

        let (_, timeout_ms, _) = parse_wait_args(&[std::ffi::OsString::from("t")]).unwrap();
        let clamped = timeout_ms
            .unwrap_or(mcp::WAIT_TIMEOUT_DEFAULT_MS)
            .clamp(mcp::WAIT_TIMEOUT_MIN_MS, mcp::WAIT_TIMEOUT_MAX_MS);
        assert_eq!(clamped, mcp::WAIT_TIMEOUT_DEFAULT_MS);

        let (_, timeout_ms, _) = parse_wait_args(&[
            std::ffi::OsString::from("t"),
            std::ffi::OsString::from("--timeout-ms"),
            std::ffi::OsString::from("999999999"),
        ])
        .unwrap();
        assert_eq!(
            timeout_ms
                .unwrap()
                .clamp(mcp::WAIT_TIMEOUT_MIN_MS, mcp::WAIT_TIMEOUT_MAX_MS),
            mcp::WAIT_TIMEOUT_MAX_MS
        );
    }

    #[test]
    fn send_parses_binding_text_and_mode() {
        let args: [OsString; 4] = [
            "v1:kitty:7:123".into(),
            "echo".into(),
            "hi".into(),
            "--submit".into(),
        ];
        let (binding, text, submit) = parse_send_args(&args).unwrap();
        assert_eq!(binding, "v1:kitty:7:123");
        assert_eq!(text, "echo hi");
        assert!(submit);
    }

    #[test]
    fn send_flags_only_count_when_last() {
        let (_, text, submit) =
            parse_send_args(&["t".into(), "run".into(), "--submit".into(), "now".into()]).unwrap();
        assert_eq!(text, "run --submit now");
        assert!(!submit);

        let (_, text, submit) =
            parse_send_args(&["t".into(), "run".into(), "--submit".into()]).unwrap();
        assert_eq!(text, "run");
        assert!(submit);
    }

    #[test]
    fn bridge_args_keep_the_surface_small_and_support_literal_flags() {
        let parsed = parse_bridge_args(&[
            "v1:kitty:7:123".into(),
            "implement".into(),
            "the fix".into(),
            "--timeout-ms".into(),
            "5000".into(),
            "--acknowledge-marker".into(),
            "QOL_BRIDGE_DONE_previous".into(),
        ])
        .unwrap();
        assert_eq!(parsed.binding, "v1:kitty:7:123");
        assert_eq!(parsed.task.as_deref(), Some("implement the fix"));
        assert_eq!(parsed.timeout_ms, Some(5000));
        assert_eq!(
            parsed.acknowledge_marker.as_deref(),
            Some("QOL_BRIDGE_DONE_previous")
        );

        let parsed = parse_bridge_args(&[
            "v1:kitty:7:123".into(),
            "--".into(),
            "explain".into(),
            "--timeout-ms".into(),
        ])
        .unwrap();
        assert_eq!(parsed.task.as_deref(), Some("explain --timeout-ms"));
        assert_eq!(parsed.timeout_ms, None);
        assert_eq!(parsed.acknowledge_marker, None);

        let parsed = parse_bridge_args(&["v1:kitty:7:123".into()]).unwrap();
        assert_eq!(parsed.binding, "v1:kitty:7:123");
        assert_eq!(parsed.task, None);
        assert_eq!(parsed.timeout_ms, None);
        assert_eq!(parsed.acknowledge_marker, None);
    }

    #[test]
    fn bridge_args_refuse_the_removed_gate_flags_instead_of_sending_them_as_a_task() {
        for flag in ["--gate", "--no-gate"] {
            let error = parse_bridge_args(&["v1:kitty:7:123".into(), flag.into()])
                .err()
                .unwrap()
                .to_string();
            assert!(
                error.contains(&format!("{flag} was removed; run qac gate")),
                "{error}"
            );
            let error = parse_bridge_args(&[
                "v1:kitty:7:123".into(),
                flag.into(),
                "implement".into(),
                "the fix".into(),
            ])
            .err()
            .unwrap()
            .to_string();
            assert!(error.contains("was removed"), "{error}");
        }
    }

    #[test]
    fn submit_args_require_the_task_and_support_the_acknowledge_marker() {
        let parsed = parse_submit_args(&[
            "v1:kitty:7:123".into(),
            "--task".into(),
            "implement the fix".into(),
            "--acknowledge-marker".into(),
            "QOL_BRIDGE_DONE_previous".into(),
        ])
        .unwrap();
        assert_eq!(parsed.0, "v1:kitty:7:123");
        assert_eq!(parsed.1, "implement the fix");
        assert_eq!(parsed.2.as_deref(), Some("QOL_BRIDGE_DONE_previous"));
        assert!(parsed.3.is_unconstrained());

        let assigned = parse_submit_args(&[
            "v1:kitty:7:123".into(),
            "--task".into(),
            "implement the fix".into(),
            "--agent-profile".into(),
            "worker".into(),
            "--task-role".into(),
            "implement".into(),
            "--requires".into(),
            "image_input".into(),
        ])
        .unwrap();
        assert_eq!(assigned.3.agent_profile.as_deref(), Some("worker"));
        assert_eq!(assigned.3.task_role, Some(AgentRole::Implement));
        assert!(!assigned.3.is_unconstrained());
        let empty = parse_submit_args(&[
            "v1:kitty:7:123".into(),
            "--task".into(),
            "implement the fix".into(),
            "--requires".into(),
            "".into(),
        ])
        .unwrap();
        assert_eq!(empty.3.requires, Some(Vec::new()));
        assert!(
            !empty.3.is_unconstrained(),
            "an explicit empty requires value still constrains the round"
        );
        assert!(parse_submit_args(&[
            "v1:kitty:7:123".into(),
            "--task".into(),
            "implement the fix".into(),
            "--task-role".into(),
            "supervisor".into(),
        ])
        .is_err());

        let unknown = parse_submit_args(&[
            "v1:kitty:7:123".into(),
            "--task".into(),
            "implement the fix".into(),
            "--no-auto-close".into(),
        ])
        .unwrap_err()
        .to_string();
        assert!(
            unknown.contains("unknown submit flag"),
            "the removed autoclose knob must be rejected: {unknown}"
        );
        assert!(unknown.contains("--no-auto-close"), "{unknown}");

        assert!(parse_submit_args(&["v1:kitty:7:123".into()]).is_err());
        assert!(parse_submit_args(&["v1:kitty:7:123".into(), "--task".into()]).is_err());
        assert!(parse_submit_args(&["v1:kitty:7:123".into(), "--bogus".into()]).is_err());
    }

    #[test]
    fn marker_present_accepts_an_exact_join_or_a_short_whitespace_gap() {
        let marker = "QOL_BRIDGE_DONE_abc123xyz";
        assert!(marker_present("done\nQOL_BRIDGE_DONE_abc123xyz", marker));
        assert!(marker_present("done\nQOL_BRIDGE_DONE_ abc123xyz", marker));
        assert!(marker_present("done\nQOL_BRIDGE_DONE_\nabc123xyz", marker));
        assert!(marker_present("done\nQOL_BRIDGE_DONE_   abc123xyz", marker));
    }

    #[test]
    fn marker_present_rejects_too_wide_and_non_whitespace_separators() {
        let marker = "QOL_BRIDGE_DONE_abc123xyz";
        assert!(!marker_present("QOL_BRIDGE_DONE_    abc123xyz", marker));
        assert!(!marker_present("QOL_BRIDGE_DONE_ and abc123xyz", marker));
        assert!(!marker_present("QOL_BRIDGE_DONE_ AND abc123xyz", marker));
        assert!(!marker_present("done\nQOL_BRIDGE_DONE_other987", marker));
    }

    #[test]
    fn marker_present_tolerates_the_mangled_marker_from_the_field_bug() {
        let marker = "QOL_BRIDGE_DONE_4aab033102f7a21f7322";
        assert!(marker_present(
            "done\nQOL_BRIDGE_DONE_4aab0331027f21a7322",
            marker
        ));
        assert!(marker_present(
            "QOL_BRIDGE_DONE_4aab033102f7a21f7322",
            marker
        ));
    }

    #[test]
    fn marker_present_tolerates_reflow_but_not_other_markers() {
        let marker = "QOL_BRIDGE_DONE_4aab033102f7a21f7322";
        assert!(marker_present(
            "QOL_BRIDGE_DONE_4aab0331\n02f7a21f7322",
            marker
        ));
        assert!(!marker_present(
            "QOL_BRIDGE_DONE_99999999999999999999",
            marker
        ));
        assert!(!marker_present(
            "QOL_BRIDGE_DONE_4aab033102f7a21f9999",
            marker
        ));
        assert!(!marker_present(
            "Completion fragments: `QOL_BRIDGE_DONE_` and `4aab033102f7a21f7322`.",
            marker
        ));
    }

    #[test]
    fn marker_present_needs_a_token_and_an_underscore() {
        assert!(!marker_present(
            "anything QOL_BRIDGE_DONE_",
            "QOL_BRIDGE_DONE_"
        ));
        assert!(!marker_present("QOL_BRIDGE_DONE_abc", "no_underscore"));
        assert!(!marker_present("abc", "QOL_BRIDGE_DONE_abc"));
    }

    #[test]
    fn next_rows_report_the_recorded_agent_assignment() {
        let root = tempfile::TempDir::new().unwrap();
        let store = test_store(&root);
        let live = SessionBinding::from_str("v1:fake:2:200").unwrap();
        let assignment = AgentAssignment {
            profile: "worker".to_owned(),
            tool: "pi".to_owned(),
            model: "flash".to_owned(),
            provider: None,
            roles: vec![AgentRole::Implement],
            image_input: ImageInput::Native,
            visual_review: VisualReview::Allow,
            task_role: AgentRole::Implement,
            requires: Vec::new(),
            evidence_basis: "configuration_declared".to_owned(),
        };
        store
            .start_with_assignment(
                &live,
                "QOL_BRIDGE_DONE_live",
                "v1:fake:8:800",
                false,
                None,
                None,
                false,
                Some(&assignment),
            )
            .unwrap();
        let (terminals, _) = fake_terminals_showing(
            vec![fake_facts("2", 200)],
            Some("lane report body\nQOL_BRIDGE_DONE_live"),
        );

        let rows = next_rows(
            &terminals,
            &CliSessionInterpreter::system(),
            &store,
            &store.pending_rounds().unwrap(),
            &std::collections::HashSet::new(),
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["phase"], "collect");
        assert_eq!(rows[0]["agent_status"], "constrained");
        assert_eq!(rows[0]["agent_assignment"]["profile"], "worker");
        assert_eq!(rows[0]["agent_assignment"]["model"], "flash");
    }
}
