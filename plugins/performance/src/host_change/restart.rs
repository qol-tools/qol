use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::apps::{self, CopyId};

use super::Applied;

const STOP_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(100);

pub(super) fn restart(launcher: &Path, copies: &[CopyId]) -> Applied {
    restart_with(
        copies,
        apps::still_runs,
        |pid| {
            let _ = qol_process::signal_term_pid(pid);
        },
        || qol_process::spawn_detached(&mut Command::new(launcher)),
    )
}

fn restart_with(
    copies: &[CopyId],
    still_runs: impl Fn(CopyId) -> bool,
    stop: impl Fn(u32),
    reopen: impl FnOnce() -> std::io::Result<()>,
) -> Applied {
    let mut running = Vec::new();
    for &copy in copies {
        if copy.started != 0 && still_runs(copy) {
            stop(copy.pid);
            running.push(copy);
        }
    }
    if running.is_empty() {
        return Applied::Done;
    }
    let survivors = wait_for_exit(&running, STOP_WAIT, still_runs);
    if survivors.len() < running.len() {
        if let Err(error) = reopen() {
            return Applied::ReopenFailed(error.to_string());
        }
    }
    if survivors.is_empty() {
        Applied::Done
    } else {
        Applied::DoneAppsStillOld(survivors)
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn copy(pid: u32) -> CopyId {
        CopyId { pid, started: 1 }
    }

    #[test]
    fn no_copies_means_nothing_is_stopped_or_reopened() {
        let result = restart(Path::new("/nonexistent/launcher"), &[]);
        assert_eq!(result, Applied::Done);
    }

    #[test]
    fn a_copy_closed_during_authentication_stays_closed() {
        let result = restart_with(
            &[copy(7)],
            |_| false,
            |_| panic!("already closed"),
            || panic!("must stay closed"),
        );
        assert_eq!(result, Applied::Done);
    }

    #[test]
    fn a_running_copy_is_stopped_before_the_restored_launcher_runs() {
        let running = Cell::new(true);
        let reopened = Cell::new(false);
        let result = restart_with(
            &[copy(7)],
            |_| running.get(),
            |pid| {
                assert_eq!(pid, 7);
                running.set(false);
            },
            || {
                assert!(!running.get());
                reopened.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Applied::Done);
        assert!(reopened.get());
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
