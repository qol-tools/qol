use qol_gpui::Icon;
use qol_gpui::Key;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context as _, Result};
use gpui::*;
use qol_gpui::color_wheel::{ColorWheel, ColorWheelPopup, WheelCallbacks, WheelStyle};
use qol_gpui::history::UndoHistory;
use qol_gpui::image::decode::{decode_file, DecodedImage};
use qol_gpui::kit::next_selectable;
use qol_gpui::monitor::{ActiveMonitor, MonitorTracker};
use qol_gpui::picture::fit::fit_within;
use qol_gpui::surface::{window_keys, OpenedSurface, Surface, SurfaceDismisser, WindowMemory};
use qol_gpui::text_edit::{self, TextField};
use qol_plugin_daemon::notification::send_notification;

use crate::capture::actions::ShotAction;
use crate::capture::annotation::{
    save_annotations, Annotation, LineAnnotation, NormalizedPoint, PenStroke, TextAnnotation,
};
use crate::capture::screenshot::CaptureFileReady;
use crate::config::CopyCommand;
use crate::ui::controls::{copy_actions, SurfaceControl};
use crate::ui::pinned::{PinnedContent, PinnedDismiss};
use crate::ui::preview::{MAX_THUMB_H, MAX_THUMB_W};
use crate::ui::shortcuts::shot_action_for_keystroke;

mod render;

const MAX_IMAGE_WIDTH: f32 = 1000.0;
const MAX_IMAGE_HEIGHT: f32 = 680.0;
const MIN_IMAGE_HEIGHT: f32 = 160.0;
const CONTROL_COUNT: usize = 7;
const PRIMARY_CONTROL: usize = 3;

pub(crate) struct EditorDocument {
    path: PathBuf,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    quit_on_close: bool,
}

#[derive(Default)]
struct TextCache {
    annotations: Vec<TextAnnotation>,
    width: f32,
    height: f32,
    scale: f32,
    lines: Vec<(gpui::ShapedLine, NormalizedPoint, Pixels)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct EditorLayout {
    image: (f32, f32),
    window: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PenWidth {
    Thin,
    Medium,
    Thick,
}

impl PenWidth {
    const ALL: [Self; 3] = [Self::Thin, Self::Medium, Self::Thick];

    fn label(self) -> &'static str {
        match self {
            Self::Thin => "Thin",
            Self::Medium => "Medium",
            Self::Thick => "Thick",
        }
    }

    fn screen_px(self) -> f32 {
        match self {
            Self::Thin => 3.0,
            Self::Medium => 5.0,
            Self::Thick => 9.0,
        }
    }

    fn text_px(self) -> f32 {
        match self {
            Self::Thin => 18.0,
            Self::Medium => 28.0,
            Self::Thick => 40.0,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Thin => Self::Medium,
            Self::Medium => Self::Thick,
            Self::Thick => Self::Thin,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorTool {
    Pen,
    Text,
}

impl EditorTool {
    const ALL: [Self; 2] = [Self::Pen, Self::Text];

    fn label(self) -> &'static str {
        match self {
            Self::Pen => "Pen",
            Self::Text => "Text",
        }
    }
}

#[derive(Clone, Debug)]
struct ActiveStroke {
    color: u32,
    width: f32,
    points: Vec<NormalizedPoint>,
    pointer: NormalizedPoint,
    straight: bool,
}

impl ActiveStroke {
    fn apply_straight(&mut self, straight: bool) -> bool {
        if self.straight == straight {
            return false;
        }
        if self.straight && !straight && self.points.last() != Some(&self.pointer) {
            self.points.push(self.pointer);
        }
        self.straight = straight;
        true
    }

    fn pen_points(&self) -> Vec<NormalizedPoint> {
        let mut points = self.points.clone();
        if points.last() != Some(&self.pointer) {
            points.push(self.pointer);
        }
        points
    }
}

struct ActiveText {
    origin: NormalizedPoint,
    color: u32,
    size: f32,
    field: TextField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorControl {
    Color,
    Undo,
    Redo,
    Action(ShotAction),
    Save,
    Pin,
}

impl EditorControl {
    fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Action(action) => action.label(),
            Self::Save => "Save",
            Self::Pin => SurfaceControl::Pin.label(),
        }
    }

    fn icon(self) -> Option<Icon> {
        match self {
            Self::Color => None,
            Self::Undo => Some(Icon::Undo),
            Self::Redo => Some(Icon::Redo),
            Self::Action(action) => Some(SurfaceControl::Action(action).icon()),
            Self::Save => Some(Icon::Tick),
            Self::Pin => Some(SurfaceControl::Pin.icon()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryAction {
    Undo,
    Redo,
}

impl HistoryAction {
    fn label(self) -> &'static str {
        match self {
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorOutput {
    Save,
    Pin,
    Action(ShotAction),
}

impl EditorOutput {
    fn trace_label(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Pin => "pin",
            Self::Action(ShotAction::Copy) => "copy",
            Self::Action(ShotAction::CopyPath) => "copy-path",
            Self::Action(ShotAction::OpenFolder) => "open-folder",
        }
    }

    fn pending_message(self) -> &'static str {
        match self {
            Self::Save => "Saving",
            Self::Pin => "Pinning",
            Self::Action(ShotAction::Copy) => "Copying edited screenshot",
            Self::Action(ShotAction::CopyPath) => "Copying screenshot path",
            Self::Action(ShotAction::OpenFolder) => "Opening screenshot folder",
        }
    }

    fn error_message(self) -> &'static str {
        match self {
            Self::Save => "Could not save screenshot",
            Self::Pin => "Could not pin screenshot",
            Self::Action(ShotAction::Copy) => "Could not copy edited screenshot",
            Self::Action(ShotAction::CopyPath) => "Could not copy screenshot path",
            Self::Action(ShotAction::OpenFolder) => "Could not open screenshot folder",
        }
    }

    fn perform(self, path: &std::path::Path, annotations: &[Annotation]) -> Result<()> {
        match self {
            Self::Save | Self::Pin => {
                if !annotations.is_empty() {
                    save_annotations(path, annotations, &qol_gpui::fonts::FACES)?;
                }
                Ok(())
            }
            Self::Action(action) => {
                perform_edit_action(path, annotations, |path| action.perform(path))
            }
        }
    }
}

fn perform_edit_action(
    path: &std::path::Path,
    annotations: &[Annotation],
    action: impl FnOnce(&std::path::Path) -> Result<()>,
) -> Result<()> {
    if annotations.is_empty() {
        return action(path);
    }
    let original = std::fs::read(path).with_context(|| {
        format!(
            "failed to snapshot screenshot before edit: {}",
            path.display()
        )
    })?;
    save_annotations(path, annotations, &qol_gpui::fonts::FACES)?;
    if let Err(error) = action(path) {
        if let Err(rollback_error) = qol_fs::atomic_write(path, &original) {
            return Err(anyhow::anyhow!(
                "{error:#}; failed to restore screenshot after action failure: \
                 {rollback_error:#}"
            ));
        }
        return Err(error);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorShortcut {
    History(HistoryAction),
    Output(EditorOutput),
}

struct ActiveWheel {
    generation: u64,
    popup: WindowHandle<ColorWheelPopup>,
}

fn editor_controls(default_copy_action: CopyCommand) -> [EditorControl; CONTROL_COUNT] {
    let actions = copy_actions(default_copy_action);
    [
        EditorControl::Color,
        EditorControl::Undo,
        EditorControl::Redo,
        EditorControl::Action(actions[0]),
        EditorControl::Action(actions[1]),
        EditorControl::Save,
        EditorControl::Pin,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorCommand {
    Close,
    MovePrevious,
    MoveNext,
    Activate,
    Undo,
    Redo,
    Save,
    Pin,
    Hue,
    Width,
    Text,
}

#[derive(Clone, Copy)]
pub(crate) struct EditorHint {
    pub(crate) key: Key,
    pub(crate) label: &'static str,
    pub(crate) priority: u8,
    pub(crate) pinned: bool,
}

pub(crate) struct EditorKeyRow {
    pub(crate) hint: Option<EditorHint>,
    bindings: &'static [(&'static str, EditorCommand)],
}

pub(crate) const EDITOR_KEY_ROWS: &[EditorKeyRow] = &[
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::ENTER,
            label: "activate",
            priority: 3,
            pinned: false,
        }),
        bindings: &[
            ("enter", EditorCommand::Activate),
            ("return", EditorCommand::Activate),
            ("space", EditorCommand::Activate),
        ],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::LEFT_RIGHT,
            label: "move",
            priority: 2,
            pinned: false,
        }),
        bindings: &[
            ("left", EditorCommand::MovePrevious),
            ("up", EditorCommand::MovePrevious),
            ("right", EditorCommand::MoveNext),
            ("down", EditorCommand::MoveNext),
            ("tab", EditorCommand::MoveNext),
        ],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('h'),
            label: "hue",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("h", EditorCommand::Hue)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('w'),
            label: "width",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("w", EditorCommand::Width)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('t'),
            label: "text",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("t", EditorCommand::Text)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('u'),
            label: "undo",
            priority: 1,
            pinned: false,
        }),
        bindings: &[("u", EditorCommand::Undo)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('s'),
            label: "save",
            priority: 1,
            pinned: false,
        }),
        bindings: &[("s", EditorCommand::Save)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('i'),
            label: "pin",
            priority: 1,
            pinned: false,
        }),
        bindings: &[("i", EditorCommand::Pin)],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::DRAG,
            label: "draw",
            priority: 0,
            pinned: false,
        }),
        bindings: &[],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::SHIFT,
            label: "line",
            priority: 0,
            pinned: false,
        }),
        bindings: &[],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::ESC,
            label: "close",
            priority: 0,
            pinned: true,
        }),
        bindings: &[
            ("escape", EditorCommand::Close),
            ("esc", EditorCommand::Close),
        ],
    },
    EditorKeyRow {
        hint: None,
        bindings: &[("r", EditorCommand::Redo)],
    },
];

struct EditorView {
    document: EditorDocument,
    history: UndoHistory<Annotation>,
    active_stroke: Option<ActiveStroke>,
    active_text: Option<ActiveText>,
    pen_color: u32,
    pen_width: PenWidth,
    tool: EditorTool,
    controls: [EditorControl; CONTROL_COUNT],
    default_copy_action: CopyCommand,
    selected: usize,
    output_pending: Option<EditorOutput>,
    output_error: Option<String>,
    image_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    color_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    text_cache: Rc<RefCell<TextCache>>,
    wheel_generation: u64,
    active_wheel: Option<ActiveWheel>,
    document_generation: u64,
    dismisser: SurfaceDismisser,
    focus_handle: FocusHandle,
}

std::thread_local! {
    static OPEN_EDITOR: RefCell<Option<OpenedSurface<EditorView>>> = const { RefCell::new(None) };
}

pub(crate) fn load(path: PathBuf, quit_on_close: bool) -> Result<EditorDocument> {
    let decoded = decode_file(&path, None)
        .with_context(|| format!("failed to decode screenshot: {}", path.display()))?;
    Ok(EditorDocument {
        path,
        image: decoded.image,
        width: decoded.width,
        height: decoded.height,
        quit_on_close,
    })
}

const OPEN_FAILED_TOAST: &str = "Could not open screenshot editor";
const EDITOR_BUSY_TOAST: &str = "Finish or close the current edit first";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditorOpen {
    Opened,
    Busy,
}

/// Waits for the capture file, loads it off the main thread and opens the
/// editor on it, reporting failures to the user. Every surface that hands
/// editing over calls this and then only decides what happens to its own
/// window; `true` means the editor took over.
pub(crate) async fn open_from(
    path: PathBuf,
    file_ready: CaptureFileReady,
    quit_on_close: bool,
    tracker: MonitorTracker,
    fallback_monitor: Option<ActiveMonitor>,
    cx: &mut AsyncApp,
) -> bool {
    let document_path = path.clone();
    let loaded = cx
        .background_spawn(async move {
            file_ready.wait()?;
            load(document_path, quit_on_close)
        })
        .await;
    let document = match loaded {
        Ok(document) => document,
        Err(error) => return report_open_failure("load-error", &path, error),
    };
    match cx.update(|cx| open(document, &tracker, fallback_monitor, cx)) {
        Ok(Ok(EditorOpen::Opened)) => true,
        Ok(Ok(EditorOpen::Busy)) => {
            qol_runtime::probe!("SHOT_EDIT", "phase=open result=busy");
            send_notification(EDITOR_BUSY_TOAST, &path.display().to_string());
            false
        }
        Ok(Err(error)) => report_open_failure("window-error", &path, error),
        Err(error) => report_open_failure("app-gone", &path, error),
    }
}

fn report_open_failure(result: &str, path: &Path, error: anyhow::Error) -> bool {
    qol_runtime::probe!("SHOT_EDIT", "phase=open result={result}");
    log::warn!("screenshot editor open failed: {error:#}");
    send_notification(OPEN_FAILED_TOAST, &path.display().to_string());
    false
}

pub(crate) fn open(
    document: EditorDocument,
    tracker: &MonitorTracker,
    fallback_monitor: Option<ActiveMonitor>,
    cx: &mut App,
) -> Result<EditorOpen> {
    let monitor = tracker
        .snapshot_monitor()
        .or(fallback_monitor)
        .ok_or_else(|| anyhow::anyhow!("no monitor state available for screenshot editor"))?;
    let layout = render::editor_layout(document.width, document.height, monitor.size());
    let min_size = render::editor_min_size(layout);
    let min_size = size(px(min_size.0), px(min_size.1));
    let mut document = Some(document);
    let existing = OPEN_EDITOR.with(|slot| slot.borrow_mut().take());
    if let Some(mut opened) = existing {
        match opened.update_view(cx, |view, _, _| view.can_replace_document()) {
            Some(true) => {
                let replaced = opened
                    .update_view(cx, |view, window, cx| {
                        let Some(document) = document.take() else {
                            return false;
                        };
                        view.replace_document(document, min_size, window, cx);
                        true
                    })
                    .unwrap_or(false);
                if replaced && opened.present_on(Some(&monitor), cx) {
                    qol_runtime::probe!(
                        "SHOT_EDIT",
                        "phase=opened image={}x{} window={:.0}x{:.0} reused=true",
                        layout.image.0,
                        layout.image.1,
                        layout.window.0,
                        layout.window.1
                    );
                    OPEN_EDITOR.with(|slot| *slot.borrow_mut() = Some(opened));
                    return Ok(EditorOpen::Opened);
                }
                OPEN_EDITOR.with(|slot| *slot.borrow_mut() = Some(opened));
                return Err(anyhow::anyhow!(
                    "existing screenshot editor could not be presented"
                ));
            }
            Some(false) => {
                let focused = opened.present_on(Some(&monitor), cx);
                OPEN_EDITOR.with(|slot| *slot.borrow_mut() = Some(opened));
                if focused {
                    return Ok(EditorOpen::Busy);
                }
                return Err(anyhow::anyhow!(
                    "existing screenshot editor could not be focused"
                ));
            }
            None => {}
        }
    }
    let document = document.ok_or_else(|| anyhow::anyhow!("missing screenshot editor document"))?;
    let opened = Surface::panel(WindowMemory::size_and_place(window_keys::SHOT_EDITOR))
        .title("QoL Shot Editor")
        .app_id(crate::PLUGIN_ID)
        .title_bar(crate::config::load().title_bar)
        .size(size(px(layout.window.0), px(layout.window.1)))
        .min_size(min_size)
        .show_focused_on(&monitor, cx, move |dismisser, _window, cx| {
            EditorView::new(document, dismisser, cx)
        })?;
    OPEN_EDITOR.with(|slot| *slot.borrow_mut() = Some(opened));
    qol_runtime::probe!(
        "SHOT_EDIT",
        "phase=opened image={}x{} window={:.0}x{:.0}",
        layout.image.0,
        layout.image.1,
        layout.window.0,
        layout.window.1
    );
    Ok(EditorOpen::Opened)
}

impl EditorView {
    fn new(document: EditorDocument, dismisser: SurfaceDismisser, cx: &mut Context<Self>) -> Self {
        cx.on_release(|view, cx| view.close_wheel_popup(cx))
            .detach();
        let default_copy_action = crate::config::load().shortcuts.copy_command;
        Self {
            document,
            history: UndoHistory::new(),
            active_stroke: None,
            active_text: None,
            pen_color: qol_gpui::kit::kit().palette.danger,
            pen_width: PenWidth::Medium,
            tool: EditorTool::Pen,
            controls: editor_controls(default_copy_action),
            default_copy_action,
            selected: PRIMARY_CONTROL,
            output_pending: None,
            output_error: None,
            image_bounds: Rc::new(Cell::new(None)),
            color_bounds: Rc::new(Cell::new(None)),
            text_cache: Rc::new(RefCell::new(TextCache::default())),
            wheel_generation: 0,
            active_wheel: None,
            document_generation: 0,
            dismisser,
            focus_handle: cx.focus_handle(),
        }
    }

    fn begin_canvas_press(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.tool {
            EditorTool::Pen => self.begin_stroke(event, window, cx),
            EditorTool::Text => self.begin_text(event, cx),
        }
    }

    fn begin_stroke(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.output_pending.is_some() {
            return;
        }
        let Some((point, width)) = self.pointer_stroke(event.position, false) else {
            return;
        };
        if self.active_stroke.is_some() {
            return;
        }
        self.output_error = None;
        self.active_stroke = Some(ActiveStroke {
            color: self.pen_color,
            width,
            points: vec![point],
            pointer: point,
            straight: event.modifiers.shift,
        });
        self.resettle_selection();
        cx.stop_propagation();
        cx.notify();
    }

    fn begin_text(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        self.commit_active_text(cx);
        let Some((origin, min_dim)) = self.pointer_point(event.position, false) else {
            return;
        };
        self.output_error = None;
        self.active_text = Some(ActiveText {
            origin,
            color: self.pen_color,
            size: self.pen_width.text_px() / min_dim,
            field: TextField::new(),
        });
        self.resettle_selection();
        cx.stop_propagation();
        cx.notify();
    }

    fn extend_stroke(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            return;
        }
        let Some((point, _)) = self.pointer_point(event.position, true) else {
            return;
        };
        let Some(stroke) = self.active_stroke.as_mut() else {
            return;
        };
        let straight = event.modifiers.shift;
        let mut changed = stroke.apply_straight(straight);
        if stroke.pointer != point {
            stroke.pointer = point;
            changed = true;
        }
        if !stroke.straight && stroke.points.last() != Some(&point) {
            stroke.points.push(point);
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn finish_stroke(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_stroke.is_none() {
            return;
        }
        let final_point = self
            .pointer_point(event.position, true)
            .map(|(point, _)| point);
        let straight = event.modifiers.shift;
        if let Some(stroke) = self.active_stroke.as_mut() {
            stroke.apply_straight(straight);
            if let Some(point) = final_point {
                stroke.pointer = point;
                if !stroke.straight && stroke.points.last() != Some(&point) {
                    stroke.points.push(point);
                }
            }
        }
        self.commit_active_stroke();
        cx.stop_propagation();
        cx.notify();
    }

    fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let straight = event.modifiers.shift;
        let Some(stroke) = self.active_stroke.as_mut() else {
            return;
        };
        if stroke.apply_straight(straight) {
            cx.notify();
        }
    }

    fn commit_active_stroke(&mut self) {
        let Some(stroke) = self.active_stroke.take() else {
            return;
        };
        let annotation = if stroke.straight {
            Annotation::Line(LineAnnotation {
                color: stroke.color,
                width: stroke.width,
                start: stroke.points[0],
                end: stroke.pointer,
            })
        } else {
            Annotation::Pen(PenStroke {
                color: stroke.color,
                width: stroke.width,
                points: stroke.pen_points(),
            })
        };
        if annotation.is_valid() {
            self.history.record(annotation);
        }
        self.resettle_selection();
    }

    fn active_annotation(&self) -> Option<Annotation> {
        let stroke = self.active_stroke.as_ref()?;
        Some(if stroke.straight {
            Annotation::Line(LineAnnotation {
                color: stroke.color,
                width: stroke.width,
                start: stroke.points[0],
                end: stroke.pointer,
            })
        } else {
            Annotation::Pen(PenStroke {
                color: stroke.color,
                width: stroke.width,
                points: stroke.pen_points(),
            })
        })
    }

    fn commit_active_text(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_text.take() else {
            return;
        };
        let text = active.field.into_text();
        let chars = text.chars().count();
        if !text.trim().is_empty() {
            let annotation = Annotation::Text(TextAnnotation {
                color: active.color,
                size: active.size,
                origin: active.origin,
                text,
            });
            if annotation.is_valid() {
                self.history.record(annotation);
            }
        }
        qol_runtime::probe!("SHOT_EDIT", "phase=text-commit chars={chars}");
        self.resettle_selection();
        cx.notify();
    }

    fn place_text_cursor(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.image_bounds.get() else {
            return;
        };
        let Some(active) = self.active_text.as_mut() else {
            return;
        };
        let display_width = bounds.size.width.to_f64() as f32;
        let display_height = bounds.size.height.to_f64() as f32;
        let min_dim = display_width.min(display_height);
        let font_px = (active.size * min_dim).max(1.0);
        let mut face = gpui::font(qol_theme::font_ui());
        face.weight = FontWeight(f32::from(qol_theme::text::WEIGHT_REGULAR));
        let advance = qol_gpui::text::shaped_width(window, "0", face.clone(), font_px).max(1.0);
        let origin_left = active.origin.x * bounds.size.width.to_f64() as f32;
        let left = bounds.origin.x.to_f64() as f32 + origin_left;
        let available = (bounds.size.width.to_f64() as f32 - origin_left).max(1.0);
        let visible = text_edit::visible_char_count(available, advance);
        let (view_start, windowed) =
            text_edit::TextFieldElement::new(&active.field, visible, advance)
                .with_marks()
                .measure(|shown| qol_gpui::text::shaped_width(window, shown, face.clone(), font_px))
                .shown_window();
        let x = (event.position.x.to_f64() as f32 - left).max(0.0);
        let cursor = view_start
            + render::caret_index_in_windowed(&windowed, x, |prefix| {
                qol_gpui::text::shaped_width(window, prefix, face.clone(), font_px)
            });
        active.field.set_cursor(cursor);
        active.field.clear_selection();
        cx.stop_propagation();
        cx.notify();
    }

    fn set_tool(&mut self, tool: EditorTool, cx: &mut Context<Self>) {
        if self.tool == tool {
            return;
        }
        self.commit_active_stroke();
        self.commit_active_text(cx);
        self.tool = tool;
        self.output_error = None;
        qol_runtime::probe!("SHOT_EDIT", "phase=tool tool={}", tool.label());
        cx.notify();
    }

    fn toggle_text_tool(&mut self, cx: &mut Context<Self>) {
        let tool = match self.tool {
            EditorTool::Pen => EditorTool::Text,
            EditorTool::Text => EditorTool::Pen,
        };
        self.set_tool(tool, cx);
    }

    fn pointer_point(
        &self,
        position: Point<Pixels>,
        clamp: bool,
    ) -> Option<(NormalizedPoint, f32)> {
        let bounds = self.image_bounds.get()?;
        let width = bounds.size.width.to_f64() as f32;
        let height = bounds.size.height.to_f64() as f32;
        render::normalized_pointer(bounds, position, clamp).map(|point| (point, width.min(height)))
    }

    fn pointer_stroke(
        &self,
        position: Point<Pixels>,
        clamp: bool,
    ) -> Option<(NormalizedPoint, f32)> {
        self.pointer_point(position, clamp)
            .map(|(point, min_dim)| (point, self.pen_width.screen_px() / min_dim))
    }

    fn set_pen_width(&mut self, width: PenWidth, cx: &mut Context<Self>) {
        self.commit_active_text(cx);
        self.pen_width = width;
        qol_runtime::probe!("SHOT_EDIT", "phase=width width={}", width.label());
        cx.notify();
    }

    fn cycle_pen_width(&mut self, cx: &mut Context<Self>) {
        let width = self.pen_width.next();
        self.set_pen_width(width, cx);
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.selected = next_selectable(self.selected, delta, CONTROL_COUNT, |index| {
            self.control_enabled(self.controls[index])
        });
        cx.notify();
    }

    /// Keeps the selection off a control that has just been disabled, so an
    /// undo that empties the history cannot leave the selection stranded.
    fn resettle_selection(&mut self) {
        if self.control_enabled(self.controls[self.selected]) {
            return;
        }
        let next = next_selectable(self.selected, 1, CONTROL_COUNT, |index| {
            self.control_enabled(self.controls[index])
        });
        self.selected = next;
    }

    fn activate_control(
        &mut self,
        control: EditorControl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.output_pending.is_some() {
            return;
        }
        self.commit_active_text(cx);
        if !self.control_enabled(control) {
            return;
        }
        self.selected = self
            .controls
            .iter()
            .position(|candidate| *candidate == control)
            .unwrap_or(0);
        match control {
            EditorControl::Color => self.open_color_wheel(window, cx),
            EditorControl::Undo => self.change_history(HistoryAction::Undo, cx),
            EditorControl::Redo => self.change_history(HistoryAction::Redo, cx),
            EditorControl::Action(action) => self.finish(EditorOutput::Action(action), window, cx),
            EditorControl::Save => self.finish(EditorOutput::Save, window, cx),
            EditorControl::Pin => self.finish(EditorOutput::Pin, window, cx),
        }
    }

    fn control_enabled(&self, control: EditorControl) -> bool {
        if self.output_pending.is_some() {
            return false;
        }
        match control {
            EditorControl::Color
            | EditorControl::Action(_)
            | EditorControl::Save
            | EditorControl::Pin => true,
            EditorControl::Undo => {
                self.active_stroke.is_some()
                    || self
                        .active_text
                        .as_ref()
                        .is_some_and(|active| !active.field.is_empty())
                    || self.history.can_undo()
            }
            EditorControl::Redo => {
                self.active_stroke.is_none()
                    && self.active_text.is_none()
                    && self.history.can_redo()
            }
        }
    }

    fn change_history(&mut self, action: HistoryAction, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        self.commit_active_stroke();
        let applied = match action {
            HistoryAction::Undo if self.history.can_undo() => {
                self.history.undo();
                true
            }
            HistoryAction::Redo if self.history.can_redo() => {
                self.history.redo();
                true
            }
            HistoryAction::Undo | HistoryAction::Redo => false,
        };
        self.output_error = None;
        qol_runtime::probe!(
            "SHOT_EDIT",
            "phase=history action={} result={} annotations={} can_undo={} can_redo={}",
            action.label(),
            if applied { "applied" } else { "empty" },
            self.history.len(),
            self.history.can_undo(),
            self.history.can_redo()
        );
        self.resettle_selection();
        cx.notify();
    }

    fn open_color_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anchor) = self.color_bounds.get() else {
            return;
        };
        self.close_wheel_popup(cx);
        self.wheel_generation = self.wheel_generation.wrapping_add(1);
        let generation = self.wheel_generation;
        let wheel = ColorWheel::open(&format!("#{:06x}", self.pen_color));
        let preview_parent = cx.weak_entity();
        let commit_parent = preview_parent.clone();
        let kit = qol_gpui::kit::kit();
        let Some(popup) = ColorWheelPopup::open(
            wheel,
            WheelStyle {
                bg: kit.grounds.menu.bg,
                border: kit.palette.accent,
                thumb_border: kit.grounds.pane.ink,
            },
            anchor,
            window,
            self.focus_handle.clone(),
            WheelCallbacks::new(
                move |value, cx| {
                    let _ = preview_parent.update(cx, |parent, cx| {
                        parent.preview_color(generation, &value, cx);
                    });
                },
                move |value, cx| {
                    let _ = commit_parent.update(cx, |parent, cx| {
                        parent.commit_color(generation, &value, cx);
                    });
                },
            ),
            cx,
        ) else {
            return;
        };
        self.active_wheel = Some(ActiveWheel { generation, popup });
        cx.notify();
    }

    fn preview_color(&mut self, generation: u64, value: &str, cx: &mut Context<Self>) {
        let Some(active) = self.active_wheel.as_ref() else {
            return;
        };
        if active.generation != generation {
            return;
        }
        if let Some(color) = parse_rgb24(value) {
            self.pen_color = color;
            cx.notify();
        }
    }

    fn commit_color(&mut self, generation: u64, value: &str, cx: &mut Context<Self>) {
        self.preview_color(generation, value, cx);
        if self
            .active_wheel
            .as_ref()
            .is_some_and(|active| active.generation == generation)
        {
            self.active_wheel = None;
        }
        cx.notify();
    }

    fn close_wheel_popup(&mut self, cx: &mut App) {
        let Some(active) = self.active_wheel.take() else {
            return;
        };
        let _ = active
            .popup
            .update(cx, |_, window, _| window.remove_window());
    }

    fn can_replace_document(&self) -> bool {
        self.output_pending.is_none()
            && !self.history.can_undo()
            && !self.history.can_redo()
            && self.active_stroke.is_none()
            && self
                .active_text
                .as_ref()
                .is_none_or(|active| active.field.text().trim().is_empty())
    }

    fn replace_document(
        &mut self,
        document: EditorDocument,
        min_size: Size<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_wheel_popup(cx);
        let previous = std::mem::replace(&mut self.document, document);
        let _ = window.drop_image(previous.image);
        self.document_generation = self.document_generation.wrapping_add(1);
        self.history = UndoHistory::new();
        self.active_stroke = None;
        self.active_text = None;
        self.tool = EditorTool::Pen;
        self.pen_width = PenWidth::Medium;
        self.pen_color = qol_gpui::kit::kit().palette.danger;
        self.selected = PRIMARY_CONTROL;
        self.output_pending = None;
        self.output_error = None;
        self.image_bounds.set(None);
        self.color_bounds.set(None);
        *self.text_cache.borrow_mut() = TextCache::default();
        self.dismisser.set_min_size(min_size);
        cx.notify();
    }

    fn finish(&mut self, output: EditorOutput, window: &mut Window, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        self.commit_active_stroke();
        self.commit_active_text(cx);
        if output == EditorOutput::Save && self.history.is_empty() {
            self.close(cx);
            return;
        }
        let entity = cx.weak_entity();
        let window_handle = window.window_handle();
        let document_generation = self.document_generation;
        self.output_pending = Some(output);
        self.output_error = None;
        let path = self.document.path.clone();
        let annotations = self.history.applied().to_vec();
        let annotation_count = annotations.len();
        let action = output.trace_label();
        qol_runtime::probe!(
            "SHOT_EDIT",
            "phase=output-request action={action} annotations={annotation_count}"
        );
        // A pin has to show the saved pixels, so it takes the image the worker
        // decodes rather than the path, which gpui may still hold cached.
        let task = cx.background_spawn(async move {
            output.perform(&path, &annotations)?;
            match output {
                EditorOutput::Pin => decode_file(&path, None).map(Some),
                EditorOutput::Save | EditorOutput::Action(_) => Ok(None),
            }
        });
        cx.spawn(async move |_view, cx| {
            let result = task.await;
            let _ = cx.update_window(window_handle, move |_, window, cx| {
                let _ = entity.update(cx, move |view, cx| {
                    if view.document_generation != document_generation {
                        return;
                    }
                    view.output_pending = None;
                    match result {
                        Ok(pinned_image) => {
                            qol_runtime::probe!(
                                "SHOT_EDIT",
                                "phase=output action={action} result=ok annotations={annotation_count}"
                            );
                            if annotation_count > 0 {
                                // The file the surfaces paint from just changed
                                // underneath gpui's decode of it.
                                qol_gpui::image::forget_cached_file(view.document.path.clone(), cx);
                            }
                            match (output, pinned_image) {
                                (EditorOutput::Pin, Some(decoded)) => {
                                    view.pin_edited(decoded, window, cx);
                                }
                                (output, _) => {
                                    let title = match output {
                                        EditorOutput::Save | EditorOutput::Pin => {
                                            "Screenshot updated"
                                        }
                                        EditorOutput::Action(action) => action.done_message(),
                                    };
                                    send_notification(
                                        title,
                                        &view.document.path.display().to_string(),
                                    );
                                    view.close(cx);
                                }
                            }
                        }
                        Err(error) => {
                            qol_runtime::probe!(
                                "SHOT_EDIT",
                                "phase=output action={action} result=error"
                            );
                            log::warn!("screenshot editor output failed: {error:#}");
                            view.output_error = Some(output.error_message().to_string());
                            cx.notify();
                        }
                    }
                });
            });
        })
        .detach();
    }

    /// Pins the image just saved by the editor and stands down: the pin owns
    /// the screenshot from here, as it does when pinned from the preview.
    fn pin_edited(&mut self, decoded: DecodedImage, window: &mut Window, cx: &mut Context<Self>) {
        let content = PinnedContent {
            path: self.document.path.clone(),
            image: Some(decoded.image),
            size: fit_within(
                (decoded.width as f32, decoded.height as f32),
                (MAX_THUMB_W, MAX_THUMB_H),
                false,
            ),
            file_ready: CaptureFileReady::ready(),
            started_at: Instant::now(),
        };
        let dismiss = if self.document.quit_on_close {
            PinnedDismiss::Quit
        } else {
            PinnedDismiss::Remove
        };
        if !crate::ui::pinned::open_at_cursor(content, dismiss, None, "surface=editor", window, cx)
        {
            cx.notify();
            return;
        }
        if self.document.quit_on_close {
            // The pin owns the process now; quitting would take it down too.
            window.remove_window();
            return;
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        self.close_wheel_popup(cx);
        if self.document.quit_on_close {
            cx.quit();
            return;
        }
        self.dismisser.dismiss(cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_text.is_some() {
            if matches!(event.keystroke.key.as_str(), "escape" | "enter" | "return") {
                self.commit_active_text(cx);
                cx.stop_propagation();
                return;
            }
            if let Some(active) = self.active_text.as_mut() {
                text_edit::apply_edit_key(&mut active.field, &event.keystroke, cx);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(shortcut) =
            editor_shortcut(event.keystroke.key.as_str(), event.keystroke.modifiers)
        {
            match shortcut {
                EditorShortcut::History(action) => self.change_history(action, cx),
                EditorShortcut::Output(output) => self.finish(output, window, cx),
            }
            return;
        }
        if let Some(action) =
            shot_action_for_keystroke(&event.keystroke, copy_actions(self.default_copy_action)[0])
        {
            if matches!(action, ShotAction::Copy | ShotAction::CopyPath) {
                self.finish(EditorOutput::Action(action), window, cx);
                return;
            }
        }
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(command) = editor_command_for_key(event.keystroke.key.as_str()) else {
            return;
        };
        match command {
            EditorCommand::Close => self.close(cx),
            EditorCommand::MovePrevious => self.move_selection(-1, cx),
            EditorCommand::MoveNext => self.move_selection(1, cx),
            EditorCommand::Activate => {
                self.activate_control(self.controls[self.selected], window, cx)
            }
            EditorCommand::Undo => self.change_history(HistoryAction::Undo, cx),
            EditorCommand::Redo => self.change_history(HistoryAction::Redo, cx),
            EditorCommand::Save => self.finish(EditorOutput::Save, window, cx),
            EditorCommand::Pin => self.finish(EditorOutput::Pin, window, cx),
            EditorCommand::Hue => self.open_color_wheel(window, cx),
            EditorCommand::Width => self.cycle_pen_width(cx),
            EditorCommand::Text => self.toggle_text_tool(cx),
        }
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn parse_rgb24(value: &str) -> Option<u32> {
    let (red, green, blue) = qol_color::parse_hex_color(value)?;
    Some(qol_color::rgb24(red, green, blue))
}

fn editor_shortcut(key: &str, modifiers: Modifiers) -> Option<EditorShortcut> {
    let secondary = Modifiers::secondary_key();
    if key.eq_ignore_ascii_case("z") && modifiers == secondary {
        return Some(EditorShortcut::History(HistoryAction::Undo));
    }
    let secondary_shift = Modifiers {
        shift: true,
        ..secondary
    };
    if key.eq_ignore_ascii_case("z") && modifiers == secondary_shift {
        return Some(EditorShortcut::History(HistoryAction::Redo));
    }
    if key.eq_ignore_ascii_case("y") && modifiers == secondary {
        return Some(EditorShortcut::History(HistoryAction::Redo));
    }
    if key.eq_ignore_ascii_case("s") && modifiers == secondary {
        return Some(EditorShortcut::Output(EditorOutput::Save));
    }
    None
}

fn editor_command_for_key(key: &str) -> Option<EditorCommand> {
    EDITOR_KEY_ROWS
        .iter()
        .flat_map(|row| row.bindings.iter())
        .find(|binding| binding.0 == key)
        .map(|binding| binding.1)
}

#[cfg(test)]
mod tests {
    use super::{
        editor_controls, editor_shortcut, perform_edit_action, ActiveStroke, EditorControl,
        EditorOutput, EditorShortcut, HistoryAction, PenWidth,
    };
    use crate::capture::actions::ShotAction;
    use crate::capture::annotation::{Annotation, NormalizedPoint, PenStroke, TextAnnotation};
    use crate::config::CopyCommand;
    use gpui::Modifiers;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn releasing_shift_keeps_the_straight_endpoint_in_the_pen_path() {
        let start = NormalizedPoint { x: 0.1, y: 0.2 };
        let end = NormalizedPoint { x: 0.8, y: 0.7 };
        let mut stroke = ActiveStroke {
            color: 0xff0000,
            width: 0.01,
            points: vec![start],
            pointer: end,
            straight: true,
        };
        assert!(stroke.apply_straight(false));
        assert!(!stroke.apply_straight(false));
        assert_eq!(stroke.points, vec![start, end]);
        assert_eq!(stroke.pen_points(), vec![start, end]);
        stroke.pointer = NormalizedPoint { x: 0.9, y: 0.6 };
        assert_eq!(
            stroke.pen_points(),
            vec![start, end, NormalizedPoint { x: 0.9, y: 0.6 }]
        );
    }

    #[test]
    fn editor_shortcuts_accept_standard_chords_only() {
        let secondary = Modifiers::secondary_key();
        let secondary_shift = Modifiers {
            shift: true,
            ..secondary
        };
        let secondary_alt = Modifiers {
            alt: true,
            ..secondary
        };
        let cases = [
            (
                "z",
                secondary,
                Some(EditorShortcut::History(HistoryAction::Undo)),
            ),
            (
                "Z",
                secondary,
                Some(EditorShortcut::History(HistoryAction::Undo)),
            ),
            (
                "z",
                secondary_shift,
                Some(EditorShortcut::History(HistoryAction::Redo)),
            ),
            (
                "y",
                secondary,
                Some(EditorShortcut::History(HistoryAction::Redo)),
            ),
            (
                "s",
                secondary,
                Some(EditorShortcut::Output(EditorOutput::Save)),
            ),
            ("c", secondary, None),
            ("z", secondary_alt, None),
            ("c", secondary_alt, None),
            ("z", Modifiers::none(), None),
            ("x", secondary, None),
        ];
        for (key, modifiers, expected) in cases {
            assert_eq!(
                editor_shortcut(key, modifiers),
                expected,
                "key={key} modifiers={modifiers:?}"
            );
        }
    }

    #[test]
    fn editor_controls_follow_the_default_copy_action() {
        let cases = [
            (
                CopyCommand::CopyImage,
                [
                    EditorControl::Color,
                    EditorControl::Undo,
                    EditorControl::Redo,
                    EditorControl::Action(ShotAction::Copy),
                    EditorControl::Action(ShotAction::CopyPath),
                    EditorControl::Save,
                    EditorControl::Pin,
                ],
            ),
            (
                CopyCommand::CopyPath,
                [
                    EditorControl::Color,
                    EditorControl::Undo,
                    EditorControl::Redo,
                    EditorControl::Action(ShotAction::CopyPath),
                    EditorControl::Action(ShotAction::Copy),
                    EditorControl::Save,
                    EditorControl::Pin,
                ],
            ),
        ];

        for (copy_command, expected) in cases {
            assert_eq!(editor_controls(copy_command), expected);
        }
    }

    #[test]
    fn pen_width_cycles_through_every_preset() {
        let cycle = [
            PenWidth::Thin,
            PenWidth::Medium,
            PenWidth::Thick,
            PenWidth::Thin,
        ];
        for pair in cycle.windows(2) {
            assert_eq!(pair[0].next(), pair[1]);
        }
    }

    #[test]
    fn text_sizes_follow_pen_width_order() {
        assert!(PenWidth::Thin.text_px() < PenWidth::Medium.text_px());
        assert!(PenWidth::Medium.text_px() < PenWidth::Thick.text_px());
    }

    fn temp_image(width: u32, height: u32) -> (std::path::PathBuf, image::RgbaImage) {
        let path = std::env::temp_dir().join(format!(
            "qol-shot-editor-{}-{}.png",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([1, 2, 3, 255]));
        image::DynamicImage::ImageRgba8(image.clone())
            .save(&path)
            .unwrap();
        (path, image)
    }

    fn temp_screenshot() -> (std::path::PathBuf, image::RgbaImage) {
        temp_image(20, 20)
    }

    fn dot(color: u32, x: f32, y: f32) -> Annotation {
        Annotation::Pen(PenStroke {
            color,
            width: 0.1,
            points: vec![NormalizedPoint { x, y }],
        })
    }

    /// The editor rewrites the screenshot in place, so a pinned image handed back
    /// to the editor has to be redrawn from the file, not from the pixels a
    /// surface decoded before the first edit.
    #[test]
    fn a_second_edit_paints_onto_the_first_one() {
        let (path, _) = temp_screenshot();

        EditorOutput::Save
            .perform(&path, &[dot(0xff0000, 0.25, 0.5)])
            .unwrap();
        EditorOutput::Pin
            .perform(&path, &[dot(0x0000ff, 0.75, 0.5)])
            .unwrap();

        let painted = image::open(&path).unwrap().to_rgba8();
        assert_eq!(*painted.get_pixel(5, 10), image::Rgba([255, 0, 0, 255]));
        assert_eq!(*painted.get_pixel(15, 10), image::Rgba([0, 0, 255, 255]));
        std::fs::remove_file(path).unwrap();
    }

    /// Nothing drawn means nothing written, which is what lets the surfaces keep
    /// the decode they already hold.
    #[test]
    fn an_output_without_strokes_leaves_the_file_untouched() {
        let (path, _) = temp_screenshot();
        let before = std::fs::read(&path).unwrap();

        EditorOutput::Save.perform(&path, &[]).unwrap();
        EditorOutput::Pin.perform(&path, &[]).unwrap();
        perform_edit_action(&path, &[], |_| Ok(())).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_edit_action_restores_the_original_screenshot() {
        let (path, original) = temp_screenshot();
        let strokes = [dot(0xff0000, 0.5, 0.5)];

        let result = perform_edit_action(&path, &strokes, |edited| {
            let painted = image::open(edited).unwrap().to_rgba8();
            assert_eq!(*painted.get_pixel(10, 10), image::Rgba([255, 0, 0, 255]));
            anyhow::bail!("clipboard failed")
        });

        assert!(result.is_err());
        assert_eq!(image::open(&path).unwrap().to_rgba8(), original);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn saving_a_text_annotation_paints_the_screenshot() {
        let (path, original) = temp_image(80, 40);
        let background = *original.get_pixel(0, 0);
        let annotations = [Annotation::Text(TextAnnotation {
            color: 0xffffff,
            size: 0.4,
            origin: NormalizedPoint { x: 0.1, y: 0.1 },
            text: "A".to_string(),
        })];

        EditorOutput::Save.perform(&path, &annotations).unwrap();

        let painted = image::open(&path).unwrap().to_rgba8();
        let changed = (0..30).any(|y| (0..30).any(|x| *painted.get_pixel(x, y) != background));
        assert!(changed);
        assert_eq!(*painted.get_pixel(79, 39), background);
        std::fs::remove_file(path).unwrap();
    }
}
