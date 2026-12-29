use std::sync::LazyLock;

use crate::key::Key;
use crate::keymap::{Binding, Hint, Keymap};
use crate::list_keys;
use crate::settings_panel::components::HintTone;
use crate::word::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Off,
    On,
    Enter,
    Step,
    Escape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Leaving {
    Cancel,
    Back,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Moment {
    pub(super) page: bool,
    pub(super) feature: Option<bool>,
    pub(super) pressing: bool,
    pub(super) enter: Option<HintLabel>,
    pub(super) asking: bool,
    pub(super) moves: bool,
    pub(super) leaving: Leaving,
}

impl crate::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Off => now.feature == Some(true) && !now.pressing,
            Self::On => now.feature == Some(false) && !now.pressing,
            Self::Enter => now.enter.is_some(),
            Self::Step => now.page,
            Self::Escape => true,
        }
    }
}

pub(super) static KEYS: LazyLock<Keymap<Command, Moment>> = LazyLock::new(|| Keymap::fixed(TABLE));

fn always(_: &Moment) -> bool {
    true
}

fn enter_word(now: &Moment) -> Option<HintLabel> {
    now.enter.clone()
}

fn enter_tone(now: &Moment) -> HintTone {
    if now.asking {
        HintTone::Discard
    } else {
        HintTone::Plain
    }
}

fn move_word(now: &Moment) -> Option<HintLabel> {
    now.moves.then(|| Word::MOVE.into())
}

fn cancels(now: &Moment) -> bool {
    now.leaving == Leaving::Cancel
}

fn goes_back(now: &Moment) -> bool {
    now.leaving == Leaving::Back
}

fn closes(now: &Moment) -> bool {
    now.leaving == Leaving::Close
}

const TABLE: &[Binding<Command, Moment>] = &[
    Binding {
        id: "off",
        action: Some(Command::Off),
        keys: &["Left"],
        shown: None,
        hint: Some(Hint::new(Word::OFF, 1)),
        when: always,
    },
    Binding {
        id: "on",
        action: Some(Command::On),
        keys: &["Right"],
        shown: None,
        hint: Some(Hint::new(Word::ON, 1)),
        when: always,
    },
    Binding {
        id: "enter",
        action: Some(Command::Enter),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(enter_word, 1).toned(enter_tone)),
        when: always,
    },
    Binding {
        id: "step",
        action: Some(Command::Step),
        keys: list_keys::ALL,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::asks(move_word, 1)),
        when: always,
    },
    Binding {
        id: "tab",
        action: Some(Command::Step),
        keys: &["Tab", "Shift+Tab"],
        shown: None,
        hint: None,
        when: always,
    },
    Binding {
        id: "cancel",
        action: Some(Command::Escape),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: cancels,
    },
    Binding {
        id: "back",
        action: Some(Command::Escape),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: goes_back,
    },
    Binding {
        id: "close",
        action: Some(Command::Escape),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: closes,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{Command, Leaving, Moment, KEYS};
    use crate::settings_panel::components::HintTone;
    use crate::word::{HintLabel, Word};

    fn moment() -> Moment {
        Moment {
            page: true,
            feature: None,
            pressing: false,
            enter: None,
            asking: false,
            moves: false,
            leaving: Leaving::Close,
        }
    }

    fn press(key: &str, now: &Moment) -> Option<Command> {
        KEYS.action(&Keystroke::parse(key).unwrap(), now)
    }

    fn words(now: &Moment) -> Vec<HintLabel> {
        KEYS.offers(now)
            .into_iter()
            .map(|offer| offer.label)
            .collect()
    }

    #[test]
    fn a_switch_offers_only_the_state_it_is_not_in() {
        let on = Moment {
            feature: Some(true),
            ..moment()
        };
        assert_eq!(words(&on), [Word::OFF.into(), Word::CLOSE.into()]);
        assert_eq!(press("left", &on), Some(Command::Off));
        assert_eq!(press("right", &on), None);
        let off = Moment {
            feature: Some(false),
            ..moment()
        };
        assert_eq!(words(&off), [Word::ON.into(), Word::CLOSE.into()]);
        assert_eq!(press("left", &off), None);
        assert_eq!(press("right", &off), Some(Command::On));
        let waiting = Moment {
            pressing: true,
            ..off
        };
        assert_eq!(words(&waiting), [Word::CLOSE.into()]);
        assert_eq!(press("right", &waiting), None);
    }

    #[test]
    fn enter_says_nothing_when_the_row_does_nothing() {
        let still = moment();
        assert_eq!(words(&still), [Word::CLOSE.into()]);
        assert_eq!(press("enter", &still), None);
        assert_eq!(press("space", &still), None);
        let opens = Moment {
            enter: Some(Word::OPEN.into()),
            moves: true,
            leaving: Leaving::Back,
            ..moment()
        };
        assert_eq!(
            words(&opens),
            [Word::OPEN.into(), Word::MOVE.into(), Word::BACK.into()]
        );
        assert_eq!(press("enter", &opens), Some(Command::Enter));
    }

    #[test]
    fn a_question_is_drawn_in_the_discard_tone_and_can_be_cancelled() {
        let asks = Moment {
            enter: Some(Word::REMOVE.into()),
            asking: true,
            moves: true,
            leaving: Leaving::Cancel,
            ..moment()
        };
        assert_eq!(KEYS.offers(&asks)[0].tone, HintTone::Discard);
        assert_eq!(
            words(&asks),
            [Word::REMOVE.into(), Word::MOVE.into(), Word::CANCEL.into()]
        );
        assert_eq!(press("escape", &asks), Some(Command::Escape));
    }

    #[test]
    fn a_page_that_is_still_loading_has_nothing_to_move() {
        let loading = Moment {
            page: false,
            ..moment()
        };
        assert_eq!(words(&loading), [Word::CLOSE.into()]);
        for key in ["up", "down", "tab", "shift-tab"] {
            assert_eq!(press(key, &loading), None, "{key}");
        }
    }
}
