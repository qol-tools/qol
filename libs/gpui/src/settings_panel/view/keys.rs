use std::sync::LazyLock;

use super::super::commit::words;
use crate::key::Key;
use crate::keymap::{Binding, Command, Hint, Keymap};
use crate::word::{HintLabel, Word};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanelCommand {
    OpenPlugin,
    PreviousPlugin,
    NextPlugin,
    OpenDevice,
    PreviousDevice,
    NextDevice,
    LeaveDevice,
    PickColor,
    MoveOnWheel,
    LeaveWheel,
    CommitEdit,
    DropEdit,
    Lower,
    Higher,
    Lowest,
    Highest,
    Enter,
    EnterFromFilter,
    TurnOff,
    TurnOn,
    SlideDown,
    SlideUp,
    Previous,
    Next,
    OpenFilter,
    SettleFilter,
    Leave,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scene {
    Rail,
    Devices,
    Wheel,
    Edit,
    Card,
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Leaving {
    Device,
    Search,
    Close,
    Back,
}

#[derive(Clone, Debug)]
pub(super) struct PanelMoment {
    pub(super) scene: Scene,
    pub(super) filter_open: bool,
    pub(super) takes_filter: bool,
    pub(super) finder: bool,
    pub(super) number: bool,
    pub(super) enter: Option<HintLabel>,
    pub(super) enters: bool,
    pub(super) moves: bool,
    pub(super) slides: bool,
    pub(super) switch: Option<bool>,
    pub(super) leaving: Leaving,
}

impl Command<PanelMoment> for PanelCommand {
    fn enabled(self, now: &PanelMoment) -> bool {
        match self {
            Self::Enter => now.enters,
            Self::PreviousDevice | Self::NextDevice => now.moves,
            Self::OpenPlugin
            | Self::PreviousPlugin
            | Self::NextPlugin
            | Self::OpenDevice
            | Self::LeaveDevice
            | Self::PickColor
            | Self::MoveOnWheel
            | Self::LeaveWheel
            | Self::CommitEdit
            | Self::DropEdit
            | Self::Lower
            | Self::Higher
            | Self::Lowest
            | Self::Highest
            | Self::EnterFromFilter
            | Self::TurnOff
            | Self::TurnOn
            | Self::SlideDown
            | Self::SlideUp
            | Self::Previous
            | Self::Next
            | Self::OpenFilter
            | Self::SettleFilter
            | Self::Leave
            | Self::Close => true,
        }
    }
}

pub(super) static PANEL_KEYS: LazyLock<Keymap<PanelCommand, PanelMoment>> =
    LazyLock::new(|| Keymap::fixed(PANEL_TABLE));

fn on_rail(now: &PanelMoment) -> bool {
    now.scene == Scene::Rail
}

fn on_devices(now: &PanelMoment) -> bool {
    now.scene == Scene::Devices
}

fn on_wheel(now: &PanelMoment) -> bool {
    now.scene == Scene::Wheel
}

fn on_edit(now: &PanelMoment) -> bool {
    now.scene == Scene::Edit
}

fn on_body(now: &PanelMoment) -> bool {
    now.scene == Scene::Body
}

fn on_rows(now: &PanelMoment) -> bool {
    on_body(now) && !now.filter_open
}

fn in_filter(now: &PanelMoment) -> bool {
    on_body(now) && now.filter_open
}

fn rail_searches(now: &PanelMoment) -> bool {
    on_rail(now) && now.takes_filter
}

fn devices_search(now: &PanelMoment) -> bool {
    on_devices(now) && now.takes_filter
}

fn rows_search(now: &PanelMoment) -> bool {
    on_rows(now) && now.takes_filter && now.leaving == Leaving::Close
}

fn filters_by_typing(now: &PanelMoment) -> bool {
    in_filter(now) || (on_rows(now) && now.takes_filter && now.finder)
}

fn takes_filter(now: &PanelMoment) -> bool {
    now.takes_filter
}

fn wheel_leaves_to_search(now: &PanelMoment) -> bool {
    on_wheel(now) && now.leaving == Leaving::Search
}

fn wheel_leaves_to_panel(now: &PanelMoment) -> bool {
    on_wheel(now) && now.leaving == Leaving::Close
}

fn wheel_leaves_to_card(now: &PanelMoment) -> bool {
    on_wheel(now) && now.leaving == Leaving::Back
}

fn steps_number(now: &PanelMoment) -> bool {
    now.number && (on_edit(now) || on_body(now))
}

fn steps_rows(now: &PanelMoment) -> bool {
    on_edit(now) || on_body(now)
}

fn slides(now: &PanelMoment) -> bool {
    on_rows(now) && now.slides
}

fn turns_off(now: &PanelMoment) -> bool {
    on_rows(now) && !now.slides && now.switch == Some(true) && now.leaving != Leaving::Device
}

fn turns_on(now: &PanelMoment) -> bool {
    on_rows(now) && !now.slides && now.switch == Some(false)
}

fn in_device(now: &PanelMoment) -> bool {
    on_rows(now) && now.leaving == Leaving::Device
}

fn leaves_search(now: &PanelMoment) -> bool {
    on_body(now) && now.leaving == Leaving::Search
}

fn leaves_panel(now: &PanelMoment) -> bool {
    on_devices(now) || (on_body(now) && now.leaving == Leaving::Close)
}

fn leaves_back(now: &PanelMoment) -> bool {
    on_body(now) && now.leaving == Leaving::Back
}

fn leaves_unsaid(now: &PanelMoment) -> bool {
    now.scene == Scene::Card || (on_body(now) && now.leaving == Leaving::Device)
}

fn enter_word(now: &PanelMoment) -> Option<HintLabel> {
    now.enter.clone()
}

fn devices_word(now: &PanelMoment) -> Option<HintLabel> {
    now.moves.then(|| Word::DEVICES.into())
}

fn step_word(now: &PanelMoment) -> Option<HintLabel> {
    on_edit(now).then(|| Word::CHANGE.into())
}

fn off_word(now: &PanelMoment) -> Option<HintLabel> {
    (!now.finder).then(|| Word::OFF.into())
}

fn on_word(now: &PanelMoment) -> Option<HintLabel> {
    (!now.finder).then(|| Word::ON.into())
}

fn slide_word(now: &PanelMoment) -> Option<HintLabel> {
    (!now.finder).then(|| Word::CHANGE.into())
}

fn move_word(now: &PanelMoment) -> Option<HintLabel> {
    (now.moves && on_body(now)).then(|| Word::MOVE.into())
}

fn filter_word(now: &PanelMoment) -> Option<HintLabel> {
    (!on_devices(now)).then(|| Word::FILTER.into())
}

const PANEL_TABLE: &[Binding<PanelCommand, PanelMoment>] = &[
    Binding {
        id: "open_plugin",
        action: Some(PanelCommand::OpenPlugin),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::OPEN, 1)),
        when: on_rail,
    },
    Binding {
        id: "previous_plugin",
        action: Some(PanelCommand::PreviousPlugin),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: on_rail,
    },
    Binding {
        id: "next_plugin",
        action: Some(PanelCommand::NextPlugin),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: on_rail,
    },
    Binding {
        id: "search_from_rail",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::SEARCH_PLUGINS, 1)),
        when: rail_searches,
    },
    Binding {
        id: "open_device",
        action: Some(PanelCommand::OpenDevice),
        keys: &["Right", "Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::ITS_SETTINGS, 1)),
        when: on_devices,
    },
    Binding {
        id: "previous_device",
        action: Some(PanelCommand::PreviousDevice),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::asks(devices_word, 1)),
        when: on_devices,
    },
    Binding {
        id: "next_device",
        action: Some(PanelCommand::NextDevice),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: on_devices,
    },
    Binding {
        id: "search_from_devices",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::SEARCH_PLUGINS, 1)),
        when: devices_search,
    },
    Binding {
        id: "pick_color",
        action: Some(PanelCommand::PickColor),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::CHOOSE, 1)),
        when: on_wheel,
    },
    Binding {
        id: "move_on_wheel",
        action: Some(PanelCommand::MoveOnWheel),
        keys: &["Up", "Down", "Left", "Right"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: on_wheel,
    },
    Binding {
        id: "leave_wheel_to_search",
        action: Some(PanelCommand::LeaveWheel),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 1)),
        when: wheel_leaves_to_search,
    },
    Binding {
        id: "leave_wheel_to_panel",
        action: Some(PanelCommand::LeaveWheel),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: wheel_leaves_to_panel,
    },
    Binding {
        id: "leave_wheel_to_card",
        action: Some(PanelCommand::LeaveWheel),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: wheel_leaves_to_card,
    },
    Binding {
        id: "commit_edit",
        action: Some(PanelCommand::CommitEdit),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(words::CONFIRM, 1)),
        when: on_edit,
    },
    Binding {
        id: "lower",
        action: Some(PanelCommand::Lower),
        keys: &["Left"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::asks(step_word, 1)),
        when: steps_number,
    },
    Binding {
        id: "higher",
        action: Some(PanelCommand::Higher),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: steps_number,
    },
    Binding {
        id: "lowest",
        action: Some(PanelCommand::Lowest),
        keys: &["Home"],
        shown: None,
        hint: None,
        when: steps_number,
    },
    Binding {
        id: "highest",
        action: Some(PanelCommand::Highest),
        keys: &["End"],
        shown: None,
        hint: None,
        when: steps_number,
    },
    Binding {
        id: "type_value",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::EDIT, 1)),
        when: on_edit,
    },
    Binding {
        id: "drop_edit",
        action: Some(PanelCommand::DropEdit),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: on_edit,
    },
    Binding {
        id: "enter",
        action: Some(PanelCommand::Enter),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(enter_word, 1)),
        when: on_rows,
    },
    Binding {
        id: "enter_from_filter",
        action: Some(PanelCommand::EnterFromFilter),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(enter_word, 1)),
        when: in_filter,
    },
    Binding {
        id: "turn_off",
        action: Some(PanelCommand::TurnOff),
        keys: &["Left"],
        shown: None,
        hint: Some(Hint::asks(off_word, 1)),
        when: turns_off,
    },
    Binding {
        id: "turn_on",
        action: Some(PanelCommand::TurnOn),
        keys: &["Right"],
        shown: None,
        hint: Some(Hint::asks(on_word, 1)),
        when: turns_on,
    },
    Binding {
        id: "slide_down",
        action: Some(PanelCommand::SlideDown),
        keys: &["Left"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::asks(slide_word, 1)),
        when: slides,
    },
    Binding {
        id: "slide_up",
        action: Some(PanelCommand::SlideUp),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: slides,
    },
    Binding {
        id: "previous",
        action: Some(PanelCommand::Previous),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::asks(move_word, 1)),
        when: steps_rows,
    },
    Binding {
        id: "next",
        action: Some(PanelCommand::Next),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: steps_rows,
    },
    Binding {
        id: "type_filter",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::FILTER, 1)),
        when: filters_by_typing,
    },
    Binding {
        id: "open_filter",
        action: Some(PanelCommand::OpenFilter),
        keys: &["/"],
        shown: None,
        hint: Some(Hint::asks(filter_word, 1)),
        when: takes_filter,
    },
    Binding {
        id: "settle_filter",
        action: Some(PanelCommand::SettleFilter),
        keys: &["Tab", "Shift+Tab"],
        shown: None,
        hint: None,
        when: in_filter,
    },
    Binding {
        id: "leave_device",
        action: Some(PanelCommand::LeaveDevice),
        keys: &["Left"],
        shown: None,
        hint: Some(Hint::new(Word::DEVICES, 1)),
        when: in_device,
    },
    Binding {
        id: "leave_search",
        action: Some(PanelCommand::Leave),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 1)),
        when: leaves_search,
    },
    Binding {
        id: "search_from_rows",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::SEARCH_PLUGINS, 1)),
        when: rows_search,
    },
    Binding {
        id: "close_rail",
        action: Some(PanelCommand::Close),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: on_rail,
    },
    Binding {
        id: "leave_panel",
        action: Some(PanelCommand::Leave),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CLOSE)),
        when: leaves_panel,
    },
    Binding {
        id: "leave_back",
        action: Some(PanelCommand::Leave),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: leaves_back,
    },
    Binding {
        id: "leave_unsaid",
        action: Some(PanelCommand::Leave),
        keys: &["Escape"],
        shown: None,
        hint: None,
        when: leaves_unsaid,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{words, Leaving, PanelCommand, PanelMoment, Scene, PANEL_KEYS};
    use crate::key::Key;
    use crate::word::Word;

    fn body() -> PanelMoment {
        PanelMoment {
            scene: Scene::Body,
            filter_open: false,
            takes_filter: true,
            finder: false,
            number: false,
            enter: None,
            enters: false,
            moves: false,
            slides: false,
            switch: None,
            leaving: Leaving::Close,
        }
    }

    fn pressed(now: &PanelMoment, key: &str) -> Option<PanelCommand> {
        PANEL_KEYS.action(&Keystroke::parse(key).unwrap(), now)
    }

    fn offered(now: &PanelMoment) -> Vec<(Key, String)> {
        PANEL_KEYS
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

    #[test]
    fn a_lone_row_that_does_nothing_offers_neither_enter_nor_move() {
        let lone = body();
        assert_eq!(
            offered(&lone),
            named(&[
                (Key::symbol('/'), Word::FILTER),
                (Key::TYPE, Word::SEARCH_PLUGINS),
                (Key::ESC, Word::CLOSE),
            ])
        );
        assert_eq!(pressed(&lone, "enter"), None);
        assert_eq!(pressed(&lone, "space"), None);
        assert_eq!(pressed(&lone, "left"), None);
        assert_eq!(
            pressed(&lone, "down"),
            Some(PanelCommand::Next),
            "down still scrolls a tall row"
        );
    }

    #[test]
    fn a_switch_offers_only_the_side_it_is_not_on() {
        let off = PanelMoment {
            switch: Some(false),
            leaving: Leaving::Back,
            ..body()
        };
        assert_eq!(
            offered(&off),
            named(&[
                (Key::RIGHT, Word::ON),
                (Key::symbol('/'), Word::FILTER),
                (Key::ESC, Word::BACK),
            ])
        );
        assert_eq!(pressed(&off, "left"), None);
        assert_eq!(pressed(&off, "right"), Some(PanelCommand::TurnOn));

        let on = PanelMoment {
            switch: Some(true),
            ..off
        };
        assert_eq!(pressed(&on, "left"), Some(PanelCommand::TurnOff));
        assert_eq!(pressed(&on, "right"), None);

        let slider = PanelMoment { slides: true, ..on };
        assert_eq!(
            offered(&slider),
            named(&[
                (Key::LEFT_RIGHT, Word::CHANGE),
                (Key::symbol('/'), Word::FILTER),
                (Key::ESC, Word::BACK),
            ])
        );
        assert_eq!(pressed(&slider, "left"), Some(PanelCommand::SlideDown));
    }

    #[test]
    fn left_leaves_a_device_instead_of_turning_its_switch_off() {
        let inside = PanelMoment {
            switch: Some(true),
            leaving: Leaving::Device,
            ..body()
        };
        assert_eq!(
            offered(&inside),
            named(&[(Key::symbol('/'), Word::FILTER), (Key::LEFT, Word::DEVICES),])
        );
        assert_eq!(pressed(&inside, "left"), Some(PanelCommand::LeaveDevice));
        assert_eq!(pressed(&inside, "escape"), Some(PanelCommand::Leave));
    }

    #[test]
    fn an_open_filter_takes_the_side_keys_and_space() {
        let typing = PanelMoment {
            filter_open: true,
            takes_filter: false,
            enter: Some(Word::FLIP.into()),
            enters: true,
            moves: true,
            slides: true,
            switch: Some(true),
            leaving: Leaving::Back,
            ..body()
        };
        assert_eq!(
            offered(&typing),
            named(&[
                (Key::ENTER, Word::FLIP),
                (Key::UP_DOWN, Word::MOVE),
                (Key::TYPE, Word::FILTER),
                (Key::ESC, Word::BACK),
            ])
        );
        for key in ["left", "right", "space", "/", "a"] {
            assert_eq!(pressed(&typing, key), None, "{key}");
        }
        assert_eq!(
            pressed(&typing, "enter"),
            Some(PanelCommand::EnterFromFilter)
        );
        for key in ["tab", "shift-tab"] {
            assert_eq!(pressed(&typing, key), Some(PanelCommand::SettleFilter));
        }
    }

    #[test]
    fn a_lone_device_offers_no_other_device() {
        let lone = PanelMoment {
            scene: Scene::Devices,
            ..body()
        };
        assert_eq!(
            offered(&lone),
            named(&[
                (Key::RIGHT, Word::ITS_SETTINGS),
                (Key::TYPE, Word::SEARCH_PLUGINS),
                (Key::ESC, Word::CLOSE),
            ])
        );
        assert_eq!(pressed(&lone, "down"), None);
        assert_eq!(pressed(&lone, "/"), Some(PanelCommand::OpenFilter));
        let several = PanelMoment {
            moves: true,
            ..lone
        };
        assert_eq!(pressed(&several, "down"), Some(PanelCommand::NextDevice));
        assert!(offered(&several).contains(&(Key::UP_DOWN, Word::DEVICES.text().to_owned())));
    }

    #[test]
    fn an_open_wheel_offers_no_filter_and_no_search() {
        let wheel = PanelMoment {
            scene: Scene::Wheel,
            takes_filter: false,
            enter: Some(Word::CHOOSE.into()),
            enters: true,
            moves: true,
            ..body()
        };
        assert_eq!(
            offered(&wheel),
            named(&[
                (Key::ENTER, Word::CHOOSE),
                (Key::UP_DOWN, Word::MOVE),
                (Key::ESC, Word::CLOSE),
            ])
        );
        assert_eq!(pressed(&wheel, "/"), None);
    }

    #[test]
    fn only_a_number_changes_sideways_while_it_is_edited() {
        let text = PanelMoment {
            scene: Scene::Edit,
            takes_filter: false,
            ..body()
        };
        assert_eq!(
            offered(&text),
            named(&[
                (Key::ENTER, words::CONFIRM),
                (Key::TYPE, Word::EDIT),
                (Key::ESC, Word::CANCEL),
            ])
        );
        for key in ["left", "home", "/", "space", "a"] {
            assert_eq!(pressed(&text, key), None, "{key}");
        }
        let number = PanelMoment {
            number: true,
            ..text
        };
        assert_eq!(pressed(&number, "left"), Some(PanelCommand::Lower));
        assert_eq!(pressed(&number, "end"), Some(PanelCommand::Highest));
        assert!(offered(&number).contains(&(Key::LEFT_RIGHT, Word::CHANGE.text().to_owned())));
    }

    #[test]
    fn the_rail_closes_the_panel_and_a_card_leaves_quietly() {
        let rail = PanelMoment {
            scene: Scene::Rail,
            ..body()
        };
        assert_eq!(
            offered(&rail),
            named(&[
                (Key::ENTER, Word::OPEN),
                (Key::UP_DOWN, Word::MOVE),
                (Key::TYPE, Word::SEARCH_PLUGINS),
                (Key::symbol('/'), Word::FILTER),
                (Key::ESC, Word::CLOSE),
            ])
        );
        assert_eq!(pressed(&rail, "escape"), Some(PanelCommand::Close));
        let card = PanelMoment {
            scene: Scene::Card,
            leaving: Leaving::Back,
            ..body()
        };
        assert_eq!(offered(&card), named(&[(Key::symbol('/'), Word::FILTER)]));
        assert_eq!(pressed(&card, "escape"), Some(PanelCommand::Leave));
        assert_eq!(pressed(&card, "enter"), None);
    }
}
