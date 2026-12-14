use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use qol_process::OwnedProcessTree;
use qol_sync::Mutex;

use crate::capture_path::{Cursor, PathError, PickTrace, Share, Source};

const STOP_GRACE: Duration = Duration::from_secs(2);
const NODE_PREFIX: &str = "node ";

pub(crate) trait Launcher: Send + Sync {
    fn launch(&self, share: &Share, trace: PickTrace) -> Result<Box<dyn Capture>, PathError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Finished,
    Died,
}

impl End {
    pub(crate) fn of(success: bool) -> Self {
        if success {
            Self::Finished
        } else {
            Self::Died
        }
    }
}

pub(crate) trait Capture: Send + Sync {
    fn next_node(&self) -> Option<u32>;
    fn wait_end(&self) -> End;
    fn stop(&self);
}

pub(crate) struct ChildLauncher;

impl Launcher for ChildLauncher {
    fn launch(&self, share: &Share, trace: PickTrace) -> Result<Box<dyn Capture>, PathError> {
        let binary = std::env::current_exe().map_err(|error| {
            PathError::Fault(format!("the qol-performance binary is not found: {error}"))
        })?;
        let mut command = Command::new(binary);
        command
            .args(capture_args(share, trace))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let (mut child, tree) = qol_process::spawn_owned(command).map_err(|error| {
            PathError::Fault(format!(
                "the capture of {} did not start: {error}",
                share.source.describe()
            ))
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().map(BufReader::new);
        Ok(Box::new(CaptureChild {
            child: Mutex::new(Some((child, tree))),
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(stdout),
        }))
    }
}

struct CaptureChild {
    child: Mutex<Option<(Child, OwnedProcessTree)>>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Option<BufReader<ChildStdout>>>,
}

impl Capture for CaptureChild {
    fn next_node(&self) -> Option<u32> {
        let mut stdout = self.stdout.lock();
        let reader = stdout.as_mut()?;
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => return None,
                Ok(_) => {
                    if let Some(node) = node_of(&line) {
                        return Some(node);
                    }
                }
                Err(error) => {
                    log::warn!("the capture output cannot be read: {error}");
                    return None;
                }
            }
        }
    }

    fn wait_end(&self) -> End {
        if let Some(reader) = self.stdout.lock().as_mut() {
            drain(reader);
        }
        let Some((mut child, _tree)) = self.child.lock().take() else {
            return End::Died;
        };
        match child.wait() {
            Ok(status) if status.success() => {
                log::info!("a capture ended");
                End::Finished
            }
            Ok(status) => {
                log::warn!("a capture ended with {status}");
                End::Died
            }
            Err(error) => {
                log::warn!("a capture could not be reaped: {error}");
                End::Died
            }
        }
    }

    fn stop(&self) {
        drop(self.stdin.lock().take());
        let Some((mut child, tree)) = self.child.lock().take() else {
            return;
        };
        match qol_process::wait_for_exit_or_terminate(&mut child, STOP_GRACE) {
            Ok(status) => log::info!("a capture stopped with {status}"),
            Err(error) => {
                log::warn!("a capture did not stop when its stdin closed: {error}");
                if let Err(error) = tree.terminate_and_wait(&mut child, STOP_GRACE) {
                    log::warn!("a capture did not stop cleanly: {error}");
                }
            }
        }
    }
}

fn drain(reader: &mut BufReader<ChildStdout>) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => log::debug!("capture: {}", line.trim_end()),
            Err(error) => {
                log::warn!("the capture output cannot be read: {error}");
                return;
            }
        }
    }
}

fn capture_args(share: &Share, trace: PickTrace) -> Vec<String> {
    let cursor = match share.cursor {
        Cursor::Hidden => "hidden",
        Cursor::Embedded => "embedded",
    };
    let (flag, value) = match &share.source {
        Source::Monitor(connector) => ("--monitor", connector.clone()),
        Source::Window(xid) => ("--window", xid.to_string()),
    };
    vec![
        "capture".to_owned(),
        flag.to_owned(),
        value,
        "--cursor".to_owned(),
        cursor.to_owned(),
        "--trace".to_owned(),
        trace.argument(),
    ]
}

fn node_of(line: &str) -> Option<u32> {
    line.trim_end().strip_prefix(NODE_PREFIX)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{capture_args, node_of};
    use crate::capture_path::{Cursor, PickTrace, Share, Source};

    #[test]
    fn only_a_node_line_names_the_node() {
        let cases = [
            ("node 42\n", Some(42)),
            ("node 0", Some(0)),
            ("node 4294967295\n", Some(u32::MAX)),
            ("node 4294967296\n", None),
            ("node -1\n", None),
            ("node\n", None),
            ("node  42\n", None),
            ("format DMA-BUF\n", None),
            ("streaming\n", None),
            ("Node 42\n", None),
            ("", None),
        ];
        for (line, node) in cases {
            assert_eq!(node_of(line), node, "line: {line:?}");
        }
    }

    #[test]
    fn the_capture_is_asked_for_the_chosen_source_and_cursor() {
        let cases = [
            (
                Cursor::Hidden,
                Source::Monitor("DP-2".to_owned()),
                [
                    "capture",
                    "--monitor",
                    "DP-2",
                    "--cursor",
                    "hidden",
                    "--trace",
                    "9:1700000000123",
                ],
            ),
            (
                Cursor::Embedded,
                Source::Window(77_594_631),
                [
                    "capture",
                    "--window",
                    "77594631",
                    "--cursor",
                    "embedded",
                    "--trace",
                    "9:1700000000123",
                ],
            ),
            (
                Cursor::Embedded,
                Source::Monitor("HDMI-0".to_owned()),
                [
                    "capture",
                    "--monitor",
                    "HDMI-0",
                    "--cursor",
                    "embedded",
                    "--trace",
                    "9:1700000000123",
                ],
            ),
        ];
        let trace = PickTrace {
            request: 9,
            started_ms: 1_700_000_000_123,
        };
        for (cursor, source, args) in cases {
            let share = Share { source, cursor };
            assert_eq!(capture_args(&share, trace), args, "share: {share:?}");
        }
    }
}
