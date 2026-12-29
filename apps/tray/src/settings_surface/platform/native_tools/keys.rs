use std::sync::LazyLock;

use qol_gpui::key::Key;
use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::settings_panel::commit::words;
use qol_gpui::{HintLabel, Word};

use super::model::ToolKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Move,
    Open,
    Add,
    Remove,
    Run,
    Save,
    Activate,
    NextText,
    MoveField,
    FinishHold,
    StepHold,
    CancelHold,
    CancelCapture,
    Back,
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Own,
    Managed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Field {
    Toggle,
    Choose { options: usize },
    Text { last: bool },
    Record,
    Hold,
    HoldEditing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moment {
    Waiting,
    Recording,
    List {
        tool: ToolKind,
        rows: usize,
        item: Option<Item>,
    },
    Editor(Field),
}

pub(super) static KEYS: LazyLock<Keymap<Command, Moment>> = LazyLock::new(|| Keymap::fixed(TABLE));

impl qol_gpui::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Move => matches!(now, Moment::List { rows, .. } if *rows > 1),
            Self::Remove | Self::Run => matches!(now, Moment::List { item: Some(_), .. }),
            Self::Activate => *now != Moment::Editor(Field::Choose { options: 0 }),
            Self::NextText => *now == Moment::Editor(Field::Text { last: false }),
            Self::Open
            | Self::Add
            | Self::Save
            | Self::MoveField
            | Self::FinishHold
            | Self::StepHold
            | Self::CancelHold
            | Self::CancelCapture
            | Self::Back
            | Self::Leave => true,
        }
    }
}

fn waiting(now: &Moment) -> bool {
    *now == Moment::Waiting
}

fn recording(now: &Moment) -> bool {
    *now == Moment::Recording
}

fn listing(now: &Moment) -> bool {
    matches!(now, Moment::List { .. })
}

fn listing_shortcuts(now: &Moment) -> bool {
    matches!(
        now,
        Moment::List {
            tool: ToolKind::Shortcuts,
            ..
        }
    )
}

fn editing(now: &Moment) -> bool {
    matches!(now, Moment::Editor(_))
}

fn typing(now: &Moment) -> bool {
    matches!(now, Moment::Editor(Field::Text { .. }))
}

fn holding(now: &Moment) -> bool {
    *now == Moment::Editor(Field::HoldEditing)
}

fn writing(now: &Moment) -> bool {
    typing(now) || holding(now)
}

fn resting(now: &Moment) -> bool {
    editing(now) && !writing(now)
}

fn activating(now: &Moment) -> bool {
    activate_word(now).is_some()
}

fn leaving(now: &Moment) -> bool {
    listing(now) || editing(now) && !holding(now)
}

fn open_word(now: &Moment) -> Option<HintLabel> {
    match now {
        Moment::List { item: None, .. } => Some(Word::ADD.into()),
        Moment::List { item: Some(_), .. } => Some(Word::OPEN.into()),
        Moment::Waiting | Moment::Recording | Moment::Editor(_) => None,
    }
}

fn remove_word(now: &Moment) -> Option<HintLabel> {
    let own = matches!(
        now,
        Moment::List {
            item: Some(Item::Own),
            ..
        }
    );
    own.then(|| Word::REMOVE.into())
}

fn activate_word(now: &Moment) -> Option<HintLabel> {
    let Moment::Editor(field) = now else {
        return None;
    };
    match field {
        Field::Toggle => Some(Word::FLIP.into()),
        Field::Choose { .. } => Some(Word::CHOOSE.into()),
        Field::Record => Some(Word::RECORD.into()),
        Field::Hold => Some(Word::EDIT.into()),
        Field::Text { .. } | Field::HoldEditing => None,
    }
}

const TABLE: &[Binding<Command, Moment>] = &[
    Binding {
        id: "move",
        action: Some(Command::Move),
        keys: list_keys::ALL,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: listing,
    },
    Binding {
        id: "open",
        action: Some(Command::Open),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(open_word, 1)),
        when: listing,
    },
    Binding {
        id: "add",
        action: Some(Command::Add),
        keys: &["A"],
        shown: None,
        hint: Some(Hint::new(Word::ADD, 1)),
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
        id: "run",
        action: Some(Command::Run),
        keys: &["R"],
        shown: None,
        hint: Some(Hint::new(Word::RUN, 1)),
        when: listing_shortcuts,
    },
    Binding {
        id: "commit_editor",
        action: Some(Command::Save),
        keys: &["Secondary+Enter"],
        shown: None,
        hint: None,
        when: editing,
    },
    Binding {
        id: "activate",
        action: Some(Command::Activate),
        keys: &["Enter", "Space"],
        shown: None,
        hint: Some(Hint::asks(activate_word, 1)),
        when: activating,
    },
    Binding {
        id: "next_text",
        action: Some(Command::NextText),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::NEXT, 1)),
        when: typing,
    },
    Binding {
        id: "finish_hold",
        action: Some(Command::FinishHold),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(words::TYPED_DONE, 1)),
        when: holding,
    },
    Binding {
        id: "move_field",
        action: Some(Command::MoveField),
        keys: list_keys::ALL,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: resting,
    },
    Binding {
        id: "move_beside_text",
        action: Some(Command::MoveField),
        keys: list_keys::BESIDE_TEXT,
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: writing,
    },
    Binding {
        id: "tab_field",
        action: Some(Command::MoveField),
        keys: &["Tab", "Shift+Tab"],
        shown: None,
        hint: None,
        when: editing,
    },
    Binding {
        id: "type_text",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::EDIT, 1)),
        when: typing,
    },
    Binding {
        id: "step_hold",
        action: Some(Command::StepHold),
        keys: &["Left", "Right", "Shift+Left", "Shift+Right"],
        shown: Some(Key::LEFT_RIGHT),
        hint: Some(Hint::new(Word::CHANGE, 1)),
        when: holding,
    },
    Binding {
        id: "type_hold",
        action: None,
        keys: &[],
        shown: Some(Key::TYPE),
        hint: Some(Hint::new(Word::TIME, 1)),
        when: holding,
    },
    Binding {
        id: "cancel_hold",
        action: Some(Command::CancelHold),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: holding,
    },
    Binding {
        id: "cancel_capture",
        action: Some(Command::CancelCapture),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::CANCEL)),
        when: recording,
    },
    Binding {
        id: "back",
        action: Some(Command::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: leaving,
    },
    Binding {
        id: "leave",
        action: Some(Command::Leave),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::pinned(Word::BACK)),
        when: waiting,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{Command, Field, Item, Moment, ToolKind, KEYS};

    fn list(tool: ToolKind, items: usize, item: Option<Item>) -> Moment {
        Moment::List {
            tool,
            rows: items + 1,
            item,
        }
    }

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
    fn the_add_row_neither_removes_nor_runs() {
        for tool in [ToolKind::Shortcuts, ToolKind::Hotkeys] {
            let now = list(tool, 2, None);
            assert_eq!(words(&now), ["move", "add", "add", "back"], "{tool:?}");
            for key in ["backspace", "delete", "r"] {
                assert_eq!(press(key, &now), None, "{tool:?} {key}");
            }
            for (key, command) in [
                ("down", Command::Move),
                ("pagedown", Command::Move),
                ("home", Command::Move),
                ("up", Command::Move),
                ("enter", Command::Open),
                ("a", Command::Add),
                ("escape", Command::Back),
            ] {
                assert_eq!(press(key, &now), Some(command), "{tool:?} {key}");
            }
        }
    }

    #[test]
    fn a_shortcut_offers_to_remove_and_run_it() {
        let now = list(ToolKind::Shortcuts, 2, Some(Item::Own));
        assert_eq!(
            words(&now),
            ["move", "open", "add", "remove", "run", "back"]
        );
        assert_eq!(press("backspace", &now), Some(Command::Remove));
        assert_eq!(press("delete", &now), Some(Command::Remove));
        assert_eq!(press("r", &now), Some(Command::Run));
    }

    #[test]
    fn a_hotkey_offers_to_remove_it_and_never_runs() {
        let now = list(ToolKind::Hotkeys, 2, Some(Item::Own));
        assert_eq!(words(&now), ["move", "open", "add", "remove", "back"]);
        assert_eq!(press("backspace", &now), Some(Command::Remove));
        assert_eq!(press("r", &now), None);
    }

    #[test]
    fn a_managed_shortcut_hides_remove_and_the_key_still_says_why() {
        let now = list(ToolKind::Shortcuts, 2, Some(Item::Managed));
        assert_eq!(words(&now), ["move", "open", "add", "run", "back"]);
        assert_eq!(press("backspace", &now), Some(Command::Remove));
    }

    #[test]
    fn an_empty_list_has_nowhere_to_move() {
        for tool in [ToolKind::Shortcuts, ToolKind::Hotkeys] {
            let now = list(tool, 0, None);
            assert_eq!(words(&now), ["add", "add", "back"], "{tool:?}");
            assert_eq!(press("up", &now), None, "{tool:?}");
            assert_eq!(press("down", &now), None, "{tool:?}");
        }
    }

    #[test]
    fn only_escape_works_while_waiting() {
        let now = Moment::Waiting;
        assert_eq!(words(&now), ["back"]);
        assert_eq!(press("escape", &now), Some(Command::Leave));
        for key in ["up", "down", "enter", "a", "backspace", "r", "ctrl-enter"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
    }

    #[test]
    fn a_recording_only_offers_to_cancel() {
        let now = Moment::Recording;
        assert_eq!(words(&now), ["cancel"]);
        assert_eq!(press("escape", &now), Some(Command::CancelCapture));
        for key in ["enter", "tab", "down", "a", "ctrl-enter"] {
            assert_eq!(press(key, &now), None, "{key}");
        }
    }

    #[test]
    fn each_field_names_what_enter_does() {
        let cases = [
            (Field::Toggle, "flip"),
            (Field::Choose { options: 2 }, "choose"),
            (Field::Record, "record"),
            (Field::Hold, "edit"),
        ];
        for (field, word) in cases {
            let now = Moment::Editor(field);
            assert_eq!(words(&now), [word, "move", "back"], "{field:?}");
            for key in ["enter", "space"] {
                assert_eq!(press(key, &now), Some(Command::Activate), "{field:?} {key}");
            }
        }
    }

    #[test]
    fn a_choice_without_options_does_not_open() {
        let now = Moment::Editor(Field::Choose { options: 0 });
        assert_eq!(words(&now), ["move", "back"]);
        assert_eq!(press("enter", &now), None);
        assert_eq!(press("space", &now), None);
    }

    #[test]
    fn enter_goes_on_from_every_text_field_but_the_last() {
        let first = Moment::Editor(Field::Text { last: false });
        assert_eq!(words(&first), ["next", "move", "edit", "back"]);
        assert_eq!(press("enter", &first), Some(Command::NextText));
        assert_eq!(press("space", &first), None);
        let last = Moment::Editor(Field::Text { last: true });
        assert_eq!(words(&last), ["move", "edit", "back"]);
        assert_eq!(press("enter", &last), None);
    }

    #[test]
    fn an_open_hold_time_owns_the_side_arrows_and_escape() {
        let now = Moment::Editor(Field::HoldEditing);
        assert_eq!(words(&now), ["done", "move", "change", "a time", "cancel"]);
        assert_eq!(press("enter", &now), Some(Command::FinishHold));
        for key in ["left", "right", "shift-left", "shift-right"] {
            assert_eq!(press(key, &now), Some(Command::StepHold), "{key}");
        }
        assert_eq!(press("escape", &now), Some(Command::CancelHold));
        assert_eq!(press("space", &now), None);
        let shut = Moment::Editor(Field::Hold);
        assert_eq!(press("left", &shut), None);
        assert_eq!(press("escape", &shut), Some(Command::Back));
    }

    #[test]
    fn every_field_moves_and_saves() {
        for field in [
            Field::Toggle,
            Field::Choose { options: 0 },
            Field::Text { last: true },
            Field::HoldEditing,
        ] {
            let now = Moment::Editor(field);
            for key in ["up", "down", "tab", "shift-tab"] {
                assert_eq!(
                    press(key, &now),
                    Some(Command::MoveField),
                    "{field:?} {key}"
                );
            }
            assert_eq!(
                press("secondary-enter", &now),
                Some(Command::Save),
                "{field:?}"
            );
        }
    }
}
