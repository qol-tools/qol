use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use qol_terminal_sessions::cli::{CliLaunchProgram, CliSessionInterpreter, CliToolId};
use qol_terminal_sessions::{
    SessionFacts, SessionFocus, SpawnIdentity, SpawnKey, SpawnRequest, SpawnSurface,
    TerminalSessionService,
};
use serde::Serialize;

mod accounts;
mod adopt;
mod adopt_session;
mod agents;
mod agy_plugin;
mod auth;
mod background;
mod chooser;
mod chords;
mod commands;
mod context;
mod fold;
mod fork_state;
mod harness;
mod hooks;
mod limits;
mod paths;
mod pi_plugin;
mod plugin;
mod resume;
mod rows;
mod said;
mod stitch;
mod turn;
mod update;

use self::harness::SwitchboardHarness;
pub use self::harness::{default_model_for_harness, effort_options, model_options};
use super::agent_policy::{AgentAssignment, AgentDispatch, AssignmentRequest};
use super::fork::flag_value;
pub(super) use super::spawn::LANE_EXEC_PREFIX;
use super::spawn::{
    config_dispatch_policy, config_spawn_cap, config_surface, launch_detached, resolve_spawn_cap,
    SpawnCapConfig, SpawnLedger, SpawnLocks,
};

pub const SWITCHBOARD_KEY: &str = "switchboard";
pub const DEFAULT_MODEL: &str = "sonnet";
pub const DEFAULT_EFFORT: &str = "medium";
pub const HERE_TAKEN_EXIT: u8 = 3;
const SWITCHBOARD_SURFACE: &str = "tab";
const HERE_SURFACE_TAG: &str = "tab";
const CLI_SESSIONS_BINARY: &str = qol_plugin_ids::cli_sessions::ID;
const KITTY_WINDOW_ENV: &str = "KITTY_WINDOW_ID";
const KEY_VAR: &str = "qol_session_key";
const TOOL_VAR: &str = "qol_session_tool";
const SURFACE_VAR: &str = "qol_session_surface";
const HOOK: &str = "hook";
pub(super) const PROJECTS_SHOWN: usize = 12;
const SHELL_ENV: &str = "SHELL";
const LOGIN_PATH_TIMEOUT: Duration = Duration::from_secs(5);
const LOGIN_ENV_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub harness: Option<String>,
    pub model: String,
    pub effort: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            harness: None,
            model: DEFAULT_MODEL.to_owned(),
            effort: DEFAULT_EFFORT.to_owned(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SwitchboardOutcome {
    pub(super) session: String,
    pub(super) tool: String,
    pub(super) key: String,
    pub(super) model: String,
    pub(super) effort: String,
    pub(super) cwd: String,
    pub(super) surface: String,
    pub(super) title: String,
    pub(super) elapsed_ms: u128,
}

#[derive(Debug, Serialize)]
#[serde(tag = "opened", rename_all = "snake_case")]
pub enum Opened {
    Focused { session: String },
    Launched(SwitchboardOutcome),
    StartedKitty { program: String },
}

impl Opened {
    pub fn summary(&self) -> String {
        match self {
            Self::Focused { session } => format!("focused the switchboard at {session}"),
            Self::Launched(outcome) => format!("opened the switchboard at {}", outcome.session),
            Self::StartedKitty { program } => format!("started {program} for the switchboard"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OpenStep<'a> {
    Focus(&'a SessionFacts),
    Launch,
    StartKitty,
}

#[derive(Debug, PartialEq, Eq)]
enum HereStep {
    Become,
    Taken,
}

pub(super) struct LaunchPlan {
    pub(super) model: String,
    pub(super) effort: String,
    pub(super) cwd: PathBuf,
    pub(super) mcp_program: PathBuf,
    pub(super) projects: Vec<String>,
    pub(super) path: Option<String>,
    home: harness::Home,
    pub(super) fork_model: Option<String>,
    pub(super) fork_effort: Option<String>,
    pub(super) admitted_models: Vec<String>,
    pub(super) watches: Option<PathBuf>,
    pub(super) knocks: Option<PathBuf>,
    pub(super) pages: Option<PathBuf>,
    pub(super) prs: Option<PathBuf>,
    chords: chords::Bound,
}

impl LaunchPlan {
    #[cfg(test)]
    pub(super) fn bare(model: &str, effort: &str, cwd: PathBuf, mcp_program: PathBuf) -> Self {
        Self {
            model: model.to_owned(),
            effort: effort.to_owned(),
            home: harness::Home {
                home: cwd.join("claude-home"),
                explicit: None,
            },
            cwd,
            mcp_program,
            projects: Vec::new(),
            path: None,
            fork_model: None,
            fork_effort: None,
            admitted_models: Vec::new(),
            watches: None,
            knocks: None,
            pages: None,
            prs: None,
            chords: chords::Bound::default(),
        }
    }

    fn system(
        harness: &dyn SwitchboardHarness,
        profile: &Profile,
        ledger: &SpawnLedger,
        path: Option<String>,
        warn: &mut dyn FnMut(String),
    ) -> Result<Self> {
        let cwd = neutral_cwd()?;
        let home = harness.home(&cwd, warn)?;
        let fork = harness.fork_defaults(warn);
        let watches = crate::fork_watch::WatchStore::system().ok();
        Ok(Self {
            fork_model: fork.model,
            fork_effort: fork.effort,
            admitted_models: fork.models,
            home,
            watches: watches.map(|store| store.dir().to_path_buf()),
            knocks: crate::knocks::dir(),
            pages: Some(crate::page::PageStore::system().dir().to_path_buf()),
            prs: crate::prs::PrStore::system()
                .ok()
                .map(|store| store.dir().to_path_buf()),
            model: profile.model.clone(),
            effort: profile.effort.clone(),
            mcp_program: mcp_program(
                super::park::plugin_binary().ok(),
                std::env::current_exe()
                    .map(qol_conventions::artifact::normalized_executable)
                    .ok(),
            )?,
            projects: ledger.recent_cwds(PROJECTS_SHOWN, &cwd),
            path,
            cwd,
            chords: chords::Bound::default(),
        })
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SwitchboardArgs {
    pub(super) help: bool,
    pub(super) here: bool,
    pub(super) choose: bool,
    pub(super) harness: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) surface: Option<String>,
}

impl SwitchboardArgs {
    fn profile(&self) -> Profile {
        let defaults = Profile::default();
        let model = self
            .model
            .clone()
            .unwrap_or_else(|| match self.harness.as_deref() {
                Some(harness) => harness::default_model_for_harness(Some(harness)),
                None => defaults.model,
            });
        Profile {
            harness: self.harness.clone(),
            model,
            effort: self.effort.clone().unwrap_or(defaults.effort),
        }
    }
}

pub(super) fn refuse_reserved_key(key: &str) -> Result<()> {
    if key == SWITCHBOARD_KEY {
        bail!("the key `{SWITCHBOARD_KEY}` is reserved for the switchboard; pick another key");
    }
    Ok(())
}

pub fn holds_switchboard_key(facts: &SessionFacts) -> bool {
    facts
        .spawn_identity
        .as_ref()
        .is_some_and(|identity| identity.key.as_str() == SWITCHBOARD_KEY)
}

fn live_switchboard<'a>(
    harness: &dyn SwitchboardHarness,
    interpreter: &CliSessionInterpreter,
    sessions: &'a [SessionFacts],
) -> Option<&'a SessionFacts> {
    sessions.iter().find(|facts| {
        holds_switchboard_key(facts)
            && facts
                .spawn_identity
                .as_ref()
                .is_some_and(|identity| identity.tool.as_str() == harness.id())
            && interpreter.describe(facts).tool.id.as_str() == harness.id()
    })
}

fn live_any_switchboard<'a>(
    interpreter: &CliSessionInterpreter,
    sessions: &'a [SessionFacts],
) -> Option<(&'static dyn SwitchboardHarness, &'a SessionFacts)> {
    harness::all().iter().find_map(|&harness| {
        live_switchboard(harness, interpreter, sessions).map(|facts| (harness, facts))
    })
}

fn session_token(facts: &SessionFacts) -> String {
    facts
        .binding()
        .map(|binding| binding.token())
        .unwrap_or_else(|_| facts.id.to_string())
}

fn open_step<'a>(
    harness: &dyn SwitchboardHarness,
    interpreter: &CliSessionInterpreter,
    sessions: Option<&'a [SessionFacts]>,
) -> OpenStep<'a> {
    match sessions {
        None | Some([]) => OpenStep::StartKitty,
        Some(sessions) => live_switchboard(harness, interpreter, sessions)
            .map(OpenStep::Focus)
            .unwrap_or(OpenStep::Launch),
    }
}

fn here_step(locked: bool, live: bool) -> HereStep {
    if locked && !live {
        HereStep::Become
    } else {
        HereStep::Taken
    }
}

fn neutral_cwd() -> Result<PathBuf> {
    let cwd = qol_config::data_subdir("sessions")
        .ok_or_else(|| anyhow!("sessions data directory is unavailable"))?
        .join(SWITCHBOARD_KEY);
    std::fs::create_dir_all(&cwd).with_context(|| format!("failed to create {}", cwd.display()))?;
    std::fs::canonicalize(&cwd).with_context(|| format!("failed to resolve {}", cwd.display()))
}

// The tray starts the switchboard with its own login-session PATH, which lacks what the
// user's shell rc adds (node from nvm, for one). The switchboard's hooks run node, and
// sessions forked from it inherit the PATH of its sessions server, so both claude and
// that server get the user's shell PATH.
fn login_shell_path() -> Option<String> {
    let shell = std::env::var_os(SHELL_ENV)?;
    let mut command = Command::new(shell);
    command.args(["-l", "-i", "-c", "exec env"]);
    match qol_process::run_owned_with_output_timeout(command, LOGIN_PATH_TIMEOUT, LOGIN_ENV_LIMIT) {
        Ok(qol_process::BoundedCommandOutput::Completed(output)) if output.status.success() => {
            path_from_env(&String::from_utf8_lossy(output.stdout.as_bytes()))
        }
        _ => None,
    }
}

const MARKS_DIR: &str = "marks";
pub(super) const MARKS_ENV: &str = "QOL_SWITCHBOARD_MARKS";
pub(super) const PAGES_ENV: &str = "QOL_SWITCHBOARD_PAGES";
pub(super) const PRS_ENV: &str = "QOL_SWITCHBOARD_PRS";

fn marks_dir(cwd: &Path) -> PathBuf {
    cwd.join(MARKS_DIR)
}

fn path_from_env(env: &str) -> Option<String> {
    env.lines()
        .rev()
        .find_map(|line| line.strip_prefix("PATH="))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

fn mcp_program(installed: Option<PathBuf>, current: Option<PathBuf>) -> Result<PathBuf> {
    current
        .filter(|exe| super::park::is_plugin_binary(exe))
        .or(installed)
        .ok_or_else(|| {
            anyhow!(
                "the switchboard's tools are served by {CLI_SESSIONS_BINARY}; install CLI Sessions first"
            )
        })
}

fn tag_args(window: &str, tool: &str) -> Vec<String> {
    user_vars_args(
        window,
        [
            format!("{KEY_VAR}={SWITCHBOARD_KEY}"),
            format!("{TOOL_VAR}={tool}"),
            format!("{SURFACE_VAR}={HERE_SURFACE_TAG}"),
        ],
    )
}

fn untag_args(window: &str) -> Vec<String> {
    user_vars_args(window, [KEY_VAR, TOOL_VAR, SURFACE_VAR].map(str::to_owned))
}

fn user_vars_args(window: &str, vars: [String; 3]) -> Vec<String> {
    let mut args = vec![
        "@".to_owned(),
        "set-user-vars".to_owned(),
        "--match".to_owned(),
        format!("id:{window}"),
    ];
    args.extend(vars);
    args
}

fn kitty_program() -> PathBuf {
    qol_terminal_sessions::kitty::locate_kitten()
        .map(|kitten| kitten.with_file_name("kitty"))
        .filter(|kitty| kitty.is_file())
        .unwrap_or_else(|| PathBuf::from("kitty"))
}

fn start_kitty_args(exe: &Path, profile: &Profile) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--detach".into(), "--".into(), exe.into()];
    args.extend(["sessions", "switchboard", "--here"].map(OsString::from));
    if let Some(harness) = profile
        .harness
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"))
    {
        args.extend(["--harness", harness].map(OsString::from));
    }
    args.extend(["--model", &profile.model, "--effort", &profile.effort].map(OsString::from));
    args
}

fn chooser_launch_args(profile: &Profile) -> Vec<String> {
    let mut args = vec![
        "sessions".to_owned(),
        "switchboard".to_owned(),
        "--here".to_owned(),
        "--choose".to_owned(),
    ];
    if !profile.model.is_empty() && profile.model != DEFAULT_MODEL {
        args.extend(["--model".to_owned(), profile.model.clone()]);
    }
    if !profile.effort.is_empty() {
        args.extend(["--effort".to_owned(), profile.effort.clone()]);
    }
    args
}

fn start_kitty_chooser(exe: &Path, profile: &Profile) -> Result<Opened> {
    let program = kitty_program();
    let mut args: Vec<OsString> = vec!["--detach".into(), "--".into(), exe.into()];
    args.extend(chooser_launch_args(profile).into_iter().map(OsString::from));
    let mut command = Command::new(&program);
    command.args(args);
    qol_agent_homes::scrub_claude_session_env(&mut command);
    if let Some(dir) = qol_platform::launch_working_dir() {
        command.current_dir(dir);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| {
            format!(
                "the switchboard runs in kitty, and no kitty is running or could be started ({}); install kitty or start it, then try again",
                program.display()
            )
        })?;
    Ok(Opened::StartedKitty {
        program: program.to_string_lossy().into_owned(),
    })
}

fn launch_chooser_in_kitty(
    terminals: &TerminalSessionService,
    surface: Option<&str>,
    profile: &Profile,
) -> Result<Opened> {
    let exe = std::env::current_exe()
        .map(qol_conventions::artifact::normalized_executable)
        .context("cannot resolve this executable for kitty")?;
    let mut launch = CliLaunchProgram::new(exe.to_string_lossy().into_owned());
    launch.args = chooser_launch_args(profile);
    let spawn_surface = match surface {
        Some("os-window") => SpawnSurface::OsWindow,
        _ => SpawnSurface::Tab,
    };
    let request = SpawnRequest {
        identity: SpawnIdentity {
            key: SpawnKey::new("switchboard-choose".to_owned())
                .map_err(|error| anyhow!("invalid chooser key: {error}"))?,
            tool: CliToolId::new(harness::active().id().to_owned())
                .map_err(|error| anyhow!("invalid tool id: {error}"))?,
            surface: spawn_surface,
        },
        launch,
        cwd: neutral_cwd()?,
        title: Some(SWITCHBOARD_KEY.to_owned()),
        in_active_window: true,
    };
    let id = match terminals.spawn(&request) {
        Ok(id) => id,
        Err(_) => return start_kitty_chooser(&exe, profile),
    };
    if let Ok(snapshot) = terminals.snapshot() {
        if let Some(session) = snapshot.sessions().iter().find(|s| s.id == id) {
            let _ = focus(terminals, session);
        }
    }
    Ok(Opened::Focused {
        session: id.to_string(),
    })
}

fn start_kitty(profile: &Profile) -> Result<Opened> {
    let exe = std::env::current_exe()
        .map(qol_conventions::artifact::normalized_executable)
        .context("cannot resolve this executable for kitty")?;
    let program = kitty_program();
    let mut command = Command::new(&program);
    command.args(start_kitty_args(&exe, profile));
    qol_agent_homes::scrub_claude_session_env(&mut command);
    if let Some(dir) = qol_platform::launch_working_dir() {
        command.current_dir(dir);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| {
            format!(
                "the switchboard runs in kitty, and no kitty is running or could be started ({}); install kitty or start it, then try again",
                program.display()
            )
        })?;
    Ok(Opened::StartedKitty {
        program: program.to_string_lossy().into_owned(),
    })
}

fn tag_window(args: &[String]) -> Result<()> {
    let kitten =
        qol_terminal_sessions::kitty::locate_kitten().unwrap_or_else(|| PathBuf::from("kitten"));
    let output = Command::new(&kitten)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run {}", kitten.display()))?;
    if !output.status.success() {
        bail!(
            "kitty would not tag this window as the switchboard ({}); allow remote control in kitty.conf",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn switchboard_key() -> Result<SpawnKey> {
    SpawnKey::new(SWITCHBOARD_KEY.to_owned())
        .map_err(|error| anyhow!("invalid spawn key `{SWITCHBOARD_KEY}`: {error}"))
}

fn system_dispatch() -> Result<AgentDispatch> {
    Ok(AgentDispatch::new(
        config_dispatch_policy()?,
        AssignmentRequest::default(),
    ))
}

fn record_descriptions() -> std::collections::HashMap<String, String> {
    let Ok(store) = crate::record::RecordStore::system() else {
        return std::collections::HashMap::new();
    };
    let mut owners = std::collections::HashMap::new();
    let mut records = store.list().unwrap_or_default();
    records.sort_by_key(|record| record.created_ms);
    for record in records {
        let description = record.description();
        for part in record.parts {
            owners
                .entry(part.agent_id)
                .or_insert_with(|| description.clone());
        }
    }
    owners
}

#[cfg(test)]
pub(super) fn role(projects: &[String]) -> String {
    role_with(harness::active(), projects)
}

pub(in crate::switchboard) fn role_with(
    harness: &dyn SwitchboardHarness,
    projects: &[String],
) -> String {
    harness.role(projects)
}

#[cfg(test)]
pub(super) fn role_revision() -> String {
    role_revision_with(harness::active())
}

#[cfg(test)]
pub(in crate::switchboard) fn role_revision_with(harness: &dyn SwitchboardHarness) -> String {
    harness.role_revision()
}

#[cfg(test)]
pub(super) fn profile_args(plan: &LaunchPlan) -> Vec<String> {
    harness::active()
        .launch(plan)
        .expect("the active harness always builds its launch")
        .profile_args
}

fn prepare(
    harness: &dyn SwitchboardHarness,
    plan: &LaunchPlan,
    warn: &mut dyn FnMut(String),
) -> Result<()> {
    let marks = marks_dir(&plan.cwd);
    std::fs::create_dir_all(&marks)
        .with_context(|| format!("failed to create {}", marks.display()))?;
    harness.prepare(plan, warn)
}

fn admitted_model(
    harness: &dyn SwitchboardHarness,
    dispatch: &AgentDispatch,
    plan: &LaunchPlan,
) -> Result<(String, Option<AgentAssignment>)> {
    let admission = dispatch.admit_launch(harness.id(), Some(&plan.model))?;
    let model = admission
        .model
        .clone()
        .unwrap_or_else(|| plan.model.clone());
    Ok((model, admission.assignment))
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn launch(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    plan: &LaunchPlan,
    surface: Option<&str>,
    cap: Option<&SpawnCapConfig>,
    dispatch: &AgentDispatch,
    warn: &mut dyn FnMut(String),
) -> Result<SwitchboardOutcome> {
    launch_with(
        harness::active(),
        terminals,
        interpreter,
        ledger,
        locks,
        plan,
        surface,
        cap,
        dispatch,
        warn,
    )
}

#[allow(clippy::too_many_arguments)]
fn launch_with(
    harness: &dyn SwitchboardHarness,
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    plan: &LaunchPlan,
    surface: Option<&str>,
    cap: Option<&SpawnCapConfig>,
    dispatch: &AgentDispatch,
    warn: &mut dyn FnMut(String),
) -> Result<SwitchboardOutcome> {
    let snapshot = terminals.snapshot().context("session discovery failed")?;
    if let Some(held) = live_switchboard(harness, interpreter, snapshot.sessions()) {
        bail!(
            "the switchboard is already running as `{}`",
            session_token(held)
        );
    }
    let (model, assignment) = admitted_model(harness, dispatch, plan)?;
    let cwd = plan.cwd.to_str().ok_or_else(|| {
        anyhow!(
            "the switchboard folder {} is not valid UTF-8",
            plan.cwd.display()
        )
    })?;
    prepare(harness, plan, warn)?;
    let launch = harness.launch(plan)?;
    let launched = launch_detached(
        terminals,
        interpreter,
        ledger,
        locks,
        &launch.tool,
        cwd,
        SWITCHBOARD_KEY,
        surface,
        Some(&model),
        Some(&plan.effort),
        Some(SWITCHBOARD_KEY),
        config_surface()?,
        cap,
        &launch.profile_args,
        "",
        false,
        assignment.as_ref(),
        false,
        &launch.env,
        launch.explicit_home.as_deref(),
        true,
    )?;
    Ok(SwitchboardOutcome {
        session: launched.session,
        tool: harness.id().to_owned(),
        key: SWITCHBOARD_KEY.to_owned(),
        model,
        effort: plan.effort.clone(),
        cwd: launched.cwd,
        surface: launched.surface.to_owned(),
        title: launched.title,
        elapsed_ms: launched.elapsed_ms,
    })
}

fn resolve_profile_for_launch(
    harness: &dyn SwitchboardHarness,
    profile: &Profile,
    explicit_model: bool,
) -> Profile {
    let model = if !explicit_model && (profile.model.is_empty() || profile.model == DEFAULT_MODEL) {
        harness.resolved_default_model()
    } else {
        profile.model.clone()
    };
    let effort = if profile.effort.is_empty() {
        harness.default_effort().to_owned()
    } else {
        profile.effort.clone()
    };
    Profile {
        harness: Some(harness.id().to_owned()),
        model,
        effort,
    }
}

fn resolve_profile_for_choice(
    chosen: &dyn SwitchboardHarness,
    profile: &Profile,
    owner: Option<&str>,
) -> Profile {
    if owner == Some(chosen.id()) {
        return resolve_profile_for_launch(chosen, profile, true);
    }
    Profile {
        harness: Some(chosen.id().to_owned()),
        model: chosen.resolved_default_model(),
        effort: chosen.default_effort().to_owned(),
    }
}

fn resolve_harness_for_profile(
    profile: &Profile,
    explicit_model: bool,
    path: Option<&str>,
) -> Result<&'static dyn SwitchboardHarness> {
    let model = explicit_model
        .then_some(profile.model.as_str())
        .or_else(|| {
            (!profile.model.is_empty() && profile.model != DEFAULT_MODEL)
                .then_some(profile.model.as_str())
        });
    harness::resolve(profile.harness.as_deref(), model, path)
}

pub fn open(profile: &Profile) -> Result<Opened> {
    let mut warn = |text: String| log::warn!("{text}");
    open_resolved(profile, false, Some(SWITCHBOARD_SURFACE), &mut warn)
}

fn open_resolved(
    profile: &Profile,
    explicit_model: bool,
    surface: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Result<Opened> {
    let path = login_shell_path();
    let explicit_harness = profile
        .harness
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("auto"));
    if explicit_harness.is_none() {
        let terminals = super::service()?;
        let interpreter = CliSessionInterpreter::system();
        let snapshot = terminals.snapshot().ok();
        if let Some(snapshot) = snapshot.as_ref() {
            if let Some((_, held)) = live_any_switchboard(&interpreter, snapshot.sessions()) {
                return Ok(Opened::Focused {
                    session: focus(&terminals, held)?,
                });
            }
            if !explicit_model && !snapshot.sessions().is_empty() {
                return launch_chooser_in_kitty(&terminals, surface, profile);
            }
        }
        if !explicit_model {
            let exe = std::env::current_exe()
                .map(qol_conventions::artifact::normalized_executable)
                .context("cannot resolve this executable for kitty")?;
            return start_kitty_chooser(&exe, profile);
        }
    }
    let harness = resolve_harness_for_profile(profile, explicit_model, path.as_deref())?;
    let resolved = resolve_profile_for_launch(harness, profile, explicit_model);
    open_on(harness, &resolved, surface, warn)
}

fn open_on(
    harness: &dyn SwitchboardHarness,
    profile: &Profile,
    surface: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Result<Opened> {
    let terminals = super::service()?;
    let interpreter = CliSessionInterpreter::system();
    let snapshot = terminals.snapshot().ok();
    match open_step(
        harness,
        &interpreter,
        snapshot.as_ref().map(|snapshot| snapshot.sessions()),
    ) {
        OpenStep::StartKitty => start_kitty(profile),
        OpenStep::Focus(held) => Ok(Opened::Focused {
            session: focus(&terminals, held)?,
        }),
        OpenStep::Launch => {
            let ledger = SpawnLedger::system()?;
            let mut plan = LaunchPlan::system(harness, profile, &ledger, login_shell_path(), warn)?;
            plan.chords = harness.bind_chords(&interpreter, &plan, warn);
            let outcome = match launch_on(
                harness,
                &terminals,
                &interpreter,
                &ledger,
                &plan,
                surface,
                warn,
            ) {
                Ok(outcome) => outcome,
                Err(error) => {
                    chords::hand_back(&plan.chords, warn);
                    return Err(error);
                }
            };
            chords::pass(&terminals, &plan.chords, warn);
            if let Err(error) = focus_launched(harness, &terminals, &interpreter) {
                warn(format!(
                    "the switchboard opened but kept in the background: {error:#}"
                ));
            }
            Ok(Opened::Launched(outcome))
        }
    }
}

fn launch_on(
    harness: &dyn SwitchboardHarness,
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    ledger: &SpawnLedger,
    plan: &LaunchPlan,
    surface: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Result<SwitchboardOutcome> {
    launch_with(
        harness,
        terminals,
        interpreter,
        ledger,
        &SpawnLocks::system()?,
        plan,
        surface,
        resolve_spawn_cap(config_spawn_cap()?).as_ref(),
        &system_dispatch()?,
        warn,
    )
}

fn focus(terminals: &TerminalSessionService, held: &SessionFacts) -> Result<String> {
    let binding = held
        .binding()
        .context("the live switchboard cannot bind to a stable token")?;
    terminals
        .focus(&binding)
        .context("failed to focus the switchboard")?;
    Ok(binding.token())
}

fn focus_launched(
    harness: &dyn SwitchboardHarness,
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
) -> Result<()> {
    let snapshot = terminals.snapshot().context("session discovery failed")?;
    let held = live_switchboard(harness, interpreter, snapshot.sessions())
        .context("the new switchboard is missing from discovery")?;
    focus(terminals, held).map(drop)
}

struct Detached(Option<PathBuf>);

impl Detached {
    fn register(warn: &mut dyn FnMut(String)) -> Self {
        let runtime_dir = qol_config::runtime_dir();
        let registered = runtime_dir
            .as_deref()
            .ok_or_else(|| anyhow!("no runtime directory"))
            .and_then(|dir| {
                qol_process::detached::register(dir, std::process::id()).map_err(Into::into)
            });
        match registered {
            Ok(()) => Self(runtime_dir),
            Err(error) => {
                warn(format!(
                    "the switchboard is not registered as detached, so a tray restart may stop it: {error:#}"
                ));
                Self(None)
            }
        }
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            qol_process::detached::unregister(dir, std::process::id());
        }
    }
}

/// Runs the switchboard in the calling kitty window and returns its exit code once it
/// exits, or returns None without starting anything when a switchboard is already live.
pub fn here(profile: &Profile) -> Result<Option<u8>> {
    let path = login_shell_path();
    let harness = resolve_harness_for_profile(profile, false, path.as_deref())?;
    let resolved = resolve_profile_for_launch(harness, profile, false);
    here_with(harness, &resolved, &mut |text| log::warn!("{text}"))
}

fn here_with(
    harness: &dyn SwitchboardHarness,
    profile: &Profile,
    warn: &mut dyn FnMut(String),
) -> Result<Option<u8>> {
    let terminals = super::service()?;
    let interpreter = CliSessionInterpreter::system();
    let locks = SpawnLocks::system()?;
    let path = login_shell_path();
    let guard = locks.acquire(&switchboard_key()?).ok();
    let live = terminals
        .snapshot()
        .ok()
        .is_some_and(|snapshot| live_any_switchboard(&interpreter, snapshot.sessions()).is_some());
    match here_step(guard.is_some(), live) {
        HereStep::Taken => Ok(None),
        HereStep::Become => {
            let window = std::env::var(KITTY_WINDOW_ENV)
                .ok()
                .filter(|window| !window.trim().is_empty())
                .with_context(|| {
                    format!("--here makes this kitty window the switchboard, but {KITTY_WINDOW_ENV} is not set; run it inside kitty")
                })?;
            let mut plan =
                LaunchPlan::system(harness, profile, &SpawnLedger::system()?, path, warn)?;
            let (model, _) = admitted_model(harness, &system_dispatch()?, &plan)?;
            plan.chords = harness.bind_chords(&interpreter, &plan, warn);
            let _chords = chords::ReleaseAtExit::of(&plan.chords);
            let launch = harness.here_launch(&plan, &model)?;
            prepare(harness, &plan, warn)?;
            // The window outlives the switchboard (a wrapper's shell), so its tag is removed
            // on exit; a kept tag makes the next chat in the window pass for the switchboard.
            // An interrupt or terminate signal therefore only ends claude, never this wait.
            qol_process::CancellationToken::install()
                .context("failed to hold off interrupts while the switchboard runs")?;
            tag_window(&tag_args(&window, harness.id()))?;
            chords::pass(&terminals, &plan.chords, warn);
            drop(guard);
            let detached = Detached::register(warn);
            let board_pane = harness
                .board_pane_launch(&plan, &model)
                .and_then(|pane| BoardPaneGuard::spawn(&window, &plan.cwd, &pane, warn));
            let program = resolve_program_in_env(&launch.program, &launch.env);
            let mut switchboard = Command::new(&program);
            qol_agent_homes::scrub_claude_session_env(&mut switchboard);
            let ran = switchboard
                .args(&launch.args)
                .envs(launch.env.iter().map(|(name, value)| (name, value)))
                .current_dir(&plan.cwd)
                .status()
                .with_context(|| format!("failed to run {}", harness.id()));
            drop(board_pane);
            drop(detached);
            if let Err(error) = tag_window(&untag_args(&window)) {
                warn(format!("the switchboard window kept its tag: {error:#}"));
            }
            Ok(Some(
                ran?.code()
                    .and_then(|code| u8::try_from(code).ok())
                    .unwrap_or(1),
            ))
        }
    }
}

struct BoardPaneGuard {
    kitten: PathBuf,
    pane_id: String,
}

impl BoardPaneGuard {
    fn spawn(
        window: &str,
        cwd: &Path,
        pane: &CliLaunchProgram,
        warn: &mut dyn FnMut(String),
    ) -> Option<Self> {
        let kitten = qol_terminal_sessions::kitty::locate_kitten()
            .unwrap_or_else(|| PathBuf::from("kitten"));
        let _ = Command::new(&kitten)
            .args([
                "@",
                "goto-layout",
                "--match",
                &format!("id:{window}"),
                "splits",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let program = resolve_program_in_env(&pane.program, &pane.env);
        let mut args: Vec<OsString> = vec![
            "@".into(),
            "launch".into(),
            "--type=window".into(),
            "--location=vsplit".into(),
            "--bias=42".into(),
            "--dont-take-focus".into(),
            "--match".into(),
            format!("id:{window}").into(),
            "--title=board".into(),
            "--cwd".into(),
            cwd.as_os_str().to_os_string(),
        ];
        for (key, value) in &pane.env {
            args.push("--env".into());
            args.push(format!("{key}={value}").into());
        }
        args.push("--".into());
        args.push(program.into_os_string());
        args.extend(pane.args.iter().map(OsString::from));
        let output = match Command::new(&kitten)
            .args(&args)
            .stdin(Stdio::null())
            .output()
        {
            Ok(output) => output,
            Err(error) => {
                warn(format!("failed to launch switchboard board pane: {error}"));
                return None;
            }
        };
        if !output.status.success() {
            warn(format!(
                "kitty could not open the switchboard board pane ({})",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
            return None;
        }
        let pane_id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if pane_id.is_empty() {
            return None;
        }
        Some(Self { kitten, pane_id })
    }
}

impl Drop for BoardPaneGuard {
    fn drop(&mut self) {
        let _ = Command::new(&self.kitten)
            .args([
                "@",
                "close-window",
                "--no-response",
                "--match",
                &format!("id:{}", self.pane_id),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

pub(super) fn resolve_program_in_env(program: &str, env: &[(String, String)]) -> PathBuf {
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.to_path_buf();
    }
    let path_value = env
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| OsString::from(value))
        .or_else(|| std::env::var_os("PATH"));
    if let Some(paths) = path_value {
        for dir in std::env::split_paths(&paths) {
            let direct = dir.join(program);
            if direct.is_file() {
                return direct;
            }
            let with_exe = direct.with_extension("exe");
            if with_exe.is_file() {
                return with_exe;
            }
        }
    }
    candidate.to_path_buf()
}

fn here_result(ran: Option<u8>) -> Result<Vec<String>> {
    match ran {
        None => bail!("a switchboard is already live, so this window started nothing"),
        Some(0) => Ok(Vec::new()),
        Some(code) => bail!("the switchboard exited {code}"),
    }
}

fn choose_here(
    default_harness: &'static dyn SwitchboardHarness,
    parsed: &SwitchboardArgs,
    warn: &mut dyn FnMut(String),
) -> Result<Vec<String>> {
    let stored = parsed.profile();
    let owner = harness::owner_of_model(&stored.model).map(|harness| harness.id());
    let mut offered = default_harness;
    let mut notice: Option<String> = None;
    loop {
        let Some(chosen) = chooser::choose_harness(offered, notice.as_deref())? else {
            return Ok(Vec::new());
        };
        let profile = resolve_profile_for_choice(chosen, &stored, owner);
        match here_with(chosen, &profile, warn) {
            Ok(ran) => return here_result(ran),
            Err(error) => {
                notice = Some(chooser::launch_failure(chosen.id(), &error));
                offered = chosen;
            }
        }
    }
}

pub(super) fn run(args: &[OsString], warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
    if let Some((hook, rest)) = args.split_first() {
        if hook == HOOK {
            return hooks::run(rest, warn);
        }
        if hook == auth::AUTH {
            return harness::active_for_env()?.auth(rest, warn);
        }
        if hook == commands::COMMANDS {
            return commands::run(rest);
        }
        if hook == update::UPDATE {
            return update::run(rest, warn);
        }
        if let Some(name) = hook.to_str() {
            if let Some(result) = harness::active_for_env()?.hook(name, rest, warn) {
                return result;
            }
        }
    }
    let parsed = parse_args(args)?;
    let path = login_shell_path();
    let default_harness =
        resolve_harness_for_profile(&parsed.profile(), parsed.model.is_some(), path.as_deref())?;
    if parsed.help {
        return Ok(vec![help_with(default_harness)]);
    }
    if parsed.here {
        if parsed.choose {
            return choose_here(default_harness, &parsed, warn);
        }
        let profile =
            resolve_profile_for_launch(default_harness, &parsed.profile(), parsed.model.is_some());
        return here_result(here_with(default_harness, &profile, warn)?);
    }
    let outcome = open_resolved(
        &parsed.profile(),
        parsed.model.is_some(),
        Some(parsed.surface.as_deref().unwrap_or(SWITCHBOARD_SURFACE)),
        warn,
    )?;
    Ok(vec![serde_json::to_string_pretty(&outcome)?])
}

pub(super) fn help() -> String {
    help_with(harness::active())
}

pub(in crate::switchboard) fn help_with(harness: &dyn SwitchboardHarness) -> String {
    harness.help()
}

pub(super) fn parse_args(args: &[OsString]) -> Result<SwitchboardArgs> {
    let mut parsed = SwitchboardArgs::default();
    let mut index = 0;
    while index < args.len() {
        let flag = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("switchboard arguments must be valid UTF-8"))?;
        match flag {
            "help" | "--help" | "-h" => {
                parsed.help = true;
                return Ok(parsed);
            }
            "--here" => parsed.here = true,
            "--choose" => parsed.choose = true,
            "--harness" => parsed.harness = Some(flag_value(args, &mut index, "--harness")?),
            "--model" => parsed.model = Some(flag_value(args, &mut index, "--model")?),
            "--effort" => parsed.effort = Some(flag_value(args, &mut index, "--effort")?),
            "--surface" => parsed.surface = Some(flag_value(args, &mut index, "--surface")?),
            other => bail!("unknown switchboard flag `{other}`\n\n{}", help()),
        }
        index += 1;
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    use qol_terminal_sessions::cli::CliToolId;
    use qol_terminal_sessions::{
        BackendId, SessionCapabilities, SessionId, SpawnIdentity, SpawnSurface,
    };

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn facts(native: &str, key: Option<&str>, foreground: &str) -> SessionFacts {
        SessionFacts {
            id: SessionId::new(BackendId::new("kitty").unwrap(), native).unwrap(),
            root_pid: 10,
            cwd: "/work".to_owned(),
            title: "Terminal".to_owned(),
            at_prompt: true,
            focused: false,
            reported_cmd: None,
            foreground_basenames: vec![foreground.to_owned()],
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::ALL,
            spawn_identity: key.map(|key| SpawnIdentity {
                key: SpawnKey::new(key).unwrap(),
                tool: CliToolId::new("claude").unwrap(),
                surface: SpawnSurface::Tab,
            }),
        }
    }

    #[test]
    fn the_login_path_is_the_last_path_line_of_the_shell_env() {
        let cases = [
            ("HOME=/h\nPATH=/a:/b\nUSER=u\n", Some("/a:/b")),
            ("welcome\nPATH=/rc-noise\nPATH=/a\n", Some("/a")),
            ("HOME=/h\nPATH=\n", None),
            ("HOME=/h\n", None),
        ];
        for (env, expected) in cases {
            assert_eq!(path_from_env(env).as_deref(), expected, "{env:?}");
        }
    }

    #[test]
    fn the_help_describes_forks_as_subagents_and_an_open_that_wakes_no_fork() {
        let text = help();
        assert!(
            text.contains("a Claude Code subagent inside this one chat"),
            "{text}"
        );
        assert!(text.contains("select it in the agent list"), "{text}");
        assert!(
            text.contains("a sub-fork's key is its parent fork's key, a dash and one word"),
            "{text}"
        );
        assert!(
            text.contains("its row there shows its key-name, such as session-lookup-bug"),
            "{text}"
        );
        assert!(
            text.contains("it hands the problem over with its fork_handoff tool"),
            "{text}"
        );
        assert!(
            text.contains("then the folder it works in, such as Git/qol-monorepo, then its friendly description"),
            "{text}"
        );
        assert!(text.contains("keeps a background hold"), "{text}");
        assert!(text.contains("leaves the list 30 seconds after"), "{text}");
        for needle in [
            "the fork board's fork_board tool",
            "The switchboard sets up both chords each time it starts",
            "takes out the chords it added when it exits, together with any an earlier switchboard could not take out; a Resident host keeps them",
            "send each chord on to the window keyed `switchboard` and to no other window",
            "files each fork's final report on the fork board",
            "Typing `qols board` or /board opens and closes it",
            "The switchboard always runs in Claude Code's fullscreen layout, whatever your own tui setting",
            "y sends the top question its recommended answer",
            "The pane takes the keys after ctrl+x tab",
            "move through with the arrows and set with Enter, from its next model call",
            "x closes the board",
            "the board opens again each time the switchboard starts",
            "the switchboard model reads only that sentence",
            "no model reads a report to tell whether its fork needs you",
            "each fork states it with its fork_needs tool in every turn",
            "A fork that ends a turn without stating it is held open once to do so and is filed under needs you when it still has not",
            "What a fork asked stays on the board until you write to that fork",
            "carries the word test after its name, also while it works on something else, until it states another need",
            "whether a fork waits comes from what it has running, not from its report",
            "A blue ◉ before its name marks a reply you have not read, until you write to the fork or open it",
            "a row without one keeps two spaces there so the names line up",
            "The fork the switchboard writes to has an amber ● there instead, and when another fork started it, each fork above it has an amber ◐.",
            "shows after its name how many, such as +4, and its state reads waits on N while N of them work or wait.",
            "so it never counts among the forks that need you while the fork that started it is on the board",
            "after /model the typeahead also offers the full model ids forks ran or were set to",
            "A fork reads waiting, there and on the fork board, while a pull request watcher or a gh run watch of its own runs",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        assert!(
            text.contains("starts a new, empty conversation, as a log begins again. The fork board keeps the rows of earlier switchboard conversations, and a fork whose session record is neither done nor stopped gets its row back when the board lost it, so each unfinished fork"),
            "{text}"
        );
        assert!(
            text.contains("keeps the system prompt it started with"),
            "{text}"
        );
        for needle in [
            "A fork that was mid-turn is told to continue instead, so its model runs and it carries on from where the closing switchboard stopped it",
            "The plugin answers the message that only puts a fork back itself, so the fork starts its hold",
            "a fork that is done, that you dismissed, that was stopped and has only its record left, or that the agent list still holds gets nothing",
            "could not be told to continue reads stopped mid-turn on its line, and once no fork needs you the details show it until you press its continue",
            "A sub-fork comes back with the fork that started it when it, or a sub-fork under it, still asks that fork something or was mid-turn",
            "not when the only thing it was told is that closing the switchboard stopped its background commands",
            "A sub-fork that was mid-turn and could not be told sits under its parent's line, whose details say how many of its sub-forks stopped",
            "Above a rule over that list, titled `─── forks  N` with N the forks listed, the board details one fork: the fork you write to, or with none picked the fork that needs you",
            "The model, effort, folder and tokens show only there, never on the fork lines.",
            "such as /model haiku max, or /effort and a level",
            "or a full model id that sessions.toml admits, such as /model claude-opus-5-5",
            "A fork whose model you did not pick runs the newest version of its model",
            "/clear while you write to a fork or have it open empties that fork's conversation alone",
            "/clear with no fork picked clears the switchboard's own conversation and keeps every fork on the board",
            "Opening a fork the agent list no longer holds sends it one short message to start its hold",
            "is logged as a row in the chat, which the model never reads",
            "files a merged result on the fork board without waking the fork",
            "`qol-cli-sessions fork-watch`), so closing the switchboard stops none",
            "open with no watcher, or merged with its merge commit",
            "A stopped fork stays stopped until a message is sent to it",
            "continues that fork's own conversation under a new agent id (`qol-cli-sessions sessions switchboard adopt` copies it)",
            "otherwise the switchboard continues it as a fork with your words",
            "A conversation you resume yourself with /resume keeps the system prompt it started with",
            "a hook hands it the current switchboard instructions when it resumes, and again after a compaction, without spending a turn",
            "brings that fork's conversation into the current one, so the fork resumes with its whole history and never a new fork that reads a transcript",
            "the board keeps the rows of earlier switchboard conversations",
            "its row keeps its last report, its state and the time it last reported, and no model runs",
            "when Claude Code cannot read a fork back, as before the fork has run in this conversation, the newest messages come from its transcript on disk",
            "While that fork works, its conversation ends with what it did this turn: a line that counts its actions by kind",
            "the three actions before the current one, and a working line that names the current one.",
            "bringing it into a new conversation links the file instead of copying it, and each open folds earlier copies into that one file in the background",
            "closes the fork you write to or have open together with the sub-forks it started",
            "or has a sub-fork that does, stays open until you run it again within ten seconds",
            "A fork works only on its own task: it never passes your words or reports between forks",
            "with SendMessage messages only the forks it started and the fork that started it (the plugin refuses any other SendMessage)",
            "session_send sends a fork's own words to any of them",
            "hands a fork the messages addressed to it within seconds as `[qol session] Message from <key>: <text>`",
            "which the fork board does not file, so its last report stays",
            "continues as a fork whose view shows that session's own conversation since its last compaction, where it waits for you with that history and replies only Ready until you type to it",
            "`qol-cli-sessions sessions switchboard adopt --transcript`",
            "a transcript with no answered prompt in it is refused",
            "the plugin's resume_session tool",
            "session_fork opens a terminal only when you ask for one or for another tool",
        ] {
            assert!(text.contains(needle), "{needle}: {text}");
        }
        assert!(
            !text.contains("a separate terminal or another tool still starts with session_fork"),
            "{text}"
        );
        assert!(
            text.contains("The qol-switchboard plugin, which the switchboard writes to the `plugin` folder in its own folder and loads with --plugin-dir, starts each fork in its project folder"),
            "{text}"
        );
        assert!(
            text.contains("whether a terminal, the tray or the launcher opens it; a terminal's CLAUDE_CONFIG_DIR changes nothing"),
            "{text}"
        );
        assert!(!text.contains("It starts blank"), "{text}");
        assert!(!text.contains("never resumed"), "{text}");
        for retired in [
            "resumes the newest switchboard conversation",
            "It brings back every fork that was working or waiting",
            "costs each of those forks one short turn",
            "sends no fork anything",
            "so opening it costs no turn",
        ] {
            assert!(!text.contains(retired), "{retired}");
        }
    }

    #[test]
    fn the_mcp_server_is_this_exe_when_it_is_cli_sessions_else_the_installed_plugin() {
        let installed = PathBuf::from("/plugins/qol-cli-sessions/qol-cli-sessions");
        let dev = PathBuf::from("/target/debug/qol-cli-sessions");
        assert_eq!(
            mcp_program(Some(installed.clone()), Some(dev.clone())).unwrap(),
            dev
        );
        assert_eq!(
            mcp_program(Some(installed.clone()), Some(PathBuf::from("/usr/bin/qol"))).unwrap(),
            installed
        );
        assert_eq!(mcp_program(None, Some(dev.clone())).unwrap(), dev);
        let error = mcp_program(None, Some(PathBuf::from("/usr/bin/qol")))
            .unwrap_err()
            .to_string();
        assert!(error.contains("install CLI Sessions"), "{error}");
        assert!(mcp_program(None, None).is_err());
    }

    #[test]
    fn open_focuses_a_live_switchboard_launches_when_none_and_starts_kitty_without_one() {
        let active = harness::active();
        let interpreter = CliSessionInterpreter::system();
        let live = [
            facts("1", None, "bash"),
            facts("2", Some("switchboard"), "claude"),
        ];
        assert_eq!(
            open_step(active, &interpreter, Some(&live)),
            OpenStep::Focus(&live[1])
        );

        let stale = [facts("3", Some("switchboard"), "bash")];
        assert_eq!(
            open_step(active, &interpreter, Some(&stale)),
            OpenStep::Launch,
            "a tagged window whose claude exited is not a live switchboard"
        );
        let others = [facts("4", Some("lane-1"), "claude")];
        assert_eq!(
            open_step(active, &interpreter, Some(&others)),
            OpenStep::Launch
        );

        assert_eq!(
            open_step(active, &interpreter, Some(&[])),
            OpenStep::StartKitty
        );
        assert_eq!(open_step(active, &interpreter, None), OpenStep::StartKitty);
    }

    #[test]
    fn here_becomes_the_switchboard_only_with_the_lock_and_none_live() {
        assert_eq!(here_step(true, false), HereStep::Become);
        assert_eq!(here_step(true, true), HereStep::Taken);
        assert_eq!(here_step(false, false), HereStep::Taken);
        assert_eq!(here_step(false, true), HereStep::Taken);
    }

    #[test]
    fn here_tags_the_window_with_the_identity_terminal_sessions_reads() {
        assert_eq!(
            tag_args("42", harness::active().id()),
            [
                "@",
                "set-user-vars",
                "--match",
                "id:42",
                "qol_session_key=switchboard",
                "qol_session_tool=claude",
                "qol_session_surface=tab",
            ]
        );
    }

    #[test]
    fn here_untags_the_window_when_the_switchboard_exits() {
        assert_eq!(
            untag_args("42"),
            [
                "@",
                "set-user-vars",
                "--match",
                "id:42",
                "qol_session_key",
                "qol_session_tool",
                "qol_session_surface",
            ]
        );
    }

    #[test]
    fn a_started_kitty_runs_this_exe_as_the_switchboard_here() {
        let args = start_kitty_args(Path::new("/bin/qol-cli-sessions"), &Profile::default());
        assert_eq!(
            args,
            [
                "--detach",
                "--",
                "/bin/qol-cli-sessions",
                "sessions",
                "switchboard",
                "--here",
                "--model",
                DEFAULT_MODEL,
                "--effort",
                DEFAULT_EFFORT,
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn the_reserved_key_is_refused_and_every_other_key_passes() {
        let error = refuse_reserved_key("switchboard").unwrap_err().to_string();
        assert!(error.contains("reserved for the switchboard"), "{error}");
        refuse_reserved_key("lane-1").unwrap();
        refuse_reserved_key("switchboard-2").unwrap();
    }

    #[test]
    fn switchboard_args_default_to_the_profile_and_refuse_unknown_flags() {
        let parsed = parse_args(&args(&[])).unwrap();
        assert_eq!(parsed.profile(), Profile::default());
        assert!(!parsed.here);

        let parsed = parse_args(&args(&[
            "--here",
            "--harness",
            "pi",
            "--model",
            "deepseek-flash",
            "--effort",
            "medium",
        ]))
        .unwrap();
        assert!(parsed.here);
        assert_eq!(
            parsed.profile(),
            Profile {
                harness: Some("pi".to_owned()),
                model: "deepseek-flash".to_owned(),
                effort: "medium".to_owned(),
            }
        );

        let parsed =
            parse_args(&args(&["--here", "--model", "opus", "--effort", "medium"])).unwrap();
        assert!(parsed.here);
        assert_eq!(
            parsed.profile(),
            Profile {
                harness: None,
                model: "opus".to_owned(),
                effort: "medium".to_owned(),
            }
        );

        let error = parse_args(&args(&["--cwd", "/work"]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--cwd"), "{error}");
    }

    #[test]
    fn resolve_program_in_env_finds_binary_from_child_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("pi");
        std::fs::write(&bin, "#!/bin/sh\n").unwrap();
        let env = vec![("PATH".to_owned(), dir.path().to_string_lossy().into_owned())];
        assert_eq!(resolve_program_in_env("pi", &env), bin);
    }

    #[test]
    fn chooser_launch_args_omit_model_so_chosen_harness_uses_its_own_default() {
        let args = chooser_launch_args(&Profile::default());
        assert!(!args.iter().any(|arg| arg == "--model"));
        let parsed = parse_args(
            &args[2..]
                .iter()
                .map(OsString::from)
                .collect::<Vec<OsString>>(),
        )
        .unwrap();
        assert!(parsed.here);
        assert!(parsed.choose);
        assert_eq!(parsed.model, None);
        let pi = harness::by_id("pi").unwrap();
        let resolved = resolve_profile_for_launch(pi, &parsed.profile(), parsed.model.is_some());
        assert_eq!(resolved.harness.as_deref(), Some("pi"));
        assert_ne!(resolved.model, DEFAULT_MODEL);
    }

    #[test]
    fn chooser_launch_args_carry_a_stored_model_and_effort_to_the_tab() {
        let args = chooser_launch_args(&Profile {
            harness: None,
            model: "claude-opus-5-5".to_owned(),
            effort: "max".to_owned(),
        });
        let parsed = parse_args(
            &args[2..]
                .iter()
                .map(OsString::from)
                .collect::<Vec<OsString>>(),
        )
        .unwrap();
        assert!(parsed.choose);
        assert_eq!(parsed.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(parsed.effort.as_deref(), Some("max"));
    }

    #[test]
    fn a_chooser_pick_takes_the_stored_profile_only_when_its_model_is_its_own() {
        let stored = Profile {
            harness: None,
            model: "claude-opus-5-5".to_owned(),
            effort: "max".to_owned(),
        };
        let claude = harness::by_id("claude").unwrap();
        let pi = harness::by_id("pi").unwrap();
        assert_eq!(
            resolve_profile_for_choice(claude, &stored, Some("claude")),
            Profile {
                harness: Some("claude".to_owned()),
                model: "claude-opus-5-5".to_owned(),
                effort: "max".to_owned(),
            }
        );
        let other = resolve_profile_for_choice(pi, &stored, Some("claude"));
        assert_eq!(other.harness.as_deref(), Some("pi"));
        assert_eq!(other.model, pi.resolved_default_model());
        assert_eq!(other.effort, pi.default_effort());
        let unowned = resolve_profile_for_choice(claude, &stored, None);
        assert_eq!(unowned.model, claude.resolved_default_model());
        assert_eq!(unowned.effort, claude.default_effort());
        let effort_only = Profile {
            effort: "max".to_owned(),
            ..Profile::default()
        };
        let kept = resolve_profile_for_choice(claude, &effort_only, Some("claude"));
        assert_eq!(kept.model, DEFAULT_MODEL);
        assert_eq!(kept.effort, "max");
    }
}
