use qol_gpui::image::decode::{decode_file, DecodedImage};
use qol_gpui::text::TextStyled;
use qol_gpui::theme::TextStyle;
use qol_gpui::Icon;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures::channel::oneshot;
use gpui::*;
use qol_plugin_daemon::notification::send_notification;

use crate::capture::actions::ShotAction;
use crate::capture::screenshot::CaptureFileReady;
use crate::config::CopyCommand;
use crate::platform;
use crate::ui::controls::{
    control_count, control_for_keystroke, controls, copy_actions, ControlSurface, SurfaceControl,
};
use crate::ui::preview::{
    live_topology, MonitorTopology, WarmWindowKey, WarmWindowPool, PREVIEW_APP_ID,
};
use qol_gpui::kit::{
    action_row_width, kit, ActionCircleGround, ActionCircleSize, ActionCircleState,
};
use qol_gpui::monitor::{ActiveMonitor, MonitorTracker};
use qol_gpui::window::{
    display_id_for_monitor, sync_cursor_window_layout, ResolvedCursorPlacement,
};
use qol_gpui::window_options::PopupWindowOptions;

const MIN_DIM: f32 = 48.0;
const MAX_DIM: f32 = 4096.0;
const EDGE: f32 = qol_gpui::theme::SPACE_INSET;
const SCROLL_STEP: f32 = 1.1;
const PIXELS_PER_NOTCH: f32 = 60.0;
const PIN_CACHE_CAPACITY: usize = 2;
const PIN_CACHE_SIZE: (f32, f32) = (360.0, 240.0);
const PIN_CACHE_SIZE_KEY: (i32, i32) = (PIN_CACHE_SIZE.0 as i32, PIN_CACHE_SIZE.1 as i32);
const PIN_WINDOW_KIND: &str = "pin";

static PIN_SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static PIN_POOL: WarmWindowPool<PinnedView> =
        const { WarmWindowPool::new(PIN_WINDOW_KIND, PIN_CACHE_CAPACITY) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PinnedDismiss {
    Quit,
    Remove,
}

#[derive(Clone)]
pub struct PinnedContent {
    pub path: PathBuf,
    pub image: Option<Arc<RenderImage>>,
    pub size: (f32, f32),
    pub file_ready: CaptureFileReady,
    pub started_at: Instant,
    pub area: Option<crate::Rect>,
}

struct PinnedWindowSpec {
    title: String,
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
    dismiss: PinnedDismiss,
    border: bool,
    default_copy_action: CopyCommand,
    reveal: Option<PinReveal>,
    active: bool,
    focus: bool,
    show: bool,
    cacheable: bool,
    pool_key: Option<WarmWindowKey>,
}

#[derive(Clone)]
struct PinReveal {
    origin: (f64, f64),
    source_preview: Option<String>,
    size: Size<Pixels>,
}

type FullResolutionImage = anyhow::Result<DecodedImage>;

fn spawn_full_resolution_load(
    file_ready: CaptureFileReady,
    path: PathBuf,
) -> anyhow::Result<oneshot::Receiver<FullResolutionImage>> {
    let (sender, receiver) = oneshot::channel();
    let worker = std::thread::Builder::new()
        .name("qol-shot-pin-image".to_string())
        .spawn(move || {
            let result = file_ready.wait().and_then(|()| decode_file(&path, None));
            let _ = sender.send(result);
        })
        .map_err(|error| anyhow::anyhow!("failed to start pinned image worker: {error}"))?;
    drop(worker);
    Ok(receiver)
}

fn create_parked(
    topology: &MonitorTopology,
    cx: &mut App,
) -> Option<(WarmWindowKey, WindowHandle<PinnedView>)> {
    let seq = PIN_SEQ.fetch_add(1, Ordering::Relaxed);
    let title = format!("qol-shot-pin-{}-{seq}", std::process::id());
    let origin = point(px(-100.0), px(-100.0));
    let bounds = Bounds {
        origin,
        size: size(px(PIN_CACHE_SIZE.0), px(PIN_CACHE_SIZE.1)),
    };
    let content = PinnedContent {
        path: PathBuf::new(),
        image: None,
        size: PIN_CACHE_SIZE,
        file_ready: CaptureFileReady::ready(),
        started_at: Instant::now(),
        area: None,
    };
    let key = PIN_POOL.with(|pool| pool.key(topology, PIN_CACHE_SIZE_KEY));
    let spec = PinnedWindowSpec {
        title: title.clone(),
        bounds,
        display_id: None,
        dismiss: PinnedDismiss::Remove,
        border: false,
        default_copy_action: crate::config::load().shortcuts.copy_command,
        reveal: None,
        active: false,
        focus: false,
        show: false,
        cacheable: true,
        pool_key: Some(key.clone()),
    };
    let handle = open_window(content, spec, cx)?;
    if !platform::prepare_pin_window(&title, (-100.0, -100.0)) {
        let _ = handle.update(cx, |_view, window, _cx| window.remove_window());
        return None;
    }
    platform::reassert_parked(&title, cx);
    Some((key, handle))
}

pub fn pre_create(cx: &mut App) {
    if !platform::pin_cache_enabled() {
        return;
    }
    let topology = live_topology(cx);
    for _ in 0..PIN_CACHE_CAPACITY {
        if let Some((key, handle)) = create_parked(&topology, cx) {
            if !PIN_POOL.with(|pool| pool.put(key, handle)) {
                let _ = handle.update(cx, |_view, window, _cx| window.remove_window());
            }
        }
    }
    let windows = PIN_POOL.with(|pool| pool.len());
    qol_runtime::probe!("SHOT_PIN_PRECREATE", "windows={windows}");
}

const OPEN_FAILED_TOAST: &str = "Could not pin screenshot";
const ANCHOR_FAILED_MESSAGE: &str = "Cursor position unavailable";
const OPEN_FAILED_MESSAGE: &str = "Pin window could not be created";

/// Opens a pin for `content` under the cursor, reporting a failed anchor or a
/// failed window to the user. `trace` names the calling surface in the
/// placement probe. Every surface that pins an image comes through here.
pub(crate) fn open_at_cursor<V: 'static>(
    content: PinnedContent,
    dismiss: PinnedDismiss,
    source_preview: Option<String>,
    trace: &str,
    window: &mut Window,
    cx: &mut Context<V>,
) -> bool {
    let content = PinnedContent {
        size: pin_display_size(content.size),
        ..content
    };
    let tracker = MonitorTracker::start(cx);
    let pin_size = size(px(content.size.0), px(content.size.1));
    let token = match crate::ui::preview::capture_window_token(&tracker, pin_size, content.area) {
        Ok(token) => token,
        Err(error) => {
            qol_runtime::probe!(
                "SHOT_PIN_PLACE",
                "{trace} result=anchor-failed reason={error}"
            );
            log::warn!("pin cursor anchor failed: {error}");
            send_notification(OPEN_FAILED_TOAST, ANCHOR_FAILED_MESSAGE);
            return false;
        }
    };
    let placement = match token.resolve(window) {
        Ok(placement) => placement,
        Err(error) => {
            qol_runtime::probe!(
                "SHOT_PIN_PLACE",
                "{trace} result=resolve-failed reason={error}"
            );
            log::warn!("pin placement resolve failed: {error}");
            send_notification(OPEN_FAILED_TOAST, ANCHOR_FAILED_MESSAGE);
            return false;
        }
    };
    let cursor = placement.native_cursor();
    let monitor = placement.native_monitor();
    let native = placement.native_bounds();
    qol_runtime::probe!(
        "SHOT_PIN_PLACE",
        "{trace} origin={:.0},{:.0} size={:.0}x{:.0} cursor={:.0},{:.0} monitor_origin={:.0},{:.0} monitor_size={:.0}x{:.0} logical_size={:.0}x{:.0} native_scale={:.2}",
        native.x,
        native.y,
        native.width,
        native.height,
        cursor.x,
        cursor.y,
        monitor.x,
        monitor.y,
        monitor.width,
        monitor.height,
        pin_size.width.to_f64(),
        pin_size.height.to_f64(),
        placement.native_scale()
    );
    if !open(content, placement, dismiss, source_preview, cx) {
        send_notification(OPEN_FAILED_TOAST, OPEN_FAILED_MESSAGE);
        return false;
    }
    true
}

pub fn open(
    content: PinnedContent,
    placement: ResolvedCursorPlacement,
    dismiss: PinnedDismiss,
    source_preview: Option<String>,
    cx: &mut App,
) -> bool {
    let native = placement.native_bounds();
    let reveal = PinReveal {
        origin: (native.x, native.y),
        source_preview,
        size: placement.logical_bounds().size,
    };
    if platform::pin_cache_enabled() {
        let topology = live_topology(cx);
        if PIN_POOL
            .with(|pool| pool.peek(PIN_CACHE_SIZE_KEY, &topology, cx))
            .is_none()
        {
            if let Some((key, handle)) = create_parked(&topology, cx) {
                PIN_POOL.with(|pool| pool.put(key, handle));
                qol_runtime::probe!("SHOT_PIN_CACHE", "state=refilled");
            }
        }
        if let Some(handle) = PIN_POOL.with(|pool| pool.take(PIN_CACHE_SIZE_KEY, &topology, cx)) {
            if cache::open(
                handle,
                content.clone(),
                dismiss,
                reveal.clone(),
                &placement,
                cx,
            ) {
                return true;
            }
        }
    }
    let seq = PIN_SEQ.fetch_add(1, Ordering::Relaxed);
    let title = format!("qol-shot-pin-{}-{seq}", std::process::id());
    let config = crate::config::load();
    let border = config.capture.pin_border;
    let spec = PinnedWindowSpec {
        title: title.clone(),
        bounds: placement.logical_bounds(),
        display_id: display_id_for_monitor(
            Some(&ActiveMonitor::from_bounds(placement.native_monitor())),
            cx,
        ),
        dismiss,
        border,
        default_copy_action: config.shortcuts.copy_command,
        reveal: Some(reveal),
        active: false,
        focus: false,
        show: false,
        cacheable: false,
        pool_key: None,
    };
    let opened_at = Instant::now();
    let Some(handle) = open_window(content, spec, cx) else {
        log::warn!("pinned window open failed");
        return false;
    };
    platform::after_pin_open(&title);
    let mut failed = false;
    let applied = handle
        .update(cx, |view, window, cx| {
            if !sync_cursor_window_layout(&view.title.clone(), window, &placement) {
                failed = true;
                window.remove_window();
                return;
            }
            view.active = true;
            view.placed = true;
            cx.notify();
            view.start_full_resolution_upgrade(cx);
            window.activate_window();
            window.focus(&view.focus_handle(cx));
            view.schedule_reveal_after_present(window, cx);
        })
        .is_ok();
    if failed || !applied {
        let _ = handle.update(cx, |_view, window, _cx| window.remove_window());
        return false;
    }
    qol_runtime::probe!(
        "SHOT_PIN_OPEN",
        "path=create ms={}",
        opened_at.elapsed().as_millis()
    );
    cx.activate(true);
    true
}

fn open_window(
    content: PinnedContent,
    spec: PinnedWindowSpec,
    cx: &mut App,
) -> Option<WindowHandle<PinnedView>> {
    let options = PopupWindowOptions::new()
        .bounds(spec.bounds)
        .display_id(spec.display_id)
        .decorations(WindowDecorations::Client)
        .kind(qol_gpui::popup_window::pinned_window_kind())
        .focus(spec.focus)
        .show(spec.show)
        .min_size(pin_min_size(spec.bounds.size))
        .app_id(PREVIEW_APP_ID)
        .build();
    let focus = spec.focus;
    let handle = cx
        .open_window(options, move |window, cx| {
            window.set_window_title(&spec.title);
            let view = cx.new(|cx| PinnedView::new(content, spec, cx));
            if focus {
                window.focus(&view.focus_handle(cx));
                window.activate_window();
            }
            view
        })
        .ok()?;
    let _ = handle.update(cx, |view, _window, _cx| {
        view.handle = Some(handle);
    });
    Some(handle)
}

mod cache {
    use super::*;

    pub fn open(
        handle: WindowHandle<PinnedView>,
        content: PinnedContent,
        dismiss: PinnedDismiss,
        reveal: PinReveal,
        placement: &ResolvedCursorPlacement,
        cx: &mut App,
    ) -> bool {
        let opened_at = Instant::now();
        let config = crate::config::load();
        let border = config.capture.pin_border;
        let title = handle
            .update(cx, |view, window, cx| {
                let title = view.title.clone();
                if !sync_cursor_window_layout(&title, window, placement) {
                    window.remove_window();
                    return None;
                }
                reset(
                    view,
                    content,
                    dismiss,
                    border,
                    config.shortcuts.copy_command,
                    reveal,
                    cx,
                );
                view.placed = true;
                view.start_full_resolution_upgrade(cx);
                window.focus(&view.focus_handle(cx));
                window.activate_window();
                view.schedule_reveal_after_present(window, cx);
                Some(title)
            })
            .ok()
            .flatten();
        if title.is_none() {
            return false;
        }
        qol_runtime::probe!(
            "SHOT_PIN_OPEN",
            "path=reuse ms={}",
            opened_at.elapsed().as_millis()
        );
        cx.activate(true);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn reset(
        view: &mut PinnedView,
        content: PinnedContent,
        dismiss: PinnedDismiss,
        border: bool,
        default_copy_action: CopyCommand,
        reveal: PinReveal,
        cx: &mut Context<PinnedView>,
    ) {
        view.path = content.path;
        view.image = content.image;
        view.file_ready = content.file_ready;
        view.area = content.area;
        view.dismiss = dismiss;
        view.border = border;
        view.default_copy_action = default_copy_action;
        view.hovered = false;
        view.ratio = if content.size.1 > 0.0 {
            content.size.0 / content.size.1
        } else {
            1.0
        };
        view.started_at = content.started_at;
        view.active = true;
        view.action_pending = false;
        view.first_paint = true;
        view.reveal_generation = view.reveal_generation.wrapping_add(1);
        view.scheduled_reveal_generation = None;
        view.pending_reveal = Some(reveal);
        cx.notify();
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct PinRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

struct ResizeDrag {
    edge: Option<ResizeEdge>,
    start: PinRect,
    pointer_start: (f32, f32),
    bounds: PinRect,
    canvas: Option<PinRect>,
    anchors: (bool, bool),
    session: platform::PinResizeSession,
}

#[derive(Clone, Copy)]
struct ScrollResize {
    commit_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct ResizeSettle {
    image: PinRect,
    canvas: (f32, f32),
}

pub struct PinnedView {
    path: PathBuf,
    image: Option<Arc<RenderImage>>,
    file_ready: CaptureFileReady,
    area: Option<crate::Rect>,
    title: String,
    dismiss: PinnedDismiss,
    border: bool,
    default_copy_action: CopyCommand,
    hovered: bool,
    ratio: f32,
    resize_drag: Option<ResizeDrag>,
    scroll_resize: Option<ScrollResize>,
    scroll_remainder: f32,
    resize_settle: Option<ResizeSettle>,
    resize_loop_armed: bool,
    resize_loop_epoch: u64,
    started_at: Instant,
    active: bool,
    placed: bool,
    action_pending: bool,
    first_paint: bool,
    reveal_generation: u64,
    scheduled_reveal_generation: Option<u64>,
    pending_reveal: Option<PinReveal>,
    cacheable: bool,
    pool_key: Option<WarmWindowKey>,
    handle: Option<WindowHandle<PinnedView>>,
    focus_handle: FocusHandle,
}

impl PinnedView {
    fn new(content: PinnedContent, spec: PinnedWindowSpec, cx: &mut Context<Self>) -> Self {
        let ratio = if content.size.1 > 0.0 {
            content.size.0 / content.size.1
        } else {
            1.0
        };
        let reveal_generation = u64::from(spec.reveal.is_some());
        Self {
            path: content.path,
            image: content.image,
            file_ready: content.file_ready,
            area: content.area,
            title: spec.title,
            dismiss: spec.dismiss,
            border: spec.border,
            default_copy_action: spec.default_copy_action,
            hovered: false,
            ratio,
            resize_drag: None,
            scroll_resize: None,
            scroll_remainder: 0.0,
            resize_settle: None,
            resize_loop_armed: false,
            resize_loop_epoch: 0,
            started_at: content.started_at,
            active: spec.active,
            placed: false,
            action_pending: false,
            first_paint: true,
            reveal_generation,
            scheduled_reveal_generation: None,
            pending_reveal: spec.reveal,
            cacheable: spec.cacheable,
            pool_key: spec.pool_key,
            handle: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn start_full_resolution_upgrade(&self, cx: &mut Context<Self>) {
        let Some(handle) = self.handle else {
            return;
        };
        if self.image.is_none() || self.path.as_os_str().is_empty() {
            return;
        }
        let file_ready = self.file_ready.clone();
        let path = self.path.clone();
        let generation = self.reveal_generation;
        let started = Instant::now();
        let receiver = match spawn_full_resolution_load(file_ready, path) {
            Ok(receiver) => receiver,
            Err(error) => {
                log::warn!("pinned image worker failed: {error:#}");
                return;
            }
        };
        qol_runtime::probe!("SHOT_PIN_IMAGE", "generation={generation} state=scheduled");
        cx.spawn(async move |_, cx| {
            let result = match receiver.await {
                Ok(result) => result,
                Err(error) => Err(anyhow::anyhow!("pinned image worker stopped: {error}")),
            };
            let _ = handle.update(cx, move |view, window, cx| {
                view.finish_full_resolution_upgrade(generation, started, result, window, cx);
            });
        })
        .detach();
    }

    fn finish_full_resolution_upgrade(
        &mut self,
        generation: u64,
        started: Instant,
        result: FullResolutionImage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.active || self.reveal_generation != generation {
            return;
        }
        let decoded = match result {
            Ok(decoded) => decoded,
            Err(error) => {
                qol_runtime::probe!("SHOT_PIN_IMAGE", "generation={generation} state=failed");
                log::warn!("full-resolution pinned image failed: {error:#}");
                return;
            }
        };
        let (width, height) = (decoded.width, decoded.height);
        crate::ui::release_image(self.image.replace(decoded.image), window);
        qol_runtime::probe!(
            "SHOT_PIN_IMAGE",
            "generation={generation} state=upgraded dims={width}x{height} ms={}",
            started.elapsed().as_millis()
        );
        cx.notify();
    }

    fn schedule_reveal_after_present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.placed {
            return;
        }
        crate::platform::mark_reveal_requested(&self.title);
        let generation = self.reveal_generation;
        if self.pending_reveal.is_none() || self.scheduled_reveal_generation == Some(generation) {
            return;
        }
        self.scheduled_reveal_generation = Some(generation);
        qol_runtime::probe!(
            "SHOT_PIN_REVEAL",
            "title={} generation={generation} state=scheduled",
            self.title
        );
        if qol_gpui::popup_window::visible_windows_by_title_prefix(&self.title) > 0 {
            self.schedule_reveal_proof(window, cx, generation);
            return;
        }
        qol_runtime::probe!(
            "SHOT_PIN_REVEAL",
            "title={} generation={generation} state=parked-mapped",
            self.title
        );
        if super::schedule_parked_reveal(&self.title, cx) {
            self.schedule_reveal_proof(window, cx, generation);
            return;
        }
        qol_runtime::probe!(
            "SHOT_PIN_REVEAL",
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

    fn schedule_reveal_proof(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        generation: u64,
    ) {
        let expected = match self.pending_reveal.as_ref() {
            Some(reveal) => Rc::new(Cell::new(reveal.size)),
            None => return,
        };
        let Some(fresh_frame) = qol_gpui::surface::schedule_fresh_frame_in(window, cx, expected)
        else {
            self.reveal_presented_generation(generation);
            return;
        };
        let title = self.title.clone();
        let this = cx.entity().downgrade();
        let cancelled = {
            let this = this.clone();
            move |cx: &AsyncApp| {
                this.read_with(cx, |view, _| view.reveal_generation != generation)
                    .unwrap_or(true)
            }
        };
        cx.spawn(async move |this, cx| {
            let outcome = qol_gpui::surface::await_reveal_readiness(
                cx,
                &title,
                &fresh_frame,
                cancelled,
                || None,
            )
            .await;
            qol_runtime::probe!(
                "SHOT_PIN_REVEAL",
                "title={title} generation={generation} state=proof ready={} layout_confirmed={} viewport_ready={} fresh_frame={} content_rendered={} attempts={} expected={}x{} observed={}x{} rendered={}x{}",
                outcome.proof.ready(),
                outcome.proof.layout_confirmed,
                outcome.proof.viewport_ready,
                outcome.proof.fresh_frame,
                outcome.proof.content_rendered,
                outcome.attempts,
                outcome.proof.expected_viewport.width.to_f64(),
                outcome.proof.expected_viewport.height.to_f64(),
                outcome.proof.observed_viewport.width.to_f64(),
                outcome.proof.observed_viewport.height.to_f64(),
                outcome.proof.rendered_viewport.width.to_f64(),
                outcome.proof.rendered_viewport.height.to_f64()
            );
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
                "SHOT_PIN_REVEAL",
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
            "SHOT_PIN_REVEAL",
            "title={} generation={generation} action_ms={} state=presented",
            self.title,
            self.started_at.elapsed().as_millis()
        );
        platform::configure_pin_window(self.title.clone(), reveal.origin, reveal.source_preview);
    }

    fn begin_drag(
        &mut self,
        edge: Option<ResizeEdge>,
        local: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.hovered {
            self.hovered = true;
            cx.notify();
        }
        self.trace_controls("press", "true", self.resize_drag.is_some(), window);
        platform::pin_focus(&self.title);
        if self.scroll_resize.is_some() {
            self.end_resize(window, cx);
        }
        let Some(session) = platform::pin_resize_session(&self.title) else {
            match edge {
                Some(edge) => window.start_window_resize(edge),
                None => qol_gpui::platform::start_window_move(window),
            }
            return;
        };
        let start = session.bounds().map(|(x, y, w, h)| PinRect { x, y, w, h });
        let start = start.unwrap_or_else(|| {
            let bounds = window.bounds();
            PinRect {
                x: bounds.origin.x.to_f64() as f32,
                y: bounds.origin.y.to_f64() as f32,
                w: bounds.size.width.to_f64() as f32,
                h: bounds.size.height.to_f64() as f32,
            }
        });
        let anchors = edge.map(edge_anchors).unwrap_or((false, false));
        let canvas = edge.map(|_| {
            session.anchor(anchors.0, anchors.1);
            let canvas = drag_canvas(start, anchors);
            session.apply(canvas.x, canvas.y, canvas.w, canvas.h);
            canvas
        });
        let pointer_start = (
            start.x + local.x.to_f64() as f32,
            start.y + local.y.to_f64() as f32,
        );
        self.resize_settle = None;
        self.resize_drag = Some(ResizeDrag {
            edge,
            start,
            pointer_start,
            bounds: start,
            canvas,
            anchors,
            session,
        });
        self.spawn_resize_loop(window, cx);
    }

    fn spawn_resize_loop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resize_loop_armed {
            return;
        }
        self.resize_loop_armed = true;
        let epoch = self.resize_loop_epoch;
        let pointer_session = self
            .scroll_resize
            .is_none()
            .then(|| self.resize_drag.as_ref().map(|drag| drag.session.clone()))
            .flatten();
        cx.spawn_in(window, async move |view, cx| loop {
            if !qol_gpui::next_frame::next_frame(cx).await {
                break;
            }
            let pointer = match pointer_session.clone() {
                Some(session) => {
                    cx.background_executor()
                        .spawn(async move { session.pointer() })
                        .await
                }
                None => None,
            };
            let live = view
                .update_in(cx, |view, window, cx| {
                    if view.resize_loop_epoch != epoch {
                        return false;
                    }
                    view.resize_tick(pointer, window, cx)
                })
                .unwrap_or(false);
            if !live {
                let _ = view.update_in(cx, |view, _, _| {
                    if view.resize_loop_epoch == epoch {
                        view.resize_loop_armed = false;
                    }
                });
                break;
            }
        })
        .detach();
    }

    fn resize_tick(
        &mut self,
        pointer: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.scroll_resize.is_some() {
            return self.scroll_resize_tick(window, cx);
        }
        let ratio = self.ratio;
        let Some(drag) = self.resize_drag.as_ref() else {
            return false;
        };
        let Some(pointer) = pointer else {
            return true;
        };
        let next = drag_bounds(drag.start, drag.edge, drag.pointer_start, pointer, ratio);
        self.apply_resize_bounds(next, cx);
        true
    }

    fn apply_resize_bounds(&mut self, next: PinRect, cx: &mut Context<Self>) {
        let Some(drag) = self.resize_drag.as_mut() else {
            return;
        };
        if next == drag.bounds {
            return;
        }
        drag.bounds = next;
        match drag.canvas {
            None => {
                drag.session.apply(next.x, next.y, next.w, next.h);
                qol_runtime::probe!(
                    "SHOT_PIN_TICK",
                    "mode=move pos=({:.0},{:.0})",
                    next.x,
                    next.y,
                );
            }
            Some(canvas) => {
                if !canvas_contains(canvas, next) {
                    let grown = drag_canvas(next, drag.anchors);
                    drag.session.apply(grown.x, grown.y, grown.w, grown.h);
                    drag.canvas = Some(grown);
                }
                cx.notify();
            }
        }
    }

    fn scroll_resize_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(scroll) = self.scroll_resize else {
            return false;
        };
        if Instant::now() < scroll.commit_at {
            return true;
        }
        self.end_resize(window, cx);
        false
    }

    fn canvas_drag_rects(&self) -> Option<(PinRect, PinRect)> {
        match self.resize_drag.as_ref() {
            Some(drag) => drag.canvas.map(|canvas| (canvas, drag.bounds)),
            None => self
                .resize_settle
                .map(|settle| (settle.image, settle.image)),
        }
    }

    fn finish_resize_settle(&mut self, window: &Window) {
        let Some(settle) = self.resize_settle else {
            return;
        };
        let viewport = window.viewport_size();
        let shown = (
            viewport.width.to_f64() as f32,
            viewport.height.to_f64() as f32,
        );
        if resize_settled(settle, shown) {
            self.resize_settle = None;
        }
    }

    fn end_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.scroll_resize.take().is_some();
        self.scroll_remainder = 0.0;
        self.resize_loop_armed = false;
        self.resize_loop_epoch = self.resize_loop_epoch.wrapping_add(1);
        let Some(drag) = self.resize_drag.take() else {
            return;
        };
        self.trace_controls("release", "none", false, window);
        let last = if scroll {
            drag.bounds
        } else {
            drag.session
                .pointer()
                .map(|pointer| {
                    drag_bounds(
                        drag.start,
                        drag.edge,
                        drag.pointer_start,
                        pointer,
                        self.ratio,
                    )
                })
                .unwrap_or(drag.bounds)
        };
        let Some(canvas) = drag.canvas else {
            if last != drag.bounds {
                drag.session.apply(last.x, last.y, last.w, last.h);
            }
            qol_runtime::probe!(
                "SHOT_PIN_TICK",
                "mode=move stage=release pos=({:.0},{:.0}) corrected={}",
                last.x,
                last.y,
                last != drag.bounds,
            );
            return;
        };
        self.resize_settle = Some(ResizeSettle {
            image: last,
            canvas: (canvas.w, canvas.h),
        });
        window.resize(size(px(last.w), px(last.h)));
        drag.session.move_to(last.x, last.y);
        qol_runtime::probe!(
            "SHOT_PIN_RESIZE",
            "stage=request mode={} requested=({:.0},{:.0}) {}x{}",
            if scroll { "scroll" } else { "pointer" },
            last.x,
            last.y,
            last.w,
            last.h,
        );
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        platform::pin_release_focus(&self.title);
        qol_gpui::popup_window::restore_composite(&self.title);
        if platform::pin_cache_enabled() && self.dismiss == PinnedDismiss::Remove && self.cacheable
        {
            self.recycle(window, cx);
            return;
        }
        match self.dismiss {
            PinnedDismiss::Quit => cx.quit(),
            PinnedDismiss::Remove => window.remove_window(),
        }
    }

    fn recycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = self.handle else {
            window.remove_window();
            return;
        };
        let Some(key) = self.pool_key.clone() else {
            window.remove_window();
            return;
        };
        self.active = false;
        self.placed = false;
        crate::ui::release_image(self.image.take(), window);
        self.path.clear();
        self.resize_drag = None;
        self.scroll_resize = None;
        self.resize_settle = None;
        self.resize_loop_armed = false;
        self.resize_loop_epoch = self.resize_loop_epoch.wrapping_add(1);
        let origin = point(px(-100.0), px(-100.0));
        qol_gpui::popup_window::sync_window_layout(
            &self.title,
            window,
            origin,
            size(px(PIN_CACHE_SIZE.0), px(PIN_CACHE_SIZE.1)),
            None,
        );
        if !platform::prepare_pin_window(&self.title, (-100.0, -100.0)) {
            window.remove_window();
            return;
        }
        let pooled = PIN_POOL.with(|pool| pool.put(key, handle));
        if !pooled {
            window.remove_window();
            return;
        }
        qol_runtime::probe!("SHOT_PIN_RECYCLE", "title={} result=ok", self.title);
        cx.notify();
    }

    fn activate(&mut self, control: SurfaceControl, window: &mut Window, cx: &mut Context<Self>) {
        match control {
            SurfaceControl::Action(action) => self.perform(action, window, cx),
            SurfaceControl::Edit => self.edit(window, cx),
            // A pinned image is already pinned; the surface never offers it.
            SurfaceControl::Pin => {}
        }
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_pending {
            return;
        }
        let Some(handle) = window.window_handle().downcast::<PinnedView>() else {
            return;
        };
        self.action_pending = true;
        let path = self.path.clone();
        let area = self.area;
        let file_ready = self.file_ready.clone();
        let quit_on_close = self.dismiss == PinnedDismiss::Quit;
        let tracker = MonitorTracker::start(cx);
        let fallback_monitor = window
            .display(cx)
            .map(|display| ActiveMonitor::from_display(display.as_ref()));
        let reveal_generation = self.reveal_generation;
        qol_runtime::probe!("SHOT_EDIT", "phase=request surface=pinned");
        cx.spawn(async move |_view, cx| {
            let opened = crate::ui::editor::open_from(
                path,
                area,
                file_ready,
                quit_on_close,
                tracker,
                fallback_monitor,
                cx,
            )
            .await;
            let _ = handle.update(cx, move |view, window, cx| {
                if !view.active || view.reveal_generation != reveal_generation {
                    return;
                }
                view.action_pending = false;
                if opened {
                    view.handoff_to_editor(window, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn handoff_to_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.dismiss {
            // The editor owns the process from here; quitting would take it down.
            PinnedDismiss::Quit => window.remove_window(),
            PinnedDismiss::Remove => self.close(window, cx),
        }
    }

    fn perform(&mut self, action: ShotAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_pending {
            return;
        }
        let Some(handle) = window.window_handle().downcast::<PinnedView>() else {
            return;
        };
        self.action_pending = true;
        let file_ready = self.file_ready.clone();
        let path = self.path.clone();
        let perform = move || {
            action.perform(&path)?;
            send_notification(action.done_message(), &path.display().to_string());
            Ok(())
        };
        if self.dismiss == PinnedDismiss::Remove {
            if let Err(error) =
                crate::capture::actions::spawn_file_action("pinned", action, file_ready, perform)
            {
                log::warn!("pinned action worker failed: {error:#}");
                self.action_pending = false;
                return;
            }
            self.action_pending = false;
            self.close(window, cx);
            return;
        }
        let action_task = cx.background_spawn(async move {
            crate::capture::actions::perform_when_file_ready("pinned", action, file_ready, perform)
        });
        let reveal_generation = self.reveal_generation;
        cx.spawn(async move |_view, cx| {
            let _result = action_task.await;
            let _ = handle.update(cx, move |view, window, cx| {
                if !view.active || view.reveal_generation != reveal_generation {
                    return;
                }
                view.action_pending = false;
                view.close(window, cx);
            });
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(control) = control_for_keystroke(
            &event.keystroke,
            ControlSurface::Pinned,
            self.default_copy_action,
            SurfaceControl::Action(copy_actions(self.default_copy_action)[0]),
        ) {
            self.activate(control, window, cx);
            return;
        }

        match event.keystroke.key.as_str() {
            "escape" | "esc" => self.close(window, cx),
            _ => {}
        }
    }

    fn on_hover(&mut self, hovered: &bool, window: &mut Window, cx: &mut Context<Self>) {
        let drag_active = self.resize_drag.is_some();
        let next = hover_after_event(self.hovered, *hovered, drag_active);
        if self.hovered == next {
            self.trace_controls("hover", bool_field(*hovered), drag_active, window);
            return;
        }
        self.hovered = next;
        self.trace_controls("hover", bool_field(*hovered), drag_active, window);
        cx.notify();
    }

    fn trace_controls(&self, source: &str, event: &str, drag_active: bool, window: &Window) {
        let window_hovered = window.is_window_hovered();
        let visible = controls_visible(drag_active, self.hovered, window_hovered);
        qol_runtime::probe!(
            "SHOT_PIN_CONTROLS",
            "title={} source={source} event={event} drag={drag_active} retained={} window={window_hovered} visible={visible}",
            self.title,
            self.hovered,
        );
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let notches = match event.delta {
            ScrollDelta::Lines(lines) => lines.y,
            ScrollDelta::Pixels(pixels) => pixels.y.to_f64() as f32 / PIXELS_PER_NOTCH,
        };
        if notches == 0.0 {
            return;
        }

        if self.resize_drag.is_some() && self.scroll_resize.is_none() {
            return;
        }

        let steps = qol_gpui::scroll_list::accumulate_steps(&mut self.scroll_remainder, notches);
        if steps == 0 {
            return;
        }

        if self.resize_drag.is_none() && !self.begin_scroll_resize(window) {
            resize_window_by_scroll(window, steps);
            return;
        }

        self.apply_scroll_steps(steps, cx);
        self.spawn_resize_loop(window, cx);
    }

    fn begin_scroll_resize(&mut self, window: &mut Window) -> bool {
        let Some(session) = platform::pin_resize_session(&self.title) else {
            return false;
        };
        let start = session_rect(&session).unwrap_or_else(|| window_rect(window));
        let canvas = drag_canvas(start, (false, false));
        session.anchor(false, false);
        session.apply(canvas.x, canvas.y, canvas.w, canvas.h);
        self.resize_settle = None;
        self.resize_drag = Some(ResizeDrag {
            edge: None,
            start,
            pointer_start: (start.x, start.y),
            bounds: start,
            canvas: Some(canvas),
            anchors: (false, false),
            session,
        });
        self.scroll_resize = Some(ScrollResize {
            commit_at: Instant::now() + qol_gpui::theme::SETTLE_INPUT,
        });
        true
    }

    fn apply_scroll_steps(&mut self, steps: i32, cx: &mut Context<Self>) {
        let Some(current) = self.resize_drag.as_ref().map(|drag| drag.bounds) else {
            return;
        };
        let Some(scroll) = self.scroll_resize.as_mut() else {
            return;
        };
        scroll.commit_at = Instant::now() + qol_gpui::theme::SETTLE_INPUT;
        let factor = clamp_scale_factor(SCROLL_STEP.powi(steps), current.w, current.h);
        if (factor - 1.0).abs() < f32::EPSILON {
            return;
        }
        self.apply_resize_bounds(scale_rect(current, factor), cx);
    }

    fn picture(&self) -> Img {
        let picture = match &self.image {
            Some(render_image) => img(render_image.clone()),
            None => img(self.path.clone()),
        };
        picture.size_full().object_fit(ObjectFit::Fill)
    }

    fn action_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let kit = kit();
        kit.action_row()
            .absolute()
            .bottom(px(EDGE + 4.0))
            .left_0()
            .right_0()
            .justify_center()
            .children(
                controls(ControlSurface::Pinned, self.default_copy_action)
                    .into_iter()
                    .enumerate()
                    .map(|(index, control)| {
                        kit.action_circle(
                            ActionCircleSize::Control,
                            ActionCircleState::Resting,
                            ActionCircleGround::Picture,
                        )
                        .id(("pin-action", index))
                        .child(kit.action_icon(control.icon(), ActionCircleState::Resting))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                this.activate(control, window, cx)
                            },
                        ))
                    }),
            )
    }

    fn close_circle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        kit()
            .action_circle(
                ActionCircleSize::Inline,
                ActionCircleState::Resting,
                ActionCircleGround::Picture,
            )
            .id("pin-close")
            .absolute()
            .top(px(EDGE))
            .right(px(EDGE))
            .child(kit().action_icon(Icon::Close, ActionCircleState::Resting))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.close(window, cx)))
    }

    fn resize_zone(&self, edge: ResizeEdge, cx: &mut Context<Self>) -> Div {
        let zone = div().absolute().cursor(resize_cursor(edge)).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.begin_drag(Some(edge), event.position, window, cx);
            }),
        );
        match edge {
            ResizeEdge::Top => zone.top_0().left(px(EDGE)).right(px(EDGE)).h(px(EDGE)),
            ResizeEdge::Bottom => zone.bottom_0().left(px(EDGE)).right(px(EDGE)).h(px(EDGE)),
            ResizeEdge::Left => zone.left_0().top(px(EDGE)).bottom(px(EDGE)).w(px(EDGE)),
            ResizeEdge::Right => zone.right_0().top(px(EDGE)).bottom(px(EDGE)).w(px(EDGE)),
            ResizeEdge::TopLeft => zone.top_0().left_0().w(px(EDGE)).h(px(EDGE)),
            ResizeEdge::TopRight => zone.top_0().right_0().w(px(EDGE)).h(px(EDGE)),
            ResizeEdge::BottomLeft => zone.bottom_0().left_0().w(px(EDGE)).h(px(EDGE)),
            ResizeEdge::BottomRight => zone.bottom_0().right_0().w(px(EDGE)).h(px(EDGE)),
        }
    }
}

const RESIZE_EDGES: [ResizeEdge; 8] = [
    ResizeEdge::Top,
    ResizeEdge::Bottom,
    ResizeEdge::Left,
    ResizeEdge::Right,
    ResizeEdge::TopLeft,
    ResizeEdge::TopRight,
    ResizeEdge::BottomLeft,
    ResizeEdge::BottomRight,
];

impl Focusable for PinnedView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PinnedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        qol_gpui::kit::enter_window(qol_gpui::kit::WindowLook::Live);
        self.schedule_reveal_after_present(window, cx);
        if !self.active {
            return div().id("shot-pin").size_full();
        }
        if self.first_paint {
            self.first_paint = false;
            qol_runtime::probe!(
                "SHOT_PIN_RENDER",
                "action_ms={} title={}",
                self.started_at.elapsed().as_millis(),
                self.title
            );
        }
        let kit = qol_gpui::kit::kit();
        self.finish_resize_settle(window);
        if let Some((canvas, image)) = self.canvas_drag_rects() {
            let mut picture_frame = div()
                .absolute()
                .left(px(image.x - canvas.x))
                .top(px(image.y - canvas.y))
                .w(px(image.w))
                .h(px(image.h))
                .bg(rgb(kit.grounds.pane.bg))
                .child(self.picture());
            if self.border {
                picture_frame = picture_frame
                    .border_1()
                    .border_color(rgb(kit.palette.border_subtle));
            }
            return div()
                .text(TextStyle::Value)
                .id("shot-pin")
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::on_key))
                .on_scroll_wheel(cx.listener(Self::on_scroll))
                .size_full()
                .relative()
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_resize(window, cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_resize(window, cx)),
                )
                .child(picture_frame);
        }
        let show_controls = controls_visible(
            self.resize_drag.is_some(),
            self.hovered,
            window.is_window_hovered(),
        );
        let mut root = kit
            .window()
            .text(TextStyle::Value)
            .id("shot-pin")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .on_hover(cx.listener(Self::on_hover))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.begin_drag(None, event.position, window, cx)
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, _: &MouseDownEvent, window, cx| this.close(window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_resize(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, window, cx| this.end_resize(window, cx)),
            )
            .child(self.picture());

        if self.border {
            root = root.border_1().border_color(rgb(kit.palette.border_subtle));
        }

        if show_controls {
            let viewport = window.viewport_size();
            if action_row_fits(
                viewport.width.to_f64() as f32,
                viewport.height.to_f64() as f32,
            ) {
                root = root.child(self.action_row(cx));
            }
            root = root.child(self.close_circle(cx));
            for edge in RESIZE_EDGES {
                root = root.child(self.resize_zone(edge, cx));
            }
        }

        root
    }
}

fn bool_field(value: bool) -> &'static str {
    if value {
        return "true";
    }
    "false"
}

fn hover_after_event(current: bool, event_hovered: bool, drag_active: bool) -> bool {
    if drag_active && !event_hovered {
        return current;
    }
    event_hovered
}

fn controls_visible(drag_active: bool, hovered: bool, window_hovered: bool) -> bool {
    drag_active || (hovered && window_hovered)
}

fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

const CANVAS_FACTOR: f32 = 3.0;

fn drag_canvas(image: PinRect, anchors: (bool, bool)) -> PinRect {
    let scale = CANVAS_FACTOR
        .min(MAX_DIM / image.w)
        .min(MAX_DIM / image.h)
        .max(1.0);
    let w = image.w * scale;
    let h = image.h * scale;
    let x = if anchors.0 {
        image.x + image.w - w
    } else {
        image.x
    };
    let y = if anchors.1 {
        image.y + image.h - h
    } else {
        image.y
    };
    PinRect { x, y, w, h }
}

fn resize_settled(settle: ResizeSettle, shown: (f32, f32)) -> bool {
    let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() <= 1.0 && (a.1 - b.1).abs() <= 1.0;
    near(shown, (settle.image.w, settle.image.h)) || !near(shown, settle.canvas)
}

fn canvas_contains(canvas: PinRect, image: PinRect) -> bool {
    image.x >= canvas.x - 0.5
        && image.y >= canvas.y - 0.5
        && image.x + image.w <= canvas.x + canvas.w + 0.5
        && image.y + image.h <= canvas.y + canvas.h + 0.5
}

fn edge_anchors(edge: ResizeEdge) -> (bool, bool) {
    match edge {
        ResizeEdge::Right | ResizeEdge::Bottom | ResizeEdge::BottomRight => (false, false),
        ResizeEdge::Left | ResizeEdge::BottomLeft => (true, false),
        ResizeEdge::Top | ResizeEdge::TopRight => (false, true),
        ResizeEdge::TopLeft => (true, true),
    }
}

fn scale_rect(rect: PinRect, factor: f32) -> PinRect {
    PinRect {
        x: rect.x,
        y: rect.y,
        w: rect.w * factor,
        h: rect.h * factor,
    }
}

fn drag_bounds(
    start: PinRect,
    edge: Option<ResizeEdge>,
    pointer_start: (f32, f32),
    pointer: (f32, f32),
    ratio: f32,
) -> PinRect {
    let dx = pointer.0 - pointer_start.0;
    let dy = pointer.1 - pointer_start.1;
    let Some(edge) = edge else {
        return PinRect {
            x: start.x + dx,
            y: start.y + dy,
            w: start.w,
            h: start.h,
        };
    };
    resize_rect(start, edge, dx, dy, ratio)
}

fn session_rect(session: &platform::PinResizeSession) -> Option<PinRect> {
    session.bounds().map(|(x, y, w, h)| PinRect { x, y, w, h })
}

fn window_rect(window: &Window) -> PinRect {
    let bounds = window.bounds();
    PinRect {
        x: bounds.origin.x.to_f64() as f32,
        y: bounds.origin.y.to_f64() as f32,
        w: bounds.size.width.to_f64() as f32,
        h: bounds.size.height.to_f64() as f32,
    }
}

fn resize_window_by_scroll(window: &mut Window, steps: i32) {
    let current = window.viewport_size();
    let factor = clamp_scale_factor(
        SCROLL_STEP.powi(steps),
        current.width.to_f64() as f32,
        current.height.to_f64() as f32,
    );
    if (factor - 1.0).abs() < f32::EPSILON {
        return;
    }
    window.resize(size(current.width * factor, current.height * factor));
}

fn resize_rect(start: PinRect, edge: ResizeEdge, dx: f32, dy: f32, ratio: f32) -> PinRect {
    if start.w <= 0.0 || start.h <= 0.0 || ratio <= 0.0 {
        return start;
    }
    let grow_right = (start.w + dx) / start.w;
    let grow_left = (start.w - dx) / start.w;
    let grow_bottom = (start.h + dy) / start.h;
    let grow_top = (start.h - dy) / start.h;
    let scale = match edge {
        ResizeEdge::Right => grow_right,
        ResizeEdge::Left => grow_left,
        ResizeEdge::Bottom => grow_bottom,
        ResizeEdge::Top => grow_top,
        ResizeEdge::BottomRight => grow_right.max(grow_bottom),
        ResizeEdge::TopRight => grow_right.max(grow_top),
        ResizeEdge::BottomLeft => grow_left.max(grow_bottom),
        ResizeEdge::TopLeft => grow_left.max(grow_top),
    };
    let (anchor_right, anchor_bottom) = edge_anchors(edge);
    let scale = clamp_scale_factor(scale.max(0.0), start.w, start.h);
    let w = start.w * scale;
    let h = w / ratio;
    let x = if anchor_right {
        start.x + start.w - w
    } else {
        start.x
    };
    let y = if anchor_bottom {
        start.y + start.h - h
    } else {
        start.y
    };
    PinRect { x, y, w, h }
}

fn action_row_fits(width: f32, height: f32) -> bool {
    let needed_width = action_row_width(
        control_count(ControlSurface::Pinned),
        ActionCircleSize::Control,
    ) + 2.0 * EDGE;
    let needed_height = ActionCircleSize::Control.px() + ActionCircleSize::Inline.px() + 3.0 * EDGE;
    width >= needed_width && height >= needed_height
}

fn pin_display_size((width, height): (f32, f32)) -> (f32, f32) {
    if width <= 0.0 || height <= 0.0 {
        return (width, height);
    }
    let grow = (MIN_DIM / width.min(height)).max(1.0);
    let factor = grow.min((MAX_DIM / width.max(height)).max(1.0));
    (width * factor, height * factor)
}

fn pin_min_size(opening: Size<Pixels>) -> Size<Pixels> {
    size(
        px(MIN_DIM).min(opening.width),
        px(MIN_DIM).min(opening.height),
    )
}

fn clamp_scale_factor(factor: f32, width: f32, height: f32) -> f32 {
    if width <= 0.0 || height <= 0.0 {
        return 1.0;
    }
    let min_factor = (MIN_DIM / width.min(height)).min(1.0);
    let max_factor = (MAX_DIM / width.max(height)).max(1.0);
    factor.clamp(min_factor, max_factor)
}

#[cfg(test)]
mod tests {
    use super::{
        action_row_fits, clamp_scale_factor, controls_visible, drag_bounds, hover_after_event,
        pin_display_size, pin_min_size, resize_rect, resize_settled, PinRect, ResizeSettle,
        MIN_DIM,
    };
    use gpui::{px, size, ResizeEdge};

    #[test]
    fn a_pin_keeps_its_committed_size_until_the_window_leaves_the_canvas_size() {
        let settle = ResizeSettle {
            image: PinRect {
                x: 920.0,
                y: 320.0,
                w: 343.0,
                h: 240.0,
            },
            canvas: (1029.0, 720.0),
        };
        let cases = [
            ((1029.0, 720.0), false),
            ((1028.6, 720.4), false),
            ((343.0, 240.0), true),
            ((343.4, 239.6), true),
            ((400.0, 280.0), true),
        ];
        for (shown, settled) in cases {
            assert_eq!(resize_settled(settle, shown), settled, "{shown:?}");
        }
    }

    #[test]
    fn a_resize_that_ends_at_the_canvas_size_settles_at_once() {
        let settle = ResizeSettle {
            image: PinRect {
                x: 0.0,
                y: 0.0,
                w: 600.0,
                h: 400.0,
            },
            canvas: (600.0, 400.0),
        };
        assert!(resize_settled(settle, (600.0, 400.0)));
    }

    #[test]
    fn pin_min_size_never_exceeds_the_opening_size() {
        let cases = [
            (size(px(400.0), px(200.0)), size(px(MIN_DIM), px(MIN_DIM))),
            (size(px(30.0), px(200.0)), size(px(30.0), px(MIN_DIM))),
            (size(px(20.0), px(10.0)), size(px(20.0), px(10.0))),
        ];
        for (opening, expected) in cases {
            assert_eq!(pin_min_size(opening), expected, "{opening:?}");
        }
    }

    #[test]
    fn drag_hover_suppression_preserves_pin_control_visibility() {
        let hover_cases = [
            (false, false, false, false),
            (false, true, false, true),
            (true, false, false, false),
            (true, true, false, true),
            (false, false, true, false),
            (true, false, true, true),
        ];
        for (current, event_hovered, drag_active, expected) in hover_cases {
            assert_eq!(
                hover_after_event(current, event_hovered, drag_active),
                expected,
                "current={current} event_hovered={event_hovered} drag_active={drag_active}"
            );
        }

        let visibility_cases = [
            (true, false, false, true),
            (false, true, true, true),
            (false, true, false, false),
            (false, false, true, false),
        ];
        for (drag_active, hovered, window_hovered, expected) in visibility_cases {
            assert_eq!(
                controls_visible(drag_active, hovered, window_hovered),
                expected,
                "drag_active={drag_active} hovered={hovered} window_hovered={window_hovered}"
            );
        }
    }

    #[test]
    fn resize_rect_locks_ratio_and_anchors_opposite_side() {
        let start = PinRect {
            x: 100.0,
            y: 50.0,
            w: 400.0,
            h: 200.0,
        };
        let cases = [
            (
                ResizeEdge::Right,
                100.0,
                0.0,
                PinRect {
                    x: 100.0,
                    y: 50.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
            (
                ResizeEdge::Bottom,
                0.0,
                50.0,
                PinRect {
                    x: 100.0,
                    y: 50.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
            (
                ResizeEdge::Left,
                -100.0,
                0.0,
                PinRect {
                    x: 0.0,
                    y: 50.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
            (
                ResizeEdge::Top,
                0.0,
                -50.0,
                PinRect {
                    x: 100.0,
                    y: 0.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
            (
                ResizeEdge::BottomRight,
                100.0,
                10.0,
                PinRect {
                    x: 100.0,
                    y: 50.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
            (
                ResizeEdge::TopLeft,
                -100.0,
                -10.0,
                PinRect {
                    x: 0.0,
                    y: 0.0,
                    w: 500.0,
                    h: 250.0,
                },
            ),
        ];
        for (edge, dx, dy, expected) in cases {
            let got = resize_rect(start, edge, dx, dy, 2.0);
            assert!(
                (got.x - expected.x).abs() < 0.01
                    && (got.y - expected.y).abs() < 0.01
                    && (got.w - expected.w).abs() < 0.01
                    && (got.h - expected.h).abs() < 0.01,
                "edge {edge:?} dx={dx} dy={dy} got {got:?} want {expected:?}"
            );
        }
    }

    #[test]
    fn resize_rect_clamps_to_min_dimension() {
        let start = PinRect {
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 100.0,
        };
        let got = resize_rect(start, ResizeEdge::Right, -300.0, 0.0, 2.0);
        assert!(
            (got.h - 48.0).abs() < 0.01 && (got.w - 96.0).abs() < 0.01,
            "got {got:?}"
        );
    }

    #[test]
    fn drag_bounds_uses_the_latest_root_pointer() {
        let start = PinRect {
            x: 100.0,
            y: 50.0,
            w: 400.0,
            h: 200.0,
        };
        let pointer_start = (500.0, 250.0);
        let cases = [
            (
                Some(ResizeEdge::Right),
                (700.0, 250.0),
                PinRect {
                    x: 100.0,
                    y: 50.0,
                    w: 600.0,
                    h: 300.0,
                },
            ),
            (
                Some(ResizeEdge::Left),
                (300.0, 250.0),
                PinRect {
                    x: -100.0,
                    y: 50.0,
                    w: 600.0,
                    h: 300.0,
                },
            ),
            (
                None,
                (650.0, 300.0),
                PinRect {
                    x: 250.0,
                    y: 100.0,
                    w: 400.0,
                    h: 200.0,
                },
            ),
        ];
        for (edge, pointer, expected) in cases {
            let got = drag_bounds(start, edge, pointer_start, pointer, 2.0);
            assert_eq!(got, expected, "edge={edge:?} pointer={pointer:?}");
        }
    }

    #[test]
    fn accumulate_steps_emit_at_most_one_increment_per_event() {
        let mut remainder = 0.0;
        let cases = [
            (0.6, 0, 0.6),
            (0.6, 1, 0.2),
            (-0.6, 0, -0.6),
            (-0.6, -1, -0.2),
            (3.4, 1, 0.0),
            (-3.4, -1, 0.0),
            (0.0, 0, 0.0),
            (f32::NAN, 0, 0.0),
        ];
        for (notches, expected_steps, expected_remainder) in cases {
            assert_eq!(
                qol_gpui::scroll_list::accumulate_steps(&mut remainder, notches),
                expected_steps
            );
            assert!((remainder - expected_remainder).abs() < 0.001);
        }
    }

    #[test]
    fn action_row_fits_requires_room_for_circles() {
        let cases = [
            (400.0, 300.0, true),
            (202.0, 88.0, true),
            (201.0, 88.0, false),
            (202.0, 87.0, false),
            (48.0, 48.0, false),
        ];
        for (width, height, expected) in cases {
            assert_eq!(
                action_row_fits(width, height),
                expected,
                "size: {width}x{height}"
            );
        }
    }

    #[test]
    fn clamp_scale_factor_bounds_growth_and_shrink() {
        let cases = [
            (1.1, 400.0, 300.0, 1.1),
            (0.9, 400.0, 300.0, 0.9),
            (0.5, 60.0, 90.0, 0.8),
            (10.0, 3000.0, 2000.0, 4096.0 / 3000.0),
            (1.1, 0.0, 100.0, 1.0),
        ];
        for (factor, width, height, expected) in cases {
            let clamped = clamp_scale_factor(factor, width, height);
            assert!(
                (clamped - expected).abs() < 0.001,
                "factor={factor} size={width}x{height} got={clamped} want={expected}"
            );
        }
    }

    #[test]
    fn pin_display_size_grows_tiny_images_to_the_minimum() {
        let cases = [
            ((8.0, 3.0), (128.0, 48.0)),
            ((400.0, 300.0), (400.0, 300.0)),
            ((4000.0, 2.0), (4096.0, 2.048)),
            ((0.0, 10.0), (0.0, 10.0)),
        ];
        for (input, expected) in cases {
            let (width, height) = pin_display_size(input);
            assert!(
                (width - expected.0).abs() < 0.001 && (height - expected.1).abs() < 0.001,
                "input={input:?} got={width}x{height} want={expected:?}"
            );
        }
    }
}
