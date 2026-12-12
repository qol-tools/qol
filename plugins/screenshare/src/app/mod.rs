use std::process::ExitCode;
use std::sync::Arc;

use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};

use crate::capture_path::{self, Portal};

mod displays;
mod picker;

const DAEMON_CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub fn run() -> ExitCode {
    let portal = serve_portal();
    let claimed = portal.is_some() && claim();
    let listened = core_daemon::run_stateful_request_listener(&DAEMON_CONFIG, (), |_, request| {
        handle(&request.action)
    });
    drop(portal);
    if claimed {
        release();
    }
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
    let changes = Box::new(displays::RuntimeDisplays::default());
    match capture_path::serve(Arc::new(picker::ChildPicker), changes) {
        Ok(portal) => Some(portal),
        Err(error) => {
            log::warn!(
                "the ScreenCast portal is not served, so the GPU capture path stays off: {error}"
            );
            None
        }
    }
}

fn claim() -> bool {
    match capture_path::claim() {
        Ok(()) => true,
        Err(error) => {
            log::warn!("the GPU capture path stays off: {error}");
            false
        }
    }
}

fn release() {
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
