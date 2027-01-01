use std::sync::LazyLock;

use gpui::{Keystroke, Modifiers};

use crate::key::Key;
use crate::keymap::{Binding, Command, Hint, Keymap};
use crate::word::Word;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GridCommand {
    Left,
    Right,
    Up,
    Down,
    NextGroup,
    PreviousGroup,
    Cancel,
    Choose,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct GridMoment {
    pub(super) can_move: bool,
    pub(super) can_switch: bool,
    pub(super) can_choose: bool,
}

impl Command<GridMoment> for GridCommand {
    fn enabled(self, now: &GridMoment) -> bool {
        match self {
            Self::Left | Self::Right | Self::Up | Self::Down => now.can_move,
            Self::NextGroup | Self::PreviousGroup => now.can_switch,
            Self::Choose => now.can_choose,
            Self::Cancel => true,
        }
    }
}

pub(super) static MOVES: LazyLock<Keymap<GridCommand, GridMoment>> =
    LazyLock::new(|| Keymap::fixed(MOVE_KEYS));
pub(super) static ANSWERS: LazyLock<Keymap<GridCommand, GridMoment>> =
    LazyLock::new(|| Keymap::fixed(ANSWER_KEYS));

const MOVE_KEYS: &[Binding<GridCommand, GridMoment>] = &[
    Binding {
        id: "left",
        action: Some(GridCommand::Left),
        keys: &["Left"],
        shown: Some(Key::ARROWS),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: |_| true,
    },
    Binding {
        id: "right",
        action: Some(GridCommand::Right),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "up",
        action: Some(GridCommand::Up),
        keys: &["Up"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "down",
        action: Some(GridCommand::Down),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "next_group",
        action: Some(GridCommand::NextGroup),
        keys: &["Tab"],
        shown: None,
        hint: Some(Hint::new(Word::SWITCH, 1)),
        when: |_| true,
    },
    Binding {
        id: "previous_group",
        action: Some(GridCommand::PreviousGroup),
        keys: &["Shift+Tab"],
        shown: None,
        hint: None,
        when: |_| true,
    },
];

const ANSWER_KEYS: &[Binding<GridCommand, GridMoment>] = &[
    Binding {
        id: "cancel",
        action: Some(GridCommand::Cancel),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::CANCEL, 1)),
        when: |_| true,
    },
    Binding {
        id: "choose",
        action: Some(GridCommand::Choose),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::SHARE, 1)),
        when: |_| true,
    },
];

pub(super) fn pressed(keystroke: &Keystroke, now: &GridMoment) -> Option<GridCommand> {
    let stroke = without_stray_shift(keystroke);
    MOVES
        .action(&stroke, now)
        .or_else(|| ANSWERS.action(&stroke, now))
}

fn without_stray_shift(keystroke: &Keystroke) -> Keystroke {
    Keystroke {
        modifiers: Modifiers {
            shift: keystroke.modifiers.shift && keystroke.key == "tab",
            ..keystroke.modifiers
        },
        ..keystroke.clone()
    }
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{pressed, GridCommand, GridMoment, ANSWERS, MOVES};

    const READY: GridMoment = GridMoment {
        can_move: true,
        can_switch: true,
        can_choose: true,
    };

    fn press(key: &str, now: &GridMoment) -> Option<GridCommand> {
        pressed(&Keystroke::parse(key).expect("a readable key"), now)
    }

    fn words(now: &GridMoment) -> Vec<String> {
        MOVES
            .offers(now)
            .iter()
            .chain(&ANSWERS.offers(now))
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn every_key_of_a_full_grid_has_its_command() {
        let cases = [
            ("left", Some(GridCommand::Left)),
            ("right", Some(GridCommand::Right)),
            ("up", Some(GridCommand::Up)),
            ("shift-down", Some(GridCommand::Down)),
            ("tab", Some(GridCommand::NextGroup)),
            ("shift-tab", Some(GridCommand::PreviousGroup)),
            ("escape", Some(GridCommand::Cancel)),
            ("shift-enter", Some(GridCommand::Choose)),
            ("ctrl-enter", None),
            ("alt-left", None),
            ("a", None),
        ];
        for (key, expected) in cases {
            assert_eq!(press(key, &READY), expected, "key: {key}");
        }
        assert_eq!(words(&READY), ["move", "switch", "cancel", "share"]);
    }

    #[test]
    fn a_lone_chosen_tile_neither_moves_nor_offers_to() {
        let now = GridMoment {
            can_move: false,
            can_switch: false,
            ..READY
        };
        assert_eq!(words(&now), ["cancel", "share"]);
        for key in ["left", "right", "up", "down", "tab", "shift-tab"] {
            assert_eq!(press(key, &now), None, "key: {key}");
        }
    }

    #[test]
    fn nothing_chosen_means_nothing_to_share() {
        let now = GridMoment {
            can_choose: false,
            ..READY
        };
        assert_eq!(words(&now), ["move", "switch", "cancel"]);
        assert_eq!(press("enter", &now), None);
    }
}
