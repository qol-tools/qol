mod platform;

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use platform::{Launch, RevealPlan};
use qol_windowing::foreground::{self, AppTarget, Hazard, Lead, Request, Target, Ticket};

const REVEAL_PATIENCE: Duration = Duration::from_secs(2);

/// Opens a path or URL with the operating system's default application without
/// blocking the caller on the launched application.
pub fn open_with_default_app(target: impl AsRef<OsStr>) -> io::Result<()> {
    platform::open(target.as_ref())
}

pub fn open_with_default_app_checked(target: impl AsRef<OsStr>) -> io::Result<()> {
    platform::open_checked(target.as_ref())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenHandler {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

pub fn open_with_supported() -> bool {
    platform::open_with_supported()
}

pub fn file_type(path: &Path) -> io::Result<String> {
    platform::file_type(path)
}

pub fn open_handlers(path: &Path) -> io::Result<Vec<OpenHandler>> {
    platform::open_handlers(path)
}

pub fn default_app_name(path: &Path) -> Option<String> {
    platform::default_app_name(path)
}

pub fn open_with_handler(handler: &str, paths: &[PathBuf]) -> io::Result<()> {
    platform::open_with_handler(handler, paths)
}

pub fn open_terminal_in(folder: &Path) -> io::Result<()> {
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("folder does not exist: {}", folder.display()),
        ));
    }
    let mut last_error = io::Error::new(io::ErrorKind::NotFound, "no terminal is available");
    for mut command in platform::terminal_commands(folder) {
        prepare_external_command(&mut command);
        command.current_dir(folder);
        match qol_process::spawn_detached(&mut command) {
            Ok(()) => return Ok(()),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// Asks the running tray to focus this plugin in the unified settings window.
pub fn open_plugin_settings_via_tray(plugin_id: &str) -> io::Result<()> {
    let path = qol_conventions::api_routes::plugin_settings(plugin_id);
    match qol_plugin_api::host_exec::post_to_daemon(&path, "") {
        Ok((status, _)) if (200..300).contains(&status) => Ok(()),
        Ok((status, _)) => Err(io::Error::other(format!(
            "qol-tray refused to open {plugin_id} settings (HTTP {status})"
        ))),
        Err(error) => Err(io::Error::other(format!(
            "qol-tray did not answer the {plugin_id} settings request: {error}"
        ))),
    }
}

/// Reveals an existing path in the platform file manager without blocking the
/// caller on the file manager process.
pub fn reveal_in_file_manager(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("path does not exist: {}", path.display()),
        ));
    }

    reveal_through(
        platform::reveal_plan(path),
        follow_to_front,
        launch,
        foreground::cancel,
    )
}

fn reveal_through<T>(
    plan: RevealPlan,
    follow: impl FnOnce(AppTarget) -> T,
    launch: impl FnOnce(Launch) -> io::Result<()>,
    cancel: impl FnOnce(T),
) -> io::Result<()> {
    let followed = plan.front.map(follow);
    let launched = launch(plan.launch);
    if launched.is_err() {
        if let Some(ticket) = followed {
            cancel(ticket);
        }
    }
    launched
}

fn follow_to_front(app: AppTarget) -> Ticket {
    foreground::request(
        Request {
            target: Target::App(app),
            lead: Lead::Follow,
            hazard: Hazard::None,
            patience: REVEAL_PATIENCE,
        },
        qol_runtime::foreground_probe("reveal"),
    )
}

fn launch(launch: Launch) -> io::Result<()> {
    match launch {
        Launch::Open(target) => open_with_default_app(target),
        Launch::Command(mut command) => {
            prepare_external_command(&mut command);
            qol_process::spawn_detached(&mut command)
        }
    }
}

fn prepare_external_command(command: &mut Command) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    qol_conventions::scrub_launched_child_env(command);
    if let Some(dir) = qol_platform::launch_working_dir() {
        command.current_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_rejects_a_missing_path_before_launching() {
        let temp = tempfile::tempdir().unwrap();
        let error = reveal_in_file_manager(&temp.path().join("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    fn revealed(front: Option<AppTarget>, launched: io::Result<()>) -> (Vec<String>, bool) {
        let steps = std::cell::RefCell::new(Vec::new());
        let plan = RevealPlan {
            launch: Launch::Open(PathBuf::from("shots")),
            front,
        };
        let outcome = reveal_through(
            plan,
            |app| {
                steps.borrow_mut().push(format!("follow {app:?}"));
                7
            },
            |_| {
                steps.borrow_mut().push("launch".to_string());
                launched
            },
            |ticket| steps.borrow_mut().push(format!("cancel {ticket}")),
        );
        (steps.into_inner(), outcome.is_ok())
    }

    #[test]
    fn reveal_follows_the_file_manager_before_it_launches_and_cancels_after_a_failed_launch() {
        let finder = || Some(AppTarget::Id("com.apple.finder".to_string()));
        let failed = || Err(io::Error::other("no opener"));
        let follow = r#"follow Id("com.apple.finder")"#;
        let cases = [
            ("launched", finder(), Ok(()), vec![follow, "launch"], true),
            (
                "launch failed",
                finder(),
                failed(),
                vec![follow, "launch", "cancel 7"],
                false,
            ),
            ("nothing to front", None, Ok(()), vec!["launch"], true),
            (
                "nothing to front and no launch",
                None,
                failed(),
                vec!["launch"],
                false,
            ),
        ];
        for (case, front, launched, steps, ok) in cases {
            assert_eq!(revealed(front, launched), (strings(&steps), ok), "{case}");
        }
    }

    fn strings(steps: &[&str]) -> Vec<String> {
        steps.iter().map(|step| step.to_string()).collect()
    }

    #[test]
    fn terminal_rejects_a_missing_folder_before_launching() {
        let temp = tempfile::tempdir().unwrap();
        let error = open_terminal_in(&temp.path().join("missing")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }
}
