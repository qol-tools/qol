use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

const DIR: &str = "pi-extension";
const ENTRY: &str = "index.ts";
const BOARD_PANE: &str = "board-pane.ts";

const INDEX_TS: &str = include_str!("index.ts");
const BOARD_TS: &str = include_str!("board.ts");
const BOARD_PANE_TS: &str = include_str!("board-pane.ts");
const FORKS_TS: &str = include_str!("forks.ts");
const UI_TS: &str = include_str!("ui.ts");
const FORK_WORKER_TS: &str = include_str!("fork-worker.ts");

const FILES: [(&str, &str); 6] = [
    ("index.ts", INDEX_TS),
    ("board.ts", BOARD_TS),
    (BOARD_PANE, BOARD_PANE_TS),
    ("forks.ts", FORKS_TS),
    ("ui.ts", UI_TS),
    ("fork-worker.ts", FORK_WORKER_TS),
];

pub(super) fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

pub(super) fn entry(root: &Path) -> PathBuf {
    dir(root).join(ENTRY)
}

pub(super) fn board_pane(root: &Path) -> PathBuf {
    dir(root).join(BOARD_PANE)
}

pub(super) fn stale(extension_dir: &Path) -> Vec<String> {
    let mut changed = Vec::new();
    for (relative, expected) in FILES {
        let current = fs::read_to_string(extension_dir.join(relative)).ok();
        if current.as_deref() != Some(expected) {
            changed.push(relative.to_owned());
        }
    }
    changed
}

pub(super) fn write(extension_dir: &Path) -> Result<()> {
    fs::create_dir_all(extension_dir)
        .with_context(|| format!("failed to create {}", extension_dir.display()))?;
    for (relative, contents) in FILES {
        let dest = extension_dir.join(relative);
        let current = fs::read_to_string(&dest).ok();
        if current.as_deref() != Some(contents) {
            fs::write(&dest, contents)
                .with_context(|| format!("failed to write {}", dest.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_extension_writes_fresh_files_and_detects_staleness() {
        let root = tempfile::TempDir::new().unwrap();
        let ext_dir = dir(root.path());
        assert_eq!(stale(&ext_dir).len(), FILES.len());

        write(&ext_dir).unwrap();
        assert_eq!(stale(&ext_dir), Vec::<String>::new());
        assert!(entry(root.path()).is_file());

        fs::write(ext_dir.join("index.ts"), "outdated").unwrap();
        assert_eq!(stale(&ext_dir), vec!["index.ts".to_owned()]);
    }

    #[test]
    fn pi_extension_exposes_all_switchboard_tools_and_guards() {
        for tool in [
            "fork_start",
            "fork_send",
            "fork_stop",
            "fork_board",
            "fork_accounts",
            "resume_session",
        ] {
            assert!(INDEX_TS.contains(tool), "{tool}");
        }
        for fork_tool in ["fork_task", "fork_needs", "fork_handoff"] {
            assert!(FORK_WORKER_TS.contains(fork_tool), "{fork_tool}");
        }
        assert!(INDEX_TS.contains("mcp__sessions__session_page"));
        assert!(FORK_WORKER_TS.contains("agent_before_settle"));
    }
}
