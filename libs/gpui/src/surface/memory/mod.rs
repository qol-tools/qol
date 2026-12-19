use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use gpui::{point, px, size, App, AppContext, AsyncApp, Bounds, Pixels, Size};
use qol_conventions::window_keys::{ScreenStrategy, WindowKey};
use qol_sync::Mutex;
use qol_window_state::{
    Monitor, Reopen, WindowMode, WindowState, WindowStateStore, SCHEMA_VERSION,
};
use qol_windowing::{DisplayEnumerator, MonitorBounds, WindowRect};

use crate::monitor::{ActiveMonitor, MonitorTracker};
use crate::placement::MonitorPlacement;

mod platform;

const SAVE_DEBOUNCE: Duration = Duration::from_millis(200);
const MODE_SETTLE: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMemory {
    key: WindowKey,
    reopen: Option<Reopen>,
}

impl WindowMemory {
    pub fn reopened_by_action(
        key: WindowKey,
        plugin: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            key,
            reopen: Some(Reopen::PluginAction {
                plugin: plugin.into(),
                action: action.into(),
            }),
        }
    }

    pub fn reopened_by_settings(key: WindowKey) -> Self {
        Self {
            key,
            reopen: Some(Reopen::Settings { page: None }),
        }
    }

    pub fn size_and_place(key: WindowKey) -> Self {
        Self { key, reopen: None }
    }

    pub fn user_size(
        &self,
        placement: MonitorPlacement,
        min: Size<Pixels>,
        work_area: Option<Bounds<Pixels>>,
    ) -> Option<Size<Pixels>> {
        let store = WindowStateStore::shared()?;
        fitted_user_size(
            latest(&store, self.key.as_str()),
            &placement.memory_label(),
            min,
            work_area,
        )
    }

    pub fn record_user_size(
        &self,
        placement: MonitorPlacement,
        bounds: Bounds<Pixels>,
        scale: f32,
        cx: &mut App,
    ) {
        let Some(remembered) = Remembered::new(self.clone(), placement, cx) else {
            return;
        };
        remembered.mark_user_sized();
        if remembered.capture(bounds, scale, false, cx) {
            let key = self.key.as_str().to_owned();
            cx.background_spawn(async move { flush_key(&key) }).detach();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RestoreSize {
    Content(Size<Pixels>),
    AtLeast(Size<Pixels>),
}

pub(crate) struct RestoredPlacement {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) monitor: ActiveMonitor,
    pub(crate) mode: WindowMode,
}

pub(crate) struct Remembered {
    store: WindowStateStore,
    screen: ScreenStrategy,
    key: String,
    reopen: RefCell<Option<Reopen>>,
    default_placement: String,
    last: RefCell<Option<WindowState>>,
    save_generation: Cell<u64>,
    user_sized: Cell<bool>,
    view: RefCell<Option<serde_json::Value>>,
    mode_requested_at: Cell<Option<Instant>>,
    burst_monitors: RefCell<Option<Vec<Monitor>>>,
    held: Cell<bool>,
}

impl Remembered {
    pub(crate) fn new(
        memory: WindowMemory,
        placement: MonitorPlacement,
        cx: &mut App,
    ) -> Option<Rc<Self>> {
        let key = memory.key.as_str();
        if !qol_window_state::is_valid_key(key) {
            log::warn!("[window-state] ignoring invalid window key {key:?}");
            return None;
        }
        let store = WindowStateStore::shared()?;
        install_flush_hooks(cx);
        let default_placement = placement.memory_label();
        let loaded = latest(&store, key);
        let view = loaded.as_ref().and_then(|state| state.view.clone());
        let last = loaded.filter(|state| state.default_placement == default_placement);
        let user_sized = last.as_ref().is_some_and(|state| state.user_sized);
        Some(Rc::new(Self {
            store,
            screen: memory.key.screen(),
            key: key.to_owned(),
            reopen: RefCell::new(memory.reopen),
            default_placement,
            last: RefCell::new(last),
            save_generation: Cell::new(0),
            user_sized: Cell::new(user_sized),
            view: RefCell::new(view),
            mode_requested_at: Cell::new(None),
            burst_monitors: RefCell::new(None),
            held: Cell::new(false),
        }))
    }

    pub(crate) fn restore(
        &self,
        size: RestoreSize,
        active: Option<&ActiveMonitor>,
        explicit_monitor: bool,
        cx: &App,
    ) -> Option<RestoredPlacement> {
        let prefer_saved = !explicit_monitor && self.screen == ScreenStrategy::Workspace;
        let mut saved = self.last.borrow().clone()?;
        if let RestoreSize::Content(content) = size {
            saved.bounds_on_monitor.width = content.width.to_f64();
            saved.bounds_on_monitor.height = content.height.to_f64();
        }
        let (monitor, window) = pick_monitor(&saved, active, prefer_saved, current_monitors(cx))?;
        let window = match size {
            RestoreSize::Content(_) => with_size_of(window, saved.bounds_on_monitor),
            RestoreSize::AtLeast(min) => {
                at_least(window, min, monitor_bounds(monitor.logical_windowed_area()))
            }
        };
        let window = if is_wayland(cx) {
            without_position(window, monitor_bounds(monitor.logical_windowed_area()))
        } else {
            window
        };
        Some(RestoredPlacement {
            bounds: to_bounds(window),
            monitor,
            mode: saved.mode,
        })
    }

    pub(crate) fn user_sized(&self) -> bool {
        self.user_sized.get()
    }

    pub(crate) fn mark_user_sized(&self) {
        self.user_sized.set(true);
    }

    pub(crate) fn monitor(&self, cx: &App) -> Option<ActiveMonitor> {
        let saved = self.last.borrow().clone()?;
        resolved(&saved, cx).map(|(monitor, _)| monitor)
    }

    pub(crate) fn record_bounds(
        self: &Rc<Self>,
        bounds: Bounds<Pixels>,
        mode: WindowMode,
        scale: f32,
        cx: &mut App,
    ) {
        if self.held.get() || self.mode_is_settling(mode) {
            return;
        }
        let open = self.open();
        {
            let mut burst = self.burst_monitors.borrow_mut();
            let monitors = burst.get_or_insert_with(|| monitor_list(cx));
            self.capture_on(bounds, mode, scale, open, monitors);
        }
        self.schedule_save(cx);
    }

    pub(crate) fn note_mode_request(&self) {
        self.mode_requested_at.set(Some(Instant::now()));
    }

    fn mode_is_settling(&self, observed: WindowMode) -> bool {
        observed == WindowMode::Windowed
            && self.mode() != WindowMode::Windowed
            && self
                .mode_requested_at
                .get()
                .is_some_and(|at| at.elapsed() < MODE_SETTLE)
    }

    pub(crate) fn view(&self) -> Option<serde_json::Value> {
        self.view.borrow().clone()
    }

    pub(crate) fn record_view(self: &Rc<Self>, view: serde_json::Value, cx: &mut App) {
        if self.view.borrow().as_ref() == Some(&view) {
            return;
        }
        *self.view.borrow_mut() = Some(view.clone());
        let Some(mut state) = self.last.borrow().clone() else {
            return;
        };
        state.view = Some(view);
        self.queue(state);
        self.schedule_save(cx);
    }

    fn schedule_save(self: &Rc<Self>, cx: &mut App) {
        let generation = self.save_generation.get().wrapping_add(1);
        self.save_generation.set(generation);
        let this = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            if this.save_generation.get() != generation {
                return;
            }
            this.burst_monitors.borrow_mut().take();
            let key = this.key.clone();
            cx.background_spawn(async move { flush_key(&key) }).await;
        })
        .detach();
    }

    pub(crate) fn hold_bounds(&self, bounds: Bounds<Pixels>, scale: f32, cx: &App) {
        self.hold_on(bounds, scale, &monitor_list(cx));
    }

    fn hold_on(&self, bounds: Bounds<Pixels>, scale: f32, monitors: &[Monitor]) {
        if self.capture_on(bounds, self.mode(), scale, self.open(), monitors) {
            flush_key(&self.key);
        }
        self.held.set(true);
    }

    pub(crate) fn release_bounds(&self) {
        self.held.set(false);
    }

    fn mode(&self) -> WindowMode {
        self.last
            .borrow()
            .as_ref()
            .map_or(WindowMode::Windowed, |state| state.mode)
    }

    fn open(&self) -> bool {
        self.last.borrow().as_ref().is_none_or(|state| state.open)
    }

    pub(crate) fn record_open(&self, bounds: Bounds<Pixels>, scale: f32, cx: &App) {
        if self.capture(bounds, scale, true, cx) {
            flush_key(&self.key);
        }
    }

    pub(crate) fn record_closed(&self) {
        let Some(mut state) = self.last.borrow().clone() else {
            return;
        };
        state.open = false;
        self.queue(state);
        flush_key(&self.key);
    }

    pub(crate) fn record_page(&self, page: String) {
        let reopen = Some(Reopen::Settings { page: Some(page) });
        if *self.reopen.borrow() == reopen {
            return;
        }
        *self.reopen.borrow_mut() = reopen.clone();
        let Some(mut state) = self.last.borrow().clone() else {
            return;
        };
        state.reopen = reopen;
        self.queue(state);
        flush_key(&self.key);
    }

    fn capture(&self, bounds: Bounds<Pixels>, scale: f32, open: bool, cx: &App) -> bool {
        self.capture_on(bounds, self.mode(), scale, open, &monitor_list(cx))
    }

    fn capture_on(
        &self,
        bounds: Bounds<Pixels>,
        mode: WindowMode,
        scale: f32,
        open: bool,
        monitors: &[Monitor],
    ) -> bool {
        let Some((monitor, located)) =
            qol_window_state::locate(rect_of_bounds(bounds), scale, monitors)
        else {
            return false;
        };
        let normal = self
            .last
            .borrow()
            .as_ref()
            .map(|state| state.bounds_on_monitor);
        let bounds_on_monitor = match (mode, normal) {
            (WindowMode::Windowed, _) | (_, None) => located,
            (_, Some(normal)) => normal,
        };
        self.queue(WindowState {
            version: SCHEMA_VERSION,
            key: self.key.clone(),
            monitor,
            bounds_on_monitor,
            scale,
            open,
            owner_pid: std::process::id(),
            default_placement: self.default_placement.clone(),
            reopen: self.reopen.borrow().clone(),
            user_sized: self.user_sized.get(),
            mode,
            view: self.view.borrow().clone(),
        });
        true
    }

    fn queue(&self, state: WindowState) {
        *self.last.borrow_mut() = Some(state.clone());
        PENDING
            .lock()
            .insert(self.key.clone(), (self.store.clone(), state));
    }
}

type PendingWrites = HashMap<String, (WindowStateStore, WindowState)>;

static PENDING: LazyLock<Mutex<PendingWrites>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Held across take-and-write so an older pending state can never land after a newer one.
static WRITE_ORDER: Mutex<()> = Mutex::new(());

fn latest(store: &WindowStateStore, key: &str) -> Option<WindowState> {
    let pending = PENDING.lock().get(key).map(|(_, state)| state.clone());
    pending.or_else(|| store.load(key))
}

fn fitted_user_size(
    saved: Option<WindowState>,
    placement: &str,
    min: Size<Pixels>,
    work_area: Option<Bounds<Pixels>>,
) -> Option<Size<Pixels>> {
    let saved = saved.filter(|state| state.user_sized && state.default_placement == placement)?;
    let window = match work_area {
        Some(area) => at_least(saved.bounds_on_monitor, min, monitor_bounds(area)),
        None => grown(saved.bounds_on_monitor, min),
    };
    Some(to_bounds(window).size)
}

fn flush_key(key: &str) {
    let _order = WRITE_ORDER.lock();
    let pending = PENDING.lock().remove(key);
    if let Some((store, state)) = pending {
        write(&store, &state);
    }
}

pub(crate) fn flush_all() {
    let _order = WRITE_ORDER.lock();
    let pending: Vec<_> = PENDING.lock().drain().map(|(_, entry)| entry).collect();
    for (store, state) in pending {
        write(&store, &state);
    }
}

fn write(store: &WindowStateStore, state: &WindowState) {
    if let Err(error) = store.save(state) {
        log::warn!("[window-state] failed to save {}: {error}", state.key);
    }
}

fn install_flush_hooks(cx: &mut App) {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    cx.on_app_quit(|_| async { flush_all() }).detach();
    platform::flush_on_termination(flush_all);
}

fn resolved(saved: &WindowState, cx: &App) -> Option<(ActiveMonitor, WindowRect)> {
    pick_monitor(saved, None, false, current_monitors(cx))
}

fn pick_monitor(
    saved: &WindowState,
    active: Option<&ActiveMonitor>,
    prefer_saved: bool,
    known: Vec<(Monitor, ActiveMonitor)>,
) -> Option<(ActiveMonitor, WindowRect)> {
    let (monitors, natives): (Vec<_>, Vec<_>) = known.into_iter().unzip();
    let connected = qol_window_state::saved_monitor(saved, &monitors).is_some();
    if let Some(active) = active.filter(|_| !(prefer_saved && connected)) {
        return Some((active.clone(), placed_on(saved, active)));
    }
    if !connected && !lands_on_a_monitor(saved, &monitors) {
        return None;
    }
    let (monitor, window) = qol_window_state::resolve(saved, &monitors)?;
    let index = monitors
        .iter()
        .position(|known| std::ptr::eq(known, monitor))?;
    natives
        .into_iter()
        .nth(index)
        .map(|native| (native, window))
}

fn lands_on_a_monitor(saved: &WindowState, monitors: &[Monitor]) -> bool {
    let window = WindowRect {
        x: f64::from(saved.monitor.bounds.x) + saved.bounds_on_monitor.x,
        y: f64::from(saved.monitor.bounds.y) + saved.bounds_on_monitor.y,
        ..saved.bounds_on_monitor
    };
    qol_window_state::locate(window, saved.scale, monitors).is_some()
}

pub(crate) fn decode_view<T: serde::de::DeserializeOwned + Default>(
    view: Option<serde_json::Value>,
) -> T {
    let Some(view) = view else {
        return T::default();
    };
    serde_json::from_value(view).unwrap_or_else(|error| {
        log::warn!("[window-state] discarding saved view state: {error}");
        T::default()
    })
}

fn is_wayland(cx: &App) -> bool {
    cx.compositor_name() == "Wayland"
}

fn without_position(window: WindowRect, area: MonitorBounds) -> WindowRect {
    WindowRect {
        x: f64::from(area.x),
        y: f64::from(area.y),
        ..window
    }
}

fn placed_on(saved: &WindowState, monitor: &ActiveMonitor) -> WindowRect {
    let (bounds, work_area) = logical_areas(monitor);
    qol_window_state::place_on(saved, bounds, work_area)
}

fn with_size_of(window: WindowRect, content: WindowRect) -> WindowRect {
    WindowRect {
        width: content.width,
        height: content.height,
        ..window
    }
}

fn at_least(window: WindowRect, min: Size<Pixels>, work_area: MonitorBounds) -> WindowRect {
    qol_window_state::clamp_into(grown(window, min), work_area)
}

fn grown(window: WindowRect, min: Size<Pixels>) -> WindowRect {
    WindowRect {
        width: window.width.max(min.width.to_f64()),
        height: window.height.max(min.height.to_f64()),
        ..window
    }
}

fn monitor_list(cx: &App) -> Vec<Monitor> {
    current_monitors(cx)
        .into_iter()
        .map(|(monitor, _)| monitor)
        .collect()
}

fn current_monitors(cx: &App) -> Vec<(Monitor, ActiveMonitor)> {
    match qol_windowing::Platform.snapshot() {
        Ok(snapshots) if !snapshots.is_empty() => snapshots
            .into_iter()
            .map(|snapshot| {
                let native = ActiveMonitor::from_bounds(snapshot.bounds);
                let (bounds, work_area) = logical_areas(&native);
                let monitor = Monitor {
                    id: snapshot.handle.id().to_string(),
                    connector: snapshot.handle.connector().to_string(),
                    work_area,
                    bounds,
                    scale: native.scale(),
                    primary: snapshot.primary,
                };
                (monitor, native)
            })
            .collect(),
        _ => MonitorTracker::start(cx)
            .all_monitors_or_snapshot()
            .into_iter()
            .enumerate()
            .map(|(index, monitor)| {
                let id = geometry_id(monitor_bounds(monitor.bounds()));
                let (bounds, work_area) = logical_areas(&monitor);
                let known = Monitor {
                    id: id.clone(),
                    connector: id,
                    work_area,
                    bounds,
                    scale: monitor.scale(),
                    primary: index == 0,
                };
                (known, monitor)
            })
            .collect(),
    }
}

fn geometry_id(bounds: MonitorBounds) -> String {
    format!(
        "geometry-{}-{}-{}x{}",
        bounds.x, bounds.y, bounds.width, bounds.height
    )
}

fn logical_areas(monitor: &ActiveMonitor) -> (MonitorBounds, MonitorBounds) {
    (
        monitor_bounds(monitor.logical_bounds()),
        monitor_bounds(monitor.logical_work_area()),
    )
}

fn rect_of_bounds(bounds: Bounds<Pixels>) -> WindowRect {
    WindowRect {
        x: bounds.origin.x.to_f64(),
        y: bounds.origin.y.to_f64(),
        width: bounds.size.width.to_f64(),
        height: bounds.size.height.to_f64(),
    }
}

fn monitor_bounds(bounds: Bounds<Pixels>) -> MonitorBounds {
    let rect = rect_of_bounds(bounds);
    MonitorBounds {
        x: rect.x as f32,
        y: rect.y as f32,
        width: rect.width as f32,
        height: rect.height as f32,
    }
}

fn to_bounds(rect: WindowRect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(rect.x as f32), px(rect.y as f32)),
        size(px(rect.width as f32), px(rect.height as f32)),
    )
}

#[cfg(test)]
mod tests;
