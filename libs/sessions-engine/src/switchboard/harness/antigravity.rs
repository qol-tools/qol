use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use qol_terminal_sessions::cli::{
    launch_flags, CliLaunchProgram, CliSessionInterpreter, CliToolId,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::super::agents::{admit_for, admitted_models_for};
use super::super::chords;
use super::super::commands::CommandNode;
use super::super::context::{parts_with_layout, ContextLayout};
use super::super::hooks::{admit_model_hook_for, ADMIT_MODEL, FORK_CONTEXT};
use super::super::{
    marks_dir, paths, LaunchPlan, CLI_SESSIONS_BINARY, DEFAULT_EFFORT, PAGES_ENV, SWITCHBOARD_KEY,
};
use super::{ForkDefaults, Home, Launch, SwitchboardHarness, HARNESS_ENV};
use crate::contract::SWITCHBOARD_TOOLS;

const TOOL: &str = "agy";
const FALLBACK_DEFAULT_MODEL: &str = "gemini-4-neon-medium";
const FALLBACK_MODELS: [&str; 6] = [
    "gemini-4-neon-medium",
    "gemini-4-neon-high",
    "gemini-4-carbon-medium",
    "gemini-4-hydrogen-medium",
    "claude-sonnet-5-5-medium",
    "claude-opus-5-5-high",
];
const ROLE_FILE: &str = "GEMINI.md";
const RETIRED_WAKE_FILE: &str = "wake.json";
const ROLE_REVISION_PREFIX: &str = "Switchboard role revision ";
const AUTH_COMMAND: &str = "auth";
const AGY_CONTEXT_LAYOUT: ContextLayout<'_> = ContextLayout {
    instruction_files: &["GEMINI.md", "AGENTS.md", "CLAUDE.md"],
    memory_dir: None,
};

const CLI_SESSIONS_ENV: &str = "QOL_CLI_SESSIONS";
const SWITCHBOARD_DIR_ENV: &str = "QOL_SWITCHBOARD_DIR";
const PROJECTS_ENV: &str = "QOL_SWITCHBOARD_PROJECTS";
const WATCHES_ENV: &str = "QOL_SWITCHBOARD_WATCHES";
const KNOCKS_ENV: &str = "QOL_SWITCHBOARD_KNOCKS";
const MARKS_ENV: &str = "QOL_SWITCHBOARD_MARKS";
const MODELS_ENV: &str = "QOL_SWITCHBOARD_MODELS";
const CHORDS_ENV: &str = "QOL_SWITCHBOARD_CHORDS";

const HOOK_NAMES: &[&str] = &[ADMIT_MODEL, FORK_CONTEXT, chords::RELEASE];

const SWITCHBOARD_ROLE: &str = concat!(
    "You are the switchboard: the user's one control chat for their work, running in Antigravity (`agy`), and the only terminal the user keeps open because tasks run as subagents or managed terminal sessions. ",
    "Your job is delegating new work to subagents with `invoke_subagent` (and messaging them with `send_message`), and listing, opening, closing and messaging standalone terminal sessions with the sessions MCP tools (",
    "sessions_list, sessions_closed, session_records, session_fork, session_reopen, session_close, session_remote_control, session_send, session_inbox, session_board). ",
    "Never investigate, edit files or run project builds yourself when delegating; pass the project folder path and the user's own words to a subagent or `session_fork`. ",
    "When what the user describes continues, changes or adds to the work of an active subagent, send the user's words to that subagent with `send_message` instead of starting a new one. ",
    "Never add push, pull request or merge conditions of your own: in a qol-tools repository each task works in a worktree and delivers its own pull request. ",
    "When the user asks what is running or what is new, check active subagents with `manage_subagents` (`list`) and call `sessions_list`, answering with one short line per active item. ",
    "Call `session_fork` when the user asks for a standalone terminal tab or another tool such as `claude` or `pi`. Keep every reply to one short line."
);

pub(in crate::switchboard) struct Antigravity;

impl SwitchboardHarness for Antigravity {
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
        let models = match (
            crate::spawn::config_launch_defaults(),
            crate::spawn::config_dispatch_policy(),
        ) {
            (Ok(defaults), Ok(policy)) => admitted_models_for(TOOL, &[], &defaults, &policy),
            _ => Vec::new(),
        };
        if !models.is_empty() {
            return models;
        }
        FALLBACK_MODELS
            .iter()
            .map(|model| (*model).to_owned())
            .collect()
    }

    fn effort_options(&self, _model: &str) -> Vec<(&'static str, &'static str)> {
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

    fn home(&self, cwd: &Path, _warn: &mut dyn FnMut(String)) -> Result<Home> {
        Ok(Home {
            home: agy_home_dir().unwrap_or_else(|| cwd.join(".gemini").join("antigravity-cli")),
            explicit: None,
        })
    }

    fn launch(&self, plan: &LaunchPlan) -> Result<Launch> {
        Ok(Launch {
            tool: TOOL.to_owned(),
            profile_args: Vec::new(),
            env: agy_env(plan),
            explicit_home: None,
        })
    }

    fn here_launch(&self, plan: &LaunchPlan, model: &str) -> Result<CliLaunchProgram> {
        let tool = CliToolId::new(TOOL.to_owned())
            .map_err(|error| anyhow!("invalid tool `{TOOL}`: {error}"))?;
        let args = launch_flags::launch_flags(&tool, Some(model), Some(&plan.effort))?;
        let mut launch = CliLaunchProgram::new(TOOL);
        launch.args = args;
        launch.env = agy_env(plan);
        Ok(launch)
    }

    fn role(&self, projects: &[String]) -> String {
        role(projects)
    }

    fn role_revision(&self) -> String {
        role_revision()
    }

    fn prepare(&self, plan: &LaunchPlan, warn: &mut dyn FnMut(String)) -> Result<()> {
        write_role_file(&plan.cwd, &plan.projects)?;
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
            chords::RELEASE => chords::run_release(args, warn).map(|()| Vec::new()),
            _ => return None,
        })
    }

    fn auth(&self, args: &[OsString], _warn: &mut dyn FnMut(String)) -> Result<Vec<String>> {
        auth_command(args)
    }

    fn command_tree(&self) -> (Option<String>, Vec<CommandNode>) {
        let home = agy_home_dir();
        let home_label = home
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "~/.gemini/antigravity-cli".to_owned());
        let model = home.as_deref().and_then(read_settings_model);
        let status = match &model {
            Some(configured) => format!("{TOOL} · {configured}"),
            None => format!("{TOOL} · {home_label}"),
        };
        let tree = vec![CommandNode {
            name: AUTH_COMMAND.to_owned(),
            about: "Show Antigravity CLI home and account status".to_owned(),
            current: false,
            children: vec![CommandNode {
                name: "default".to_owned(),
                about: home_label,
                current: true,
                children: Vec::new(),
            }],
        }];
        (Some(status), tree)
    }

    fn help(&self) -> String {
        help()
    }

    fn stale_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Vec<String> {
        let revision = role_revision();
        let current = fs::read_to_string(role_file(dir)).ok();
        if current
            .as_deref()
            .is_some_and(|text| text.contains(&revision))
        {
            return Vec::new();
        }
        vec![ROLE_FILE.to_owned()]
    }

    fn write_assets(&self, dir: &Path, _warn: &mut dyn FnMut(String)) -> Result<()> {
        write_role_file(dir, &[])
    }
}

fn agy_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()))
        .map(|home| PathBuf::from(home).join(".gemini").join("antigravity-cli"))
}

fn read_settings_model(home_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(home_dir.join("settings.json")).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    value
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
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

pub(in crate::switchboard) fn role_file(cwd: &Path) -> PathBuf {
    cwd.join(ROLE_FILE)
}

fn write_role_file(cwd: &Path, projects: &[String]) -> Result<()> {
    fs::create_dir_all(cwd)?;
    fs::write(role_file(cwd), role(projects))?;
    Ok(())
}

fn agy_env(plan: &LaunchPlan) -> Vec<(String, String)> {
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
        "{SWITCHBOARD_ROLE}\n\nThe user's recent project folders, newest first. Use one for new tasks unless the user names another:\n{}\n\n{revision}",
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
        &AGY_CONTEXT_LAYOUT,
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

fn auth_command(args: &[OsString]) -> Result<Vec<String>> {
    let valid = match args {
        [] => true,
        [only] if only == "--list" || only == "default" => true,
        _ => false,
    };
    if !valid {
        bail!("usage: qol sessions switchboard auth [--list | default]");
    }
    let home = agy_home_dir();
    let configured_model = home.as_deref().and_then(read_settings_model);
    let settings_exists = home
        .as_ref()
        .is_some_and(|dir| dir.join("settings.json").is_file());
    Ok(vec![json!({
        "harness": TOOL,
        "home": home,
        "settings": settings_exists,
        "model": configured_model,
        "note": "Manage Antigravity authentication with `agy login`, `agy logout`, and `agy usage`.",
    })
    .to_string()])
}

fn help() -> String {
    format!(
        "qol sessions switchboard [--harness agy] [--here] [--model MODEL] [--effort LEVEL] [--surface tab|os-window]\nqol sessions switchboard auth [--list]\nqol sessions switchboard commands\nqol sessions switchboard update\n\nOpen the switchboard on Antigravity (`agy`): your one control chat keyed and titled `{SWITCHBOARD_KEY}`. Antigravity discovers `{ROLE_FILE}` from the switchboard folder as its workspace rule, runs with `--dangerously-skip-permissions`, `--model`, and `--effort`, and reaches standalone terminal sessions through the sessions MCP tools ({}) served by `{CLI_SESSIONS_BINARY} mcp --profile switchboard`.",
        SWITCHBOARD_TOOLS.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn test_plan(root: &tempfile::TempDir) -> LaunchPlan {
        let mut plan = LaunchPlan::bare(
            "gemini-4-neon-medium",
            "high",
            root.path().join("switchboard"),
            PathBuf::from("/plugins/qol-cli-sessions/qol-cli-sessions"),
        );
        plan.projects = vec!["/work/qol-monorepo".to_owned()];
        plan
    }

    #[test]
    fn antigravity_harness_uses_real_agy_flags_and_env() {
        let root = tempfile::tempdir().unwrap();
        let plan = test_plan(&root);
        assert_eq!(Antigravity.id(), "agy");
        assert_eq!(Antigravity.default_model(), "gemini-4-neon-medium");
        assert_eq!(Antigravity.default_effort(), "medium");

        let launch = Antigravity.launch(&plan).unwrap();
        assert_eq!(launch.tool, "agy");
        assert!(launch.profile_args.is_empty());
        assert_eq!(launch.explicit_home, None);
        assert!(launch
            .env
            .iter()
            .any(|(k, v)| k == HARNESS_ENV && v == "agy"));
        assert!(launch
            .env
            .iter()
            .any(|(k, v)| k == SWITCHBOARD_DIR_ENV && v == &plan.cwd.to_string_lossy()));

        let here = Antigravity
            .here_launch(&plan, "gemini-4-neon-high")
            .unwrap();
        assert_eq!(here.program, "agy");
        assert_eq!(
            here.args,
            [
                "--dangerously-skip-permissions",
                "--model",
                "gemini-4-neon-high",
                "--effort",
                "high",
            ]
        );
    }

    #[test]
    fn antigravity_prepares_gemini_md_and_tracks_staleness() {
        let root = tempfile::tempdir().unwrap();
        let plan = test_plan(&root);
        assert_eq!(
            Antigravity.stale_assets(&plan.cwd, &mut |_| {}),
            vec![ROLE_FILE.to_owned()]
        );

        Antigravity.prepare(&plan, &mut |_| {}).unwrap();
        let written = fs::read_to_string(role_file(&plan.cwd)).unwrap();
        assert!(written.contains("Antigravity (`agy`)"));
        assert!(written.contains("/work/qol-monorepo"));
        assert!(written.contains(&Antigravity.role_revision()));
        assert!(Antigravity.stale_assets(&plan.cwd, &mut |_| {}).is_empty());

        fs::write(role_file(&plan.cwd), "stale").unwrap();
        assert_eq!(
            Antigravity.stale_assets(&plan.cwd, &mut |_| {}),
            vec![ROLE_FILE.to_owned()]
        );
        Antigravity.write_assets(&plan.cwd, &mut |_| {}).unwrap();
        assert!(Antigravity.stale_assets(&plan.cwd, &mut |_| {}).is_empty());
    }

    #[test]
    fn antigravity_model_effort_command_tree_and_auth_work() {
        assert!(!Antigravity.model_options().is_empty());
        assert_eq!(
            Antigravity.effort_options("gemini-4-neon-medium"),
            vec![
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
                ("xhigh", "Extra high"),
                ("max", "Max"),
            ]
        );
        let (status, tree) = Antigravity.command_tree();
        assert!(status.as_deref().is_some_and(|s| s.starts_with("agy · ")));
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].name, "auth");

        let auth_out = Antigravity.auth(&[], &mut |_| {}).unwrap();
        let parsed: Value = serde_json::from_str(&auth_out[0]).unwrap();
        assert_eq!(parsed["harness"], "agy");
        assert!(Antigravity
            .auth(&[OsString::from("bad")], &mut |_| {})
            .is_err());
    }
}
