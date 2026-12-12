use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};

use crate::capture_path::{self, PathError, Refusal};
use crate::start::{self, BreakerVerdict, ShareOutcome};

mod notices;
mod picker;

static CLAIMED: AtomicBool = AtomicBool::new(false);

const DAEMON_CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub fn run() -> ExitCode {
    let portal = serve_portal();
    if portal.as_ref().is_some_and(portal_serving) {
        claim();
    } else {
        log::warn!("the GPU capture path stays off: the ScreenCast portal is not served");
    }
    let listened = core_daemon::run_stateful_request_listener(&DAEMON_CONFIG, (), |_, request| {
        handle(&request.action)
    });
    release();
    core_daemon::cleanup(&DAEMON_CONFIG);
    match listened {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("the daemon listener failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve_portal() -> Option<JoinHandle<()>> {
    let spawned = thread::Builder::new()
        .name("qol-screenshare-portal".into())
        .spawn(|| {
            if let Err(error) = capture_path::serve(Arc::new(picker::ChildPicker)) {
                log::warn!("the ScreenCast portal is not served: {error}");
            }
        });
    match spawned {
        Ok(portal) => Some(portal),
        Err(error) => {
            log::error!("cannot start the ScreenCast portal thread: {error}");
            None
        }
    }
}

fn portal_serving(portal: &JoinHandle<()>) -> bool {
    !portal.is_finished()
}

pub fn share_ended(outcome: &ShareOutcome) {
    match start::record_share(outcome) {
        Ok(BreakerVerdict::Keep) => {}
        Ok(BreakerVerdict::SwitchOff(reason)) => {
            release();
            notices::switched_off(&reason);
        }
        Err(error) => log::warn!("the failed shares are not counted: {error}"),
    }
}

fn claim() {
    if let Err(error) = start::hold_daemon_lock() {
        log::warn!("the GPU capture path stays off: {error}");
        return;
    }
    match start::switched_off() {
        Ok(Some(reason)) => {
            log::info!("the GPU capture path stays off until the next login: {reason}");
            return;
        }
        Ok(None) => {}
        Err(error) => {
            log::warn!("cannot read whether the GPU capture path was switched off: {error}")
        }
    }
    match capture_path::claim() {
        Ok(()) => {
            CLAIMED.store(true, Ordering::SeqCst);
            notices::announce(start::notices_after_claim());
        }
        Err(error) => claim_failed(&error),
    }
}

fn claim_failed(error: &PathError) {
    log::warn!("the GPU capture path stays off: {error}");
    if !matches!(error, PathError::Refused(Refusal::Owned)) {
        if let Err(release_error) = capture_path::release() {
            log::warn!("what a failed claim left could not be cleaned up: {release_error}");
        }
    }
    if notices::tells_claim_failure(error) {
        notices::claim_failed(error);
    }
}

fn release() {
    if !CLAIMED.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Err(error) = capture_path::release() {
        log::warn!("the GPU capture path could not be released: {error}");
    }
}

fn handle(action: &str) -> ReadResult<()> {
    match action {
        "ping" | "kill" => ReadResult::Handled,
        other => ReadResult::Error(format!("unknown action `{other}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemon_answers_only_its_lifecycle_actions() {
        let cases = [
            ("ping", true),
            ("kill", true),
            ("claim", false),
            ("", false),
            ("PING", false),
        ];
        for (action, handled) in cases {
            let result = handle(action);
            assert_eq!(
                matches!(result, ReadResult::Handled),
                handled,
                "action: {action:?}"
            );
            if !handled {
                assert!(
                    matches!(&result, ReadResult::Error(message) if message.contains(action)),
                    "action: {action:?}"
                );
            }
        }
    }
}
