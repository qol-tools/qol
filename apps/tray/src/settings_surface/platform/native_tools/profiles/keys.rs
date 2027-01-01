use std::sync::LazyLock;

use qol_gpui::key::Key;
use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Move,
    Activate,
    CreateProfile,
    CancelName,
    Back,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Moment {
    List {
        rows: usize,
        enter: Option<HintLabel>,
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
            Self::CreateProfile => *now == Moment::Naming { pending: false },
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
        Moment::List { enter, .. } => enter.clone(),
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
        id: "create_profile",
        action: Some(Command::CreateProfile),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::CREATE, 1)),
        when: naming,
    },
    Binding {
        id: "type_name",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::NAME, 1)),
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
        };
        assert_eq!(words(&now), ["back"]);
        for key in ["up", "down", "tab", "shift-tab", "enter", "space"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
        assert_eq!(press("escape", &now), Some(Command::Back));
    }

    #[test]
    fn a_row_offers_what_enter_does() {
        let now = Moment::List {
            rows: 2,
            enter: Some(Word::OPEN.into()),
        };
        assert_eq!(words(&now), ["open", "move", "back"]);
        for (key, command) in [
            ("enter", Command::Activate),
            ("space", Command::Activate),
            ("down", Command::Move),
            ("tab", Command::Move),
            ("up", Command::Move),
            ("shift-tab", Command::Move),
            ("pagedown", Command::Move),
            ("end", Command::Move),
        ] {
            assert_eq!(press(key, &now), Some(command), "{key}");
        }
    }

    #[test]
    fn a_profile_is_created_once() {
        let typing = Moment::Naming { pending: false };
        assert_eq!(words(&typing), ["create", "name", "cancel"]);
        assert_eq!(press("enter", &typing), Some(Command::CreateProfile));
        assert_eq!(press("home", &typing), None);
        let pending = Moment::Naming { pending: true };
        assert_eq!(words(&pending), ["name", "cancel"]);
        assert_eq!(press("enter", &pending), None);
        assert_eq!(press("escape", &pending), Some(Command::CancelName));
    }
}
