use std::sync::LazyLock;

use qol_gpui::key::Key;
use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Move,
    Activate,
    Check,
    Back,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reach {
    #[default]
    Dead,
    Quiet,
    Says(Word),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Moment {
    pub(super) rows: usize,
    pub(super) enter: Reach,
    pub(super) check: Reach,
}

pub(super) static KEYS: LazyLock<Keymap<Command, Moment>> = LazyLock::new(|| Keymap::fixed(TABLE));

impl Reach {
    fn label(self) -> Option<HintLabel> {
        match self {
            Self::Says(word) => Some(word.into()),
            Self::Dead | Self::Quiet => None,
        }
    }
}

impl qol_gpui::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Move => now.rows > 1,
            Self::Activate => now.enter != Reach::Dead,
            Self::Check => now.check != Reach::Dead,
            Self::Back => true,
        }
    }
}

fn always(_: &Moment) -> bool {
    true
}

fn enter_word(now: &Moment) -> Option<HintLabel> {
    now.enter.label()
}

fn check_word(now: &Moment) -> Option<HintLabel> {
    now.check.label()
}

const TABLE: &[Binding<Command, Moment>] = &[
    Binding {
        id: "activate",
        action: Some(Command::Activate),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(enter_word, 1)),
        when: always,
    },
    Binding {
        id: "check",
        action: Some(Command::Check),
        keys: &["C"],
        shown: None,
        hint: Some(Hint::asks(check_word, 1)),
        when: always,
    },
    Binding {
        id: "move",
        action: Some(Command::Move),
        keys: list_keys::ALL,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: always,
    },
    Binding {
        id: "back",
        action: Some(Command::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: always,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;
    use qol_gpui::Word;

    use super::{Command, Moment, Reach, KEYS};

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
    fn only_escape_works_before_there_is_a_row() {
        let now = Moment::default();
        assert_eq!(words(&now), ["back"]);
        for key in ["up", "down", "enter", "space", "c"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
        assert_eq!(press("escape", &now), Some(Command::Back));
    }

    #[test]
    fn a_row_that_does_something_says_what() {
        let now = Moment {
            rows: 3,
            enter: Reach::Says(Word::OPEN),
            check: Reach::Says(Word::CHECK_NOW),
        };
        assert_eq!(words(&now), ["open", "check now", "move", "back"]);
        for (key, command) in [
            ("enter", Command::Activate),
            ("space", Command::Activate),
            ("c", Command::Check),
            ("down", Command::Move),
            ("up", Command::Move),
            ("pageup", Command::Move),
            ("home", Command::Move),
        ] {
            assert_eq!(press(key, &now), Some(command), "{key}");
        }
    }

    #[test]
    fn a_quiet_key_works_without_a_hint() {
        let now = Moment {
            rows: 1,
            enter: Reach::Quiet,
            check: Reach::Quiet,
        };
        assert_eq!(words(&now), ["back"]);
        assert_eq!(press("enter", &now), Some(Command::Activate));
        assert_eq!(press("c", &now), Some(Command::Check));
        assert_eq!(press("down", &now), None);
    }
}
