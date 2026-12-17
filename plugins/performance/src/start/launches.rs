use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::platform;
use crate::apps::{self, CopyId, Launch, RunningCopy};

const DIRECTORY: &str = "launches";

#[derive(Serialize, Deserialize)]
struct Record {
    command: String,
    paths: BTreeSet<String>,
}

pub(super) fn record(command: &str, paths: &str) -> Option<PathBuf> {
    let dir = platform::state_dir().ok()?.join(DIRECTORY);
    let pid = std::process::id();
    let started = qol_process::process_start_time(pid)?;
    let id = CopyId { pid, started };
    match write(&dir, id, command, paths) {
        Ok(path) => Some(path),
        Err(error) => {
            log::warn!("Could not record the launch of {command}: {error}");
            None
        }
    }
}

pub(crate) fn restore(copy: &mut RunningCopy, command: &str) {
    if let Ok(dir) = platform::state_dir() {
        restore_in(&dir.join(DIRECTORY), copy, command);
    }
}

fn restore_in(dir: &Path, copy: &mut RunningCopy, command: &str) {
    if matches!(&copy.launch, Launch::Paths(paths) if !paths.is_empty()) {
        return;
    }
    if let Some(paths) = read(dir, copy.id, command) {
        copy.launch = Launch::Paths(paths);
    }
}

fn file(dir: &Path, id: CopyId) -> PathBuf {
    dir.join(format!("{}-{}", id.pid, id.started))
}

fn write(dir: &Path, id: CopyId, command: &str, paths: &str) -> io::Result<PathBuf> {
    prune(dir);
    let record = Record {
        command: command.to_owned(),
        paths: paths.split(',').map(str::to_owned).collect(),
    };
    let path = file(dir, id);
    qol_fs::atomic_write(&path, &serde_json::to_vec(&record)?)?;
    Ok(path)
}

fn read(dir: &Path, id: CopyId, command: &str) -> Option<BTreeSet<String>> {
    if id.started == 0 {
        return None;
    }
    let record: Record = serde_json::from_slice(&fs::read(file(dir, id)).ok()?).ok()?;
    (record.command == command).then_some(record.paths)
}

fn prune(dir: &Path) {
    let Ok(files) = fs::read_dir(dir) else {
        return;
    };
    for entry in files.flatten() {
        let name = entry.file_name();
        let Some((pid, started)) = name.to_str().and_then(|name| name.split_once('-')) else {
            continue;
        };
        let (Ok(pid), Ok(started)) = (pid.parse(), started.parse()) else {
            continue;
        };
        if !apps::still_runs(CopyId { pid, started }) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_clears_its_environment_keeps_its_capture_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut copy = RunningCopy {
            id: CopyId {
                pid: 7,
                started: 42,
            },
            app: "discord".into(),
            launch: Launch::Paths(BTreeSet::new()),
        };
        restore_in(dir.path(), &mut copy, "discord");
        assert!(copy.launch.lacks(apps::GPU_CAPTURE));
        write(dir.path(), copy.id, "discord", "gpu_capture").unwrap();
        restore_in(dir.path(), &mut copy, "discord");
        assert!(copy.launch.includes(apps::GPU_CAPTURE));
        assert!(!copy.launch.lacks(apps::GPU_CAPTURE));
    }

    #[test]
    fn a_launch_belongs_only_to_the_same_command_and_process_lifetime() {
        let dir = tempfile::tempdir().unwrap();
        let pid = std::process::id();
        let started = qol_process::process_start_time(pid).unwrap();
        let id = CopyId { pid, started };
        let previous = CopyId {
            pid,
            started: started - 1,
        };
        let stale = write(dir.path(), previous, "discord", "gpu_capture").unwrap();
        assert!(read(dir.path(), id, "discord").is_none());
        write(dir.path(), id, "discord", "gpu_capture").unwrap();
        assert!(!stale.exists());
        assert!(read(dir.path(), id, "signal").is_none());
        prune(dir.path());
        let paths = read(dir.path(), id, "discord").unwrap();
        assert!(paths.contains(apps::GPU_CAPTURE.0));
    }
}
