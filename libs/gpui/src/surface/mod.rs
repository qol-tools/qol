use crate::kit::{enter_window, WindowLook};
use crate::popup_window::read_title;
use crate::text::TextStyled;
use qol_sync::Mutex;
use qol_theme::TextStyle;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use gpui::*;

use crate::monitor::{ActiveMonitor, MonitorTracker};
use crate::placement::{Corner, MonitorPlacement, CORNER_MARGIN};
use crate::resize_frame::ResizeFrame;

mod hold;
mod memory;
mod platform;
mod reveal;

use self::memory::{Remembered, RestoreSize};
use self::platform::{Platform, SurfacePlatform};

pub use self::memory::WindowMemory;
pub use qol_conventions::window_keys::{self, WindowKey};
use qol_window_state::WindowMode;

pub use self::reveal::{
    await_reveal_readiness, schedule_fresh_frame, schedule_fresh_frame_in, FreshFrame,
    RevealOutcome, RevealProof,
};

const REUSED_REVEAL_SAMPLE_INTERVAL: Duration = Duration::from_millis(5);
const REUSED_REVEAL_MAX_ATTEMPTS: usize = 100;
const USER_SIZE_TOLERANCE: f64 = 1.0;
const REQUESTED_SIZE_SETTLE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    Toast,
    Panel,
    OverlayPanel,
    MonitorFrame,
}

impl SurfaceKind {
    fn opens_passively(self, reveal_gate: bool) -> bool {
        match self {
            Self::Toast => reveal_gate,
            Self::MonitorFrame => true,
            Self::Panel | Self::OverlayPanel => false,
        }
    }

    fn present_topmost(self, title: &str) -> bool {
        match self {
            Self::Toast => {
                crate::popup_window::present_topmost(title);
                false
            }
            Self::MonitorFrame => crate::popup_window::make_override_redirect(title),
            Self::Panel | Self::OverlayPanel => false,
        }
    }

    fn show_passive(self, title: &str) -> bool {
        match self {
            Self::Toast => crate::popup_window::show_toast_window_by_title(title),
            Self::MonitorFrame => crate::popup_window::show_window_passive_by_title(title),
            Self::Panel | Self::OverlayPanel => false,
        }
    }
}

pub struct DragGestureState {
    press: Option<Point<Pixels>>,
    moving: bool,
    threshold: f64,
}

impl DragGestureState {
    pub fn new(threshold_px: f32) -> Self {
        Self {
            press: None,
            moving: false,
            threshold: f64::from(threshold_px),
        }
    }

    pub fn on_down(&mut self, position: Point<Pixels>) {
        self.press = Some(position);
        self.moving = false;
    }

    pub fn on_move(&mut self, position: Point<Pixels>, dragging: bool) -> bool {
        let Some(start) = self.press else {
            return false;
        };
        if !dragging || self.moving {
            return false;
        }
        if moved_past(start, position, self.threshold) {
            self.moving = true;
            true
        } else {
            false
        }
    }

    pub fn on_up(&mut self) {
        self.press = None;
    }

    pub fn is_moving(&self) -> bool {
        self.moving
    }

    pub fn threshold(&self) -> f64 {
        self.threshold
    }
}

fn moved_past(start: Point<Pixels>, current: Point<Pixels>, threshold: f64) -> bool {
    let dx = current.x.to_f64() - start.x.to_f64();
    let dy = current.y.to_f64() - start.y.to_f64();
    (dx * dx + dy * dy).sqrt() >= threshold
}

/// Marks non-interactive panel chrome as a native window drag area.
///
/// The surface root cannot safely own this listener because mouse events from
/// interactive children bubble through it. Views should apply this only to
/// their semantic top chrome.
pub trait PanelDragArea: InteractiveElement + Sized {
    fn panel_drag_area(self) -> Self {
        self.on_mouse_down(MouseButton::Left, |_, window, _| {
            crate::platform::start_window_move(window);
        })
    }

    fn panel_drag_after(self, gesture: &Rc<RefCell<DragGestureState>>) -> Self {
        let down = gesture.clone();
        let r#move = gesture.clone();
        let up = gesture.clone();
        self.on_mouse_down(MouseButton::Left, move |event, _, _| {
            down.borrow_mut().on_down(event.position);
        })
        .on_mouse_move(move |event, window, _| {
            if r#move
                .borrow_mut()
                .on_move(event.position, event.dragging())
            {
                crate::platform::start_window_move(window);
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, _| {
            up.borrow_mut().on_up();
        })
    }
}

impl<T: InteractiveElement> PanelDragArea for T {}

pub struct Surface {
    kind: SurfaceKind,
    title: String,
    app_id: Option<String>,
    placement: MonitorPlacement,
    timeout: Option<Duration>,
    size: Size<Pixels>,
    min_size: Option<Size<Pixels>>,
    retain_on_dismiss: bool,
    memory: Option<WindowMemory>,
    live_while: Option<LiveWhile>,
    os_frame: bool,
    icon: Option<Arc<::image::RgbaImage>>,
}

type LiveWhile = Rc<dyn Fn() -> bool>;

pub struct OpenedSurface<V> {
    pub(crate) handle: WindowHandle<SurfaceRoot<V>>,
    pub(crate) dismisser: SurfaceDismisser,
    kind: SurfaceKind,
    placement: MonitorPlacement,
    visible: Rc<Cell<bool>>,
    reveal_pending: Rc<Cell<bool>>,
}

type CloseWindow = Box<dyn Fn(&mut App)>;
type DismissHook = Rc<dyn Fn(&mut App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WindowChrome {
    retained: bool,
    os_frame: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetainedHide {
    Invisible,
    Unmapped,
}

impl WindowChrome {
    fn retained_hide(self) -> RetainedHide {
        if self.os_frame {
            RetainedHide::Unmapped
        } else {
            RetainedHide::Invisible
        }
    }
}

struct DismissState {
    close: RefCell<Option<CloseWindow>>,
    generation: Cell<u64>,
    chrome: WindowChrome,
    title: Arc<Mutex<String>>,
    size: Cell<Size<Pixels>>,
    expected_viewport: Rc<Cell<Size<Pixels>>>,
    viewport: Cell<Size<Pixels>>,
    size_requested_at: Cell<Option<Instant>>,
    resize_frame: Option<ResizeFrame>,
    native_window: RefCell<Option<(AnyWindowHandle, AsyncApp)>>,
    user_sized: Cell<bool>,
    visible: Rc<Cell<bool>>,
    reveal_pending: Rc<Cell<bool>>,
    remembered: Option<Rc<Remembered>>,
    on_dismiss: RefCell<Option<DismissHook>>,
}

impl DismissState {
    fn run_dismiss_hook(&self, cx: &mut App) {
        let hook = self.on_dismiss.borrow().clone();
        if let Some(hook) = hook {
            hook(cx);
        }
    }

    fn hint_programmatic_size(&self, requested: Size<Pixels>, window: &Window) {
        if let Some(frame) = &self.resize_frame {
            frame.end_user_sizing();
            self.note_size_request();
            window.set_window_min_size(native_min_size(frame.min_size(), requested));
        }
    }

    fn note_size_request(&self) {
        self.size_requested_at.set(Some(Instant::now()));
    }

    fn rehint_min_size(self: &Rc<Self>) {
        if self.resize_frame.is_none() {
            return;
        }
        self.note_size_request();
        let Some((handle, mut cx)) = self.native_window.borrow().clone() else {
            return;
        };
        let state = Rc::downgrade(self);
        let executor = cx.foreground_executor().clone();
        executor
            .spawn(async move {
                let Some(state) = state.upgrade() else {
                    return;
                };
                let Some(frame) = &state.resize_frame else {
                    return;
                };
                let min_size = native_min_size(frame.min_size(), state.size.get());
                let _ = handle.update(&mut cx, |_, window, _| window.set_window_min_size(min_size));
            })
            .detach();
    }

    fn restore_size(&self) -> RestoreSize {
        restore_size(
            self.size.get(),
            self.resize_frame.as_ref().map(ResizeFrame::min_size),
            self.user_sized.get(),
        )
    }

    fn observe_bounds(
        &self,
        observed: Size<Pixels>,
        visible: bool,
        maximized: bool,
        live_resizing: bool,
        now: Instant,
    ) {
        let Some(frame) = &self.resize_frame else {
            return;
        };
        let previous = self.viewport.replace(observed);
        if !visible {
            return;
        }
        if !takes_user_size(
            frame.is_user_sizing(),
            live_resizing,
            resized_outside(previous, observed, self.size_requested_at.get(), now),
            maximized,
            self.size.get(),
            observed,
        ) {
            return;
        }
        self.user_sized.set(true);
        self.size.set(observed);
        self.expected_viewport.set(observed);
        if let Some(remembered) = &self.remembered {
            remembered.mark_user_sized();
        }
    }
}

#[derive(Clone)]
pub struct SurfaceDismisser {
    state: Rc<DismissState>,
}

impl SurfaceDismisser {
    fn new(
        chrome: WindowChrome,
        title: String,
        size: Size<Pixels>,
        min_size: Option<Size<Pixels>>,
        visible: Rc<Cell<bool>>,
        reveal_pending: Rc<Cell<bool>>,
        remembered: Option<Rc<Remembered>>,
    ) -> Self {
        let title = Arc::new(Mutex::new(title));
        let frame_title = title.clone();
        let resize_frame =
            min_size.map(|min_size| ResizeFrame::new(move || read_title(&frame_title), min_size));
        let user_sized = remembered
            .as_ref()
            .is_some_and(|remembered| remembered.user_sized());
        Self {
            state: Rc::new(DismissState {
                close: RefCell::new(None),
                generation: Cell::new(0),
                chrome,
                title,
                size: Cell::new(size),
                expected_viewport: Rc::new(Cell::new(size)),
                viewport: Cell::new(size),
                size_requested_at: Cell::new(None),
                resize_frame,
                native_window: RefCell::new(None),
                user_sized: Cell::new(user_sized),
                visible,
                reveal_pending,
                remembered,
                on_dismiss: RefCell::new(None),
            }),
        }
    }

    pub fn on_dismiss(&self, hook: impl Fn(&mut App) + 'static) {
        *self.state.on_dismiss.borrow_mut() = Some(Rc::new(hook));
    }

    pub fn view_state<T: serde::de::DeserializeOwned + Default>(&self) -> T {
        match &self.state.remembered {
            Some(remembered) => memory::decode_view(remembered.view()),
            None => T::default(),
        }
    }

    pub fn record_view_state<T: serde::Serialize>(&self, state: &T, cx: &mut App) {
        let Some(remembered) = &self.state.remembered else {
            return;
        };
        match serde_json::to_value(state) {
            Ok(view) => remembered.record_view(view, cx),
            Err(error) => log::warn!("[window-state] cannot encode view state: {error}"),
        }
    }

    pub fn remember_reopen_page(&self, page: String) {
        if let Some(remembered) = &self.state.remembered {
            remembered.record_page(page);
        }
    }

    pub fn window_size(&self) -> Size<Pixels> {
        self.state.size.get()
    }

    pub fn min_size(&self) -> Option<Size<Pixels>> {
        self.state.resize_frame.as_ref().map(ResizeFrame::min_size)
    }

    pub fn user_sized(&self) -> bool {
        self.state.user_sized.get()
    }

    pub fn set_min_size(&self, min_size: Size<Pixels>) -> bool {
        let Some(frame) = &self.state.resize_frame else {
            return false;
        };
        frame.set_min_size(min_size);
        self.state.rehint_min_size();
        true
    }

    pub fn is_user_sizing(&self) -> bool {
        self.state
            .resize_frame
            .as_ref()
            .is_some_and(ResizeFrame::is_user_sizing)
    }

    pub fn set_fixed_height(&self, fixed: bool) -> bool {
        let Some(frame) = &self.state.resize_frame else {
            return false;
        };
        frame.set_fixed_height(fixed);
        true
    }

    pub fn hold_remembered_bounds(&self, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) {
        if let Some(remembered) = &self.state.remembered {
            remembered.hold_bounds(bounds, window.scale_factor(), cx);
        }
    }

    pub fn release_remembered_bounds(&self, window: &Window, cx: &mut App) {
        let Some(remembered) = &self.state.remembered else {
            return;
        };
        remembered.release_bounds();
        let mode = window_mode(window.is_fullscreen(), window.is_maximized());
        remembered.record_bounds(window.bounds(), mode, window.scale_factor(), cx);
    }

    pub fn resize_window(&self, size: Size<Pixels>, window: &mut Window) -> bool {
        if !self.state.visible.get() && !self.state.reveal_pending.get() {
            return false;
        }
        self.state.hint_programmatic_size(size, window);
        window.resize(size);
        self.state.size.set(size);
        self.state.expected_viewport.set(size);
        true
    }

    pub fn reposition_window(&self, origin: Point<Pixels>) -> bool {
        crate::popup_window::reposition_window_by_title(
            &self.current_title(),
            origin.x.to_f64(),
            origin.y.to_f64(),
        )
    }

    /// The reserved window title; carries a "-N" suffix when the requested title was still live at open.
    pub fn current_title(&self) -> String {
        read_title(&self.state.title)
    }

    pub fn is_visible(&self) -> bool {
        self.state.visible.get()
    }

    pub fn retitle(&self, window: &mut Window, title: String) {
        let mut current = self.state.title.lock();
        release_surface_title(&current);
        let reserved = reserve_surface_title(&title);
        window.set_window_title(&reserved);
        *current = reserved;
    }

    pub fn dismiss(&self, cx: &mut App) {
        cancel_focus_reassert();
        if let Some(remembered) = &self.state.remembered {
            remembered.record_closed();
        }
        self.state
            .generation
            .set(self.state.generation.get().wrapping_add(1));
        if self.state.chrome.retained {
            let state = self.state.clone();
            cx.defer(move |cx| {
                if let Some(close) = state.close.borrow().as_ref() {
                    close(cx);
                }
            });
            return;
        }
        if let Some(close) = self.state.close.borrow_mut().take() {
            cx.defer(move |cx| close(cx));
        }
    }
}

impl Surface {
    pub fn panel(memory: WindowMemory) -> Self {
        Self::with_kind(SurfaceKind::Panel, Some(memory))
    }

    pub fn overlay_panel(memory: WindowMemory) -> Self {
        Self::with_kind(SurfaceKind::OverlayPanel, Some(memory))
    }

    pub fn toast() -> Self {
        Self::with_kind(SurfaceKind::Toast, None)
    }

    pub fn monitor_frame() -> Self {
        Self::with_kind(SurfaceKind::MonitorFrame, None)
    }

    fn with_kind(kind: SurfaceKind, memory: Option<WindowMemory>) -> Self {
        let placement = match kind {
            SurfaceKind::Toast => MonitorPlacement::corner(Corner::BottomRight, CORNER_MARGIN),
            SurfaceKind::Panel | SurfaceKind::OverlayPanel | SurfaceKind::MonitorFrame => {
                MonitorPlacement::center()
            }
        };
        let os_frame = matches!(kind, SurfaceKind::Panel);
        Self {
            kind,
            title: "qol-surface".into(),
            app_id: None,
            placement,
            timeout: None,
            size: size(px(320.0), px(72.0)),
            min_size: None,
            retain_on_dismiss: false,
            memory,
            live_while: None,
            os_frame,
            icon: None,
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = Some(app_id.into());
        self
    }

    pub fn placement(mut self, placement: MonitorPlacement) -> Self {
        self.placement = placement;
        self
    }

    pub(crate) fn remembered_monitor(&self, cx: &mut App) -> Option<ActiveMonitor> {
        Remembered::new(self.memory.clone()?, self.placement, cx)?.monitor(cx)
    }

    /// Keeps the live look while `held` returns true, even after the window lost focus.
    pub fn stays_live_while(mut self, held: impl Fn() -> bool + 'static) -> Self {
        self.live_while = Some(Rc::new(held));
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn size(mut self, size: Size<Pixels>) -> Self {
        self.size = size;
        self
    }

    pub fn title_bar(mut self, shown: bool) -> Self {
        self.os_frame = shown;
        self
    }

    pub fn icon(mut self, side: u32, rgba: &'static [u8]) -> Self {
        self.icon = ::image::RgbaImage::from_raw(side, side, rgba.to_vec()).map(Arc::new);
        self
    }

    pub fn min_size(mut self, min_size: Size<Pixels>) -> Self {
        self.min_size = Some(min_size);
        self
    }

    pub fn retain_on_dismiss(mut self) -> Self {
        self.retain_on_dismiss = true;
        self
    }

    pub fn show<V: Render + 'static>(
        self,
        tracker: &MonitorTracker,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<SurfaceDismisser> {
        self.open(tracker, cx, |dismisser, window, cx| {
            build(dismisser, window, cx)
        })
        .map(|opened| opened.dismisser)
    }

    pub fn show_focused<V: Render + Focusable + 'static>(
        self,
        tracker: &MonitorTracker,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<OpenedSurface<V>> {
        self.open(tracker, cx, |dismisser, window, cx| {
            let view = build(dismisser, window, cx);
            window.focus(&view.focus_handle(cx));
            window.activate_window();
            view
        })
    }

    pub fn show_focused_on<V: Render + Focusable + 'static>(
        self,
        monitor: &ActiveMonitor,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<OpenedSurface<V>> {
        self.open_on(Some(monitor), cx, |dismisser, window, cx| {
            let view = build(dismisser, window, cx);
            window.focus(&view.focus_handle(cx));
            window.activate_window();
            view
        })
    }

    /// Panel and OverlayPanel surfaces center on the primary display when no monitor
    /// state is available; Toast requires cursor state.
    pub(crate) fn open<V: Render + 'static>(
        self,
        tracker: &MonitorTracker,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<OpenedSurface<V>> {
        let monitor = match self.kind {
            SurfaceKind::Toast => Some(
                tracker
                    .snapshot_cursor()
                    .map(|(monitor, _)| monitor)
                    .ok_or_else(|| anyhow!("no monitor state available for surface placement"))?,
            ),
            SurfaceKind::Panel | SurfaceKind::OverlayPanel => tracker.snapshot_monitor(),
            SurfaceKind::MonitorFrame => {
                return Err(anyhow!("a monitor frame opens on the display it names"));
            }
        };
        self.open_placed(monitor.as_ref(), false, cx, build)
    }

    pub(crate) fn open_on<V: Render + 'static>(
        self,
        monitor: Option<&ActiveMonitor>,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<OpenedSurface<V>> {
        self.open_placed(monitor, true, cx, build)
    }

    fn open_placed<V: Render + 'static>(
        self,
        monitor: Option<&ActiveMonitor>,
        explicit_monitor: bool,
        cx: &mut App,
        build: impl FnOnce(SurfaceDismisser, &mut Window, &mut Context<V>) -> V + 'static,
    ) -> Result<OpenedSurface<V>> {
        let min_size = self.resize_min_size();
        let remembered = self
            .memory
            .clone()
            .and_then(|memory| Remembered::new(memory, self.placement, cx));
        let restore_size = restore_size(
            self.size,
            min_size,
            remembered
                .as_ref()
                .is_some_and(|remembered| remembered.user_sized()),
        );
        let restored = remembered
            .as_ref()
            .and_then(|remembered| remembered.restore(restore_size, monitor, explicit_monitor, cx));
        let mode = restored
            .as_ref()
            .map_or(WindowMode::Windowed, |restored| restored.mode);
        let mode = if self.resizable() {
            mode
        } else {
            WindowMode::Windowed
        };
        let restored_monitor = restored.as_ref().map(|restored| restored.monitor.clone());
        let monitor = restored_monitor.as_ref().or(monitor);
        let bounds = restored
            .map(|restored| restored.bounds)
            .or_else(|| monitor.map(|m| self.resolved_bounds(m)))
            .unwrap_or_else(|| Bounds::centered(None, self.size, cx));
        let title = reserve_surface_title(&self.title);
        let reveal_after_move = matches!(self.kind, SurfaceKind::Panel | SurfaceKind::OverlayPanel);
        let reveal_gate = supports_native_reveal_gate();
        let native_reveal_gate =
            reveal_after_move && reveal_gate && Platform::reveal_gate_covers(mode);
        let passive_reveal_gate = self.kind.opens_passively(reveal_gate);
        let retain_on_dismiss =
            self.retain_on_dismiss && native_reveal_gate && mode == WindowMode::Windowed;
        let resolved_app_id = resolved_app_id(&self.app_id, &title);
        let applies_settings_identity = resolved_app_id == qol_conventions::SETTINGS_SURFACE_APP_ID;
        let options = WindowOptions {
            window_bounds: Some(opening_bounds(mode, bounds)),
            display_id: crate::window::display_id_for_monitor(monitor, cx),
            titlebar: self.os_frame.then(|| TitlebarOptions {
                title: Some(title.clone().into()),
                ..Default::default()
            }),
            window_decorations: Some(if self.os_frame {
                WindowDecorations::Server
            } else {
                WindowDecorations::Client
            }),
            kind: self.opened_window_kind(applies_settings_identity),
            focus: self.takes_focus(),
            show: !native_reveal_gate && !passive_reveal_gate,
            opens_invisible: native_reveal_gate,
            is_movable: true,
            is_resizable: self.resizable(),
            window_min_size: min_size.map(|min_size| native_min_size(min_size, bounds.size)),
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some(resolved_app_id),
            icon: self.icon.clone(),
            ..Default::default()
        };
        let visible = Rc::new(Cell::new(!native_reveal_gate && !passive_reveal_gate));
        let reveal_pending = Rc::new(Cell::new(native_reveal_gate));
        let dismisser = SurfaceDismisser::new(
            WindowChrome {
                retained: retain_on_dismiss,
                os_frame: self.os_frame,
            },
            title.clone(),
            bounds.size,
            min_size,
            visible.clone(),
            reveal_pending.clone(),
            remembered.clone(),
        );
        let build_dismisser = dismisser.clone();
        let window_title = title.clone();
        let root_title = dismisser.state.title.clone();
        let follows_focus = self.takes_focus();
        let root_visible = visible.clone();
        let live_while = self.live_while.clone();
        let bounds_visible = visible.clone();
        let bounds_state = dismisser.state.clone();
        let resize_frame = dismisser
            .state
            .resize_frame
            .clone()
            .filter(|_| !self.os_frame);
        if self.takes_focus() {
            crate::popup_window::capture_focus_return();
        }
        let framed = self.os_frame;
        let handle = match cx.open_window(options, move |window, cx| {
            *build_dismisser.state.native_window.borrow_mut() =
                Some((window.window_handle(), cx.to_async()));
            build_dismisser.state.viewport.set(window.viewport_size());
            build_dismisser.state.note_size_request();
            window.set_window_title(&window_title);
            crate::platform::square_window_corners(window, framed);
            if applies_settings_identity {
                crate::platform::apply_settings_surface_identity(window);
            }
            dismiss_on_close_request(window, build_dismisser.clone(), cx);
            let inner = cx.new(|cx| build(build_dismisser, window, cx));
            cx.new(|cx| {
                let bounds_subscription = cx.observe_window_bounds(window, move |_, window, cx| {
                    let visible = bounds_visible.get();
                    let mode = window_mode(window.is_fullscreen(), window.is_maximized());
                    let maximized = mode != WindowMode::Windowed;
                    bounds_state.observe_bounds(
                        window.viewport_size(),
                        visible,
                        maximized,
                        window.is_live_resizing(),
                        Instant::now(),
                    );
                    if let Some(remembered) = bounds_state.remembered.as_ref().filter(|_| visible) {
                        remembered.record_bounds(window.bounds(), mode, window.scale_factor(), cx);
                    }
                    cx.notify();
                });
                let activation_subscription = cx.observe_window_activation(
                    window,
                    move |root: &mut SurfaceRoot<V>, window, _| {
                        root.look = surface_look(
                            follows_focus,
                            root_visible.get(),
                            window.is_window_active(),
                        );
                    },
                );
                SurfaceRoot {
                    inner,
                    look: WindowLook::Live,
                    live_while,
                    resize_frame,
                    _bounds_subscription: bounds_subscription,
                    _activation_subscription: activation_subscription,
                    _title: TitleRelease(root_title),
                }
            })
        }) {
            Ok(handle) => handle,
            Err(error) => {
                release_surface_title(&title);
                return Err(error);
            }
        };
        if let Some(remembered) = &remembered {
            let scale = handle
                .update(cx, |_, window, _| window.scale_factor())
                .unwrap_or(1.0);
            remembered.record_open(bounds, scale, cx);
        }
        if let Some(remembered) = remembered.as_ref().filter(|_| mode != WindowMode::Windowed) {
            remembered.note_mode_request();
        }
        let dismiss_state = dismisser.state.clone();
        let dismiss_visible = visible.clone();
        let dismiss_reveal_pending = reveal_pending.clone();
        let lease_owner = title.clone();
        dismisser
            .state
            .close
            .borrow_mut()
            .replace(Box::new(move |cx: &mut App| {
                dismiss_visible.set(false);
                dismiss_reveal_pending.set(false);
                dismiss_state.run_dismiss_hook(cx);
                let _ = handle.update(cx, |root, _, _| root.look = WindowLook::Live);
                crate::popup_window::restore_composite(&lease_owner);
                if retain_on_dismiss {
                    let current_title = read_title(&dismiss_state.title);
                    let _reason = crate::popup_window::reason_scope("surface-dismiss");
                    let _presentation = crate::popup_window::presentation_guard();
                    if hide_retained(&current_title, dismiss_state.chrome) {
                        return;
                    }
                }
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }));
        if let Some(timeout) = self.timeout {
            schedule_dismiss(dismisser.clone(), timeout, cx);
        }
        if passive_reveal_gate {
            let _reason = crate::popup_window::reason_scope("surface-toast");
            let mut configured = crate::popup_window::configure_popup_window(&title);
            let left_window_manager = self.kind.present_topmost(&title);
            if !configured {
                configured = crate::popup_window::configure_popup_window(&title);
            }
            crate::popup_window::disable_window_shadow(&title);
            let shown = self.kind.show_passive(&title);
            visible.set(shown);
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=toast-ready configured={configured} shown={shown}"
            );
            if !shown {
                crate::popup_window::restore_composite(&title);
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                return Err(anyhow!("surface could not be shown passively"));
            }
            if left_window_manager {
                hold::hold_bounds(&title, bounds, visible.clone(), cx);
            }
        }
        if native_reveal_gate {
            let _reason = crate::popup_window::reason_scope("surface-open");
            if applies_settings_identity {
                crate::popup_window::configure_framed_key_panel(&title);
            }
            let hidden = crate::popup_window::prepare_window_reveal_by_title(&title);
            let fresh_frame = hidden
                .then(|| {
                    schedule_fresh_frame(handle, dismisser.state.expected_viewport.clone(), cx)
                })
                .flatten()
                .map(|fresh_frame| fresh_frame_for(fresh_frame, min_size.is_some()));
            let frame_scheduled = fresh_frame.is_some();
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=opened hidden={hidden} resizable={} frame_scheduled={frame_scheduled} x={} y={}",
                min_size.is_some(),
                bounds.origin.x.to_f64(),
                bounds.origin.y.to_f64()
            );
            if !frame_scheduled {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                return Err(anyhow!("surface could not prepare a fresh frame"));
            }
            settle_then_reveal(
                PendingReveal {
                    handle,
                    title: title.clone(),
                    kind: self.kind,
                    mode,
                    anchor: RevealAnchor {
                        placement: self.placement,
                        bounds,
                    },
                    visible: visible.clone(),
                    reveal_pending: reveal_pending.clone(),
                    fresh_frame: fresh_frame.expect("fresh frame was scheduled"),
                    dismiss_generation: dismisser.state.generation.get(),
                    dismiss_state: dismisser.state.clone(),
                },
                cx,
            );
        }
        Ok(OpenedSurface {
            handle,
            dismisser,
            kind: self.kind,
            placement: self.placement,
            visible,
            reveal_pending,
        })
    }

    fn resolved_bounds(&self, monitor: &crate::monitor::ActiveMonitor) -> Bounds<Pixels> {
        placed_bounds(self.kind, self.placement, monitor, self.size)
    }

    fn opened_window_kind(&self, settings_identity: bool) -> WindowKind {
        if settings_identity && matches!(self.kind, SurfaceKind::Panel) {
            crate::platform::framed_key_panel_window_kind()
        } else {
            self.window_kind()
        }
    }

    fn window_kind(&self) -> WindowKind {
        match self.kind {
            SurfaceKind::Toast | SurfaceKind::MonitorFrame => WindowKind::PopUp,
            SurfaceKind::Panel | SurfaceKind::OverlayPanel => WindowKind::Normal,
        }
    }

    fn takes_focus(&self) -> bool {
        match self.kind {
            SurfaceKind::Toast | SurfaceKind::MonitorFrame => false,
            SurfaceKind::Panel | SurfaceKind::OverlayPanel => true,
        }
    }

    fn resizable(&self) -> bool {
        match self.kind {
            SurfaceKind::Toast | SurfaceKind::MonitorFrame => false,
            SurfaceKind::Panel | SurfaceKind::OverlayPanel => true,
        }
    }

    fn resize_min_size(&self) -> Option<Size<Pixels>> {
        self.resizable().then(|| self.min_size.unwrap_or(self.size))
    }
}

pub(crate) struct SurfaceRoot<V> {
    pub(crate) inner: Entity<V>,
    look: WindowLook,
    live_while: Option<LiveWhile>,
    resize_frame: Option<ResizeFrame>,
    _bounds_subscription: Subscription,
    _activation_subscription: Subscription,
    _title: TitleRelease,
}

struct TitleRelease(Arc<Mutex<String>>);

impl Drop for TitleRelease {
    fn drop(&mut self) {
        release_surface_title(&read_title(&self.0));
    }
}

fn window_mode(fullscreen: bool, maximized: bool) -> WindowMode {
    if fullscreen {
        WindowMode::Fullscreen
    } else if maximized {
        WindowMode::Maximized
    } else {
        WindowMode::Windowed
    }
}

fn opening_bounds(mode: WindowMode, bounds: Bounds<Pixels>) -> WindowBounds {
    match mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}

fn apply_window_mode(window: &mut Window, mode: WindowMode, remembered: Option<&Remembered>) {
    let needed = match mode {
        WindowMode::Windowed => false,
        WindowMode::Maximized => !window.is_maximized(),
        WindowMode::Fullscreen => !window.is_fullscreen(),
    };
    if !needed {
        return;
    }
    if let Some(remembered) = remembered {
        remembered.note_mode_request();
    }
    match mode {
        WindowMode::Windowed => {}
        WindowMode::Maximized => window.zoom_window(),
        WindowMode::Fullscreen => window.toggle_fullscreen(),
    }
}

fn apply_mode_after_reveal<V: Render + 'static>(
    handle: WindowHandle<SurfaceRoot<V>>,
    mode: WindowMode,
    state: &DismissState,
    cx: &mut AsyncApp,
) {
    if mode == WindowMode::Windowed {
        return;
    }
    let _ = cx.update(|cx| {
        handle.update(cx, |_, window, _| {
            apply_window_mode(window, mode, state.remembered.as_deref());
        })
    });
}

fn surface_look(follows_focus: bool, visible: bool, active: bool) -> WindowLook {
    if follows_focus && visible && !active {
        WindowLook::Quiet
    } else {
        WindowLook::Live
    }
}

fn held_look(look: WindowLook, held: impl FnOnce() -> bool) -> WindowLook {
    if look == WindowLook::Quiet && held() {
        WindowLook::Live
    } else {
        look
    }
}

impl<V: Render + 'static> Render for SurfaceRoot<V> {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        enter_window(held_look(self.look, || {
            self.live_while.as_ref().is_some_and(|held| held())
        }));
        div()
            .relative()
            .size_full()
            .text(TextStyle::Value)
            .child(self.inner.clone())
            .children(self.resize_frame.as_ref().map(ResizeFrame::zones))
    }
}

static PANEL_FOCUS_GENERATION: AtomicU64 = AtomicU64::new(0);
static LIVE_SURFACE_TITLES: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn cancel_focus_reassert() {
    PANEL_FOCUS_GENERATION.fetch_add(1, Ordering::SeqCst);
}

fn hide_retained(title: &str, chrome: WindowChrome) -> bool {
    if chrome.retained_hide() == RetainedHide::Unmapped {
        return crate::popup_window::hide_unmapped(title);
    }
    crate::popup_window::set_window_type_dock_by_title(title);
    crate::popup_window::hide_invisible(title)
}

fn reserve_surface_title(base: &str) -> String {
    let mut live = LIVE_SURFACE_TITLES.lock();
    if live.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut suffix = 1;
    loop {
        let candidate = format!("{base}-{suffix}");
        if live.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn release_surface_title(title: &str) {
    LIVE_SURFACE_TITLES.lock().remove(title);
}

fn resolved_app_id(app_id: &Option<String>, title: &str) -> String {
    app_id.clone().unwrap_or_else(|| title.to_owned())
}

fn supports_native_reveal_gate() -> bool {
    Platform::supports_native_reveal_gate()
}

fn native_min_size(min_size: Size<Pixels>, requested: Size<Pixels>) -> Size<Pixels> {
    size(
        min_size.width.min(requested.width),
        min_size.height.min(requested.height),
    )
}

fn restore_size(
    content: Size<Pixels>,
    min_size: Option<Size<Pixels>>,
    user_sized: bool,
) -> RestoreSize {
    match min_size.filter(|_| user_sized) {
        Some(min_size) => RestoreSize::AtLeast(min_size),
        None => RestoreSize::Content(content),
    }
}

fn takes_user_size(
    user_sizing: bool,
    live_resizing: bool,
    resized_outside: bool,
    maximized: bool,
    declared: Size<Pixels>,
    observed: Size<Pixels>,
) -> bool {
    let drawable = observed.width > px(0.0) && observed.height > px(0.0);
    let changed = !platform::dimensions_match(observed, declared, USER_SIZE_TOLERANCE);
    drawable && changed && !maximized && (user_sizing || live_resizing || resized_outside)
}

fn resized_outside(
    previous: Size<Pixels>,
    observed: Size<Pixels>,
    requested_at: Option<Instant>,
    now: Instant,
) -> bool {
    let resized = !platform::dimensions_match(observed, previous, USER_SIZE_TOLERANCE);
    let answers_request =
        requested_at.is_some_and(|at| now.saturating_duration_since(at) < REQUESTED_SIZE_SETTLE);
    resized && !answers_request
}

fn fresh_frame_for(fresh_frame: FreshFrame, resizable: bool) -> FreshFrame {
    if resizable {
        fresh_frame.accepting_granted_viewport()
    } else {
        fresh_frame
    }
}

fn placed_bounds(
    kind: SurfaceKind,
    placement: MonitorPlacement,
    monitor: &ActiveMonitor,
    size: Size<Pixels>,
) -> Bounds<Pixels> {
    match kind {
        SurfaceKind::Toast => placement.bounds(monitor.logical_work_area(), size),
        SurfaceKind::Panel => panel_bounds(
            placement,
            monitor.logical_bounds(),
            monitor.logical_work_area(),
            size.min(&monitor.logical_windowed_area().size),
        ),
        SurfaceKind::OverlayPanel => placement.bounds(
            monitor.logical_bounds(),
            size.min(&monitor.logical_windowed_area().size),
        ),
        SurfaceKind::MonitorFrame => placement.bounds(monitor.logical_bounds(), size),
    }
}

fn panel_bounds(
    placement: MonitorPlacement,
    monitor: Bounds<Pixels>,
    work_area: Bounds<Pixels>,
    size: Size<Pixels>,
) -> Bounds<Pixels> {
    crate::placement::clamp_origin_to_monitor(work_area, placement.bounds(monitor, size), 0.0)
}

#[derive(Clone, Copy)]
struct RevealAnchor {
    placement: MonitorPlacement,
    bounds: Bounds<Pixels>,
}

impl RevealAnchor {
    fn origin_for(self, content: Size<Pixels>) -> Point<Pixels> {
        self.placement.resized(self.bounds, content).origin
    }
}

fn reveal_origin(
    mode: WindowMode,
    anchor: RevealAnchor,
    content: Size<Pixels>,
) -> Option<Point<Pixels>> {
    (mode == WindowMode::Windowed).then(|| anchor.origin_for(content))
}

struct PendingReveal<V: Render + 'static> {
    handle: WindowHandle<SurfaceRoot<V>>,
    title: String,
    kind: SurfaceKind,
    mode: WindowMode,
    anchor: RevealAnchor,
    visible: Rc<Cell<bool>>,
    reveal_pending: Rc<Cell<bool>>,
    fresh_frame: FreshFrame,
    dismiss_generation: u64,
    dismiss_state: Rc<DismissState>,
}

const STATE_RESTORE_MAX_ATTEMPTS: u32 = 2;

fn state_restore_needs_retry(attempts: u32, normal: bool) -> bool {
    !normal && attempts < STATE_RESTORE_MAX_ATTEMPTS
}

fn restore_window_state_verified(title: &str, reused: bool, reason: &str) -> bool {
    let mut attempts = 0u32;
    let (shown, normal) = loop {
        attempts += 1;
        let shown = {
            let _reason = crate::popup_window::reason_scope(reason);
            crate::popup_window::show_normal_window_by_title(title)
        };
        let normal = crate::popup_window::window_presentation_is_normal_by_title(title);
        if !state_restore_needs_retry(attempts, normal) {
            break (shown, normal);
        }
    };
    qol_runtime::probe!(
        "SURFACE_REVEAL",
        "title={title} phase=state-restored attempts={attempts} shown={shown} normal={normal} reused={reused}"
    );
    shown
}

fn restore_reveal_state_verified(
    title: &str,
    reused: bool,
    reason: &str,
    kind: SurfaceKind,
    state: &DismissState,
) -> bool {
    match kind {
        SurfaceKind::OverlayPanel => restore_overlay_state(title, reused, reason, state),
        SurfaceKind::Toast | SurfaceKind::Panel | SurfaceKind::MonitorFrame => {
            restore_window_state_verified(title, reused, reason)
        }
    }
}

fn restore_overlay_state(title: &str, reused: bool, reason: &str, state: &DismissState) -> bool {
    let configured = crate::popup_window::configure_overlay_window(
        title,
        state.resize_frame.is_some(),
        state.chrome.os_frame,
    );
    let shown = {
        let _reason = crate::popup_window::reason_scope(reason);
        crate::popup_window::show_window_by_title(title)
    };
    qol_runtime::probe!(
        "SURFACE_REVEAL",
        "title={title} phase=state-restored shown={shown} overlay_configured={configured} reused={reused}"
    );
    shown
}

fn show_after_timeout(
    title: &str,
    reused: bool,
    reason: &str,
    kind: SurfaceKind,
    state: &DismissState,
) -> bool {
    match kind {
        SurfaceKind::OverlayPanel => restore_overlay_state(title, reused, reason, state),
        SurfaceKind::Toast | SurfaceKind::Panel | SurfaceKind::MonitorFrame => {
            let _reason = crate::popup_window::reason_scope(reason);
            crate::popup_window::show_normal_window_by_title(title)
        }
    }
}

fn reassert_revealed_focus(title: Arc<Mutex<String>>, commit_gen: u64, kind: SurfaceKind) {
    match kind {
        SurfaceKind::OverlayPanel => crate::popup_window::reassert_focus_until_held_with(
            title,
            &PANEL_FOCUS_GENERATION,
            commit_gen,
            crate::popup_window::show_window_by_title,
        ),
        SurfaceKind::Toast | SurfaceKind::Panel | SurfaceKind::MonitorFrame => {
            if crate::popup_window::window_refuses_activation_by_title(
                &crate::popup_window::read_title(&title),
            ) {
                qol_runtime::probe!(
                    "FOCUS_REASSERT",
                    "title={} step=skipped reason=secure_input",
                    crate::popup_window::read_title(&title)
                );
                return;
            }
            crate::popup_window::reassert_focus_until_held_with(
                title,
                &PANEL_FOCUS_GENERATION,
                commit_gen,
                crate::popup_window::show_normal_window_by_title,
            )
        }
    }
}

fn settle_then_reveal<V: Render + 'static>(pending: PendingReveal<V>, cx: &mut App) {
    let PendingReveal {
        handle,
        title,
        kind,
        mode,
        anchor,
        visible,
        reveal_pending,
        fresh_frame,
        dismiss_generation,
        dismiss_state,
    } = pending;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let outcome = await_reveal_readiness(
            cx,
            &title,
            &fresh_frame,
            |_| reveal_cancelled(&dismiss_state, dismiss_generation),
            || reveal_origin(mode, anchor, dismiss_state.size.get()),
        )
        .await;
        let readiness = RevealReadiness {
            moved: outcome.moved,
            layout_confirmed: outcome.proof.layout_confirmed,
            viewport_ready: outcome.proof.viewport_ready,
            fresh_frame: outcome.proof.fresh_frame,
            content_rendered: outcome.proof.content_rendered,
        };
        let attempts = outcome.attempts;
        #[cfg(not(debug_assertions))]
        let _ = &attempts;
        if outcome.cancelled {
            reveal_pending.set(false);
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=cancelled attempts={attempts} session={} reason=dismissed",
                outcome.session_connected()
            );
            return;
        }
        let window_exists = cx.update(|cx| handle.update(cx, |_, _, _| ()).is_ok());
        if !matches!(window_exists, Ok(true)) {
            reveal_pending.set(false);
            return;
        }
        if dismiss_state.generation.get() != dismiss_generation {
            reveal_pending.set(false);
            return;
        }
        qol_runtime::probe!(
            "SURFACE_REVEAL",
            "title={title} phase=frame-ready moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} layout_epoch={}/{} render_epoch={}/{} gpu_completed_epoch={} expected={}x{} observed={}x{} rendered={}x{}",
            readiness.moved,
            readiness.layout_confirmed,
            readiness.viewport_ready,
            readiness.fresh_frame,
            readiness.content_rendered,
            outcome.proof.layout_epoch,
            outcome.proof.required_layout_epoch,
            outcome.proof.render_epoch,
            outcome.proof.required_render_epoch,
            outcome.proof.presented_epoch,
            outcome.proof.expected_viewport.width.to_f64(),
            outcome.proof.expected_viewport.height.to_f64(),
            outcome.proof.observed_viewport.width.to_f64(),
            outcome.proof.observed_viewport.height.to_f64(),
            outcome.proof.rendered_viewport.width.to_f64(),
            outcome.proof.rendered_viewport.height.to_f64()
        );
        if !readiness.ready() {
            reveal_pending.set(false);
            if Platform::reveal_fail_open() {
                let shown = show_after_timeout(
                    &title,
                    false,
                    "surface-reveal-timeout",
                    kind,
                    &dismiss_state,
                );
                dismiss_state.rehint_min_size();
                visible.set(shown);
                qol_runtime::probe!(
                    "SURFACE_REVEAL",
                    "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown={shown} reason=frame-not-ready fallback=fail-open",
                    readiness.moved,
                    readiness.layout_confirmed,
                    readiness.viewport_ready,
                    readiness.fresh_frame,
                    readiness.content_rendered
                );
                return;
            }
            let _ = cx.update(|cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown=false reason=frame-not-ready",
                readiness.moved,
                readiness.layout_confirmed,
                readiness.viewport_ready,
                readiness.fresh_frame,
                readiness.content_rendered
            );
            return;
        }
        let shown = restore_reveal_state_verified(
            &title,
            false,
            "surface-reveal",
            kind,
            &dismiss_state,
        );
        dismiss_state.rehint_min_size();
        let repaint_requested = shown
            && cx
                .update(|cx| request_surface_repaint(handle, cx))
                .unwrap_or(false);
        #[cfg(not(debug_assertions))]
        let _ = &repaint_requested;
        visible.set(shown);
        reveal_pending.set(false);
        if shown {
            apply_mode_after_reveal(handle, mode, &dismiss_state, cx);
        }
        #[cfg(debug_assertions)]
        {
            if shown && repaint_requested {
                let paint_started = std::time::Instant::now();
                let paint_title = title.clone();
                let registered = cx
                    .update(|cx| {
                        handle
                            .update(cx, |_, window, _| {
                                window.on_next_frame(move |_, _| {
                                    trace_revealed(
                                        &paint_title,
                                        readiness,
                                        attempts,
                                        shown,
                                        repaint_requested,
                                        Some(paint_started.elapsed().as_millis()),
                                    );
                                });
                            })
                            .is_ok()
                    })
                    .unwrap_or(false);
                if !registered {
                    trace_revealed(&title, readiness, attempts, shown, repaint_requested, None);
                }
            } else {
                trace_revealed(&title, readiness, attempts, shown, repaint_requested, None);
            }
        }
        let focus_commit = PANEL_FOCUS_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        reassert_revealed_focus(dismiss_state.title.clone(), focus_commit, kind);
        for _ in 0..3 {
            if mode != WindowMode::Windowed
                || reveal_cancelled(&dismiss_state, dismiss_generation)
            {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            if reveal_cancelled(&dismiss_state, dismiss_generation) {
                break;
            }
            outcome.reposition(&title, anchor.origin_for(dismiss_state.size.get()));
        }
        let _ = cx.update(|cx| trace_ready(title, false, cx));
    })
    .detach();
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RevealReadiness {
    moved: bool,
    layout_confirmed: bool,
    viewport_ready: bool,
    fresh_frame: bool,
    content_rendered: bool,
}

#[cfg(debug_assertions)]
fn trace_revealed(
    title: &str,
    readiness: RevealReadiness,
    attempts: usize,
    shown: bool,
    repaint_requested: bool,
    first_paint_latency_ms: Option<u128>,
) {
    qol_runtime::probe!(
        "SURFACE_REVEAL",
        "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown={shown} repaint_requested={repaint_requested} first_paint_latency_ms={}",
        readiness.moved,
        readiness.layout_confirmed,
        readiness.viewport_ready,
        readiness.fresh_frame,
        readiness.content_rendered,
        first_paint_latency_ms.map_or_else(|| "none".to_owned(), |ms| ms.to_string())
    );
}

impl RevealReadiness {
    fn ready(self) -> bool {
        self.moved
            && self.layout_confirmed
            && self.viewport_ready
            && self.fresh_frame
            && self.content_rendered
    }
}

fn request_surface_repaint<V: Render + 'static>(
    handle: WindowHandle<SurfaceRoot<V>>,
    cx: &mut App,
) -> bool {
    handle
        .update(cx, |root, window, cx| {
            root.inner.update(cx, |_, cx| cx.notify());
            cx.notify();
            window.refresh();
        })
        .is_ok()
}

fn reveal_cancelled(dismiss_state: &DismissState, dismiss_generation: u64) -> bool {
    dismiss_state.generation.get() != dismiss_generation
}

impl<V> OpenedSurface<V> {
    pub(crate) fn placement(&self) -> MonitorPlacement {
        self.placement
    }

    pub(crate) fn remembered_monitor(&self, cx: &App) -> Option<ActiveMonitor> {
        self.dismisser.state.remembered.as_ref()?.monitor(cx)
    }
}

impl<V: Render + 'static> OpenedSurface<V> {
    pub fn update_view<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R,
    ) -> Option<R> {
        self.handle
            .update(cx, |root, window, cx| {
                let inner = root.inner.clone();
                inner.update(cx, |view, cx| f(view, window, cx))
            })
            .ok()
    }
}

impl<V: Render + Focusable + 'static> OpenedSurface<V> {
    pub fn is_visible(&self) -> bool {
        self.visible.get()
    }

    fn size(&self) -> Size<Pixels> {
        self.dismisser.window_size()
    }

    pub fn present(&mut self, tracker: &MonitorTracker, cx: &mut App) -> bool {
        self.present_placed(tracker.snapshot_monitor().as_ref(), false, cx)
    }

    pub fn present_on(&mut self, monitor: Option<&ActiveMonitor>, cx: &mut App) -> bool {
        self.present_placed(monitor, true, cx)
    }

    fn present_placed(
        &mut self,
        monitor: Option<&ActiveMonitor>,
        explicit_monitor: bool,
        cx: &mut App,
    ) -> bool {
        if self.handle.update(cx, |_, _, _| ()).is_err() {
            return false;
        }
        if !self.visible.get() {
            if self.reveal_pending.get() {
                self.dismisser
                    .state
                    .generation
                    .set(self.dismisser.state.generation.get().wrapping_add(1));
                self.reveal_pending.set(false);
            }
            let active = monitor.cloned();
            let restored = self
                .dismisser
                .state
                .remembered
                .as_ref()
                .and_then(|remembered| {
                    remembered.restore(
                        self.dismisser.state.restore_size(),
                        active.as_ref(),
                        explicit_monitor,
                        cx,
                    )
                });
            let mode = restored
                .as_ref()
                .map_or(WindowMode::Windowed, |restored| restored.mode);
            let bounds = match (restored, self.kind, active) {
                (Some(restored), _, _) => restored.bounds,
                (None, _, Some(monitor)) => {
                    placed_bounds(self.kind, self.placement, &monitor, self.size())
                }
                (None, SurfaceKind::Toast | SurfaceKind::MonitorFrame, None) => return false,
                (None, SurfaceKind::Panel | SurfaceKind::OverlayPanel, None) => {
                    Bounds::centered(None, self.size(), cx)
                }
            };
            crate::popup_window::capture_focus_return();
            let title = self.dismisser.current_title();
            let state = &self.dismisser.state;
            let resized = self
                .handle
                .update(cx, |_, window, _| {
                    state.hint_programmatic_size(bounds.size, window);
                    window.resize(bounds.size)
                })
                .is_ok();
            if !resized {
                return false;
            }
            let prepared = {
                let _reason = crate::popup_window::reason_scope("surface-reuse");
                crate::popup_window::prepare_window_reveal_by_title(&title)
            };
            if !prepared {
                return false;
            }
            self.dismisser.state.size.set(bounds.size);
            self.dismisser.state.expected_viewport.set(bounds.size);
            let expected = self.dismisser.state.expected_viewport.clone();
            let Some(fresh_frame) = schedule_fresh_frame(self.handle, expected, cx) else {
                let _ = hide_retained(&title, self.dismisser.state.chrome);
                return false;
            };
            let fresh_frame =
                fresh_frame_for(fresh_frame, self.dismisser.state.resize_frame.is_some());
            self.reveal_pending.set(true);
            if let Some(remembered) = &self.dismisser.state.remembered {
                let scale = self
                    .handle
                    .update(cx, |_, window, _| window.scale_factor())
                    .unwrap_or(1.0);
                remembered.record_open(bounds, scale, cx);
            }
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=opened hidden=true frame_scheduled=true reused=true x={} y={}",
                bounds.origin.x.to_f64(),
                bounds.origin.y.to_f64()
            );
            settle_then_reveal_reused(
                PendingReveal {
                    handle: self.handle,
                    title,
                    kind: self.kind,
                    mode,
                    anchor: RevealAnchor {
                        placement: self.placement,
                        bounds,
                    },
                    visible: self.visible.clone(),
                    reveal_pending: self.reveal_pending.clone(),
                    fresh_frame,
                    dismiss_generation: self.dismisser.state.generation.get(),
                    dismiss_state: self.dismisser.state.clone(),
                },
                cx,
            );
            return true;
        }
        let title = self.dismisser.current_title();
        if crate::popup_window::window_refuses_activation_by_title(&title) {
            crate::popup_window::show_normal_window_by_title(&title);
        }
        self.handle
            .update(cx, |root, window, cx| {
                let focus = root.inner.read(cx).focus_handle(cx);
                window.activate_window();
                window.focus(&focus);
            })
            .is_ok()
    }

    pub fn resize(&mut self, size: Size<Pixels>, cx: &mut App) -> anyhow::Result<()> {
        let state = &self.dismisser.state;
        self.handle.update(cx, |_, window, _| {
            state.hint_programmatic_size(size, window);
            window.resize(size)
        })?;
        self.dismisser.state.size.set(size);
        self.dismisser.state.expected_viewport.set(size);
        Ok(())
    }
}

fn settle_then_reveal_reused<V: Render + Focusable + 'static>(
    pending: PendingReveal<V>,
    cx: &mut App,
) {
    let PendingReveal {
        handle,
        title,
        kind,
        mode,
        anchor,
        visible,
        reveal_pending,
        fresh_frame,
        dismiss_generation,
        dismiss_state,
    } = pending;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let outcome = await_reveal_readiness(
            cx,
            &title,
            &fresh_frame,
            |_| reveal_cancelled(&dismiss_state, dismiss_generation),
            || Some(anchor.origin_for(dismiss_state.size.get())),
        )
        .await;
        let readiness = RevealReadiness {
            moved: outcome.moved,
            layout_confirmed: outcome.proof.layout_confirmed,
            viewport_ready: outcome.proof.viewport_ready,
            fresh_frame: outcome.proof.fresh_frame,
            content_rendered: outcome.proof.content_rendered,
        };
        let attempts = outcome.attempts;
        #[cfg(not(debug_assertions))]
        let _ = &attempts;
        if outcome.cancelled {
            reveal_pending.set(false);
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=cancelled attempts={attempts} reused=true session={} reason=dismissed",
                outcome.session_connected()
            );
            return;
        }
        let window_exists = cx.update(|cx| handle.update(cx, |_, _, _| ()).is_ok());
        if !matches!(window_exists, Ok(true)) {
            reveal_pending.set(false);
            return;
        }
        if dismiss_state.generation.get() != dismiss_generation {
            reveal_pending.set(false);
            return;
        }
        qol_runtime::probe!(
            "SURFACE_REVEAL",
            "title={title} phase=frame-ready moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} reused=true layout_epoch={}/{} render_epoch={}/{} gpu_completed_epoch={} expected={}x{} observed={}x{} rendered={}x{}",
            readiness.moved,
            readiness.layout_confirmed,
            readiness.viewport_ready,
            readiness.fresh_frame,
            readiness.content_rendered,
            outcome.proof.layout_epoch,
            outcome.proof.required_layout_epoch,
            outcome.proof.render_epoch,
            outcome.proof.required_render_epoch,
            outcome.proof.presented_epoch,
            outcome.proof.expected_viewport.width.to_f64(),
            outcome.proof.expected_viewport.height.to_f64(),
            outcome.proof.observed_viewport.width.to_f64(),
            outcome.proof.observed_viewport.height.to_f64(),
            outcome.proof.rendered_viewport.width.to_f64(),
            outcome.proof.rendered_viewport.height.to_f64()
        );
        if !readiness.ready() {
            reveal_pending.set(false);
            if Platform::reveal_fail_open() {
                let shown = show_after_timeout(
                    &title,
                    true,
                    "surface-reuse-timeout",
                    kind,
                    &dismiss_state,
                );
                dismiss_state.rehint_min_size();
                visible.set(shown);
                qol_runtime::probe!(
                    "SURFACE_REVEAL",
                    "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown={shown} reused=true reason=frame-not-ready fallback=fail-open",
                    readiness.moved,
                    readiness.layout_confirmed,
                    readiness.viewport_ready,
                    readiness.fresh_frame,
                    readiness.content_rendered
                );
                return;
            }
            let _reason = crate::popup_window::reason_scope("surface-reuse-timeout");
            let _ = hide_retained(&title, dismiss_state.chrome);
            qol_runtime::probe!(
                "SURFACE_REVEAL",
                "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown=false reused=true reason=frame-not-ready",
                readiness.moved,
                readiness.layout_confirmed,
                readiness.viewport_ready,
                readiness.fresh_frame,
                readiness.content_rendered
            );
            return;
        }
        let shown = restore_reveal_state_verified(
            &title,
            true,
            "surface-reuse-reveal",
            kind,
            &dismiss_state,
        );
        dismiss_state.rehint_min_size();
        visible.set(shown);
        reveal_pending.set(false);
        if !shown {
            return;
        }
        apply_mode_after_reveal(handle, mode, &dismiss_state, cx);
        let repaint_requested = cx
            .update(|cx| {
                handle
                    .update(cx, |root, window, cx| {
                        let focus = root.inner.read(cx).focus_handle(cx);
                        window.activate_window();
                        window.focus(&focus);
                        root.inner.update(cx, |_, cx| cx.notify());
                        cx.notify();
                        window.refresh();
                    })
                    .is_ok()
            })
            .unwrap_or(false);
        #[cfg(not(debug_assertions))]
        let _ = &repaint_requested;
        qol_runtime::probe!(
            "SURFACE_REVEAL",
            "title={title} phase=revealed moved={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={attempts} shown=true reused=true repaint_requested={repaint_requested}",
            readiness.moved,
            readiness.layout_confirmed,
            readiness.viewport_ready,
            readiness.fresh_frame,
            readiness.content_rendered
        );
        let focus_commit = PANEL_FOCUS_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        reassert_revealed_focus(dismiss_state.title.clone(), focus_commit, kind);
        let _ = cx.update(|cx| trace_ready(title, true, cx));
    })
    .detach();
}

fn trace_ready(title: String, reused: bool, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        for attempt in 0..=REUSED_REVEAL_MAX_ATTEMPTS {
            #[cfg(not(debug_assertions))]
            let _ = attempt;
            let visible = cx
                .update(|_| crate::popup_window::visible_windows_by_title_prefix(&title))
                .unwrap_or_default()
                > 0;
            let focused = visible
                && cx
                    .update(|_| crate::popup_window::window_holds_input_focus(&title))
                    .ok()
                    .flatten()
                    .unwrap_or(false);
            if focused {
                qol_runtime::probe!(
                    "SURFACE_REVEAL",
                    "title={title} phase=ready focus=true attempts={attempt} reused={reused}"
                );
                return;
            }
            cx.background_executor()
                .timer(REUSED_REVEAL_SAMPLE_INTERVAL)
                .await;
        }
        qol_runtime::probe!(
            "SURFACE_REVEAL",
            "title={title} phase=ready focus=false attempts={REUSED_REVEAL_MAX_ATTEMPTS} reused={reused}"
        );
    })
    .detach();
}

fn schedule_dismiss(dismisser: SurfaceDismisser, timeout: Duration, cx: &mut App) {
    let scheduled = dismisser.state.generation.get();
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(timeout).await;
        if dismisser.state.generation.get() != scheduled {
            return;
        }
        let _ = cx.update(|cx| dismisser.dismiss(cx));
    })
    .detach();
}

fn dismiss_on_close_request(window: &Window, dismisser: SurfaceDismisser, cx: &App) {
    window.on_window_should_close(cx, move |_, cx| {
        dismisser.dismiss(cx);
        false
    });
}

#[cfg(test)]
impl SurfaceDismisser {
    pub(crate) fn detached() -> Self {
        Self::new(
            WindowChrome {
                retained: true,
                os_frame: true,
            },
            "Detached".into(),
            gpui::size(gpui::px(800.0), gpui::px(600.0)),
            None,
            Rc::new(Cell::new(true)),
            Rc::new(Cell::new(false)),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::platform::SurfacePlatform;
    use super::{
        cancel_focus_reassert, held_look, native_min_size, opening_bounds, panel_bounds,
        resized_outside, resolved_app_id, restore_size, reveal_cancelled, reveal_origin,
        state_restore_needs_retry, surface_look, takes_user_size, window_mode, DragGestureState,
        RestoreSize, RetainedHide, RevealAnchor, RevealReadiness, Surface, SurfaceDismisser,
        SurfaceKind, WindowChrome, WindowMemory, WindowMode, PANEL_FOCUS_GENERATION,
    };
    use crate::kit::WindowLook;
    use crate::placement::MonitorPlacement;
    use gpui::{point, px, size, Bounds, Pixels, WindowBounds, WindowKind};
    use qol_conventions::window_keys;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn surface_of(kind: SurfaceKind) -> Surface {
        let memory = WindowMemory::size_and_place(window_keys::SETTINGS);
        match kind {
            SurfaceKind::Panel => Surface::panel(memory),
            SurfaceKind::OverlayPanel => Surface::overlay_panel(memory),
            SurfaceKind::Toast => Surface::toast(),
            SurfaceKind::MonitorFrame => Surface::monitor_frame(),
        }
    }

    #[test]
    fn a_window_that_is_fullscreen_or_maximized_reports_that_mode() {
        for (fullscreen, maximized, expected) in [
            (false, false, WindowMode::Windowed),
            (false, true, WindowMode::Maximized),
            (true, false, WindowMode::Fullscreen),
            (true, true, WindowMode::Fullscreen),
        ] {
            assert_eq!(window_mode(fullscreen, maximized), expected);
        }
    }

    #[test]
    fn a_window_opens_straight_into_its_saved_mode_around_its_normal_bounds() {
        let normal = Bounds::new(point(px(40.0), px(30.0)), size(px(900.0), px(600.0)));
        assert_eq!(
            opening_bounds(WindowMode::Windowed, normal),
            WindowBounds::Windowed(normal)
        );
        assert_eq!(
            opening_bounds(WindowMode::Maximized, normal),
            WindowBounds::Maximized(normal)
        );
        assert_eq!(
            opening_bounds(WindowMode::Fullscreen, normal),
            WindowBounds::Fullscreen(normal)
        );
    }

    #[test]
    fn only_a_windowed_reveal_moves_the_window_to_its_place() {
        let normal = Bounds::new(point(px(40.0), px(30.0)), size(px(900.0), px(600.0)));
        let anchor = RevealAnchor {
            placement: MonitorPlacement::center(),
            bounds: normal,
        };
        for (mode, expected) in [
            (WindowMode::Windowed, Some(normal.origin)),
            (WindowMode::Maximized, None),
            (WindowMode::Fullscreen, None),
        ] {
            assert_eq!(
                reveal_origin(mode, anchor, normal.size),
                expected,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn only_panels_carry_a_window_memory() {
        for (kind, remembers) in [
            (SurfaceKind::Panel, true),
            (SurfaceKind::OverlayPanel, true),
            (SurfaceKind::Toast, false),
            (SurfaceKind::MonitorFrame, false),
        ] {
            assert_eq!(surface_of(kind).memory.is_some(), remembers, "{kind:?}");
        }
    }

    fn at(x: f32, y: f32) -> gpui::Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn a_panel_stays_out_of_the_taskbar() {
        let monitor = Bounds::new(at(1280.0, 0.0), size(px(1280.0), px(720.0)));
        let work_area = Bounds::new(at(1280.0, 0.0), size(px(1280.0), px(672.0)));
        let centre = MonitorPlacement::center();
        let tall = panel_bounds(centre, monitor, work_area, size(px(1056.0), px(672.0)));
        assert_eq!(tall.origin, at(1392.0, 0.0));
        let fitting = panel_bounds(centre, monitor, work_area, size(px(1056.0), px(624.0)));
        assert_eq!(fitting.origin, at(1392.0, 32.0));
    }

    #[test]
    fn only_a_shown_panel_that_lost_focus_goes_quiet() {
        let cases = [
            (
                true,
                true,
                false,
                WindowLook::Quiet,
                "a shown panel you left",
            ),
            (true, true, true, WindowLook::Live, "a panel you are in"),
            (
                true,
                false,
                false,
                WindowLook::Live,
                "a hidden panel reopens live",
            ),
            (
                false,
                true,
                false,
                WindowLook::Live,
                "a toast never takes focus",
            ),
        ];
        for (follows_focus, visible, active, expected, note) in cases {
            assert_eq!(
                surface_look(follows_focus, visible, active),
                expected,
                "{note}"
            );
        }
    }
    #[test]
    fn a_hold_keeps_a_quiet_panel_live() {
        let cases = [
            (
                WindowLook::Quiet,
                true,
                WindowLook::Live,
                "held while you are elsewhere",
            ),
            (
                WindowLook::Quiet,
                false,
                WindowLook::Quiet,
                "nothing holds it",
            ),
            (WindowLook::Live, true, WindowLook::Live, "already live"),
            (
                WindowLook::Live,
                false,
                WindowLook::Live,
                "a panel you are in",
            ),
        ];
        for (look, held, expected, note) in cases {
            assert_eq!(held_look(look, || held), expected, "{note}");
        }
    }

    #[test]
    fn drag_gesture_plain_click_never_starts_a_move() {
        let mut g = DragGestureState::new(4.0);
        g.on_down(at(10.0, 10.0));
        assert!(!g.on_move(at(11.0, 10.0), true));
        assert!(!g.is_moving());
        g.on_up();
        assert!(!g.is_moving());
    }

    #[test]
    fn drag_gesture_starts_exactly_once_past_the_threshold() {
        let mut g = DragGestureState::new(4.0);
        g.on_down(at(0.0, 0.0));
        assert!(!g.on_move(at(3.9, 0.0), true));
        assert!(g.on_move(at(4.0, 0.0), true));
        assert!(g.is_moving());
        assert!(!g.on_move(at(100.0, 100.0), true));
        assert!(!g.on_move(at(0.0, 0.0), true));
        g.on_up();
        assert!(g.is_moving());
    }

    #[test]
    fn drag_gesture_ignores_moves_without_a_press_or_button() {
        let mut g = DragGestureState::new(4.0);
        assert!(!g.on_move(at(50.0, 50.0), true));
        g.on_down(at(0.0, 0.0));
        assert!(!g.on_move(at(50.0, 50.0), false));
        assert!(!g.is_moving());
        g.on_up();
        assert!(!g.on_move(at(50.0, 50.0), true));
    }

    #[test]
    fn drag_gesture_next_press_resets_the_machine() {
        let mut g = DragGestureState::new(4.0);
        g.on_down(at(0.0, 0.0));
        assert!(g.on_move(at(10.0, 0.0), true));
        assert!(g.is_moving());
        g.on_down(at(30.0, 30.0));
        assert!(!g.is_moving());
        assert!(!g.on_move(at(32.0, 30.0), true));
        assert!(g.on_move(at(35.0, 30.0), true));
    }

    #[test]
    fn drag_gesture_threshold_uses_euclidean_distance() {
        let mut g = DragGestureState::new(5.0);
        g.on_down(at(0.0, 0.0));
        assert!(!g.on_move(at(3.0, 3.0), true));
        assert!(g.on_move(at(4.0, 3.0), true));
    }

    #[test]
    fn surface_app_id_defaults_to_the_unique_title_and_accepts_a_stable_override() {
        let title = super::reserve_surface_title("QoL Shot Settings");
        super::release_surface_title(&title);
        let stable = qol_conventions::SETTINGS_SURFACE_APP_ID;

        assert_eq!(resolved_app_id(&None, &title), title);
        assert_eq!(
            resolved_app_id(&Some(stable.to_owned()), &title),
            stable,
            "an opted-in identity must not name the plugin that opened the surface"
        );
    }

    #[test]
    fn a_dismissed_surface_is_never_reshown_by_its_focus_reassert() {
        let commit = PANEL_FOCUS_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;

        cancel_focus_reassert();

        let mut shown = false;
        let outcome =
            crate::popup_window::reassert_if_current(&PANEL_FOCUS_GENERATION, commit, || {
                shown = true;
                true
            });
        assert_eq!(outcome, None);
        assert!(
            !shown,
            "a reassert that outlives the dismiss re-shows a window the surface believes is hidden"
        );
    }

    #[test]
    fn panel_surfaces_are_normal_focusable_windows() {
        let surface = surface_of(SurfaceKind::Panel);

        assert_eq!(surface.window_kind(), WindowKind::Normal);
        assert_eq!(surface.placement, MonitorPlacement::center());
        assert!(surface.takes_focus());
        assert!(surface.resizable());
    }

    #[test]
    fn monitor_frames_are_fixed_unfocused_popups_without_an_os_frame() {
        let surface = surface_of(SurfaceKind::MonitorFrame);

        assert_eq!(surface.window_kind(), WindowKind::PopUp);
        assert!(!surface.takes_focus());
        assert!(!surface.resizable());
        assert!(!surface.os_frame);
    }

    #[test]
    fn a_monitor_frame_opens_passively_with_or_without_a_compositor() {
        let cases = [
            (SurfaceKind::Toast, true, true),
            (SurfaceKind::Toast, false, false),
            (SurfaceKind::MonitorFrame, true, true),
            (SurfaceKind::MonitorFrame, false, true),
            (SurfaceKind::Panel, true, false),
            (SurfaceKind::Panel, false, false),
            (SurfaceKind::OverlayPanel, true, false),
            (SurfaceKind::OverlayPanel, false, false),
        ];
        for (kind, reveal_gate, expected) in cases {
            assert_eq!(
                kind.opens_passively(reveal_gate),
                expected,
                "{kind:?} reveal_gate={reveal_gate}"
            );
        }
    }

    #[test]
    fn only_the_settings_panel_opens_as_the_framed_key_panel_kind() {
        let framed = crate::platform::framed_key_panel_window_kind();
        let cases = [
            (SurfaceKind::Panel, true, framed),
            (SurfaceKind::Panel, false, WindowKind::Normal),
            (SurfaceKind::OverlayPanel, true, WindowKind::Normal),
            (SurfaceKind::Toast, true, WindowKind::PopUp),
        ];
        for (kind, settings_identity, expected) in cases {
            assert_eq!(
                surface_of(kind).opened_window_kind(settings_identity),
                expected,
                "{kind:?} settings_identity={settings_identity}"
            );
        }
    }

    #[test]
    fn panels_wear_the_os_frame_by_default_and_any_surface_can_switch_it() {
        let cases = [
            (surface_of(SurfaceKind::Panel), true, "a panel"),
            (
                surface_of(SurfaceKind::Panel).title_bar(false),
                false,
                "a panel without the title bar",
            ),
            (
                surface_of(SurfaceKind::OverlayPanel),
                false,
                "an overlay panel",
            ),
            (
                surface_of(SurfaceKind::OverlayPanel).title_bar(true),
                true,
                "an overlay panel with the title bar",
            ),
            (surface_of(SurfaceKind::Toast), false, "a toast"),
        ];
        for (surface, framed, case) in cases {
            assert_eq!(surface.os_frame, framed, "{case}");
        }
    }

    #[test]
    fn a_retained_framed_panel_hides_unmapped_so_its_frame_takes_no_clicks() {
        let cases = [
            (false, RetainedHide::Invisible),
            (true, RetainedHide::Unmapped),
        ];
        for (os_frame, expected) in cases {
            let chrome = WindowChrome {
                retained: true,
                os_frame,
            };
            assert_eq!(chrome.retained_hide(), expected, "os_frame={os_frame}");
        }
    }

    #[test]
    fn overlay_panels_are_normal_focusable_windows_centered_on_the_active_monitor() {
        let surface = surface_of(SurfaceKind::OverlayPanel);

        assert_eq!(surface.window_kind(), WindowKind::Normal);
        assert_eq!(surface.placement, MonitorPlacement::center());
        assert!(surface.takes_focus());
        assert!(surface.resizable());
    }

    #[test]
    fn toasts_stay_fixed_and_resizable_surfaces_default_their_minimum_to_the_opening_size() {
        let opening = size(px(640.0), px(480.0));
        let toast = surface_of(SurfaceKind::Toast).size(opening);
        assert!(!toast.resizable());
        assert_eq!(toast.resize_min_size(), None);

        let panel = surface_of(SurfaceKind::Panel).size(opening);
        assert_eq!(panel.resize_min_size(), Some(opening));

        let floor = size(px(420.0), px(300.0));
        let chosen = surface_of(SurfaceKind::OverlayPanel)
            .size(opening)
            .min_size(floor);
        assert_eq!(chosen.resize_min_size(), Some(floor));
    }

    #[test]
    fn a_window_reopens_at_its_saved_size_only_once_the_user_sized_it() {
        let content = size(px(640.0), px(480.0));
        let min = size(px(420.0), px(300.0));
        let cases = [
            (
                None,
                false,
                RestoreSize::Content(content),
                "a toast never sized",
            ),
            (
                None,
                true,
                RestoreSize::Content(content),
                "a toast with a stray flag",
            ),
            (
                Some(min),
                false,
                RestoreSize::Content(content),
                "a panel the user never sized",
            ),
            (
                Some(min),
                true,
                RestoreSize::AtLeast(min),
                "a panel the user sized",
            ),
        ];
        for (min_size, user_sized, expected, note) in cases {
            assert_eq!(
                restore_size(content, min_size, user_sized),
                expected,
                "{note}"
            );
        }
    }

    #[test]
    fn a_drag_a_live_resize_or_an_outside_resize_claims_a_changed_viewport() {
        let declared = size(px(640.0), px(480.0));
        let dragged = size(px(700.0), px(520.0));
        let clamped = size(px(640.0), px(400.0));
        let rounded = size(px(640.5), px(480.0));
        let centred = size(px(907.0), px(541.0));
        let empty = size(px(0.0), px(0.0));
        let cases = [
            (
                true,
                false,
                false,
                false,
                dragged,
                true,
                "a frame drag that changed the size",
            ),
            (
                false,
                true,
                false,
                false,
                dragged,
                true,
                "a window manager resize the user drives",
            ),
            (
                false,
                true,
                false,
                false,
                size(px(900.0), px(700.0)),
                true,
                "an Explorer drag on its OS frame",
            ),
            (
                true,
                true,
                false,
                false,
                dragged,
                true,
                "a hand-off the window manager reports live",
            ),
            (
                false,
                false,
                true,
                false,
                centred,
                true,
                "window-actions centring the panel",
            ),
            (
                false,
                false,
                false,
                false,
                dragged,
                false,
                "a programmatic resize",
            ),
            (
                false,
                false,
                false,
                false,
                clamped,
                false,
                "a window manager clamp without evidence",
            ),
            (
                false,
                true,
                false,
                false,
                declared,
                false,
                "a live resize at the requested size",
            ),
            (
                false,
                false,
                true,
                false,
                declared,
                false,
                "an outside resize back to the declared size",
            ),
            (
                false,
                true,
                false,
                true,
                dragged,
                false,
                "a maximize during a live resize",
            ),
            (
                false,
                false,
                true,
                true,
                dragged,
                false,
                "window-actions maximizing the panel",
            ),
            (
                true,
                false,
                false,
                true,
                dragged,
                false,
                "a maximize after a drag",
            ),
            (
                true,
                false,
                false,
                false,
                rounded,
                false,
                "native rounding during a drag",
            ),
            (
                true,
                true,
                true,
                false,
                empty,
                false,
                "an unmapped viewport",
            ),
        ];
        for (user_sizing, live_resizing, outside, maximized, observed, expected, note) in cases {
            assert_eq!(
                takes_user_size(
                    user_sizing,
                    live_resizing,
                    outside,
                    maximized,
                    declared,
                    observed
                ),
                expected,
                "{note}"
            );
        }
    }

    #[test]
    fn only_a_size_change_the_surface_did_not_just_ask_for_comes_from_outside() {
        let before = size(px(1196.0), px(724.0));
        let centred = size(px(907.0), px(541.0));
        let asked = Instant::now();
        let cases = [
            (
                centred,
                None,
                asked,
                true,
                "window-actions centring with no request of the surface's",
            ),
            (
                centred,
                Some(asked),
                asked + Duration::from_secs(2),
                true,
                "window-actions centring long after the surface's last request",
            ),
            (
                centred,
                Some(asked),
                asked + Duration::from_millis(16),
                false,
                "the platform answering the surface's own request",
            ),
            (before, None, asked, false, "a move that keeps the size"),
            (
                size(px(1196.5), px(724.0)),
                None,
                asked,
                false,
                "native rounding",
            ),
        ];
        for (observed, requested_at, now, expected, note) in cases {
            assert_eq!(
                resized_outside(before, observed, requested_at, now),
                expected,
                "{note}"
            );
        }
    }

    fn shown_settings_panel(opening: gpui::Size<Pixels>) -> SurfaceDismisser {
        SurfaceDismisser::new(
            WindowChrome {
                retained: true,
                os_frame: true,
            },
            "Outside Resize Panel".into(),
            opening,
            Some(size(px(616.0), px(120.0))),
            Rc::new(Cell::new(true)),
            Rc::new(Cell::new(false)),
            None,
        )
    }

    #[test]
    fn window_actions_centring_a_shown_panel_becomes_its_user_size() {
        let opening = size(px(1196.0), px(724.0));
        let centred = size(px(907.0), px(541.0));
        let dismisser = shown_settings_panel(opening);
        let opened = Instant::now();

        dismisser
            .state
            .observe_bounds(opening, true, false, false, opened);
        assert!(!dismisser.user_sized(), "a move keeps the panel fitted");

        dismisser.state.observe_bounds(
            centred,
            true,
            false,
            false,
            opened + Duration::from_secs(3),
        );
        assert!(
            dismisser.user_sized(),
            "the panel must keep the size window-actions gave it"
        );
        assert_eq!(dismisser.window_size(), centred);
    }

    #[test]
    fn a_window_manager_growing_the_panel_to_a_raised_minimum_is_not_its_user_size() {
        let opening = size(px(1196.0), px(600.0));
        let grown = size(px(1196.0), px(640.0));
        let dismisser = shown_settings_panel(opening);

        assert!(dismisser.set_min_size(size(px(616.0), px(640.0))));
        let asked = dismisser
            .state
            .size_requested_at
            .get()
            .expect("raising the minimum is a size request of the panel's");
        dismisser.state.observe_bounds(
            grown,
            true,
            false,
            false,
            asked + Duration::from_millis(16),
        );
        assert!(!dismisser.user_sized());
    }

    #[test]
    fn the_panels_own_and_hidden_resizes_never_become_its_user_size() {
        let opening = size(px(1196.0), px(724.0));
        let fitted = size(px(1196.0), px(600.0));
        let clamped = size(px(1196.0), px(580.0));
        let dismisser = shown_settings_panel(opening);
        let state = &dismisser.state;
        let opened = Instant::now();

        state.observe_bounds(fitted, false, false, false, opened);
        assert!(!dismisser.user_sized(), "a resize while hidden");

        state.observe_bounds(fitted, true, false, false, opened + Duration::from_secs(1));
        assert!(
            !dismisser.user_sized(),
            "the first move after a hidden resize"
        );

        let asked = opened + Duration::from_secs(2);
        state.size_requested_at.set(Some(asked));
        state.observe_bounds(
            clamped,
            true,
            false,
            false,
            asked + Duration::from_millis(16),
        );
        assert!(
            !dismisser.user_sized(),
            "a window manager clamp answering the panel's own request"
        );

        state.observe_bounds(clamped, true, false, false, asked + Duration::from_secs(2));
        assert!(!dismisser.user_sized(), "a later move at the clamped size");
        assert_eq!(dismisser.window_size(), opening);
    }

    #[test]
    fn the_native_minimum_never_blocks_a_programmatic_shrink() {
        let min = size(px(640.0), px(480.0));
        assert_eq!(native_min_size(min, size(px(800.0), px(600.0))), min);
        assert_eq!(
            native_min_size(min, size(px(640.0), px(120.0))),
            size(px(640.0), px(120.0))
        );
    }

    #[test]
    fn reveal_requires_placement_layout_viewport_content_and_a_completed_frame() {
        let cases = [
            (false, false, false, false, false, false),
            (true, false, true, true, true, false),
            (true, true, false, true, true, false),
            (true, true, true, false, true, false),
            (true, true, true, true, false, false),
            (true, true, true, true, true, true),
        ];
        for (moved, layout_confirmed, viewport_ready, fresh_frame, content_rendered, expected) in
            cases
        {
            assert_eq!(
                RevealReadiness {
                    moved,
                    layout_confirmed,
                    viewport_ready,
                    fresh_frame,
                    content_rendered,
                }
                .ready(),
                expected,
                "moved={moved} layout_confirmed={layout_confirmed} viewport_ready={viewport_ready} fresh_frame={fresh_frame} content_rendered={content_rendered}"
            );
        }
    }

    #[test]
    fn reveal_wait_is_cancelled_when_the_surface_generation_changes() {
        let visible = Rc::new(Cell::new(false));
        let pending = Rc::new(Cell::new(true));
        let dismisser = SurfaceDismisser::new(
            WindowChrome {
                retained: true,
                os_frame: false,
            },
            "test".to_owned(),
            size(px(10.0), px(10.0)),
            Some(size(px(10.0), px(10.0))),
            visible,
            pending,
            None,
        );
        let generation = dismisser.state.generation.get();
        assert!(!reveal_cancelled(&dismisser.state, generation));
        dismisser.state.generation.set(generation.wrapping_add(1));
        assert!(reveal_cancelled(&dismisser.state, generation));
    }

    #[test]
    fn viewport_matching_accepts_native_rounding_only() {
        let expected = size(px(520.0), px(644.0));
        let cases = [
            ("exact", size(px(520.0), px(644.0)), true),
            ("one point taller", size(px(520.0), px(645.0)), true),
            ("one point narrower", size(px(519.0), px(644.0)), true),
            ("too tall", size(px(520.0), px(646.0)), false),
            ("too wide", size(px(522.0), px(644.0)), false),
        ];

        for (name, actual, matches) in cases {
            assert_eq!(
                super::platform::Platform::viewport_matches(actual, expected, 1.0),
                matches,
                "{name}"
            );
        }
    }

    #[test]
    fn state_restore_retries_an_unverified_restore_at_most_once() {
        assert!(state_restore_needs_retry(1, false));
        assert!(!state_restore_needs_retry(2, false));
        assert!(!state_restore_needs_retry(1, true));
        assert!(!state_restore_needs_retry(2, true));
        assert!(!state_restore_needs_retry(0, true));
    }

    #[test]
    fn surface_titles_use_the_base_when_free_and_a_suffix_only_on_collision() {
        let first = super::reserve_surface_title("Title Registry Panel");
        assert_eq!(first, "Title Registry Panel");

        let second = super::reserve_surface_title("Title Registry Panel");
        assert_eq!(second, "Title Registry Panel-1");

        let third = super::reserve_surface_title("Title Registry Panel");
        assert_eq!(third, "Title Registry Panel-2");

        super::release_surface_title(&first);
        super::release_surface_title(&second);
        super::release_surface_title(&third);
    }

    #[test]
    fn releasing_a_surface_title_frees_the_base_for_the_next_surface() {
        let held = super::reserve_surface_title("Title Release Panel");
        assert_eq!(held, "Title Release Panel");
        let fallback = super::reserve_surface_title("Title Release Panel");
        assert_eq!(fallback, "Title Release Panel-1");

        super::release_surface_title(&held);
        let reused = super::reserve_surface_title("Title Release Panel");
        assert_eq!(reused, "Title Release Panel");

        super::release_surface_title(&fallback);
        super::release_surface_title(&reused);
    }

    #[test]
    fn a_reserved_title_is_never_handed_out_twice() {
        let first = super::reserve_surface_title("Title Uniqueness Panel");
        let second = super::reserve_surface_title("Title Uniqueness Panel");
        assert_ne!(first, second);

        super::release_surface_title(&first);
        super::release_surface_title(&second);
    }

    #[gpui::test]
    fn an_os_close_request_runs_the_surface_dismiss(cx: &mut gpui::TestAppContext) {
        let dismisser = SurfaceDismisser::new(
            WindowChrome {
                retained: false,
                os_frame: true,
            },
            "Close Request Panel".into(),
            size(px(100.0), px(100.0)),
            None,
            Rc::new(Cell::new(true)),
            Rc::new(Cell::new(false)),
            None,
        );
        let closes = Rc::new(Cell::new(0));
        let counted = closes.clone();
        dismisser
            .state
            .close
            .replace(Some(Box::new(move |_| counted.set(counted.get() + 1))));
        let (_, window) = cx.add_window_view(|window, cx| {
            super::dismiss_on_close_request(window, dismisser.clone(), cx);
            gpui::EmptyView
        });

        assert!(
            !window.simulate_close(),
            "the platform must leave the window to the surface's dismiss"
        );
        window.run_until_parked();
        assert_eq!(closes.get(), 1);
    }
}
