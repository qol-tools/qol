use gpui::Keystroke;
use qol_config::contract::NumberConstraints;

use super::numbers::{
    format_number, number_preview, parsed_number, stepped_number, NumberSpec, COARSE_STEP,
};
use crate::text_edit::{apply_edit_key, Clipboard, EditKey, TextField, TextPress};

#[derive(Clone, Debug)]
pub struct NumberEdit {
    field: TextField,
    capped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NumberKey {
    Step { direction: f64, coarse: bool },
    Lowest,
    Highest,
    Apply,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EditAnswer {
    Typing { changed: bool },
    Apply(Option<f64>),
    Restore,
    Leave(Option<f64>),
}

pub fn edit_key(
    edit: &mut NumberEdit,
    keystroke: &Keystroke,
    clipboard: &dyn Clipboard,
    number: &NumberSpec,
) -> EditAnswer {
    match number_key(&keystroke.key, keystroke.modifiers.shift) {
        Some(NumberKey::Apply) => return EditAnswer::Apply(edit.value(number)),
        Some(NumberKey::Restore) => return EditAnswer::Restore,
        Some(pressed) => {
            return EditAnswer::Typing {
                changed: edit.press(&pressed, number),
            }
        }
        None => {}
    }
    let before = edit.preview(number);
    match edit.type_key(keystroke, clipboard, Some(number)) {
        EditKey::Changed | EditKey::Handled => EditAnswer::Typing {
            changed: edit.preview(number) != before,
        },
        EditKey::Ignored => EditAnswer::Leave(edit.value(number)),
    }
}

pub fn number_key(key: &str, coarse: bool) -> Option<NumberKey> {
    if let Some(direction) = horizontal_step_direction(key) {
        return Some(NumberKey::Step { direction, coarse });
    }
    match key {
        "home" => Some(NumberKey::Lowest),
        "end" => Some(NumberKey::Highest),
        "enter" | "return" => Some(NumberKey::Apply),
        "escape" | "esc" => Some(NumberKey::Restore),
        _ => None,
    }
}

pub(in crate::settings_panel) fn horizontal_step_direction(key: &str) -> Option<f64> {
    match key {
        "left" => Some(-1.0),
        "right" => Some(1.0),
        _ => None,
    }
}

impl NumberEdit {
    pub fn begin(value: f64) -> Self {
        Self::with_text(format_number(value))
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let mut field = TextField::with_text(text);
        field.select_all();
        Self {
            field,
            capped: false,
        }
    }

    pub fn text(&self) -> &str {
        self.field.text()
    }

    pub fn into_text(self) -> String {
        self.field.into_text()
    }

    pub fn capped(&self) -> bool {
        self.capped
    }

    pub fn selects_all(&self) -> bool {
        self.field.selected_range().is_some()
    }

    pub fn select_all(&mut self) {
        self.field.select_all();
    }

    pub fn field(&self) -> &TextField {
        &self.field
    }

    pub fn press_text(&mut self, press: &TextPress) {
        self.field.press_text(press);
    }

    pub fn type_key(
        &mut self,
        keystroke: &Keystroke,
        clipboard: &dyn Clipboard,
        number: Option<&NumberSpec>,
    ) -> EditKey {
        let before = self.field.clone();
        let outcome = apply_edit_key(&mut self.field, keystroke, clipboard);
        let Some(number) = number.filter(|_| outcome == EditKey::Changed) else {
            return outcome;
        };
        let bounds = number.constraints();
        if strays(self.text(), &bounds) > strays(before.text(), &bounds) {
            self.field = before;
            return EditKey::Handled;
        }
        self.capped = passes_highest(self.text(), &bounds);
        if self.capped {
            self.field.retype(format_number(bounds.highest()));
        }
        EditKey::Changed
    }

    pub fn preview(&self, number: &NumberSpec) -> f64 {
        number_preview(
            Some(self.text()),
            number.value,
            number.min,
            number.max,
            number.step,
        )
    }

    pub fn value(&self, number: &NumberSpec) -> Option<f64> {
        parsed_number(self.text(), number.min, number.max, number.step)
    }

    pub fn press(&mut self, key: &NumberKey, number: &NumberSpec) -> bool {
        match key {
            NumberKey::Step { direction, coarse } => {
                let scale = if *coarse { COARSE_STEP } else { 1.0 };
                let stepped = stepped_number(
                    self.text(),
                    number.value,
                    number.min,
                    number.max,
                    number.step.unwrap_or(1.0),
                    *direction * scale,
                );
                self.replace(stepped)
            }
            NumberKey::Lowest => self.reach(number.min, number),
            NumberKey::Highest => self.reach(number.max, number),
            NumberKey::Apply | NumberKey::Restore => false,
        }
    }

    fn reach(&mut self, bound: Option<f64>, number: &NumberSpec) -> bool {
        let Some(bound) = bound else {
            return false;
        };
        let target = parsed_number(&format_number(bound), number.min, number.max, number.step)
            .unwrap_or(bound);
        self.replace(format_number(target))
    }

    fn replace(&mut self, text: String) -> bool {
        self.capped = false;
        self.field.replace(text)
    }
}

fn strays(text: &str, bounds: &NumberConstraints) -> usize {
    let signed = bounds.lowest() < 0.0;
    text.chars()
        .filter(|ch| !(ch.is_ascii_digit() || *ch == '.' || (signed && *ch == '-')))
        .count()
}

fn passes_highest(text: &str, bounds: &NumberConstraints) -> bool {
    text.trim()
        .parse::<f64>()
        .is_ok_and(|value| value > bounds.highest() && value.is_sign_positive())
}
