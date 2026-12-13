use std::collections::{BTreeSet, HashMap};
use std::fs;

use qol_process::ProcessEntry;

use crate::apps::{AppRow, CensusError, CopyId, Launch, RunningCopy, PATHS_VAR};

const COMM_LEN: usize = 15;
const PATH_SEPARATOR: char = ',';

pub(crate) fn running(app: &AppRow) -> Result<Vec<RunningCopy>, CensusError> {
    let entries = qol_process::processes().map_err(|error| CensusError::Io(error.to_string()))?;
    Ok(top_copies(&entries, app.process)
        .into_iter()
        .map(|pid| RunningCopy {
            id: CopyId {
                pid,
                started: qol_process::process_start_time(pid).unwrap_or(0),
            },
            app: app.id,
            launch: launch_of(pid),
        })
        .collect())
}

fn launch_of(pid: u32) -> Launch {
    match fs::read(format!("/proc/{pid}/environ")) {
        Ok(environ) => Launch::Paths(paths_in(&environ)),
        Err(error) => Launch::Unreadable(error.to_string()),
    }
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

fn paths_in(environ: &[u8]) -> BTreeSet<String> {
    let prefix = format!("{PATHS_VAR}=");
    environ
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(prefix.as_bytes()))
        .map(|value| {
            String::from_utf8_lossy(value)
                .split(PATH_SEPARATOR)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
