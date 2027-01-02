pub(crate) mod daemon;
mod recording_action;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use futures::channel::mpsc::{self as async_mpsc, UnboundedReceiver};
use futures::StreamExt;
use gpui::*;
use qol_gpui::monitor::MonitorTracker;
use qol_gpui::window::ActiveWindows;
use qol_plugin_daemon::notification::send_failure;
use qol_runtime::protocol::Told;
use qol_runtime::{could_not, CouldNot};

use crate::capture::actions::ShotAction;
use crate::capture::geometry::rect_label;
use crate::capture::monitor::{RECORD_MONITOR_ACTION, SCREENSHOT_MONITOR_ACTION};
use crate::capture::screenshot::PreviewCapture;
use crate::ui::preview::PreviewWindows;

const APP_ID: &str = "qol-tray-shot";
const NO_MONITOR: &str = "qol cannot find the active monitor";
const RECORDING_COUNTDOWN_STEP: Duration = Duration::from_secs(1);
const CAPTURE_STATUS_TIMEOUT: Duration = Duration::from_millis(2_800);
const PREWARM_RETRY_INTERVAL: Duration = Duration::from_millis(500);
const PREWARM_RETRY_LIMIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
struct State {
    windows: PreviewWindows,
    tracker: MonitorTracker,
    flow: ShotFlowGate,
    recording_action: recording_action::RecordingActionController,
    capture_status: crate::ui::capture_status::CaptureStatusUi,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureArea {
    Selection,
    ActiveMonitor,
}

impl CaptureArea {
    fn screenshot_action(self) -> &'static str {
        match self {
            Self::Selection => "screenshot",
            Self::ActiveMonitor => SCREENSHOT_MONITOR_ACTION,
        }
    }

    fn record_action(self) -> &'static str {
        match self {
            Self::Selection => "record",
            Self::ActiveMonitor => RECORD_MONITOR_ACTION,
        }
    }
}

#[derive(Clone)]
struct ShotFlowGate {
    active: Rc<Cell<bool>>,
}

struct ShotFlowGuard {
    active: Rc<Cell<bool>>,
    _capture: crate::capture::gate::CaptureGuard,
}

impl ShotFlowGate {
    fn new() -> Self {
        Self {
            active: Rc::new(Cell::new(false)),
        }
    }

    fn try_begin(&self) -> Option<ShotFlowGuard> {
        if self.active.get() {
            return None;
        }
        let capture = crate::capture::gate::try_acquire("daemon-flow")?;
        self.active.set(true);
        Some(ShotFlowGuard {
            active: self.active.clone(),
            _capture: capture,
        })
    }
}

impl Drop for ShotFlowGuard {
    fn drop(&mut self) {
        self.active.set(false);
    }
}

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
    qol_runtime::probe!("SHOT_DAEMON_START", "pid={}", std::process::id());
    let (tx, rx) = mpsc::channel();
    if !daemon::start_listener(tx) {
        qol_runtime::probe!("SHOT_DAEMON_EXIT", "reason=listener-unavailable");
        return;
    }
    crate::platform::watch_daemon_stop(crate::capture::recording::stop_recording_for_daemon_exit);

    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_runtime::probe!("SHOT_DAEMON_APP", "state=running");
        qol_gpui::platform::set_accessory_policy();
        qol_gpui::popup_window::set_unmap_hide(true);
        qol_gpui::keepalive::open_keepalive(cx, Some(APP_ID));

        let tracker = MonitorTracker::start(cx);
        let state = State {
            windows: Rc::new(RefCell::new(ActiveWindows::default())),
            tracker: tracker.clone(),
            flow: ShotFlowGate::new(),
            recording_action: recording_action::RecordingActionController::default(),
            capture_status: crate::ui::capture_status::CaptureStatusUi::new(tracker.clone()),
        };
        spawn_active_monitor_cache(cx);
        spawn_ui_heartbeat(cx);
        crate::ui::preview::pre_create(&state.windows, &state.tracker, cx);
        if state.windows.borrow().is_empty() {
            spawn_prewarm_retry(state.windows.clone(), state.tracker.clone(), cx);
        }
        crate::ui::region_selector::pre_create_selector(cx);
        crate::ui::pinned::pre_create(cx);
        spawn_screenshot_loop(rx, state, cx);
        qol_runtime::probe!("SHOT_DAEMON_APP", "state=ready");
    });

    daemon::cleanup();
    qol_runtime::probe!("SHOT_DAEMON_EXIT", "reason=app-quit");
}

fn spawn_screenshot_loop(rx: mpsc::Receiver<daemon::Command>, state: State, cx: &mut App) {
    let (tx, mut async_rx) = async_mpsc::unbounded();
    let bridge = std::thread::Builder::new()
        .name("qol-shot-command-bridge".to_string())
        .spawn(move || {
            while let Ok(cmd) = rx.recv() {
                if tx.unbounded_send(cmd).is_err() {
                    break;
                }
            }
        });
    if let Err(error) = bridge {
        qol_runtime::probe!("SHOT_CMD_LOOP", "state=bridge-error error={error}");
        cx.quit();
        return;
    }

    cx.spawn(async move |cx: &mut AsyncApp| {
        let cx = cx.clone();
        let mut pending = VecDeque::new();
        loop {
            let Some(cmd) = next_command(&mut async_rx, &mut pending).await else {
                qol_runtime::probe!("SHOT_CMD_LOOP", "state=closed");
                break;
            };
            trace_command("dequeued", &cmd);
            let was_screenshot = is_screenshot_command(&cmd);
            let keep_running = handle_command(&cx, &state, cmd).await;
            if !keep_running {
                break;
            }
            if was_screenshot {
                let dropped = drain_stale_screenshot_commands(&mut async_rx, &mut pending);
                if dropped > 0 {
                    qol_runtime::probe!("SHOT_CAPTURE_DROP_QUEUED", "count={}", dropped);
                }
            }
        }
        let _ = cx.update(|app| app.quit());
    })
    .detach();
}

async fn next_command(
    rx: &mut UnboundedReceiver<daemon::Command>,
    pending: &mut VecDeque<daemon::Command>,
) -> Option<daemon::Command> {
    if let Some(cmd) = pending.pop_front() {
        return Some(cmd);
    }
    rx.next().await
}

async fn handle_command(cx: &AsyncApp, state: &State, cmd: daemon::Command) -> bool {
    match cmd {
        daemon::Command::Screenshot => capture_and_preview(cx, state, CaptureArea::Selection).await,
        daemon::Command::Preview => preview_latest(cx, state).await,
        daemon::Command::Reload => reload_config(cx, state).await,
        daemon::Command::Theme => {
            let _ = cx.update(|cx| cx.refresh_windows());
        }
        daemon::Command::Copy(action, answer) => {
            cx.background_spawn(async move { answer.end(copy_latest(action)) })
                .await;
        }
        daemon::Command::Cli(action) => run_cli(cx, state, action).await,
        daemon::Command::Kill => {
            qol_runtime::probe!("SHOT_CMD", "action=kill");
            return false;
        }
    }
    true
}

fn copy_latest(action: ShotAction) -> Result<Told, CouldNot> {
    crate::capture::actions::perform_on_latest(action)
        .map(|_| Told::done())
        .map_err(|error| could_not(action.attempt()).caused_by(&error))
}

fn trace_command(stage: &'static str, cmd: &daemon::Command) {
    match cmd {
        daemon::Command::Screenshot => {
            qol_runtime::probe!("SHOT_CMD", "stage={stage} action=screenshot")
        }
        daemon::Command::Preview => qol_runtime::probe!("SHOT_CMD", "stage={stage} action=preview"),
        daemon::Command::Reload => qol_runtime::probe!("SHOT_CMD", "stage={stage} action=reload"),
        daemon::Command::Theme => qol_runtime::probe!("SHOT_CMD", "stage={stage} action=theme"),
        daemon::Command::Copy(action, _) => qol_runtime::probe!(
            "SHOT_CMD",
            "stage={stage} action=copy label={}",
            action.label()
        ),
        daemon::Command::Cli(action) => {
            qol_runtime::probe!("SHOT_CMD", "stage={stage} action={action}")
        }
        daemon::Command::Kill => qol_runtime::probe!("SHOT_CMD", "stage={stage} action=kill"),
    }
}

async fn reload_config(cx: &AsyncApp, state: &State) {
    let default_copy_action = cx
        .background_spawn(async { crate::config::load().shortcuts.copy_command })
        .await;
    let windows = state.windows.clone();
    let updated = cx
        .update(move |cx| {
            crate::ui::preview::apply_default_copy_action(&windows, default_copy_action, cx)
        })
        .unwrap_or(0);
    qol_runtime::probe!(
        "SHOT_CONFIG_RELOAD",
        "copy_action={default_copy_action:?} previews_updated={updated}"
    );
}

fn is_screenshot_command(cmd: &daemon::Command) -> bool {
    match cmd {
        daemon::Command::Screenshot => true,
        daemon::Command::Cli(action) => action == SCREENSHOT_MONITOR_ACTION,
        daemon::Command::Preview
        | daemon::Command::Reload
        | daemon::Command::Theme
        | daemon::Command::Copy(..)
        | daemon::Command::Kill => false,
    }
}

fn drain_stale_screenshot_commands(
    rx: &mut UnboundedReceiver<daemon::Command>,
    pending: &mut VecDeque<daemon::Command>,
) -> usize {
    let mut dropped = 0;
    while let Ok(cmd) = rx.try_recv() {
        if is_screenshot_command(&cmd) {
            dropped += 1;
            continue;
        }
        pending.push_back(cmd);
    }
    dropped
}

async fn capture_and_preview(cx: &AsyncApp, state: &State, area: CaptureArea) {
    let action = area.screenshot_action();
    qol_runtime::probe!("SHOT_RECV", "action={action}");
    let Some(_flow) = begin_shot_flow(state, action) else {
        return;
    };
    park_preview_before_capture(cx, state, action).await;
    let _ = cx.update(|cx| crate::ui::preview::pre_create(&state.windows, &state.tracker, cx));
    let frozen_frame = cx
        .background_spawn(async { crate::capture::screenshot::freeze_frame() })
        .await;
    let incident_flow = crate::capture::flow::start(
        crate::capture::space::CaptureKind::Screenshot,
        area == CaptureArea::Selection,
    );
    let Some(selected) = resolve_screenshot_area(cx, state, area, frozen_frame.clone()).await
    else {
        incident_flow.cancel();
        return;
    };
    crate::capture::flow::area_chosen(incident_flow);
    capture_area_and_preview(cx, state, selected, frozen_frame, incident_flow).await;
}

async fn resolve_screenshot_area(
    cx: &AsyncApp,
    state: &State,
    area: CaptureArea,
    frozen_frame: Option<crate::capture::frozen_frame::FrozenFrame>,
) -> Option<crate::Rect> {
    match area {
        CaptureArea::Selection => {
            select_region(
                cx,
                state,
                crate::capture::space::CaptureKind::Screenshot,
                frozen_frame,
            )
            .await
        }
        CaptureArea::ActiveMonitor => {
            let rect = active_monitor_rect(state);
            if rect.is_none() {
                show_failure(
                    cx,
                    &state.capture_status,
                    "screenshot",
                    &could_not("take the screenshot").because(NO_MONITOR),
                );
            }
            rect
        }
    }
}

async fn capture_area_and_preview(
    cx: &AsyncApp,
    state: &State,
    selected: crate::Rect,
    frozen_frame: Option<crate::capture::frozen_frame::FrozenFrame>,
    incident_flow: qol_log::incident::Flow,
) {
    let captured = cx
        .background_spawn(async move {
            crate::capture::screenshot::capture_selected_for_preview(
                selected,
                frozen_frame.as_ref(),
                crate::config::load().capture.open_folder_after_save,
            )
        })
        .await;
    let capture = match captured {
        Ok(capture) => capture,
        Err(error) => {
            incident_flow.cancel();
            show_failure(
                cx,
                &state.capture_status,
                "screenshot",
                &could_not("take the screenshot").caused_by(&error),
            );
            return;
        }
    };
    let file_ready = capture.file_ready.clone();
    let file_start = capture.file_start.clone();
    let completion = capture.completion.clone();
    let presented = present(cx, state, capture);
    if presented {
        crate::capture::flow::preview_presented(incident_flow);
    } else {
        file_start.start();
    }
    let status = state.capture_status.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        complete_screenshot(file_ready, completion, presented, status, incident_flow, cx).await;
    })
    .detach();
}

async fn complete_screenshot(
    file_ready: crate::capture::screenshot::CaptureFileReady,
    completion: Option<crate::capture::completion::PreviewCompletion>,
    presented: bool,
    status: crate::ui::capture_status::CaptureStatusUi,
    incident_flow: qol_log::incident::Flow,
    cx: &mut AsyncApp,
) {
    let result = cx.background_spawn(async move { file_ready.wait() }).await;
    if let Err(error) = result {
        incident_flow.cancel();
        show_failure(
            cx,
            &status,
            "screenshot",
            &could_not("save the screenshot").caused_by(&error),
        );
        return;
    }
    crate::capture::flow::file_saved();
    if let Some(completion) = completion {
        announce_saved_feedback(&completion);
        if !presented {
            completion.finish(crate::capture::completion::PreviewExit::Unavailable);
        }
    }
    qol_runtime::probe!(
        "SHOT_SCREENSHOT_READY",
        "result=saved preview_dispatched={presented}"
    );
}

fn announce_saved_feedback(completion: &crate::capture::completion::PreviewCompletion) {
    completion.announce_saved();
}

fn show_failure(
    cx: &AsyncApp,
    status: &crate::ui::capture_status::CaptureStatusUi,
    context: &'static str,
    failure: &CouldNot,
) {
    show_capture_status(
        cx,
        status,
        crate::ui::capture_status::CaptureStatus::timed(
            context,
            "failed",
            failure.title(),
            failure.detail(),
            CAPTURE_STATUS_TIMEOUT,
        )
        .tone(qol_gpui::toast::ToastTone::Danger),
    );
}

fn show_capture_status(
    cx: &AsyncApp,
    ui: &crate::ui::capture_status::CaptureStatusUi,
    status: crate::ui::capture_status::CaptureStatus,
) -> bool {
    cx.update(|cx| ui.show(status, cx)).unwrap_or(false)
}

async fn resolve_recording_area(
    cx: &AsyncApp,
    state: &State,
    area: CaptureArea,
) -> Option<crate::Rect> {
    match area {
        CaptureArea::Selection => {
            select_region(
                cx,
                state,
                crate::capture::space::CaptureKind::Recording,
                None,
            )
            .await
        }
        CaptureArea::ActiveMonitor => {
            let rect = active_monitor_rect(state);
            if rect.is_none() {
                show_failure(
                    cx,
                    &state.capture_status,
                    "recording",
                    &could_not("start the recording").because(NO_MONITOR),
                );
            }
            rect
        }
    }
}

fn active_monitor_rect(state: &State) -> Option<crate::Rect> {
    let monitor = state.tracker.snapshot_monitor();
    let Some(monitor) = monitor else {
        qol_runtime::probe!("SHOT_SELECT_RESULT", "source=active-monitor rect=none");
        return None;
    };
    match crate::capture::monitor::rect_for(monitor.bounds()) {
        Ok(rect) => {
            trace_selected("active-monitor", Some(rect));
            Some(rect)
        }
        Err(error) => {
            log::warn!("active monitor unusable: {error:#}");
            trace_selected("active-monitor", None);
            None
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RecordingStartPreparation {
    Ready,
    Cancelled,
    Blocked,
}

async fn prepare_recording_start(
    cx: &AsyncApp,
    controller: &recording_action::RecordingActionController,
    ui: &crate::ui::capture_status::CaptureStatusUi,
) -> RecordingStartPreparation {
    let Some(hidden) = controller.countdown(run_recording_countdown(cx, ui)).await else {
        qol_runtime::probe!("SHOT_RECORD_COUNTDOWN", "phase=cancelled");
        return RecordingStartPreparation::Cancelled;
    };
    if hidden {
        return RecordingStartPreparation::Ready;
    }
    RecordingStartPreparation::Blocked
}

async fn run_recording_countdown(
    cx: &AsyncApp,
    ui: &crate::ui::capture_status::CaptureStatusUi,
) -> bool {
    let mut shown = false;
    for seconds in [3, 2, 1] {
        if show_recording_countdown_step(cx, ui, seconds) {
            shown = true;
            cx.background_executor()
                .timer(RECORDING_COUNTDOWN_STEP)
                .await;
            continue;
        }
        return !shown || hide_recording_countdown(cx, ui).await;
    }
    hide_recording_countdown(cx, ui).await
}

fn show_recording_countdown_step(
    cx: &AsyncApp,
    ui: &crate::ui::capture_status::CaptureStatusUi,
    seconds: u8,
) -> bool {
    let shown = show_capture_status(
        cx,
        ui,
        crate::ui::capture_status::CaptureStatus::persistent(
            "recording",
            "countdown",
            format!("Recording starts in {seconds}"),
            "Get ready",
        )
        .tone(qol_gpui::toast::ToastTone::Info),
    );
    qol_runtime::probe!(
        "SHOT_RECORD_COUNTDOWN",
        "phase={} seconds={seconds}",
        if shown { "shown" } else { "unavailable" }
    );
    shown
}

async fn hide_recording_countdown(
    cx: &AsyncApp,
    ui: &crate::ui::capture_status::CaptureStatusUi,
) -> bool {
    let _ = cx.update(|cx| ui.hide(cx));
    let mut barrier_cx = cx.clone();
    let barrier = ui.wait_until_hidden(&mut barrier_cx).await;
    qol_runtime::probe!(
        "SHOT_RECORD_COUNTDOWN",
        "phase=hidden result={} visible={} samples={} ms={}",
        if barrier.cleared { "clear" } else { "timeout" },
        barrier.visible,
        barrier.clear_samples,
        barrier.elapsed.as_millis()
    );
    barrier.cleared
}

async fn preview_latest(cx: &AsyncApp, state: &State) {
    let Some(_flow) = begin_shot_flow(state, "preview") else {
        return;
    };
    if preview_showing(cx, state) {
        qol_runtime::probe!("SHOT_SKIP", "action=preview reason=preview-showing");
        return;
    }
    match cx
        .background_spawn(async { crate::capture::output::latest_screenshot() })
        .await
    {
        Ok(path) => {
            present(
                cx,
                state,
                PreviewCapture {
                    path,
                    area: None,
                    pixels: None,
                    file_ready: crate::capture::screenshot::CaptureFileReady::ready(),
                    file_start: crate::capture::screenshot::CaptureFileStart::ready(),
                    started_at: std::time::Instant::now(),
                    completion: None,
                },
            );
        }
        Err(error) => send_failure(&could_not("show the screenshot").caused_by(&error)),
    }
}

fn begin_shot_flow(state: &State, action: &str) -> Option<ShotFlowGuard> {
    let Some(flow) = state.flow.try_begin() else {
        qol_runtime::probe!("SHOT_SKIP", "action={action} reason=busy");
        return None;
    };
    Some(flow)
}

fn preview_showing(cx: &AsyncApp, state: &State) -> bool {
    let windows = state.windows.clone();
    cx.update(|cx| crate::ui::preview::any_showing(&windows, cx))
        .unwrap_or(false)
}

fn park_preview(cx: &AsyncApp, state: &State, action: &str) -> bool {
    let visible_windows =
        qol_gpui::popup_window::visible_windows_by_title_prefix(crate::ui::preview::PREVIEW_TITLE);
    let windows = state.windows.clone();
    cx.update(|cx| {
        let showing = crate::ui::preview::any_showing(&windows, cx);
        if showing || visible_windows != 0 {
            qol_runtime::probe!(
                "SHOT_PREVIEW_CLOSE",
                "action={action} state={} visible={visible_windows}",
                if showing { "showing" } else { "stale" }
            );
        }
        crate::ui::preview::park_idle(&windows, cx);
        showing || visible_windows != 0
    })
    .unwrap_or(false)
}

async fn park_preview_before_capture(cx: &AsyncApp, state: &State, action: &str) {
    if !park_preview(cx, state, action) {
        return;
    }
    let mut barrier_cx = cx.clone();
    let barrier = qol_gpui::popup_window::wait_for_hidden_windows(
        &mut barrier_cx,
        crate::ui::preview::PREVIEW_TITLE,
    )
    .await;
    qol_runtime::probe!(
        "SHOT_PREVIEW_BARRIER",
        "action={action} result={} visible={} samples={} ms={}",
        if barrier.cleared { "clear" } else { "timeout" },
        barrier.visible,
        barrier.clear_samples,
        barrier.elapsed.as_millis()
    );
}

fn spawn_active_monitor_cache(cx: &mut App) {
    qol_gpui::event_router::spawn_runtime_event_router(
        cx,
        vec![qol_gpui::protocol::RuntimeEventKind::ActiveMonitorChanged],
        |_cx, event| {
            qol_gpui::monitor::record_active_monitor(event);
        },
    );
}

fn spawn_ui_heartbeat(cx: &mut App) {
    let flow = crate::capture::flow::start_ui_heartbeat();
    let mut unpresented = crate::capture::flow::UnpresentedFrames::new();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while cx.update(|_| ()).is_ok() {
            crate::capture::flow::beat(flow);
            unpresented.check();
            cx.background_executor()
                .timer(crate::capture::flow::BEAT_INTERVAL)
                .await;
        }
        flow.cancel();
    })
    .detach();
}

fn spawn_prewarm_retry(windows: PreviewWindows, tracker: MonitorTracker, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let started = std::time::Instant::now();
        loop {
            cx.background_executor().timer(PREWARM_RETRY_INTERVAL).await;
            if started.elapsed() > PREWARM_RETRY_LIMIT {
                qol_runtime::probe!("SHOT_PREWARM", "state=retry-abandoned");
                break;
            }
            let _ = cx.update(|cx| crate::ui::preview::pre_create(&windows, &tracker, cx));
            if !windows.borrow().is_empty() {
                qol_runtime::probe!("SHOT_PREWARM", "state=retry-done");
                break;
            }
        }
    })
    .detach();
}

fn present(cx: &AsyncApp, state: &State, capture: PreviewCapture) -> bool {
    let windows = state.windows.clone();
    let tracker = state.tracker.clone();
    cx.update(|cx| {
        if let Err(error) = crate::ui::preview::show_capture(&windows, &tracker, capture, cx) {
            send_failure(&could_not("show the screenshot").caused_by(&error));
            return false;
        }
        true
    })
    .unwrap_or(false)
}

async fn select_region(
    cx: &AsyncApp,
    state: &State,
    kind: crate::capture::space::CaptureKind,
    frozen_frame: Option<crate::capture::frozen_frame::FrozenFrame>,
) -> Option<crate::Rect> {
    let status = state.capture_status.clone();
    let _ = cx.update(|cx| status.prepare_selector(cx));
    let tracker = state.tracker.clone();
    let in_app_frame = frozen_frame.clone();
    qol_runtime::probe!("SHOT_SELECT_REQUEST", "source=daemon-app");
    if let Some(rx) = cx
        .update(move |cx| {
            crate::ui::region_selector::select_region_in_app(
                cx,
                kind,
                tracker.snapshot_cursor(),
                tracker.all_monitors(),
                in_app_frame,
            )
        })
        .ok()?
    {
        let selected = cx
            .background_spawn(async move { rx.recv().ok().flatten() })
            .await;
        trace_selected("daemon-app", selected);
        return selected;
    }

    let selected = cx
        .background_spawn(async move {
            crate::ui::region_selector::select_region(kind, frozen_frame)
                .ok()
                .flatten()
        })
        .await;
    trace_selected("daemon-fallback", selected);
    selected
}

fn trace_selected(source: &'static str, selected: Option<crate::Rect>) {
    match selected {
        Some(rect) => qol_runtime::probe!(
            "SHOT_SELECT_RESULT",
            "source={source} rect={}",
            rect_label(rect)
        ),
        None => qol_runtime::probe!("SHOT_SELECT_RESULT", "source={source} rect=none"),
    }
}

async fn run_cli(cx: &AsyncApp, state: &State, action: String) {
    if action == CaptureArea::Selection.record_action() {
        dispatch_recording(cx, state, CaptureArea::Selection);
        return;
    }

    if action == CaptureArea::ActiveMonitor.record_action() {
        dispatch_recording(cx, state, CaptureArea::ActiveMonitor);
        return;
    }

    if action == CaptureArea::ActiveMonitor.screenshot_action() {
        capture_and_preview(cx, state, CaptureArea::ActiveMonitor).await;
        return;
    }

    if action == "settings" {
        match crate::ui::settings_panel::open_from_async(state.tracker.clone(), cx).await {
            Ok(()) => {
                qol_runtime::probe!("SHOT_SETTINGS_PANEL", "result=shown");
                return;
            }
            Err(error) => {
                qol_runtime::probe!("SHOT_SETTINGS_PANEL", "result=fallback error={error:#}");
                log::warn!("the settings panel could not open here: {error:#}");
                if let Err(error) =
                    qol_apps::desktop_integration::open_plugin_settings_via_tray(crate::PLUGIN_ID)
                {
                    send_failure(&could_not("open the settings").logged(error));
                }
                return;
            }
        }
    }

    let _ = cx
        .background_spawn(async move {
            let _ = crate::cli::exit_code(std::iter::once(action));
        })
        .await;
}

fn dispatch_recording(cx: &AsyncApp, state: &State, area: CaptureArea) {
    if state.recording_action.cancel_countdown() {
        qol_runtime::probe!(
            "SHOT_RECORD_TOGGLE",
            "source=daemon result=countdown-cancel-request"
        );
        return;
    }
    let Some(action) = state.recording_action.try_begin() else {
        qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=busy");
        return;
    };
    let state = state.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        toggle_recording(cx, &state, area).await;
        drop(action);
    })
    .detach();
}

async fn toggle_recording(cx: &AsyncApp, state: &State, area: CaptureArea) {
    qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon");
    let config = crate::config::load();
    let stop_config = config.clone();
    match cx
        .background_spawn(async move {
            crate::capture::recording::begin_stop_active_recording(&stop_config)
        })
        .await
    {
        Ok(crate::capture::recording::StopOutcome::Stopped(job)) => {
            qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=stopped");
            show_capture_status(
                cx,
                &state.capture_status,
                crate::ui::capture_status::CaptureStatus::persistent(
                    "recording",
                    "saving",
                    "Recording stopped",
                    "Saving recording",
                )
                .tone(qol_gpui::toast::ToastTone::Info),
            );
            let output_file = cx.background_spawn(async move { job.run() }).await;
            let _ = cx.update(|cx| state.capture_status.hide(cx));
            let saved_status = match output_file.as_deref() {
                Some(path) => crate::ui::capture_status::CaptureStatus::timed(
                    "recording",
                    "saved",
                    "Recording saved",
                    crate::capture::completion::file_label(path),
                    CAPTURE_STATUS_TIMEOUT,
                )
                .tone(qol_gpui::toast::ToastTone::Success)
                .saved_file(path.to_path_buf()),
                None => crate::ui::capture_status::CaptureStatus::timed(
                    "recording",
                    "delayed",
                    "Save delayed",
                    "The recorder is still finalizing the file",
                    CAPTURE_STATUS_TIMEOUT,
                )
                .tone(qol_gpui::toast::ToastTone::Warning),
            };
            show_capture_status(cx, &state.capture_status, saved_status);
            return;
        }
        Ok(crate::capture::recording::StopOutcome::Idle) => {
            qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon state=idle")
        }
        Err(error) => {
            send_failure(&could_not("stop the recording").caused_by(&error));
            qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=stop-error");
            return;
        }
    }

    let action = area.record_action();
    let Some(_flow) = begin_shot_flow(state, action) else {
        return;
    };
    park_preview_before_capture(cx, state, action).await;
    let incident_flow = crate::capture::flow::start(
        crate::capture::space::CaptureKind::Recording,
        area == CaptureArea::Selection,
    );
    let Some(selected) = resolve_recording_area(cx, state, area).await else {
        incident_flow.cancel();
        qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=select-cancel");
        return;
    };
    crate::capture::flow::area_chosen(incident_flow);
    match prepare_recording_start(cx, &state.recording_action, &state.capture_status).await {
        RecordingStartPreparation::Ready => {}
        RecordingStartPreparation::Cancelled => {
            qol_runtime::probe!(
                "SHOT_RECORD_TOGGLE",
                "source=daemon result=countdown-cancelled"
            );
            show_capture_status(
                cx,
                &state.capture_status,
                crate::ui::capture_status::CaptureStatus::timed(
                    "recording",
                    "cancelled",
                    "Recording cancelled",
                    "No video was captured",
                    CAPTURE_STATUS_TIMEOUT,
                )
                .tone(qol_gpui::toast::ToastTone::Info),
            );
            return;
        }
        RecordingStartPreparation::Blocked => {
            qol_runtime::probe!(
                "SHOT_RECORD_TOGGLE",
                "source=daemon result=countdown-visible"
            );
            show_failure(
                cx,
                &state.capture_status,
                "recording",
                &could_not("start the recording"),
            );
            return;
        }
    }
    let result = cx
        .background_spawn(async move {
            crate::capture::recording::start_recording_after_countdown(selected, &config)
        })
        .await;
    if result.is_err() {
        qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=start-error");
        return;
    }
    qol_runtime::probe!("SHOT_RECORD_TOGGLE", "source=daemon result=started");
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use futures::channel::mpsc;

    use super::{daemon, drain_stale_screenshot_commands, should_run_daemon_with_env, CaptureArea};

    fn drained(queued: Vec<daemon::Command>) -> (usize, Vec<String>) {
        let (tx, mut rx) = mpsc::unbounded();
        for cmd in queued {
            tx.unbounded_send(cmd).expect("queue");
        }
        let mut pending = VecDeque::new();
        let dropped = drain_stale_screenshot_commands(&mut rx, &mut pending);
        let kept = pending
            .into_iter()
            .map(|cmd| match cmd {
                daemon::Command::Screenshot => "screenshot".to_string(),
                daemon::Command::Preview => "preview".to_string(),
                daemon::Command::Reload => "reload".to_string(),
                daemon::Command::Theme => "theme".to_string(),
                daemon::Command::Kill => "kill".to_string(),
                daemon::Command::Copy(action, _) => format!("copy:{}", action.label()),
                daemon::Command::Cli(action) => format!("cli:{action}"),
            })
            .collect();
        (dropped, kept)
    }

    fn cli(action: &str) -> daemon::Command {
        daemon::Command::Cli(action.to_string())
    }

    #[test]
    fn stale_screenshot_drain_drops_every_screenshot_start_and_keeps_the_rest() {
        let cases: [(&str, Vec<daemon::Command>, usize, Vec<&str>); 6] = [
            (
                "record toggle survives",
                vec![
                    daemon::Command::Screenshot,
                    cli("record"),
                    daemon::Command::Preview,
                ],
                1,
                vec!["cli:record", "preview"],
            ),
            (
                "monitor screenshot is stale like a region screenshot",
                vec![cli("screenshot-monitor"), daemon::Command::Screenshot],
                2,
                vec![],
            ),
            (
                "monitor recording survives",
                vec![cli("screenshot-monitor"), cli("record-monitor")],
                1,
                vec!["cli:record-monitor"],
            ),
            (
                "unrelated cli actions survive in order",
                vec![cli("copy"), cli("screenshot-monitor"), cli("settings")],
                1,
                vec!["cli:copy", "cli:settings"],
            ),
            (
                "similar names are not screenshots",
                vec![cli("screenshot-monitors"), cli("monitor-screenshot")],
                0,
                vec!["cli:screenshot-monitors", "cli:monitor-screenshot"],
            ),
            ("empty queue", vec![], 0, vec![]),
        ];
        for (name, queued, expected_dropped, expected_kept) in cases {
            let (dropped, kept) = drained(queued);
            assert_eq!(dropped, expected_dropped, "dropped: {name}");
            assert_eq!(kept, expected_kept, "kept: {name}");
        }
    }

    #[test]
    fn no_args_run_daemon_only_for_host_daemon_spawn() {
        assert!(should_run_daemon_with_env(true, true));
        assert!(!should_run_daemon_with_env(true, false));
        assert!(!should_run_daemon_with_env(false, true));
    }

    #[test]
    fn capture_areas_name_their_daemon_actions() {
        let cases = [
            (CaptureArea::Selection, "screenshot", "record"),
            (
                CaptureArea::ActiveMonitor,
                "screenshot-monitor",
                "record-monitor",
            ),
        ];
        for (area, screenshot, record) in cases {
            assert_eq!(area.screenshot_action(), screenshot, "{area:?}");
            assert_eq!(area.record_action(), record, "{area:?}");
        }
    }
}
