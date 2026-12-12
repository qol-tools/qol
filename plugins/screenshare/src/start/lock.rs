use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::StartError;

pub(super) const LOCK_FILE: &str = "daemon.lock";
pub(super) const CLAIMED_FILE: &str = "claimed";

const TAKE_ATTEMPTS: u32 = 20;
const TAKE_WAIT: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathState {
    Claimed,
    Released,
    DaemonGone,
}

pub(super) fn path_state(state_dir: &Path) -> PathState {
    if !daemon_alive(state_dir) {
        return PathState::DaemonGone;
    }
    if state_dir.join(CLAIMED_FILE).symlink_metadata().is_ok() {
        return PathState::Claimed;
    }
    PathState::Released
}

pub(super) fn take(state_dir: &Path) -> Result<File, StartError> {
    let path = state_dir.join(LOCK_FILE);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| StartError::io("open the daemon lock", &path, &error))?;
    for attempt in 1..=TAKE_ATTEMPTS {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if attempt < TAKE_ATTEMPTS => thread::sleep(TAKE_WAIT),
            Err(TryLockError::WouldBlock) => return Err(StartError::Held),
            Err(TryLockError::Error(error)) => {
                return Err(StartError::io("take the daemon lock", &path, &error))
            }
        }
    }
    Err(StartError::Held)
}

fn daemon_alive(state_dir: &Path) -> bool {
    let Ok(file) = File::open(state_dir.join(LOCK_FILE)) else {
        return false;
    };
    match file.try_lock_shared() {
        Err(TryLockError::WouldBlock) => true,
        Ok(()) | Err(TryLockError::Error(_)) => false,
    }
}

pub(super) fn mark_claimed(state_dir: &Path) -> Result<(), StartError> {
    let path = state_dir.join(CLAIMED_FILE);
    qol_fs::atomic_write(&path, b"")
        .map_err(|error| StartError::io("mark the path claimed", &path, &error))
}

pub(super) fn mark_released(state_dir: &Path) -> Result<(), StartError> {
    let path = state_dir.join(CLAIMED_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(StartError::io("mark the path released", &path, &error)),
    }
}
