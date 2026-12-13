use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use qol_process::ProcessEntry;

use crate::start::{AppRow, Launch, RunningCopy, StartError, ON_PATH_VAR};
use crate::PLUGIN_ID;

pub(crate) const OPENERS: &[&str] = &["xdg-open", "xdg-email"];

const RUNTIME_DIR_VAR: &str = "XDG_RUNTIME_DIR";
const HOME_VAR: &str = "HOME";
const SESSION_ID_VAR: &str = "XDG_SESSION_ID";
const SHIM_DIR: &str = ".local/bin";
const SESSIONS_DIR: &str = "/run/systemd/sessions";
const KERNEL_STAT: &str = "/proc/stat";
const OWN_PROCESS: &str = "/proc/self";
const SESSION_REALTIME: &str = "REALTIME=";
const KERNEL_BOOT: &str = "btime ";
const COMM_LEN: usize = 15;
const SHIM_MODE: u32 = 0o755;
const STATE_MODE: u32 = 0o700;
const OTHERS_BITS: u32 = 0o077;
const EXECUTE_BITS: u32 = 0o111;

pub(crate) fn state_dir() -> Result<PathBuf, StartError> {
    let runtime = std::env::var_os(RUNTIME_DIR_VAR)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| StartError::StateFolder(format!("{RUNTIME_DIR_VAR} is not set")))?;
    private_to_user(&runtime)?;
    Ok(runtime.join(PLUGIN_ID))
}

pub(crate) fn ensure_state_dir() -> Result<PathBuf, StartError> {
    let dir = state_dir()?;
    DirBuilder::new()
        .recursive(true)
        .mode(STATE_MODE)
        .create(&dir)
        .map_err(|error| StartError::io("create the state folder", &dir, &error))?;
    private_to_user(&dir)?;
    Ok(dir)
}

pub(crate) fn shim_dir() -> Option<PathBuf> {
    std::env::var_os(HOME_VAR)
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(SHIM_DIR))
}

pub(crate) fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.permissions().mode() & EXECUTE_BITS != 0
    })
}

pub(crate) fn create_executable(path: &Path, content: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(SHIM_MODE)
        .open(path)?
        .write_all(content)
}

pub(crate) fn exec(launch: &Launch) -> io::Error {
    let mut command = Command::new(&launch.program);
    command.args(&launch.args);
    for (name, value) in &launch.set {
        command.env(name, value);
    }
    qol_process::hide_console_window(&mut command);
    command.exec()
}

pub(crate) fn running_copies(app: &AppRow) -> io::Result<Vec<RunningCopy>> {
    let entries = qol_process::processes()?;
    Ok(top_copies(&entries, app.process)
        .into_iter()
        .map(|pid| RunningCopy {
            pid,
            started: qol_process::process_start_time(pid).unwrap_or(0),
            on_path: started_on_path(pid),
        })
        .collect())
}

pub(crate) fn login_age() -> Option<Duration> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let login = session_login().or_else(boot_time)?;
    now.checked_sub(login)
}

fn private_to_user(dir: &Path) -> Result<(), StartError> {
    let own_user = fs::metadata(OWN_PROCESS)
        .map_err(|error| StartError::io("read the user", Path::new(OWN_PROCESS), &error))?
        .uid();
    let metadata = fs::symlink_metadata(dir)
        .map_err(|error| StartError::io("read the folder", dir, &error))?;
    if metadata.is_dir() && metadata.uid() == own_user && metadata.mode() & OTHERS_BITS == 0 {
        return Ok(());
    }
    Err(StartError::StateFolder(format!(
        "{} is not a folder only this user can open",
        dir.display()
    )))
}

fn top_copies(entries: &[ProcessEntry], process: &str) -> Vec<u32> {
    let names: HashMap<u32, &str> = entries
        .iter()
        .map(|entry| (entry.pid, entry.exe.as_str()))
        .collect();
    entries
        .iter()
        .filter(|entry| comm_matches(&entry.exe, process))
        .filter(|entry| {
            !names
                .get(&entry.parent)
                .is_some_and(|parent| comm_matches(parent, process))
        })
        .map(|entry| entry.pid)
        .collect()
}

fn comm_matches(comm: &str, process: &str) -> bool {
    let wanted = &process.as_bytes()[..process.len().min(COMM_LEN)];
    comm.as_bytes() == wanted
}

fn started_on_path(pid: u32) -> bool {
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environ| marks_path(&environ))
}

fn marks_path(environ: &[u8]) -> bool {
    let prefix = format!("{ON_PATH_VAR}=");
    environ
        .split(|byte| *byte == 0)
        .any(|entry| entry.starts_with(prefix.as_bytes()))
}

fn session_login() -> Option<Duration> {
    let id = std::env::var(SESSION_ID_VAR)
        .ok()
        .filter(|id| !id.is_empty() && !id.contains('/'))?;
    session_realtime(&fs::read_to_string(Path::new(SESSIONS_DIR).join(id)).ok()?)
}

fn session_realtime(text: &str) -> Option<Duration> {
    text.lines()
        .find_map(|line| line.strip_prefix(SESSION_REALTIME))?
        .trim()
        .parse()
        .ok()
        .map(Duration::from_micros)
}

fn boot_time() -> Option<Duration> {
    kernel_boot(&fs::read_to_string(KERNEL_STAT).ok()?)
}

fn kernel_boot(text: &str) -> Option<Duration> {
    text.lines()
        .find_map(|line| line.strip_prefix(KERNEL_BOOT))?
        .trim()
        .parse()
        .ok()
        .map(Duration::from_secs)
}

#[cfg(test)]
mod tests;
