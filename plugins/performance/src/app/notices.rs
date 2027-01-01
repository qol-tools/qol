use qol_plugin_daemon::notification::{self, Notification, NotificationLevel};
use qol_runtime::could_not;

use crate::capture_path::PathError;
use crate::start::Notice;

const SWITCHED_OFF_KEY: &str = "switched-off";
const CLAIM_FAILED_KEY: &str = "claim-failed";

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

pub(super) fn show(notification: &Notification) {
    if !notification::send(notification) {
        log::info!("the notice was not shown: {}", notification.title);
    }
}

pub(super) fn warning(key: String, title: String, body: String) -> Notification {
    Notification::new(title, body)
        .level(NotificationLevel::Warn)
        .key(key)
}

pub(super) fn shim_toast(notice: &Notice) -> Option<Notification> {
    match notice {
        Notice::RunningOutside { .. } => None,
        Notice::ForeignShim { name, path } => Some(warning(
            notice.key(),
            format!("{name} shares the old way"),
            format!(
                "{} is not a file qol wrote, so qol leaves it alone and {name} keeps sharing the \
                 old way.",
                path.display()
            ),
        )),
        Notice::ShimsOffPath { dir } => Some(warning(
            notice.key(),
            "Apps share the old way".into(),
            format!(
                "{} is not a folder on PATH, so qol cannot start apps on the graphics card path.",
                dir.display()
            ),
        )),
    }
}

fn switched_off_toast(reason: &str) -> Notification {
    let failure = could_not("share the screen from the graphics card")
        .logged(reason)
        .because(
            "It stopped twice in a row, so apps share the old way from their next start until \
             the next login",
        );
    warning(
        SWITCHED_OFF_KEY.into(),
        failure.title().into(),
        failure.detail().into(),
    )
}

fn claim_failed_toast(error: &PathError) -> Notification {
    let failure = could_not("share the screen from the graphics card")
        .logged(error)
        .because("Apps share the old way");
    warning(
        CLAIM_FAILED_KEY.into(),
        failure.title().into(),
        failure.detail().into(),
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_shim_notice_is_a_timed_warning_under_its_own_key() {
        let notices = [
            Notice::ForeignShim {
                name: "Foo".into(),
                path: PathBuf::from("/a/bin/foo"),
            },
            Notice::ShimsOffPath {
                dir: PathBuf::from("/a/bin"),
            },
        ];
        let words = [
            "/a/bin/foo is not a file qol wrote",
            "/a/bin is not a folder on PATH",
        ];
        for (notice, words) in notices.iter().zip(words) {
            let toast = shim_toast(notice).expect("a shim notice is a toast");

            assert_eq!(toast.level, NotificationLevel::Warn, "notice: {notice:?}");
            assert_eq!(toast.meta.key, Some(notice.key()), "notice: {notice:?}");
            assert_eq!(toast.layout, None, "notice: {notice:?}");
            assert_eq!(toast.meta.duration_ms, None, "notice: {notice:?}");
            assert!(
                toast.body.contains(words),
                "notice: {notice:?} body: {}",
                toast.body
            );
        }
    }

    #[test]
    fn a_copy_running_outside_is_not_a_shim_toast() {
        let notice = Notice::RunningOutside {
            name: "Foo".into(),
            command: "foo".into(),
            pid: 1,
            started: 1,
        };

        assert!(shim_toast(&notice).is_none());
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
        assert_eq!(
            toast.title,
            "Could not share the screen from the graphics card"
        );
        assert_eq!(toast.body, "Apps share the old way.");
    }

    #[test]
    fn the_switch_off_toast_keeps_the_raw_reason_out_under_its_own_key() {
        let off = switched_off_toast("the stream stopped");

        assert_eq!(off.meta.key.as_deref(), Some(SWITCHED_OFF_KEY));
        assert!(!off.body.contains("the stream stopped"));
    }
}
