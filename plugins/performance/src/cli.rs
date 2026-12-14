use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use qol_headless::{
    Command, DoctorCheck, DoctorCheckResult, Execution, HeadlessApp, OutputSink, PlainTextOutput,
    EXIT_RUNTIME_ERROR, EXIT_SUCCESS, EXIT_USAGE,
};
use qol_platform::Os;
use serde_json::json;

use crate::apps::{self, AppRow};
use crate::capture_path::{
    self, Cursor, Frames, Pick, PickTrace, Provider, Refusal, Report, Session, Share, Source,
    SourceTypes,
};
use crate::host_change::{self, ChangeState};
use crate::start::{self, StartRequest};
use crate::{PLUGIN_ID, VERSION};

const PASSTHROUGH: &str = "--";
const VERIFIED_FRONTENDS: [&str; 1] = ["1.20.0"];
const PLATFORM_CHECK: &str = "platform_supported";
const SESSION_CHECK: &str = "session_type";
const FRONTEND_CHECK: &str = "portal_frontend";
const BACKEND_CHECK: &str = "other_screencast_backend";
const LEFTOVER_CHECK: &str = "proof_of_concept_files";
const REPORT_CHECK: &str = "capture_path";
const REFUSAL_CHECK: &str = "claim_refusal";
const LAUNCHER_CHECK: &str = "system_launchers";
const REAL_FLAG: &str = "--real";
const TRACE_FLAG: &str = "--trace";
const START_USAGE: &str = "start takes <command> [--real <path>] -- <args>";

pub fn exit_code(args: Vec<OsString>) -> ExitCode {
    if let Some(request) = passthrough_start(&args) {
        return start_now(&request).emit();
    }
    match utf8_args(args) {
        Ok(args) => app().run(args),
        Err(problem) => Execution::usage(problem).emit(),
    }
}

fn utf8_args(args: Vec<OsString>) -> Result<Vec<String>, String> {
    args.into_iter()
        .map(|arg| {
            arg.into_string().map_err(|arg| {
                format!(
                    "`{}` is not valid UTF-8; only start passes such arguments on",
                    arg.to_string_lossy()
                )
            })
        })
        .collect()
}

fn app() -> HeadlessApp {
    HeadlessApp::new(PLUGIN_ID, PLUGIN_ID)
        .about("Share the screen from frames that stay on the graphics card.")
        .command(capture_command())
        .command(pick_command())
        .command(settings_command())
        .command(start_command())
        .command(version_command())
        .doctor_checks(doctor_checks())
}

fn capture_command() -> Command {
    Command::new("capture")
        .about("Stream one monitor or one window over PipeWire for a portal share.")
        .usage(format!(
            "{PLUGIN_ID} capture (--monitor <connector> | --window <xid>) \
             --cursor <hidden|embedded> [--trace <request>:<started_ms>]"
        ))
        .detail(
            "The daemon's ScreenCast portal starts it once per share. --monitor names the \
             connector, such as DP-1. --window names an X window by its id, in decimal, and \
             streams that window's own contents, so windows in front of it never show. Give \
             exactly one of the two. --cursor hidden leaves the pointer out of the frames, \
             embedded draws it in, and for a window only while the pointer is over it. It \
             streams until stdin closes or it gets SIGTERM.",
        )
        .detail(
            "--trace <request>:<started_ms> is passed by the daemon so the share's timing lines \
             in the log carry the same request number; <started_ms> is the Unix time in \
             milliseconds when the portal start call arrived. Without it the capture logs no \
             timing lines. It is not meant to be typed.",
        )
        .detail(
            "Frames are copied on the graphics card from the monitor or window into X pixmaps and \
             handed to PipeWire as DMA-BUF, at the rate the consumer negotiates and at most 60 a \
             second. A window keeps the size it had when the share started: when it grows the \
             extra is cut off, and when it shrinks the rest is black.",
        )
        .output("Prints one line `node <id>` once the PipeWire node exists.")
        .exit_behavior(
            "Exits 0 on a clean stop and when the shared window is closed or hidden, 64 on a \
             wrong flag, and 1 with one line on stderr on a fault.",
        )
        .run_streaming(|context, sink| Ok(run_capture(context.args(), sink)))
}

fn pick_command() -> Command {
    Command::new("pick")
        .about("Show the share picker and print the monitor or window chosen.")
        .usage(format!(
            "{PLUGIN_ID} pick [--types <1|2|3>] [--preselect <connector>] \
             [--trace <request>:<started_ms>]"
        ))
        .detail(
            "The daemon starts it when an app asks to share the screen or a window. It shows \
             the choices on the active monitor; the arrow keys move, Enter shares the \
             highlighted one and Escape cancels. --types says what to offer: 1 the connected \
             monitors, 2 the open windows, 3 both in two groups; without it the monitors are \
             offered. --preselect marks the monitor the picker offers first, else the primary \
             monitor is offered.",
        )
        .detail(
            "--trace <request>:<started_ms> is passed by the daemon so the share's timing lines \
             in the log carry the same request number; <started_ms> is the Unix time in \
             milliseconds when the portal start call arrived. Without it the picker logs no \
             timing lines. It is not meant to be typed.",
        )
        .output(
            "Prints `monitor:<connector>` or `window:<xid>` for the choice, or nothing when the \
             picker is cancelled.",
        )
        .exit_behavior(
            "Exits 0 when a monitor or window is chosen and when the picker is cancelled, 64 on \
             a wrong flag, and 1 when the picker cannot open.",
        )
        .run_result(|context| run_pick(context.args()))
}

fn start_command() -> Command {
    Command::new("start")
        .about("Start an app, on the GPU capture path while the daemon holds it.")
        .usage(format!(
            "{PLUGIN_ID} start <command> [--real <path>] -- <args>"
        ))
        .detail(
            "The launcher in ~/.local/bin runs the real <command> found later on PATH with \
             <args> unchanged. It adds the capture environment only when the app's switch is on \
             and the daemon holds the GPU capture path.",
        )
        .detail(
            "--real <path> names the program to run in place of the PATH search. The system \
             launcher qol writes for an app passes it, because the real launcher is renamed off \
             PATH. The path must be absolute.",
        )
        .detail(
            "A start on the path sets QOL_PERFORMANCE_PATHS to the path ids of the app, \
             comma-separated. A record in the session runtime folder lets qol recognize the \
             same process even if the app clears its environment.",
        )
        .detail(
            "Everything after -- reaches the app as given, byte for byte, help and --json \
             included.",
        )
        .detail(
            "The daemon counts as alive while it holds its lock in $XDG_RUNTIME_DIR, so a shim \
             left behind by a crash starts the app unchanged. A file found on PATH that is a qol \
             start shim is never started.",
        )
        .output("Prints nothing: the app replaces this process.")
        .exit_behavior(
            "Never returns once the app starts. Exits 64 on a wrong call and 1 when no real \
             <command> is on PATH or it cannot start.",
        )
        .run_result(|context| Ok(start_with(context.args())))
}

fn settings_command() -> Command {
    Command::new("settings")
        .about("Open the Performance settings in the qol settings surface.")
        .usage(format!("{PLUGIN_ID} settings"))
        .detail(
            "The settings page lists the apps qol has seen run that can start faster, each with a \
             switch that turns the faster path on or off after asking, and holds the switch that \
             lets qol offer the faster path when an app starts without it.",
        )
        .detail(
            "The daemon action apps lists detected apps and their switch states. The turn_on \
             action installs the GPU capture launcher and turn_off restores the usual launcher. \
             Both changes ask for your password and restart a running app if needed, ending \
             any active call. The open_settings action opens this page.",
        )
        .output("No stdout on success.")
        .exit_behavior("Exits non-zero if the settings surface cannot be opened.")
        .run_plain_text(|context| {
            reject_args(context.args())?;
            qol_apps::desktop_integration::open_plugin_settings_via_tray(PLUGIN_ID)?;
            Ok(PlainTextOutput::empty())
        })
}

fn reject_args(args: &[String]) -> Result<()> {
    if args.is_empty() {
        return Ok(());
    }
    anyhow::bail!("unexpected arguments: {}", args.join(" "))
}

fn version_command() -> Command {
    Command::new("version")
        .about("Print the version of qol-performance.")
        .usage(format!("{PLUGIN_ID} version"))
        .output("Prints `qol-performance <version>`.")
        .exit_behavior("Always exits 0.")
        .run_plain_text(|_| Ok(PlainTextOutput::text(version_line())))
}

fn version_line() -> String {
    format!("{PLUGIN_ID} {VERSION}")
}

fn run_capture(args: &[String], sink: &mut dyn OutputSink) -> u8 {
    let parsed = split_trace(args).and_then(|(rest, trace)| Ok((parse_share(&rest)?, trace)));
    let (share, trace) = match parsed {
        Ok(parsed) => parsed,
        Err(problem) => {
            sink.stderr(&format!("{problem}\n"));
            return EXIT_USAGE;
        }
    };
    let streamed = capture_path::stream(&share, trace, &mut |node| sink.stdout(&node_line(node)));
    match streamed {
        Ok(()) => EXIT_SUCCESS,
        Err(error) => {
            sink.stderr(&fault_line(&error.to_string()));
            EXIT_RUNTIME_ERROR
        }
    }
}

fn node_line(node: u32) -> String {
    format!("node {node}\n")
}

fn fault_line(fault: &str) -> String {
    let words: Vec<&str> = fault.split_whitespace().collect();
    format!("{PLUGIN_ID} capture: {}\n", words.join(" "))
}

fn parse_share(args: &[String]) -> Result<Share, String> {
    let mut monitor = None;
    let mut window = None;
    let mut cursor = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if !matches!(flag.as_str(), "--monitor" | "--window" | "--cursor") {
            return Err(format!("unknown argument `{flag}`"));
        }
        let value = flag_value(flag, rest.next())?;
        match flag.as_str() {
            "--monitor" if monitor.is_none() => monitor = Some(value.to_string()),
            "--window" if window.is_none() => window = Some(parse_window(value)?),
            "--cursor" if cursor.is_none() => cursor = Some(parse_cursor(value)?),
            _ => return Err(format!("{flag} is given twice")),
        }
    }
    let source = match (monitor, window) {
        (Some(_), Some(_)) => return Err("--monitor and --window cannot both be given".into()),
        (Some(connector), None) => Source::Monitor(connector),
        (None, Some(xid)) => Source::Window(xid),
        (None, None) => return Err("--monitor <connector> or --window <xid> is required".into()),
    };
    Ok(Share {
        source,
        cursor: cursor.ok_or("--cursor <hidden|embedded> is required")?,
    })
}

fn parse_window(value: &str) -> Result<u32, String> {
    value
        .parse()
        .map_err(|_| format!("--window takes a window id number, not `{value}`"))
}

fn parse_cursor(value: &str) -> Result<Cursor, String> {
    match value {
        "hidden" => Ok(Cursor::Hidden),
        "embedded" => Ok(Cursor::Embedded),
        other => Err(format!("--cursor takes hidden or embedded, not `{other}`")),
    }
}

fn flag_value<'a>(flag: &str, value: Option<&'a String>) -> Result<&'a str, String> {
    match value {
        Some(value) if !value.is_empty() && !value.starts_with("--") => Ok(value),
        _ => Err(format!("{flag} needs a value")),
    }
}

fn run_pick(args: &[String]) -> Result<Execution> {
    let parsed = split_trace(args).and_then(|(rest, trace)| Ok((parse_pick(&rest)?, trace)));
    let (request, trace) = match parsed {
        Ok(parsed) => parsed,
        Err(problem) => return Ok(Execution::usage(problem)),
    };
    Ok(
        match crate::ui::picker::pick(request.types, request.preselect.as_deref(), trace)? {
            Pick::Chosen(source) => Execution::success(format!("{}\n", source.line())),
            Pick::Cancelled => Execution::success(""),
        },
    )
}

fn split_trace(args: &[String]) -> Result<(Vec<String>, Option<PickTrace>), String> {
    let mut rest = Vec::with_capacity(args.len());
    let mut trace = None;
    let mut remaining = args.iter();
    while let Some(arg) = remaining.next() {
        if arg != TRACE_FLAG {
            rest.push(arg.clone());
            continue;
        }
        let value = flag_value(arg, remaining.next())?;
        let parsed = PickTrace::parse(value).ok_or_else(|| {
            format!("{TRACE_FLAG} takes <request>:<started_ms> as numbers, not `{value}`")
        })?;
        if trace.replace(parsed).is_some() {
            return Err(format!("{TRACE_FLAG} is given once"));
        }
    }
    Ok((rest, trace))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PickRequest {
    types: SourceTypes,
    preselect: Option<String>,
}

fn parse_pick(args: &[String]) -> Result<PickRequest, String> {
    let mut types = None;
    let mut preselect = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        if !matches!(flag.as_str(), "--types" | "--preselect") {
            return Err(format!("unknown argument `{flag}`"));
        }
        let value = flag_value(flag, rest.next())?;
        match flag.as_str() {
            "--types" if types.is_none() => types = Some(parse_types(value)?),
            "--preselect" if preselect.is_none() => preselect = Some(value.to_string()),
            _ => return Err(format!("{flag} is given once")),
        }
    }
    Ok(PickRequest {
        types: types.unwrap_or(SourceTypes::Monitors),
        preselect,
    })
}

fn parse_types(value: &str) -> Result<SourceTypes, String> {
    SourceTypes::from_flag(value).ok_or_else(|| format!("--types takes 1, 2 or 3, not `{value}`"))
}

fn passthrough_start(args: &[OsString]) -> Option<StartRequest> {
    match args {
        [first, rest @ ..] if first == "start" && has_separator(rest) => parse_start(rest).ok(),
        _ => None,
    }
}

fn has_separator(rest: &[OsString]) -> bool {
    match rest {
        [_, separator, ..] if separator == PASSTHROUGH => true,
        [_, flag, _, separator, ..] => flag == REAL_FLAG && separator == PASSTHROUGH,
        _ => false,
    }
}

fn start_with(args: &[String]) -> Execution {
    match parse_start(args) {
        Ok(request) => start_now(&request),
        Err(problem) => Execution::usage(problem),
    }
}

fn parse_start<A: AsRef<OsStr>>(args: &[A]) -> Result<StartRequest, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err("start needs the <command> to start".into());
    };
    let command = start_command_name(command.as_ref())?;
    let (real, rest) = split_real(rest)?;
    let app_args = match rest {
        [] => rest,
        [separator, app_args @ ..] if separator.as_ref() == PASSTHROUGH => app_args,
        _ => return Err(START_USAGE.into()),
    };
    Ok(StartRequest {
        command: command.to_string(),
        real,
        args: app_args
            .iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect(),
    })
}

fn split_real<A: AsRef<OsStr>>(rest: &[A]) -> Result<(Option<PathBuf>, &[A]), String> {
    match rest {
        [flag, value, tail @ ..] if flag.as_ref() == REAL_FLAG => {
            Ok((Some(real_program(value.as_ref())?), tail))
        }
        [flag] if flag.as_ref() == REAL_FLAG => Err(format!("{REAL_FLAG} needs a path")),
        _ => Ok((None, rest)),
    }
}

fn real_program(value: &OsStr) -> Result<PathBuf, String> {
    let path = Path::new(value);
    if value.is_empty() || value == PASSTHROUGH || !path.is_absolute() {
        return Err(format!(
            "{REAL_FLAG} takes an absolute path, not `{}`",
            value.to_string_lossy()
        ));
    }
    Ok(path.to_path_buf())
}

fn start_command_name(command: &OsStr) -> Result<&str, String> {
    match command.to_str() {
        Some(name) if !name.is_empty() && !name.starts_with('-') && !name.contains('/') => Ok(name),
        _ => Err(format!(
            "`{}` is not a command to start",
            command.to_string_lossy()
        )),
    }
}

fn start_now(request: &StartRequest) -> Execution {
    match start::run(request) {
        Ok(never) => match never {},
        Err(error) => Execution::runtime_error(format!("{PLUGIN_ID} start: {error}")),
    }
}

fn doctor_checks() -> Vec<DoctorCheck> {
    vec![
        DoctorCheck::new(
            PLATFORM_CHECK,
            "Verify that qol-performance runs on this operating system.",
            || Ok(support_result(capture_path::support())),
        ),
        DoctorCheck::new(
            SESSION_CHECK,
            "Read whether the session is X11, where qol can provide screen frames.",
            || Ok(session_result(capture_path::session())),
        ),
        DoctorCheck::new(
            FRONTEND_CHECK,
            "Read the xdg-desktop-portal version and whether it was verified.",
            || Ok(frontend_result(capture_path::frontend_version())),
        ),
        DoctorCheck::new(
            BACKEND_CHECK,
            "Look for another installed ScreenCast backend.",
            || Ok(backends_result(capture_path::other_backends())),
        ),
        DoctorCheck::new(
            LEFTOVER_CHECK,
            "Look for files the proof of concept left installed.",
            || Ok(leftovers_result(capture_path::leftovers())),
        ),
        DoctorCheck::new(
            REPORT_CHECK,
            "Report who provides screen frames and how they arrive.",
            || Ok(report_result(&capture_path::report())),
        ),
        DoctorCheck::new(
            REFUSAL_CHECK,
            "Say what keeps qol from claiming the GPU capture path, if anything.",
            || Ok(refusal_result(capture_path::refusal())),
        ),
        DoctorCheck::new(
            LAUNCHER_CHECK,
            "Look for a system launcher qol changed that was changed again, or one that cannot be \
             changed.",
            || Ok(launchers_result(&launcher_entries())),
        ),
    ]
}

struct LauncherEntry {
    app: AppRow,
    state: ChangeState,
    installed: bool,
}

fn launcher_entries() -> Vec<LauncherEntry> {
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    apps::remembered()
        .into_iter()
        .map(|app| LauncherEntry {
            state: host_change::state(&app),
            installed: launcher_installed(&app.command, &search_path),
            app,
        })
        .collect()
}

fn launcher_installed(command: &str, search_path: &OsStr) -> bool {
    if Path::new(command).is_absolute() {
        return Path::new(command).is_file();
    }
    on_search_path(command, search_path)
}

fn on_search_path(command: &str, search_path: &OsStr) -> bool {
    std::env::split_paths(search_path).any(|dir| dir.join(command).is_file())
}

fn launcher_word(state: &ChangeState) -> &'static str {
    match state {
        ChangeState::Off => "off",
        ChangeState::On => "on",
        ChangeState::Drifted(_) => "drifted",
        ChangeState::Unavailable(_) => "unavailable",
    }
}

fn launcher_problem(entry: &LauncherEntry) -> Option<String> {
    let name = &entry.app.name;
    match &entry.state {
        ChangeState::Drifted(why) => Some(format!("{name}: {why}")),
        ChangeState::Unavailable(why) if entry.installed => Some(format!(
            "{name}: the faster path cannot be turned on ({why})."
        )),
        ChangeState::Unavailable(_) | ChangeState::Off | ChangeState::On => None,
    }
}

fn launchers_result(entries: &[LauncherEntry]) -> DoctorCheckResult {
    let problems: Vec<String> = entries.iter().filter_map(launcher_problem).collect();
    let details = json!({
        "apps": entries
            .iter()
            .map(|entry| json!({
                "id": entry.app.id,
                "state": launcher_word(&entry.state),
                "installed": entry.installed,
            }))
            .collect::<Vec<_>>()
    });
    if problems.is_empty() {
        let on: Vec<&str> = entries
            .iter()
            .filter(|entry| matches!(entry.state, ChangeState::On))
            .map(|entry| entry.app.name.as_str())
            .collect();
        let message = if on.is_empty() {
            "No system launcher is changed by qol and none is in the way.".to_string()
        } else {
            format!(
                "The system launcher of {} is as qol left it.",
                on.join(", ")
            )
        };
        return DoctorCheckResult::ok(LAUNCHER_CHECK, message).with_details(details);
    }
    let result = DoctorCheckResult::warn(LAUNCHER_CHECK, problems.join(" ")).with_details(details);
    if entries
        .iter()
        .any(|entry| matches!(entry.state, ChangeState::Drifted(_)))
    {
        return result.with_fix("check the app in Performance → Screen sharing for details");
    }
    result
}

fn support_result(support: Result<&'static str, String>) -> DoctorCheckResult {
    match support {
        Ok(label) => DoctorCheckResult::ok(PLATFORM_CHECK, format!("{label} is supported.")),
        Err(reason) => DoctorCheckResult::fail(PLATFORM_CHECK, reason)
            .with_fix(format!("Run {PLUGIN_ID} on {}.", Os::Linux.label())),
    }
}

fn session_result(session: Session) -> DoctorCheckResult {
    match session {
        Session::X11 => DoctorCheckResult::ok(
            SESSION_CHECK,
            "The session is X11, where qol can provide screen frames.",
        ),
        Session::Wayland => DoctorCheckResult::warn(
            SESSION_CHECK,
            "The session is Wayland: the desktop provides screen frames, so qol only reports.",
        ),
        Session::Unknown => {
            DoctorCheckResult::warn(SESSION_CHECK, "The session type could not be read.")
        }
    }
}

fn frontend_result(version: Result<String, String>) -> DoctorCheckResult {
    match version {
        Ok(version) if VERIFIED_FRONTENDS.contains(&version.as_str()) => DoctorCheckResult::ok(
            FRONTEND_CHECK,
            format!("xdg-desktop-portal {version} is a verified version."),
        )
        .with_details(json!({ "version": version })),
        Ok(version) => DoctorCheckResult::warn(
            FRONTEND_CHECK,
            format!(
                "xdg-desktop-portal {version} is not verified; qol-performance was verified on {}.",
                VERIFIED_FRONTENDS.join(", ")
            ),
        )
        .with_details(json!({ "version": version })),
        Err(reason) => DoctorCheckResult::warn(FRONTEND_CHECK, reason),
    }
}

fn backends_result(backends: Result<Vec<String>, String>) -> DoctorCheckResult {
    match backends {
        Ok(backends) if backends.is_empty() => {
            DoctorCheckResult::ok(BACKEND_CHECK, "No other ScreenCast backend is installed.")
        }
        Ok(backends) => DoctorCheckResult::warn(
            BACKEND_CHECK,
            format!(
                "Another ScreenCast backend is installed ({}), so the stock install provides \
                 screen sharing and qol leaves the path off.",
                backends.join(", ")
            ),
        )
        .with_details(json!({ "backends": backends })),
        Err(reason) => DoctorCheckResult::warn(BACKEND_CHECK, reason),
    }
}

fn leftovers_result(leftovers: Result<Vec<PathBuf>, String>) -> DoctorCheckResult {
    match leftovers {
        Ok(files) if files.is_empty() => DoctorCheckResult::ok(
            LEFTOVER_CHECK,
            "No file of the proof of concept is installed.",
        ),
        Ok(files) => {
            let files: Vec<String> = files
                .iter()
                .map(|file| file.display().to_string())
                .collect();
            DoctorCheckResult::warn(
                LEFTOVER_CHECK,
                format!(
                    "The proof of concept is still installed: {}.",
                    files.join(", ")
                ),
            )
            .with_fix("Run scripts/uninstall.sh of the proof of concept.")
            .with_details(json!({ "files": files }))
        }
        Err(reason) => DoctorCheckResult::warn(LEFTOVER_CHECK, reason),
    }
}

fn report_result(report: &Report) -> DoctorCheckResult {
    let message = format!(
        "{}; {}.",
        provider_words(report.provider),
        frames_words(&report.frames)
    );
    let result = match report.frames {
        Frames::Unknown(_) => DoctorCheckResult::warn(REPORT_CHECK, message),
        Frames::OnCard | Frames::Memory | Frames::UnknownUntilStream => {
            DoctorCheckResult::ok(REPORT_CHECK, message)
        }
    };
    match serde_json::to_value(report) {
        Ok(details) => result.with_details(details),
        Err(_) => result,
    }
}

fn refusal_result(refusal: Option<Refusal>) -> DoctorCheckResult {
    match refusal {
        None => DoctorCheckResult::ok(
            REFUSAL_CHECK,
            "Nothing keeps qol from claiming the GPU capture path.",
        ),
        Some(refusal) => DoctorCheckResult::warn(
            REFUSAL_CHECK,
            format!("qol does not claim the GPU capture path: {refusal}."),
        ),
    }
}

fn provider_words(provider: Provider) -> &'static str {
    match provider {
        Provider::Host => "The desktop provides screen frames",
        Provider::Qol => "qol provides screen frames",
        Provider::Other => "Another ScreenCast backend provides screen frames",
        Provider::None => "Nothing provides screen frames through the portal",
    }
}

fn frames_words(frames: &Frames) -> String {
    match frames {
        Frames::OnCard => "they stay on the graphics card".into(),
        Frames::Memory => "apps copy them into memory".into(),
        Frames::UnknownUntilStream => "how they arrive is known once a stream starts".into(),
        Frames::Unknown(reason) => format!("how they arrive is unknown: {reason}"),
    }
}

#[cfg(test)]
mod tests {
    use qol_headless::{DoctorReport, DoctorStatus};

    use super::*;

    const COMMANDS: [&str; 6] = ["capture", "pick", "settings", "start", "version", "doctor"];
    const CHECKS: [&str; 8] = [
        PLATFORM_CHECK,
        SESSION_CHECK,
        FRONTEND_CHECK,
        BACKEND_CHECK,
        LEFTOVER_CHECK,
        REPORT_CHECK,
        REFUSAL_CHECK,
        LAUNCHER_CHECK,
    ];

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    fn os_strings(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn help_lists_every_command() {
        let help = app().execute(strings(&["help"]));

        assert_eq!(help.exit_code, EXIT_SUCCESS);
        for command in COMMANDS {
            assert!(help.stdout.contains(command), "command: {command}");
        }
    }

    #[test]
    fn help_first_and_final_are_equivalent_for_every_command() {
        for command in COMMANDS {
            let first = app().execute(strings(&["help", command]));
            let last = app().execute(strings(&[command, "help"]));

            assert_eq!(first.exit_code, EXIT_SUCCESS, "command: {command}");
            assert_eq!(first, last, "command: {command}");
            assert!(!first.stdout.is_empty(), "command: {command}");
        }
    }

    #[test]
    fn doctor_help_names_every_check() {
        let help = app().execute(strings(&["doctor", "help"]));

        assert_eq!(help.exit_code, EXIT_SUCCESS);
        for check in CHECKS {
            assert!(help.stdout.contains(check), "check: {check}");
        }
    }

    #[test]
    fn doctor_json_is_stable_in_both_flag_positions() {
        let before = app().execute(strings(&["--json", "doctor"]));
        let after = app().execute(strings(&["doctor", "--json"]));

        assert_eq!(before.stdout, after.stdout);
        let report: DoctorReport =
            serde_json::from_str(&before.stdout).expect("doctor output must be valid JSON");
        assert_eq!(report.plugin_id, PLUGIN_ID);
        let ids: Vec<&str> = report
            .checks
            .iter()
            .map(|check| check.id.as_str())
            .collect();
        assert_eq!(ids, CHECKS);
        assert!(report.checks.iter().all(|check| !check.message.is_empty()));
    }

    #[test]
    fn version_prints_the_crate_version() {
        let version = app().execute(strings(&["version"]));

        assert_eq!(version.exit_code, EXIT_SUCCESS);
        assert_eq!(version.stdout, format!("{PLUGIN_ID} {VERSION}\n"));
    }

    #[test]
    fn commands_without_json_refuse_it_before_running() {
        let cases = [
            vec![
                "capture",
                "--json",
                "--monitor",
                "DP-1",
                "--cursor",
                "hidden",
            ],
            vec!["--json", "pick"],
            vec!["--json", "start", "app"],
            vec!["version", "--json"],
        ];
        for args in cases {
            let execution = app().execute(strings(&args));

            assert_eq!(execution.exit_code, EXIT_USAGE, "args: {args:?}");
            assert!(
                execution.stderr.contains("does not support --json"),
                "args: {args:?} stderr: {}",
                execution.stderr
            );
        }
    }

    #[test]
    fn wrong_calls_exit_with_usage_before_any_work() {
        let cases = [
            vec!["capture"],
            vec!["capture", "--monitor", "DP-1"],
            vec!["pick", "--preselect"],
            vec!["pick", "DP-1"],
            vec!["pick", "--types"],
            vec!["pick", "--types", "4"],
            vec![
                "capture",
                "--window",
                "12",
                "--monitor",
                "DP-1",
                "--cursor",
                "hidden",
            ],
            vec!["capture", "--window", "abc", "--cursor", "hidden"],
            vec!["start"],
            vec!["start", "app", "extra"],
        ];
        for args in cases {
            let execution = app().execute(strings(&args));

            assert_eq!(execution.exit_code, EXIT_USAGE, "args: {args:?}");
            assert!(execution.stdout.is_empty(), "args: {args:?}");
            assert!(!execution.stderr.is_empty(), "args: {args:?}");
        }
    }

    #[test]
    fn capture_flags_parse_into_one_share() {
        let share = |monitor: &str, cursor| {
            Ok(Share {
                source: Source::Monitor(monitor.to_string()),
                cursor,
            })
        };
        let window = |xid: u32, cursor| {
            Ok(Share {
                source: Source::Window(xid),
                cursor,
            })
        };
        let cases: [(&[&str], Result<Share, String>); 22] = [
            (
                &["--window", "77594631", "--cursor", "embedded"],
                window(77_594_631, Cursor::Embedded),
            ),
            (
                &["--cursor", "hidden", "--window", "0"],
                window(0, Cursor::Hidden),
            ),
            (
                &["--window", "4294967295", "--cursor", "hidden"],
                window(u32::MAX, Cursor::Hidden),
            ),
            (
                &["--window", "4294967296", "--cursor", "hidden"],
                Err("--window takes a window id number, not `4294967296`".into()),
            ),
            (
                &["--window", "0x1a", "--cursor", "hidden"],
                Err("--window takes a window id number, not `0x1a`".into()),
            ),
            (
                &["--window", "-3", "--cursor", "hidden"],
                Err("--window takes a window id number, not `-3`".into()),
            ),
            (
                &["--window", "5", "--monitor", "DP-1", "--cursor", "hidden"],
                Err("--monitor and --window cannot both be given".into()),
            ),
            (
                &["--window", "5", "--window", "6"],
                Err("--window is given twice".into()),
            ),
            (
                &["--window", "5"],
                Err("--cursor <hidden|embedded> is required".into()),
            ),
            (&["--window"], Err("--window needs a value".into())),
            (
                &["--monitor", "DP-1", "--cursor", "hidden"],
                share("DP-1", Cursor::Hidden),
            ),
            (
                &["--cursor", "embedded", "--monitor", "HDMI-0"],
                share("HDMI-0", Cursor::Embedded),
            ),
            (
                &["--monitor", "eDP-1 ü", "--cursor", "hidden"],
                share("eDP-1 ü", Cursor::Hidden),
            ),
            (
                &[],
                Err("--monitor <connector> or --window <xid> is required".into()),
            ),
            (
                &["--monitor", "DP-1"],
                Err("--cursor <hidden|embedded> is required".into()),
            ),
            (
                &["--cursor", "hidden"],
                Err("--monitor <connector> or --window <xid> is required".into()),
            ),
            (
                &["--monitor", "DP-1", "--cursor", "shown"],
                Err("--cursor takes hidden or embedded, not `shown`".into()),
            ),
            (&["--monitor"], Err("--monitor needs a value".into())),
            (
                &["--monitor", "--cursor", "hidden"],
                Err("--monitor needs a value".into()),
            ),
            (&["--monitor", ""], Err("--monitor needs a value".into())),
            (
                &["--monitor", "DP-1", "--monitor", "DP-2"],
                Err("--monitor is given twice".into()),
            ),
            (&["DP-1"], Err("unknown argument `DP-1`".into())),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_share(&strings(args)), expected, "args: {args:?}");
        }
    }

    type PickCase = (&'static [&'static str], Result<PickRequest, String>);
    type TraceCase = (
        &'static [&'static str],
        Result<(Vec<String>, Option<PickTrace>), String>,
    );

    #[test]
    fn capture_prints_the_node_line_and_one_fault_line() {
        assert_eq!(node_line(42), "node 42\n");
        assert_eq!(node_line(u32::MAX), "node 4294967295\n");
        let cases = [
            (
                "monitor `DP-9` is not connected; none is",
                "qol-performance capture: monitor `DP-9` is not connected; none is\n",
            ),
            (
                "the PipeWire stream failed:\nno  more\tbuffers\n",
                "qol-performance capture: the PipeWire stream failed: no more buffers\n",
            ),
            ("", "qol-performance capture: \n"),
        ];
        for (fault, expected) in cases {
            let line = fault_line(fault);
            assert_eq!(
                line,
                expected.replace("qol-performance", PLUGIN_ID),
                "fault: {fault:?}"
            );
            assert_eq!(line.matches('\n').count(), 1, "fault: {fault:?}");
        }
    }

    #[test]
    fn pick_takes_the_source_types_and_at_most_one_preselected_monitor() {
        let request = |types, preselect: Option<&str>| {
            Ok(PickRequest {
                types,
                preselect: preselect.map(str::to_string),
            })
        };
        let cases: [PickCase; 15] = [
            (&[], request(SourceTypes::Monitors, None)),
            (
                &["--preselect", "DP-2"],
                request(SourceTypes::Monitors, Some("DP-2")),
            ),
            (&["--types", "1"], request(SourceTypes::Monitors, None)),
            (&["--types", "2"], request(SourceTypes::Windows, None)),
            (&["--types", "3"], request(SourceTypes::Both, None)),
            (
                &["--types", "3", "--preselect", "DP-2"],
                request(SourceTypes::Both, Some("DP-2")),
            ),
            (
                &["--preselect", "HDMI-0", "--types", "2"],
                request(SourceTypes::Windows, Some("HDMI-0")),
            ),
            (&["--preselect"], Err("--preselect needs a value".into())),
            (&["--types"], Err("--types needs a value".into())),
            (
                &["--preselect", "--json"],
                Err("--preselect needs a value".into()),
            ),
            (
                &["--preselect", "DP-1", "--preselect", "DP-2"],
                Err("--preselect is given once".into()),
            ),
            (
                &["--types", "1", "--types", "2"],
                Err("--types is given once".into()),
            ),
            (
                &["--types", "4"],
                Err("--types takes 1, 2 or 3, not `4`".into()),
            ),
            (
                &["--types", "monitor"],
                Err("--types takes 1, 2 or 3, not `monitor`".into()),
            ),
            (&["DP-1"], Err("unknown argument `DP-1`".into())),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_pick(&strings(args)), expected, "args: {args:?}");
        }
    }

    #[test]
    fn the_trace_flag_is_taken_out_before_the_other_flags_are_read() {
        let trace = |request, started_ms| {
            Some(PickTrace {
                request,
                started_ms,
            })
        };
        let cases: [TraceCase; 8] = [
            (&[], Ok((vec![], None))),
            (
                &["--trace", "7:1700000000123"],
                Ok((vec![], trace(7, 1_700_000_000_123))),
            ),
            (
                &["--preselect", "DP-2", "--trace", "0:0"],
                Ok((strings(&["--preselect", "DP-2"]), trace(0, 0))),
            ),
            (
                &["--trace", "3:9", "--monitor", "DP-1"],
                Ok((strings(&["--monitor", "DP-1"]), trace(3, 9))),
            ),
            (&["--trace"], Err("--trace needs a value".into())),
            (
                &["--trace", "--monitor"],
                Err("--trace needs a value".into()),
            ),
            (
                &["--trace", "seven"],
                Err("--trace takes <request>:<started_ms> as numbers, not `seven`".into()),
            ),
            (
                &["--trace", "1:2", "--trace", "3:4"],
                Err("--trace is given once".into()),
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(split_trace(&strings(args)), expected, "args: {args:?}");
        }
    }

    #[test]
    fn start_keeps_every_argument_after_the_separator() {
        let request = |command: &str, args: &[&str]| {
            Ok(StartRequest {
                command: command.to_string(),
                real: None,
                args: os_strings(args),
            })
        };
        let cases: [(&[&str], Result<StartRequest, String>); 10] = [
            (&["app"], request("app", &[])),
            (&["app", "--"], request("app", &[])),
            (
                &["app", "--", "help", "--json", "--", "-x", "a b"],
                request("app", &["help", "--json", "--", "-x", "a b"]),
            ),
            (&[], Err("start needs the <command> to start".into())),
            (&["app", "help"], Err(START_USAGE.into())),
            (&["--", "app"], Err("`--` is not a command to start".into())),
            (&["-app"], Err("`-app` is not a command to start".into())),
            (&[""], Err("`` is not a command to start".into())),
            (
                &["/a/app"],
                Err("`/a/app` is not a command to start".into()),
            ),
            (
                &["a/app", "--"],
                Err("`a/app` is not a command to start".into()),
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_start(&strings(args)), expected, "args: {args:?}");
            assert_eq!(parse_start(&os_strings(args)), expected, "args: {args:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn start_takes_the_real_program_before_the_separator() {
        let request = |real: Option<&str>, args: &[&str]| {
            Ok(StartRequest {
                command: "app".to_string(),
                real: real.map(PathBuf::from),
                args: os_strings(args),
            })
        };
        let cases: [(&[&str], Result<StartRequest, String>); 9] = [
            (
                &["app", "--real", "/usr/bin/app.qol-real", "--", "x"],
                request(Some("/usr/bin/app.qol-real"), &["x"]),
            ),
            (
                &["app", "--real", "/usr/bin/app.qol-real"],
                request(Some("/usr/bin/app.qol-real"), &[]),
            ),
            (
                &["app", "--real", "/a", "--", "--real", "/b"],
                request(Some("/a"), &["--real", "/b"]),
            ),
            (
                &["app", "--", "--real", "/b"],
                request(None, &["--real", "/b"]),
            ),
            (&["app", "--real"], Err("--real needs a path".into())),
            (
                &["app", "--real", "relative/app", "--"],
                Err("--real takes an absolute path, not `relative/app`".into()),
            ),
            (
                &["app", "--real", "", "--"],
                Err("--real takes an absolute path, not ``".into()),
            ),
            (
                &["app", "--real", "--", "x"],
                Err("--real takes an absolute path, not `--`".into()),
            ),
            (&["app", "--real", "/a", "extra"], Err(START_USAGE.into())),
        ];
        for (args, expected) in cases {
            assert_eq!(parse_start(&strings(args)), expected, "args: {args:?}");
            assert_eq!(parse_start(&os_strings(args)), expected, "args: {args:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_system_launcher_call_with_the_real_program_bypasses_the_command_parser() {
        let args = os_strings(&["start", "app", "--real", "/a/app.qol-real", "--", "help"]);

        assert_eq!(
            passthrough_start(&args),
            Some(StartRequest {
                command: "app".into(),
                real: Some(PathBuf::from("/a/app.qol-real")),
                args: os_strings(&["help"]),
            })
        );
        assert!(
            passthrough_start(&os_strings(&["start", "app", "--real", "/a/app.qol-real"]))
                .is_none()
        );
    }

    #[test]
    fn only_a_shim_call_with_a_separator_bypasses_the_command_parser() {
        let cases: [(&[&str], Option<&[&str]>); 7] = [
            (&["start", "app", "--", "help"], Some(&["help"])),
            (&["start", "app", "--", "--json"], Some(&["--json"])),
            (&["start", "app", "--"], Some(&[])),
            (&["start", "app"], None),
            (&["start", "help"], None),
            (&["help", "start"], None),
            (&["capture", "app", "--", "help"], None),
        ];
        for (args, passthrough) in cases {
            let expected = passthrough.map(|rest| StartRequest {
                command: "app".into(),
                real: None,
                args: os_strings(rest),
            });
            assert_eq!(
                passthrough_start(&os_strings(args)),
                expected,
                "args: {args:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_shim_call_keeps_arguments_that_are_not_utf8() {
        use std::os::unix::ffi::OsStringExt;

        let raw = OsString::from_vec(b"a\xffb".to_vec());
        let mut args = os_strings(&["start", "app", "--", "x"]);
        args.push(raw.clone());

        assert_eq!(
            passthrough_start(&args),
            Some(StartRequest {
                command: "app".into(),
                real: None,
                args: vec![OsString::from("x"), raw.clone()],
            })
        );
        assert!(utf8_args(vec![OsString::from("doctor"), raw])
            .is_err_and(|problem| problem.contains("not valid UTF-8")));
        assert!(passthrough_start(&[
            OsString::from("start"),
            OsString::from_vec(b"\xff".to_vec()),
            OsString::from("--")
        ])
        .is_none());
    }

    #[test]
    fn doctor_results_follow_each_fact() {
        let cases = [
            (
                support_result(Ok(Os::Linux.label())),
                DoctorStatus::Ok,
                "is supported.",
            ),
            (
                support_result(Err("this system is not supported".into())),
                DoctorStatus::Fail,
                "this system is not supported",
            ),
            (session_result(Session::X11), DoctorStatus::Ok, "X11"),
            (refusal_result(None), DoctorStatus::Ok, "Nothing keeps qol"),
            (
                refusal_result(Some(Refusal::Owned)),
                DoctorStatus::Warn,
                "another qol-performance process owns the portal route",
            ),
            (
                session_result(Session::Wayland),
                DoctorStatus::Warn,
                "Wayland",
            ),
            (
                session_result(Session::Unknown),
                DoctorStatus::Warn,
                "could not be read",
            ),
            (
                frontend_result(Ok("1.20.0".into())),
                DoctorStatus::Ok,
                "1.20.0 is a verified version",
            ),
            (
                frontend_result(Ok("1.22.1".into())),
                DoctorStatus::Warn,
                "1.22.1 is not verified",
            ),
            (
                frontend_result(Err("xdg-desktop-portal is not installed".into())),
                DoctorStatus::Warn,
                "not installed",
            ),
            (
                backends_result(Ok(Vec::new())),
                DoctorStatus::Ok,
                "No other ScreenCast backend",
            ),
            (
                backends_result(Ok(vec!["a.portal".into(), "b.portal".into()])),
                DoctorStatus::Warn,
                "(a.portal, b.portal)",
            ),
            (
                backends_result(Err("unreadable".into())),
                DoctorStatus::Warn,
                "unreadable",
            ),
            (
                leftovers_result(Ok(Vec::new())),
                DoctorStatus::Ok,
                "No file of the proof of concept",
            ),
            (
                leftovers_result(Ok(vec![PathBuf::from("/a/b/xcast.conf")])),
                DoctorStatus::Warn,
                "/a/b/xcast.conf",
            ),
            (
                leftovers_result(Err("the home folder is not set".into())),
                DoctorStatus::Warn,
                "home folder",
            ),
        ];
        for (result, status, words) in cases {
            assert_eq!(result.status, status, "result: {result:?}");
            assert!(result.message.contains(words), "result: {result:?}");
        }
    }

    fn entry(app: AppRow, state: ChangeState, installed: bool) -> LauncherEntry {
        LauncherEntry {
            app,
            state,
            installed,
        }
    }

    #[test]
    fn the_launcher_check_warns_for_a_drifted_launcher_and_an_installed_app_that_cannot_change() {
        let cases = [
            (
                vec![entry(
                    AppRow::discord(),
                    ChangeState::Drifted("the wrapper differs".into()),
                    true,
                )],
                DoctorStatus::Warn,
                "the wrapper differs",
                true,
            ),
            (
                vec![entry(
                    AppRow::discord(),
                    ChangeState::Unavailable("no dpkg".into()),
                    true,
                )],
                DoctorStatus::Warn,
                "cannot be turned on (no dpkg)",
                false,
            ),
            (
                vec![entry(
                    AppRow::discord(),
                    ChangeState::Unavailable("no dpkg".into()),
                    false,
                )],
                DoctorStatus::Ok,
                "none is in the way",
                false,
            ),
            (
                vec![entry(AppRow::discord(), ChangeState::Off, true)],
                DoctorStatus::Ok,
                "none is in the way",
                false,
            ),
            (
                vec![entry(AppRow::discord(), ChangeState::On, true)],
                DoctorStatus::Ok,
                "Discord is as qol left it",
                false,
            ),
        ];
        for (index, (entries, status, words, fix)) in cases.into_iter().enumerate() {
            let result = launchers_result(&entries);

            assert_eq!(result.status, status, "case: {index}");
            assert!(
                result.message.contains(words),
                "case: {index} result: {result:?}"
            );
            assert_eq!(result.fix.is_some(), fix, "case: {index}");
        }
    }

    #[test]
    fn the_launcher_check_reports_the_problem_without_assuming_the_script_changed() {
        let result = launchers_result(&[entry(
            AppRow::discord(),
            ChangeState::Drifted("Reinstall Performance.".into()),
            true,
        )]);

        assert_eq!(result.message, "Discord: Reinstall Performance.");
        assert_eq!(
            result.fix.as_deref(),
            Some("check the app in Performance → Screen sharing for details")
        );
    }

    #[test]
    fn the_launcher_details_name_every_app_with_its_state() {
        let result = launchers_result(&[
            entry(AppRow::discord(), ChangeState::On, true),
            entry(
                AppRow::slack(),
                ChangeState::Unavailable("not here".into()),
                false,
            ),
        ]);

        assert_eq!(
            result.details,
            Some(json!({"apps": [
                {"id": "discord", "state": "on", "installed": true},
                {"id": "slack", "state": "unavailable", "installed": false},
            ]}))
        );
    }

    #[test]
    fn a_command_counts_as_installed_when_a_search_path_folder_holds_it() {
        let folder =
            std::env::temp_dir().join(format!("qol-performance-installed-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder to search");
        std::fs::write(folder.join("app"), b"").expect("a file to find");
        let search_path = std::env::join_paths([&folder]).expect("a joinable path");

        assert!(on_search_path("app", &search_path));
        assert!(!on_search_path("other", &search_path));
        std::fs::remove_dir_all(&folder).expect("the folder goes away");
    }

    #[test]
    fn an_absolute_command_is_installed_when_its_file_exists_and_a_bare_one_by_search() {
        let folder =
            std::env::temp_dir().join(format!("qol-performance-launcher-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder to search");
        std::fs::write(folder.join("app"), b"").expect("a file to find");
        let search_path = std::env::join_paths([&folder]).expect("a joinable path");
        let named = folder.join("app");
        let gone = folder.join("gone");

        assert!(launcher_installed(named.to_str().unwrap(), OsStr::new("")));
        assert!(!launcher_installed(gone.to_str().unwrap(), &search_path));
        assert!(launcher_installed("app", &search_path));
        assert!(!launcher_installed("other", &search_path));
        std::fs::remove_dir_all(&folder).expect("the folder goes away");
    }

    #[test]
    fn only_failures_and_leftovers_carry_a_fix() {
        assert!(support_result(Err("no".into())).fix.is_some());
        assert!(leftovers_result(Ok(vec![PathBuf::from("/a")]))
            .fix
            .is_some());
        assert!(support_result(Ok(Os::Linux.label())).fix.is_none());
        assert!(backends_result(Ok(vec!["a.portal".into()])).fix.is_none());
    }

    #[test]
    fn the_report_check_warns_only_when_frames_are_unknown() {
        let cases = [
            (
                Provider::Qol,
                Frames::OnCard,
                DoctorStatus::Ok,
                "graphics card",
            ),
            (
                Provider::None,
                Frames::Memory,
                DoctorStatus::Ok,
                "into memory",
            ),
            (
                Provider::Host,
                Frames::UnknownUntilStream,
                DoctorStatus::Ok,
                "once a stream starts",
            ),
            (
                Provider::Other,
                Frames::UnknownUntilStream,
                DoctorStatus::Ok,
                "Another ScreenCast backend",
            ),
            (
                Provider::None,
                Frames::Unknown("no session".into()),
                DoctorStatus::Warn,
                "unknown: no session",
            ),
        ];
        for (provider, frames, status, words) in cases {
            let report = Report { provider, frames };
            let result = report_result(&report);

            assert_eq!(result.status, status, "report: {report:?}");
            assert!(result.message.contains(words), "report: {report:?}");
            assert_eq!(
                result.details,
                Some(serde_json::to_value(&report).unwrap()),
                "report: {report:?}"
            );
        }
    }

    #[test]
    fn the_report_details_use_stable_names() {
        let cases = [
            (
                Provider::Host,
                Frames::OnCard,
                json!({"provider": "host", "frames": "on_card"}),
            ),
            (
                Provider::Qol,
                Frames::Memory,
                json!({"provider": "qol", "frames": "memory"}),
            ),
            (
                Provider::Other,
                Frames::UnknownUntilStream,
                json!({"provider": "other", "frames": "unknown_until_stream"}),
            ),
            (
                Provider::None,
                Frames::Unknown("why".into()),
                json!({"provider": "none", "frames": {"unknown": "why"}}),
            ),
        ];
        for (provider, frames, expected) in cases {
            let report = Report { provider, frames };
            assert_eq!(
                serde_json::to_value(&report).unwrap(),
                expected,
                "report: {report:?}"
            );
        }
    }
}
