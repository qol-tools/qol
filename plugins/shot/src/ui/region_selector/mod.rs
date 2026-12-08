use anyhow::Result;
use gpui::*;
use qol_gpui::text::TextStyled;
use qol_gpui::theme::TextStyle;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::capture::frozen_frame::FrozenFrame;
use crate::capture::geometry::rect_label;
use crate::capture::space::{self, CaptureKind, Level};
use crate::{Monitor, Rect};
use qol_gpui::dead_zone::{native_dead_zones, DeadZone};
use qol_gpui::placement::{intersect_bounds, monitor_at_point, project_bounds, MonitorPlacement};
use qol_gpui::selection_frame;
use qol_gpui::toast::{Toast, ToastLayout, ToastTone};
use qol_gpui::window_options::PopupWindowOptions;

mod platform;
mod targets;

pub(crate) use platform::{pre_create_selector, select_region, select_region_in_app};
pub(crate) use targets::SnapshotTargets;

const SELECTOR_TITLE: &str = "qol-shot-selector";
pub(crate) const SELECTOR_TITLE_PREFIX: &str = "qol-shot-selector-";
const SELECTOR_APP_ID: &str = "qol-tray-shot";
const LABEL_MIN_W: f32 = 180.0;
const LABEL_MIN_H: f32 = 80.0;
const CAPTURE_AREA_LABEL: &str = "Capture area";
const CHIP_W: f32 = 300.0;
const CHIP_H: f32 = 30.0;
const CHIP_TOP: f32 = qol_gpui::theme::SPACE_CELL;
const MIN_SELECTION_SIDE_PX: i32 = 12;
const CLICK_MAX_HOLD: Duration = Duration::from_millis(200);
static SELECTOR_SEQ: AtomicU64 = AtomicU64::new(0);
pub type RectMapper = Rc<dyn Fn(Rect) -> Option<Rect>>;

pub trait ActiveBounds {
    fn active_bounds(&self) -> Option<Bounds<Pixels>>;
}

pub type ActiveBoundsSource = Rc<dyn ActiveBounds>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DetectedTargetRole {
    pub(crate) is_window: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetectedTarget {
    pub(crate) rect: Rect,
    pub(crate) role: DetectedTargetRole,
}

impl DetectedTarget {
    pub fn rect(self) -> Rect {
        self.rect
    }

    fn guide_title(self) -> &'static str {
        if self.role.is_window {
            return "Detected window";
        }
        "Full monitor"
    }
}

pub trait HoverTarget {
    fn target_at(&self, point: Point<Pixels>) -> Option<DetectedTarget>;
}

pub type HoverTargetSource = Rc<dyn HoverTarget>;

pub trait GlobalPointer {
    fn position(&self) -> Option<Point<Pixels>>;
    fn primary_button_down(&self) -> bool;
}

pub type GlobalPointerSource = Rc<dyn GlobalPointer>;
pub type CancelSignalSource = Rc<dyn Fn() -> bool>;
pub type SelectorReveal = Rc<dyn Fn(String)>;

#[derive(Clone)]
pub struct SelectorWindowSources {
    pub map_rect: RectMapper,
    pub global_pointer: Option<GlobalPointerSource>,
    pub cancel_signal: Option<CancelSignalSource>,
    pub active_bounds: Option<ActiveBoundsSource>,
    pub hover_target: Option<HoverTargetSource>,
    pub frozen_frame: Option<FrozenFrame>,
}

pub struct SelectorWindowOptions {
    pub display_id: Option<DisplayId>,
    pub placement: Option<Bounds<Pixels>>,
    pub kind: WindowKind,
    pub decorations: WindowDecorations,
    pub focus: bool,
}

pub struct SelectorWindow {
    pub(crate) title: String,
    pub(crate) bounds: Bounds<Pixels>,
    placement: Bounds<Pixels>,
    pub(crate) monitor_bounds: Vec<Bounds<Pixels>>,
    pub(crate) active_bounds: Option<Bounds<Pixels>>,
    pub(crate) default_target: Option<DetectedTarget>,
    display_id: Option<DisplayId>,
    kind: WindowKind,
    decorations: WindowDecorations,
    focus: bool,
    pub(crate) sources: SelectorWindowSources,
}

impl SelectorWindow {
    pub fn new(
        bounds: Bounds<Pixels>,
        monitor_bounds: Vec<Bounds<Pixels>>,
        active_bounds: Option<Bounds<Pixels>>,
        default_target: Option<DetectedTarget>,
        options: SelectorWindowOptions,
        sources: SelectorWindowSources,
    ) -> Self {
        Self {
            title: selector_title(),
            bounds,
            placement: options.placement.unwrap_or(bounds),
            monitor_bounds,
            active_bounds,
            default_target,
            display_id: options.display_id,
            kind: options.kind,
            decorations: options.decorations,
            focus: options.focus,
            sources,
        }
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    fn options(&self) -> WindowOptions {
        PopupWindowOptions::new()
            .bounds(self.placement)
            .decorations(self.decorations)
            .kind(self.kind)
            .focus(self.focus)
            .movable(false)
            .resizable(false)
            .minimizable(false)
            .display_id(self.display_id)
            .app_id(SELECTOR_APP_ID)
            .build()
    }
}

pub fn select_region_blocking_with<F>(open_selector: F) -> Result<Option<Rect>>
where
    F: FnOnce(mpsc::Sender<Option<Rect>>, &mut App) + 'static,
{
    let (tx, rx) = mpsc::channel();
    Application::new().run(move |cx: &mut App| {
        qol_gpui::fonts::install(cx);
        qol_gpui::platform::set_accessory_policy();
        open_selector(tx, cx);
    });
    Ok(rx.recv().ok().flatten())
}

pub fn open_all(
    tx: mpsc::Sender<Option<Rect>>,
    quit_on_finish: bool,
    selectors: Vec<SelectorWindow>,
    kind: CaptureKind,
    cx: &mut App,
) -> bool {
    let selector_count = selectors.len();
    let active_bounds = selectors.iter().find_map(|selector| selector.active_bounds);
    let default_target = selectors
        .iter()
        .find_map(|selector| selector.default_target);
    let monitor_bounds = selectors
        .iter()
        .flat_map(|selector| selector.monitor_bounds.iter().copied())
        .fold(Vec::new(), |mut monitors, bounds| {
            if !monitors.contains(&bounds) {
                monitors.push(bounds);
            }
            monitors
        });
    let titles = selectors
        .iter()
        .map(|selector| selector.title.clone())
        .collect::<Vec<_>>();
    let state = Rc::new(RefCell::new(SelectionState::new(
        tx,
        active_bounds,
        default_target,
        monitor_bounds,
        titles,
        kind,
    )));
    let mut handles = Vec::new();
    for selector in selectors {
        let Some(handle) = open_window(selector, state.clone(), quit_on_finish, false, true, cx)
        else {
            continue;
        };
        handles.push(handle);
    }
    if handles.is_empty() {
        qol_runtime::probe!("SHOT_SELECT_OPEN", "selectors={selector_count} result=none");
        return false;
    }
    qol_runtime::probe!(
        "SHOT_SELECT_OPEN",
        "selectors={selector_count} windows={} result=ok",
        handles.len()
    );
    state.borrow_mut().handles = handles.clone();
    for handle in handles.iter().cloned() {
        let _ = handle.update(cx, |view, _window, _cx| view.handle = Some(handle));
    }
    if let Some(handle) = handles.first().cloned() {
        let _ = handle.update(cx, |view, window, cx| {
            view.start_active_monitor_poll(window, cx)
        });
    }
    true
}

pub(crate) fn open_window(
    selector: SelectorWindow,
    state: Rc<RefCell<SelectionState>>,
    quit_on_finish: bool,
    reusable: bool,
    show: bool,
    cx: &mut App,
) -> Option<WindowHandle<RegionSelector>> {
    let mut options = selector.options();
    options.show = show;
    options.focus = show && selector.focus;
    let focus = options.focus;
    let window_bounds = selector.bounds;
    let sources = selector.sources;
    let window_title = selector.title;
    cx.open_window(options, move |window, cx| {
        window.set_window_title(&window_title);
        qol_runtime::probe!("SHOT_SELECT_WINDOW", "title={window_title} state=open");
        state.borrow_mut().record_display(
            rect_from_bounds(window_bounds),
            window.scale_factor() as f64,
        );
        let view = cx.new(|cx| {
            RegionSelector::new(
                state,
                window_title.clone(),
                quit_on_finish,
                window_bounds,
                sources,
                reusable,
                cx,
            )
        });
        if show && focus {
            window.focus(&view.focus_handle(cx));
            window.activate_window();
        }
        view
    })
    .ok()
}

pub fn bounds_from_monitor(bounds: Monitor) -> Bounds<Pixels> {
    Bounds::new(
        point(px(bounds.x as f32), px(bounds.y as f32)),
        size(px(bounds.w as f32), px(bounds.h as f32)),
    )
}

pub fn fallback_bounds() -> Bounds<Pixels> {
    Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)))
}

fn selector_title() -> String {
    let seq = SELECTOR_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{seq}", SELECTOR_TITLE, std::process::id())
}

#[derive(Clone, Copy)]
struct ChipModel {
    kind: CaptureKind,
    free_bytes: u64,
    fps: u32,
    audio: bool,
    quality: space::Quality,
}

impl ChipModel {
    fn load(kind: CaptureKind) -> Self {
        let config = crate::config::load();
        let free_bytes = qol_platform::launch_working_dir()
            .or_else(|| Some(std::env::temp_dir()))
            .and_then(|dir| qol_platform::disk_space(&dir).ok())
            .map(|space| space.available)
            .unwrap_or(0);
        Self {
            kind,
            free_bytes,
            fps: config.video.framerate,
            audio: config.audio.enabled,
            quality: space::Quality::from_crf(config.video.crf),
        }
    }

    fn estimate_for(&self, pixels: u64) -> space::Estimate {
        space::estimate(&space::Capture::Video {
            pixels,
            fps: self.fps,
            audio: self.audio,
            quality: self.quality,
        })
    }
}

pub(crate) struct SelectionState {
    tx: Option<mpsc::Sender<Option<Rect>>>,
    active_bounds: Option<Bounds<Pixels>>,
    default_target: Option<DetectedTarget>,
    monitor_bounds: Vec<Bounds<Pixels>>,
    titles: Vec<String>,
    drag_start: Option<Point<Pixels>>,
    drag_current: Option<Point<Pixels>>,
    pressed_at: Option<Instant>,
    pointer_offset: Option<Point<Pixels>>,
    pub(crate) handles: Vec<WindowHandle<RegionSelector>>,
    polling: bool,
    active_monitor_polling: bool,
    chip: ChipModel,
    displays: Vec<space::DisplayScale>,
}

impl SelectionState {
    pub(crate) fn new(
        tx: mpsc::Sender<Option<Rect>>,
        active_bounds: Option<Bounds<Pixels>>,
        default_target: Option<DetectedTarget>,
        monitor_bounds: Vec<Bounds<Pixels>>,
        titles: Vec<String>,
        kind: CaptureKind,
    ) -> Self {
        Self {
            tx: Some(tx),
            active_bounds,
            default_target,
            monitor_bounds,
            titles,
            drag_start: None,
            drag_current: None,
            pressed_at: None,
            pointer_offset: None,
            handles: Vec::new(),
            polling: false,
            active_monitor_polling: false,
            chip: ChipModel::load(kind),
            displays: Vec::new(),
        }
    }

    fn shows_overlays(&self) -> bool {
        self.drag_start.is_none()
    }

    pub(crate) fn record_display(&mut self, bounds: Rect, scale: f64) {
        if self.displays.iter().any(|display| display.bounds == bounds) {
            return;
        }
        self.displays.push(space::DisplayScale { bounds, scale });
    }

    fn set_active_bounds(&mut self, bounds: Bounds<Pixels>) -> bool {
        if self.active_bounds == Some(bounds) {
            return false;
        }
        self.active_bounds = Some(bounds);
        true
    }

    fn set_active_bounds_for_point(&mut self, point: Point<Pixels>) -> bool {
        let Some(bounds) = monitor_at_point(&self.monitor_bounds, point) else {
            return false;
        };
        self.set_active_bounds(bounds)
    }

    fn hover_target_at(&mut self, source: &dyn HoverTarget, position: Point<Pixels>) -> bool {
        if self.drag_start.is_some() {
            return false;
        }
        let target = source.target_at(position);
        let changed = self.set_default_target(target);
        if changed {
            trace_hover_target(target);
        }
        changed
    }

    fn set_default_target(&mut self, target: Option<DetectedTarget>) -> bool {
        if self.default_target == target {
            return false;
        }
        self.default_target = target;
        true
    }

    fn resync_active_bounds(
        &mut self,
        pointer: Option<Point<Pixels>>,
        active_bounds: Option<Bounds<Pixels>>,
    ) -> bool {
        if let Some(current) = self.drag_current {
            return self.set_active_bounds_for_point(current);
        }
        if let Some(bounds) = active_bounds {
            return self.set_active_bounds(bounds);
        }
        let Some(position) = pointer else {
            return false;
        };
        self.set_active_bounds_for_point(position)
    }

    fn apply_gpui_drag(&mut self, position: Point<Pixels>) -> bool {
        if self.polling {
            return false;
        }
        if self.drag_start.is_none() {
            return false;
        }
        self.drag_current = Some(position);
        true
    }

    fn drag_in_progress(&self) -> bool {
        self.tx.is_some() && self.drag_start.is_some()
    }

    fn held(&self, now: Instant) -> Option<Duration> {
        self.pressed_at
            .map(|pressed| now.saturating_duration_since(pressed))
    }

    fn follow_global_pointer(&mut self, tracked: Point<Pixels>) -> bool {
        if !self.drag_in_progress() || self.drag_current == Some(tracked) {
            return false;
        }
        self.drag_current = Some(tracked);
        self.set_active_bounds_for_point(tracked);
        true
    }
}

enum SelectorPollResult {
    Continue,
    Stop,
    Finish {
        handles: Vec<WindowHandle<RegionSelector>>,
        completion: SelectionCompletion,
        retain_windows: bool,
    },
}

struct SelectionCompletion {
    tx: mpsc::Sender<Option<Rect>>,
    rect: Option<Rect>,
    quit_on_finish: bool,
    frozen_capture: bool,
}

impl SelectionCompletion {
    fn skips_hide_barrier(&self) -> bool {
        self.rect.is_some() && self.frozen_capture && !self.quit_on_finish
    }

    fn finish(self, cx: &mut App) {
        let quit_on_finish = self.quit_on_finish;
        let sent = self.tx.send(self.rect).is_ok();
        qol_runtime::probe!(
            "SHOT_SELECT_COMPLETE",
            "sent={sent} quit_on_finish={quit_on_finish}"
        );
        if quit_on_finish {
            cx.quit();
        }
    }
}

pub(crate) struct RegionSelector {
    pub(crate) state: Rc<RefCell<SelectionState>>,
    pub(crate) handle: Option<WindowHandle<RegionSelector>>,
    pub(crate) title: String,
    pub(crate) quit_on_finish: bool,
    pub(crate) window_bounds: Bounds<Pixels>,
    pub(crate) map_rect: RectMapper,
    pub(crate) global_pointer: Option<GlobalPointerSource>,
    pub(crate) cancel_signal: Option<CancelSignalSource>,
    pub(crate) active_bounds: Option<ActiveBoundsSource>,
    pub(crate) hover_target: Option<HoverTargetSource>,
    pub(crate) frozen_image: Option<Arc<RenderImage>>,
    focus_handle: FocusHandle,
    reusable: bool,
    pub(crate) reveal_generation: u64,
    pub(crate) scheduled_reveal_generation: Option<u64>,
    pub(crate) pending_reveal: Option<SelectorReveal>,
    drawn_generation: Option<u64>,
}

impl RegionSelector {
    fn new(
        state: Rc<RefCell<SelectionState>>,
        title: String,
        quit_on_finish: bool,
        window_bounds: Bounds<Pixels>,
        sources: SelectorWindowSources,
        reusable: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        qol_runtime::probe!("SHOT_SELECT_START", "path=gpui");
        let image_started = std::time::Instant::now();
        let frozen_image = sources
            .frozen_frame
            .as_ref()
            .and_then(|frame| frame.render_image(rect_from_bounds(window_bounds)));
        qol_runtime::probe!(
            "SHOT_FREEZE_IMAGE",
            "ms={} ready={}",
            image_started.elapsed().as_millis(),
            frozen_image.is_some()
        );
        Self {
            state,
            handle: None,
            title,
            quit_on_finish,
            window_bounds,
            map_rect: sources.map_rect,
            global_pointer: sources.global_pointer,
            cancel_signal: sources.cancel_signal,
            active_bounds: sources.active_bounds,
            hover_target: sources.hover_target,
            frozen_image,
            focus_handle: cx.focus_handle(),
            reusable,
            reveal_generation: 0,
            scheduled_reveal_generation: None,
            pending_reveal: None,
            drawn_generation: None,
        }
    }

    pub(crate) fn schedule_reveal_after_present(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::platform::mark_reveal_requested(&self.title);
        let generation = self.reveal_generation;
        if self.pending_reveal.is_none() || self.scheduled_reveal_generation == Some(generation) {
            return;
        }
        self.scheduled_reveal_generation = Some(generation);
        qol_runtime::probe!(
            "SHOT_SELECT_REVEAL",
            "title={} generation={generation} state=scheduled",
            self.title
        );
        if qol_gpui::popup_window::visible_windows_by_title_prefix(&self.title) > 0 {
            cx.on_next_frame(window, move |view, _window, _cx| {
                view.reveal_presented_generation(generation);
            });
            return;
        }
        qol_runtime::probe!(
            "SHOT_SELECT_REVEAL",
            "title={} generation={generation} state=parked-mapped",
            self.title
        );
        if super::schedule_parked_reveal(&self.title, cx) {
            cx.on_next_frame(window, move |view, _window, _cx| {
                view.reveal_presented_generation(generation);
            });
            return;
        }
        qol_runtime::probe!(
            "SHOT_SELECT_REVEAL",
            "title={} generation={generation} state=parked-deferred",
            self.title
        );
        cx.spawn(async move |this, cx| {
            let _ = cx.update(|cx| {
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, _cx| view.reveal_presented_generation(generation));
                }
            });
        })
        .detach();
    }

    fn reveal_presented_generation(&mut self, generation: u64) {
        if generation != self.reveal_generation {
            qol_runtime::probe!(
                "SHOT_SELECT_REVEAL",
                "title={} generation={generation} current={} state=stale",
                self.title,
                self.reveal_generation
            );
            return;
        }
        self.scheduled_reveal_generation = None;
        let Some(reveal) = self.pending_reveal.take() else {
            return;
        };
        qol_runtime::probe!(
            "SHOT_SELECT_REVEAL",
            "title={} generation={generation} state=presented",
            self.title
        );
        reveal(self.title.clone());
        self.mark_drawn();
    }

    fn mark_drawn(&mut self) {
        if self.drawn_generation == Some(self.reveal_generation) {
            return;
        }
        self.drawn_generation = Some(self.reveal_generation);
        crate::capture::flow::selector_drawn(self.state.borrow().chip.kind);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.global_point(event.position);
        let cg = self
            .global_pointer
            .as_ref()
            .and_then(|pointer| pointer.position());
        {
            let mut state = self.state.borrow_mut();
            state.drag_start = Some(position);
            state.drag_current = Some(position);
            state.pressed_at = Some(Instant::now());
            state.pointer_offset = cg.map(|cg| point(cg.x - position.x, cg.y - position.y));
            state.set_active_bounds_for_point(position);
        }
        let monitor = self.state.borrow().active_bounds;
        let guide = self.guide_bounds();
        trace_drag_anchor(&self.title, event.position, position, cg, monitor, guide);
        self.notify_all(cx);
        self.start_global_drag(window, cx);
    }

    fn follow_pointer_each_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pointer) = self.global_pointer.clone() else {
            return;
        };
        let this = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = this.update(cx, |view, cx| {
                let result = view.apply_global_pointer_sample(
                    pointer.position(),
                    pointer.primary_button_down(),
                    cx,
                );
                if matches!(result, SelectorPollResult::Continue) {
                    cx.notify();
                    view.follow_pointer_each_frame(window, cx);
                } else {
                    settle_pointer_poll(result, cx);
                }
            });
        });
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = self.global_point(event.position);
        if event.dragging() {
            if self.state.borrow_mut().apply_gpui_drag(position) {
                self.notify_all(cx);
            }
            return;
        }
        let hover_changed = self.sync_hover_target(position);
        let active_bounds = self.active_bounds_sample();
        let resynced = self
            .state
            .borrow_mut()
            .resync_active_bounds(Some(position), active_bounds);
        if hover_changed || resynced {
            self.notify_all(cx);
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.release_point(event.position);
        {
            let mut state = self.state.borrow_mut();
            state.drag_current = Some(end);
            state.set_active_bounds_for_point(end);
        }
        let rect = self.released_capture_rect("event", Some(end));
        self.finish(rect, window, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" | "esc" => self.finish(None, window, cx),
            _ => {}
        }
    }

    fn finish(&mut self, rect: Option<Rect>, window: &mut Window, cx: &mut Context<Self>) {
        let completion = self.take_completion(rect);
        self.hide_window_before_remove(window);
        self.hide_all_before_remove();
        crate::ui::release_image(self.frozen_image.take(), window);
        if !self.reusable {
            self.remove_peer_windows(cx);
            window.remove_window();
        }
        if let Some(completion) = completion {
            schedule_completion(completion, cx);
        }
    }

    fn start_global_drag(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.global_pointer.is_none() {
            return;
        }
        {
            let mut state = self.state.borrow_mut();
            if state.polling {
                return;
            }
            state.polling = true;
        }
        self.follow_pointer_each_frame(window, cx);
    }

    pub(crate) fn start_active_monitor_poll(&self, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if state.active_monitor_polling {
                return;
            }
            state.active_monitor_polling = true;
        }
        self.poll_active_monitor_each_frame(window, cx);
    }

    fn poll_active_monitor_each_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = this.update(cx, |view, cx| {
                let result = view.apply_active_monitor_poll(cx);
                if matches!(result, SelectorPollResult::Continue) {
                    view.poll_active_monitor_each_frame(window, cx);
                } else {
                    settle_pointer_poll(result, cx);
                }
            });
        });
    }

    fn apply_active_monitor_poll(&mut self, cx: &mut Context<Self>) -> SelectorPollResult {
        if self.state.borrow().tx.is_none() {
            self.state.borrow_mut().active_monitor_polling = false;
            return SelectorPollResult::Stop;
        }
        if self.cancel_signal.as_ref().is_some_and(|cancel| cancel()) {
            self.state.borrow_mut().active_monitor_polling = false;
            qol_runtime::probe!("SHOT_SELECT_CANCEL_INPUT", "source=global-escape");
            return self.finish_from_poll(None);
        }
        if self.global_pointer.is_some() && self.state.borrow().drag_in_progress() {
            let step = hover_poll_during_drag(self.cancel_signal.is_some());
            if matches!(step, SelectorPollResult::Stop) {
                self.state.borrow_mut().active_monitor_polling = false;
            }
            return step;
        }
        let hover_changed = self.sync_hover_target_from_pointer();
        if self.sync_active_bounds_for_render() || hover_changed {
            self.notify_all(cx);
        }
        SelectorPollResult::Continue
    }

    fn sync_hover_target_from_pointer(&self) -> bool {
        self.global_pointer
            .as_ref()
            .and_then(|pointer| pointer.position())
            .is_some_and(|position| self.sync_hover_target(position))
    }

    fn sync_hover_target(&self, position: Point<Pixels>) -> bool {
        self.hover_target.as_ref().is_some_and(|source| {
            self.state
                .borrow_mut()
                .hover_target_at(source.as_ref(), position)
        })
    }

    fn apply_global_pointer_sample(
        &mut self,
        position: Option<Point<Pixels>>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) -> SelectorPollResult {
        if self.state.borrow().tx.is_none() {
            self.state.borrow_mut().polling = false;
            return SelectorPollResult::Stop;
        }
        if self.state.borrow().drag_start.is_none() {
            self.state.borrow_mut().polling = false;
            return SelectorPollResult::Stop;
        }
        let tracked = position.map(|cg| self.tracked_point(cg));
        let moved =
            tracked.is_some_and(|tracked| self.state.borrow_mut().follow_global_pointer(tracked));
        if moved {
            self.notify_all(cx);
        }
        if pressed {
            return SelectorPollResult::Continue;
        }
        let rect = self.released_capture_rect("global", tracked);
        self.finish_from_poll(rect)
    }

    fn tracked_point(&self, global: Point<Pixels>) -> Point<Pixels> {
        local_from_global(global, self.state.borrow().pointer_offset)
    }

    fn release_point(&self, fallback_local: Point<Pixels>) -> Point<Pixels> {
        self.global_pointer
            .as_ref()
            .and_then(|pointer| pointer.position())
            .map(|cg| self.tracked_point(cg))
            .unwrap_or_else(|| self.global_point(fallback_local))
    }

    fn capture_rect(&self, raw: Option<Rect>) -> Option<Rect> {
        let offset = self.state.borrow().pointer_offset;
        raw.map(|rect| shift_rect(rect, offset))
            .and_then(|rect| (self.map_rect)(rect))
    }

    fn resolved_capture_rect(&self, raw: Option<Rect>) -> Option<Rect> {
        if raw.is_some() {
            return self.capture_rect(raw);
        }
        self.state.borrow().default_target.map(DetectedTarget::rect)
    }

    fn released_capture_rect(
        &self,
        source: &'static str,
        end: Option<Point<Pixels>>,
    ) -> Option<Rect> {
        let held = self.state.borrow().held(Instant::now());
        let raw = self.released_raw_rect(end, held);
        let rect = self.resolved_capture_rect(raw);
        trace_selection_release(source, raw, rect, held);
        rect
    }

    fn released_raw_rect(
        &self,
        end: Option<Point<Pixels>>,
        held: Option<Duration>,
    ) -> Option<Rect> {
        let state = self.state.borrow();
        let end = end.or(state.drag_current)?;
        let start = state.drag_start?;
        trace_drag_rect(start, end);
        released_rect(start, end, held)
    }

    fn finish_from_poll(&mut self, rect: Option<Rect>) -> SelectorPollResult {
        let Some(completion) = self.take_completion(rect) else {
            return SelectorPollResult::Stop;
        };
        self.hide_all_before_remove();
        SelectorPollResult::Finish {
            handles: self.state.borrow().handles.clone(),
            completion,
            retain_windows: self.reusable,
        }
    }

    fn take_completion(&mut self, rect: Option<Rect>) -> Option<SelectionCompletion> {
        let tx = {
            let mut state = self.state.borrow_mut();
            state.polling = false;
            state.tx.take()
        }?;
        match rect {
            Some(rect) => {
                qol_runtime::probe!("SHOT_SELECT_DONE", "path=gpui raw={}x{}", rect.w, rect.h)
            }
            None => qol_runtime::probe!("SHOT_SELECT_CANCEL", "path=gpui"),
        }
        Some(SelectionCompletion {
            tx,
            rect,
            quit_on_finish: self.quit_on_finish,
            frozen_capture: self.frozen_image.is_some(),
        })
    }

    fn remove_peer_windows(&self, cx: &mut Context<Self>) {
        let Some(handle) = self.handle else {
            return;
        };
        let handles = self.state.borrow().handles.clone();
        for peer in handles {
            if peer == handle {
                continue;
            }
            let _ = peer.update(cx, |view, window, _cx| {
                view.hide_window_before_remove(window);
                window.remove_window();
            });
        }
    }

    fn hide_all_before_remove(&self) {
        let _reason = qol_gpui::popup_window::reason_scope("shot-selector-finish");
        let titles = self.state.borrow().titles.clone();
        qol_runtime::probe!(
            "SHOT_SELECT_HIDE_ALL",
            "titles={} prefix={SELECTOR_TITLE_PREFIX}",
            titles.len()
        );
        for title in titles {
            let hidden = qol_gpui::popup_window::hide_invisible(&title);
            qol_runtime::probe!(
                "SHOT_SELECT_WINDOW",
                "title={title} state=hide-before-remove hidden={hidden}"
            );
        }
        let hidden_by_prefix =
            qol_gpui::popup_window::hide_windows_by_title_prefix(SELECTOR_TITLE_PREFIX);
        qol_runtime::probe!(
            "SHOT_SELECT_HIDE_ALL",
            "prefix={SELECTOR_TITLE_PREFIX} hidden_by_prefix={hidden_by_prefix}"
        );
    }

    fn hide_window_before_remove(&self, window: &mut Window) -> bool {
        let _reason = qol_gpui::popup_window::reason_scope("shot-selector-finish");
        let hidden = qol_gpui::popup_window::hide_for_capture(&self.title, window);
        qol_runtime::probe!(
            "SHOT_SELECT_WINDOW",
            "title={} state=hide-handle hidden={hidden}",
            self.title
        );
        hidden
    }

    fn guide_title(&self) -> &'static str {
        self.state
            .borrow()
            .default_target
            .map(DetectedTarget::guide_title)
            .unwrap_or("No window detected")
    }

    fn guide_subtitle(&self) -> &'static str {
        if self.state.borrow().default_target.is_some() {
            return "Click to capture or drag to select area";
        }
        "Drag to select area or press Esc to cancel"
    }

    fn selection_bounds(&self) -> Option<Bounds<Pixels>> {
        let state = self.state.borrow();
        selection_global_rect(&state)
            .and_then(|selection| selection_bounds_in_window(selection, self.window_bounds))
    }

    fn guide_bounds(&self) -> Option<Bounds<Pixels>> {
        let monitor = self
            .state
            .borrow()
            .active_bounds
            .unwrap_or(self.window_bounds);
        let zones = native_dead_zones(monitor);
        ToastLayout::status().placement().projected_bounds(
            top_stack_area(monitor, zones.zones()),
            ToastLayout::status().size(),
            self.window_bounds,
            zones.zones(),
        )
    }

    fn chip_bounds(&self) -> Option<Bounds<Pixels>> {
        let monitor = self.state.borrow().active_bounds?;
        let zones = native_dead_zones(monitor);
        MonitorPlacement::top_center(CHIP_TOP).projected_bounds(
            monitor,
            size(px(CHIP_W), px(CHIP_H)),
            self.window_bounds,
            zones.zones(),
        )
    }

    fn chip_status(&self) -> (String, Level) {
        let state = self.state.borrow();
        let chip = state.chip;
        let label = kind_label(chip.kind);
        let free = qol_gpui::format_bytes(chip.free_bytes);
        let estimate = capture_estimate(chip, selection_global_rect(&state), &state.displays);
        let headroom = space::headroom(&estimate, chip.free_bytes);
        let text = match headroom.seconds {
            Some(seconds) => format!("{label} · {free} free · ~{}", format_duration(seconds)),
            None => format!("{label} · {free} free"),
        };
        (text, headroom.level)
    }

    fn global_point(&self, local: Point<Pixels>) -> Point<Pixels> {
        let window_origin = self.window_bounds.origin;
        point(window_origin.x + local.x, window_origin.y + local.y)
    }

    fn sync_active_bounds_for_render(&self) -> bool {
        let pointer = self
            .global_pointer
            .as_ref()
            .and_then(|pointer| pointer.position())
            .map(|cg| self.tracked_point(cg));
        self.state
            .borrow_mut()
            .resync_active_bounds(pointer, self.active_bounds_sample())
    }

    fn active_bounds_sample(&self) -> Option<Bounds<Pixels>> {
        self.active_bounds
            .as_ref()
            .and_then(|active_bounds| active_bounds.active_bounds())
    }

    fn selection_label_title(&self) -> &'static str {
        let state = self.state.borrow();
        if manual_selection_global_rect(&state).is_some() {
            return CAPTURE_AREA_LABEL;
        }
        state
            .default_target
            .map(DetectedTarget::guide_title)
            .unwrap_or(CAPTURE_AREA_LABEL)
    }

    fn notify_all(&self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(handle) = self.handle else {
            return;
        };
        let handles = self.state.borrow().handles.clone();
        for peer in handles {
            if peer == handle {
                continue;
            }
            let _ = peer.update(cx, |_view, _window, cx| cx.notify());
        }
    }
}

fn hover_poll_during_drag(watches_cancel: bool) -> SelectorPollResult {
    if watches_cancel {
        return SelectorPollResult::Continue;
    }
    SelectorPollResult::Stop
}

fn top_stack_area(monitor: Bounds<Pixels>, zones: &[DeadZone]) -> Bounds<Pixels> {
    MonitorPlacement::top_center(CHIP_TOP).clear_area(monitor, size(px(CHIP_W), px(CHIP_H)), zones)
}

fn schedule_completion(completion: SelectionCompletion, cx: &mut Context<RegionSelector>) {
    cx.spawn(
        move |_this: WeakEntity<RegionSelector>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                finish_after_selector_hide(completion, &mut cx).await;
            }
        },
    )
    .detach();
}

async fn finish_after_selector_hide(completion: SelectionCompletion, cx: &mut AsyncApp) {
    if completion.skips_hide_barrier() {
        qol_runtime::probe!(
            "SHOT_SELECT_BARRIER",
            "result=skipped reason=frozen-capture"
        );
    } else {
        wait_for_selector_hide_barrier(cx).await;
    }
    let _ = cx.update(move |cx| cx.defer(move |cx| completion.finish(cx)));
}

fn settle_pointer_poll(result: SelectorPollResult, cx: &mut Context<RegionSelector>) {
    if matches!(
        result,
        SelectorPollResult::Continue | SelectorPollResult::Stop
    ) {
        return;
    }
    cx.spawn(
        move |_this: WeakEntity<RegionSelector>, cx: &mut AsyncApp| {
            let mut cx = cx.clone();
            async move {
                continue_selector_poll(result, &mut cx).await;
            }
        },
    )
    .detach();
}

async fn continue_selector_poll(result: SelectorPollResult, cx: &mut AsyncApp) -> bool {
    match result {
        SelectorPollResult::Continue => true,
        SelectorPollResult::Stop => false,
        SelectorPollResult::Finish {
            handles,
            completion,
            retain_windows,
        } => {
            for handle in handles {
                let _ = handle.update(cx, |view, window, _cx| {
                    view.hide_window_before_remove(window);
                    crate::ui::release_image(view.frozen_image.take(), window);
                    if !retain_windows {
                        window.remove_window();
                    }
                });
            }
            finish_after_selector_hide(completion, cx).await;
            false
        }
    }
}

async fn wait_for_selector_hide_barrier(cx: &mut AsyncApp) {
    let barrier = qol_gpui::popup_window::wait_for_hidden_windows(cx, SELECTOR_TITLE_PREFIX).await;
    qol_runtime::probe!(
        "SHOT_SELECT_BARRIER",
        "result={} visible={} samples={} ms={}",
        if barrier.cleared { "clear" } else { "timeout" },
        barrier.visible,
        barrier.clear_samples,
        barrier.elapsed.as_millis()
    );
}

impl Focusable for RegionSelector {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RegionSelector {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        qol_gpui::kit::enter_window(qol_gpui::kit::WindowLook::Live);
        self.schedule_reveal_after_present(window, cx);
        if self.pending_reveal.is_none() {
            self.mark_drawn();
        }
        let overlays = self.state.borrow().shows_overlays();
        let guide_bounds = self.guide_bounds().filter(|_| overlays);
        let selection = self.selection_bounds();
        let mut root = div()
            .text(TextStyle::Value)
            .id("shot-region-selector")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .cursor(CursorStyle::Crosshair)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up));

        if let Some(image) = &self.frozen_image {
            root = root.child(
                img(image.clone())
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(self.window_bounds.size.width)
                    .h(self.window_bounds.size.height),
            );
        }

        for bounds in backdrop_segments(self.window_bounds.size, selection) {
            root = root.child(backdrop_segment(bounds));
        }

        if let Some(bounds) = guide_bounds {
            let guide = Toast::new(
                self.guide_title(),
                self.guide_subtitle(),
                ToastLayout::status(),
            )
            .tone(ToastTone::Info)
            .mark(qol_gpui::theme::Mark::Shot);
            root = root.child(guide.positioned(bounds));
        }

        if let Some(bounds) = selection {
            root = root.child(selection_frame::frame(bounds));
            if guide_bounds.is_some()
                && bounds.size.width >= px(LABEL_MIN_W)
                && bounds.size.height >= px(LABEL_MIN_H)
            {
                root = root.child(
                    selection_frame::Label::new(self.selection_label_title()).centered_in(bounds),
                );
            }
        }

        if let Some(bounds) = self.chip_bounds().filter(|_| overlays) {
            let (text, level) = self.chip_status();
            root = root.child(chip_element(bounds, text, level));
        }

        root
    }
}

fn trace_hover_target(target: Option<DetectedTarget>) {
    #[cfg(debug_assertions)]
    {
        let target = target
            .map(|target| {
                let role = if target.role.is_window {
                    "window"
                } else {
                    "monitor"
                };
                format!("{role}:{}", rect_label(target.rect))
            })
            .unwrap_or_else(|| "none".to_string());
        qol_runtime::probe!("SHOT_SELECT_TARGET", "hover={target}");
    }
    #[cfg(not(debug_assertions))]
    let _ = target;
}

#[cfg(debug_assertions)]
fn fmt_pt(p: Point<Pixels>) -> String {
    format!("{},{}", f32::from(p.x) as i32, f32::from(p.y) as i32)
}

#[cfg(debug_assertions)]
fn fmt_bounds(bounds: Bounds<Pixels>) -> String {
    format!(
        "{}x{}+{},{}",
        f32::from(bounds.size.width) as i32,
        f32::from(bounds.size.height) as i32,
        f32::from(bounds.origin.x) as i32,
        f32::from(bounds.origin.y) as i32
    )
}

fn trace_drag_anchor(
    title: &str,
    local: Point<Pixels>,
    win_pt: Point<Pixels>,
    cg: Option<Point<Pixels>>,
    monitor: Option<Bounds<Pixels>>,
    guide: Option<Bounds<Pixels>>,
) {
    #[cfg(debug_assertions)]
    {
        let cg = cg.map(fmt_pt).unwrap_or_else(|| "none".to_string());
        let monitor = monitor
            .map(fmt_bounds)
            .unwrap_or_else(|| "none".to_string());
        let guide = guide.map(fmt_bounds).unwrap_or_else(|| "none".to_string());
        qol_runtime::probe!(
            "SHOT_DRAG_ANCHOR",
            "title={title} local={} win_pt={} cg_pt={cg} monitor={monitor} guide={guide}",
            fmt_pt(local),
            fmt_pt(win_pt)
        );
    }
    #[cfg(not(debug_assertions))]
    let _ = (title, local, win_pt, cg, monitor, guide);
}

fn trace_drag_rect(start: Point<Pixels>, end: Point<Pixels>) {
    #[cfg(debug_assertions)]
    qol_runtime::probe!(
        "SHOT_DRAG_RECT",
        "start={} end={}",
        fmt_pt(start),
        fmt_pt(end)
    );
    #[cfg(not(debug_assertions))]
    let _ = (start, end);
}

fn trace_selection_release(
    source: &'static str,
    raw: Option<Rect>,
    mapped: Option<Rect>,
    held: Option<Duration>,
) {
    let raw = raw.map(rect_label).unwrap_or_else(|| "none".to_string());
    let mapped = mapped.map(rect_label).unwrap_or_else(|| "none".to_string());
    let held_ms = held
        .map(|held| held.as_millis().to_string())
        .unwrap_or_else(|| "none".to_string());
    qol_runtime::probe!(
        "SHOT_SELECT_RELEASE",
        "source={source} raw={raw} mapped={mapped} held_ms={held_ms}"
    );
}

fn backdrop_segment(bounds: Bounds<Pixels>) -> Div {
    let kit = qol_gpui::kit::kit();
    div()
        .absolute()
        .left(bounds.origin.x)
        .top(bounds.origin.y)
        .w(bounds.size.width)
        .h(bounds.size.height)
        .bg(rgba(qol_gpui::theme::translucent(
            kit.palette.info,
            qol_gpui::theme::Alpha::Halo,
        )))
}

pub(crate) fn rect_from_bounds(bounds: Bounds<Pixels>) -> Rect {
    Rect {
        x: f32::from(bounds.origin.x) as i32,
        y: f32::from(bounds.origin.y) as i32,
        w: f32::from(bounds.size.width) as i32,
        h: f32::from(bounds.size.height) as i32,
    }
}

fn selection_global_rect(state: &SelectionState) -> Option<Rect> {
    if let Some(rect) = manual_selection_global_rect(state) {
        return Some(rect);
    }
    state.default_target.map(DetectedTarget::rect)
}

fn manual_selection_global_rect(state: &SelectionState) -> Option<Rect> {
    let (start, current) = state.drag_start.zip(state.drag_current)?;
    selected_rect(point(px(0.0), px(0.0)), start, current)
}

fn local_from_global(global: Point<Pixels>, offset: Option<Point<Pixels>>) -> Point<Pixels> {
    let Some(offset) = offset else {
        return global;
    };
    point(global.x - offset.x, global.y - offset.y)
}

fn shift_rect(rect: Rect, offset: Option<Point<Pixels>>) -> Rect {
    let Some(offset) = offset else {
        return rect;
    };
    Rect {
        x: rect.x + f32::from(offset.x) as i32,
        y: rect.y + f32::from(offset.y) as i32,
        ..rect
    }
}

fn capture_estimate(
    chip: ChipModel,
    selection: Option<Rect>,
    displays: &[space::DisplayScale],
) -> space::Estimate {
    let zero = space::Estimate {
        rate_bps: 0,
        fixed: 0,
    };
    if chip.kind == CaptureKind::Screenshot {
        return zero;
    }
    selection
        .map(|rect| space::captured_pixels(rect, displays))
        .filter(|pixels| *pixels > 0)
        .map(|pixels| chip.estimate_for(pixels))
        .unwrap_or(zero)
}

fn selection_bounds_in_window(
    selection: Rect,
    window_bounds: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let selection = Bounds::new(
        point(px(selection.x as f32), px(selection.y as f32)),
        size(px(selection.w as f32), px(selection.h as f32)),
    );
    project_bounds(selection, window_bounds)
}

fn chip_element(bounds: Bounds<Pixels>, text: String, level: Level) -> Div {
    let kit = qol_gpui::kit::kit();
    let (border, foreground) = chip_colors(level);
    div()
        .absolute()
        .left(bounds.origin.x)
        .top(bounds.origin.y)
        .w(bounds.size.width)
        .h(bounds.size.height)
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(kit.grounds.pane.bg))
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .text(TextStyle::Name)
        .text_color(rgb(foreground))
        .child(SharedString::from(text))
}

fn chip_colors(level: Level) -> (u32, u32) {
    let kit = qol_gpui::kit::kit();
    match level {
        Level::Ok => (kit.palette.border_subtle, kit.grounds.pane.ink),
        Level::Low => (kit.palette.warning, kit.palette.warning_ink),
        Level::Critical => (kit.palette.danger, kit.palette.danger),
    }
}

fn kind_label(kind: CaptureKind) -> &'static str {
    match kind {
        CaptureKind::Screenshot => "Picture",
        CaptureKind::Recording => "Video",
    }
}

fn format_duration(seconds: u64) -> String {
    if seconds >= 3_600 {
        format!("{} h {} min", seconds / 3_600, (seconds % 3_600) / 60)
    } else if seconds >= 60 {
        format!("{} min", seconds / 60)
    } else {
        format!("{} sec", seconds)
    }
}

fn backdrop_segments(
    window_size: Size<Pixels>,
    selection: Option<Bounds<Pixels>>,
) -> Vec<Bounds<Pixels>> {
    let full = Bounds::new(point(px(0.0), px(0.0)), window_size);
    let Some(selection) = selection.and_then(|selection| intersect_bounds(selection, full)) else {
        return vec![full];
    };

    let window_w = window_size.width.to_f64();
    let window_h = window_size.height.to_f64();
    let left = selection.origin.x.to_f64().clamp(0.0, window_w);
    let top = selection.origin.y.to_f64().clamp(0.0, window_h);
    let right = (selection.origin.x + selection.size.width)
        .to_f64()
        .clamp(0.0, window_w);
    let bottom = (selection.origin.y + selection.size.height)
        .to_f64()
        .clamp(0.0, window_h);
    let selection_h = bottom - top;

    let mut segments = Vec::with_capacity(4);
    push_segment(&mut segments, 0.0, 0.0, window_w, top);
    push_segment(&mut segments, 0.0, top, left, selection_h);
    push_segment(&mut segments, right, top, window_w - right, selection_h);
    push_segment(&mut segments, 0.0, bottom, window_w, window_h - bottom);
    segments
}

fn push_segment(segments: &mut Vec<Bounds<Pixels>>, x: f64, y: f64, w: f64, h: f64) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    segments.push(Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(w as f32), px(h as f32)),
    ));
}

impl Drop for RegionSelector {
    fn drop(&mut self) {
        if let Some(tx) = self.state.borrow_mut().tx.take() {
            let _ = tx.send(None);
        }
    }
}

fn selected_rect(origin: Point<Pixels>, start: Point<Pixels>, end: Point<Pixels>) -> Option<Rect> {
    let left = start.x.min(end.x).to_f64() + origin.x.to_f64();
    let top = start.y.min(end.y).to_f64() + origin.y.to_f64();
    let right = start.x.max(end.x).to_f64() + origin.x.to_f64();
    let bottom = start.y.max(end.y).to_f64() + origin.y.to_f64();
    let rect = Rect {
        x: left.round() as i32,
        y: top.round() as i32,
        w: (right - left).round() as i32,
        h: (bottom - top).round() as i32,
    };
    if rect.w.min(rect.h) < MIN_SELECTION_SIDE_PX {
        return None;
    }
    Some(rect)
}

fn released_rect(start: Point<Pixels>, end: Point<Pixels>, held: Option<Duration>) -> Option<Rect> {
    if held.is_some_and(|held| held < CLICK_MAX_HOLD) {
        return None;
    }
    selected_rect(point(px(0.0), px(0.0)), start, end)
}

#[cfg(test)]
mod tests {
    use super::{
        backdrop_segments, capture_estimate, format_duration, hover_poll_during_drag, kind_label,
        local_from_global, released_rect, selected_rect, selection_bounds_in_window,
        selection_global_rect, shift_rect, top_stack_area, ChipModel, DetectedTarget,
        DetectedTargetRole, HoverTarget, SelectionState, SelectorPollResult, CHIP_H, CHIP_TOP,
        CHIP_W, CLICK_MAX_HOLD,
    };
    use crate::capture::space::{CaptureKind, DisplayScale, Quality};
    use crate::Rect;
    use gpui::{point, px, size, Bounds, Pixels, Point};
    use qol_gpui::dead_zone::{DeadZone, Edge};
    use qol_gpui::placement::{monitor_at_point, MonitorPlacement};
    use qol_gpui::toast::ToastLayout;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn chip(kind: CaptureKind) -> ChipModel {
        ChipModel {
            kind,
            free_bytes: 10_000_000_000,
            fps: 30,
            audio: false,
            quality: Quality::High,
        }
    }

    #[test]
    fn drag_round_trips_between_global_tracking_and_capture_space() {
        let offset = Some(point(px(1.0), px(32.0)));
        let cg = point(px(2820.0), px(1062.0));
        assert_eq!(
            local_from_global(cg, offset),
            point(px(2819.0), px(1030.0)),
            "a CG pointer sample maps into the gpui tracking frame the drag started in"
        );
        let tracked = Rect {
            x: 2819,
            y: 1030,
            w: 261,
            h: 122,
        };
        assert_eq!(
            shift_rect(tracked, offset),
            Rect {
                x: 2820,
                y: 1062,
                w: 261,
                h: 122
            },
            "the tracked rect maps back to CG capture coordinates for screencapture"
        );
    }

    #[test]
    fn drag_coordinates_are_identity_without_a_global_pointer() {
        let cg = point(px(100.0), px(200.0));
        assert_eq!(local_from_global(cg, None), cg);
        let rect = Rect {
            x: 5,
            y: 6,
            w: 7,
            h: 8,
        };
        assert_eq!(shift_rect(rect, None), rect);
    }

    #[test]
    fn kind_label_names_the_capture_for_the_chip() {
        let cases = [
            (CaptureKind::Recording, "Video"),
            (CaptureKind::Screenshot, "Picture"),
        ];
        for (kind, expected) in cases {
            assert_eq!(kind_label(kind), expected, "kind: {kind:?}");
        }
    }

    #[test]
    fn capture_estimate_is_contextual_per_capture_kind() {
        let displays = [DisplayScale {
            bounds: Rect {
                x: 0,
                y: 0,
                w: 1000,
                h: 1000,
            },
            scale: 1.0,
        }];
        let selection = Some(Rect {
            x: 0,
            y: 0,
            w: 200,
            h: 200,
        });

        let shot = capture_estimate(chip(CaptureKind::Screenshot), selection, &displays);
        assert_eq!(
            shot.rate_bps, 0,
            "a screenshot has no recording rate, so the chip shows no time headroom"
        );

        let recording = capture_estimate(chip(CaptureKind::Recording), selection, &displays);
        assert!(
            recording.rate_bps > 0,
            "a recording scales its rate with the captured pixels"
        );

        let empty = capture_estimate(chip(CaptureKind::Recording), None, &displays);
        assert_eq!(
            empty.rate_bps, 0,
            "no selection yet means no recording estimate"
        );
    }

    #[test]
    fn shared_transients_target_the_physical_monitor_in_a_spanning_viewport() {
        let viewport = Bounds::new(point(px(0.0), px(0.0)), size(px(4480.0), px(1440.0)));
        let secondary = Bounds::new(point(px(2560.0), px(0.0)), size(px(1920.0), px(1080.0)));

        assert_eq!(
            ToastLayout::status().placement().projected_bounds(
                secondary,
                ToastLayout::status().size(),
                viewport,
                &[],
            ),
            Some(Bounds::new(
                point(px(3300.0), px(48.0)),
                size(px(440.0), px(84.0)),
            )),
            "the guide belongs to the physical display, not the full desktop viewport"
        );
        assert_eq!(
            MonitorPlacement::top_center(CHIP_TOP).projected_bounds(
                secondary,
                size(px(CHIP_W), px(CHIP_H)),
                viewport,
                &[],
            ),
            Some(Bounds::new(
                point(px(3370.0), px(CHIP_TOP)),
                size(px(CHIP_W), px(CHIP_H)),
            )),
            "the capture chip uses the same monitor-relative projection contract"
        );
    }

    #[test]
    fn the_capture_chip_and_guide_stack_below_a_notch() {
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(1512.0), px(982.0)));
        let notch = [DeadZone {
            edge: Edge::Top,
            bounds: Bounds::new(point(px(663.5), px(0.0)), size(px(185.0), px(32.0))),
        }];
        let chip = MonitorPlacement::top_center(CHIP_TOP)
            .projected_bounds(laptop, size(px(CHIP_W), px(CHIP_H)), laptop, &notch)
            .unwrap();
        let guide = ToastLayout::status()
            .placement()
            .projected_bounds(
                top_stack_area(laptop, &notch),
                ToastLayout::status().size(),
                laptop,
                &notch,
            )
            .unwrap();
        assert_eq!(chip.origin, point(px(606.0), px(32.0 + CHIP_TOP)));
        assert_eq!(guide.origin.y, px(32.0 + 48.0));
        assert!(
            chip.origin.y + chip.size.height <= guide.origin.y,
            "the guide keeps its gap below the chip"
        );
    }

    #[test]
    fn displays_without_dead_zones_keep_the_chip_and_guide_where_they_were() {
        let monitor = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        assert_eq!(top_stack_area(monitor, &[]), monitor);
    }

    #[test]
    fn format_duration_steps_through_sec_min_hours() {
        let cases = [
            (45, "45 sec"),
            (60, "1 min"),
            (540, "9 min"),
            (3_600, "1 h 0 min"),
            (15_135, "4 h 12 min"),
        ];
        for (seconds, expected) in cases {
            assert_eq!(format_duration(seconds), expected, "seconds: {seconds}");
        }
    }

    #[test]
    fn selected_rect_adds_window_origin() {
        assert_eq!(
            selected_rect(
                point(px(100.0), px(50.0)),
                point(px(30.0), px(40.0)),
                point(px(10.0), px(90.0))
            ),
            Some(Rect {
                x: 110,
                y: 90,
                w: 20,
                h: 50,
            })
        );
    }

    #[test]
    fn selected_rect_rejects_empty_selection() {
        assert_eq!(
            selected_rect(
                point(px(0.0), px(0.0)),
                point(px(8.0), px(8.0)),
                point(px(8.0), px(12.0))
            ),
            None
        );
    }

    #[test]
    fn a_selection_needs_both_sides_to_reach_the_minimum() {
        let cases = [
            ((497.0, 535.0), (499.0, 537.0), None, "jitter on both axes"),
            (
                (1133.0, 646.0),
                (1141.0, 650.0),
                None,
                "jitter below the minimum",
            ),
            (
                (300.0, 200.0),
                (313.0, 201.0),
                None,
                "the 13 by 1 sliver a click made while the pointer drifted sideways",
            ),
            ((100.0, 100.0), (200.0, 102.0), None, "a long sideways slip"),
            ((100.0, 100.0), (111.0, 400.0), None, "a long downward slip"),
            (
                (100.0, 100.0),
                (112.0, 112.0),
                Some((100, 100, 12, 12)),
                "both sides at the minimum",
            ),
            (
                (200.0, 112.0),
                (100.0, 100.0),
                Some((100, 100, 100, 12)),
                "a thin strip dragged up and to the left",
            ),
        ];
        for (start, end, expected, case) in cases {
            assert_eq!(
                selected_rect(
                    point(px(0.0), px(0.0)),
                    point(px(start.0), px(start.1)),
                    point(px(end.0), px(end.1)),
                ),
                expected.map(|(x, y, w, h)| Rect { x, y, w, h }),
                "{case}"
            );
        }
    }

    #[test]
    fn a_press_released_at_once_is_a_click_however_far_the_pointer_moved() {
        let start = point(px(400.0), px(300.0));
        let end = point(px(480.0), px(362.0));
        let dragged = Some(Rect {
            x: 400,
            y: 300,
            w: 80,
            h: 62,
        });
        let cases = [
            (Some(Duration::ZERO), None, "a tap"),
            (
                Some(Duration::from_millis(90)),
                None,
                "a click while the pointer was still moving",
            ),
            (
                Some(CLICK_MAX_HOLD - Duration::from_millis(1)),
                None,
                "just under the hold a drag needs",
            ),
            (Some(CLICK_MAX_HOLD), dragged, "held as long as a drag"),
            (Some(Duration::from_secs(2)), dragged, "a slow drag"),
            (None, dragged, "a press with no recorded time"),
        ];
        for (held, expected, case) in cases {
            assert_eq!(released_rect(start, end, held), expected, "{case}");
        }
        assert_eq!(
            released_rect(
                start,
                point(px(413.0), px(301.0)),
                Some(Duration::from_secs(2))
            ),
            None,
            "a slow press still needs both sides to reach the minimum"
        );
    }

    #[test]
    fn the_hold_is_measured_from_the_press() {
        let (tx, _rx) = mpsc::channel();
        let mut state = SelectionState::new(
            tx,
            None,
            None,
            Vec::new(),
            Vec::new(),
            CaptureKind::Screenshot,
        );
        let pressed = Instant::now();
        assert_eq!(state.held(pressed), None, "no press, no hold");

        state.pressed_at = Some(pressed);
        assert_eq!(
            state.held(pressed + Duration::from_millis(250)),
            Some(Duration::from_millis(250))
        );
    }

    #[test]
    fn resync_prefers_drag_then_pointer_then_noop() {
        let (tx, _rx) = mpsc::channel();
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let external = Bounds::new(point(px(-1512.0), px(458.0)), size(px(1512.0), px(982.0)));
        let mut state = SelectionState::new(
            tx,
            Some(laptop),
            None,
            vec![laptop, external],
            Vec::new(),
            CaptureKind::Recording,
        );

        state.drag_current = Some(point(px(-800.0), px(700.0)));
        assert!(state.resync_active_bounds(Some(point(px(800.0), px(700.0))), None));
        assert_eq!(
            state.active_bounds,
            Some(external),
            "an in-progress drag wins over the live pointer"
        );

        state.drag_current = None;
        assert!(state.resync_active_bounds(Some(point(px(800.0), px(700.0))), None));
        assert_eq!(
            state.active_bounds,
            Some(laptop),
            "with no drag the live pointer drives the active monitor"
        );

        assert!(
            !state.resync_active_bounds(None, None),
            "no drag and no pointer leaves the active monitor untouched"
        );
        assert_eq!(state.active_bounds, Some(laptop));
    }

    #[test]
    fn resync_prefers_active_signal_when_not_dragging() {
        let (tx, _rx) = mpsc::channel();
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let external = Bounds::new(point(px(-1512.0), px(458.0)), size(px(1512.0), px(982.0)));
        let mut state = SelectionState::new(
            tx,
            Some(laptop),
            None,
            vec![laptop, external],
            Vec::new(),
            CaptureKind::Recording,
        );

        assert!(state.resync_active_bounds(Some(point(px(800.0), px(700.0))), Some(external)));
        assert_eq!(
            state.active_bounds,
            Some(external),
            "the runtime active monitor signal places the message when no drag is in progress"
        );

        state.drag_current = Some(point(px(800.0), px(700.0)));
        assert!(state.resync_active_bounds(None, Some(external)));
        assert_eq!(
            state.active_bounds,
            Some(laptop),
            "an in-progress drag still anchors the message to the dragged monitor"
        );
    }

    #[test]
    fn dragging_a_region_clears_every_overlay_off_the_screen() {
        let (tx, _rx) = mpsc::channel();
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        for kind in [CaptureKind::Screenshot, CaptureKind::Recording] {
            let mut state = SelectionState::new(
                tx.clone(),
                Some(screen),
                None,
                vec![screen],
                Vec::new(),
                kind,
            );
            assert!(state.shows_overlays(), "{kind:?} before the drag");
            state.drag_start = Some(point(px(100.0), px(100.0)));
            assert!(!state.shows_overlays(), "{kind:?} during the drag");
            state.drag_start = None;
            assert!(state.shows_overlays(), "{kind:?} after the drag");
        }
    }

    #[test]
    fn a_frame_sample_moves_the_drag_only_while_one_is_in_progress() {
        let (tx, _rx) = mpsc::channel();
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let mut state = SelectionState::new(
            tx,
            Some(screen),
            None,
            vec![screen],
            Vec::new(),
            CaptureKind::Screenshot,
        );

        assert!(
            !state.follow_global_pointer(point(px(10.0), px(10.0))),
            "before a press there is no drag for a display frame to move"
        );
        assert!(!state.drag_in_progress());

        state.drag_start = Some(point(px(100.0), px(100.0)));
        state.drag_current = state.drag_start;
        assert!(state.drag_in_progress());
        assert!(
            state.follow_global_pointer(point(px(140.0), px(160.0))),
            "a pointer that moved since the last frame moves the selection"
        );
        assert_eq!(state.drag_current, Some(point(px(140.0), px(160.0))));
        assert!(
            !state.follow_global_pointer(point(px(140.0), px(160.0))),
            "a pointer that stayed put asks for no redraw"
        );

        state.tx = None;
        assert!(
            !state.drag_in_progress(),
            "a finished selection ends the per-frame follow"
        );
        assert!(!state.follow_global_pointer(point(px(300.0), px(300.0))));
        assert_eq!(state.drag_current, Some(point(px(140.0), px(160.0))));
    }

    #[test]
    fn the_hover_poll_keeps_running_during_a_drag_only_to_watch_for_cancel() {
        assert!(
            matches!(hover_poll_during_drag(true), SelectorPollResult::Continue),
            "a platform with a global cancel signal still has to see Escape mid-drag"
        );
        assert!(
            matches!(hover_poll_during_drag(false), SelectorPollResult::Stop),
            "with nothing to watch the poll stops waking the app: a press always ends the selection"
        );
    }

    #[test]
    fn gpui_drag_yields_to_the_active_global_pointer_poll() {
        let (tx, _rx) = mpsc::channel();
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let mut state = SelectionState::new(
            tx,
            Some(screen),
            None,
            vec![screen],
            Vec::new(),
            CaptureKind::Recording,
        );

        assert!(
            !state.apply_gpui_drag(point(px(10.0), px(10.0))),
            "no drag in progress means there is nothing for a move event to update"
        );

        state.drag_start = Some(point(px(100.0), px(100.0)));
        assert!(
            state.apply_gpui_drag(point(px(140.0), px(160.0))),
            "with no global-pointer poll the gpui move event drives the drag"
        );
        assert_eq!(state.drag_current, Some(point(px(140.0), px(160.0))));

        state.polling = true;
        assert!(
            !state.apply_gpui_drag(point(px(900.0), px(900.0))),
            "an active poll owns drag_current, so the gpui writer must yield"
        );
        assert_eq!(
            state.drag_current,
            Some(point(px(140.0), px(160.0))),
            "two writers fighting over drag_current is what flickered the selection between sizes"
        );
    }

    #[test]
    fn active_bounds_follow_drag_pointer_monitor() {
        let (tx, _rx) = mpsc::channel();
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let external = Bounds::new(point(px(-1512.0), px(458.0)), size(px(1512.0), px(982.0)));
        let mut state = SelectionState::new(
            tx,
            Some(laptop),
            None,
            vec![laptop, external],
            Vec::new(),
            CaptureKind::Recording,
        );

        assert!(state.set_active_bounds_for_point(point(px(-800.0), px(700.0))));
        assert_eq!(state.active_bounds, Some(external));
        assert!(!state.set_active_bounds_for_point(point(px(-800.0), px(200.0))));
        assert_eq!(state.active_bounds, Some(external));
    }

    #[test]
    fn default_target_drives_selection_until_drag_has_area() {
        let (tx, _rx) = mpsc::channel();
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let target = Rect {
            x: 100,
            y: 120,
            w: 800,
            h: 600,
        };
        let mut state = SelectionState::new(
            tx,
            Some(screen),
            Some(DetectedTarget {
                rect: target,
                role: DetectedTargetRole { is_window: true },
            }),
            vec![screen],
            Vec::new(),
            CaptureKind::Recording,
        );

        assert_eq!(selection_global_rect(&state), Some(target));

        state.drag_start = Some(point(px(400.0), px(400.0)));
        state.drag_current = Some(point(px(400.0), px(400.0)));
        assert_eq!(
            selection_global_rect(&state),
            Some(target),
            "a click without area captures the detected target"
        );

        state.drag_current = Some(point(px(640.0), px(500.0)));
        assert_eq!(
            selection_global_rect(&state),
            Some(Rect {
                x: 400,
                y: 400,
                w: 240,
                h: 100,
            }),
            "a real drag overrides the detected target"
        );
    }

    #[test]
    fn hover_target_follows_the_pointer_until_a_drag_starts() {
        struct SplitScreen;
        impl HoverTarget for SplitScreen {
            fn target_at(&self, point: Point<Pixels>) -> Option<DetectedTarget> {
                let x = if f32::from(point.x) < 500.0 { 0 } else { 500 };
                Some(DetectedTarget {
                    rect: Rect {
                        x,
                        y: 0,
                        w: 500,
                        h: 500,
                    },
                    role: DetectedTargetRole { is_window: true },
                })
            }
        }
        let (tx, _rx) = mpsc::channel();
        let screen = Bounds::new(point(px(0.0), px(0.0)), size(px(1000.0), px(500.0)));
        let left = SplitScreen.target_at(point(px(100.0), px(100.0)));
        let mut state = SelectionState::new(
            tx,
            Some(screen),
            left,
            vec![screen],
            Vec::new(),
            CaptureKind::Screenshot,
        );

        assert!(!state.hover_target_at(&SplitScreen, point(px(200.0), px(100.0))));
        assert!(
            state.hover_target_at(&SplitScreen, point(px(700.0), px(100.0))),
            "a polled pointer sample retargets hover without any mouse-move event"
        );
        assert_eq!(state.default_target.map(|t| t.rect.x), Some(500));

        state.drag_start = Some(point(px(700.0), px(100.0)));
        assert!(!state.hover_target_at(&SplitScreen, point(px(100.0), px(100.0))));
        assert_eq!(
            state.default_target.map(|t| t.rect.x),
            Some(500),
            "a click-without-area capture keeps the target it pressed on"
        );
    }

    #[test]
    fn default_target_bounds_are_clipped_to_selector_window() {
        let window = Bounds::new(point(px(100.0), px(100.0)), size(px(200.0), px(200.0)));
        let target = Rect {
            x: 50,
            y: 120,
            w: 120,
            h: 260,
        };

        assert_eq!(
            selection_bounds_in_window(target, window),
            Some(Bounds::new(
                point(px(0.0), px(20.0)),
                size(px(70.0), px(180.0))
            ))
        );
    }

    #[test]
    fn window_local_points_resolve_to_their_own_monitor() {
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let external = Bounds::new(point(px(-1512.0), px(746.0)), size(px(1512.0), px(982.0)));
        let monitors = [laptop, external];
        let local = point(px(200.0), px(100.0));

        for owner in monitors {
            let global = point(owner.origin.x + local.x, owner.origin.y + local.y);
            assert_eq!(
                monitor_at_point(&monitors, global),
                Some(owner),
                "unified window origin keeps a window-local point on its own monitor (origin {:?})",
                owner.origin
            );
        }

        let per_display_origin = point(px(0.0), px(34.0));
        let per_display_point = point(
            per_display_origin.x + local.x,
            per_display_origin.y + local.y,
        );
        assert_eq!(
            monitor_at_point(&monitors, per_display_point),
            Some(laptop),
            "regression guard: per-display window.bounds() origin lands the external \
             window's point on the laptop, which flipped active_bounds every frame"
        );
    }

    #[test]
    fn backdrop_segments_dim_whole_window_without_selection() {
        assert_eq!(
            backdrop_segments(size(px(100.0), px(80.0)), None),
            vec![Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(100.0), px(80.0))
            )]
        );
    }

    #[test]
    fn backdrop_segments_leave_middle_selection_clear() {
        assert_eq!(
            backdrop_segments(
                size(px(100.0), px(80.0)),
                Some(Bounds::new(
                    point(px(20.0), px(10.0)),
                    size(px(50.0), px(40.0))
                )),
            ),
            vec![
                Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(10.0))),
                Bounds::new(point(px(0.0), px(10.0)), size(px(20.0), px(40.0))),
                Bounds::new(point(px(70.0), px(10.0)), size(px(30.0), px(40.0))),
                Bounds::new(point(px(0.0), px(50.0)), size(px(100.0), px(30.0))),
            ]
        );
    }

    #[test]
    fn backdrop_segments_skip_zero_sized_edge_bands() {
        assert_eq!(
            backdrop_segments(
                size(px(100.0), px(80.0)),
                Some(Bounds::new(
                    point(px(0.0), px(0.0)),
                    size(px(40.0), px(40.0))
                )),
            ),
            vec![
                Bounds::new(point(px(40.0), px(0.0)), size(px(60.0), px(40.0))),
                Bounds::new(point(px(0.0), px(40.0)), size(px(100.0), px(40.0))),
            ]
        );
    }
}
