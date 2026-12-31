use std::io;
use std::path::{Path, PathBuf};

use qol_runtime::{could_not, CouldNot};

use crate::discovery::search;

mod action;
mod platform;

pub use action::{action_for_modifiers, action_hint, action_label, LaunchAction};

#[derive(Debug, PartialEq, Eq)]
pub enum LaunchError {
    NotFound { path: PathBuf },
    OpenFailed { path: PathBuf, message: String },
    AppFailed { name: String, message: String },
}

impl LaunchError {
    pub fn failure(&self) -> CouldNot {
        match self {
            Self::NotFound { path } => {
                could_not(format!("open {}", file_name(path))).because("It no longer exists")
            }
            Self::OpenFailed { path, message } => {
                could_not(format!("open {}", file_name(path))).logged(message)
            }
            Self::AppFailed { name, message } => could_not(format!("open {name}")).logged(message),
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn open_path(path: &Path) -> io::Result<()> {
    qol_apps::desktop_integration::open_with_default_app(path)
}

pub fn launch_item(item: &search::ResultItem<'_>) -> Result<(), LaunchError> {
    launch_item_with(
        item,
        |path| qol_apps::desktop_integration::open_with_default_app_checked(path),
        platform::launch_app,
        |path, exec| {
            platform::daemon_action_args(path, exec)
                .map(|(target, action)| qol_plugin_api::host_exec::run_exec(&target, &action))
        },
    )
}

fn launch_item_with<OpenFile, LaunchApp, DaemonLaunch>(
    item: &search::ResultItem<'_>,
    mut open_file: OpenFile,
    mut launch_app: LaunchApp,
    mut daemon_launch: DaemonLaunch,
) -> Result<(), LaunchError>
where
    OpenFile: FnMut(&Path) -> io::Result<()>,
    LaunchApp: FnMut(&Path, &[String]) -> io::Result<()>,
    DaemonLaunch: FnMut(&Path, &[String]) -> Option<Result<(), String>>,
{
    match item {
        search::ResultItem::App(entry) => {
            if let Some(result) = daemon_launch(&entry.path, &entry.exec) {
                return result.map_err(|message| LaunchError::AppFailed {
                    name: entry.name.clone(),
                    message,
                });
            }
            log::debug!("app: {:?} exec: {:?}", entry.name, entry.exec);
            launch_app(&entry.path, &entry.exec).map_err(|error| LaunchError::AppFailed {
                name: entry.name.clone(),
                message: error.to_string(),
            })
        }
        search::ResultItem::File(entry) => {
            if !entry.path.exists() {
                return Err(LaunchError::NotFound {
                    path: entry.path.clone(),
                });
            }
            open_file(&entry.path).map_err(|error| LaunchError::OpenFailed {
                path: entry.path.clone(),
                message: error.to_string(),
            })
        }
        search::ResultItem::Flow(entry) => Err(LaunchError::AppFailed {
            name: entry.title.clone(),
            message: "flow entries open inside the launcher flow session".to_string(),
        }),
        search::ResultItem::Action(entry) => Err(LaunchError::AppFailed {
            name: entry.label.clone(),
            message: "actions run once the launcher window is gone".to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::{launch_item_with, LaunchError};
    use crate::discovery::search::ResultItem;
    use crate::discovery::{AppEntry, FileEntry};
    use std::io;
    use std::path::PathBuf;

    #[test]
    fn missing_file_returns_not_found_without_calling_opener() {
        let temp = tempfile::tempdir().unwrap();
        let entry = FileEntry {
            name: "missing.ods".to_string(),
            path: temp.path().join("missing.ods"),
        };

        let error = launch_item_with(
            &ResultItem::File(&entry),
            |_| panic!("missing files must not reach the opener"),
            |_, _| Ok(()),
            |_, _| None,
        )
        .unwrap_err();

        assert!(matches!(error, LaunchError::NotFound { .. }));
        assert_eq!(
            error.failure().to_string(),
            "Could not open missing.ods. It no longer exists."
        );
    }

    #[test]
    fn existing_unhandled_file_returns_open_failed_with_reason() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("document.unhandled");
        std::fs::write(&path, "content").unwrap();
        let entry = FileEntry {
            name: "document.unhandled".to_string(),
            path,
        };

        let error = launch_item_with(
            &ResultItem::File(&entry),
            |_| Err(io::Error::other("no default handler")),
            |_, _| Ok(()),
            |_, _| None,
        )
        .unwrap_err();

        assert_eq!(
            error.failure().to_string(),
            "Could not open document.unhandled. Try again."
        );
        assert!(
            matches!(error, LaunchError::OpenFailed { message, .. } if message == "no default handler")
        );
    }

    #[test]
    fn missing_app_executable_returns_app_failure_with_reason() {
        let entry = AppEntry {
            name: "Missing App".to_string(),
            exec: vec!["missing-app-executable".to_string()],
            path: PathBuf::from("/apps/missing.desktop"),
        };

        let error = launch_item_with(
            &ResultItem::App(&entry),
            |_| Ok(()),
            |_, _| {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "executable not found",
                ))
            },
            |_, _| None,
        )
        .unwrap_err();

        assert_eq!(
            error.failure().to_string(),
            "Could not open Missing App. Try again."
        );
        assert!(
            matches!(error, LaunchError::AppFailed { message, .. } if message == "executable not found")
        );
    }

    #[test]
    fn qol_daemon_entry_launches_in_process_without_calling_os() {
        let entry = AppEntry {
            name: "Monitor Settings".to_string(),
            exec: vec![
                "/Applications/qol-tray.app/Contents/MacOS/qol-courier".to_string(),
                "exec".to_string(),
                "qol-monitor".to_string(),
                "settings".to_string(),
            ],
            path: PathBuf::from("/Applications/Monitor Settings.app"),
        };

        let result = launch_item_with(
            &ResultItem::App(&entry),
            |_| panic!("files must not reach the opener"),
            |_, _| panic!("qol daemon entries must not reach the OS launcher"),
            |_, _| Some(Ok(())),
        );

        assert!(result.is_ok());
    }

    #[test]
    fn failed_qol_daemon_action_returns_app_failure_with_reason() {
        let entry = AppEntry {
            name: "Monitor Settings".to_string(),
            exec: vec![
                "/Applications/qol-tray.app/Contents/MacOS/qol-courier".to_string(),
                "exec".to_string(),
                "qol-monitor".to_string(),
                "settings".to_string(),
            ],
            path: PathBuf::from("/Applications/Monitor Settings.app"),
        };

        let error = launch_item_with(
            &ResultItem::App(&entry),
            |_| panic!("files must not reach the opener"),
            |_, _| panic!("failed qol daemon entries must not reach the OS launcher"),
            |_, _| Some(Err("qol-tray is not running".to_string())),
        )
        .unwrap_err();

        assert_eq!(
            error.failure().to_string(),
            "Could not open Monitor Settings. Try again."
        );
        assert!(
            matches!(error, LaunchError::AppFailed { message, .. } if message == "qol-tray is not running")
        );
    }

    #[test]
    fn non_qol_app_entry_falls_back_to_os_launch() {
        let entry = AppEntry {
            name: "Firefox".to_string(),
            exec: vec!["/usr/bin/firefox".to_string()],
            path: PathBuf::from("/Applications/Firefox.app"),
        };
        let mut os_launched = false;

        let result = launch_item_with(
            &ResultItem::App(&entry),
            |_| Ok(()),
            |path, exec| {
                os_launched = true;
                assert_eq!(path, &entry.path);
                assert_eq!(exec, &entry.exec);
                Ok(())
            },
            |_, _| None,
        );

        assert!(result.is_ok());
        assert!(os_launched);
    }
}
