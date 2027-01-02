use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{px, size, App, AppContext, Application, AsyncApp};
use qol_gpui::surface::{window_keys, OpenedSurface, Surface, WindowMemory};
use qol_plugin_daemon::notification::send_failure;
use qol_runtime::protocol::Told;
use qol_runtime::{could_not, no, CouldNot};
use qol_sync::Mutex;
use qol_terminal_sessions::cli::CliSessionInterpreter;
use qol_terminal_sessions::{SessionBinding, SessionId};

use crate::config;
use crate::daemon::actions::{self, Command};
use crate::daemon::reconcile;
use crate::diagnostics::{anomaly, snapshot};
use crate::host::TerminalHost;
use crate::session::registry::Registry;
use crate::session::service::{SharedSnapshotCache, SystemServiceProbe};
use crate::session::status::Status;
use crate::storage::{paths, persist};
use crate::ui::placement::{Corner, CORNER_MARGIN};
use crate::ui::{collapse, trace, SessionsView, WINDOW_TITLE};
use qol_gpui::command_loop::LoopFlow;
use qol_gpui::monitor::MonitorTracker;

const APP_ID: &str = crate::PLUGIN_ID;
const WINDOW_WIDTH: f32 = 360.0;
const WINDOW_HEIGHT: f32 = 400.0;
const VISIBLE_ACTIVE_RECONCILE_INTERVAL: Duration = Duration::from_secs(1);
const VISIBLE_RECONCILE_INTERVAL: Duration = Duration::from_secs(3);
const HIDDEN_ACTIVE_RECONCILE_INTERVAL: Duration = Duration::from_secs(3);
const HIDDEN_RECONCILE_INTERVAL: Duration = Duration::from_secs(10);

type SharedPanel = Rc<RefCell<Option<OpenedSurface<SessionsView>>>>;
type AttentionCursor = Arc<Mutex<Option<SessionId>>>;

#[derive(Clone)]
struct PanelPlacement {
    tracker: MonitorTracker,
    corner: Corner,
}

struct ReconcileRuntime {
    interpreter: Arc<CliSessionInterpreter>,
    service_commands: Arc<[String]>,
    caches: Arc<Mutex<reconcile::ReconcileCaches>>,
    service_snapshot: SharedSnapshotCache,
}

pub fn run(show_on_start: bool) -> anyhow::Result<()> {
    let plugin_id = crate::daemon::plugin_id();
    anomaly::set_default_dir(paths::anomalies_dir(&plugin_id));
    #[cfg(debug_assertions)]
    anomaly::enable();

    let registry: Arc<Mutex<Registry>> = Arc::new(Mutex::new(Registry::default()));
    let host: Arc<dyn TerminalHost + Send + Sync> = crate::host::system();

    if let Some(path) = paths::state_path(&plugin_id) {
        registry.lock().restore(persist::load(&path));
    }

    let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
    if !actions::start_listener(cmd_tx) {
        anyhow::bail!("action listener failed to bind");
    }

    let cfg = config::load();
    let corner = cfg.corner();
    let service_commands: Arc<[String]> = Arc::from(cfg.service_commands);
    let cli_interpreter = Arc::new(CliSessionInterpreter::system());
    let reconcile_caches = Arc::new(Mutex::new(
        reconcile::ReconcileCaches::with_parked_dir(qol_terminal_sessions::park::parked_dir())
            .with_closed_dir(qol_terminal_sessions::closed::closed_dir())
            .with_fork_watches(qol_sessions_engine::fork_watch::WatchStore::system().ok())
            .with_messaging(),
    ));
    let service_snapshot = SharedSnapshotCache::default();

    let probe =
        SystemServiceProbe::with_shared_cache(service_commands.to_vec(), service_snapshot.clone());
    reconcile::tick_with_caches(
        &registry,
        host.as_ref(),
        cli_interpreter.as_ref(),
        &probe,
        now_secs(),
        mono_now(),
        &mut reconcile_caches.lock(),
    );

    let reg_for_app = registry.clone();
    let host_for_app = host.clone();
    Application::new().run(move |cx| {
        qol_gpui::fonts::install(cx);
        qol_gpui::keepalive::open_keepalive(cx, Some(APP_ID));
        qol_gpui::platform::set_accessory_policy();

        let tracker = MonitorTracker::start(cx);
        let panel: SharedPanel = Rc::new(RefCell::new(None));
        if show_on_start {
            *panel.borrow_mut() = open_panel(
                &tracker,
                reg_for_app.clone(),
                host_for_app.clone(),
                corner,
                cx,
            );
        }
        let attention_cursor: AttentionCursor = Arc::new(Mutex::new(None));
        spawn_reconcile_timer(
            reg_for_app.clone(),
            host_for_app.clone(),
            ReconcileRuntime {
                interpreter: cli_interpreter.clone(),
                service_commands: service_commands.clone(),
                caches: reconcile_caches.clone(),
                service_snapshot: service_snapshot.clone(),
            },
            panel.clone(),
            show_on_start,
            cx,
        );
        spawn_command_poll(
            cmd_rx,
            panel,
            reg_for_app.clone(),
            host_for_app.clone(),
            attention_cursor,
            PanelPlacement { tracker, corner },
            cx,
        );
    });
    Ok(())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn mono_now() -> u64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_secs()
}

fn snapshot_now(
    host: &Arc<dyn TerminalHost + Send + Sync>,
    registry: &Arc<Mutex<Registry>>,
) -> Result<Told, CouldNot> {
    let failure = || could_not("save the snapshot");
    let dir = paths::snapshots_dir(&crate::daemon::plugin_id())
        .ok_or_else(|| failure().logged("no data dir"))?;
    let panel: HashMap<SessionId, Status> = registry
        .lock()
        .sorted()
        .into_iter()
        .map(|s| (s.id, s.status))
        .collect();
    let path = snapshot::capture_all(host.as_ref(), &panel, &dir, now_secs())
        .map_err(|error| failure().logged(error))?;
    log::debug!("snapshot -> {}", path.display());
    Ok(Told::done())
}

fn open_panel(
    tracker: &MonitorTracker,
    registry: Arc<Mutex<Registry>>,
    host: Arc<dyn TerminalHost + Send + Sync>,
    corner: Corner,
    cx: &mut App,
) -> Option<OpenedSurface<SessionsView>> {
    let result = Surface::overlay_panel(WindowMemory::reopened_by_action(
        window_keys::CLI_SESSIONS,
        APP_ID,
        "open",
    ))
    .title(WINDOW_TITLE)
    .title_bar(config::load().title_bar)
    .app_id(APP_ID)
    .size(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)))
    .min_size(collapse::unfolded_min_size())
    .placement(qol_gpui::placement::MonitorPlacement::corner(
        corner,
        CORNER_MARGIN,
    ))
    .stays_live_while({
        let registry = registry.clone();
        move || registry.lock().session_holds_focus()
    })
    .show_focused(tracker, cx, move |dismisser, window, cx| {
        SessionsView::new(registry, host, corner, dismisser, window, cx)
    });
    let opened = match result {
        Ok(opened) => opened,
        Err(error) => {
            send_failure(&could_not("open the overview").logged(&error));
            #[cfg(debug_assertions)]
            qol_runtime::probe!("CLI_SESSIONS_OPENPANEL", "opened=false err={error}");
            return None;
        }
    };
    #[cfg(debug_assertions)]
    qol_runtime::probe!("CLI_SESSIONS_OPENPANEL", "opened=true title={WINDOW_TITLE}");
    cx.activate(true);
    Some(opened)
}

fn spawn_reconcile_timer(
    registry: Arc<Mutex<Registry>>,
    host: Arc<dyn TerminalHost + Send + Sync>,
    runtime: ReconcileRuntime,
    panel: SharedPanel,
    show_on_start: bool,
    cx: &mut gpui::App,
) {
    let mut active = active_session_exists(&registry);
    let mut panel_showing = show_on_start;
    cx.spawn(async move |cx: &mut AsyncApp| loop {
        let interval = reconcile_interval(panel_showing, active);
        #[cfg(debug_assertions)]
        qol_runtime::probe!(
            "CLI_SESSIONS_RECON",
            "phase=schedule interval_ms={} active={active} panel_showing={panel_showing}",
            interval.as_millis()
        );
        cx.background_executor().timer(interval).await;
        let reg = registry.clone();
        let h = host.clone();
        let interpreter = runtime.interpreter.clone();
        let commands = runtime.service_commands.clone();
        let cache = runtime.caches.clone();
        let service_snapshot = runtime.service_snapshot.clone();
        let now = now_secs();
        let mono = mono_now();
        cx.background_spawn(async move {
            let probe = SystemServiceProbe::with_shared_cache(commands.to_vec(), service_snapshot);
            let notices = reconcile::tick_with_caches(
                &reg,
                h.as_ref(),
                interpreter.as_ref(),
                &probe,
                now,
                mono,
                &mut cache.lock(),
            );
            for notice in &notices {
                crate::ui::notify::send(notice);
            }
        })
        .await;
        panel_showing = cx
            .update(|cx| notify_panel_if_showing(&panel, cx))
            .unwrap_or(false);
        active = active_session_exists(&registry);
    })
    .detach();
}

fn spawn_command_poll(
    cmd_rx: mpsc::Receiver<Command>,
    panel: SharedPanel,
    registry: Arc<Mutex<Registry>>,
    host: Arc<dyn TerminalHost + Send + Sync>,
    attention_cursor: AttentionCursor,
    placement: PanelPlacement,
    cx: &mut gpui::App,
) {
    qol_gpui::command_loop::spawn_command_loop(cx, cmd_rx, move |cx, cmd| {
        let panel = panel.clone();
        let registry = registry.clone();
        let host = host.clone();
        let attention_cursor = attention_cursor.clone();
        let placement = placement.clone();
        async move {
            match cmd {
                Command::Open => {
                    #[cfg(debug_assertions)]
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=open");
                    let _ = cx.update(move |cx| {
                        open_or_show_panel(&panel, registry, host, &placement, cx);
                    });
                    LoopFlow::Continue
                }
                Command::NextAttention(answer) => {
                    #[cfg(debug_assertions)]
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=next");
                    let jumped = cx
                        .update(move |cx| jump_to_next_attention_in_panel(&panel, cx))
                        .ok()
                        .flatten();
                    if let Some(found) = jumped {
                        answer.tell(jump_told(found));
                        return LoopFlow::Continue;
                    }
                    cx.background_spawn(async move {
                        answer.end(jump_to_next_attention_without_panel(
                            &registry,
                            host.as_ref(),
                            &attention_cursor,
                        ))
                    })
                    .await;
                    LoopFlow::Continue
                }
                Command::Focus(session) => {
                    #[cfg(debug_assertions)]
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=focus id={session}");
                    cx.background_spawn(async move {
                        focus_session(&registry, host.as_ref(), &session)
                    })
                    .await;
                    LoopFlow::Continue
                }
                Command::Reopen(park) => {
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=reopen park={park}");
                    cx.background_spawn(async move { reopen_park(&park) })
                        .detach();
                    LoopFlow::Continue
                }
                Command::Snapshot(answer) => {
                    #[cfg(debug_assertions)]
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=snapshot");
                    cx.background_spawn(async move { answer.end(snapshot_now(&host, &registry)) })
                        .await;
                    LoopFlow::Continue
                }
                Command::Theme { native, accent } => {
                    qol_gpui::theme::set_runtime_theme_override(
                        native.as_deref(),
                        accent.as_deref(),
                    );
                    let _ = cx.update(|cx| cx.refresh_windows());
                    LoopFlow::Continue
                }
                Command::Kill => {
                    #[cfg(debug_assertions)]
                    qol_runtime::probe!("CLI_SESSIONS_CMD", "cmd=kill");
                    LoopFlow::Stop
                }
            }
        }
    });
}

fn clear_panel(panel: &SharedPanel) {
    *panel.borrow_mut() = None;
}

fn reconcile_interval(panel_showing: bool, active: bool) -> Duration {
    match (panel_showing, active) {
        (true, true) => VISIBLE_ACTIVE_RECONCILE_INTERVAL,
        (true, false) => VISIBLE_RECONCILE_INTERVAL,
        (false, true) => HIDDEN_ACTIVE_RECONCILE_INTERVAL,
        (false, false) => HIDDEN_RECONCILE_INTERVAL,
    }
}

fn active_session_exists(registry: &Arc<Mutex<Registry>>) -> bool {
    registry
        .lock()
        .sorted()
        .iter()
        .any(|session| matches!(session.status, Status::Working | Status::NeedsYou))
}

fn notify_panel_if_showing(panel: &SharedPanel, cx: &mut App) -> bool {
    let showing = panel.borrow().as_ref().and_then(|opened| {
        opened.update_view(cx, |view, _, cx| {
            if view.is_showing() {
                cx.notify();
            }
            view.is_showing()
        })
    });
    match showing {
        Some(showing) => showing,
        None => {
            clear_panel(panel);
            false
        }
    }
}

fn open_or_show_panel(
    panel: &SharedPanel,
    registry: Arc<Mutex<Registry>>,
    host: Arc<dyn TerminalHost + Send + Sync>,
    placement: &PanelPlacement,
    cx: &mut App,
) {
    if panel.borrow().is_some() {
        if show_panel(panel, &placement.tracker, cx) {
            return;
        }
        clear_panel(panel);
    }
    *panel.borrow_mut() = open_panel(&placement.tracker, registry, host, placement.corner, cx);
}

fn expand_on_open(collapsed: bool) -> bool {
    collapsed
}

fn expand_panel_for_open(panel: &SharedPanel, cx: &mut App) -> bool {
    panel
        .borrow()
        .as_ref()
        .and_then(|opened| {
            opened.update_view(cx, |view, window, cx| {
                if !expand_on_open(view.is_collapsed()) {
                    return true;
                }
                view.expand_panel(window, cx)
            })
        })
        .unwrap_or(false)
}

fn show_panel(panel: &SharedPanel, tracker: &MonitorTracker, cx: &mut App) -> bool {
    let _reason = qol_gpui::popup_window::reason_scope("open-command");
    if !expand_panel_for_open(panel, cx) {
        trace::open_command(false);
        return false;
    }
    let presented = panel
        .borrow_mut()
        .as_mut()
        .is_some_and(|opened| opened.present(tracker, cx));
    trace::open_command(presented);
    if !presented {
        return false;
    }
    let updated = panel
        .borrow()
        .as_ref()
        .and_then(|opened| {
            opened.update_view(cx, |view, _, cx| {
                view.set_showing(true);
                cx.notify();
            })
        })
        .is_some();
    if updated {
        cx.activate(true);
    }
    updated
}

fn jump_told(found: bool) -> Told {
    if found {
        return Told::done();
    }
    Told::nothing(no("session needs you"))
}

fn jump_to_next_attention_in_panel(panel: &SharedPanel, cx: &mut App) -> Option<bool> {
    let jumped = panel.borrow().as_ref().and_then(|opened| {
        opened.update_view(cx, |view, _, cx| {
            let found = view.jump_to_next_attention(cx);
            cx.notify();
            found
        })
    });
    if jumped.is_none() {
        clear_panel(panel);
    }
    jumped
}

fn jump_to_next_attention_without_panel(
    registry: &Arc<Mutex<Registry>>,
    host: &(dyn TerminalHost + Send + Sync),
    attention_cursor: &AttentionCursor,
) -> Result<Told, CouldNot> {
    let Some(target) = next_attention_target(registry, attention_cursor) else {
        return Ok(jump_told(false));
    };
    trace::focus_start("next-attention", target.session_id());
    let result = host.focus(&target);
    trace::focus_result("next-attention", target.session_id(), &result);
    result
        .map(|()| jump_told(true))
        .map_err(|error| unfocused(&error))
}

fn focus_session(
    registry: &Arc<Mutex<Registry>>,
    host: &(dyn TerminalHost + Send + Sync),
    session: &SessionId,
) {
    let target = registry.lock().get(session).and_then(|row| row.binding());
    let Some(target) = target else {
        log::info!("[cli-sessions] focus skipped: session {session} is gone");
        return;
    };
    trace::focus_start("notification", target.session_id());
    let result = host.focus(&target);
    trace::focus_result("notification", target.session_id(), &result);
    tell_unfocused(result);
}

fn tell_unfocused(result: anyhow::Result<()>) {
    if let Err(error) = result {
        send_failure(&unfocused(&error));
    }
}

fn unfocused(error: &anyhow::Error) -> CouldNot {
    could_not("show the session").caused_by(error)
}

fn reopen_park(park: &str) {
    match crate::park::unpark(park) {
        Ok(outcome) => log::info!("[cli-sessions] {outcome}"),
        Err(error) => send_failure(&could_not("reopen the session").caused_by(&error)),
    }
}

fn next_attention_target(
    registry: &Arc<Mutex<Registry>>,
    attention_cursor: &AttentionCursor,
) -> Option<SessionBinding> {
    let rows = registry.lock().sorted();
    let current = attention_cursor
        .lock()
        .as_ref()
        .and_then(|id| rows.iter().position(|row| &row.id == id));
    let index = crate::ui::nav::next_attention_row(&rows, current)?;
    let target = rows.get(index)?;
    let binding = target.binding()?;
    *attention_cursor.lock() = Some(target.id.clone());
    Some(binding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_fits_inside_the_designed_opening_size() {
        let min_size = collapse::unfolded_min_size();
        assert!(min_size.width <= px(WINDOW_WIDTH));
        assert!(min_size.height <= px(WINDOW_HEIGHT));
        assert!(min_size.height > px(collapse::STRIP_HEIGHT));
    }

    #[test]
    fn open_action_expands_only_a_collapsed_panel() {
        assert!(expand_on_open(true));
        assert!(!expand_on_open(false));
    }

    #[test]
    fn hidden_reconcile_interval_is_slower_than_visible() {
        assert!(reconcile_interval(false, false) > reconcile_interval(true, false));
    }

    #[test]
    fn active_reconcile_interval_is_faster_than_calm_intervals() {
        for panel_showing in [false, true] {
            assert!(
                reconcile_interval(panel_showing, true) < reconcile_interval(panel_showing, false),
                "panel_showing={panel_showing}"
            );
        }
    }

    #[test]
    fn only_a_visible_panel_earns_the_fastest_active_cadence() {
        assert!(reconcile_interval(false, true) > reconcile_interval(true, true));
    }

    #[test]
    fn hidden_active_reconcile_interval_is_no_faster_than_a_watched_calm_panel() {
        assert!(reconcile_interval(false, true) >= reconcile_interval(true, false));
    }
}
