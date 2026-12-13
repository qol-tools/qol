use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::apps::{self, AppRow, CopyId};

use super::{Applied, ChangeError};

const STOP_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(100);

pub(super) fn restart(
    app: &AppRow,
    launcher: &Path,
    copies: &[CopyId],
) -> Result<Applied, ChangeError> {
    if copies.is_empty() {
        return Ok(Applied::Done);
    }
    for copy in copies.iter().filter(|copy| apps::still_runs(**copy)) {
        let _ = qol_process::signal_term_pid(copy.pid);
    }
    let survivors = wait_for_exit(copies, STOP_WAIT, apps::still_runs);
    if survivors.len() == copies.len() {
        return Ok(Applied::DoneAppsStillOld(survivors));
    }
    reopen(app, launcher)?;
    if survivors.is_empty() {
        Ok(Applied::Done)
    } else {
        Ok(Applied::DoneAppsStillOld(survivors))
    }
}

fn wait_for_exit(
    copies: &[CopyId],
    timeout: Duration,
    still_runs: impl Fn(CopyId) -> bool,
) -> Vec<CopyId> {
    let deadline = Instant::now() + timeout;
    loop {
        let survivors: Vec<CopyId> = copies
            .iter()
            .copied()
            .filter(|copy| still_runs(*copy))
            .collect();
        if survivors.is_empty() || Instant::now() >= deadline {
            return survivors;
        }
        thread::sleep(POLL);
    }
}

fn reopen(app: &AppRow, launcher: &Path) -> Result<(), ChangeError> {
    qol_process::spawn_detached(&mut Command::new(launcher)).map_err(|error| {
        ChangeError::Failed(format!(
            "The faster path is on, but {} did not reopen by itself: {error}. Open it again.",
            app.name
        ))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn copy(pid: u32) -> CopyId {
        CopyId { pid, started: 1 }
    }

    #[test]
    fn no_copies_means_nothing_is_stopped_or_reopened() {
        let app = apps::by_command("discord").expect("the app table lists Discord");
        let result = restart(app, Path::new("/nonexistent/launcher"), &[]);
        assert_eq!(result, Ok(Applied::Done));
    }

    #[test]
    fn the_wait_returns_the_copies_that_outlast_the_timeout() {
        let copies = [copy(1), copy(2), copy(3)];
        let cases = [
            ("all gone", vec![], vec![]),
            ("one left", vec![2], vec![copy(2)]),
            ("all left", vec![1, 2, 3], vec![copy(1), copy(2), copy(3)]),
        ];
        for (label, alive, expected) in cases {
            let left = wait_for_exit(&copies, Duration::ZERO, |copy| alive.contains(&copy.pid));
            assert_eq!(left, expected, "case: {label}");
        }
    }

    #[test]
    fn the_wait_ends_as_soon_as_the_last_copy_quits() {
        let copies = [copy(7)];
        let polls = Cell::new(0);
        let left = wait_for_exit(&copies, Duration::from_secs(30), |_| {
            polls.set(polls.get() + 1);
            polls.get() < 3
        });
        assert!(left.is_empty());
        assert_eq!(polls.get(), 3);
    }
}
