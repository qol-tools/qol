use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

const DIR: &str = "agy-extension";
const ENTRY: &str = "board-pane.ts";

const BOARD_PANE_TS: &str = include_str!("board-pane.ts");

const FILES: [(&str, &str); 1] = [(ENTRY, BOARD_PANE_TS)];

pub(super) fn dir(switchboard_dir: &Path) -> PathBuf {
    switchboard_dir.join(DIR)
}

pub(super) fn entry(switchboard_dir: &Path) -> PathBuf {
    dir(switchboard_dir).join(ENTRY)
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
    fn agy_extension_writes_board_pane_and_detects_staleness() {
        let root = tempfile::TempDir::new().unwrap();
        let ext_dir = dir(root.path());
        assert_eq!(stale(&ext_dir), vec![ENTRY.to_owned()]);

        write(&ext_dir).unwrap();
        assert_eq!(stale(&ext_dir), Vec::<String>::new());
        assert!(entry(root.path()).is_file());

        fs::write(ext_dir.join(ENTRY), "outdated").unwrap();
        assert_eq!(stale(&ext_dir), vec![ENTRY.to_owned()]);
    }

    #[test]
    fn agy_board_pane_supports_once_and_polls_sessions_and_pages() {
        for needle in [
            "--once",
            "QOL_CLI_SESSIONS",
            "QOL_SWITCHBOARD_PAGES",
            "QOL_SWITCHBOARD_MODEL",
            "QOL_SWITCHBOARD_EFFORT",
            "writing to",
            "sessions/switchboard",
        ] {
            assert!(BOARD_PANE_TS.contains(needle), "{needle}");
        }
    }
}
