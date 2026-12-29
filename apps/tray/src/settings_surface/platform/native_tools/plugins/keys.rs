use std::sync::LazyLock;

use qol_gpui::key::Key;
use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Move,
    Activate,
    Delete,
    AddSource,
    CancelName,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moment {
    List {
        rows: usize,
        enter: Option<Word>,
        delete: Option<Word>,
    },
    Naming {
        adding: bool,
    },
}

pub(super) static KEYS: LazyLock<Keymap<Command, Moment>> = LazyLock::new(|| Keymap::fixed(TABLE));

impl qol_gpui::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Move => matches!(now, Moment::List { rows, .. } if *rows > 1),
            Self::Activate => enter_word(now).is_some(),
            Self::Delete => delete_word(now).is_some(),
            Self::AddSource => *now == Moment::Naming { adding: false },
            Self::CancelName | Self::Back => true,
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

fn delete_word(now: &Moment) -> Option<HintLabel> {
    match now {
        Moment::List { delete, .. } => delete.map(Into::into),
        Moment::Naming { .. } => None,
    }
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
        id: "delete",
        action: Some(Command::Delete),
        keys: &["Delete", "Backspace"],
        shown: None,
        hint: Some(Hint::asks(delete_word, 1)),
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
        id: "back",
        action: Some(Command::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: listing,
    },
    Binding {
        id: "add_source",
        action: Some(Command::AddSource),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::ADD, 1)),
        when: naming,
    },
    Binding {
        id: "type_repo",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::REPO, 1)),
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
    fn a_loading_list_only_offers_to_go_back() {
        let now = Moment::List {
            rows: 0,
            enter: None,
            delete: None,
        };
        assert_eq!(words(&now), ["back"]);
        for key in ["up", "down", "enter", "space", "delete", "backspace"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
    }

    #[test]
    fn a_row_offers_what_it_can_do() {
        let now = Moment::List {
            rows: 2,
            enter: Some(Word::OPEN),
            delete: Some(Word::REMOVE),
        };
        assert_eq!(words(&now), ["open", "remove", "move", "back"]);
        assert_eq!(press("enter", &now), Some(Command::Activate));
        assert_eq!(press("space", &now), Some(Command::Activate));
        assert_eq!(press("delete", &now), Some(Command::Delete));
        assert_eq!(press("backspace", &now), Some(Command::Delete));
        for key in ["up", "down", "pageup", "pagedown", "home", "end"] {
            assert_eq!(press(key, &now), Some(Command::Move), "{key}");
        }
    }

    #[test]
    fn a_source_is_added_once() {
        let typing = Moment::Naming { adding: false };
        assert_eq!(words(&typing), ["add", "owner/repo", "cancel"]);
        assert_eq!(press("enter", &typing), Some(Command::AddSource));
        assert_eq!(press("space", &typing), None);
        let adding = Moment::Naming { adding: true };
        assert_eq!(words(&adding), ["owner/repo", "cancel"]);
        assert_eq!(press("enter", &adding), None);
        assert_eq!(press("escape", &adding), Some(Command::CancelName));
    }
}
