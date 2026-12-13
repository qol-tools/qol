use std::collections::BTreeSet;
use std::fmt;

use qol_platform::CaptureRecipe;

mod platform;

pub const PATHS_VAR: &str = "QOL_PERFORMANCE_PATHS";

const PATH_SEPARATOR: &str = ",";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathId(pub &'static str);

pub const GPU_CAPTURE: PathId = PathId("gpu_capture");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Verified,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppRow {
    pub id: &'static str,
    pub name: &'static str,
    pub command: &'static str,
    pub process: &'static str,
    pub recipe: CaptureRecipe,
    pub paths: &'static [PathId],
    pub evidence: Evidence,
}

pub static APPS: [AppRow; 4] = [
    AppRow {
        id: "discord",
        name: "Discord",
        command: "discord",
        process: "Discord",
        recipe: CaptureRecipe::OzoneSwitch,
        paths: &[GPU_CAPTURE],
        evidence: Evidence::Verified,
    },
    AppRow {
        id: "slack",
        name: "Slack",
        command: "slack",
        process: "slack",
        recipe: CaptureRecipe::OzoneSwitch,
        paths: &[GPU_CAPTURE],
        evidence: Evidence::Unverified,
    },
    AppRow {
        id: "google-chrome",
        name: "Google Chrome",
        command: "google-chrome-stable",
        process: "chrome",
        recipe: CaptureRecipe::OzoneSwitch,
        paths: &[GPU_CAPTURE],
        evidence: Evidence::Unverified,
    },
    AppRow {
        id: "chromium",
        name: "Chromium",
        command: "chromium",
        process: "chromium",
        recipe: CaptureRecipe::OzoneSwitch,
        paths: &[GPU_CAPTURE],
        evidence: Evidence::Unverified,
    },
];

pub fn row(id: &str) -> Option<&'static AppRow> {
    APPS.iter().find(|row| row.id == id)
}

pub fn by_command(command: &str) -> Option<&'static AppRow> {
    APPS.iter().find(|row| row.command == command)
}

impl AppRow {
    pub fn paths_value(&self) -> String {
        self.paths
            .iter()
            .map(|path| path.0)
            .collect::<Vec<_>>()
            .join(PATH_SEPARATOR)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CopyId {
    pub pid: u32,
    pub started: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    Paths(BTreeSet<String>),
    Unreadable(String),
}

impl Launch {
    pub fn includes(&self, path: PathId) -> bool {
        match self {
            Launch::Paths(paths) => paths.contains(path.0),
            Launch::Unreadable(_) => false,
        }
    }

    pub fn lacks(&self, path: PathId) -> bool {
        match self {
            Launch::Paths(paths) => !paths.contains(path.0),
            Launch::Unreadable(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningCopy {
    pub id: CopyId,
    pub app: &'static str,
    pub launch: Launch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CensusError {
    Unsupported(&'static str),
    Io(String),
}

impl fmt::Display for CensusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CensusError::Unsupported(reason) => formatter.write_str(reason),
            CensusError::Io(reason) => write!(formatter, "cannot list the running apps: {reason}"),
        }
    }
}

impl std::error::Error for CensusError {}

pub fn running(app: &AppRow) -> Result<Vec<RunningCopy>, CensusError> {
    platform::running(app)
}

pub fn still_runs(copy: CopyId) -> bool {
    qol_process::process_start_time(copy.pid)
        .is_some_and(|now| copy.started == 0 || now == copy.started)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_names_a_bare_command_and_a_unique_id() {
        for (index, app) in APPS.iter().enumerate() {
            assert!(!app.id.is_empty(), "row: {app:?}");
            assert!(!app.name.is_empty(), "row: {app:?}");
            assert!(!app.process.is_empty(), "row: {app:?}");
            assert!(!app.paths.is_empty(), "row: {app:?}");
            for word in [app.id, app.command] {
                assert!(!word.is_empty(), "row: {app:?}");
                assert!(!word.contains(['/', ' ', '\'', '"', ',']), "row: {app:?}");
                assert!(!word.starts_with('-'), "row: {app:?}");
            }
            assert_eq!(
                APPS.iter().position(|other| other.id == app.id),
                Some(index),
                "row: {app:?}"
            );
            assert_eq!(
                APPS.iter().position(|other| other.command == app.command),
                Some(index),
                "row: {app:?}"
            );
            assert_eq!(row(app.id), Some(app), "row: {app:?}");
            assert_eq!(by_command(app.command), Some(app), "row: {app:?}");
        }
    }

    #[test]
    fn only_discord_is_verified() {
        for app in APPS.iter() {
            let expected = if app.id == "discord" {
                Evidence::Verified
            } else {
                Evidence::Unverified
            };
            assert_eq!(app.evidence, expected, "row: {app:?}");
        }
    }

    #[test]
    fn an_id_or_command_outside_the_table_has_no_row() {
        for word in ["", "Discord", "discord ", "foo", "/usr/bin/discord"] {
            assert_eq!(row(word), None, "id: {word:?}");
            assert_eq!(by_command(word), None, "command: {word:?}");
        }
        assert_eq!(row("google-chrome-stable"), None);
        assert_eq!(by_command("google-chrome"), None);
    }

    #[test]
    fn the_paths_value_lists_every_path_id_comma_separated() {
        let two = AppRow {
            paths: &[GPU_CAPTURE, PathId("other")],
            ..APPS[0]
        };

        assert_eq!(APPS[0].paths_value(), "gpu_capture");
        assert_eq!(two.paths_value(), "gpu_capture,other");
    }

    #[test]
    fn a_launch_is_on_a_path_only_when_it_lists_it() {
        let listed = Launch::Paths(BTreeSet::from(["gpu_capture".to_string()]));
        let empty = Launch::Paths(BTreeSet::new());
        let unreadable = Launch::Unreadable("denied".into());
        let cases = [
            (&listed, true, false),
            (&empty, false, true),
            (&unreadable, false, false),
        ];
        for (launch, includes, lacks) in cases {
            assert_eq!(launch.includes(GPU_CAPTURE), includes, "launch: {launch:?}");
            assert_eq!(launch.lacks(GPU_CAPTURE), lacks, "launch: {launch:?}");
        }
    }

    #[test]
    fn a_copy_still_runs_only_with_the_same_start_time() {
        let pid = std::process::id();
        let started = qol_process::process_start_time(pid).unwrap();
        let cases = [
            (CopyId { pid, started }, true),
            (CopyId { pid, started: 0 }, true),
            (
                CopyId {
                    pid,
                    started: started + 1,
                },
                false,
            ),
            (
                CopyId {
                    pid: u32::MAX,
                    started,
                },
                false,
            ),
            (
                CopyId {
                    pid: u32::MAX,
                    started: 0,
                },
                false,
            ),
        ];
        for (copy, runs) in cases {
            assert_eq!(still_runs(copy), runs, "copy: {copy:?}");
        }
    }

    #[test]
    fn a_census_error_says_what_it_could_not_do() {
        assert_eq!(
            CensusError::Unsupported("Linux only").to_string(),
            "Linux only"
        );
        assert_eq!(
            CensusError::Io("no proc".into()).to_string(),
            "cannot list the running apps: no proc"
        );
    }
}
