use gpui::{Context, Div, Keystroke, ParentElement, SharedString, Styled};
use qol_gpui::keymap::Command;
use qol_gpui::kit::kit;
use qol_gpui::settings_panel::components::RowGround;
use qol_gpui::settings_panel::number_slider::{
    compact_track, edit_key, EditAnswer, NumberEdit, NumberRelease, NumberSlider, NumberSpec,
    Scrub, SliderField,
};

use super::keys::EditorCommand;
use super::{objects, EditorView};
use crate::capture::annotation::Annotation;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SizeRange {
    pub(super) min: f32,
    pub(super) max: f32,
    pub(super) step: f32,
    pub(super) default: f32,
}

impl SizeRange {
    pub(super) fn settle(self, value: f32) -> f32 {
        if !value.is_finite() {
            return self.default;
        }
        self.round(value).clamp(self.min, self.max)
    }

    fn round(self, value: f32) -> f32 {
        (value / self.step).round() * self.step
    }

    fn number(self, value: f32) -> NumberSpec {
        NumberSpec {
            value: f64::from(self.round(value)),
            min: Some(f64::from(self.min)),
            max: Some(f64::from(self.max)),
            step: Some(f64::from(self.step)),
        }
    }
}

pub(super) const STROKE_SIZE: SizeRange = SizeRange {
    min: 1.0,
    max: 64.0,
    step: 1.0,
    default: 5.0,
};

pub(super) const FONT_SIZE: SizeRange = SizeRange {
    min: 8.0,
    max: 160.0,
    step: 1.0,
    default: 28.0,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SizeKind {
    Stroke,
    Font,
}

impl SizeKind {
    pub(super) const fn range(self) -> SizeRange {
        match self {
            Self::Stroke => STROKE_SIZE,
            Self::Font => FONT_SIZE,
        }
    }

    pub(super) fn of(annotation: &Annotation) -> Self {
        match annotation {
            Annotation::Pen(_) | Annotation::Line(_) => Self::Stroke,
            Annotation::Text(_) => Self::Font,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stroke => "stroke",
            Self::Font => "font",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SizeTarget {
    pub(super) kind: SizeKind,
    pub(super) object: Option<usize>,
}

pub(super) struct SizeEdit {
    target: SizeTarget,
    edit: NumberEdit,
}

impl EditorView {
    pub(super) fn size_target(&self) -> Option<SizeTarget> {
        if let Some(index) = self.selected_object {
            let annotation = self.drawing.annotations().get(index)?;
            return Some(SizeTarget {
                kind: SizeKind::of(annotation),
                object: Some(index),
            });
        }
        self.tool
            .size_kind()
            .map(|kind| SizeTarget { kind, object: None })
    }

    fn image_min_dim(&self) -> Option<f32> {
        self.image_size().map(|(width, height)| width.min(height))
    }

    pub(super) fn kind_px(&self, kind: SizeKind) -> f32 {
        match kind {
            SizeKind::Stroke => self.stroke_px,
            SizeKind::Font => self.font_px,
        }
    }

    fn target_px(&self, target: SizeTarget) -> f32 {
        target
            .object
            .and_then(|index| {
                let annotation = self.drawing.annotations().get(index)?;
                Some(objects::size_of(annotation) * self.image_min_dim()?)
            })
            .unwrap_or_else(|| self.kind_px(target.kind))
    }

    fn size_number(&self) -> Option<NumberSpec> {
        let target = self.size_target()?;
        let value = self.size_preview.unwrap_or_else(|| self.target_px(target));
        Some(target.kind.range().number(value))
    }

    fn size_edit(&self) -> Option<&NumberEdit> {
        self.size_edit
            .as_ref()
            .filter(|open| Some(open.target) == self.size_target())
            .map(|open| &open.edit)
    }

    pub(super) fn sizing(&self) -> bool {
        self.size_edit().is_some()
    }

    pub(super) fn apply_size(&mut self, value: f32, cx: &mut Context<Self>) {
        self.size_preview = None;
        let Some(target) = self.size_target() else {
            return;
        };
        let value = target.kind.range().settle(value);
        let min_dim = self.image_min_dim();
        match (target.object, min_dim) {
            (Some(index), Some(min_dim)) if self.output_pending.is_none() => {
                let resized = self
                    .drawing
                    .annotations()
                    .get(index)
                    .map(|annotation| objects::resized(annotation, value / min_dim));
                if resized.is_some_and(|resized| self.drawing.replace(index, resized)) {
                    qol_runtime::probe!("SHOT_EDIT", "phase=object-edit kind=size");
                }
                self.resettle_selection();
            }
            (None, Some(min_dim)) if target.kind == SizeKind::Font => {
                if let Some(active) = self.active_text.as_mut() {
                    active.size = value / min_dim;
                }
            }
            _ => {}
        }
        match target.kind {
            SizeKind::Stroke => self.stroke_px = value,
            SizeKind::Font => self.font_px = value,
        }
        qol_runtime::probe!(
            "SHOT_EDIT",
            "phase=size kind={} px={}",
            target.kind.label(),
            value
        );
        self.remember_pen(cx);
        cx.notify();
    }

    pub(super) fn step_size(&mut self, steps: f32, cx: &mut Context<Self>) {
        let Some(target) = self.size_target() else {
            return;
        };
        let range = target.kind.range();
        let current = range.round(self.target_px(target));
        self.apply_size(current + steps * range.step, cx);
    }

    fn begin_size_edit(&mut self) {
        self.size_edit = self
            .size_target()
            .zip(self.size_number())
            .map(|(target, number)| SizeEdit {
                target,
                edit: NumberEdit::begin(number.value),
            });
    }

    pub(super) fn commit_size_edit(&mut self, cx: &mut Context<Self>) {
        let number = self.size_number();
        let Some(open) = self.size_edit.take() else {
            return;
        };
        if Some(open.target) != self.size_target() {
            cx.notify();
            return;
        }
        match number.and_then(|number| open.edit.value(&number)) {
            Some(value) => self.apply_size(value as f32, cx),
            None => cx.notify(),
        }
    }

    pub(super) fn size_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        if !self.sizing() {
            self.size_edit = None;
            return false;
        }
        let (Some(number), Some(open)) = (self.size_number(), self.size_edit.as_mut()) else {
            return false;
        };
        let answer = edit_key(
            &mut open.edit,
            &keystroke.key,
            keystroke.key_char.as_deref(),
            keystroke.modifiers.shift,
            &number,
        );
        match answer {
            EditAnswer::Typing { changed } => {
                if changed {
                    self.size_slider.glow((), size_slider, cx);
                }
                cx.notify();
                true
            }
            EditAnswer::Restore => {
                self.size_edit = None;
                cx.notify();
                true
            }
            EditAnswer::Apply(value) | EditAnswer::Leave(value) => {
                self.size_edit = None;
                match value {
                    Some(value) => self.apply_size(value as f32, cx),
                    None => cx.notify(),
                }
                matches!(answer, EditAnswer::Apply(_))
            }
        }
    }

    pub(super) fn preview_size(&self, annotations: &mut [Annotation]) {
        let (Some(value), Some(target), Some(min_dim)) =
            (self.size_preview, self.size_target(), self.image_min_dim())
        else {
            return;
        };
        let Some(slot) = target.object.and_then(|index| annotations.get_mut(index)) else {
            return;
        };
        let value = target.kind.range().settle(value);
        *slot = objects::resized(slot, value / min_dim);
    }
}

fn size_slider(view: &mut EditorView) -> &mut NumberSlider<()> {
    &mut view.size_slider
}

fn size_drag(view: &mut EditorView) -> &mut Option<()> {
    &mut view.size_drag
}

fn scrub(view: &mut EditorView, fraction: f32, coarse: bool, cx: &mut Context<EditorView>) {
    let Some(number) = view.size_number() else {
        return;
    };
    let Some((scrub, value)) = view.size_slider.drag((), fraction, coarse, &number) else {
        return;
    };
    if scrub == Scrub::Began {
        view.size_edit = None;
    }
    view.size_preview = Some(value as f32);
    cx.notify();
}

fn release(view: &mut EditorView, cx: &mut Context<EditorView>) {
    let editing = view.sizing();
    match view.size_slider.release(0, 0, editing) {
        NumberRelease::Finish => {
            view.size_slider.take_drag_start();
            if let Some(value) = view.size_preview {
                view.apply_size(value, cx);
            }
        }
        NumberRelease::Edit { begin, .. } => {
            if begin {
                view.begin_size_edit();
            }
        }
    }
    cx.notify();
}

pub(super) fn render(view: &EditorView, cx: &mut Context<EditorView>) -> Div {
    let number = view
        .size_number()
        .unwrap_or_else(|| STROKE_SIZE.number(view.stroke_px));
    let interact = move |field: Div| {
        field.child(compact_track(
            cx,
            (),
            "shot-editor-size",
            size_drag,
            size_slider,
            scrub,
            release,
        ))
    };
    let slider = view.size_slider.compact(
        SliderField {
            key: (),
            number,
            edit: view.size_edit(),
            dragging: view.size_drag.is_some(),
            unit: Some(SharedString::from("px")),
            zero: None,
            stops: None,
        },
        interact,
        RowGround::Pane,
        kit(),
    );
    if EditorCommand::Larger.enabled(&view.mode()) {
        slider
    } else {
        slider.invisible()
    }
}
