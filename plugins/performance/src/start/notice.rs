use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

pub(super) const NOTIFIED_FILE: &str = "notified";
pub(super) const LOGIN_QUIET: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunningCopy {
    pub pid: u32,
    pub started: u64,
    pub on_path: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    RunningOutside {
        name: &'static str,
        command: &'static str,
        pid: u32,
        started: u64,
    },
    ForeignShim {
        name: &'static str,
        path: PathBuf,
    },
    ShimsOffPath {
        dir: PathBuf,
    },
}

impl Notice {
    pub fn key(&self) -> String {
        match self {
            Notice::RunningOutside {
                command,
                pid,
                started,
                ..
            } => format!("outside-{command}-{pid}-{started}"),
            Notice::ForeignShim { path, .. } => format!("foreign-{}", path.display()),
            Notice::ShimsOffPath { dir } => format!("off-path-{}", dir.display()),
        }
    }

    fn waits_out_login(&self) -> bool {
        match self {
            Notice::RunningOutside { .. } => true,
            Notice::ForeignShim { .. } | Notice::ShimsOffPath { .. } => false,
        }
    }
}

pub(super) fn due(
    candidates: Vec<Notice>,
    seen: &BTreeSet<String>,
    right_after_login: bool,
) -> (Vec<Notice>, BTreeSet<String>) {
    let current = candidates.iter().map(Notice::key).collect();
    let due = candidates
        .into_iter()
        .filter(|notice| !seen.contains(&notice.key()))
        .filter(|notice| !(right_after_login && notice.waits_out_login()))
        .collect();
    (due, current)
}

pub(super) fn parse_seen(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn render_seen(seen: &BTreeSet<String>) -> String {
    seen.iter()
        .map(|key| format!("{}\n", key.replace('\n', " ")))
        .collect()
}

pub(super) fn right_after_login(login_age: Option<Duration>) -> bool {
    login_age.is_some_and(|age| age < LOGIN_QUIET)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(pid: u32, started: u64) -> Notice {
        Notice::RunningOutside {
            name: "Foo",
            command: "foo",
            pid,
            started,
        }
    }

    fn foreign(path: &str) -> Notice {
        Notice::ForeignShim {
            name: "Foo",
            path: PathBuf::from(path),
        }
    }

    fn keys(notices: &[Notice]) -> BTreeSet<String> {
        notices.iter().map(Notice::key).collect()
    }

    #[test]
    fn each_running_copy_is_told_once() {
        let first = vec![copy(10, 1), copy(20, 2)];
        let (due_first, seen) = due(first.clone(), &BTreeSet::new(), false);
        assert_eq!(due_first, first);

        let (due_again, seen) = due(vec![copy(10, 1), copy(20, 2)], &seen, false);
        assert!(due_again.is_empty(), "due: {due_again:?}");

        let (due_new, seen) = due(vec![copy(20, 2), copy(30, 3)], &seen, false);
        assert_eq!(due_new, vec![copy(30, 3)]);
        assert_eq!(seen, keys(&[copy(20, 2), copy(30, 3)]));
    }

    #[test]
    fn a_reused_pid_with_a_new_start_is_a_new_copy() {
        let (_, seen) = due(vec![copy(10, 1)], &BTreeSet::new(), false);
        let (due_reused, _) = due(vec![copy(10, 99)], &seen, false);

        assert_eq!(due_reused, vec![copy(10, 99)]);
    }

    #[test]
    fn right_after_login_running_copies_are_never_told() {
        let (due_at_login, seen) =
            due(vec![copy(10, 1), foreign("/a/foo")], &BTreeSet::new(), true);
        assert_eq!(due_at_login, vec![foreign("/a/foo")]);

        let (due_later, _) = due(vec![copy(10, 1), foreign("/a/foo")], &seen, false);
        assert!(due_later.is_empty(), "due: {due_later:?}");

        let (due_new_copy, _) = due(vec![copy(10, 1), copy(11, 5)], &seen, false);
        assert_eq!(due_new_copy, vec![copy(11, 5)]);
    }

    #[test]
    fn the_login_quiet_ends_after_its_window() {
        let cases = [
            (None, false),
            (Some(Duration::ZERO), true),
            (Some(LOGIN_QUIET - Duration::from_secs(1)), true),
            (Some(LOGIN_QUIET), false),
            (Some(Duration::from_secs(86_400)), false),
        ];
        for (age, quiet) in cases {
            assert_eq!(right_after_login(age), quiet, "age: {age:?}");
        }
    }

    #[test]
    fn the_seen_keys_survive_a_restart_through_their_file() {
        let seen = keys(&[copy(1, 2), foreign("/a/b c/foo"), copy(3, 4)]);

        assert_eq!(parse_seen(&render_seen(&seen)), seen);
        assert!(parse_seen("").is_empty());
        assert_eq!(parse_seen("a\n\nb\n").len(), 2);
    }
}
