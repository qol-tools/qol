use std::io;
use std::process::{Command, Stdio};

use crate::platform::unix::spawn_detached;

const PROGRAM: &str = "systemd-run";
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
    Command::new(PROGRAM)
        .args(SCOPE)
        .args(["--", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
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
