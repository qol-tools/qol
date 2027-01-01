use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use gpui::*;

use crate::app;
use crate::discovery::{self, PreloadedEntries, SharedEntries, SharedEntryState};
use crate::monitor::MonitorTracker;
use qol_gpui::command_loop::LoopFlow;
use qol_plugin_daemon::notification::send_failure;
use qol_runtime::could_not;
use qol_sync::Mutex;

use super::keepalive;
use super::window_host::{
    activate_or_open_launcher, any_showing, pre_create_ghost, spawn_ghost_reposition_listener,
    spawn_topology_listener, ActiveLaunchers,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupIntent {
    Hidden,
    Visible,
    Flow(String),
}

pub fn run(intent: StartupIntent) {
    let show_immediately = intent != StartupIntent::Hidden;
    let startup_flow = match intent {
        StartupIntent::Flow(plugin_id) => Some(plugin_id),
        StartupIntent::Hidden | StartupIntent::Visible => None,
    };
    log::debug!("run start show_immediately={show_immediately}");

    let (tx, rx) = mpsc::channel();
    if !app::start_listener(tx) {
        log::warn!("daemon listener failed, exiting");
        return;
    }
    log::info!("daemon listener started");

    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        #[cfg(debug_assertions)]
        log::debug!("run: pid={}", std::process::id());

        let focus_cache = MonitorTracker::start(cx);

        let entries: SharedEntries = Arc::new(Mutex::new(SharedEntryState::pending()));
        let active: Rc<RefCell<ActiveLaunchers>> =
            Rc::new(RefCell::new(ActiveLaunchers::default()));

        keepalive::open_keepalive_window(cx);
        qol_gpui::platform::set_accessory_policy();

        super::window_host::apply_ghost_debug();

        pre_create_ghost(entries.clone(), active.clone(), focus_cache.clone(), cx);
        spawn_ghost_reposition_listener(active.clone(), focus_cache.clone(), cx);
        spawn_topology_listener(entries.clone(), active.clone(), focus_cache.clone(), cx);

        spawn_command_poll(entries.clone(), active.clone(), rx, focus_cache.clone(), cx);
        let (published, snapshots) = mpsc::channel();
        qol_gpui::command_loop::spawn_receiver_loop(cx, snapshots, warm_icons);
        discovery::start(
            entries.clone(),
            published,
            crate::config::load_launcher_config().extra_file_scan_roots,
        );

        if show_immediately {
            #[cfg(debug_assertions)]
            log::debug!("show_immediately");
            cx.spawn({
                let entries = entries.clone();
                let active = active.clone();
                let focus_cache = focus_cache.clone();
                async move |cx: &mut AsyncApp| {
                    wait_for_entries(&entries, cx).await;
                    let snapshot = cx
                        .background_spawn(async move { focus_cache.snapshot().map(|(m, _)| m) })
                        .await;
                    let _ = cx.update(|cx| {
                        activate_or_open_launcher(entries, active, snapshot, startup_flow, cx);
                    });
                }
            })
            .detach();
        }
    });

    app::cleanup();
}

fn spawn_command_poll(
    entries: SharedEntries,
    active: Rc<RefCell<ActiveLaunchers>>,
    rx: mpsc::Receiver<app::Command>,
    focus_cache: MonitorTracker,
    cx: &mut App,
) {
    qol_gpui::command_loop::spawn_command_loop(cx, rx, move |cx, cmd| {
        let entries = entries.clone();
        let active = active.clone();
        let focus_cache = focus_cache.clone();
        async move {
            match cmd {
                app::Command::Show => {
                    show_launcher(entries, active, focus_cache, None, &cx).await;
                    LoopFlow::Continue
                }
                app::Command::Flow(plugin_id) => {
                    show_launcher(entries, active, focus_cache, Some(plugin_id), &cx).await;
                    LoopFlow::Continue
                }
                app::Command::Reload => {
                    let _ = cx.update(move |cx| reload_ghost_debug(&active, cx));
                    LoopFlow::Continue
                }
                app::Command::Settings => {
                    dispatch_settings(&cx, focus_cache).await;
                    LoopFlow::Continue
                }
                app::Command::Theme { native, accent } => {
                    qol_gpui::theme::set_runtime_theme_override(
                        native.as_deref(),
                        accent.as_deref(),
                    );
                    let _ = cx.update(|cx| cx.refresh_windows());
                    LoopFlow::Continue
                }
                app::Command::Kill => LoopFlow::Stop,
            }
        }
    });
}

async fn show_launcher(
    entries: SharedEntries,
    active: Rc<RefCell<ActiveLaunchers>>,
    focus_cache: MonitorTracker,
    flow: Option<String>,
    cx: &AsyncApp,
) {
    wait_for_entries(&entries, cx).await;
    let snapshot = cx
        .background_spawn(async move { focus_cache.snapshot().map(|(m, _)| m) })
        .await;
    let _ = cx.update(move |cx| activate_or_open_launcher(entries, active, snapshot, flow, cx));
}

async fn dispatch_settings(cx: &AsyncApp, focus_cache: MonitorTracker) {
    let opened = qol_gpui::settings_panel::open_plugin_settings(
        crate::PLUGIN_ID,
        "Launcher Settings",
        crate::config::contract(),
        focus_cache,
        qol_gpui::settings_panel::SettingsRuntime::empty(),
        cx,
    )
    .await;
    if let Err(error) = opened {
        log::warn!("settings panel failed, opening browser: {error:#}");
        if let Err(error) =
            qol_apps::desktop_integration::open_plugin_settings_via_tray(crate::PLUGIN_ID)
        {
            send_failure(&could_not("open the settings").logged(error));
        }
    }
}

fn reload_ghost_debug(active: &Rc<RefCell<ActiveLaunchers>>, cx: &mut App) {
    super::window_host::apply_ghost_debug();
    if any_showing(active, cx) {
        return;
    }
    let keys = active.borrow().keys();
    qol_gpui::ghost::reconcile_active(&keys, |key| {
        qol_gpui::ghost::ghost_window_title(super::LAUNCHER_WINDOW_TITLE, key)
    });
}

fn warm_icons(cx: &mut App, entries: Arc<PreloadedEntries>) {
    for icon in entries
        .app_faces
        .values()
        .filter_map(|face| face.icon.clone())
    {
        let _ = cx.fetch_asset::<ImgResourceLoader>(&Resource::from(icon));
    }
}

async fn wait_for_entries(entries: &SharedEntries, cx: &AsyncApp) {
    let executor = cx.background_executor().clone();
    loop {
        let ready = entries.lock().loaded_once;
        if ready {
            break;
        }
        executor.timer(Duration::from_millis(50)).await;
    }
}
