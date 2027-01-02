use anyhow::Result;
use qol_plugin_daemon::notification::{send_failure, send_notification};
use qol_runtime::could_not;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::capture::screenshot::CaptureFileReady;
use crate::{capture::output, platform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotAction {
    Copy,
    CopyPath,
    OpenFolder,
}

impl ShotAction {
    pub fn perform(self, path: &Path) -> Result<()> {
        match self {
            ShotAction::Copy => platform::copy_image_to_clipboard(path),
            ShotAction::CopyPath => platform::copy_path_to_clipboard(path),
            ShotAction::OpenFolder => crate::capture::completion::reveal(path),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ShotAction::Copy => "Copy",
            ShotAction::CopyPath => "Copy Path",
            ShotAction::OpenFolder => "Open Folder",
        }
    }

    pub fn accel(self) -> char {
        match self {
            ShotAction::Copy => 'c',
            ShotAction::CopyPath => 'p',
            ShotAction::OpenFolder => 'o',
        }
    }

    fn done_message(self) -> Option<&'static str> {
        match self {
            ShotAction::Copy => Some("Copied the screenshot"),
            ShotAction::CopyPath => Some("Copied the screenshot path"),
            ShotAction::OpenFolder => None,
        }
    }

    pub fn tell_done(self, path: &Path) {
        if let Some(done) = self.done_message() {
            send_notification(done, &path.display().to_string());
        }
    }

    pub fn attempt(self) -> &'static str {
        match self {
            ShotAction::Copy => "copy the screenshot",
            ShotAction::CopyPath => "copy the screenshot path",
            ShotAction::OpenFolder => "open the screenshot folder",
        }
    }
}

pub fn perform_on_latest(action: ShotAction) -> Result<PathBuf> {
    let path = output::latest_screenshot()?;
    action.perform(&path)?;
    Ok(path)
}

pub(crate) fn perform_when_file_ready(
    surface: &'static str,
    action: ShotAction,
    path: &Path,
    file_ready: CaptureFileReady,
    perform: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let started = Instant::now();
    qol_runtime::probe!(
        "SHOT_FILE_ACTION",
        "surface={surface} action={} phase=waiting",
        action.label()
    );
    let ready = file_ready.wait();
    qol_runtime::probe!(
        "SHOT_FILE_ACTION",
        "surface={surface} action={} phase=file-ready outcome={} wait_ms={}",
        action.label(),
        if ready.is_ok() { "ok" } else { "failed" },
        started.elapsed().as_millis()
    );
    let result = ready.and_then(|()| perform());
    qol_runtime::probe!(
        "SHOT_FILE_ACTION",
        "surface={surface} action={} phase=complete outcome={} elapsed_ms={}",
        action.label(),
        if result.is_ok() { "ok" } else { "failed" },
        started.elapsed().as_millis()
    );
    match &result {
        Ok(()) => action.tell_done(path),
        Err(error) => send_failure(&could_not(action.attempt()).caused_by(error)),
    }
    result
}

pub(crate) fn spawn_file_action(
    surface: &'static str,
    action: ShotAction,
    path: PathBuf,
    file_ready: CaptureFileReady,
    perform: impl FnOnce() -> Result<()> + Send + 'static,
) -> std::io::Result<()> {
    let worker = std::thread::Builder::new()
        .name(format!("qol-shot-{}", action.accel()))
        .spawn(move || {
            let _ = perform_when_file_ready(surface, action, &path, file_ready, perform);
        });
    if let Err(error) = worker {
        qol_runtime::probe!(
            "SHOT_FILE_ACTION",
            "surface={surface} action={} phase=complete outcome=worker-failed",
            action.label()
        );
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{spawn_file_action, ShotAction};
    use crate::capture::screenshot::CaptureFileReady;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn file_action_completes_without_foreground_dispatch() {
        let file_ready = CaptureFileReady::test_pending();
        let signal = file_ready.clone();
        let (performed_tx, performed_rx) = mpsc::channel();
        spawn_file_action(
            "test",
            ShotAction::OpenFolder,
            PathBuf::from("shot.png"),
            file_ready,
            move || {
                performed_tx.send(()).unwrap();
                Ok(())
            },
        )
        .unwrap();

        assert!(performed_rx
            .recv_timeout(Duration::from_millis(20))
            .is_err());
        signal.test_complete(Ok(()));
        performed_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("file action remained parked after the readiness signal");
    }
}
