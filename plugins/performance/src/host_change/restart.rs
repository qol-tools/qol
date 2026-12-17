use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use qol_windowing::clients::{self, Client};

use crate::apps::{self, CopyId};

use super::Applied;

const STOP_WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(100);

pub(super) fn restart(launcher: &Path, copies: &[CopyId]) -> Applied {
    restart_with(
        copies,
        clients::list,
        apps::still_runs,
        |pid| {
            let _ = qol_process::signal_term_pid(pid);
        },
        || qol_process::spawn_detached(&mut Command::new(launcher)),
    )
}

fn restart_with(
    copies: &[CopyId],
    list_clients: impl FnOnce() -> Vec<Client>,
    still_runs: impl Fn(CopyId) -> bool,
    stop: impl Fn(u32),
    reopen: impl FnOnce() -> std::io::Result<()>,
) -> Applied {
    if copies.is_empty() {
        return Applied::Done;
    }
    let clients = list_clients();
    let mut running = Vec::new();
    let mut background = Vec::new();
    for &copy in copies {
        if copy.started == 0 || !still_runs(copy) {
            continue;
        }
        if has_window(&clients, copy) {
            stop(copy.pid);
            running.push(copy);
        } else {
            background.push(copy);
        }
    }
    if running.is_empty() {
        return finished(background);
    }
    let survivors = wait_for_exit(&running, STOP_WAIT, still_runs);
    if survivors.len() < running.len() {
        if let Err(error) = reopen() {
            return Applied::ReopenFailed(error.to_string());
        }
    }
    if survivors.is_empty() {
        finished(background)
    } else {
        Applied::DoneAppsStillOld(survivors)
    }
}

fn has_window(clients: &[Client], copy: CopyId) -> bool {
    clients.iter().any(|client| client.pid == Some(copy.pid))
}

fn finished(background: Vec<CopyId>) -> Applied {
    if background.is_empty() {
        Applied::Done
    } else {
        Applied::LeftInBackground(background)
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

    fn window(pid: u32) -> Client {
        Client {
            window: pid,
            pid: Some(pid),
            title: String::new(),
            class: String::new(),
            x: 0,
            y: 0,
            width: 100,
            height: 100,
            minimized: false,
        }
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
            || vec![window(7)],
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
            || vec![window(7)],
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
    fn a_copy_with_no_window_is_neither_stopped_nor_reopened() {
        let result = restart_with(
            &[copy(7)],
            Vec::new,
            |_| true,
            |_| panic!("must keep running"),
            || panic!("must stay closed"),
        );
        assert_eq!(result, Applied::LeftInBackground(vec![copy(7)]));
    }

    #[test]
    fn a_minimized_window_still_counts_as_a_window() {
        let running = Cell::new(true);
        let reopened = Cell::new(false);
        let mut minimized = window(7);
        minimized.minimized = true;
        let result = restart_with(
            &[copy(7)],
            || vec![minimized],
            |_| running.get(),
            |_| running.set(false),
            || {
                reopened.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Applied::Done);
        assert!(reopened.get());
    }

    #[test]
    fn a_windowed_and_a_windowless_copy_restart_only_the_windowed_one() {
        let alive = Cell::new([true, true]);
        let stopped = Cell::new(Vec::new());
        let reopened = Cell::new(false);
        let result = restart_with(
            &[copy(7), copy(8)],
            || vec![window(7), window(99)],
            |copy| alive.get()[usize::try_from(copy.pid - 7).expect("small pid")],
            |pid| {
                let mut seen = stopped.take();
                seen.push(pid);
                stopped.set(seen);
                let mut now = alive.get();
                now[0] = false;
                alive.set(now);
            },
            || {
                reopened.set(true);
                Ok(())
            },
        );
        assert_eq!(result, Applied::LeftInBackground(vec![copy(8)]));
        assert_eq!(stopped.take(), vec![7]);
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
