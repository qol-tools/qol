use std::thread;
use std::time::Duration;

use qol_plugin_daemon::notification::{self, Notification, NotificationLevel};

use crate::capture_path::PathError;
use crate::start::{self, Notice, StartError};

const SWITCHED_OFF_KEY: &str = "switched-off";
const CLAIM_FAILED_KEY: &str = "claim-failed";
const WATCH_EVERY: Duration = Duration::from_secs(2);
const CLOSED_SHOWN_FOR: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq, Eq)]
struct OldWayCopy {
    key: String,
    name: &'static str,
    pid: u32,
    started: u64,
}

pub(super) fn announce(notices: Result<Vec<Notice>, StartError>) {
    match notices {
        Ok(notices) => {
            notices.iter().for_each(|notice| show(&toast(notice)));
            watch_until_closed(notices.iter().filter_map(old_way_copy).collect());
        }
        Err(error) => log::warn!("cannot tell which apps run outside the GPU path: {error}"),
    }
}

fn old_way_copy(notice: &Notice) -> Option<OldWayCopy> {
    match notice {
        Notice::RunningOutside {
            name, pid, started, ..
        } => Some(OldWayCopy {
            key: notice.key(),
            name: *name,
            pid: *pid,
            started: *started,
        }),
        Notice::ForeignShim { .. } | Notice::ShimsOffPath { .. } => None,
    }
}

fn watch_until_closed(mut open: Vec<OldWayCopy>) {
    if open.is_empty() {
        return;
    }
    let spawned = thread::Builder::new()
        .name("screenshare-old-way".into())
        .spawn(move || {
            while !open.is_empty() {
                thread::sleep(WATCH_EVERY);
                let still_runs = |copy: &OldWayCopy| start::copy_still_runs(copy.pid, copy.started);
                for closed in take_closed(&mut open, still_runs) {
                    show(&closed_toast(&closed));
                }
            }
        });
    if let Err(error) = spawned {
        log::warn!("the old way notices stay up after their apps quit: {error}");
    }
}

fn take_closed(
    open: &mut Vec<OldWayCopy>,
    still_runs: impl Fn(&OldWayCopy) -> bool,
) -> Vec<OldWayCopy> {
    let (running, closed) = std::mem::take(open).into_iter().partition(still_runs);
    *open = running;
    closed
}

fn closed_toast(copy: &OldWayCopy) -> Notification {
    Notification::new(
        format!("{} closed", copy.name),
        format!(
            "Start {} again and it shares from the graphics card.",
            copy.name
        ),
    )
    .level(NotificationLevel::Info)
    .key(copy.key.clone())
    .stay(CLOSED_SHOWN_FOR)
}

pub(super) fn switched_off(reason: &str) {
    show(&switched_off_toast(reason));
}

pub(super) fn tells_claim_failure(error: &PathError) -> bool {
    match error {
        PathError::Refused(_) | PathError::Route(_) => true,
        PathError::NotBuilt(_)
        | PathError::Unsupported(_)
        | PathError::Shims(_)
        | PathError::Fault(_) => false,
    }
}

pub(super) fn claim_failed(error: &PathError) {
    show(&claim_failed_toast(error));
}

fn show(notification: &Notification) {
    if !notification::send(notification) {
        log::info!("the notice was not shown: {}", notification.title);
    }
}

fn warning(key: String, title: String, body: String) -> Notification {
    Notification::new(title, body)
        .level(NotificationLevel::Warn)
        .key(key)
        .until_dismissed()
}

fn toast(notice: &Notice) -> Notification {
    match notice {
        Notice::RunningOutside { name, pid, .. } => warning(
            notice.key(),
            format!("{name} shares the old way"),
            format!(
                "{name} (process {pid}) was already running when qol switched on screen sharing \
                 from the graphics card. Quit {name} and start it again to share that way."
            ),
        ),
        Notice::ForeignShim { name, path } => warning(
            notice.key(),
            format!("{name} shares the old way"),
            format!(
                "{} is not a file qol wrote, so qol leaves it alone and {name} keeps sharing the \
                 old way.",
                path.display()
            ),
        ),
        Notice::ShimsOffPath { dir } => warning(
            notice.key(),
            "Apps share the old way".into(),
            format!(
                "{} is not a folder on PATH, so qol cannot start apps on the graphics card path.",
                dir.display()
            ),
        ),
    }
}

fn switched_off_toast(reason: &str) -> Notification {
    warning(
        SWITCHED_OFF_KEY.into(),
        "Screen sharing from the graphics card is off".into(),
        format!(
            "Two shares in a row failed ({reason}). Apps share the old way from their next start, \
             until the next login."
        ),
    )
}

fn claim_failed_toast(error: &PathError) -> Notification {
    warning(
        CLAIM_FAILED_KEY.into(),
        "Screen sharing from the graphics card is off".into(),
        format!("Apps share the old way: {error}."),
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn every_notice_is_a_warning_kept_until_dismissed_under_its_own_key() {
        let notices = [
            Notice::RunningOutside {
                name: "Foo",
                command: "foo",
                pid: 42,
                started: 7,
            },
            Notice::ForeignShim {
                name: "Foo",
                path: PathBuf::from("/a/bin/foo"),
            },
            Notice::ShimsOffPath {
                dir: PathBuf::from("/a/bin"),
            },
        ];
        let words = [
            "process 42",
            "/a/bin/foo is not a file qol wrote",
            "/a/bin is not a folder on PATH",
        ];
        for (notice, words) in notices.iter().zip(words) {
            let toast = toast(notice);

            assert_eq!(toast.level, NotificationLevel::Warn, "notice: {notice:?}");
            assert_eq!(toast.meta.key, Some(notice.key()), "notice: {notice:?}");
            assert_eq!(toast.meta.duration_ms, Some(0), "notice: {notice:?}");
            assert!(
                toast.body.contains(words),
                "notice: {notice:?} body: {}",
                toast.body
            );
        }
    }

    #[test]
    fn only_a_refused_claim_or_a_route_that_failed_is_told() {
        let cases = [
            (
                PathError::Refused(crate::capture_path::Refusal::Owned),
                true,
            ),
            (
                PathError::Refused(crate::capture_path::Refusal::NoRuntimeFolder),
                true,
            ),
            (
                PathError::Route("the frontend did not restart".into()),
                true,
            ),
            (PathError::NotBuilt("the portal"), false),
            (PathError::Unsupported("elsewhere".into()), false),
            (PathError::Shims("held".into()), false),
        ];
        for (error, told) in cases {
            assert_eq!(tells_claim_failure(&error), told, "error: {error:?}");
        }
        let toast = claim_failed_toast(&PathError::Route("the frontend did not restart".into()));
        assert_eq!(toast.meta.key.as_deref(), Some(CLAIM_FAILED_KEY));
        assert!(toast.body.contains("the frontend did not restart"));
    }

    #[test]
    fn a_copy_that_quit_swaps_its_warning_for_a_closed_toast_that_fades() {
        let outside = |pid| Notice::RunningOutside {
            name: "Foo",
            command: "foo",
            pid,
            started: 7,
        };
        let notices = [
            outside(1),
            outside(2),
            Notice::ShimsOffPath {
                dir: PathBuf::from("/a/bin"),
            },
        ];
        let mut open: Vec<OldWayCopy> = notices.iter().filter_map(old_way_copy).collect();
        assert_eq!(open.len(), 2);

        let closed = take_closed(&mut open, |copy| copy.pid == 2);

        assert_eq!(open.iter().map(|copy| copy.pid).collect::<Vec<_>>(), [2]);
        assert_eq!(closed.len(), 1);
        let toast = closed_toast(&closed[0]);
        assert_eq!(toast.meta.key, Some(outside(1).key()));
        assert_eq!(toast.level, NotificationLevel::Info);
        assert_eq!(
            toast.meta.duration_ms,
            Some(CLOSED_SHOWN_FOR.as_millis() as u64)
        );
        assert_eq!(toast.title, "Foo closed");
    }

    #[test]
    fn two_copies_get_two_toasts_and_the_switch_off_one() {
        let copy = |pid| Notice::RunningOutside {
            name: "Foo",
            command: "foo",
            pid,
            started: 1,
        };
        let keys: Vec<Option<String>> = [copy(1), copy(2)]
            .iter()
            .map(|notice| toast(notice).meta.key)
            .collect();

        assert_ne!(keys[0], keys[1]);
        let off = switched_off_toast("the stream stopped");
        assert_eq!(off.meta.key.as_deref(), Some(SWITCHED_OFF_KEY));
        assert!(off.body.contains("the stream stopped"));
    }
}
