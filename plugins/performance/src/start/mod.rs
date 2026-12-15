use std::collections::BTreeSet;
use std::convert::Infallible;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use qol_platform::CaptureSession;
use qol_sync::Mutex;

use crate::apps::{self, AppRow, CensusError, RunningCopy, GPU_CAPTURE};
use crate::capture_path::{PathError, Shims};
use crate::host_change::{self, ChangeState};

use self::breaker::Breaker;
use self::shim::ShimFile;

mod breaker;
pub(crate) mod launches;
mod lock;
mod notice;
mod platform;
mod search;
mod shim;

pub use breaker::{BreakerVerdict, ShareOutcome};
pub use lock::PathState;
pub use notice::Notice;

const SEARCH_PATH_VAR: &str = "PATH";
const OPENERS_DIR: &str = "openers";
const SHIM_MODE: u32 = 0o755;

static HELD: OnceLock<File> = OnceLock::new();
static SHIMS: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRequest {
    pub command: String,
    pub real: Option<PathBuf>,
    pub args: Vec<OsString>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub set: Vec<(OsString, OsString)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    NotFound(String),
    Exec {
        program: PathBuf,
        reason: String,
    },
    StateFolder(String),
    PluginBinary(String),
    Held,
    NotHeld,
    Io {
        action: &'static str,
        path: PathBuf,
        reason: String,
    },
    Unsupported(&'static str),
}

impl StartError {
    fn io(action: &'static str, path: &Path, error: &dyn fmt::Display) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(command) => write!(
                formatter,
                "no `{command}` other than the start shim is on PATH"
            ),
            Self::Exec { program, reason } => {
                write!(formatter, "cannot start {}: {reason}", program.display())
            }
            Self::StateFolder(reason) => {
                write!(formatter, "no folder for the path state: {reason}")
            }
            Self::PluginBinary(reason) => {
                write!(formatter, "cannot find the plugin binary: {reason}")
            }
            Self::Held => {
                formatter.write_str("another qol-performance daemon holds the GPU capture path")
            }
            Self::NotHeld => formatter.write_str("this daemon does not hold the GPU capture path"),
            Self::Io {
                action,
                path,
                reason,
            } => write!(formatter, "cannot {action} at {}: {reason}", path.display()),
            Self::Unsupported(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for StartError {}

impl From<StartError> for PathError {
    fn from(error: StartError) -> Self {
        PathError::Shims(error.to_string())
    }
}

pub struct AppShims;

impl Shims for AppShims {
    fn install_shims(&self) -> Result<(), PathError> {
        hold_daemon_lock()?;
        let _guard = SHIMS.lock();
        install_in(&Layout::current()?, &turned_on())?;
        Ok(())
    }

    fn remove_shims(&self) -> Result<(), PathError> {
        let _guard = SHIMS.lock();
        if HELD.get().is_none() {
            return Err(StartError::NotHeld.into());
        }
        remove_in(&Layout::current()?)?;
        Ok(())
    }

    fn running_on_path(&self) -> Result<Vec<u32>, PathError> {
        running_on_path_with(&apps::remembered(), apps::running)
    }
}

pub fn run(request: &StartRequest) -> Result<Infallible, StartError> {
    let search_path = std::env::var_os(SEARCH_PATH_VAR).unwrap_or_default();
    let program = resolve_program(request, &search_path)?;
    let on_path = if request.real.is_none() && host_change::is_wrapper(&program) {
        None
    } else {
        on_path(&request.command, &search_path)
    };
    let launch = plan_launch(request, program, on_path.as_ref());
    let record = on_path
        .as_ref()
        .and_then(|path| launches::record(&request.command, &path.paths));
    let error = platform::exec(&launch);
    if let Some(file) = record {
        let _ = std::fs::remove_file(file);
    }
    Err(StartError::Exec {
        program: launch.program,
        reason: error.to_string(),
    })
}

fn resolve_program(request: &StartRequest, search_path: &OsStr) -> Result<PathBuf, StartError> {
    if let Some(real) = &request.real {
        return Ok(real.clone());
    }
    let own_shim = platform::shim_dir().map(|dir| dir.join(&request.command));
    search::real_program(&request.command, search_path, own_shim.as_deref())
        .ok_or_else(|| StartError::NotFound(request.command.clone()))
}

pub fn hold_daemon_lock() -> Result<(), StartError> {
    if HELD.get().is_some() {
        return Ok(());
    }
    let layout = Layout::current()?;
    let file = lock::take(&layout.state_dir)?;
    remove_in(&layout)?;
    if HELD.set(file).is_err() {
        log::debug!("this daemon already holds the GPU capture path");
    }
    Ok(())
}

pub fn notices_after_claim() -> Result<Vec<Notice>, StartError> {
    let layout = Layout::current()?;
    let candidates = candidates_in(&layout, &apps::remembered(), apps::running);
    let right_after_login = notice::right_after_login(platform::login_age());
    let path = layout.state_dir.join(notice::NOTIFIED_FILE);
    let previous = seen_notices(&path);
    let (due, current) = notice::due(candidates, &previous, right_after_login);
    if current != previous {
        qol_fs::atomic_write(&path, notice::render_seen(&current).as_bytes())
            .map_err(|error| StartError::io("keep the notices already shown", &path, &error))?;
    }
    Ok(due)
}

pub fn refresh_shims() -> Result<(), StartError> {
    let _guard = SHIMS.lock();
    let layout = Layout::current()?;
    if lock::path_state(&layout.state_dir) == PathState::Claimed {
        for app in apps::remembered() {
            sync_shim(&layout, &app, host_change::state(&app) == ChangeState::On)?;
        }
    }
    Ok(())
}

pub(crate) fn launcher_changed(app: &AppRow, enabled: bool) {
    let _guard = SHIMS.lock();
    if let Err(error) = Layout::current().and_then(|layout| sync_shim(&layout, app, enabled)) {
        log::warn!("cannot update the start shim for {}: {error}", app.name);
    }
}

fn sync_shim(layout: &Layout, app: &AppRow, enabled: bool) -> Result<(), StartError> {
    if enabled && lock::path_state(&layout.state_dir) == PathState::Claimed {
        if let Some(dir) = layout.reachable_shim_dir() {
            install_shim(&layout.plugin, dir, app);
        }
    } else if let Some(dir) = &layout.shim_dir {
        let path = dir.join(app.command_name());
        shim::remove_if_ours(&path)
            .map_err(|error| StartError::io("remove the start shim", &path, &error))?;
    }
    Ok(())
}

fn turned_on() -> Vec<AppRow> {
    apps::remembered()
        .into_iter()
        .filter(|app| host_change::state(app) == ChangeState::On)
        .collect()
}

pub fn record_share(outcome: &ShareOutcome) -> Result<BreakerVerdict, StartError> {
    static UPDATES: Mutex<()> = Mutex::new(());
    let _turn = UPDATES.lock();
    record_share_in(&platform::ensure_state_dir()?, outcome)
}

pub fn switched_off() -> Result<Option<String>, StartError> {
    let state_dir = platform::ensure_state_dir()?;
    Ok(read_breaker(&state_dir).off_reason().map(str::to_string))
}

struct Layout {
    shim_dir: Option<PathBuf>,
    state_dir: PathBuf,
    plugin: PathBuf,
    search_path: OsString,
}

impl Layout {
    fn current() -> Result<Layout, StartError> {
        let plugin =
            std::env::current_exe().map_err(|error| StartError::PluginBinary(error.to_string()))?;
        Ok(Layout {
            shim_dir: platform::shim_dir(),
            state_dir: platform::ensure_state_dir()?,
            plugin,
            search_path: std::env::var_os(SEARCH_PATH_VAR).unwrap_or_default(),
        })
    }

    fn reachable_shim_dir(&self) -> Option<&Path> {
        self.shim_dir
            .as_deref()
            .filter(|dir| dir.is_dir() && search::holds_dir(&self.search_path, dir))
    }
}

struct OnPath {
    session: CaptureSession,
    paths: String,
    search_path: Option<OsString>,
}

fn on_path(command: &str, search_path: &OsStr) -> Option<OnPath> {
    let app = apps::by_command(command)?;
    let state_dir = platform::state_dir().ok()?;
    capture_launch(&app, &state_dir, search_path, host_change::state)
}

fn capture_launch(
    app: &AppRow,
    state_dir: &Path,
    search_path: &OsStr,
    state: impl FnOnce(&AppRow) -> ChangeState,
) -> Option<OnPath> {
    if lock::path_state(state_dir) != PathState::Claimed || state(app) != ChangeState::On {
        return None;
    }
    let session = qol_platform::capture_session(app.recipe);
    let paths = app.paths_value();
    if session.opener_env.is_empty() {
        return Some(OnPath {
            session,
            paths,
            search_path: None,
        });
    }
    match openers(state_dir, app.command_name(), search_path, &session) {
        Ok(search_path) => Some(OnPath {
            session,
            paths,
            search_path: Some(search_path),
        }),
        Err(error) => {
            log::warn!("{} starts the old way: {error}", app.name);
            None
        }
    }
}

fn plan_launch(request: &StartRequest, program: PathBuf, on_path: Option<&OnPath>) -> Launch {
    let Some(on_path) = on_path else {
        return Launch {
            program,
            args: request.args.clone(),
            set: Vec::new(),
        };
    };
    let mut set = on_path.session.set.clone();
    set.push((
        OsString::from(apps::PATHS_VAR),
        OsString::from(&on_path.paths),
    ));
    if let Some(search_path) = &on_path.search_path {
        set.push((OsString::from(SEARCH_PATH_VAR), search_path.clone()));
    }
    Launch {
        program,
        args: on_path
            .session
            .leading_args
            .iter()
            .chain(&request.args)
            .cloned()
            .collect(),
        set,
    }
}

fn openers(
    state_dir: &Path,
    command: &str,
    search_path: &OsStr,
    session: &CaptureSession,
) -> Result<OsString, StartError> {
    let dir = state_dir.join(OPENERS_DIR).join(command);
    for name in platform::OPENERS {
        let Some(opener) = search::real_program(name, search_path, None) else {
            continue;
        };
        let path = dir.join(name);
        qol_fs::atomic_write_durable_mode(
            &path,
            &shim::opener_shim(&opener, &session.opener_env),
            SHIM_MODE,
        )
        .map_err(|error| StartError::io("write an opener shim", &path, &error))?;
    }
    std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(search_path)))
        .map_err(|error| StartError::io("put the opener shims on PATH", &dir, &error))
}

fn install_in(layout: &Layout, apps: &[AppRow]) -> Result<(), StartError> {
    match layout.reachable_shim_dir() {
        Some(shim_dir) => {
            for app in apps {
                install_shim(&layout.plugin, shim_dir, app);
            }
        }
        None => log::warn!(
            "no start shim is written: {} is not a folder on PATH",
            layout
                .shim_dir
                .as_deref()
                .map_or_else(|| "~/.local/bin".into(), |dir| dir.display().to_string())
        ),
    }
    lock::mark_claimed(&layout.state_dir)
}

fn install_shim(plugin: &Path, shim_dir: &Path, app: &AppRow) {
    let path = shim_dir.join(app.command_name());
    let text = shim::start_shim(plugin, &path, app.command_name());
    let written = match shim::classify(&path) {
        Ok(ShimFile::Absent) => platform::create_executable(&path, &text),
        Ok(ShimFile::Ours) => qol_fs::atomic_write_durable_mode(&path, &text, SHIM_MODE),
        Ok(ShimFile::Foreign) => {
            log::warn!(
                "{} is not a file qol wrote, so {} starts outside the GPU path",
                path.display(),
                app.name
            );
            return;
        }
        Err(error) => Err(error),
    };
    if let Err(error) = written {
        log::warn!("cannot write the start shim {}: {error}", path.display());
    }
}

fn remove_in(layout: &Layout) -> Result<(), StartError> {
    lock::mark_released(&layout.state_dir)?;
    if let Some(shim_dir) = &layout.shim_dir {
        remove_shims_in(shim_dir);
    }
    let openers = layout.state_dir.join(OPENERS_DIR);
    match std::fs::remove_dir_all(&openers) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => log::warn!("cannot remove {}: {error}", openers.display()),
    }
    Ok(())
}

fn remove_shims_in(shim_dir: &Path) {
    let Ok(listing) = std::fs::read_dir(shim_dir) else {
        return;
    };
    for path in listing.flatten().map(|file| file.path()) {
        if let Err(error) = shim::remove_if_ours(&path) {
            log::warn!("cannot remove the start shim {}: {error}", path.display());
        }
    }
}

fn candidates_in(
    layout: &Layout,
    apps: &[AppRow],
    copies: impl Fn(&AppRow) -> Result<Vec<RunningCopy>, CensusError>,
) -> Vec<Notice> {
    let mut notices = Vec::new();
    if let Some(dir) = &layout.shim_dir {
        if layout.reachable_shim_dir().is_none() {
            notices.push(Notice::ShimsOffPath { dir: dir.clone() });
        }
    }
    for app in apps {
        if let Some(path) = layout
            .shim_dir
            .as_ref()
            .map(|dir| dir.join(app.command_name()))
        {
            if shim::classify(&path).is_ok_and(|file| file == ShimFile::Foreign) {
                notices.push(Notice::ForeignShim {
                    name: app.name.clone(),
                    path,
                });
            }
        }
        match copies(app) {
            Ok(running) => notices.extend(
                running
                    .into_iter()
                    .filter(|copy| copy.launch.lacks(GPU_CAPTURE))
                    .map(|copy| Notice::RunningOutside {
                        name: app.name.clone(),
                        command: app.command_name().to_string(),
                        pid: copy.id.pid,
                        started: copy.id.started,
                    }),
            ),
            Err(error) => log::debug!("cannot list the running copies of {}: {error}", app.name),
        }
    }
    notices
}

fn running_on_path_with(
    apps: &[AppRow],
    copies: impl Fn(&AppRow) -> Result<Vec<RunningCopy>, CensusError>,
) -> Result<Vec<u32>, PathError> {
    let mut pids = Vec::new();
    for app in apps {
        let running = copies(app).map_err(|error| {
            PathError::Shims(format!(
                "cannot list the running copies of {}: {error}",
                app.name
            ))
        })?;
        pids.extend(
            running
                .into_iter()
                .filter(|copy| copy.launch.includes(GPU_CAPTURE))
                .map(|copy| copy.id.pid),
        );
    }
    Ok(pids)
}

fn record_share_in(state_dir: &Path, outcome: &ShareOutcome) -> Result<BreakerVerdict, StartError> {
    let path = state_dir.join(breaker::BREAKER_FILE);
    let (next, verdict) = read_breaker(state_dir).after(outcome);
    qol_fs::atomic_write(&path, next.render().as_bytes())
        .map_err(|error| StartError::io("keep the failed-share count", &path, &error))?;
    Ok(verdict)
}

fn read_breaker(state_dir: &Path) -> Breaker {
    std::fs::read_to_string(state_dir.join(breaker::BREAKER_FILE))
        .map(|text| Breaker::parse(&text))
        .unwrap_or(Breaker::Counting(0))
}

fn seen_notices(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .map(|text| notice::parse_seen(&text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(command: &str, args: &[&str]) -> StartRequest {
        StartRequest {
            command: command.into(),
            real: None,
            args: args.iter().map(OsString::from).collect(),
        }
    }

    fn session(leading: &[&str], openers: Option<&str>) -> OnPath {
        OnPath {
            session: CaptureSession {
                set: vec![(OsString::from("A_TYPE"), OsString::from("b"))],
                leading_args: leading.iter().map(OsString::from).collect(),
                opener_env: Vec::new(),
            },
            paths: "gpu_capture,other".into(),
            search_path: openers.map(OsString::from),
        }
    }

    #[test]
    fn a_stock_start_changes_nothing() {
        let start = request("foo", &["--x", "a b", "", "--", "help"]);
        let launch = plan_launch(&start, PathBuf::from("/a/foo"), None);

        assert_eq!(
            launch,
            Launch {
                program: PathBuf::from("/a/foo"),
                args: start.args.clone(),
                set: Vec::new(),
            }
        );
    }

    #[test]
    fn a_start_on_the_path_adds_the_session_and_keeps_every_argument_after_it() {
        let start = request("foo", &["--x", "a b"]);
        let cases = [
            (session(&[], None), vec!["--x", "a b"], None),
            (
                session(&["--lead"], Some("/s/openers:/a")),
                vec!["--lead", "--x", "a b"],
                Some("/s/openers:/a"),
            ),
        ];
        for (on_path, args, search_path) in cases {
            let launch = plan_launch(&start, PathBuf::from("/a/foo"), Some(&on_path));

            let mut set = vec![
                (OsString::from("A_TYPE"), OsString::from("b")),
                (
                    OsString::from(apps::PATHS_VAR),
                    OsString::from("gpu_capture,other"),
                ),
            ];
            if let Some(search_path) = search_path {
                set.push((OsString::from("PATH"), OsString::from(search_path)));
            }
            assert_eq!(launch.program, PathBuf::from("/a/foo"), "args: {args:?}");
            assert_eq!(
                launch.args,
                args.iter().map(OsString::from).collect::<Vec<_>>(),
                "args: {args:?}"
            );
            assert_eq!(launch.set, set, "args: {args:?}");
        }
    }

    #[test]
    fn only_copies_started_on_the_path_keep_the_route() {
        let copy = |pid, launch| RunningCopy {
            id: apps::CopyId { pid, started: 1 },
            app: "foo".into(),
            launch,
        };
        let paths =
            |ids: &[&str]| apps::Launch::Paths(ids.iter().map(|id| id.to_string()).collect());
        let apps = [AppRow::discord(), AppRow::slack()];
        let listed = running_on_path_with(&apps, |app: &AppRow| {
            if app.id != "discord" {
                return Ok(Vec::new());
            }
            Ok(vec![
                copy(1, paths(&["gpu_capture"])),
                copy(2, paths(&[])),
                copy(3, paths(&["other", "gpu_capture"])),
                copy(4, apps::Launch::Unreadable("denied".into())),
            ])
        });
        let unlisted =
            running_on_path_with(&apps, |_: &AppRow| Err(CensusError::Io("no proc".into())));

        assert_eq!(listed, Ok(vec![1, 3]));
        assert!(matches!(unlisted, Err(PathError::Shims(reason)) if reason.contains("no proc")));
    }

    #[test]
    fn a_requested_program_replaces_the_path_search() {
        let mut start = request("qol-test-app-not-on-any-path", &[]);
        let search_path = OsString::from("/qol-test-empty");

        assert_eq!(
            resolve_program(&start, &search_path),
            Err(StartError::NotFound("qol-test-app-not-on-any-path".into()))
        );

        start.real = Some(PathBuf::from("/a/app.qol-real"));
        assert_eq!(
            resolve_program(&start, &search_path),
            Ok(PathBuf::from("/a/app.qol-real"))
        );
    }

    #[test]
    fn a_path_error_carries_the_start_reason() {
        let cases = [
            (StartError::Held, "another qol-performance daemon"),
            (StartError::NotHeld, "does not hold"),
            (
                StartError::NotFound("foo".into()),
                "no `foo` other than the start shim",
            ),
            (
                StartError::io("write", Path::new("/a/b"), &"denied"),
                "cannot write at /a/b: denied",
            ),
        ];
        for (error, words) in cases {
            let PathError::Shims(reason) = PathError::from(error.clone()) else {
                panic!("error: {error:?}");
            };
            assert!(reason.contains(words), "error: {error:?} reason: {reason}");
        }
    }
}
