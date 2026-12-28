use std::sync::LazyLock;

use qol_gpui::key::Key;
use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::settings_panel::commit::words;
use qol_gpui::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Move,
    Activate,
    Remove,
    FinishName,
    CancelName,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moment {
    List {
        rows: usize,
        enter: Option<Word>,
        remove: Option<Word>,
    },
    Naming {
        pending: bool,
    },
}

pub(super) static KEYS: LazyLock<Keymap<Command, Moment>> = LazyLock::new(|| Keymap::fixed(TABLE));

impl qol_gpui::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Move => matches!(now, Moment::List { rows, .. } if *rows > 1),
            Self::Activate => enter_word(now).is_some(),
            Self::Remove => remove_word(now).is_some(),
            Self::FinishName | Self::CancelName | Self::Back => true,
        }
    }
}

fn listing(now: &Moment) -> bool {
    matches!(now, Moment::List { .. })
}

fn naming(now: &Moment) -> bool {
    matches!(now, Moment::Naming { .. })
}

fn enter_word(now: &Moment) -> Option<HintLabel> {
    match now {
        Moment::List { enter, .. } => enter.map(Into::into),
        Moment::Naming { .. } => None,
    }
}

fn remove_word(now: &Moment) -> Option<HintLabel> {
    match now {
        Moment::List { remove, .. } => remove.map(Into::into),
        Moment::Naming { .. } => None,
    }
}

fn finish_word(now: &Moment) -> Option<HintLabel> {
    (*now == Moment::Naming { pending: false }).then(|| words::CONFIRM.into())
}

const TABLE: &[Binding<Command, Moment>] = &[
    Binding {
        id: "activate",
        action: Some(Command::Activate),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(enter_word, 1)),
        when: listing,
    },
    Binding {
        id: "remove",
        action: Some(Command::Remove),
        keys: &["Backspace", "Delete"],
        shown: None,
        hint: Some(Hint::asks(remove_word, 1)),
        when: listing,
    },
    Binding {
        id: "move",
        action: Some(Command::Move),
        keys: list_keys::ALL,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: listing,
    },
    Binding {
        id: "tab",
        action: Some(Command::Move),
        keys: &["Tab", "Shift+Tab"],
        shown: None,
        hint: None,
        when: listing,
    },
    Binding {
        id: "back",
        action: Some(Command::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: listing,
    },
    Binding {
        id: "finish_name",
        action: Some(Command::FinishName),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(finish_word, 1)),
        when: naming,
    },
    Binding {
        id: "type_name",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::EDIT, 1)),
        when: naming,
    },
    Binding {
        id: "cancel_name",
        action: Some(Command::CancelName),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: naming,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;
    use qol_gpui::Word;

    use super::{Command, Moment, KEYS};

    fn press(key: &str, now: &Moment) -> Option<Command> {
        let stroke = Keystroke::parse(key).expect("a readable key");
        KEYS.action(&stroke, now)
    }

    fn words(now: &Moment) -> Vec<String> {
        KEYS.offers(now)
            .iter()
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn a_pending_row_neither_enters_nor_removes() {
        let now = Moment::List {
            rows: 1,
            enter: None,
            remove: None,
        };
        assert_eq!(words(&now), ["back"]);
        for key in ["up", "down", "tab", "enter", "space", "backspace", "delete"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
        assert_eq!(press("escape", &now), Some(Command::Back));
    }

    #[test]
    fn a_row_offers_what_it_can_do() {
        let now = Moment::List {
            rows: 2,
            enter: Some(Word::OPEN),
            remove: Some(Word::UNLINK),
        };
        assert_eq!(words(&now), ["open", "unlink", "move", "back"]);
        for (key, command) in [
            ("enter", Command::Activate),
            ("space", Command::Activate),
            ("backspace", Command::Remove),
            ("delete", Command::Remove),
            ("tab", Command::Move),
            ("shift-tab", Command::Move),
            ("pageup", Command::Move),
            ("end", Command::Move),
        ] {
            assert_eq!(press(key, &now), Some(command), "{key}");
        }
    }

    #[test]
    fn a_pending_rename_is_not_offered_and_enter_still_closes_it() {
        let typing = Moment::Naming { pending: false };
        assert_eq!(words(&typing), ["save", "edit", "cancel"]);
        assert_eq!(press("enter", &typing), Some(Command::FinishName));
        let pending = Moment::Naming { pending: true };
        assert_eq!(words(&pending), ["edit", "cancel"]);
        assert_eq!(press("enter", &pending), Some(Command::FinishName));
    }
}
