use std::io;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::platform::unix::spawn_detached;
use crate::{run_owned_with_output_timeout, BoundedCommandOutput};

const PROGRAM: &str = "systemd-run";
const PROBE_WAIT: Duration = Duration::from_secs(5);
const PROBE_OUTPUT: usize = 4096;
const SCOPE: [&str; 5] = [
    "--user",
    "--scope",
    "--quiet",
    "--collect",
    "--slice=app.slice",
];

pub(crate) fn spawn_detached_as_app(command: &mut Command) -> io::Result<()> {
    if scopes_start() {
        return spawn_detached(&mut in_scope(command), Stdio::null());
    }
    spawn_detached(command, Stdio::null())
}

fn scopes_start() -> bool {
    let mut probe = Command::new(PROGRAM);
    probe.args(SCOPE).args(["--", "true"]);
    matches!(
        run_owned_with_output_timeout(probe, PROBE_WAIT, PROBE_OUTPUT),
        Ok(BoundedCommandOutput::Completed(output)) if output.status.success()
    )
}

fn in_scope(command: &Command) -> Command {
    let mut scoped = Command::new(PROGRAM);
    scoped
        .args(SCOPE)
        .arg("--")
        .arg(command.get_program())
        .args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => scoped.env(key, value),
            None => scoped.env_remove(key),
        };
    }
    if let Some(folder) = command.get_current_dir() {
        scoped.current_dir(folder);
    }
    scoped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::path::Path;

    #[test]
    fn the_scope_starts_the_same_program_folder_and_environment() {
        let mut command = Command::new("/opt/qol-tray");
        command
            .arg("--headless")
            .env("KEPT", "1")
            .env_remove("DROPPED")
            .current_dir("/home/u");

        let scoped = in_scope(&command);

        assert_eq!(scoped.get_program(), PROGRAM);
        assert_eq!(
            scoped.get_args().collect::<Vec<_>>(),
            [
                "--user",
                "--scope",
                "--quiet",
                "--collect",
                "--slice=app.slice",
                "--",
                "/opt/qol-tray",
                "--headless",
            ]
        );
        assert_eq!(
            scoped.get_envs().collect::<Vec<_>>(),
            [
                (OsStr::new("DROPPED"), None),
                (OsStr::new("KEPT"), Some(OsStr::new("1"))),
            ]
        );
        assert_eq!(scoped.get_current_dir(), Some(Path::new("/home/u")));
    }
}
