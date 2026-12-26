use std::sync::LazyLock;

use gpui::Keystroke;

use super::super::entry_form::{EntryForm, FormValue};
use super::super::form_nav::plain_stroke;
use super::entries_carry::Held;
use super::structured_list_editor::EntriesCard;
use crate::key::Key;
use crate::keymap::{Binding, Command, Hint, Keymap};
use crate::word::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EntriesCommand {
    Add,
    Open,
    Remove,
    Previous,
    Next,
    PickUp,
    LiftUp,
    LiftDown,
    CarryUp,
    CarryDown,
    PutDown,
    PutBack,
    Back,
}

#[derive(Clone, Debug)]
pub(super) struct EntriesMoment {
    pub(super) held: Option<Held>,
    reorder: bool,
    on_add: bool,
    entries: usize,
    moves: bool,
    add: HintLabel,
}

impl EntriesMoment {
    pub(super) fn of(card: &EntriesCard, selected: usize, entries: usize, moves: bool) -> Self {
        Self {
            held: card.carry.map(|carry| carry.held),
            reorder: card.reorder,
            on_add: selected == 0,
            entries,
            moves,
            add: card.add_hint(),
        }
    }

    pub(super) fn stroke(&self, keystroke: &Keystroke) -> Keystroke {
        let modifiers = &keystroke.modifiers;
        let ctrl_only =
            modifiers.control && !modifiers.alt && !modifiers.shift && !modifiers.platform;
        if lifts(self) && ctrl_only && matches!(keystroke.key.as_str(), "up" | "down") {
            return keystroke.clone();
        }
        plain_stroke(keystroke)
    }
}

impl Command<EntriesMoment> for EntriesCommand {
    fn enabled(self, now: &EntriesMoment) -> bool {
        match self {
            Self::Remove => !now.on_add,
            Self::CarryUp | Self::CarryDown => now.entries > 1,
            Self::Add
            | Self::Open
            | Self::Previous
            | Self::Next
            | Self::PickUp
            | Self::LiftUp
            | Self::LiftDown
            | Self::PutDown
            | Self::PutBack
            | Self::Back => true,
        }
    }
}

pub(super) static ENTRIES_KEYS: LazyLock<Keymap<EntriesCommand, EntriesMoment>> =
    LazyLock::new(|| Keymap::fixed(ENTRIES_TABLE));

fn rests(now: &EntriesMoment) -> bool {
    now.held.is_none()
}

fn lists(now: &EntriesMoment) -> bool {
    rests(now) && !now.reorder
}

fn lists_on_add(now: &EntriesMoment) -> bool {
    lists(now) && now.on_add
}

fn lists_on_entry(now: &EntriesMoment) -> bool {
    lists(now) && !now.on_add
}

fn orders(now: &EntriesMoment) -> bool {
    rests(now) && now.reorder
}

fn orders_on_add(now: &EntriesMoment) -> bool {
    orders(now) && now.on_add
}

fn lifts(now: &EntriesMoment) -> bool {
    orders(now) && !now.on_add
}

fn held_by_enter(now: &EntriesMoment) -> bool {
    now.held == Some(Held::Enter)
}

fn held_by_ctrl(now: &EntriesMoment) -> bool {
    now.held == Some(Held::Ctrl)
}

fn carries(now: &EntriesMoment) -> bool {
    now.held.is_some()
}

fn entries_move_word(now: &EntriesMoment) -> Option<HintLabel> {
    now.moves.then(|| Word::MOVE.into())
}

fn reorder_word(now: &EntriesMoment) -> Option<HintLabel> {
    (now.entries > 1).then(|| Word::REORDER.into())
}

fn add_word(now: &EntriesMoment) -> Option<HintLabel> {
    Some(now.add.clone())
}

const ENTRIES_TABLE: &[Binding<EntriesCommand, EntriesMoment>] = &[
    Binding {
        id: "add_here",
        action: Some(EntriesCommand::Add),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::ADD, 1)),
        when: lists_on_add,
    },
    Binding {
        id: "open",
        action: Some(EntriesCommand::Open),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::OPEN, 1)),
        when: lists_on_entry,
    },
    Binding {
        id: "previous",
        action: Some(EntriesCommand::Previous),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::asks(entries_move_word, 1)),
        when: rests,
    },
    Binding {
        id: "next",
        action: Some(EntriesCommand::Next),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: rests,
    },
    Binding {
        id: "add_ordered",
        action: Some(EntriesCommand::Add),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(add_word, 1)),
        when: orders_on_add,
    },
    Binding {
        id: "pick_up",
        action: Some(EntriesCommand::PickUp),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::PICK_UP, 1)),
        when: lifts,
    },
    Binding {
        id: "lift_up",
        action: Some(EntriesCommand::LiftUp),
        keys: &["Ctrl+Up"],
        shown: Some(Key::UP_DOWN.ctrl()),
        hint: Some(Hint::asks(reorder_word, 1)),
        when: lifts,
    },
    Binding {
        id: "lift_down",
        action: Some(EntriesCommand::LiftDown),
        keys: &["Ctrl+Down"],
        shown: None,
        hint: None,
        when: lifts,
    },
    Binding {
        id: "add",
        action: Some(EntriesCommand::Add),
        keys: &["A", "Shift+A"],
        shown: None,
        hint: Some(Hint::new(Word::ADD, 1)),
        when: lists,
    },
    Binding {
        id: "add_ordered_by_letter",
        action: Some(EntriesCommand::Add),
        keys: &["A", "Shift+A"],
        shown: None,
        hint: None,
        when: orders,
    },
    Binding {
        id: "remove",
        action: Some(EntriesCommand::Remove),
        keys: &["Backspace", "Delete"],
        shown: None,
        hint: Some(Hint::new(Word::REMOVE, 1)),
        when: rests,
    },
    Binding {
        id: "back",
        action: Some(EntriesCommand::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: rests,
    },
    Binding {
        id: "carry_up",
        action: Some(EntriesCommand::CarryUp),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: held_by_enter,
    },
    Binding {
        id: "carry_up_by_ctrl",
        action: Some(EntriesCommand::CarryUp),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN.ctrl()),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: held_by_ctrl,
    },
    Binding {
        id: "carry_down",
        action: Some(EntriesCommand::CarryDown),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: carries,
    },
    Binding {
        id: "put_down",
        action: Some(EntriesCommand::PutDown),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::PUT_DOWN, 1)),
        when: held_by_enter,
    },
    Binding {
        id: "put_down_early",
        action: Some(EntriesCommand::PutDown),
        keys: &["Enter", "Space"],
        shown: None,
        hint: None,
        when: held_by_ctrl,
    },
    Binding {
        id: "let_go",
        action: None,
        keys: &[],
        shown: Some(Key::CTRL),
        hint: Some(Hint::new(Word::LET_GO, 1)),
        when: held_by_ctrl,
    },
    Binding {
        id: "put_back",
        action: Some(EntriesCommand::PutBack),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: held_by_enter,
    },
    Binding {
        id: "put_back_early",
        action: Some(EntriesCommand::PutBack),
        keys: &["Escape"],
        shown: None,
        hint: None,
        when: held_by_ctrl,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormCommand {
    NextField,
    SelectText,
    Flip,
    OpenList,
    Previous,
    Next,
    ModifierLeft,
    ModifierRight,
    FlipModifier,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldKind {
    Text,
    Switch,
    Modifiers { options: usize },
    List,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FormMoment {
    field: Option<FieldKind>,
    last: bool,
    moves: bool,
}

impl FormMoment {
    pub(super) fn of(form: &EntryForm, selected: usize, moves: bool) -> Self {
        let field = form.fields.get(selected).map(|field| match &field.value {
            FormValue::Text(_) => FieldKind::Text,
            FormValue::Boolean(_) => FieldKind::Switch,
            FormValue::Mods { options, .. } => FieldKind::Modifiers {
                options: options.len(),
            },
            FormValue::List(_) => FieldKind::List,
        });
        Self {
            field,
            last: selected + 1 >= form.fields.len(),
            moves,
        }
    }
}

impl Command<FormMoment> for FormCommand {
    fn enabled(self, now: &FormMoment) -> bool {
        match self {
            Self::NextField => !now.last,
            Self::FlipModifier => modifier_count(now) > 0,
            Self::ModifierLeft | Self::ModifierRight => walks_modifiers(now),
            Self::SelectText
            | Self::Flip
            | Self::OpenList
            | Self::Previous
            | Self::Next
            | Self::Back => true,
        }
    }
}

pub(super) static FORM_KEYS: LazyLock<Keymap<FormCommand, FormMoment>> =
    LazyLock::new(|| Keymap::fixed(FORM_TABLE));

fn always(_: &FormMoment) -> bool {
    true
}

fn on_text(now: &FormMoment) -> bool {
    now.field == Some(FieldKind::Text)
}

fn on_last_text(now: &FormMoment) -> bool {
    on_text(now) && now.last
}

fn on_switch(now: &FormMoment) -> bool {
    now.field == Some(FieldKind::Switch)
}

fn on_list(now: &FormMoment) -> bool {
    now.field == Some(FieldKind::List)
}

fn on_modifiers(now: &FormMoment) -> bool {
    matches!(now.field, Some(FieldKind::Modifiers { .. }))
}

fn steps_on(now: &FormMoment) -> bool {
    (on_text(now) || on_modifiers(now)) && !now.last
}

fn modifier_count(now: &FormMoment) -> usize {
    match now.field {
        Some(FieldKind::Modifiers { options }) => options,
        Some(FieldKind::Text | FieldKind::Switch | FieldKind::List) | None => 0,
    }
}

fn walks_modifiers(now: &FormMoment) -> bool {
    modifier_count(now) > 1
}

fn form_move_word(now: &FormMoment) -> Option<HintLabel> {
    (now.moves && !walks_modifiers(now)).then(|| Word::MOVE.into())
}

const FORM_TABLE: &[Binding<FormCommand, FormMoment>] = &[
    Binding {
        id: "next_field",
        action: Some(FormCommand::NextField),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::NEXT, 1)),
        when: steps_on,
    },
    Binding {
        id: "select_text",
        action: Some(FormCommand::SelectText),
        keys: &["Enter"],
        shown: None,
        hint: None,
        when: on_last_text,
    },
    Binding {
        id: "flip",
        action: Some(FormCommand::Flip),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::FLIP, 1)),
        when: on_switch,
    },
    Binding {
        id: "open_list",
        action: Some(FormCommand::OpenList),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::EDIT, 1)),
        when: on_list,
    },
    Binding {
        id: "previous",
        action: Some(FormCommand::Previous),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::asks(form_move_word, 1)),
        when: always,
    },
    Binding {
        id: "next",
        action: Some(FormCommand::Next),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: always,
    },
    Binding {
        id: "modifier_left",
        action: Some(FormCommand::ModifierLeft),
        keys: &["Left"],
        shown: Some(Key::ARROWS),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: on_modifiers,
    },
    Binding {
        id: "modifier_right",
        action: Some(FormCommand::ModifierRight),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: on_modifiers,
    },
    Binding {
        id: "flip_modifier",
        action: Some(FormCommand::FlipModifier),
        keys: &["Space"],
        shown: None,
        hint: Some(Hint::new(Word::FLIP, 1)),
        when: on_modifiers,
    },
    Binding {
        id: "type",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::EDIT, 1)),
        when: on_text,
    },
    Binding {
        id: "back",
        action: Some(FormCommand::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: always,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{
        EntriesCommand, EntriesMoment, FieldKind, FormCommand, FormMoment, ENTRIES_KEYS, FORM_KEYS,
    };
    use crate::key::Key;
    use crate::settings_panel::view::entries_carry::Held;
    use crate::word::Word;

    fn stroke(key: &str) -> Keystroke {
        Keystroke::parse(key).unwrap()
    }

    fn entries(now: &EntriesMoment, key: &str) -> Option<EntriesCommand> {
        ENTRIES_KEYS.action(&now.stroke(&stroke(key)), now)
    }

    fn entries_words(now: &EntriesMoment) -> Vec<(Key, String)> {
        ENTRIES_KEYS
            .offers(now)
            .into_iter()
            .map(|offer| (offer.key, offer.label.text().to_owned()))
            .collect()
    }

    fn form_words(now: &FormMoment) -> Vec<(Key, String)> {
        FORM_KEYS
            .offers(now)
            .into_iter()
            .map(|offer| (offer.key, offer.label.text().to_owned()))
            .collect()
    }

    fn named(words: &[(Key, Word)]) -> Vec<(Key, String)> {
        words
            .iter()
            .map(|(key, word)| (*key, word.text().to_owned()))
            .collect()
    }

    fn list(entries: usize, on_add: bool) -> EntriesMoment {
        EntriesMoment {
            held: None,
            reorder: false,
            on_add,
            entries,
            moves: entries > 0,
            add: Word::ADD.into(),
        }
    }

    #[test]
    fn an_empty_list_offers_no_move_and_no_remove() {
        let empty = list(0, true);
        assert_eq!(
            entries_words(&empty),
            named(&[
                (Key::ENTER, Word::ADD),
                (Key::letter('a'), Word::ADD),
                (Key::ESC, Word::BACK),
            ])
        );
        assert_eq!(entries(&empty, "backspace"), None);
        assert_eq!(entries(&empty, "enter"), Some(EntriesCommand::Add));
        assert_eq!(entries(&empty, "shift-a"), Some(EntriesCommand::Add));
        assert_eq!(entries(&empty, "ctrl-a"), None);
    }

    #[test]
    fn a_lone_entry_can_be_picked_up_but_not_reordered() {
        let lone = EntriesMoment {
            reorder: true,
            ..list(1, false)
        };
        let words = entries_words(&lone);
        assert!(!words.contains(&(Key::UP_DOWN.ctrl(), Word::REORDER.text().to_owned())));
        assert_eq!(entries(&lone, "ctrl-up"), Some(EntriesCommand::LiftUp));
        assert_eq!(entries(&lone, "enter"), Some(EntriesCommand::PickUp));

        let carried = EntriesMoment {
            held: Some(Held::Enter),
            ..lone
        };
        assert_eq!(
            entries_words(&carried),
            named(&[(Key::ENTER, Word::PUT_DOWN), (Key::ESC, Word::CANCEL)])
        );
        assert_eq!(entries(&carried, "up"), None);
        assert_eq!(entries(&carried, "down"), None);
        assert_eq!(entries(&carried, "a"), None);
        assert_eq!(entries(&carried, "backspace"), None);
    }

    #[test]
    fn ctrl_with_an_arrow_only_steps_where_nothing_can_be_lifted() {
        let plain = list(2, false);
        assert_eq!(entries(&plain, "ctrl-up"), Some(EntriesCommand::Previous));
        let ordered = EntriesMoment {
            reorder: true,
            ..plain
        };
        assert_eq!(
            entries(&ordered, "ctrl-down"),
            Some(EntriesCommand::LiftDown)
        );
        assert_eq!(entries(&ordered, "down"), Some(EntriesCommand::Next));
        let held = EntriesMoment {
            held: Some(Held::Ctrl),
            ..ordered
        };
        assert_eq!(entries(&held, "ctrl-down"), Some(EntriesCommand::CarryDown));
        assert_eq!(entries(&held, "escape"), Some(EntriesCommand::PutBack));
    }

    fn form(field: FieldKind, last: bool, moves: bool) -> FormMoment {
        FormMoment {
            field: Some(field),
            last,
            moves,
        }
    }

    #[test]
    fn the_last_field_has_no_next_one() {
        let only = form(FieldKind::Text, true, false);
        assert_eq!(
            form_words(&only),
            named(&[(Key::TYPE, Word::EDIT), (Key::ESC, Word::BACK)])
        );
        assert_eq!(
            FORM_KEYS.action(&stroke("enter"), &only),
            Some(FormCommand::SelectText)
        );
        let modifiers = form(FieldKind::Modifiers { options: 3 }, true, true);
        assert_eq!(
            form_words(&modifiers),
            named(&[
                (Key::ARROWS, Word::MOVE),
                (Key::SPACE, Word::FLIP),
                (Key::ESC, Word::BACK),
            ])
        );
        assert_eq!(FORM_KEYS.action(&stroke("enter"), &modifiers), None);
    }

    #[test]
    fn modifiers_without_options_have_nothing_to_flip_or_walk() {
        let bare = form(FieldKind::Modifiers { options: 0 }, false, true);
        assert_eq!(
            form_words(&bare),
            named(&[
                (Key::ENTER, Word::NEXT),
                (Key::UP_DOWN, Word::MOVE),
                (Key::ESC, Word::BACK),
            ])
        );
        for key in ["left", "right", "space"] {
            assert_eq!(FORM_KEYS.action(&stroke(key), &bare), None, "{key}");
        }
    }

    #[test]
    fn a_letter_in_a_text_field_is_typed() {
        let text = form(FieldKind::Text, false, true);
        for key in ["a", "space", "left", "backspace"] {
            assert_eq!(FORM_KEYS.action(&stroke(key), &text), None, "{key}");
        }
        assert_eq!(
            FORM_KEYS.action(&stroke("enter"), &text),
            Some(FormCommand::NextField)
        );
    }
}
