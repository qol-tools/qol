use std::path::Path;
use std::sync::mpsc::Sender;

use qol_conventions::image_viewer::{OpenRequest, VIEW_ACTION};
use qol_gpui::image::decode::is_viewable;
use qol_plugin_daemon::daemon::{self as core_daemon, DaemonConfig, ReadResult, SocketSource};
use qol_runtime::protocol::DaemonRequest;
use serde::Deserialize;

const CONFIG: DaemonConfig = DaemonConfig {
    socket: SocketSource::EnvRequired,
    support_replace_existing: true,
};

pub(crate) enum Command {
    Open(OpenRequest),
    Reload,
    Settings,
    Theme,
    Kill,
}

pub(crate) fn start_listener(tx: Sender<Command>) -> bool {
    let started = core_daemon::start_request_listener(&CONFIG, tx, parse_request);
    qol_runtime::probe!("IMAGE_VIEWER_LISTEN", "started={started}");
    started
}

pub(crate) fn cleanup() {
    core_daemon::cleanup(&CONFIG);
}

fn parse_request(request: &DaemonRequest) -> ReadResult<Command> {
    match request.action.as_str() {
        VIEW_ACTION => parse_open(&request.input),
        "reload" => ReadResult::Command(Command::Reload),
        "settings" => ReadResult::Command(Command::Settings),
        "ping" => ReadResult::Handled,
        "kill" => ReadResult::Command(Command::Kill),
        theme if theme == "theme" || theme.starts_with("theme ") => {
            ReadResult::Command(Command::Theme)
        }
        other => ReadResult::Error(format!(
            "the image viewer does not know the action {other:?}"
        )),
    }
}

fn parse_open(input: &serde_json::Value) -> ReadResult<Command> {
    let Ok(request) = OpenRequest::deserialize(input) else {
        return ReadResult::Error(
            "the view action needs a picture path in its input: {path, images, monitor}"
                .to_string(),
        );
    };
    match checked(request) {
        Ok(request) => ReadResult::Command(Command::Open(request)),
        Err(message) => ReadResult::Error(message),
    }
}

fn checked(request: OpenRequest) -> Result<OpenRequest, String> {
    let OpenRequest {
        path,
        images,
        monitor,
    } = request;
    if !path.is_absolute() {
        return Err(format!(
            "the picture path must be absolute: {}",
            path.display()
        ));
    }
    if !is_viewable(&path) {
        return Err(format!(
            "the image viewer does not open this kind of file: {}",
            path.display()
        ));
    }
    if !path.is_file() {
        return Err(format!("there is no picture at {}", path.display()));
    }
    let images = images
        .into_iter()
        .filter(|image| viewable_absolute(image))
        .collect();
    Ok(OpenRequest::new(path, images, monitor))
}

fn viewable_absolute(path: &Path) -> bool {
    path.is_absolute() && is_viewable(path)
}

#[cfg(test)]
mod tests {
    use super::{parse_request, Command};
    use qol_conventions::image_viewer::{MonitorArea, OpenRequest};
    use qol_plugin_daemon::daemon::ReadResult;
    use qol_runtime::protocol::DaemonRequest;
    use serde_json::{json, Value};
    use std::path::PathBuf;

    fn request(action: &str, input: Value) -> DaemonRequest {
        DaemonRequest {
            action: action.to_string(),
            input,
        }
    }

    fn picture_in(folder: &tempfile::TempDir, name: &str) -> PathBuf {
        let path = folder.path().join(name);
        std::fs::write(&path, b"x").expect("write picture");
        path
    }

    fn open_of(result: ReadResult<Command>) -> OpenRequest {
        match result {
            ReadResult::Command(Command::Open(request)) => request,
            ReadResult::Command(
                Command::Reload | Command::Settings | Command::Theme | Command::Kill,
            )
            | ReadResult::Asked(..)
            | ReadResult::Handled
            | ReadResult::HandledWithData(_)
            | ReadResult::Told(_)
            | ReadResult::ToldWithData(..)
            | ReadResult::Fallback
            | ReadResult::Ignore => panic!("expected an open command"),
            ReadResult::Error(message) => panic!("expected an open command, got: {message}"),
        }
    }

    fn is_error(result: &ReadResult<Command>) -> bool {
        matches!(result, ReadResult::Error(_))
    }

    #[test]
    fn a_valid_open_carries_the_picture_the_list_and_the_monitor() {
        let folder = tempfile::tempdir().expect("temp folder");
        let first = picture_in(&folder, "a.png");
        let second = picture_in(&folder, "b.jpg");
        let input = json!({
            "path": second,
            "images": [first, second],
            "monitor": { "x": -1920, "y": 0, "width": 1920, "height": 1080 },
        });
        let open = open_of(parse_request(&request("view", input)));
        assert_eq!(open.path, second);
        assert_eq!(open.images, vec![first, second]);
        assert_eq!(
            open.monitor,
            Some(MonitorArea {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080
            })
        );
    }

    #[test]
    fn a_path_missing_from_the_list_is_added() {
        let folder = tempfile::tempdir().expect("temp folder");
        let only = picture_in(&folder, "only.png");
        let open = open_of(parse_request(&request("view", json!({ "path": only }))));
        assert_eq!(open.images, vec![only]);
    }

    #[test]
    fn list_entries_that_cannot_be_shown_are_dropped() {
        let folder = tempfile::tempdir().expect("temp folder");
        let shown = picture_in(&folder, "a.png");
        let input = json!({
            "path": shown,
            "images": ["relative/b.png", folder.path().join("notes.txt"), shown],
        });
        let open = open_of(parse_request(&request("view", input)));
        assert_eq!(open.images, vec![shown]);
    }

    #[test]
    fn an_open_that_cannot_work_is_answered_with_an_error() {
        let folder = tempfile::tempdir().expect("temp folder");
        let notes = picture_in(&folder, "notes.txt");
        let cases = [
            ("no input", Value::Null),
            ("not an object", json!("a.png")),
            ("no path", json!({ "images": [] })),
            ("relative path", json!({ "path": "a.png" })),
            (
                "missing file",
                json!({ "path": folder.path().join("gone.png") }),
            ),
            ("not a picture type", json!({ "path": notes })),
            ("a folder", json!({ "path": folder.path().join("sub.png") })),
        ];
        std::fs::create_dir(folder.path().join("sub.png")).expect("folder named like a picture");
        for (name, input) in cases {
            assert!(is_error(&parse_request(&request("view", input))), "{name}");
        }
    }

    #[test]
    fn the_control_actions_keep_their_routes() {
        let null = Value::Null;
        assert!(matches!(
            parse_request(&request("ping", null.clone())),
            ReadResult::Handled
        ));
        assert!(matches!(
            parse_request(&request("kill", null.clone())),
            ReadResult::Command(Command::Kill)
        ));
        assert!(matches!(
            parse_request(&request("reload", null.clone())),
            ReadResult::Command(Command::Reload)
        ));
        assert!(matches!(
            parse_request(&request("settings", null.clone())),
            ReadResult::Command(Command::Settings)
        ));
        for theme in ["theme", "theme bone amber"] {
            assert!(
                matches!(
                    parse_request(&request(theme, null.clone())),
                    ReadResult::Command(Command::Theme)
                ),
                "{theme}"
            );
        }
    }

    #[test]
    fn an_unknown_action_is_an_error_never_a_fallback() {
        for action in ["themes", "show", "reloaded", ""] {
            assert!(
                is_error(&parse_request(&request(action, Value::Null))),
                "{action}"
            );
        }
    }
}
