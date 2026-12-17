use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, SocketSource};

use crate::capture_path::{self, PathError, Portal};
use crate::start::{self, BreakerVerdict, ShareOutcome};

mod actions;
mod claim;
mod displays;
mod notices;
mod offers;
mod picker;
mod platform;
mod settings;

static CLAIMED: AtomicBool = AtomicBool::new(false);

const DAEMON_CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub fn run() -> ExitCode {
    let result = run_daemon(&DAEMON_CONFIG, start_capture);
    picker::shutdown();
    release();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("Performance daemon failed: {error}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) fn run_daemon(
    config: &DaemonConfig,
    capture: impl FnOnce(mpsc::Receiver<()>) + Send + 'static,
) -> std::io::Result<()> {
    let (shutdown, requests) = mpsc::channel();
    platform::on_stop(shutdown.clone())?;
    if !core_daemon::start_request_listener(config, shutdown, actions::handle) {
        return Err(std::io::Error::other("cannot start the daemon listener"));
    }
    let (stop, stopped) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("performance-claim".into())
        .spawn(move || capture(stopped));
    if worker.is_ok() {
        let _ = requests.recv();
    }
    core_daemon::cleanup(config);
    drop(stop);
    worker?
        .join()
        .map_err(|_| std::io::Error::other("the GPU capture worker stopped unexpectedly"))
}

fn start_capture(stopped: mpsc::Receiver<()>) {
    let mut portal = None;
    let result = claim::once_owner_lets_go(
        || {
            if stopped.try_recv() != Err(mpsc::TryRecvError::Empty) {
                return Ok(false);
            }
            acquire(&mut portal)
        },
        || {
            matches!(
                stopped.recv_timeout(claim::OWNER_WAIT),
                Err(mpsc::RecvTimeoutError::Timeout)
            )
        },
    );
    match result {
        Ok(true) => {
            CLAIMED.store(true, Ordering::SeqCst);
            if stopped.try_recv() == Err(mpsc::TryRecvError::Empty) {
                picker::warm();
                offers::watch();
            }
            let _ = stopped.recv();
        }
        Ok(false) => {}
        Err(error) => claim_failed(&error),
    }
}

fn acquire(portal: &mut Option<Portal>) -> Result<bool, PathError> {
    if portal.is_none() {
        *portal = Some(capture_path::serve(
            picker::shared(),
            displays::from_tray(),
            Arc::new(share_ended),
        )?);
    }
    start::hold_daemon_lock().map_err(claim::lock_error)?;
    match start::switched_off() {
        Ok(Some(reason)) => {
            log::info!("the GPU capture path stays off until the next login: {reason}");
            return Ok(false);
        }
        Ok(None) => {}
        Err(error) => {
            log::warn!("cannot read whether the GPU capture path was switched off: {error}")
        }
    }
    capture_path::claim().map(|()| true)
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

fn claim_failed(error: &PathError) {
    log::warn!("the GPU capture path stays off: {error}");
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
