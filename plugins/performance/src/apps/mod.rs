use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use qol_platform::CaptureRecipe;
use qol_sync::Mutex;

mod platform;
mod store;

pub const PATHS_VAR: &str = "QOL_PERFORMANCE_PATHS";

const PATH_SEPARATOR: &str = ",";

static REFRESH: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathId(pub &'static str);

pub const GPU_CAPTURE: PathId = PathId("gpu_capture");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    pub id: String,
    pub name: String,
    pub command: String,
    pub process: String,
    pub recipe: CaptureRecipe,
    pub paths: Vec<PathId>,
}

pub fn row(id: &str) -> Option<AppRow> {
    remembered().into_iter().find(|row| row.id == id)
}

pub fn by_command(command: &str) -> Option<AppRow> {
    remembered()
        .into_iter()
        .find(|row| row.command_name() == command)
}

pub fn remembered() -> Vec<AppRow> {
    store_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| store::parse(&text))
        .unwrap_or_default()
}

pub fn refresh(changed: impl Fn(&AppRow) -> bool) -> Result<Vec<AppRow>, CensusError> {
    let _turn = REFRESH.lock();
    let stored = remembered();
    let seen = platform::detect()?;
    let merged = store::merge(stored.clone(), seen, |app| {
        platform::entry_listed(app) || changed(app)
    });
    if merged != stored {
        remember(&merged);
    }
    Ok(merged)
}

fn store_path() -> Option<PathBuf> {
    platform::store_dir().map(|dir| dir.join(store::FILE))
}

fn remember(apps: &[AppRow]) {
    let Some(path) = store_path() else {
        log::warn!("the apps seen so far are not kept: no folder for the plugin state");
        return;
    };
    if let Err(error) = qol_fs::atomic_write(&path, store::render(apps).as_bytes()) {
        log::warn!(
            "cannot keep the apps seen so far at {}: {error}",
            path.display()
        );
    }
}

impl AppRow {
    pub fn detected(
        id: impl Into<String>,
        name: impl Into<String>,
        command: impl Into<String>,
        process: impl Into<String>,
    ) -> AppRow {
        AppRow {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            process: process.into(),
            recipe: CaptureRecipe::OzoneSwitch,
            paths: vec![GPU_CAPTURE],
        }
    }

    pub fn command_name(&self) -> &str {
        Path::new(&self.command)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.command)
    }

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
    pub app: String,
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
    let mut copies = platform::running(app)?;
    for copy in &mut copies {
        crate::start::launches::restore(copy, app.command_name());
    }
    Ok(copies)
}

pub fn still_runs(copy: CopyId) -> bool {
    qol_process::process_start_time(copy.pid)
        .is_some_and(|now| copy.started == 0 || now == copy.started)
}

#[cfg(test)]
impl AppRow {
    pub(crate) fn discord() -> AppRow {
        AppRow::detected("discord", "Discord", "/usr/bin/discord", "Discord")
    }

    pub(crate) fn slack() -> AppRow {
        AppRow::detected("slack", "Slack", "/usr/bin/slack", "slack")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_detected_app_takes_the_faster_path_by_the_ozone_switch() {
        let app = AppRow::discord();

        assert_eq!(app.recipe, CaptureRecipe::OzoneSwitch);
        assert_eq!(app.paths, vec![GPU_CAPTURE]);
        assert_eq!(app.paths_value(), "gpu_capture");
    }

    #[test]
    fn the_command_name_is_the_file_name_of_the_command() {
        let cases = [
            ("/usr/bin/discord", "discord"),
            ("/usr/share/code/code", "code"),
            ("slack", "slack"),
            ("/opt/My App/my-app", "my-app"),
        ];
        for (command, name) in cases {
            let app = AppRow::detected("id", "Name", command, "proc");

            assert_eq!(app.command_name(), name, "command: {command}");
        }
    }

    #[test]
    fn the_paths_value_lists_every_path_id_comma_separated() {
        let two = AppRow {
            paths: vec![GPU_CAPTURE, PathId("other")],
            ..AppRow::discord()
        };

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
