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

mod objects;
mod render;

use objects::{Drawing, Transform};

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
    shaped: Vec<ShapedText>,
}

struct ShapedText {
    lines: Vec<gpui::ShapedLine>,
    line_height: Pixels,
    size: (f32, f32),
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
    Select,
    Pen,
    Text,
}

impl EditorTool {
    const ALL: [Self; 3] = [Self::Select, Self::Pen, Self::Text];
    const DEFAULT: Self = Self::Select;

    fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Pen => "Draw",
            Self::Text => "Text",
        }
    }

    const fn falls_back_to_select(self) -> bool {
        match self {
            Self::Select | Self::Text => true,
            Self::Pen => false,
        }
    }

    fn after_use(self) -> Self {
        if self.falls_back_to_select() {
            Self::DEFAULT
        } else {
            self
        }
    }

    fn for_canvas_press(self, text_open: bool) -> Self {
        if text_open {
            Self::Text.after_use()
        } else {
            self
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

    fn follow(&mut self, point: NormalizedPoint) -> bool {
        let moved = self.pointer != point;
        self.pointer = point;
        if !self.straight && self.points.last() != Some(&point) {
            self.points.push(point);
            return true;
        }
        moved
    }

    fn pen_points(&self) -> Vec<NormalizedPoint> {
        let mut points = self.points.clone();
        if points.last() != Some(&self.pointer) {
            points.push(self.pointer);
        }
        points
    }

    fn annotation(&self) -> Annotation {
        if self.straight {
            Annotation::Line(LineAnnotation {
                color: self.color,
                width: self.width,
                start: self.points[0],
                end: self.pointer,
            })
        } else {
            Annotation::Pen(PenStroke {
                color: self.color,
                width: self.width,
                points: self.pen_points(),
            })
        }
    }
}

struct ActiveText {
    origin: NormalizedPoint,
    color: u32,
    size: f32,
    above: Vec<String>,
    field: TextField,
    below: Vec<String>,
}

impl ActiveText {
    fn new(origin: NormalizedPoint, color: u32, size: f32) -> Self {
        Self {
            origin,
            color,
            size,
            above: Vec::new(),
            field: TextField::new(),
            below: Vec::new(),
        }
    }

    fn field_line(&self) -> usize {
        self.above.len()
    }

    fn lines(&self) -> impl Iterator<Item = &str> {
        self.above
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(self.field.text()))
            .chain(self.below.iter().map(String::as_str))
    }

    fn text(&self) -> String {
        self.lines().collect::<Vec<_>>().join("\n")
    }

    fn is_empty(&self) -> bool {
        self.above.is_empty() && self.below.is_empty() && self.field.is_empty()
    }

    fn break_line(&mut self) {
        self.field.delete_selection();
        let text = self.field.text().to_string();
        let split = text
            .char_indices()
            .nth(self.field.cursor())
            .map_or(text.len(), |(index, _)| index);
        let (before, after) = text.split_at(split);
        let before = before.to_string();
        self.field = TextField::with_text(after);
        self.field.set_cursor(0);
        self.above.push(before);
    }

    fn join_previous(&mut self) -> bool {
        if self.field.cursor() != 0 || self.field.selected_range().is_some() {
            return false;
        }
        let Some(previous) = self.above.pop() else {
            return false;
        };
        let column = previous.chars().count();
        self.field = TextField::with_text(previous + self.field.text());
        self.field.set_cursor(column);
        true
    }

    fn join_next(&mut self) -> bool {
        if self.field.cursor() != self.field.char_len()
            || self.field.selected_range().is_some()
            || self.below.is_empty()
        {
            return false;
        }
        let next = self.below.remove(0);
        let column = self.field.cursor();
        self.field = TextField::with_text(format!("{}{next}", self.field.text()));
        self.field.set_cursor(column);
        true
    }

    fn move_line(&mut self, delta: isize) -> bool {
        let Some(target) = self.field_line().checked_add_signed(delta) else {
            return false;
        };
        if target > self.above.len() + self.below.len() {
            return false;
        }
        let column = self.field.cursor();
        self.focus_line(target, column);
        true
    }

    fn focus_line(&mut self, line: usize, column: usize) {
        if line != self.field_line() {
            let mut lines = std::mem::take(&mut self.above);
            lines.push(std::mem::take(&mut self.field).into_text());
            lines.append(&mut self.below);
            let line = line.min(lines.len() - 1);
            self.below = lines.split_off(line + 1);
            let current = lines.pop().unwrap_or_default();
            self.above = lines;
            self.field = TextField::with_text(current);
        }
        self.field.set_cursor(column);
        self.field.clear_selection();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DragKind {
    Move,
    Scale {
        anchor: NormalizedPoint,
        corner: NormalizedPoint,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct ObjectDrag {
    index: usize,
    original: Annotation,
    grab: NormalizedPoint,
    kind: DragKind,
    transform: Option<Transform>,
}

impl ObjectDrag {
    fn follow(&mut self, pointer: NormalizedPoint, image: (f32, f32)) -> bool {
        let transform = match self.kind {
            DragKind::Move => Transform::Move {
                dx: pointer.x - self.grab.x,
                dy: pointer.y - self.grab.y,
            },
            DragKind::Scale { anchor, corner } => {
                let pixel = |point: NormalizedPoint| (point.x * image.0, point.y * image.1);
                Transform::Scale {
                    anchor,
                    factor: objects::scale_factor(pixel(anchor), pixel(corner), pixel(pointer)),
                }
            }
        };
        let changed = self.transform != Some(transform);
        self.transform = Some(transform);
        changed
    }

    fn annotation(&self) -> Annotation {
        match self.transform {
            Some(transform) => objects::transformed(&self.original, transform),
            None => self.original.clone(),
        }
    }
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
enum TextEnd {
    Commit,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditorCommand {
    Close,
    MovePrevious,
    MoveNext,
    Activate,
    Undo,
    Redo,
    Pin,
    Hue,
    Width,
    Tool(EditorTool),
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
            key: Key::letter('s'),
            label: "select",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("s", EditorCommand::Tool(EditorTool::Select))],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('d'),
            label: "draw",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("d", EditorCommand::Tool(EditorTool::Pen))],
    },
    EditorKeyRow {
        hint: Some(EditorHint {
            key: Key::letter('t'),
            label: "text",
            priority: 2,
            pinned: false,
        }),
        bindings: &[("t", EditorCommand::Tool(EditorTool::Text))],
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
            key: Key::letter('s').secondary(),
            label: "save",
            priority: 1,
            pinned: false,
        }),
        bindings: &[],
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
    drawing: Drawing,
    selected_object: Option<usize>,
    object_drag: Option<ObjectDrag>,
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
            drawing: Drawing::default(),
            selected_object: None,
            object_drag: None,
            active_stroke: None,
            active_text: None,
            pen_color: qol_gpui::kit::kit().palette.danger,
            pen_width: PenWidth::Medium,
            tool: EditorTool::DEFAULT,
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
        let text_open = self.active_text.is_some();
        if text_open {
            self.end_text(TextEnd::Commit, cx);
        }
        match self.tool.for_canvas_press(text_open) {
            EditorTool::Select => self.begin_object_press(event, cx),
            EditorTool::Pen => self.begin_stroke(event, window, cx),
            EditorTool::Text => self.begin_text(event, cx),
        }
    }

    fn image_size(&self) -> Option<(f32, f32)> {
        let bounds = self.image_bounds.get()?;
        Some((
            bounds.size.width.to_f64() as f32,
            bounds.size.height.to_f64() as f32,
        ))
    }

    fn object_bounds(&self, index: usize, image: (f32, f32)) -> Option<objects::Rect> {
        let annotation = self.drawing.annotations().get(index)?;
        let text_size = render::text_size(&self.text_cache.borrow(), annotation, image);
        Some(objects::bounds(annotation, image, text_size))
    }

    fn object_at(&self, point: (f32, f32), image: (f32, f32)) -> Option<usize> {
        let cache = self.text_cache.borrow();
        self.drawing
            .annotations()
            .iter()
            .enumerate()
            .rev()
            .find(|(_, annotation)| {
                let text_size = render::text_size(&cache, annotation, image);
                objects::hits(annotation, point, image, text_size)
            })
            .map(|(index, _)| index)
    }

    fn begin_object_press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        let (Some((grab, _)), Some(image)) =
            (self.pointer_point(event.position, false), self.image_size())
        else {
            return;
        };
        let point = (grab.x * image.0, grab.y * image.1);
        let handle = self.selected_object.and_then(|index| {
            let rect = self.object_bounds(index, image)?;
            let corner = objects::handle_at(rect, point)?;
            let corners = rect.padded(objects::SELECTION_PAD_PX).corners();
            let normalized = |(x, y): (f32, f32)| NormalizedPoint {
                x: x / image.0,
                y: y / image.1,
            };
            Some((
                index,
                DragKind::Scale {
                    anchor: normalized(corners[(corner + 2) % 4]),
                    corner: grab,
                },
            ))
        });
        let target = handle.or_else(|| {
            self.object_at(point, image)
                .map(|index| (index, DragKind::Move))
        });
        self.output_error = None;
        self.selected_object = target.map(|(index, _)| index);
        self.object_drag = target.and_then(|(index, kind)| {
            Some(ObjectDrag {
                index,
                original: self.drawing.annotations().get(index)?.clone(),
                grab,
                kind,
                transform: None,
            })
        });
        cx.stop_propagation();
        cx.notify();
    }

    fn drag_object(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if self.object_drag.is_none() {
            return false;
        }
        if !event.dragging() {
            return true;
        }
        let (Some((pointer, _)), Some(image)) =
            (self.pointer_point(event.position, true), self.image_size())
        else {
            return true;
        };
        if let Some(drag) = self.object_drag.as_mut() {
            if drag.follow(pointer, image) {
                cx.notify();
            }
        }
        true
    }

    fn release_object(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.object_drag.take() else {
            return false;
        };
        if self.drawing.replace(drag.index, drag.annotation()) {
            qol_runtime::probe!(
                "SHOT_EDIT",
                "phase=object-edit kind={}",
                match drag.kind {
                    DragKind::Move => "move",
                    DragKind::Scale { .. } => "scale",
                }
            );
        }
        self.resettle_selection();
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_object.take() else {
            return;
        };
        self.object_drag = None;
        if self.drawing.remove(index) {
            qol_runtime::probe!("SHOT_EDIT", "phase=object-delete");
        }
        self.resettle_selection();
        cx.notify();
    }

    fn clear_selection(&mut self) {
        self.selected_object = None;
        self.object_drag = None;
    }

    fn shown_annotations(&self) -> Vec<Annotation> {
        let mut annotations = self.drawing.annotations().to_vec();
        if let Some(drag) = self.object_drag.as_ref() {
            if let Some(slot) = annotations.get_mut(drag.index) {
                *slot = drag.annotation();
            }
        }
        if let Some(active) = self.active_annotation() {
            annotations.push(active);
        }
        annotations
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
        let Some((origin, min_dim)) = self.pointer_point(event.position, false) else {
            return;
        };
        self.output_error = None;
        self.active_text = Some(ActiveText::new(
            origin,
            self.pen_color,
            self.pen_width.text_px() / min_dim,
        ));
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
        if self.drag_object(event, cx) || !event.dragging() {
            return;
        }
        let Some((point, _)) = self.pointer_point(event.position, true) else {
            return;
        };
        let Some(stroke) = self.active_stroke.as_mut() else {
            return;
        };
        let straightened = stroke.apply_straight(event.modifiers.shift);
        if stroke.follow(point) || straightened {
            cx.notify();
        }
    }

    fn finish_stroke(
        &mut self,
        event: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.release_object(cx) || self.active_stroke.is_none() {
            return;
        }
        let final_point = self
            .pointer_point(event.position, true)
            .map(|(point, _)| point);
        let straight = event.modifiers.shift;
        if let Some(stroke) = self.active_stroke.as_mut() {
            stroke.apply_straight(straight);
            if let Some(point) = final_point {
                stroke.follow(point);
            }
        }
        self.commit_active_stroke();
        self.finish_tool_use(cx);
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
        let annotation = stroke.annotation();
        if annotation.is_valid() {
            self.drawing.add(annotation);
        }
        self.resettle_selection();
    }

    fn active_annotation(&self) -> Option<Annotation> {
        self.active_stroke.as_ref().map(ActiveStroke::annotation)
    }

    fn commit_active_text(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_text.take() else {
            return;
        };
        let text = active.text().trim_end().to_string();
        let chars = text.chars().count();
        if !text.trim().is_empty() {
            let annotation = Annotation::Text(TextAnnotation {
                color: active.color,
                size: active.size,
                origin: active.origin,
                text,
            });
            if annotation.is_valid() {
                self.drawing.add(annotation);
            }
        }
        qol_runtime::probe!("SHOT_EDIT", "phase=text-commit chars={chars}");
        self.resettle_selection();
        cx.notify();
    }

    fn cancel_active_text(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_text.take() else {
            return;
        };
        let chars = active.text().chars().count();
        qol_runtime::probe!("SHOT_EDIT", "phase=text-cancel chars={chars}");
        self.resettle_selection();
        cx.notify();
    }

    fn end_text(&mut self, end: TextEnd, cx: &mut Context<Self>) {
        match end {
            TextEnd::Commit => self.commit_active_text(cx),
            TextEnd::Cancel => self.cancel_active_text(cx),
        }
        self.finish_tool_use(cx);
    }

    fn finish_tool_use(&mut self, cx: &mut Context<Self>) {
        self.set_tool(self.tool.after_use(), cx);
    }

    fn place_text_cursor(&mut self, line: usize, cursor: usize, cx: &mut Context<Self>) {
        let Some(active) = self.active_text.as_mut() else {
            return;
        };
        active.focus_line(line, cursor);
        cx.notify();
    }

    fn on_text_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let key = keystroke.key.as_str();
        match key {
            "escape" | "esc" => {
                self.end_text(TextEnd::Cancel, cx);
                return;
            }
            "enter" | "return" if !keystroke.modifiers.shift => {
                self.end_text(TextEnd::Commit, cx);
                return;
            }
            _ => {}
        }
        let Some(active) = self.active_text.as_mut() else {
            return;
        };
        let handled = match key {
            "enter" | "return" => {
                active.break_line();
                true
            }
            "backspace" => active.join_previous(),
            "delete" => active.join_next(),
            "up" => active.move_line(-1),
            "down" => active.move_line(1),
            _ => false,
        };
        if !handled {
            text_edit::apply_edit_key(&mut active.field, keystroke, cx);
        }
        cx.notify();
    }

    fn set_tool(&mut self, tool: EditorTool, cx: &mut Context<Self>) {
        if self.tool == tool {
            return;
        }
        self.commit_active_stroke();
        self.commit_active_text(cx);
        self.clear_selection();
        self.tool = tool;
        self.output_error = None;
        qol_runtime::probe!("SHOT_EDIT", "phase=tool tool={}", tool.label());
        cx.notify();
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
                        .is_some_and(|active| !active.is_empty())
                    || self.drawing.can_undo()
            }
            EditorControl::Redo => {
                self.active_stroke.is_none()
                    && self.active_text.is_none()
                    && self.drawing.can_redo()
            }
        }
    }

    fn change_history(&mut self, action: HistoryAction, cx: &mut Context<Self>) {
        if self.output_pending.is_some() {
            return;
        }
        self.commit_active_stroke();
        self.clear_selection();
        let applied = match action {
            HistoryAction::Undo if self.drawing.can_undo() => {
                self.drawing.undo();
                true
            }
            HistoryAction::Redo if self.drawing.can_redo() => {
                self.drawing.redo();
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
            self.drawing.annotations().len(),
            self.drawing.can_undo(),
            self.drawing.can_redo()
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
            && !self.drawing.can_undo()
            && !self.drawing.can_redo()
            && self.active_stroke.is_none()
            && self
                .active_text
                .as_ref()
                .is_none_or(|active| active.text().trim().is_empty())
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
        self.drawing = Drawing::default();
        self.clear_selection();
        self.active_stroke = None;
        self.active_text = None;
        self.tool = EditorTool::DEFAULT;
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
        self.release_object(cx);
        if output == EditorOutput::Save && self.drawing.annotations().is_empty() {
            self.close(cx);
            return;
        }
        let entity = cx.weak_entity();
        let window_handle = window.window_handle();
        let document_generation = self.document_generation;
        self.output_pending = Some(output);
        self.output_error = None;
        let path = self.document.path.clone();
        let annotations = self.drawing.annotations().to_vec();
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
            self.on_text_key(&event.keystroke, cx);
            cx.stop_propagation();
            return;
        }
        if self.selected_object.is_some() && !event.keystroke.modifiers.modified() {
            match event.keystroke.key.as_str() {
                "escape" | "esc" => {
                    self.clear_selection();
                    cx.notify();
                    return;
                }
                "delete" | "backspace" => {
                    self.delete_selected(cx);
                    return;
                }
                _ => {}
            }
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
            shot_action_for_keystroke(&event.keystroke, copy_actions(self.default_copy_action))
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
            EditorCommand::Pin => self.finish(EditorOutput::Pin, window, cx),
            EditorCommand::Hue => self.open_color_wheel(window, cx),
            EditorCommand::Width => self.cycle_pen_width(cx),
            EditorCommand::Tool(tool) => self.set_tool(tool, cx),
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
        editor_command_for_key, editor_controls, editor_shortcut, perform_edit_action,
        ActiveStroke, ActiveText, DragKind, EditorCommand, EditorControl, EditorOutput,
        EditorShortcut, EditorTool, HistoryAction, ObjectDrag, PenWidth, EDITOR_KEY_ROWS,
    };
    use crate::capture::actions::ShotAction;
    use crate::capture::annotation::{
        Annotation, LineAnnotation, NormalizedPoint, PenStroke, TextAnnotation,
    };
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
    fn a_stroke_previews_and_commits_as_the_same_annotation() {
        let start = NormalizedPoint { x: 0.1, y: 0.2 };
        let middle = NormalizedPoint { x: 0.4, y: 0.3 };
        let end = NormalizedPoint { x: 0.8, y: 0.7 };
        let mut stroke = ActiveStroke {
            color: 0xff0000,
            width: 0.01,
            points: vec![start],
            pointer: start,
            straight: false,
        };
        assert!(stroke.follow(middle));
        assert!(!stroke.follow(middle));
        assert!(stroke.follow(end));
        assert_eq!(
            stroke.annotation(),
            Annotation::Pen(PenStroke {
                color: 0xff0000,
                width: 0.01,
                points: vec![start, middle, end],
            })
        );
        stroke.apply_straight(true);
        assert!(stroke.follow(middle));
        assert!(!stroke.follow(middle));
        assert_eq!(
            stroke.annotation(),
            Annotation::Line(LineAnnotation {
                color: 0xff0000,
                width: 0.01,
                start,
                end: middle,
            })
        );
    }

    fn typed(text: &str) -> ActiveText {
        let mut active = ActiveText::new(NormalizedPoint { x: 0.0, y: 0.0 }, 0xff0000, 0.1);
        active.field.insert_str(text);
        active
    }

    #[test]
    fn shift_enter_splits_the_line_at_the_caret_and_backspace_joins_it_again() {
        let mut active = typed("helloworld");
        active.field.set_cursor(5);
        active.break_line();
        assert_eq!(active.text(), "hello\nworld");
        assert_eq!((active.field_line(), active.field.cursor()), (1, 0));
        assert!(active.join_previous());
        assert_eq!(active.text(), "helloworld");
        assert_eq!((active.field_line(), active.field.cursor()), (0, 5));
        assert!(!active.join_previous());
    }

    #[test]
    fn up_and_down_keep_the_column_and_delete_at_the_end_joins_the_next_line() {
        let mut active = typed("first");
        active.break_line();
        active.field.insert_str("second line");
        active.break_line();
        active.field.insert_str("ab");
        assert_eq!(active.text(), "first\nsecond line\nab");
        assert!(active.move_line(-1));
        assert_eq!((active.field_line(), active.field.cursor()), (1, 2));
        assert!(active.move_line(-1));
        assert_eq!((active.field_line(), active.field.cursor()), (0, 2));
        assert!(!active.move_line(-1));
        active.focus_line(2, 9);
        assert_eq!((active.field_line(), active.field.cursor()), (2, 2));
        assert!(!active.move_line(1));
        active.focus_line(0, 5);
        assert!(active.join_next());
        assert_eq!(active.text(), "firstsecond line\nab");
        assert_eq!((active.field_line(), active.field.cursor()), (0, 5));
        assert!(!active.is_empty());
    }

    #[test]
    fn a_drag_moves_by_the_pointer_and_scales_from_the_far_corner() {
        let original = Annotation::Line(LineAnnotation {
            color: 0xff0000,
            width: 0.01,
            start: NormalizedPoint { x: 0.2, y: 0.2 },
            end: NormalizedPoint { x: 0.4, y: 0.4 },
        });
        let mut drag = ObjectDrag {
            index: 0,
            original: original.clone(),
            grab: NormalizedPoint { x: 0.3, y: 0.3 },
            kind: DragKind::Move,
            transform: None,
        };
        assert_eq!(drag.annotation(), original);
        assert!(drag.follow(NormalizedPoint { x: 0.5, y: 0.3 }, (100.0, 100.0)));
        assert!(!drag.follow(NormalizedPoint { x: 0.5, y: 0.3 }, (100.0, 100.0)));
        let Annotation::Line(moved) = drag.annotation() else {
            panic!("a line stays a line");
        };
        assert!((moved.start.x - 0.4).abs() < 1e-6 && (moved.start.y - 0.2).abs() < 1e-6);
        let mut drag = ObjectDrag {
            kind: DragKind::Scale {
                anchor: NormalizedPoint { x: 0.2, y: 0.2 },
                corner: NormalizedPoint { x: 0.4, y: 0.4 },
            },
            transform: None,
            ..drag
        };
        drag.follow(NormalizedPoint { x: 0.6, y: 0.6 }, (100.0, 100.0));
        let Annotation::Line(scaled) = drag.annotation() else {
            panic!("a line stays a line");
        };
        assert!((scaled.end.x - 0.6).abs() < 1e-5 && (scaled.width - 0.02).abs() < 1e-6);
        assert_eq!(scaled.start, NormalizedPoint { x: 0.2, y: 0.2 });
    }

    #[test]
    fn s_d_and_t_each_pick_one_tool() {
        for (key, tool) in [
            ("s", EditorTool::Select),
            ("d", EditorTool::Pen),
            ("t", EditorTool::Text),
        ] {
            assert_eq!(editor_command_for_key(key), Some(EditorCommand::Tool(tool)));
        }
        for tool in EditorTool::ALL {
            let bound = EDITOR_KEY_ROWS
                .iter()
                .flat_map(|row| row.bindings.iter())
                .filter(|binding| binding.1 == EditorCommand::Tool(tool))
                .count();
            assert_eq!(bound, 1, "{tool:?}");
        }
    }

    #[test]
    fn no_editor_key_does_two_things() {
        let keys: Vec<&str> = EDITOR_KEY_ROWS
            .iter()
            .flat_map(|row| row.bindings.iter())
            .map(|binding| binding.0)
            .collect();
        for (index, key) in keys.iter().enumerate() {
            assert!(!keys[index + 1..].contains(key), "{key} is bound twice");
            let accel = key.chars().next().filter(|_| key.chars().count() == 1);
            for action in ShotAction::ALL {
                assert_ne!(accel, Some(action.accel()), "{key} is also {action:?}");
            }
        }
    }

    #[test]
    fn the_editor_opens_on_select_and_a_click_off_typed_text_returns_to_it() {
        assert_eq!(EditorTool::DEFAULT, EditorTool::Select);
        for tool in EditorTool::ALL {
            assert_eq!(tool.for_canvas_press(true), EditorTool::Select, "{tool:?}");
            assert_eq!(tool.for_canvas_press(false), tool, "{tool:?}");
        }
    }

    #[test]
    fn only_draw_stays_on_its_tool_after_use() {
        for (tool, after) in [
            (EditorTool::Select, EditorTool::Select),
            (EditorTool::Pen, EditorTool::Pen),
            (EditorTool::Text, EditorTool::Select),
        ] {
            assert_eq!(tool.after_use(), after, "{tool:?}");
        }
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
