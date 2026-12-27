use crate::word::HintLabel;
use gpui::prelude::*;
use gpui::{
    div, px, rgb, rgba, AnyElement, App, ClickEvent, Div, ElementId, Keystroke, RenderOnce,
    SharedString, Stateful, Window,
};

use crate::key::Key;
use crate::kit::Kit;

use super::settings_action_spinner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintTone {
    Plain,
    Save,
    Discard,
}

#[derive(Clone, Debug)]
pub struct SettingsHint {
    pub key: Option<Key>,
    pub label: SharedString,
    pub tone: HintTone,
    pub busy: bool,
}

impl SettingsHint {
    pub(crate) fn new(key: Key, label: impl Into<HintLabel>) -> Self {
        Self {
            key: Some(key),
            label: label.into().into(),
            tone: HintTone::Plain,
            busy: false,
        }
    }

    pub fn busy(label: impl Into<SharedString>) -> Self {
        Self {
            key: None,
            label: label.into(),
            tone: HintTone::Plain,
            busy: true,
        }
    }

    pub fn tone(mut self, tone: HintTone) -> Self {
        self.tone = tone;
        self
    }
}

pub fn hint_tone_color(tone: HintTone, kit: Kit) -> Option<u32> {
    match tone {
        HintTone::Plain => None,
        HintTone::Save => Some(kit.palette.success),
        HintTone::Discard => Some(kit.palette.danger),
    }
}

#[derive(IntoElement)]
pub struct SettingsHintBar {
    kit: Kit,
    left: Vec<SettingsHint>,
    right: Vec<SettingsHint>,
}

impl SettingsHintBar {
    pub fn new(kit: Kit) -> Self {
        Self {
            kit,
            left: Vec::new(),
            right: Vec::new(),
        }
    }

    pub fn left(mut self, hints: Vec<SettingsHint>) -> Self {
        self.left = hints;
        self
    }

    pub fn right(mut self, hints: Vec<SettingsHint>) -> Self {
        self.right = hints;
        self
    }
}

impl RenderOnce for SettingsHintBar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let kit = self.kit;
        let mut bar = kit.hint_bar();
        let mut slot = 0;
        for hint in self.left {
            bar = bar.child(hint_element(hint, kit, slot));
            slot += 1;
        }
        bar = bar.child(div().flex_1());
        for hint in self.right {
            bar = bar.child(hint_element(hint, kit, slot));
            slot += 1;
        }
        bar
    }
}

fn hint_element(hint: SettingsHint, kit: Kit, slot: usize) -> AnyElement {
    let Some(key) = hint.key.filter(|_| !hint.busy) else {
        return div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(qol_theme::SPACE_SNUG))
            .child(settings_action_spinner("settings-hint-busy", kit).size(px(12.)))
            .child(hint.label)
            .into_any_element();
    };
    if let Some(keystroke) = key.keystroke() {
        return pressable(
            lit_hint(key, hint.label, hint.tone, kit),
            ("settings-hint", slot).into(),
            keystroke,
            false,
            kit,
        )
        .into_any_element();
    }
    let keystrokes = key.cap_keystrokes();
    if keystrokes.iter().all(Option::is_none) {
        return plain_hint(key, hint.label, hint.tone, kit).into_any_element();
    }
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(qol_theme::SPACE_SNUG))
        .child(kit.key_chip_with(key, kit.grounds.pane, |index, cap| {
            match keystrokes.get(index).cloned().flatten() {
                Some(keystroke) => pressable(
                    cap,
                    ("settings-hint-cap", slot * CAPS_PER_HINT + index).into(),
                    keystroke,
                    true,
                    kit,
                )
                .into_any_element(),
                None => cap.into_any_element(),
            }
        }))
        .child(hint.label)
        .into_any_element()
}

const CAPS_PER_HINT: usize = 16;

fn plain_hint(key: Key, label: SharedString, tone: HintTone, kit: Kit) -> Div {
    match hint_tone_color(tone, kit) {
        None => kit.hint_labelled(key, label),
        Some(color) => toned_hint(key, label, color, color, kit),
    }
}

fn lit_hint(key: Key, label: SharedString, tone: HintTone, kit: Kit) -> Div {
    match hint_tone_color(tone, kit) {
        None => kit.hint_lit(key, label),
        Some(color) => kit.lit_words(color, kit.grounds.pane.ink, |ink| {
            toned_hint(key, label.clone(), ink, color, kit)
        }),
    }
}

fn toned_hint(key: Key, label: SharedString, ink: u32, edge: u32, kit: Kit) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(qol_theme::SPACE_SNUG))
        .child(
            kit.keycap_inked(key, ink)
                .border_color(rgba(qol_theme::translucent(edge, qol_theme::Alpha::Veil))),
        )
        .child(div().text_color(rgb(ink)).child(label))
}

fn pressable(
    part: Div,
    id: ElementId,
    keystroke: Keystroke,
    repeats: bool,
    kit: Kit,
) -> Stateful<Div> {
    let inset = if repeats {
        qol_theme::SPACE_TIGHT
    } else {
        qol_theme::SPACE_SNUG
    };
    let frame = div()
        .flex_none()
        .px(px(inset))
        .when(repeats, |frame| frame.h_full())
        .child(part);
    kit.hint_press(frame, id, send_keystroke(keystroke, repeats))
}

fn send_keystroke(
    keystroke: Keystroke,
    repeats: bool,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        if !event.standard_click() || (!repeats && event.click_count() > 1) {
            return;
        }
        let keystroke = keystroke.clone();
        window.defer(cx, move |window, cx| {
            window.dispatch_keystroke(keystroke, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{hint_tone_color, HintTone, SettingsHint};

    #[test]
    fn hint_tone_color_names_the_state_roles() {
        let kit = crate::kit::kit();
        assert_eq!(hint_tone_color(HintTone::Plain, kit), None);
        assert_eq!(
            hint_tone_color(HintTone::Save, kit),
            Some(kit.palette.success)
        );
        assert_eq!(
            hint_tone_color(HintTone::Discard, kit),
            Some(kit.palette.danger)
        );
    }

    #[test]
    fn a_busy_hint_carries_no_key_and_the_label() {
        let hint = SettingsHint::busy("saving");
        assert!(hint.busy);
        assert_eq!(hint.key, None);
        assert_eq!(hint.label, "saving");
        assert_eq!(hint.tone, HintTone::Plain);
    }
}
