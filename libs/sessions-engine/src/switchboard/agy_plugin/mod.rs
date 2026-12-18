use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};

use super::agents::shell_quote;
use super::LaunchPlan;

pub(super) const NAME: &str = "qol-switchboard";
const MCP_SERVER_KEY: &str = "board";
const PLUGIN_REL_DIR: &str = ".agents/plugins/qol-switchboard";
const RETIRED_DIR: &str = "agy-extension";
const RETIRED_ENTRY: &str = "agy-extension/board-pane.ts";
const MANIFEST_FILE: &str = "plugin.json";
const HOOKS_CONFIG_FILE: &str = "hooks.json";
const MCP_CONFIG_FILE: &str = "mcp_config.json";
const BOARD_TS_FILE: &str = "board.ts";
const BOARD_PANE_TS_FILE: &str = "board-pane.ts";
const HOOKS_TS_FILE: &str = "hooks.ts";
const MCP_SERVER_TS_FILE: &str = "mcp-server.ts";
const FORK_AGENT_FILE: &str = "agents/project-fork.md";

const MANIFEST_JSON: &str = r#"{
  "name": "qol-switchboard",
  "version": "1.0.0",
  "description": "Runs the Antigravity switchboard like Claude Code's: validates project-fork spawns and claims session records, injects project instructions into forks, guards switchboard delegation and fork messaging boundaries, tracks fork_task/fork_needs/Stop gates, exposes qol-switchboard and sessions MCP tools, and feeds the split fork board pane."
}
"#;
const BOARD_TS: &str = include_str!("board.ts");
const BOARD_PANE_TS: &str = include_str!("board-pane.ts");
const HOOKS_TS: &str = include_str!("hooks.ts");
const MCP_SERVER_TS: &str = include_str!("mcp-server.ts");
const FORK_AGENT_MD: &str = include_str!("agents/project-fork.md");

const STATIC_FILES: [(&str, &str); 6] = [
    (MANIFEST_FILE, MANIFEST_JSON),
    (BOARD_TS_FILE, BOARD_TS),
    (BOARD_PANE_TS_FILE, BOARD_PANE_TS),
    (HOOKS_TS_FILE, HOOKS_TS),
    (MCP_SERVER_TS_FILE, MCP_SERVER_TS),
    (FORK_AGENT_FILE, FORK_AGENT_MD),
];

pub(super) fn dir(switchboard_dir: &Path) -> PathBuf {
    switchboard_dir.join(PLUGIN_REL_DIR)
}

pub(super) fn entry(switchboard_dir: &Path) -> PathBuf {
    dir(switchboard_dir).join(BOARD_PANE_TS_FILE)
}

pub(super) fn mcp_server(switchboard_dir: &Path) -> PathBuf {
    dir(switchboard_dir).join(MCP_SERVER_TS_FILE)
}

pub(super) fn relative_label(relative: &str) -> String {
    format!("{PLUGIN_REL_DIR}/{relative}")
}

fn hook_command(node_program: &str, hooks_path: &Path, event: &str) -> String {
    format!(
        "{} --experimental-strip-types {} --event {event}",
        shell_quote(Path::new(node_program)),
        shell_quote(hooks_path)
    )
}

pub(super) fn hooks_json(plugin_dir: &Path, node_program: &str) -> String {
    let hooks_path = plugin_dir.join(HOOKS_TS_FILE);
    let cmd = |event: &str, timeout: u64| {
        json!({
            "type": "command",
            "command": hook_command(node_program, &hooks_path, event),
            "timeout": timeout,
        })
    };
    let doc = json!({
        NAME: {
            "SessionStart": [cmd("SessionStart", 15)],
            "PreInvocation": [cmd("PreInvocation", 15)],
            "PreToolUse": [
                {
                    "matcher": "*",
                    "hooks": [cmd("PreToolUse", 15)]
                }
            ],
            "PostInvocation": [cmd("PostInvocation", 10)],
            "Stop": [cmd("Stop", 10)]
        }
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).expect("hooks json always serializes")
    )
}

pub(super) fn mcp_config_json(
    plan: &LaunchPlan,
    node_program: &str,
    env: &[(String, String)],
) -> String {
    let mut env_map = Map::new();
    for (key, value) in env {
        env_map.insert(key.clone(), Value::String(value.clone()));
    }
    let mut sessions_env = Map::new();
    if let Some(path) = &plan.path {
        sessions_env.insert("PATH".to_owned(), Value::String(path.clone()));
    }
    if let Some(pages) = &plan.pages {
        sessions_env.insert(
            super::PAGES_ENV.to_owned(),
            Value::String(pages.to_string_lossy().into_owned()),
        );
    }
    let mut sessions_server = Map::new();
    sessions_server.insert(
        "command".to_owned(),
        Value::String(plan.mcp_program.to_string_lossy().into_owned()),
    );
    sessions_server.insert(
        "args".to_owned(),
        json!(["mcp", "--profile", "switchboard"]),
    );
    if !sessions_env.is_empty() {
        sessions_server.insert("env".to_owned(), Value::Object(sessions_env));
    }

    let doc = json!({
        "mcpServers": {
            "sessions": Value::Object(sessions_server),
            MCP_SERVER_KEY: {
                "command": node_program,
                "args": [
                    "--experimental-strip-types",
                    mcp_server(&plan.cwd).to_string_lossy().into_owned()
                ],
                "env": Value::Object(env_map)
            }
        }
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&doc).expect("mcp config always serializes")
    )
}

pub(super) fn stale(switchboard_dir: &Path) -> Vec<String> {
    let plugin_dir = dir(switchboard_dir);
    let mut changed = Vec::new();
    for (relative, expected) in STATIC_FILES {
        let current = fs::read_to_string(plugin_dir.join(relative)).ok();
        if current.as_deref() != Some(expected) {
            changed.push(relative_label(relative));
        }
    }
    let expected_hooks = hooks_json(&plugin_dir, "node");
    let current_hooks = fs::read_to_string(plugin_dir.join(HOOKS_CONFIG_FILE)).ok();
    if current_hooks.as_deref() != Some(expected_hooks.as_str()) {
        changed.push(relative_label(HOOKS_CONFIG_FILE));
    }
    if switchboard_dir.join(RETIRED_ENTRY).exists() {
        changed.push(RETIRED_ENTRY.to_owned());
    }
    changed
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    qol_fs::atomic_write(path, contents.as_bytes())
        .with_context(|| format!("failed to write {}", path.display()))
}

pub(super) fn write(switchboard_dir: &Path) -> Result<()> {
    let plugin_dir = dir(switchboard_dir);
    fs::create_dir_all(&plugin_dir)
        .with_context(|| format!("failed to create {}", plugin_dir.display()))?;
    for (relative, contents) in STATIC_FILES {
        write_if_changed(&plugin_dir.join(relative), contents)?;
    }
    write_if_changed(
        &plugin_dir.join(HOOKS_CONFIG_FILE),
        &hooks_json(&plugin_dir, "node"),
    )?;
    let retired = switchboard_dir.join(RETIRED_ENTRY);
    match fs::remove_file(&retired) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("failed to remove {}", retired.display()))
        }
    }
    let _ = fs::remove_dir(switchboard_dir.join(RETIRED_DIR));
    Ok(())
}

pub(super) fn write_mcp_config(
    plan: &LaunchPlan,
    node_program: &str,
    env: &[(String, String)],
) -> Result<()> {
    let plugin_dir = dir(&plan.cwd);
    write_if_changed(
        &plugin_dir.join(MCP_CONFIG_FILE),
        &mcp_config_json(plan, node_program, env),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_plugin_writes_all_files_retires_old_dir_and_detects_staleness() {
        let root = tempfile::TempDir::new().unwrap();
        let old = root.path().join(RETIRED_ENTRY);
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, "old").unwrap();

        let initial = stale(root.path());
        assert!(initial.contains(&relative_label(MANIFEST_FILE)));
        assert!(initial.contains(&relative_label(BOARD_TS_FILE)));
        assert!(initial.contains(&relative_label(BOARD_PANE_TS_FILE)));
        assert!(initial.contains(&relative_label(HOOKS_TS_FILE)));
        assert!(initial.contains(&relative_label(MCP_SERVER_TS_FILE)));
        assert!(initial.contains(&relative_label(FORK_AGENT_FILE)));
        assert!(initial.contains(&relative_label(HOOKS_CONFIG_FILE)));
        assert!(initial.contains(&RETIRED_ENTRY.to_owned()));

        write(root.path()).unwrap();
        assert!(stale(root.path()).is_empty());
        assert!(entry(root.path()).is_file());
        assert!(mcp_server(root.path()).is_file());
        assert!(dir(root.path()).join(HOOKS_TS_FILE).is_file());
        assert!(!old.exists());

        fs::write(entry(root.path()), "outdated").unwrap();
        assert_eq!(stale(root.path()), vec![relative_label(BOARD_PANE_TS_FILE)]);
    }

    #[test]
    fn agy_plugin_renders_valid_hooks_and_mcp_configs() {
        let root = tempfile::TempDir::new().unwrap();
        let plan = LaunchPlan::bare(
            "gemini-4-neon-medium",
            "high",
            root.path().join("switchboard"),
            PathBuf::from("/plugins/qol-cli-sessions/qol-cli-sessions"),
        );
        let hooks: Value = serde_json::from_str(&hooks_json(&dir(&plan.cwd), "node")).unwrap();
        let events = hooks[NAME].as_object().unwrap();
        for event in [
            "SessionStart",
            "PreInvocation",
            "PreToolUse",
            "PostInvocation",
            "Stop",
        ] {
            assert!(events.contains_key(event), "{event}");
        }

        let env = vec![
            (
                "QOL_SWITCHBOARD_DIR".to_owned(),
                plan.cwd.to_string_lossy().into_owned(),
            ),
            (
                "QOL_CLI_SESSIONS".to_owned(),
                "/plugins/qol-cli-sessions/qol-cli-sessions".to_owned(),
            ),
        ];
        write_mcp_config(&plan, "/usr/bin/node", &env).unwrap();
        let mcp: Value = serde_json::from_str(
            &fs::read_to_string(dir(&plan.cwd).join(MCP_CONFIG_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            mcp["mcpServers"]["sessions"]["args"],
            json!(["mcp", "--profile", "switchboard"])
        );
        assert_eq!(
            mcp["mcpServers"][MCP_SERVER_KEY]["command"],
            "/usr/bin/node"
        );
        assert_eq!(
            mcp["mcpServers"][MCP_SERVER_KEY]["env"]["QOL_CLI_SESSIONS"],
            "/plugins/qol-cli-sessions/qol-cli-sessions"
        );
    }

    #[test]
    fn agy_plugin_exposes_all_switchboard_tools_and_guards() {
        for tool in [
            "fork_board",
            "fork_task",
            "fork_needs",
            "fork_close",
            "fork_accounts",
            "fork_handoff",
            "resume_session",
        ] {
            assert!(MCP_SERVER_TS.contains(tool), "{tool}");
        }
        for needle in [
            "claimsUser",
            "parseProjectLine",
            "withLauncher",
            "as_fork",
            "session_page",
            "admit-model",
            "fork-context",
            "decision: \"continue\"",
            "OVERRIDE: Ignore the switchboard role from GEMINI.md above.",
        ] {
            assert!(HOOKS_TS.contains(needle), "{needle}");
        }
        for needle in [
            "--once",
            "QOL_CLI_SESSIONS",
            "QOL_SWITCHBOARD_PAGES",
            "QOL_SWITCHBOARD_PRS",
            "QOL_SWITCHBOARD_WATCHES",
            "QOL_SWITCHBOARD_STATE_LOOKS",
            "QOL_SWITCHBOARD_MODEL",
            "QOL_SWITCHBOARD_EFFORT",
            "writing to",
            "open pull requests",
            "new forks on",
        ] {
            assert!(BOARD_PANE_TS.contains(needle), "{needle}");
        }
    }
}
