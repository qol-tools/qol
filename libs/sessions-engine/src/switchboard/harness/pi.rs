use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use qol_agent_homes::{AgentHome, Harness, Registry};
use qol_terminal_sessions::cli::{
    launch_flags, CliLaunchProgram, CliSessionInterpreter, CliToolId,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::super::accounts::{ACCOUNTS, NEW_FORKS_ACCOUNT};
use super::super::adopt::ADOPT;
use super::super::agents::{admit_for, admitted_models_for};
use super::super::chords;
use super::super::commands::CommandNode;
use super::super::context::{parts_with_layout, ContextLayout};
use super::super::hooks::{admit_model_hook_for, ADMIT_MODEL, FORK_CONTEXT};
use super::super::pi_plugin;
use super::super::rows;
use super::super::{
    marks_dir, paths, LaunchPlan, CLI_SESSIONS_BINARY, DEFAULT_EFFORT, PAGES_ENV, SWITCHBOARD_KEY,
};
use super::{ForkDefaults, Home, Launch, SwitchboardHarness, HARNESS_ENV};
use crate::contract::SWITCHBOARD_TOOLS;

const TOOL: &str = "pi";
const FALLBACK_DEFAULT_MODEL: &str = "deepseek-flash";
const ROLE_FILE: &str = "pi-role.md";
const SESSIONS_DIR: &str = "pi-sessions";
const RETIRED_WAKE_FILE: &str = "wake.json";
const ROLE_REVISION_PREFIX: &str = "Switchboard role revision ";
const DEFAULT_HOME_ID: &str = "default";
const AUTH_COMMAND: &str = "auth";
const PI_HOME_ENV: &str = "PI_CODING_AGENT_DIR";
const PI_CONTEXT_LAYOUT: ContextLayout<'_> = ContextLayout {
    instruction_files: &["AGENTS.md", "CLAUDE.md"],
    memory_dir: None,
};

const CLI_SESSIONS_ENV: &str = "QOL_CLI_SESSIONS";
const SWITCHBOARD_DIR_ENV: &str = "QOL_SWITCHBOARD_DIR";
const PROJECTS_ENV: &str = "QOL_SWITCHBOARD_PROJECTS";
const WATCHES_ENV: &str = "QOL_SWITCHBOARD_WATCHES";
const KNOCKS_ENV: &str = "QOL_SWITCHBOARD_KNOCKS";
const STATE_LOOKS_ENV: &str = "QOL_SWITCHBOARD_STATE_LOOKS";
const MARKS_ENV: &str = "QOL_SWITCHBOARD_MARKS";
const MODELS_ENV: &str = "QOL_SWITCHBOARD_MODELS";
const CHORDS_ENV: &str = "QOL_SWITCHBOARD_CHORDS";
const MODEL_ENV: &str = "QOL_SWITCHBOARD_MODEL";
const EFFORT_ENV: &str = "QOL_SWITCHBOARD_EFFORT";

const HOOK_NAMES: &[&str] = &[
    ADMIT_MODEL,
    FORK_CONTEXT,
    ACCOUNTS,
    NEW_FORKS_ACCOUNT,
    ADOPT,
    chords::RELEASE,
];

const SWITCHBOARD_ROLE: &str = concat!(
    "You are the switchboard: the user's one control chat for their work, running in Pi, and the only terminal the user keeps open because every other task runs as an interactive fork managed by the Pi switchboard extension. ",
    "Your only job is starting forks with fork_start, sending messages or answers to forks with fork_send, checking forks with fork_board, closing forks with fork_stop, bringing closed or terminal conversations back as forks with resume_session, and listing, closing and messaging standalone terminal sessions with the sessions MCP tools (",
    "sessions_list, sessions_closed, session_records, session_fork, session_reopen, session_close, session_remote_control, session_send, session_inbox, session_board). ",
    "Never call session_page yourself: session_page is for forks to publish interactive step or test checklists on the board. You have no file, shell or edit tools and never investigate, explain or discuss the details of any fork's or session's work yourself. ",
    "When the user describes new work or asks anything that needs investigation, call fork_start immediately with key_name (lowercase hyphenated, <= 24 chars, named after the umbrella topic such as `session-lookup-bug`, never after a single symptom), friendly (3-6 plain words), project (absolute project folder path from the recent projects list or the user's words), and prompt (the user's own words plus any user constraints). Pass model or effort only when the user names one. Reply with only `Started <key-name>.`. ",
    "When what the user describes continues, changes or adds to the work of an open fork, never start a new fork: pass the user's words to that fork with fork_send so one piece of work stays with one fork and one pull request. Never add push, pull request or merge conditions of your own. ",
    "A fork owns its delivery: in a qol-tools repository it works in a worktree, pushes its branch and opens a pull request with auto-merge armed (or draft when waiting on design approval). ",
    "Read a fork's report with fork_board only when the user asks or you need it to act; never restate or summarize a report, and when a fork needs user input pass the user's answer with fork_send. ",
    "When the user asks what is running or new, call fork_board and answer with one short line per working/waiting/asking fork, then call sessions_list and add one line per standalone non-fork terminal session. ",
    "When the user asks to resume or continue a closed or live session, call resume_session with its key_name/transcript/cwd (and continue or prompt only when asked); reply only `Resumed <key-name>.`. Call session_fork only when the user explicitly asks for a standalone terminal tab or another tool. Call fork_accounts when the user asks about or switches accounts. Keep every reply to one short line."
);

pub(in crate::switchboard) struct Pi;

impl SwitchboardHarness for Pi {
    fn id(&self) -> &'static str {
        TOOL
    }

    fn default_model(&self) -> &'static str {
        FALLBACK_DEFAULT_MODEL
    }

    fn default_effort(&self) -> &'static str {
        DEFAULT_EFFORT
    }

    fn resolved_default_model(&self) -> String {
        resolved_default_model_from_policy().unwrap_or_else(|| FALLBACK_DEFAULT_MODEL.to_owned())
    }

    fn model_options(&self) -> Vec<String> {
        let mut models = match (
            crate::spawn::config_launch_defaults(),
            crate::spawn::config_dispatch_policy(),
        ) {
            (Ok(defaults), Ok(policy)) => admitted_models_for(TOOL, &[], &defaults, &policy),
            _ => Vec::new(),
        };
        if models.is_empty() {
            models.push(FALLBACK_DEFAULT_MODEL.to_owned());
        }
        models
    }

    fn effort_options(&self, model: &str) -> Vec<(&'static str, &'static str)> {
        let lower = model.trim().to_ascii_lowercase();
        if lower.contains("flash") || lower.contains("mini") || lower.contains("haiku") {
            return vec![
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
                ("xhigh", "Extra high"),
            ];
        }
        vec![
            ("low", "Low"),
            ("medium", "Medium"),
            ("high", "High"),
            ("xhigh", "Extra high"),
            ("max", "Max"),
        ]
    }

    fn fork_defaults(&self, warn: &mut dyn FnMut(String)) -> ForkDefaults {
        match (
            crate::spawn::config_launch_defaults(),
            crate::spawn::config_dispatch_policy(),
        ) {
            (Ok(defaults), Ok(policy)) => {
                let model = defaults
                    .alias(defaults.fork_model.clone())
                    .filter(|model| admit_for(TOOL, &[], model, &defaults, &policy).is_ok());
                let effort = defaults.alias(defaults.fork_effort.clone());
                let models = admitted_models_for(TOOL, &[], &defaults, &policy);
                ForkDefaults {
                    model,
                    effort,
                    models,
                }
            }
            (defaults, policy) => {
                for error in [defaults.err(), policy.err()].into_iter().flatten() {
                    warn(format!("forks use the default model: {error:#}"));
                }
                ForkDefaults::default()
            }
        }
    }

    fn home(&self, _cwd: &Path, warn: &mut dyn FnMut(String)) -> Result<Home> {
        let registry = Registry::load();
        if let Some(error) = registry.load_error() {
            warn(format!("agent-homes registry is unreadable: {error}"));
        }
        let selected = registry.current(Harness::Pi);
        let default = registry.default_for(Harness::Pi);
        let explicit =
            (selected.path != default.path || selected.shared).then(|| selected.path.clone());
        Ok(Home {
            home: selected.path,
            explicit,
        })
    }

    fn launch(&self, plan: &LaunchPlan) -> Result<Launch> {
        Ok(Launch {
            tool: TOOL.to_owned(),
            profile_args: profile_args(plan),
            env: pi_env(plan),
            explicit_home: plan.home.explicit.clone(),
        })
    }

    fn here_launch(&self, plan: &LaunchPlan, model: &str) -> Result<CliLaunchProgram> {
        let tool = CliToolId::new(TOOL.to_owned())
            .map_err(|error| anyhow!("invalid tool `{TOOL}`: {error}"))?;
        let mut args = launch_flags::launch_flags(&tool, Some(model), Some(&plan.effort))?;
        args.extend(profile_args(plan));
        let mut launch = CliLaunchProgram::new(TOOL);
        launch.args = args;
        launch.env = pi_env(plan);
        if let Some(explicit) = &plan.home.explicit {
            launch.env.push((
                PI_HOME_ENV.to_owned(),
                explicit.to_string_lossy().into_owned(),
            ));
        }
        Ok(launch)
    }

    fn board_pane_launch(&self, plan: &LaunchPlan, model: &str) -> Option<CliLaunchProgram> {
        let mut launch = CliLaunchProgram::new("node");
        launch.args = vec![
            "--experimental-strip-types".to_owned(),
            pi_plugin::board_pane(&plan.cwd)
                .to_string_lossy()
                .into_owned(),
        ];
        launch.env = pi_env(plan);
        launch.env.push((MODEL_ENV.to_owned(), model.to_owned()));
        launch
            .env
            .push((EFFORT_ENV.to_owned(), plan.effort.clone()));
        Some(launch)
    }

    fn role(&self, projects: &[String]) -> String {
        role(projects)
    }

    fn role_revision(&self) -> String {
        role_revision()
    }

    fn prepare(&self, plan: &LaunchPlan, warn: &mut dyn FnMut(String)) -> Result<()> {
        write_role_file(&plan.cwd, &plan.projects)?;
        pi_plugin::write(&pi_plugin::dir(&plan.cwd))?;
        fs::create_dir_all(sessions_dir(&plan.cwd))?;
        let retired = plan.cwd.join(RETIRED_WAKE_FILE);
        match fs::remove_file(&retired) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => warn(format!(
                "failed to remove the retired {}: {error}",
                retired.display()
            )),
        }
        Ok(())
    }

    fn bind_chords(
        &self,
        _interpreter: &CliSessionInterpreter,
        _plan: &LaunchPlan,
        _warn: &mut dyn FnMut(String),
    ) -> chords::Bound {
        chords::runtime_only()
    }

    fn hook_names(&self) -> &'static [&'static str] {
        HOOK_NAMES
    }

    fn hook(
        &self,
        name: &str,
        args: &[OsString],
        warn: &mut dyn FnMut(String),
    ) -> Option<Result<Vec<String>>> {
        Some(match name {
            ADMIT_MODEL => model_id(args).and_then(|model| admit_model_hook_for(TOOL, &[], model)),
            FORK_CONTEXT => fork_context_hook(args),
            ACCOUNTS => accounts_hook(args),
            NEW_FORKS_ACCOUNT => new_forks_account_hook(args),
            ADOPT => adopt_hook(args),
            chords::RELEASE => chords::run_release(args, warn).map(|()| Vec::new()),
            _ => return None,
        })
    }

    fn auth(&self, args: &[OsString], _warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
        auth_command(args)
    }

    fn command_tree(&self) -> (Option<String>, Vec<CommandNode>) {
        let profiles = listed_homes();
        let active = current_home_label(&profiles);
        let providers = profiles
            .iter()
            .find(|profile| profile.current)
            .map(|profile| profile.providers.join(", "))
            .unwrap_or_default();
        let status = if providers.is_empty() {
            format!("{TOOL} · {active}")
        } else {
            format!("{TOOL} · {active} · {providers}")
        };
        let auth_children = profiles
            .into_iter()
            .map(|profile| CommandNode {
                name: profile.name,
                about: if profile.providers.is_empty() {
                    profile.path.display().to_string()
                } else {
                    format!(
                        "{} ({})",
                        profile.path.display(),
                        profile.providers.join(", ")
                    )
                },
                current: profile.current,
                children: Vec::new(),
            })
            .collect();
        let tree = vec![CommandNode {
            name: AUTH_COMMAND.to_owned(),
            about: "List Pi agent homes and configured providers".to_owned(),
            current: false,
            children: auth_children,
        }];
        (Some(status), tree)
    }

    fn help(&self) -> String {
        help()
    }

    fn stale_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Vec<String> {
        pi_plugin::stale(&pi_plugin::dir(dir))
            .into_iter()
            .map(|relative| format!("pi-extension/{relative}"))
            .collect()
    }

    fn write_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Result<()> {
        pi_plugin::write(&pi_plugin::dir(dir))?;
        Ok(())
    }
}

fn resolved_default_model_from_policy() -> Option<String> {
    let defaults = crate::spawn::config_launch_defaults().ok()?;
    let policy = crate::spawn::config_dispatch_policy().ok()?;
    if let Some(spawn_model) = defaults
        .alias(policy.default_model.clone())
        .filter(|model| admit_for(TOOL, &[], model, &defaults, &policy).is_ok())
    {
        return Some(spawn_model);
    }
    admitted_models_for(TOOL, &[], &defaults, &policy)
        .into_iter()
        .next()
}

pub(in crate::switchboard) fn sessions_dir(cwd: &Path) -> PathBuf {
    cwd.join(SESSIONS_DIR)
}

pub(in crate::switchboard) fn role_file(cwd: &Path) -> PathBuf {
    cwd.join(ROLE_FILE)
}

fn write_role_file(cwd: &Path, projects: &[String]) -> Result<()> {
    fs::create_dir_all(cwd)?;
    fs::write(role_file(cwd), role(projects))?;
    Ok(())
}

pub(in crate::switchboard) fn profile_args(plan: &LaunchPlan) -> Vec<String> {
    vec![
        "--tui-mode".to_owned(),
        "fullscreen".to_owned(),
        "--no-builtin-tools".to_owned(),
        "--append-system-prompt".to_owned(),
        role_file(&plan.cwd).to_string_lossy().into_owned(),
        "--extension".to_owned(),
        pi_plugin::entry(&plan.cwd).to_string_lossy().into_owned(),
        "--session-dir".to_owned(),
        sessions_dir(&plan.cwd).to_string_lossy().into_owned(),
    ]
}

fn pi_env(plan: &LaunchPlan) -> Vec<(String, String)> {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let mut env = Vec::new();
    if let Some(path) = &plan.path {
        env.push(("PATH".to_owned(), path.clone()));
    }
    env.extend([
        (HARNESS_ENV.to_owned(), TOOL.to_owned()),
        (CLI_SESSIONS_ENV.to_owned(), text(&plan.mcp_program)),
        (SWITCHBOARD_DIR_ENV.to_owned(), text(&plan.cwd)),
        (
            PROJECTS_ENV.to_owned(),
            serde_json::json!(plan.projects).to_string(),
        ),
        (STATE_LOOKS_ENV.to_owned(), rows::state_looks()),
        (MARKS_ENV.to_owned(), text(&marks_dir(&plan.cwd))),
        (
            MODELS_ENV.to_owned(),
            serde_json::json!(plan.admitted_models).to_string(),
        ),
        (CHORDS_ENV.to_owned(), plan.chords.handoff()),
    ]);
    if let Some(watches) = &plan.watches {
        env.push((WATCHES_ENV.to_owned(), text(watches)));
    }
    if let Some(knocks) = &plan.knocks {
        env.push((KNOCKS_ENV.to_owned(), text(knocks)));
    }
    if let Some(pages) = &plan.pages {
        env.push((PAGES_ENV.to_owned(), text(pages)));
    }
    env
}

fn role_revision() -> String {
    let digest = Sha256::digest(SWITCHBOARD_ROLE.as_bytes());
    format!("{ROLE_REVISION_PREFIX}{digest:x}.")
}

fn role(projects: &[String]) -> String {
    let revision = role_revision();
    let list = projects
        .iter()
        .filter(|project| !project.chars().any(char::is_control))
        .map(|project| format!("- {project}"))
        .collect::<Vec<_>>();
    if list.is_empty() {
        return format!("{SWITCHBOARD_ROLE}\n\n{revision}");
    }
    format!(
        "{SWITCHBOARD_ROLE}\n\nThe user's recent project folders, newest first. Use one as `project` for new forks unless the user names another:\n{}\n\n{revision}",
        list.join("\n")
    )
}

fn model_id(args: &[OsString]) -> Result<&str> {
    args.first()
        .and_then(|arg| arg.to_str())
        .ok_or_else(|| anyhow!("{ADMIT_MODEL} takes a model id"))
}

fn fork_context_hook(args: &[OsString]) -> Result<Vec<String>> {
    let project = args
        .first()
        .and_then(|arg| arg.to_str())
        .map(Path::new)
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("{FORK_CONTEXT} takes a project directory path"))?;
    let parts = parts_with_layout(
        project,
        &PI_CONTEXT_LAYOUT,
        paths::switchboard_dir().as_deref(),
    );
    if let Some(index_arg) = args.get(1).and_then(|arg| arg.to_str()) {
        let index: usize = index_arg
            .parse()
            .with_context(|| format!("invalid context part `{index_arg}`"))?;
        return Ok(parts.get(index).cloned().into_iter().collect());
    }
    let combined = parts.join("\n\n");
    Ok(vec![
        json!({ "parts": parts, "combined": combined }).to_string()
    ])
}

struct HomeSummary {
    name: String,
    path: PathBuf,
    current: bool,
    shared: bool,
    providers: Vec<String>,
}

fn home_label(home: &AgentHome, default_home: &AgentHome) -> String {
    if home.path == default_home.path {
        return DEFAULT_HOME_ID.to_owned();
    }
    home.path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(home.id.as_str())
        .to_owned()
}

fn read_auth_providers(home_dir: &Path) -> Vec<String> {
    let auth_path = home_dir.join("auth.json");
    let Ok(raw) = fs::read_to_string(auth_path) else {
        return Vec::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    map.keys().cloned().collect()
}

fn listed_homes() -> Vec<HomeSummary> {
    let registry = Registry::load();
    let current = registry.current(Harness::Pi);
    let default_home = registry.default_for(Harness::Pi);
    let mut seen = BTreeSet::new();
    let mut list = Vec::new();
    for home in registry
        .homes()
        .iter()
        .filter(|home| home.harness == Harness::Pi)
    {
        if seen.insert(home.path.clone()) {
            list.push(HomeSummary {
                name: home_label(home, default_home),
                path: home.path.clone(),
                current: home.path == current.path,
                shared: home.shared,
                providers: read_auth_providers(&home.path),
            });
        }
    }
    if seen.insert(current.path.clone()) {
        list.push(HomeSummary {
            name: home_label(&current, default_home),
            path: current.path.clone(),
            current: true,
            shared: current.shared,
            providers: read_auth_providers(&current.path),
        });
    }
    list
}

fn current_home_label(profiles: &[HomeSummary]) -> String {
    profiles
        .iter()
        .find(|profile| profile.current)
        .map(|profile| profile.name.clone())
        .unwrap_or_else(|| DEFAULT_HOME_ID.to_owned())
}

fn accounts_hook(args: &[OsString]) -> Result<Vec<String>> {
    if !args.is_empty() {
        bail!("usage: qol sessions switchboard hook {ACCOUNTS}");
    }
    let profiles: Vec<Value> = listed_homes()
        .into_iter()
        .map(|profile| {
            json!({
                "name": profile.name,
                "path": profile.path,
                "current": profile.current,
                "providers": profile.providers,
            })
        })
        .collect();
    let forks = current_home_label(&listed_homes());
    Ok(vec![json!({
        "harness": TOOL,
        "forks": forks,
        "accounts": profiles,
    })
    .to_string()])
}

fn new_forks_account_hook(args: &[OsString]) -> Result<Vec<String>> {
    let requested = args
        .first()
        .and_then(|arg| arg.to_str())
        .ok_or_else(|| anyhow!("{NEW_FORKS_ACCOUNT} requires an account or home name"))?;
    let profiles = listed_homes();
    let matched = profiles
        .iter()
        .find(|profile| profile.name == requested)
        .ok_or_else(|| anyhow!("unknown Pi profile `{requested}`"))?;
    Ok(vec![json!({
        "harness": TOOL,
        "forks": matched.name,
        "path": matched.path,
        "note": "Pi fork processes share provider credentials configured in auth.json for this Pi agent home."
    })
    .to_string()])
}

fn auth_command(args: &[OsString]) -> Result<Vec<String>> {
    let list_only = match args {
        [] => true,
        [only] if only == "--list" => true,
        _ => false,
    };
    let profiles = listed_homes();
    if list_only {
        let rows: Vec<Value> = profiles
            .into_iter()
            .map(|profile| {
                json!({
                    "name": profile.name,
                    "path": profile.path,
                    "current": profile.current,
                    "shared": profile.shared,
                    "providers": profile.providers,
                })
            })
            .collect();
        return Ok(vec![
            json!({ "harness": TOOL, "profiles": rows }).to_string()
        ]);
    }
    if let [profile_arg] = args {
        let requested = profile_arg
            .to_str()
            .ok_or_else(|| anyhow!("profile name must be valid UTF-8"))?;
        if let Some(found) = profiles.iter().find(|profile| profile.name == requested) {
            return Ok(vec![json!({
                "harness": TOOL,
                "selected": found.name,
                "path": found.path,
                "providers": found.providers,
            })
            .to_string()]);
        }
        bail!("unknown Pi profile `{requested}`");
    }
    bail!("usage: qol sessions switchboard auth [--list | <profile>]")
}

struct AdoptArgs {
    transcript: PathBuf,
    dest: PathBuf,
    cwd: PathBuf,
    id: Option<String>,
    name: Option<String>,
}

fn parse_adopt_args(args: &[OsString]) -> Result<AdoptArgs> {
    let mut transcript = None;
    let mut dest = None;
    let mut cwd = None;
    let mut id = None;
    let mut name = None;
    let mut index = 0;
    while index < args.len() {
        let flag = args[index]
            .to_str()
            .ok_or_else(|| anyhow!("adopt arguments must be valid UTF-8"))?;
        let next = |idx: &mut usize| -> Result<String> {
            *idx += 1;
            args.get(*idx)
                .and_then(|v| v.to_str())
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("{flag} requires a value"))
        };
        match flag {
            "--transcript" => transcript = Some(PathBuf::from(next(&mut index)?)),
            "--dest" => dest = Some(PathBuf::from(next(&mut index)?)),
            "--cwd" => cwd = Some(PathBuf::from(next(&mut index)?)),
            "--id" => id = Some(next(&mut index)?),
            "--name" => name = Some(next(&mut index)?),
            other => bail!("unknown adopt flag `{other}`"),
        }
        index += 1;
    }
    let transcript = transcript.ok_or_else(|| anyhow!("adopt requires --transcript"))?;
    let dest = dest.ok_or_else(|| anyhow!("adopt requires --dest"))?;
    let cwd = cwd.unwrap_or_else(|| paths::switchboard_dir().unwrap_or_else(|| PathBuf::from(".")));
    Ok(AdoptArgs {
        transcript,
        dest,
        cwd,
        id,
        name,
    })
}

fn adopt_hook(args: &[OsString]) -> Result<Vec<String>> {
    let parsed = parse_adopt_args(args)?;
    let count = convert_transcript_to_pi_session(
        &parsed.transcript,
        &parsed.dest,
        &parsed.cwd,
        parsed.id.as_deref(),
        parsed.name.as_deref(),
    )?;
    Ok(vec![json!({
        "dest": parsed.dest,
        "messages": count,
    })
    .to_string()])
}

pub(super) fn convert_transcript_to_pi_session(
    transcript: &Path,
    dest: &Path,
    cwd: &Path,
    session_id: Option<&str>,
    name: Option<&str>,
) -> Result<usize> {
    let file = File::open(transcript)
        .with_context(|| format!("failed to open transcript {}", transcript.display()))?;
    let lines: Vec<String> = BufReader::new(file)
        .lines()
        .collect::<std::io::Result<_>>()?;
    if lines.is_empty() {
        bail!("transcript {} is empty", transcript.display());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let is_pi_transcript = lines
        .first()
        .and_then(|first| serde_json::from_str::<Value>(first).ok())
        .is_some_and(|val| val["type"].as_str() == Some("session"));
    if is_pi_transcript {
        let mut out = Vec::with_capacity(lines.len());
        let mut count = 0usize;
        for (idx, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let mut val: Value = serde_json::from_str(line).unwrap_or(Value::Null);
            if idx == 0 && val["type"].as_str() == Some("session") {
                if let Some(id) = session_id {
                    val["id"] = json!(id);
                }
                val["cwd"] = json!(cwd.to_string_lossy());
                out.push(val.to_string());
                continue;
            }
            if val["type"].as_str() == Some("message") {
                count += 1;
            }
            out.push(line.clone());
        }
        if count == 0 {
            bail!(
                "transcript {} has no messages to adopt",
                transcript.display()
            );
        }
        if let Some(name) = name {
            out.push(
                json!({
                    "type": "session_info",
                    "name": name,
                })
                .to_string(),
            );
        }
        fs::write(dest, format!("{}\n", out.join("\n")))?;
        return Ok(count);
    }

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let sid = session_id.unwrap_or("adopted");
    let mut out = vec![json!({
        "type": "session",
        "version": 3,
        "id": sid,
        "timestamp": now_iso_approx(now_ms),
        "cwd": cwd.to_string_lossy(),
    })
    .to_string()];
    let mut parent_id: Option<String> = None;
    let mut msg_index = 0usize;
    for line in &lines {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some((role, text)) = extract_claude_exchange(&row) else {
            continue;
        };
        msg_index += 1;
        let entry_id = format!("adopt-{msg_index:04}");
        let message = if role == "user" {
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": text }],
                "timestamp": now_ms + msg_index as u64,
            })
        } else {
            json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": text }],
                "stopReason": "stop",
                "timestamp": now_ms + msg_index as u64,
            })
        };
        out.push(
            json!({
                "type": "message",
                "id": entry_id,
                "parentId": parent_id,
                "timestamp": now_iso_approx(now_ms + msg_index as u64),
                "message": message,
            })
            .to_string(),
        );
        parent_id = Some(entry_id);
    }
    if msg_index == 0 {
        bail!(
            "transcript {} has no answered conversation exchanges to adopt",
            transcript.display()
        );
    }
    if let Some(name) = name {
        out.push(
            json!({
                "type": "session_info",
                "id": format!("adopt-info-{}", msg_index + 1),
                "parentId": parent_id,
                "timestamp": now_iso_approx(now_ms + msg_index as u64 + 1),
                "name": name,
            })
            .to_string(),
        );
    }
    fs::write(dest, format!("{}\n", out.join("\n")))?;
    Ok(msg_index)
}

fn now_iso_approx(ms: u64) -> String {
    format!("{ms}")
}

fn extract_claude_exchange(row: &Value) -> Option<(&'static str, String)> {
    let kind = row["type"].as_str()?;
    let role = match kind {
        "user" => "user",
        "assistant" => "assistant",
        _ => return None,
    };
    let content = &row["message"]["content"];
    let text = match content {
        Value::String(text) => text.trim().to_owned(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                (item["type"].as_str() == Some("text"))
                    .then(|| item["text"].as_str())
                    .flatten()
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_owned(),
        _ => String::new(),
    };
    if text.is_empty() {
        return None;
    }
    Some((role, text))
}

fn help() -> String {
    format!(
        "qol sessions switchboard [--here] [--harness auto|claude|pi] [--model MODEL] [--effort LEVEL] [--surface tab|os-window]\n\
qol sessions switchboard hook accounts\n\
qol sessions switchboard hook new-forks-account <account>\n\
qol sessions switchboard auth [--list | <profile>]\n\
qol sessions switchboard commands\n\
qol sessions switchboard update\n\n\
Open the switchboard on Pi: your one control chat keyed and titled `{SWITCHBOARD_KEY}` running Pi in fullscreen mode with `--no-builtin-tools`, the Pi switchboard extension (`pi-extension/index.ts`), and the sessions MCP tools ({}) served by `{CLI_SESSIONS_BINARY} mcp --profile switchboard`.\n\n\
Each fork runs in its own project folder as a Pi RPC worker (`pi --mode rpc --session <file>`), so conversation history persists per fork on disk and resumes cleanly when the switchboard restarts.\n\
The compact fork board appears above the editor once forks are open (capped so chat history stays visible) showing each fork's number, dot/unread indicator, key-name, open PR badges (CI / review / live test), and state on the right (`needs you`, `working`, `waiting`, `stopped mid-turn`, `idle`), while `/board` or `ctrl+x tab` opens the full scrollable fork board overlay with fork details and closed forks (`r` to toggle).\n\
Type `<space><key-name> <message>` to talk directly to a fork from the switchboard prompt, `<space><key-name>` alone to focus its details/transcript or open its interactive view, `/board` or `ctrl+x tab` to control the fork board, `ctrl+x ctrl+x` (`/close-fork`) to close the focused fork, `ctrl+x ctrl+c` (`/interrupt-fork`) to abort its turn, `/model <id>` or `/effort <level>` to update the switchboard or current fork model/thinking level, and `<space>sb <cmd>` for switchboard commands.\n\
--harness pi selects this strategy explicitly (default is `--harness auto`).\n\
--model defaults to the first configured model in `tool_models.pi` (else {FALLBACK_DEFAULT_MODEL}).\n\
--effort defaults to {DEFAULT_EFFORT}.\n\
--surface defaults to tab; os-window opens it in a window of its own.",
        SWITCHBOARD_TOOLS.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_plan() -> LaunchPlan {
        LaunchPlan::bare(
            "deepseek-flash",
            "medium",
            PathBuf::from("/data/sessions/switchboard"),
            PathBuf::from("/plugins/qol-cli-sessions/qol-cli-sessions"),
        )
    }

    #[test]
    fn pi_profile_args_disable_builtin_tools_and_load_the_switchboard_extension() {
        let args = profile_args(&test_plan());
        assert!(args.windows(2).any(|w| w == ["--tui-mode", "fullscreen"]));
        assert!(args.contains(&"--no-builtin-tools".to_owned()));
        assert!(args.windows(2).any(|w| w[0] == "--extension"
            && w[1].ends_with("pi-extension/index.ts")
            || w[0] == "--extension" && w[1].ends_with("pi-extension\\index.ts")));
        assert!(args.windows(2).any(|w| w[0] == "--session-dir"));
        assert!(!args.contains(&"--continue".to_owned()));
        assert!(!args.contains(&"--resume".to_owned()));
    }

    #[test]
    fn pi_env_sets_the_active_harness_and_shared_switchboard_paths() {
        let mut plan = test_plan();
        plan.admitted_models = vec!["deepseek-flash".to_owned(), "glm-5.3-flash".to_owned()];
        let env = pi_env(&plan);
        assert!(env.contains(&(HARNESS_ENV.to_owned(), "pi".to_owned())));
        assert!(env.contains(&(
            SWITCHBOARD_DIR_ENV.to_owned(),
            "/data/sessions/switchboard".to_owned()
        )));
        assert!(env.contains(&(
            MODELS_ENV.to_owned(),
            r#"["deepseek-flash","glm-5.3-flash"]"#.to_owned()
        )));
    }

    #[test]
    fn pi_here_launch_passes_model_thinking_and_explicit_pi_home() {
        let account = tempfile::tempdir().unwrap();
        let mut plan = test_plan();
        plan.home = Home {
            home: account.path().to_path_buf(),
            explicit: Some(account.path().to_path_buf()),
        };
        let launched = Pi.here_launch(&plan, "deepseek-v4-flash").unwrap();
        assert_eq!(launched.program, "pi");
        assert!(launched
            .args
            .windows(2)
            .any(|w| w == ["--model", "deepseek-v4-flash"]));
        assert!(launched
            .args
            .windows(2)
            .any(|w| w == ["--thinking", "medium"]));
        assert!(launched.env.contains(&(
            PI_HOME_ENV.to_owned(),
            account.path().to_string_lossy().into_owned()
        )));
    }

    #[test]
    fn pi_board_pane_launch_runs_board_pane_ts_with_model_and_effort_env() {
        let plan = test_plan();
        let pane = Pi
            .board_pane_launch(&plan, "deepseek-v4-flash")
            .expect("pi harness spawns a right-hand board pane");
        assert_eq!(pane.program, "node");
        assert_eq!(pane.args[0], "--experimental-strip-types");
        assert!(
            pane.args[1].ends_with("pi-extension/board-pane.ts")
                || pane.args[1].ends_with("pi-extension\\board-pane.ts"),
            "{:?}",
            pane.args
        );
        assert!(pane
            .env
            .contains(&(MODEL_ENV.to_owned(), "deepseek-v4-flash".to_owned())));
        assert!(pane
            .env
            .contains(&(EFFORT_ENV.to_owned(), "medium".to_owned())));
        assert!(pane.env.contains(&(
            SWITCHBOARD_DIR_ENV.to_owned(),
            "/data/sessions/switchboard".to_owned()
        )));
    }

    #[test]
    fn pi_adopt_converts_claude_and_pi_transcripts() {
        let root = tempfile::tempdir().unwrap();
        let claude_src = root.path().join("claude.jsonl");
        fs::write(
            &claude_src,
            concat!(
                r#"{"type":"user","message":{"content":"fix bug"}}"#,
                "\n",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"fixed it"}]}}"#,
                "\n"
            ),
        )
        .unwrap();
        let dest = root.path().join("pi-sessions").join("fork-1.jsonl");
        let count = convert_transcript_to_pi_session(
            &claude_src,
            &dest,
            Path::new("/work/app"),
            Some("fork-1"),
            Some("fix-bug"),
        )
        .unwrap();
        assert_eq!(count, 2);
        let written = fs::read_to_string(&dest).unwrap();
        let lines: Vec<&str> = written.lines().collect();
        let header: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(header["type"], "session");
        assert_eq!(header["id"], "fork-1");
        assert_eq!(header["cwd"], "/work/app");
        assert!(written.contains("fix bug"));
        assert!(written.contains("fixed it"));
    }

    #[test]
    fn pi_fork_context_hook_reads_agents_and_claude_md() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("AGENTS.md"), "repo agents").unwrap();
        fs::write(root.path().join("CLAUDE.md"), "repo claude").unwrap();
        let out = fork_context_hook(&[root.path().as_os_str().to_os_string()]).unwrap();
        let parsed: Value = serde_json::from_str(&out[0]).unwrap();
        assert!(parsed["combined"].as_str().unwrap().contains("repo agents"));
        assert!(parsed["combined"].as_str().unwrap().contains("repo claude"));
    }
}
