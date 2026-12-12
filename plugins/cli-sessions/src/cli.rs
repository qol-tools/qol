use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use qol_headless::{
    Command, CommandResult, DoctorCheck, HeadlessApp, OutputFormat, PlainTextOutput,
};
use qol_runtime::protocol::{DaemonRequest, DaemonResponse};
use qol_terminal_sessions::{BackendId, SessionId};

use crate::daemon::actions::CONFIG;
use crate::PLUGIN_ID;

const OPEN: &str = "open";
const SESSIONS: &str = "sessions";
const MCP: &str = "mcp";
const SWITCHBOARD: &str = "switchboard";
const RECORD: &str = "record";
const HERE: &str = "--here";

pub fn exit_code(args: impl IntoIterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.into_iter().collect();
    if let Some(result) = qol_terminal_sessions::console::helper(&args) {
        return result.emit();
    }
    if let Some((command, rest)) = args.split_first() {
        if command == crate::park::PARK {
            return park(rest).emit();
        }
        if command == crate::fork_watch::FORK_WATCH {
            return fork_watch(rest).emit();
        }
        if command == crate::park::LANE_EXEC {
            return lane_exec(rest).emit();
        }
        if command == SESSIONS && rest.first().is_some_and(|verb| verb == RECORD) {
            return record(&rest[1..]).emit();
        }
        if let Some(engine_args) = engine_args(command, rest) {
            return sessions(&engine_args).emit();
        }
        if let Some(engine_args) = engine_help(command, rest) {
            return sessions(&engine_args).emit();
        }
        if command == SWITCHBOARD && rest.iter().any(|arg| arg == HERE) {
            return switchboard_here(rest).emit();
        }
    }
    app().run(args)
}

fn engine_args(command: &str, rest: &[String]) -> Option<Vec<OsString>> {
    match command {
        SESSIONS => Some(rest.iter().map(OsString::from).collect()),
        MCP => Some(
            std::iter::once(MCP)
                .chain(rest.iter().map(String::as_str))
                .map(OsString::from)
                .collect(),
        ),
        _ => None,
    }
}

fn engine_help(command: &str, rest: &[String]) -> Option<Vec<OsString>> {
    match rest {
        [target] if command == "help" => engine_args(target, &[command.to_string()]),
        _ => None,
    }
}

fn sessions(args: &[OsString]) -> CommandResult {
    match qol_sessions_engine::run(args, OutputFormat::PlainText) {
        Ok(()) => CommandResult::success(""),
        Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID} {SESSIONS}: {error:#}")),
    }
}

fn record(args: &[String]) -> CommandResult {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (stdout, code) = qol_sessions_engine::run_record(&args);
    CommandResult::new(format!("{stdout}\n"), "", code)
}

fn switchboard_profile_from_args(
    args: &[String],
) -> anyhow::Result<qol_sessions_engine::switchboard::Profile> {
    let mut profile = crate::config::load().switchboard_profile();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            HERE => {}
            "--harness" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| anyhow::anyhow!("--harness requires a value"))?;
                profile.harness = Some(value.clone());
                if !args.iter().any(|arg| arg == "--model") {
                    profile.model =
                        qol_sessions_engine::switchboard::default_model_for_harness(Some(value));
                }
            }
            "--model" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| anyhow::anyhow!("--model requires a value"))?;
                profile.model = value.clone();
            }
            "--effort" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| anyhow::anyhow!("--effort requires a value"))?;
                profile.effort = value.clone();
            }
            other => anyhow::bail!("unexpected argument `{other}`"),
        }
        index += 1;
    }
    Ok(profile)
}

fn switchboard_here(args: &[String]) -> CommandResult {
    log::set_max_level(log::LevelFilter::Warn);
    let profile = match switchboard_profile_from_args(args) {
        Ok(profile) => profile,
        Err(error) => {
            return CommandResult::usage_error(format!("{PLUGIN_ID} {SWITCHBOARD}: {error:#}"))
        }
    };
    match qol_sessions_engine::switchboard::here(&profile) {
        Ok(Some(code)) => CommandResult::new("", "", code),
        Ok(None) => CommandResult::new("", "", qol_sessions_engine::switchboard::HERE_TAKEN_EXIT),
        Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID} {SWITCHBOARD}: {error:#}")),
    }
}

fn lane_exec(args: &[String]) -> CommandResult {
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    match qol_agent_launch::lane_exec::run(&args) {
        Ok(()) => CommandResult::success(""),
        Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID} lane-exec: {error:#}")),
    }
}

fn park(args: &[String]) -> CommandResult {
    match crate::park::run(args) {
        Ok(crate::park::Invocation::Help) => CommandResult::success(crate::park::HELP),
        Ok(crate::park::Invocation::Ran) => CommandResult::success(""),
        Ok(crate::park::Invocation::Parked(outcome)) => {
            match serde_json::to_string_pretty(&outcome) {
                Ok(json) => CommandResult::success(json),
                Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID} park: {error}")),
            }
        }
        Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID} park: {error:#}")),
    }
}

fn fork_watch(args: &[String]) -> CommandResult {
    use crate::fork_watch::Invocation;
    match crate::fork_watch::run(args) {
        Ok(Invocation::Help) => CommandResult::success(crate::fork_watch::HELP),
        Ok(Invocation::Ran) => CommandResult::success(""),
        Ok(Invocation::Finished { code, output }) => CommandResult::new(output, "", code),
        Ok(Invocation::Delivered(json)) => CommandResult::success(json),
        Err(error) => CommandResult::runtime_error(format!(
            "{PLUGIN_ID} {}: {error:#}",
            crate::fork_watch::FORK_WATCH
        )),
    }
}

fn app() -> HeadlessApp {
    app_with_handlers(run_daemon, send_action, crate::doctor::checks())
}

fn app_with_handlers<Run, SendAction>(
    run: Run,
    send: SendAction,
    doctor_checks: Vec<DoctorCheck>,
) -> HeadlessApp
where
    Run: Fn(bool) -> CommandResult + Send + Sync + 'static,
    SendAction: Fn(&str) -> bool + Send + Sync + 'static,
{
    let run = Arc::new(run);
    let send = Arc::new(send);

    let daemon_run = Arc::clone(&run);
    let open_run = Arc::clone(&run);
    let open_send = Arc::clone(&send);
    let next_send = Arc::clone(&send);
    let snapshot_send = send;

    HeadlessApp::new(PLUGIN_ID, PLUGIN_ID)
        .about("Track live terminal sessions and summon the retained CLI Sessions panel.")
        .default_command(["run"])
        .command(
            Command::new("run")
                .alias("daemon")
                .about("Run the resident session monitor and retained GPUI panel host.")
                .usage(format!("{PLUGIN_ID} run"))
                .detail("The legacy `daemon` command is an alias.")
                .detail(
                    "The panel starts hidden and reconciles terminal sessions in the background.",
                )
                .output("Lifecycle diagnostics are written to stderr.")
                .exit_behavior("Runs until stopped; exits non-zero if daemon startup fails.")
                .run_result(move |_| Ok(daemon_run(false))),
        )
        .command(
            Command::new(OPEN)
                .about("Show the retained CLI Sessions panel.")
                .usage(format!("{PLUGIN_ID} {OPEN}"))
                .detail("Signals the resident daemon, or starts it with the panel visible.")
                .output("No stdout on success.")
                .exit_behavior("Exits non-zero only if fallback daemon startup fails.")
                .run_result(move |_| {
                    if open_send(OPEN) {
                        return Ok(CommandResult::success(""));
                    }
                    Ok(open_run(true))
                }),
        )
        .command(
            Command::new("next")
                .about("Focus the next terminal session that needs attention.")
                .usage(format!("{PLUGIN_ID} next"))
                .detail("Sends the request to the resident daemon without starting a new one.")
                .output("No stdout; daemon availability is intentionally best-effort.")
                .exit_behavior("Exits zero after attempting delivery.")
                .run_result(move |_| {
                    next_send("next");
                    Ok(CommandResult::success(""))
                }),
        )
        .command(
            Command::new("focus")
                .about("Focus the terminal of one tracked session.")
                .usage(format!("{PLUGIN_ID} focus <backend>:<session>"))
                .detail("A click on a CLI Sessions notification runs this for its session.")
                .output("No stdout on success.")
                .exit_behavior(
                    "Exits non-zero if the session id is invalid or the daemon does not answer.",
                )
                .run_plain_text(|context| {
                    let session = parse_session(context.args())?;
                    ask_daemon(crate::ui::notify::focus_request(&session))?;
                    Ok(PlainTextOutput::empty())
                }),
        )
        .command(
            Command::new("reopen")
                .about("Reopen the conversation of a finished parked session.")
                .usage(format!("{PLUGIN_ID} reopen <park-id>"))
                .detail(
                    "A click on a finished parked session's notification runs this for its park.",
                )
                .output("No stdout on success.")
                .exit_behavior(
                    "Exits non-zero without exactly one park id or if the daemon does not answer.",
                )
                .run_plain_text(|context| {
                    let [park] = context.args() else {
                        anyhow::bail!("expected one park id like park-1791472381-2374635");
                    };
                    ask_daemon(crate::ui::notify::reopen_request(park))?;
                    Ok(PlainTextOutput::empty())
                }),
        )
        .command(
            Command::new(crate::park::PARK)
                .about("Close this harness and resume it when a long command exits.")
                .usage(format!(
                    "{PLUGIN_ID} park [--model MODEL] [--effort LEVEL] [--title TITLE] [--session SESSION] -- <command> [args...]"
                ))
                .detail("Parks the calling harness session on a long wait such as a pull request watcher.")
                .detail("A detached CLI Sessions process runs the command, closes the calling terminal once its turn ends unless its harness reports it must stay open, resumes the conversation in a new tab when the command exits, and closes that tab once its turn ends.")
                .detail("A fork launched with `qol sessions fork --park` and a brief is watched from launch the same way when its tool can resume conversations: its tab closes once its first turn ends unless the user writes in it or it parks, and its final message is shown in a notification that reopens it.")
                .detail("Everything after `--` is the command, passed through verbatim.")
                .output("Park JSON on stdout; diagnostics on stderr.")
                .exit_behavior("Exits non-zero when the calling session cannot be resolved or resumed, or the runner cannot start.")
                .run_result(|context| Ok(park(context.args()))),
        )
        .command(
            Command::new(crate::fork_watch::FORK_WATCH)
                .about("Run a switchboard fork's pull request watcher so closing the switchboard stops none.")
                .usage(format!(
                    "{PLUGIN_ID} {} --agent AGENT_ID --conversation SESSION_ID [--title NAME] -- <command> [args...] | --deliver | --claim WATCH_ID | --pulls",
                    crate::fork_watch::FORK_WATCH
                ))
                .detail("The switchboard plugin rewrites a fork's background `node <qol-workflow>/bin/pr-watch.cjs <pr-url> --pretty` call into this. The command must be node, a pr-watch.cjs that resolves to <config>/plugins/cache/qol-skills/qol-workflow/<version>/bin/pr-watch.cjs or <config>/plugins/marketplaces/qol-skills/plugins/qol-workflow/bin/pr-watch.cjs, where <config> is a Claude config folder (CLAUDE_CONFIG_DIR, ~/.claude or one qol knows) and every folder from it down to the script is owned by the folder's owner and not writable by others, a GitHub pull request URL, then only --pretty or --until-ready; anything else is refused, and a recorded watch whose command is not is marked failed instead of run. The runner starts the resolved script with the node found on the recorded PATH, keeping only absolute PATH folders owned by you or the system and not writable by others, and without NODE_* or dynamic loader variables.")
                .detail("It records the watch, starts a detached runner for the command unless one already runs for that fork and command, waits for it, and prints the command's output and exits with its exit code, as the bare command would.")
                .detail("When that wait stops, as when the switchboard closes, the runner keeps watching. The switchboard plugin sends the result to the fork when it opens, and while it is closed the CLI Sessions daemon shows a notification that opens it.")
                .detail("--deliver prints every result nothing waits for or has claimed as JSON with the pull request ledger: each fork's pull request, its merge commit or null while it is open, and whether a watcher still runs for it. It claims nothing. A result's message carries the exit code, the path of the command's whole log and the end of its output in a fence the output cannot close, with terminal control codes removed.")
                .detail("--claim WATCH_ID claims one of those results, so only the caller that claimed it sends it to the fork.")
                .detail("--pulls lists each fork's pull request as merged with its merge commit, open with CLI Sessions watching it, or open with no watcher, and claims nothing.")
                .output("The command's output, the delivery JSON or the pull request lines on stdout; diagnostics on stderr.")
                .exit_behavior("Exits with the watched command's exit code, 70 when CLI Sessions lost its runner, 1 from --claim when the result is not there to claim, and non-zero when the watch cannot be recorded or started.")
                .run_result(|context| Ok(fork_watch(context.args()))),
        )
        .command(
            Command::new("parked")
                .about("List parked sessions and what became of them.")
                .usage(format!("{PLUGIN_ID} parked"))
                .detail("One row per park: id, state, tool, cwd, the command it waits on, and the session it resumed in. A fork watched from launch has no command.")
                .output("Park rows on stdout; diagnostics on stderr.")
                .exit_behavior("Exits non-zero when the parked directory cannot be read.")
                .run_plain_text(|context| {
                    reject_args(context.args())?;
                    let rows = crate::park::list()?;
                    if rows.is_empty() {
                        return Ok(PlainTextOutput::text("no parked sessions recorded"));
                    }
                    Ok(PlainTextOutput::text(rows.join("\n")))
                }),
        )
        .command(
            Command::new("unpark")
                .about("Stop a parked wait and resume the conversation now, or reopen a finished one.")
                .usage(format!("{PLUGIN_ID} unpark <park-id>"))
                .detail("Refuses a park that is no longer waiting or whose terminal is still open.")
                .output("A confirmation line on stdout; diagnostics on stderr.")
                .exit_behavior("Exits non-zero when the id is unknown, no longer waiting, still open, or the resume fails.")
                .run_plain_text(|context| {
                    let [park] = context.args() else {
                        anyhow::bail!("expected one park id like park-1791472381-2374635");
                    };
                    Ok(PlainTextOutput::text(crate::park::unpark(park)?))
                }),
        )
        .command(
            Command::new(crate::park::WAKE)
                .about("Wake a session so it reads the messages waiting for it.")
                .usage(format!("{PLUGIN_ID} {} <spawn-key>", crate::park::WAKE))
                .detail("With a live terminal carrying the spawn key, types its knock, or a note to read session_inbox when no knock waits, into that terminal and submits it, even while it is parked on a watcher. A session mid-turn or holding a draft is left alone.")
                .detail("With no live terminal, resumes the newest park recorded for the spawn key in a new tab with the same note as its first prompt. A park still waiting on its command keeps waiting, and its result is submitted into the reopened tab.")
                .detail("The daemon reopens a closed park on its own when a message or board knock targets a key with no live terminal. The switchboard is never woken.")
                .detail("The user runs it as `qols wake <spawn-key>`, or with w on a selected row of the CLI Sessions panel.")
                .output("A confirmation line on stdout; diagnostics on stderr.")
                .exit_behavior("Exits non-zero when the session is mid-turn or holds a draft, the daemon is knocking it at that moment, the note was typed but left unsent, the key has neither a live terminal nor a closed park, more than one terminal carries it, or the resume fails.")
                .run_plain_text(|context| {
                    let [key] = context.args() else {
                        anyhow::bail!("expected one spawn key like audio-input");
                    };
                    Ok(PlainTextOutput::text(crate::park::wake(key)?))
                }),
        )
        .command(
            Command::new("parking")
                .about("Turn parking on or off for a conversation.")
                .usage(crate::parking::USAGE)
                .detail("With parking off, a park keeps the terminal open and submits the result into it. With parking on, a park closes the terminal once the turn ends and resumes the conversation in a new tab when the command exits.")
                .detail("A conversation starts with parking off unless it was launched with QOL_SESSIONS_PARK=1 (qol sessions fork --park). The choice follows the conversation id, so it survives a resume. With no argument it toggles; --id defaults to the calling terminal's conversation.")
                .output("`parking on` or `parking off` on stdout; diagnostics on stderr.")
                .exit_behavior("Exits non-zero when the conversation cannot be resolved or the choice cannot be written.")
                .run_plain_text(|context| Ok(PlainTextOutput::text(crate::parking::run(context.args())?))),
        )
        .command(
            Command::new(SWITCHBOARD)
                .about("Open the switchboard, the one chat that starts, continues, lists, closes and messages your sessions.")
                .usage(format!("{PLUGIN_ID} {SWITCHBOARD} [{HERE}] [--harness auto|claude|pi] [--model MODEL] [--effort LEVEL]"))
                .detail("Focuses the live switchboard, or opens one in a new kitty window; with no kitty running it starts kitty for it.")
                .detail("New work, a new or empty session, and a closed conversation you bring back run as forks inside the one switchboard chat instead of a terminal each; a closed conversation's fork shows its conversation history and carries it on. Open a fork by its number on the fork board, or select it in the agent list/switcher, to talk to it. A terminal opens only for another tool, a conversation with no transcript, or when you ask for one.")
                .detail("Each open starts a new, empty switchboard conversation. The fork board keeps the forks of earlier conversations, and each unfinished one gets brought back automatically according to the active harness (Claude Code or Pi).")
                .detail(format!("{HERE} makes the calling kitty window the switchboard when none is live; when one is, it starts nothing and exits {}, so a wrapper starts its usual chat.", qol_sessions_engine::switchboard::HERE_TAKEN_EXIT))
                .detail(format!("The harness, model and effort come from the Switchboard settings (defaulting to auto / {} at {} effort unless changed).", qol_sessions_engine::switchboard::DEFAULT_MODEL, qol_sessions_engine::switchboard::DEFAULT_EFFORT))
                .output(format!("One line saying what was focused, opened or started on stdout; with {HERE} this process becomes the selected harness."))
                .exit_behavior(format!("With {HERE}, exits {} when a switchboard is already live. Exits non-zero when the switchboard cannot be focused, opened or started.", qol_sessions_engine::switchboard::HERE_TAKEN_EXIT))
                .run_plain_text(|context| {
                    let profile = switchboard_profile_from_args(context.args())?;
                    let opened = qol_sessions_engine::switchboard::open(&profile)?;
                    Ok(PlainTextOutput::text(opened.summary()))
                }),
        )
        .command(
            Command::new(SESSIONS)
                .about("Spawn, fork, bridge, message and list terminal sessions with the qol sessions engine.")
                .usage(format!("{PLUGIN_ID} {SESSIONS} <command> [args]"))
                .detail(format!("Runs the same commands as `qol sessions`. `{PLUGIN_ID} {SESSIONS} help` lists them."))
                .output("The sessions command's own output.")
                .exit_behavior("Exits non-zero when the sessions command fails.")
                .run_result(|context| Ok(sessions(&engine_args(SESSIONS, context.args()).unwrap_or_default()))),
        )
        .command(
            Command::new(MCP)
                .about("Serve the sessions tools to an agent over the Model Context Protocol on stdio.")
                .usage(format!("{PLUGIN_ID} {MCP} [--profile default|switchboard]"))
                .detail(format!("Point an agent's MCP server config at this command. `{PLUGIN_ID} {MCP} help` lists the tools and profiles."))
                .output("JSON-RPC messages on stdout, one per line.")
                .exit_behavior("Exits when stdin closes; non-zero when the server cannot start.")
                .run_result(|context| Ok(sessions(&engine_args(MCP, context.args()).unwrap_or_default()))),
        )
        .command(
            Command::new("snapshot")
                .about("Ask the resident daemon to snapshot all observed sessions.")
                .usage(format!("{PLUGIN_ID} snapshot"))
                .detail("The daemon owns terminal reads and snapshot persistence.")
                .output("No stdout; snapshot diagnostics are emitted by the daemon.")
                .exit_behavior("Exits zero after attempting delivery.")
                .run_result(move |_| {
                    snapshot_send("snapshot");
                    Ok(CommandResult::success(""))
                }),
        )
        .command(
            Command::new("settings")
                .about("Open the CLI Sessions settings in the qol settings surface.")
                .usage(format!("{PLUGIN_ID} settings"))
                .detail("Opens the unified qol settings surface.")
                .output("No stdout on success.")
                .exit_behavior("Exits non-zero if the settings surface cannot be opened.")
                .run_plain_text(|context| {
                    reject_args(context.args())?;
                    show_settings()?;
                    Ok(PlainTextOutput::empty())
                }),
        )
        .doctor_checks(doctor_checks)
}

fn show_settings() -> anyhow::Result<()> {
    qol_apps::desktop_integration::open_plugin_settings_via_tray(PLUGIN_ID)
        .context("failed to open CLI Sessions settings URL")
}

fn run_daemon(show_on_start: bool) -> CommandResult {
    match crate::daemon::run(show_on_start) {
        Ok(()) => CommandResult::success(""),
        Err(error) => CommandResult::runtime_error(format!("{PLUGIN_ID}: {error:#}")),
    }
}

fn reject_args(args: &[String]) -> anyhow::Result<()> {
    if args.is_empty() {
        return Ok(());
    }
    anyhow::bail!("unexpected arguments: {}", args.join(" "))
}

fn parse_session(args: &[String]) -> anyhow::Result<SessionId> {
    let [session] = args else {
        anyhow::bail!("expected one session id like kitty:42");
    };
    let (backend, native) = session
        .split_once(':')
        .context("a session id is <backend>:<session>, like kitty:42")?;
    Ok(SessionId::new(BackendId::new(backend)?, native)?)
}

fn ask_daemon(request: DaemonRequest) -> anyhow::Result<()> {
    let action = request.action.clone();
    let response = qol_plugin_daemon::daemon::send_request(
        &CONFIG,
        &request.action,
        request.input,
        Duration::from_secs(2),
    )
    .context("the CLI Sessions daemon is not running")?;
    match response {
        DaemonResponse::Handled { .. } => Ok(()),
        DaemonResponse::Error { message } => anyhow::bail!("{message}"),
        other => anyhow::bail!("the daemon did not handle {action}: {other:?}"),
    }
}

fn send_action(action: &str) -> bool {
    qol_plugin_daemon::daemon::send_action(&CONFIG, action, false)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use qol_headless::{DoctorCheckResult, DoctorReport, EXIT_SUCCESS, EXIT_USAGE};
    use qol_plugin_api::manifest::PluginManifest;

    use super::*;

    #[derive(Default)]
    struct OperationCalls {
        run: Mutex<Vec<bool>>,
        actions: Mutex<Vec<String>>,
        daemon_available: bool,
    }

    fn sentinel_app(calls: Arc<OperationCalls>) -> HeadlessApp {
        let run_calls = Arc::clone(&calls);
        let send_calls = Arc::clone(&calls);
        app_with_handlers(
            move |show_on_start| {
                run_calls.run.lock().unwrap().push(show_on_start);
                CommandResult::success("")
            },
            move |action| {
                send_calls.actions.lock().unwrap().push(action.to_string());
                send_calls.daemon_available
            },
            sentinel_doctor_checks(),
        )
    }

    fn sentinel_doctor_checks() -> Vec<DoctorCheck> {
        crate::doctor::check_ids()
            .iter()
            .map(|id| {
                let id = *id;
                DoctorCheck::new(id, format!("Sentinel {id} check."), move || {
                    Ok(DoctorCheckResult::ok(id, format!("{id} is healthy")))
                })
            })
            .collect()
    }

    #[test]
    fn daemon_aliases_preserve_hidden_startup() {
        for args in [
            Vec::<String>::new(),
            vec!["run".to_string()],
            vec!["daemon".to_string()],
        ] {
            let calls = Arc::new(OperationCalls::default());
            let execution = sentinel_app(Arc::clone(&calls)).execute(args);

            assert_eq!(execution.exit_code, EXIT_SUCCESS);
            assert_eq!(calls.run.lock().unwrap().as_slice(), [false]);
            assert!(calls.actions.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn open_signals_the_daemon_or_starts_visible_fallback() {
        let available = Arc::new(OperationCalls {
            daemon_available: true,
            ..OperationCalls::default()
        });
        let execution = sentinel_app(Arc::clone(&available)).execute(["open".to_string()]);

        assert_eq!(execution.exit_code, EXIT_SUCCESS);
        assert_eq!(available.actions.lock().unwrap().as_slice(), ["open"]);
        assert!(available.run.lock().unwrap().is_empty());

        let missing = Arc::new(OperationCalls::default());
        let execution = sentinel_app(Arc::clone(&missing)).execute(["open".to_string()]);

        assert_eq!(execution.exit_code, EXIT_SUCCESS);
        assert_eq!(missing.actions.lock().unwrap().as_slice(), ["open"]);
        assert_eq!(missing.run.lock().unwrap().as_slice(), [true]);
    }

    #[test]
    fn one_shot_actions_preserve_best_effort_delivery() {
        let calls = Arc::new(OperationCalls::default());
        let app = sentinel_app(Arc::clone(&calls));

        assert_eq!(app.execute(["next".to_string()]).exit_code, EXIT_SUCCESS);
        assert_eq!(
            app.execute(["snapshot".to_string()]).exit_code,
            EXIT_SUCCESS
        );
        assert_eq!(
            calls.actions.lock().unwrap().as_slice(),
            ["next", "snapshot"]
        );
        assert!(calls.run.lock().unwrap().is_empty());
    }

    #[test]
    fn focus_rejects_malformed_session_ids() {
        let cases: [&[&str]; 4] = [&[], &["kitty"], &["kitty:"], &["kitty:1", "kitty:2"]];
        for args in cases {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            assert!(super::parse_session(&args).is_err(), "{args:?}");
        }
        let parsed = super::parse_session(&["kitty:42".to_string()]).unwrap();
        assert_eq!(parsed.to_string(), "kitty:42");
    }

    #[test]
    fn manifest_actions_have_contextual_help() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");

        for action in manifest.executable_actions() {
            let args = manifest
                .catalog_runtime_args(&action.id)
                .expect("executable action must have runtime args");
            let command = args.first().expect("runtime args must name a command");
            let execution = app_with_handlers(
                |_| CommandResult::success(""),
                |_| true,
                sentinel_doctor_checks(),
            )
            .execute(["help".to_string(), command.clone()]);

            assert_eq!(
                execution.exit_code, EXIT_SUCCESS,
                "action={} stderr={}",
                action.id, execution.stderr
            );
        }
    }

    #[test]
    fn sessions_and_mcp_pass_straight_through_to_the_engine() {
        let rest = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(
            engine_args("sessions", &rest(&["watch", "--owner", "k"])),
            Some(vec![
                OsString::from("watch"),
                OsString::from("--owner"),
                OsString::from("k")
            ])
        );
        assert_eq!(
            engine_args("mcp", &rest(&["--profile", "switchboard"])),
            Some(vec![
                OsString::from("mcp"),
                OsString::from("--profile"),
                OsString::from("switchboard")
            ])
        );
        assert_eq!(engine_args("sessions", &[]), Some(Vec::new()));
        for command in ["switchboard", "open", "park", "help"] {
            assert_eq!(engine_args(command, &rest(&["mcp"])), None, "{command}");
        }
    }

    #[test]
    fn help_before_sessions_or_mcp_prints_the_engine_help() {
        let rest = |args: &[&str]| args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(
            engine_help("help", &rest(&["sessions"])),
            Some(vec![OsString::from("help")])
        );
        assert_eq!(
            engine_help("help", &rest(&["mcp"])),
            Some(vec![OsString::from("mcp"), OsString::from("help")])
        );
        assert_eq!(engine_help("help", &rest(&["switchboard"])), None);
        assert_eq!(engine_help("sessions", &rest(&["help"])), None);
    }

    #[test]
    fn contextual_help_is_equivalent_in_both_positions() {
        for command in ["run", "open", "next", "snapshot", "switchboard", "doctor"] {
            let first = sentinel_app(Arc::new(OperationCalls::default()))
                .execute(["help".to_string(), command.to_string()]);
            let final_token = sentinel_app(Arc::new(OperationCalls::default()))
                .execute([command.to_string(), "help".to_string()]);

            assert_eq!(first.exit_code, EXIT_SUCCESS, "command={command}");
            assert_eq!(first.stdout, final_token.stdout, "command={command}");
            assert!(first.stdout.contains("Output:"), "command={command}");
            assert!(first.stdout.contains("Exit:"), "command={command}");
        }
    }

    #[test]
    fn doctor_json_matches_the_shared_contract_in_both_flag_positions() {
        let before = sentinel_app(Arc::new(OperationCalls::default()))
            .execute(["--json".to_string(), "doctor".to_string()]);
        let after = sentinel_app(Arc::new(OperationCalls::default()))
            .execute(["doctor".to_string(), "--json".to_string()]);

        assert_eq!(before.exit_code, EXIT_SUCCESS);
        assert_eq!(before.stdout, after.stdout);
        let report: DoctorReport =
            serde_json::from_str(&before.stdout).expect("doctor output must be valid JSON");
        assert_eq!(report.plugin_id, PLUGIN_ID);
        assert_eq!(
            report
                .checks
                .iter()
                .map(|check| check.id.as_str())
                .collect::<Vec<_>>(),
            crate::doctor::check_ids()
        );
    }

    #[test]
    fn doctor_and_help_never_reach_operational_handlers() {
        let cases = [
            vec!["help"],
            vec!["--help"],
            vec!["help", "run"],
            vec!["open", "help"],
            vec!["help", "next"],
            vec!["snapshot", "help"],
            vec!["doctor"],
            vec!["--json", "doctor"],
            vec!["doctor", "--json"],
            vec!["help", "doctor"],
            vec!["doctor", "help"],
        ];

        for args in cases {
            let calls = Arc::new(OperationCalls::default());
            let execution =
                sentinel_app(Arc::clone(&calls)).execute(args.iter().map(|arg| (*arg).to_string()));

            assert_eq!(execution.exit_code, EXIT_SUCCESS, "args={args:?}");
            assert!(calls.run.lock().unwrap().is_empty(), "args={args:?}");
            assert!(calls.actions.lock().unwrap().is_empty(), "args={args:?}");
        }
    }

    #[test]
    fn unsupported_json_cannot_start_or_signal_the_daemon() {
        for args in [
            vec!["--json"],
            vec!["--json", "run"],
            vec!["run", "--json"],
            vec!["--json", "open"],
        ] {
            let calls = Arc::new(OperationCalls::default());
            let execution =
                sentinel_app(Arc::clone(&calls)).execute(args.iter().map(|arg| (*arg).to_string()));

            assert_eq!(execution.exit_code, EXIT_USAGE, "args={args:?}");
            assert!(
                execution.stderr.contains("does not support --json"),
                "args={args:?}"
            );
            assert!(calls.run.lock().unwrap().is_empty(), "args={args:?}");
            assert!(calls.actions.lock().unwrap().is_empty(), "args={args:?}");
        }
    }
}
