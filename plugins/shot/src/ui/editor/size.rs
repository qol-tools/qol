use gpui::{Context, Div, Keystroke, Styled};
use qol_gpui::keymap::Command;
use qol_gpui::settings_panel::number_slider::{
    CompactField, CompactSlider, NumberSpec, SliderChange,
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

    pub(super) fn stepped(self, current: f32, steps: f32) -> Option<f32> {
        let from = self.round(current);
        let to = from + steps * self.step;
        let to = if steps > 0.0 {
            to.min(self.max.max(from))
        } else {
            to.max(self.min.min(from))
        };
        (to != from).then_some(to)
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

    fn size_number(&self) -> NumberSpec {
        match self.size_target() {
            Some(target) => target.kind.range().number(self.target_px(target)),
            None => STROKE_SIZE.number(self.stroke_px),
        }
    }

    pub(super) fn sizing(&self) -> bool {
        self.size_slider.editing(&self.size_target())
    }

    pub(super) fn apply_size(&mut self, value: f32, cx: &mut Context<Self>) {
        let Some(target) = self.size_target() else {
            return;
        };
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
        let pen = target.kind.range().settle(value);
        match target.kind {
            SizeKind::Stroke => self.stroke_px = pen,
            SizeKind::Font => self.font_px = pen,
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
        if let Some(value) = target.kind.range().stepped(self.target_px(target), steps) {
            self.apply_size(value, cx);
        }
    }

    pub(super) fn commit_size_edit(&mut self, cx: &mut Context<Self>) {
        if !self.sizing() {
            return;
        }
        let target = self.size_target();
        let number = self.size_number();
        match self.size_slider.commit(&target, &number) {
            Some(value) => self.apply_size(value as f32, cx),
            None => cx.notify(),
        }
    }

    pub(super) fn size_key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let target = self.size_target();
        let open = self.sizing();
        if open {
            match self.keys.action(keystroke, &self.mode()) {
                Some(EditorCommand::CommitText) => {
                    self.commit_size_edit(cx);
                    return true;
                }
                Some(EditorCommand::CancelText) => {
                    self.size_slider.cancel();
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        let number = self.size_number();
        let answer = self.size_slider.key(
            &target,
            &keystroke.key,
            keystroke.key_char.as_deref(),
            keystroke.modifiers.shift,
            &number,
        );
        if !open {
            return false;
        }
        match answer.commit {
            Some(value) => self.apply_size(value as f32, cx),
            None => cx.notify(),
        }
        answer.held
    }

    pub(super) fn preview_size(&self, annotations: &mut [Annotation]) {
        let (Some(value), Some(target), Some(min_dim)) = (
            self.size_slider.preview(),
            self.size_target(),
            self.image_min_dim(),
        ) else {
            return;
        };
        let Some(slot) = target.object.and_then(|index| annotations.get_mut(index)) else {
            return;
        };
        let value = target.kind.range().settle(value as f32);
        *slot = objects::resized(slot, value / min_dim);
    }
}

fn size_slider(view: &mut EditorView) -> &mut CompactSlider<Option<SizeTarget>> {
    &mut view.size_slider
}

fn size_changed(view: &mut EditorView, change: SliderChange, cx: &mut Context<EditorView>) {
    if let SliderChange::Commit(value) = change {
        view.apply_size(value as f32, cx);
    }
}

pub(super) fn render(view: &EditorView, cx: &mut Context<EditorView>) -> Div {
    let target = view.size_target();
    let field = CompactField::new("shot-editor-size", target, view.size_number())
        .unit("px")
        .typing(target.is_some());
    let slider = view
        .size_slider
        .render(field, size_slider, size_changed, cx);
    if EditorCommand::Larger.enabled(&view.mode()) {
        slider
    } else {
        slider.invisible()
    }
}
