use qol_plugin_daemon::notification::{self, Notification, NotificationLevel};

use crate::start::{Notice, StartError};

const SWITCHED_OFF_KEY: &str = "switched-off";

pub(super) fn announce(notices: Result<Vec<Notice>, StartError>) {
    match notices {
        Ok(notices) => notices.iter().for_each(|notice| show(&toast(notice))),
        Err(error) => log::warn!("cannot tell which apps run outside the GPU path: {error}"),
    }
}

pub(super) fn switched_off(reason: &str) {
    show(&switched_off_toast(reason));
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
