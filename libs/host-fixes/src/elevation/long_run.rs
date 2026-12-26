use anyhow::{anyhow, Result};
use std::ffi::OsString;
use std::fmt;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Child;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::{spawn_privileged_piped, wait_until_authorized};

const SHELL: &str = "/bin/sh";
const READY: &str = "ready";
const POLL: Duration = Duration::from_millis(200);
const DRAIN_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StillRunning {
    pub limit: Duration,
}

impl fmt::Display for StillRunning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "it did not finish within {} minutes and may still be running",
            self.limit.as_secs() / 60
        )
    }
}

impl std::error::Error for StillRunning {}

pub fn run_privileged_long(
    label: &str,
    script: &str,
    args: &[String],
    limit: Duration,
) -> Result<()> {
    let mut all: Vec<OsString> = vec!["-c".into(), merged(script).into(), label.into()];
    all.extend(args.iter().map(OsString::from));
    let mut child = spawn_privileged_piped(label, Path::new(SHELL), &all)?;
    drop(child.stdin.take());
    wait_until_authorized(&mut child, READY)?;
    follow(child, limit)
}

fn merged(script: &str) -> String {
    format!("echo {READY}\nexec 2>&1\n{script}")
}

fn follow(mut child: Child, limit: Duration) -> Result<()> {
    let (sender, last) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        thread::spawn(move || {
            let line = BufReader::new(stdout)
                .split(b'\n')
                .map_while(Result::ok)
                .map(|line| String::from_utf8_lossy(&line).trim().to_string())
                .filter(|line| !line.is_empty())
                .last();
            let _ = sender.send(line);
        });
    }
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                if child.kill().is_ok() {
                    let _ = child.wait();
                }
                return Err(StillRunning { limit }.into());
            }
            None => thread::sleep(POLL),
        }
    };
    if status.success() {
        return Ok(());
    }
    let said = last.recv_timeout(DRAIN_WAIT).ok().flatten();
    Err(anyhow!(
        said.unwrap_or_else(|| format!("it stopped with {status}"))
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn authorized(script: &str) -> Child {
        let mut child = std::process::Command::new(SHELL)
            .args(["-c", script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("sh starts");
        wait_until_authorized(&mut child, READY).expect("the ready line");
        child
    }

    #[test]
    fn a_long_run_reports_its_last_line_and_stops_at_its_limit() {
        let long = Duration::from_secs(30);
        follow(authorized("echo ready; echo working"), long).unwrap();
        let failures = [
            (
                "echo ready; echo first; echo E: it broke; exit 3".to_string(),
                "E: it broke",
                "the last line is the reason",
            ),
            (
                "echo ready; echo 'env: snap: No such file or directory'; exit 127".to_string(),
                "env: snap: No such file or directory",
                "after the password, a missing program is the script's failure, not a closed prompt",
            ),
            (
                "echo ready; printf 'caf\\351\\n'; echo 'E: after'; exit 3".to_string(),
                "E: after",
                "a line that is not UTF-8 neither stops the reading nor closes the pipe",
            ),
            (
                merged("echo working; echo 'E: apt is locked' >&2; exit 100"),
                "E: apt is locked",
                "apt writes its errors to stderr",
            ),
        ];
        for (script, reason, why) in failures {
            let error = follow(authorized(&script), long).unwrap_err();
            assert_eq!(format!("{error:#}"), reason, "{why}");
        }
        let started = Instant::now();
        let limit = Duration::from_millis(300);
        let stopped = follow(authorized("echo ready; exec sleep 30"), limit).unwrap_err();
        assert_eq!(stopped.downcast_ref(), Some(&StillRunning { limit }));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
