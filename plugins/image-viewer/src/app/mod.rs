mod daemon;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Instant;

use futures::channel::mpsc as async_mpsc;
use futures::StreamExt;
use gpui::{App, AppContext, Application, AsyncApp};
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::settings_panel::SettingsRuntime;
use qol_plugin_daemon::notification::send_failure;
use qol_runtime::could_not;

use crate::ui::Viewer;
use crate::PLUGIN_ID;

const APP_ID: &str = "qol-tray-image-viewer";
const SETTINGS_HEADING: &str = "Image Viewer Settings";

pub fn should_run_daemon(args: &[String]) -> bool {
    should_run_daemon_with_env(
        args.is_empty(),
        qol_plugin_daemon::daemon::asked_to_replace_existing(),
    )
}

fn should_run_daemon_with_env(args_empty: bool, daemon_spawn: bool) -> bool {
    args_empty && daemon_spawn
}

pub fn run() {
    qol_runtime::probe!("IMAGE_VIEWER_DAEMON_START", "pid={}", std::process::id());
    let (tx, rx) = mpsc::channel();
    if !daemon::start_listener(tx) {
        qol_runtime::probe!("IMAGE_VIEWER_DAEMON_EXIT", "reason=listener-unavailable");
        return;
    }
    let config = crate::config::load();

    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        qol_gpui::keepalive::open_keepalive(cx, Some(APP_ID));
        let viewer = Rc::new(RefCell::new(Viewer::new(MonitorTracker::start(cx), config)));
        spawn_command_loop(rx, viewer, cx);
        qol_runtime::probe!("IMAGE_VIEWER_DAEMON_APP", "state=ready");
    });

    daemon::cleanup();
    qol_runtime::probe!("IMAGE_VIEWER_DAEMON_EXIT", "reason=app-quit");
}

fn spawn_command_loop(
    rx: mpsc::Receiver<daemon::Command>,
    viewer: Rc<RefCell<Viewer>>,
    cx: &mut App,
) {
    let (tx, mut async_rx) = async_mpsc::unbounded();
    let bridge = std::thread::Builder::new()
        .name("qol-image-viewer-command-bridge".to_string())
        .spawn(move || {
            while let Ok(command) = rx.recv() {
                if tx.unbounded_send(command).is_err() {
                    break;
                }
            }
        });
    if let Err(error) = bridge {
        log::warn!("the command bridge could not start: {error}");
        cx.quit();
        return;
    }

    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(command) = async_rx.next().await {
            match command {
                daemon::Command::Open(request) => {
                    let received = Instant::now();
                    qol_runtime::probe!(
                        "IMAGE_VIEWER_OPEN",
                        "stage=received images={}",
                        request.images.len()
                    );
                    let viewer = viewer.clone();
                    if cx
                        .update(move |cx| viewer.borrow_mut().open(request, received, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                daemon::Command::Reload => {
                    let config = cx.background_spawn(async { crate::config::load() }).await;
                    qol_runtime::probe!("IMAGE_VIEWER_CMD", "action=reload");
                    let viewer = viewer.clone();
                    if cx
                        .update(move |cx| viewer.borrow_mut().set_config(config, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                daemon::Command::Settings => {
                    let tracker = viewer.borrow().tracker();
                    cx.spawn(async move |cx: &mut AsyncApp| open_settings(tracker, cx).await)
                        .detach();
                }
                daemon::Command::Theme => {
                    if cx.update(|cx| cx.refresh_windows()).is_err() {
                        break;
                    }
                }
                daemon::Command::Kill => {
                    qol_runtime::probe!("IMAGE_VIEWER_CMD", "action=kill");
                    break;
                }
            }
        }
        let _ = cx.update(|app| app.quit());
    })
    .detach();
}

async fn open_settings(tracker: MonitorTracker, cx: &AsyncApp) {
    let opened = qol_gpui::settings_panel::open_plugin_settings(
        PLUGIN_ID,
        SETTINGS_HEADING,
        crate::config::contract(),
        tracker,
        SettingsRuntime::empty(),
        cx,
    )
    .await;
    match opened {
        Ok(()) => qol_runtime::probe!("IMAGE_VIEWER_SETTINGS", "result=shown"),
        Err(error) => send_failure(&could_not("open the settings").caused_by(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::should_run_daemon_with_env;

    #[test]
    fn the_daemon_runs_only_for_a_daemon_spawn_without_arguments() {
        let cases = [
            (true, true, true),
            (true, false, false),
            (false, true, false),
            (false, false, false),
        ];
        for (args_empty, daemon_spawn, expected) in cases {
            assert_eq!(
                should_run_daemon_with_env(args_empty, daemon_spawn),
                expected,
                "args_empty={args_empty} daemon_spawn={daemon_spawn}"
            );
        }
    }
}
