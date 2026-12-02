use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use qol_agent_homes::{Harness, Registry};

const CONFIG_DIR_RECORD: &str = "claude-config-dir";

pub(super) fn claude_home() -> PathBuf {
    Registry::load().current(Harness::Claude).path
}

pub(super) fn claude_homes() -> Vec<PathBuf> {
    Registry::load()
        .every_home()
        .into_iter()
        .filter(|home| home.harness == Harness::Claude)
        .map(|home| home.path)
        .collect()
}

pub(super) fn gather_homes() -> Vec<PathBuf> {
    let accounts = super::accounts::all()
        .map(|accounts| {
            accounts
                .into_iter()
                .map(|account| account.config_dir)
                .collect()
        })
        .unwrap_or_default();
    merged_homes(claude_homes(), accounts)
}

fn merged_homes(known: Vec<PathBuf>, accounts: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = Vec::new();
    for home in known.into_iter().chain(accounts) {
        if !homes.contains(&home) {
            homes.push(home);
        }
    }
    homes
}

pub(super) fn caller_config_dir() -> Option<PathBuf> {
    std::env::var_os(qol_agent_launch::account::CONFIG_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

pub(super) fn config_dir(
    switchboard: &Path,
    caller: Option<PathBuf>,
    warn: &mut dyn FnMut(String),
) -> Option<PathBuf> {
    let record = switchboard.join(CONFIG_DIR_RECORD);
    match caller {
        Some(caller) => {
            if let Err(error) = remember_config_dir(&record, &caller) {
                warn(format!(
                    "the switchboard will not remember its Claude account for the next launch from the tray: {error:#}"
                ));
            }
            Some(caller)
        }
        None => recorded_config_dir(&record),
    }
}

pub(super) fn set_recorded_config_dir(switchboard: &Path, config_dir: Option<&Path>) -> Result<()> {
    let record = switchboard.join(CONFIG_DIR_RECORD);
    match config_dir {
        Some(dir) => remember_config_dir(&record, dir),
        None => match std::fs::remove_file(&record) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => {
                Err(error).with_context(|| format!("failed to remove {}", record.display()))
            }
        },
    }
}

fn remember_config_dir(record: &Path, config_dir: &Path) -> Result<()> {
    let text = config_dir
        .to_str()
        .with_context(|| format!("{} is not valid UTF-8", config_dir.display()))?;
    if std::fs::read_to_string(record).is_ok_and(|current| current == text) {
        return Ok(());
    }
    qol_fs::atomic_write(record, text.as_bytes())
        .with_context(|| format!("failed to write {}", record.display()))
}

fn recorded_config_dir(record: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(record).ok()?;
    let dir = PathBuf::from(text.trim());
    (!text.trim().is_empty() && dir.is_dir()).then_some(dir)
}

pub(super) fn project_dir_name(path: &Path) -> String {
    path.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(super) fn projects_dir(config_home: &Path) -> PathBuf {
    config_home.join("projects")
}

pub(super) fn conversations_dir(config_home: &Path, project: &Path) -> PathBuf {
    projects_dir(config_home).join(project_dir_name(project))
}

pub(super) fn gather_conversations(
    config_home: &Path,
    project: &Path,
    homes: &[PathBuf],
) -> Vec<String> {
    let into = conversations_dir(config_home, project);
    let mut failures = Vec::new();
    for home in homes {
        let from = conversations_dir(home, project);
        if !from.is_dir() || is_same_dir(&from, &into) {
            continue;
        }
        if let Err(error) = gather_from(&from, &into) {
            failures.push(format!("{error:#}"));
        }
    }
    failures
}

fn is_same_dir(left: &Path, right: &Path) -> bool {
    match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn gather_from(from: &Path, into: &Path) -> Result<()> {
    std::fs::create_dir_all(into)
        .with_context(|| format!("failed to create {}", into.display()))?;
    let entries =
        std::fs::read_dir(from).with_context(|| format!("failed to read {}", from.display()))?;
    for entry in entries {
        let source = entry
            .with_context(|| format!("failed to read {}", from.display()))?
            .path();
        let Some(name) = source.file_name() else {
            continue;
        };
        let target = into.join(name);
        if !target.exists() {
            std::fs::rename(&source, &target).with_context(|| {
                format!(
                    "failed to move {} to {}",
                    source.display(),
                    target.display()
                )
            })?;
        } else if source.is_dir() && target.is_dir() {
            gather_from(&source, &target)?;
        }
    }
    let _ = std::fs::remove_dir(from);
    Ok(())
}

pub(super) fn switchboard_dir() -> Option<PathBuf> {
    let dir = qol_config::data_subdir("sessions")?.join(super::SWITCHBOARD_KEY);
    std::fs::canonicalize(&dir)
        .map(qol_platform::windows_path::strip_verbatim)
        .ok()
        .or(Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_folder_name_replaces_every_non_alphanumeric_character() {
        assert_eq!(
            project_dir_name(Path::new("/media/kmrh47/WD_SN850X/Git/qol-monorepo")),
            "-media-kmrh47-WD-SN850X-Git-qol-monorepo"
        );
        assert_eq!(project_dir_name(Path::new("/a b/ü.c")), "-a-b---c");
    }

    #[test]
    fn a_launch_from_a_terminal_names_the_account_a_later_launch_from_the_tray_reuses() {
        let switchboard = tempfile::tempdir().unwrap();
        let account = tempfile::tempdir().unwrap();
        assert_eq!(config_dir(switchboard.path(), None, &mut |_| {}), None);
        assert_eq!(
            config_dir(
                switchboard.path(),
                Some(account.path().to_path_buf()),
                &mut |_| {}
            ),
            Some(account.path().to_path_buf())
        );
        assert_eq!(
            config_dir(switchboard.path(), None, &mut |_| {}),
            Some(account.path().to_path_buf()),
            "a caller without CLAUDE_CONFIG_DIR, such as the tray, reuses the recorded account"
        );
        let other = tempfile::tempdir().unwrap();
        assert_eq!(
            config_dir(
                switchboard.path(),
                Some(other.path().to_path_buf()),
                &mut |_| {}
            ),
            Some(other.path().to_path_buf())
        );
        assert_eq!(
            config_dir(switchboard.path(), None, &mut |_| {}),
            Some(other.path().to_path_buf()),
            "the newest terminal launch replaces the record"
        );
    }

    #[test]
    fn an_account_that_cannot_be_recorded_comes_back_as_a_warning() {
        let account = tempfile::tempdir().unwrap();
        let blocker = tempfile::NamedTempFile::new().unwrap();
        let mut warnings = Vec::new();
        let found = config_dir(
            blocker.path(),
            Some(account.path().to_path_buf()),
            &mut |text| warnings.push(text),
        );
        assert_eq!(found, Some(account.path().to_path_buf()));
        assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
        assert!(warnings[0].starts_with("the switchboard will not remember its Claude account"));
    }

    #[test]
    fn switching_to_the_default_profile_forgets_the_recorded_account() {
        let switchboard = tempfile::tempdir().unwrap();
        let account = tempfile::tempdir().unwrap();
        set_recorded_config_dir(switchboard.path(), Some(account.path())).unwrap();
        assert_eq!(
            config_dir(switchboard.path(), None, &mut |_| {}),
            Some(account.path().to_path_buf())
        );
        set_recorded_config_dir(switchboard.path(), None).unwrap();
        assert_eq!(config_dir(switchboard.path(), None, &mut |_| {}), None);
        set_recorded_config_dir(switchboard.path(), None).unwrap();
    }

    #[test]
    fn a_recorded_account_whose_folder_is_gone_or_blank_is_ignored() {
        let switchboard = tempfile::tempdir().unwrap();
        let record = switchboard.path().join(CONFIG_DIR_RECORD);
        std::fs::write(&record, "  \n").unwrap();
        assert_eq!(config_dir(switchboard.path(), None, &mut |_| {}), None);
        std::fs::write(&record, switchboard.path().join("gone").to_str().unwrap()).unwrap();
        assert_eq!(config_dir(switchboard.path(), None, &mut |_| {}), None);
    }

    #[test]
    fn the_gather_homes_merge_the_known_homes_with_the_setup_accounts_without_repeats() {
        let known = vec![PathBuf::from("/h/.claude"), PathBuf::from("/h/.claude-dd")];
        let accounts = vec![
            PathBuf::from("/h/.claude-dd"),
            PathBuf::from("/srv/claude-work"),
            PathBuf::from("/h/.claude/"),
        ];
        assert_eq!(
            merged_homes(known, accounts),
            [
                PathBuf::from("/h/.claude"),
                PathBuf::from("/h/.claude-dd"),
                PathBuf::from("/srv/claude-work"),
            ]
        );
    }

    #[test]
    fn conversations_live_under_the_config_home_projects_folder() {
        assert_eq!(
            conversations_dir(Path::new("/h/.claude"), Path::new("/p/x")),
            Path::new("/h/.claude/projects/-p-x")
        );
    }

    #[test]
    fn every_account_s_switchboard_conversations_move_into_the_launching_account() {
        let root = tempfile::tempdir().unwrap();
        let project = Path::new("/p/switchboard");
        let current = root.path().join("deepmind");
        let other = root.path().join("personal");
        let empty = root.path().join("work");
        let ours = conversations_dir(&current, project);
        let theirs = conversations_dir(&other, project);
        std::fs::create_dir_all(ours.join("memory")).unwrap();
        std::fs::write(ours.join("memory/MEMORY.md"), "ours").unwrap();
        std::fs::create_dir_all(theirs.join("c1/subagents")).unwrap();
        std::fs::write(theirs.join("c1.jsonl"), "row").unwrap();
        std::fs::write(theirs.join("c1/subagents/agent-a1.jsonl"), "fork").unwrap();
        std::fs::create_dir_all(theirs.join("memory")).unwrap();
        std::fs::write(theirs.join("memory/MEMORY.md"), "theirs").unwrap();
        std::fs::write(theirs.join("memory/note.md"), "note").unwrap();
        let homes = [current.clone(), other.clone(), empty];
        assert_eq!(
            gather_conversations(&current, project, &homes),
            Vec::<String>::new()
        );
        assert_eq!(
            std::fs::read_to_string(ours.join("c1.jsonl")).unwrap(),
            "row"
        );
        assert_eq!(
            std::fs::read_to_string(ours.join("c1/subagents/agent-a1.jsonl")).unwrap(),
            "fork"
        );
        assert_eq!(
            std::fs::read_to_string(ours.join("memory/MEMORY.md")).unwrap(),
            "ours"
        );
        assert_eq!(
            std::fs::read_to_string(ours.join("memory/note.md")).unwrap(),
            "note"
        );
        assert!(!theirs.join("c1.jsonl").exists());
        assert_eq!(
            std::fs::read_to_string(theirs.join("memory/MEMORY.md")).unwrap(),
            "theirs",
            "a file both accounts hold stays where it is"
        );
        assert_eq!(
            gather_conversations(&current, project, &homes),
            Vec::<String>::new()
        );
    }
}
