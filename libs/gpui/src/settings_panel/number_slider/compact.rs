use std::cell::Cell;

use gpui::{Context, Div, ElementId, Keystroke, ParentElement, SharedString};

use super::{
    compact_track, edit_key, fade_glow, EditAnswer, NumberEdit, NumberRelease, NumberSlider,
    NumberSpec, Scrub, SliderField,
};
use crate::kit::kit;
use crate::settings_panel::components::RowGround;
use crate::text_edit::Clipboard;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderChange {
    Preview(f64),
    Commit(f64),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliderKey {
    pub held: bool,
    pub commit: Option<f64>,
}

impl SliderKey {
    const PASSED: Self = Self {
        held: false,
        commit: None,
    };

    const fn held(commit: Option<f64>) -> Self {
        Self { held: true, commit }
    }
}

pub struct CompactField<'a, K> {
    id: ElementId,
    at: K,
    number: NumberSpec,
    unit: Option<SharedString>,
    zero: Option<SharedString>,
    stops: Option<&'a [&'a str]>,
    typing: bool,
    row: RowGround,
}

impl<'a, K> CompactField<'a, K> {
    pub fn new(id: impl Into<ElementId>, at: K, number: NumberSpec) -> Self {
        Self {
            id: id.into(),
            at,
            number,
            unit: None,
            zero: None,
            stops: None,
            typing: true,
            row: RowGround::Pane,
        }
    }

    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }

    pub fn zero(mut self, word: impl Into<SharedString>) -> Self {
        self.zero = Some(word.into());
        self
    }

    pub fn stops(mut self, names: &'a [&'a str]) -> Self {
        self.stops = Some(names);
        self
    }

    pub fn typing(mut self, typing: bool) -> Self {
        self.typing = typing;
        self
    }

    pub fn row(mut self, row: RowGround) -> Self {
        self.row = row;
        self
    }
}

pub struct CompactSlider<K = ()> {
    pub(super) slider: NumberSlider<()>,
    drag: Option<()>,
    edit: Option<(K, NumberEdit)>,
    preview: Option<f64>,
    pub(super) glow: Cell<Option<usize>>,
}

impl<K> Default for CompactSlider<K> {
    fn default() -> Self {
        Self {
            slider: NumberSlider::default(),
            drag: None,
            edit: None,
            preview: None,
            glow: Cell::new(None),
        }
    }
}

impl<K: Clone + PartialEq + 'static> CompactSlider<K> {
    pub fn editing(&self, at: &K) -> bool {
        self.entry(at).is_some()
    }

    pub fn preview(&self) -> Option<f64> {
        self.preview
    }

    pub fn begin(&mut self, at: K, number: &NumberSpec) {
        self.edit = Some((at, NumberEdit::begin(number.value)));
    }

    pub fn commit(&mut self, at: &K, number: &NumberSpec) -> Option<f64> {
        let (open, edit) = self.edit.take()?;
        if open != *at {
            return None;
        }
        edit.value(number)
    }

    pub fn key(
        &mut self,
        at: &K,
        keystroke: &Keystroke,
        clipboard: &dyn Clipboard,
        number: &NumberSpec,
    ) -> SliderKey {
        if !self.editing(at) {
            self.edit = None;
            return SliderKey::PASSED;
        }
        let Some((_, edit)) = self.edit.as_mut() else {
            return SliderKey::PASSED;
        };
        match edit_key(edit, keystroke, clipboard, number) {
            EditAnswer::Typing { changed } => {
                if changed {
                    self.glow.set(Some(self.slider.light(())));
                }
                SliderKey::held(None)
            }
            EditAnswer::Restore => {
                self.edit = None;
                SliderKey::held(None)
            }
            EditAnswer::Apply(value) => {
                self.edit = None;
                SliderKey::held(value)
            }
            EditAnswer::Leave(value) => {
                self.edit = None;
                SliderKey {
                    held: false,
                    commit: value,
                }
            }
        }
    }

    pub fn cancel(&mut self) {
        self.slider.clear();
        self.slider.take_drag_start();
        self.drag = None;
        self.edit = None;
        self.preview = None;
        self.glow.set(None);
    }

    pub fn render<V: 'static>(
        &self,
        field: CompactField<'_, K>,
        slider: fn(&mut V) -> &mut Self,
        change: fn(&mut V, SliderChange, &mut Context<V>),
        cx: &mut Context<V>,
    ) -> Div {
        if let Some(generation) = self.glow.take() {
            fade_glow(cx, move |view: &mut V| {
                slider(view).slider.end_glow(generation)
            });
        }
        let CompactField {
            id,
            at,
            number,
            unit,
            zero,
            stops,
            typing,
            row,
        } = field;
        let edit = self.entry(&at);
        let shown = NumberSpec {
            value: self.preview.unwrap_or(number.value),
            ..number
        };
        let interact = move |track: Div| {
            track.child(compact_track(
                cx,
                (),
                id,
                move |view| &mut slider(view).drag,
                move |view| &mut slider(view).slider,
                move |view: &mut V, fraction: f32, coarse: bool, cx: &mut Context<V>| {
                    if let Some(value) = slider(view).scrub(fraction, coarse, &number) {
                        change(view, SliderChange::Preview(value), cx);
                    }
                    cx.notify();
                },
                move |view: &mut V, cx: &mut Context<V>| {
                    if let Some(value) = slider(view).release(at.clone(), &number, typing) {
                        change(view, SliderChange::Commit(value), cx);
                    }
                    cx.notify();
                },
            ))
        };
        self.slider.compact(
            SliderField {
                key: (),
                number: shown,
                edit,
                dragging: self.drag.is_some(),
                unit,
                zero,
                stops,
            },
            interact,
            row,
            kit(),
        )
    }

    pub(super) fn scrub(
        &mut self,
        fraction: f32,
        coarse: bool,
        number: &NumberSpec,
    ) -> Option<f64> {
        let (scrub, value) = self.slider.drag((), fraction, coarse, number)?;
        if scrub == Scrub::Began {
            self.edit = None;
        }
        self.preview = Some(value);
        Some(value)
    }

    pub(super) fn release(&mut self, at: K, number: &NumberSpec, typing: bool) -> Option<f64> {
        let editing = self.editing(&at);
        match self.slider.release(0, 0, editing) {
            NumberRelease::Finish => {
                self.slider.take_drag_start();
                self.preview.take()
            }
            NumberRelease::Edit { begin, .. } => {
                if begin && typing {
                    self.begin(at, number);
                }
                None
            }
        }
    }

    fn entry(&self, at: &K) -> Option<&NumberEdit> {
        self.edit
            .as_ref()
            .filter(|(open, _)| open == at)
            .map(|(_, edit)| edit)
    }
}
