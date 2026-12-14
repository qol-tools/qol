use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, SocketSource};

use crate::capture_path::{self, PathError, Portal, Refusal};
use crate::start::{self, BreakerVerdict, ShareOutcome};

mod actions;
mod claim;
mod displays;
mod notices;
mod offers;
mod picker;
mod settings;

static CLAIMED: AtomicBool = AtomicBool::new(false);

const DAEMON_CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub fn run() -> ExitCode {
    let portal = serve_portal();
    if portal.is_some() {
        claim();
    }
    let listened = core_daemon::run_stateful_request_listener(&DAEMON_CONFIG, (), |_, request| {
        actions::handle(request)
    });
    drop(portal);
    picker::shutdown();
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

fn serve_portal() -> Option<Portal> {
    match capture_path::serve(
        picker::shared(),
        displays::from_tray(),
        Arc::new(share_ended),
    ) {
        Ok(portal) => Some(portal),
        Err(error) => {
            log::warn!(
                "the GPU capture path stays off: the ScreenCast portal is not served: {error}"
            );
            None
        }
    }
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
        Ok(()) => claimed(),
        Err(PathError::Refused(Refusal::Owned)) => claim_once_owner_lets_go(),
        Err(error) => claim_failed(&error),
    }
}

fn claimed() {
    CLAIMED.store(true, Ordering::SeqCst);
    picker::warm();
    offers::watch();
}

fn claim_once_owner_lets_go() {
    let spawned = thread::Builder::new()
        .name("performance-claim".into())
        .spawn(|| {
            match claim::once_owner_lets_go(capture_path::claim, || {
                thread::sleep(claim::OWNER_WAIT)
            }) {
                Ok(()) => claimed(),
                Err(error) => claim_failed(&error),
            }
        });
    if let Err(error) = spawned {
        log::warn!("the GPU capture path stays off: nothing waits for the last daemon: {error}");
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
