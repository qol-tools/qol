use std::sync::LazyLock;

use super::super::display_layout::DisplayLayoutState;
use super::display_layout_card::{
    DISPLAY_LAYOUT_BRIGHTNESS_ROW, DISPLAY_LAYOUT_PRIMARY_ROW, DISPLAY_LAYOUT_RESOLUTION_ROW,
    DISPLAY_LAYOUT_STAGE_ROW,
};
use super::Level;
use crate::key::Key;
use crate::keymap::{Binding, Command, Hint, Keymap};
use crate::word::Word;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DisplayCommand {
    PickUp,
    PutDown,
    ChooseResolution,
    MakePrimary,
    NudgeLeft,
    NudgeRight,
    NudgeUp,
    NudgeDown,
    PreviousDisplay,
    NextDisplay,
    DisplayLeft,
    DisplayRight,
    Dimmer,
    Brighter,
    PreviousRow,
    NextRow,
    PutBack,
    Back,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct DisplayMoment {
    row: usize,
    rows: usize,
    editing: bool,
    displays: usize,
    chosen: bool,
    dims: bool,
    modes: bool,
    primary: bool,
    undoes: bool,
}

impl DisplayMoment {
    pub(super) fn of(level: &Level, state: &DisplayLayoutState, settling: bool) -> Self {
        let selected = state.selected();
        Self {
            row: level.selected,
            rows: level
                .sections
                .first()
                .map_or(0, |section| section.rows.len()),
            editing: state.editing(),
            displays: state.displays().len(),
            chosen: selected.is_some(),
            dims: level.origin_row.is_some()
                && state.bindings().slider.is_some()
                && selected.is_some_and(|display| display.brightness.is_some()),
            modes: state.modes_writable() && !state.modes_for_selected().is_empty(),
            primary: selected.is_some() && state.primary_id() != state.selected_id(),
            undoes: settling || state.editing() || state.has_staged_edits(),
        }
    }
}

impl Command<DisplayMoment> for DisplayCommand {
    fn enabled(self, now: &DisplayMoment) -> bool {
        match self {
            Self::ChooseResolution => now.modes,
            Self::MakePrimary => now.primary,
            Self::NudgeLeft | Self::NudgeRight | Self::NudgeUp | Self::NudgeDown => now.chosen,
            Self::PreviousDisplay | Self::NextDisplay | Self::DisplayLeft | Self::DisplayRight => {
                now.displays > 1
            }
            Self::Dimmer | Self::Brighter => now.dims,
            Self::PreviousRow | Self::NextRow => now.rows > 1,
            Self::PickUp | Self::PutDown | Self::PutBack | Self::Back => true,
        }
    }
}

pub(super) static DISPLAY_KEYS: LazyLock<Keymap<DisplayCommand, DisplayMoment>> =
    LazyLock::new(|| Keymap::fixed(DISPLAY_TABLE));

fn carries(now: &DisplayMoment) -> bool {
    now.editing && now.row == DISPLAY_LAYOUT_STAGE_ROW
}

fn on_stage(now: &DisplayMoment) -> bool {
    !now.editing && now.row == DISPLAY_LAYOUT_STAGE_ROW
}

fn on_brightness(now: &DisplayMoment) -> bool {
    now.row == DISPLAY_LAYOUT_BRIGHTNESS_ROW
}

fn on_resolution(now: &DisplayMoment) -> bool {
    now.row == DISPLAY_LAYOUT_RESOLUTION_ROW
}

fn on_primary(now: &DisplayMoment) -> bool {
    now.row == DISPLAY_LAYOUT_PRIMARY_ROW
}

fn walks(now: &DisplayMoment) -> bool {
    !carries(now)
}

fn undoes(now: &DisplayMoment) -> bool {
    now.undoes
}

fn rests(now: &DisplayMoment) -> bool {
    !now.undoes
}

const DISPLAY_TABLE: &[Binding<DisplayCommand, DisplayMoment>] = &[
    Binding {
        id: "put_down",
        action: Some(DisplayCommand::PutDown),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::PUT_DOWN, 1)),
        when: carries,
    },
    Binding {
        id: "pick_up",
        action: Some(DisplayCommand::PickUp),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::PICK_UP, 1)),
        when: on_stage,
    },
    Binding {
        id: "choose_resolution",
        action: Some(DisplayCommand::ChooseResolution),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::CHOOSE, 1)),
        when: on_resolution,
    },
    Binding {
        id: "make_primary",
        action: Some(DisplayCommand::MakePrimary),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::MAKE_PRIMARY, 1)),
        when: on_primary,
    },
    Binding {
        id: "nudge_left",
        action: Some(DisplayCommand::NudgeLeft),
        keys: &["Left"],
        shown: Some(Key::ARROWS),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: carries,
    },
    Binding {
        id: "nudge_right",
        action: Some(DisplayCommand::NudgeRight),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: carries,
    },
    Binding {
        id: "nudge_up",
        action: Some(DisplayCommand::NudgeUp),
        keys: &["Up"],
        shown: None,
        hint: None,
        when: carries,
    },
    Binding {
        id: "nudge_down",
        action: Some(DisplayCommand::NudgeDown),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: carries,
    },
    Binding {
        id: "next_display",
        action: Some(DisplayCommand::NextDisplay),
        keys: &["Tab"],
        shown: None,
        hint: Some(Hint::new(Word::DISPLAY, 1)),
        when: carries,
    },
    Binding {
        id: "previous_display",
        action: Some(DisplayCommand::PreviousDisplay),
        keys: &["Shift+Tab"],
        shown: None,
        hint: None,
        when: carries,
    },
    Binding {
        id: "display_left",
        action: Some(DisplayCommand::DisplayLeft),
        keys: &["Left"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::DISPLAY, 1)),
        when: on_stage,
    },
    Binding {
        id: "display_right",
        action: Some(DisplayCommand::DisplayRight),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: on_stage,
    },
    Binding {
        id: "dimmer",
        action: Some(DisplayCommand::Dimmer),
        keys: &["Left"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::CHANGE, 1)),
        when: on_brightness,
    },
    Binding {
        id: "brighter",
        action: Some(DisplayCommand::Brighter),
        keys: &["Right"],
        shown: None,
        hint: None,
        when: on_brightness,
    },
    Binding {
        id: "previous_row",
        action: Some(DisplayCommand::PreviousRow),
        keys: &["Up"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: walks,
    },
    Binding {
        id: "next_row",
        action: Some(DisplayCommand::NextRow),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: walks,
    },
    Binding {
        id: "put_back",
        action: Some(DisplayCommand::PutBack),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: undoes,
    },
    Binding {
        id: "back",
        action: Some(DisplayCommand::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: rests,
    },
];
