use std::time::{Duration, Instant};

use gpui::{Keystroke, Modifiers};
use qol_gpui::list_keys::ListStep;

use crate::listing::SortBy;

const REPEAT_PAIR: Duration = Duration::from_millis(30);
const REPEAT_LOST_UP: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default)]
pub struct Repeat {
    last_down: Option<Instant>,
    last_up: Option<Instant>,
    released: bool,
}

impl Repeat {
    pub fn down(&mut self, held: bool, now: Instant) -> bool {
        let unreleased_again = !self.released
            && self
                .last_down
                .is_some_and(|at| now.saturating_duration_since(at) < REPEAT_LOST_UP);
        let right_after_up = self
            .last_up
            .is_some_and(|at| now.saturating_duration_since(at) < REPEAT_PAIR);
        self.last_down = Some(now);
        self.released = false;
        held || unreleased_again || right_after_up
    }

    pub fn up(&mut self, now: Instant) {
        self.last_up = Some(now);
        self.released = true;
    }
}

#[derive(Debug, Clone, Default)]
pub struct KeyPresses {
    key: Option<String>,
    repeat: Repeat,
}

impl KeyPresses {
    pub fn down(&mut self, key: &str, held: bool, now: Instant) -> bool {
        if self.key.as_deref() != Some(key) {
            self.key = Some(key.to_string());
            self.repeat = Repeat::default();
        }
        self.repeat.down(held, now)
    }

    pub fn up(&mut self, key: &str, now: Instant) {
        if self.key.as_deref() == Some(key) {
            self.repeat.up(now);
        }
    }
}

pub fn shows_cursor(action: Action) -> bool {
    matches!(
        action,
        Action::Cursor(_) | Action::Range(_) | Action::Jump(_) | Action::Pick | Action::PickAll
    )
}

pub fn once_per_press(action: Action) -> bool {
    matches!(
        action,
        Action::Open
            | Action::Paste
            | Action::Trash
            | Action::Rename
            | Action::NewFolder
            | Action::NewFile
            | Action::Duplicate
            | Action::Erase
            | Action::OpenWith
            | Action::OpenTerminal
            | Action::Undo
            | Action::Redo
            | Action::ToggleHidden
            | Action::TogglePin
            | Action::Settings
            | Action::Moves
            | Action::Props
            | Action::ContextMenu
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    List(ListStep),
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resize {
    Bigger,
    Smaller,
    To(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Cursor(Step),
    Range(Step),
    Open,
    Up,
    Back,
    Forward,
    Jump(char),
    Pick,
    PickAll,
    Unpick,
    ToggleHidden,
    Filter,
    Sort(SortBy),
    EditPath,
    PathField,
    TogglePin,
    Settings,
    Copy,
    Cut,
    Paste,
    Trash,
    Rename,
    NewFolder,
    NewFile,
    Duplicate,
    Erase,
    OpenWith,
    OpenTerminal,
    CopyPath,
    Undo,
    Redo,
    Moves,
    ContextMenu,
    Props,
    Resize(Resize),
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Cursor,
    Range,
    AddPick,
    Open,
}

pub fn action(keystroke: &Keystroke, path_open: bool) -> Action {
    let modifiers = &keystroke.modifiers;
    let secondary = modifiers.secondary();
    let chord = (secondary, modifiers.alt, modifiers.shift);
    if path_open {
        return match (keystroke.key.as_str(), chord) {
            ("h", (true, false, false)) => Action::ToggleHidden,
            _ => Action::PathField,
        };
    }
    if let Some(by) = sort_by(keystroke.key.as_str(), chord) {
        return Action::Sort(by);
    }
    if let Some(resize) = resize(keystroke.key.as_str(), chord) {
        return Action::Resize(resize);
    }
    if let Some(step) = ListStep::of(keystroke).map(Step::List) {
        match chord {
            (false, false, false) => return Action::Cursor(step),
            (false, false, true) => return Action::Range(step),
            _ => {}
        }
    }
    match (keystroke.key.as_str(), chord) {
        ("left", (false, false, false)) => Action::Cursor(Step::Left),
        ("right", (false, false, false)) => Action::Cursor(Step::Right),
        ("left", (false, false, true)) => Action::Range(Step::Left),
        ("right", (false, false, true)) => Action::Range(Step::Right),
        ("enter", (false, false, false)) => Action::Open,
        ("enter", (false, false, true)) => Action::OpenWith,
        ("enter", (false, true, false)) => Action::Props,
        ("backspace", (false, false, false)) | ("up", (false, true, false)) => Action::Up,
        ("left", (false, true, false)) => Action::Back,
        ("right", (false, true, false)) => Action::Forward,
        ("space", (false, false, false)) => Action::Pick,
        ("escape", (false, false, false)) => Action::Unpick,
        ("a", (true, false, false)) => Action::PickAll,
        ("h", (true, false, false)) => Action::ToggleHidden,
        ("f", (true, false, false)) => Action::Filter,
        ("g", (true, false, false)) => Action::EditPath,
        ("d", (true, false, false)) => Action::TogglePin,
        (",", (true, false, false)) => Action::Settings,
        ("c", (true, false, false)) => Action::Copy,
        ("x", (true, false, false)) => Action::Cut,
        ("v", (true, false, false)) => Action::Paste,
        ("delete", (false, false, false)) => Action::Trash,
        ("f2", (false, false, false)) => Action::Rename,
        ("n", (true, false, true)) => Action::NewFolder,
        ("n", (true, true, false)) => Action::NewFile,
        ("d", (true, false, true)) => Action::Duplicate,
        ("delete", (false, false, true)) => Action::Erase,
        ("t", (true, false, true)) => Action::OpenTerminal,
        ("c", (true, false, true)) => Action::CopyPath,
        ("z", (true, false, false)) => Action::Undo,
        ("z", (true, false, true)) | ("y", (true, false, false)) => Action::Redo,
        ("j", (true, false, false)) => Action::Moves,
        ("menu", (false, false, false)) | ("f10", (false, false, true)) => Action::ContextMenu,
        _ => typed(keystroke).map_or(Action::Nothing, Action::Jump),
    }
}

fn sort_by(key: &str, chord: (bool, bool, bool)) -> Option<SortBy> {
    match (key, chord) {
        ("1", (true, true, false)) => Some(SortBy::Name),
        ("2", (true, true, false)) => Some(SortBy::Size),
        ("3", (true, true, false)) => Some(SortBy::Modified),
        ("4", (true, true, false)) => Some(SortBy::Kind),
        _ => None,
    }
}

fn resize(key: &str, chord: (bool, bool, bool)) -> Option<Resize> {
    match (key, chord) {
        ("=" | "+", (true, false, _)) => Some(Resize::Bigger),
        ("-", (true, false, false)) => Some(Resize::Smaller),
        (digit, (true, false, false)) => match digit.parse::<usize>() {
            Ok(stop @ 1..=5) => Some(Resize::To(stop - 1)),
            _ => None,
        },
        _ => None,
    }
}

pub fn leaves(action: Action) -> bool {
    matches!(action, Action::Up | Action::Back | Action::Forward)
}

pub fn waits(action: Action, arriving: bool, stalled: bool, queued: bool) -> bool {
    if matches!(action, Action::Undo | Action::Redo) {
        return false;
    }
    if stalled && leaves(action) {
        return false;
    }
    if queued {
        return action != Action::Nothing;
    }
    arriving
        && matches!(
            action,
            Action::Cursor(_)
                | Action::Range(_)
                | Action::Open
                | Action::Jump(_)
                | Action::Pick
                | Action::PickAll
                | Action::Copy
                | Action::Cut
                | Action::Paste
                | Action::Trash
                | Action::Rename
                | Action::NewFolder
                | Action::ContextMenu
                | Action::NewFile
                | Action::Duplicate
                | Action::Erase
                | Action::OpenWith
                | Action::CopyPath
                | Action::Props
        )
}

pub fn click(modifiers: &Modifiers, clicks: usize) -> Click {
    if modifiers.secondary() {
        return Click::AddPick;
    }
    if clicks >= 2 {
        return Click::Open;
    }
    if modifiers.shift {
        return Click::Range;
    }
    Click::Cursor
}

fn typed(keystroke: &Keystroke) -> Option<char> {
    let modifiers = &keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    let mut chars = keystroke.key_char.as_deref()?.chars();
    let typed = chars.next()?;
    if chars.next().is_some() || typed.is_control() || typed.is_whitespace() {
        return None;
    }
    Some(typed)
}

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers};
    use qol_gpui::list_keys::ListStep;

    use std::time::{Duration, Instant};

    use super::{
        action, click, leaves, once_per_press, waits, Action, Click, KeyPresses, Repeat, Resize,
        Step,
    };
    use crate::listing::SortBy;

    fn key(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.to_string(),
            key_char: key_char.map(str::to_string),
        }
    }

    fn plain(name: &str) -> Keystroke {
        key(name, Modifiers::none(), None)
    }

    fn shift() -> Modifiers {
        Modifiers {
            shift: true,
            ..Modifiers::none()
        }
    }

    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Modifiers::none()
        }
    }

    fn control() -> Modifiers {
        Modifiers {
            control: true,
            ..Modifiers::none()
        }
    }

    #[test]
    fn every_browse_binding_maps_to_its_action() {
        let cases = [
            (plain("up"), Action::Cursor(Step::List(ListStep::Up))),
            (plain("down"), Action::Cursor(Step::List(ListStep::Down))),
            (
                key("up", shift(), None),
                Action::Range(Step::List(ListStep::Up)),
            ),
            (
                key("down", shift(), None),
                Action::Range(Step::List(ListStep::Down)),
            ),
            (
                plain("pageup"),
                Action::Cursor(Step::List(ListStep::PageUp)),
            ),
            (
                plain("pagedown"),
                Action::Cursor(Step::List(ListStep::PageDown)),
            ),
            (plain("home"), Action::Cursor(Step::List(ListStep::First))),
            (plain("end"), Action::Cursor(Step::List(ListStep::Last))),
            (
                key("pageup", shift(), None),
                Action::Range(Step::List(ListStep::PageUp)),
            ),
            (
                key("pagedown", shift(), None),
                Action::Range(Step::List(ListStep::PageDown)),
            ),
            (
                key("home", shift(), None),
                Action::Range(Step::List(ListStep::First)),
            ),
            (
                key("end", shift(), None),
                Action::Range(Step::List(ListStep::Last)),
            ),
            (plain("left"), Action::Cursor(Step::Left)),
            (plain("right"), Action::Cursor(Step::Right)),
            (key("left", shift(), None), Action::Range(Step::Left)),
            (key("right", shift(), None), Action::Range(Step::Right)),
            (plain("enter"), Action::Open),
            (plain("backspace"), Action::Up),
            (key("up", alt(), None), Action::Up),
            (key("left", alt(), None), Action::Back),
            (key("right", alt(), None), Action::Forward),
            (key("space", Modifiers::none(), Some(" ")), Action::Pick),
            (plain("escape"), Action::Unpick),
            (
                key("a", Modifiers::secondary_key(), Some("a")),
                Action::PickAll,
            ),
            (
                key("h", Modifiers::secondary_key(), Some("h")),
                Action::ToggleHidden,
            ),
            (
                key("g", Modifiers::secondary_key(), Some("g")),
                Action::EditPath,
            ),
            (
                key("d", Modifiers::secondary_key(), Some("d")),
                Action::TogglePin,
            ),
            (
                key(",", Modifiers::secondary_key(), Some(",")),
                Action::Settings,
            ),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
    }

    #[test]
    fn every_file_operation_binding_maps_to_its_action() {
        let secondary_shift = Modifiers {
            shift: true,
            ..Modifiers::secondary_key()
        };
        let secondary_alt = Modifiers {
            alt: true,
            ..Modifiers::secondary_key()
        };
        let cases = [
            (
                key("c", Modifiers::secondary_key(), Some("c")),
                Action::Copy,
            ),
            (key("x", Modifiers::secondary_key(), Some("x")), Action::Cut),
            (
                key("v", Modifiers::secondary_key(), Some("v")),
                Action::Paste,
            ),
            (plain("delete"), Action::Trash),
            (plain("f2"), Action::Rename),
            (key("n", secondary_shift, Some("N")), Action::NewFolder),
            (key("n", secondary_alt, Some("n")), Action::NewFile),
            (key("d", secondary_shift, Some("D")), Action::Duplicate),
            (key("delete", shift(), None), Action::Erase),
            (key("t", secondary_shift, Some("T")), Action::OpenTerminal),
            (key("c", secondary_shift, Some("C")), Action::CopyPath),
            (key("enter", shift(), None), Action::OpenWith),
            (
                key("z", Modifiers::secondary_key(), Some("z")),
                Action::Undo,
            ),
            (key("z", secondary_shift, Some("Z")), Action::Redo),
            (
                key("y", Modifiers::secondary_key(), Some("y")),
                Action::Redo,
            ),
            (
                key("j", Modifiers::secondary_key(), Some("j")),
                Action::Moves,
            ),
            (plain("menu"), Action::ContextMenu),
            (key("f10", shift(), None), Action::ContextMenu),
            (key("enter", alt(), None), Action::Props),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
    }

    #[test]
    fn file_operation_keys_with_the_wrong_modifiers_do_nothing_or_jump() {
        let secondary_shift = || Modifiers {
            shift: true,
            ..Modifiers::secondary_key()
        };
        let secondary_alt = || Modifiers {
            alt: true,
            ..Modifiers::secondary_key()
        };
        let cases = [
            (key("c", Modifiers::none(), Some("c")), Action::Jump('c')),
            (
                key("n", Modifiers::secondary_key(), Some("n")),
                Action::Nothing,
            ),
            (key("f2", shift(), None), Action::Nothing),
            (plain("f10"), Action::Nothing),
            (key("menu", shift(), None), Action::Nothing),
            (key("z", alt(), Some("z")), Action::Nothing),
            (key("y", Modifiers::none(), Some("y")), Action::Jump('y')),
            (key("y", alt(), Some("y")), Action::Nothing),
            (key("y", secondary_shift(), Some("Y")), Action::Nothing),
            (key("z", secondary_alt(), Some("z")), Action::Nothing),
            (key("z", shift(), Some("Z")), Action::Jump('Z')),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
        for keystroke in [
            key("c", Modifiers::secondary_key(), Some("c")),
            key("y", Modifiers::secondary_key(), Some("y")),
            key("z", secondary_shift(), Some("Z")),
            plain("delete"),
            plain("f2"),
        ] {
            assert_eq!(action(&keystroke, true), Action::PathField, "{keystroke:?}");
        }
    }

    #[test]
    fn sort_chords_pick_a_column_and_filter_opens_on_ctrl_f() {
        let chord = || Modifiers {
            alt: true,
            ..Modifiers::secondary_key()
        };
        let cases = [
            (key("1", chord(), Some("1")), Action::Sort(SortBy::Name)),
            (key("2", chord(), Some("2")), Action::Sort(SortBy::Size)),
            (key("3", chord(), Some("3")), Action::Sort(SortBy::Modified)),
            (key("4", chord(), Some("4")), Action::Sort(SortBy::Kind)),
            (key("5", chord(), Some("5")), Action::Nothing),
            (key("0", chord(), Some("0")), Action::Nothing),
            (
                key("2", Modifiers::secondary_key(), Some("2")),
                Action::Resize(Resize::To(1)),
            ),
            (key("2", alt(), Some("2")), Action::Nothing),
            (key("2", Modifiers::none(), Some("2")), Action::Jump('2')),
            (
                key("f", Modifiers::secondary_key(), Some("f")),
                Action::Filter,
            ),
            (key("f", Modifiers::none(), Some("f")), Action::Jump('f')),
            (key("f", alt(), Some("f")), Action::Nothing),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
        assert_eq!(
            action(&key("2", chord(), Some("2")), true),
            Action::PathField
        );
    }

    #[test]
    fn printable_characters_type_to_jump() {
        let cases = [
            (key("a", Modifiers::none(), Some("a")), Action::Jump('a')),
            (key("a", shift(), Some("A")), Action::Jump('A')),
            (key("2", Modifiers::none(), Some("2")), Action::Jump('2')),
            (key(".", Modifiers::none(), Some(".")), Action::Jump('.')),
            (key("e", Modifiers::none(), Some("é")), Action::Jump('é')),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
    }

    #[test]
    fn chords_and_unbound_keys_do_nothing() {
        let cases = [
            key("q", control(), Some("q")),
            key("x", alt(), Some("x")),
            key("tab", Modifiers::none(), Some("\t")),
            key("f1", Modifiers::none(), None),
            key("escape", shift(), None),
        ];
        for keystroke in cases {
            assert_eq!(action(&keystroke, false), Action::Nothing, "{keystroke:?}");
        }
    }

    #[test]
    fn size_keys_step_or_pick_a_stop_and_plain_digits_still_jump() {
        let secondary = Modifiers::secondary_key;
        let secondary_shift = || Modifiers {
            shift: true,
            ..Modifiers::secondary_key()
        };
        let cases = [
            (
                key("=", secondary(), Some("=")),
                Action::Resize(Resize::Bigger),
            ),
            (
                key("=", secondary_shift(), Some("+")),
                Action::Resize(Resize::Bigger),
            ),
            (
                key("+", secondary_shift(), Some("+")),
                Action::Resize(Resize::Bigger),
            ),
            (
                key("+", secondary(), Some("+")),
                Action::Resize(Resize::Bigger),
            ),
            (
                key("-", secondary(), Some("-")),
                Action::Resize(Resize::Smaller),
            ),
            (
                key("1", secondary(), Some("1")),
                Action::Resize(Resize::To(0)),
            ),
            (
                key("3", secondary(), Some("3")),
                Action::Resize(Resize::To(2)),
            ),
            (
                key("5", secondary(), Some("5")),
                Action::Resize(Resize::To(4)),
            ),
            (key("0", secondary(), Some("0")), Action::Nothing),
            (key("6", secondary(), Some("6")), Action::Nothing),
            (key("-", secondary_shift(), Some("_")), Action::Nothing),
            (key("3", Modifiers::none(), Some("3")), Action::Jump('3')),
            (key("=", Modifiers::none(), Some("=")), Action::Jump('=')),
            (key("-", Modifiers::none(), Some("-")), Action::Jump('-')),
        ];
        for (keystroke, expected) in cases {
            assert_eq!(action(&keystroke, false), expected, "{keystroke:?}");
        }
        assert_eq!(
            action(&key("=", secondary(), Some("=")), true),
            Action::PathField
        );
    }

    #[test]
    fn every_key_but_ctrl_h_goes_to_the_path_field_while_it_is_open() {
        for keystroke in [
            plain("up"),
            plain("escape"),
            plain("enter"),
            key("a", Modifiers::none(), Some("a")),
            key("h", Modifiers::none(), Some("h")),
            key("g", Modifiers::secondary_key(), Some("g")),
            key("d", Modifiers::secondary_key(), Some("d")),
            key(",", Modifiers::secondary_key(), Some(",")),
        ] {
            assert_eq!(action(&keystroke, true), Action::PathField, "{keystroke:?}");
        }
        assert_eq!(
            action(&key("h", Modifiers::secondary_key(), Some("h")), true),
            Action::ToggleHidden
        );
    }

    #[test]
    fn keys_on_rows_wait_for_an_arriving_folder_and_everything_waits_behind_them() {
        let on_rows = [
            Action::Cursor(Step::List(ListStep::Down)),
            Action::Range(Step::List(ListStep::Last)),
            Action::Open,
            Action::Jump('f'),
            Action::Pick,
            Action::PickAll,
            Action::Copy,
            Action::Cut,
            Action::Paste,
            Action::Trash,
            Action::Rename,
            Action::NewFolder,
            Action::ContextMenu,
            Action::NewFile,
            Action::Duplicate,
            Action::Erase,
            Action::Props,
        ];
        let leaving = [
            Action::Up,
            Action::Back,
            Action::Forward,
            Action::EditPath,
            Action::Unpick,
            Action::ToggleHidden,
            Action::PathField,
            Action::TogglePin,
            Action::Settings,
            Action::Moves,
        ];
        for action in on_rows {
            assert!(waits(action, true, false, false), "{action:?}");
            assert!(!waits(action, false, false, false), "{action:?}");
        }
        for action in leaving {
            assert!(!waits(action, true, false, false), "{action:?}");
            assert!(waits(action, true, false, true), "{action:?}");
            assert!(waits(action, false, false, true), "{action:?}");
        }
        assert!(!waits(Action::Nothing, true, false, true));
    }

    #[test]
    fn undo_and_redo_never_wait_for_a_folder_or_behind_queued_keys() {
        for (arriving, stalled, queued) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (false, false, true),
            (true, false, true),
            (true, true, true),
        ] {
            for action in [Action::Undo, Action::Redo] {
                assert!(
                    !waits(action, arriving, stalled, queued),
                    "{action:?} {arriving} {stalled} {queued}"
                );
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Event {
        Down(u64),
        Held(u64),
        Up(u64),
    }

    fn repeats(events: &[Event]) -> Vec<bool> {
        let origin = Instant::now();
        let at = |ms: u64| origin + Duration::from_millis(ms);
        let mut filter = Repeat::default();
        let mut seen = Vec::new();
        for event in events {
            match *event {
                Event::Down(ms) => seen.push(filter.down(false, at(ms))),
                Event::Held(ms) => seen.push(filter.down(true, at(ms))),
                Event::Up(ms) => filter.up(at(ms)),
            }
        }
        seen
    }

    #[test]
    fn a_held_key_is_one_press_whatever_the_way_the_system_repeats_it() {
        use Event::{Down, Held, Up};
        let cases: [(&str, &[Event], &[bool]); 9] = [
            ("fresh press", &[Down(0)], &[false]),
            ("tap then release", &[Down(0), Up(80)], &[false]),
            (
                "repeats without key ups",
                &[Down(0), Down(30), Down(60), Down(90)],
                &[false, true, true, true],
            ),
            (
                "repeats as up and down pairs",
                &[Down(0), Up(500), Down(502), Up(530), Down(532), Up(560)],
                &[false, true, true],
            ),
            (
                "a fast but real double tap",
                &[Down(0), Up(50), Down(100), Up(150)],
                &[false, false],
            ),
            (
                "a press long after the last one",
                &[Down(0), Up(80), Down(5000)],
                &[false, false],
            ),
            (
                "a lost key up recovers after a second",
                &[Down(0), Down(1000), Down(1030)],
                &[false, false, true],
            ),
            (
                "just under a second without a key up is still a repeat",
                &[Down(0), Down(999)],
                &[false, true],
            ),
            (
                "a reported held press is a repeat",
                &[Down(0), Up(80), Down(1000), Held(1500)],
                &[false, false, true],
            ),
        ];
        for (name, events, expected) in cases {
            assert_eq!(repeats(events), expected, "{name}");
        }
    }

    #[test]
    fn a_held_key_repeats_moves_but_not_commands_that_change_files_or_start_programs() {
        for action in [
            Action::Open,
            Action::Paste,
            Action::Trash,
            Action::NewFolder,
            Action::NewFile,
            Action::Duplicate,
            Action::Erase,
            Action::OpenWith,
            Action::OpenTerminal,
            Action::Undo,
            Action::Redo,
            Action::ToggleHidden,
            Action::TogglePin,
        ] {
            assert!(once_per_press(action), "{action:?}");
        }
        for action in [
            Action::Cursor(Step::List(ListStep::Down)),
            Action::Range(Step::List(ListStep::Up)),
            Action::Up,
            Action::Back,
            Action::Forward,
            Action::Jump('a'),
            Action::Resize(Resize::Bigger),
            Action::Nothing,
        ] {
            assert!(!once_per_press(action), "{action:?}");
        }
    }

    #[test]
    fn another_key_is_a_new_press_and_its_key_up_does_not_release_the_held_one() {
        let origin = Instant::now();
        let at = |ms: u64| origin + Duration::from_millis(ms);
        let mut presses = KeyPresses::default();
        assert!(!presses.down("delete", false, at(0)));
        assert!(presses.down("delete", false, at(30)));
        assert!(!presses.down("v", false, at(60)));
        presses.up("delete", at(70));
        assert!(presses.down("v", false, at(90)));
        presses.up("v", at(500));
        assert!(presses.down("v", false, at(502)));
        presses.up("v", at(600));
        assert!(!presses.down("v", false, at(700)));
    }

    #[test]
    fn leaving_keys_skip_the_queue_of_a_stalled_folder() {
        for action in [Action::Up, Action::Back, Action::Forward] {
            assert!(leaves(action), "{action:?}");
            assert!(!waits(action, true, true, true), "{action:?}");
        }
        for action in [
            Action::Open,
            Action::Cursor(Step::List(ListStep::Down)),
            Action::Unpick,
        ] {
            assert!(!leaves(action), "{action:?}");
            assert!(waits(action, true, true, true), "{action:?}");
        }
        assert!(waits(Action::Open, true, true, false));
    }

    #[test]
    fn clicks_move_the_cursor_pick_a_range_add_a_pick_or_open() {
        assert_eq!(click(&Modifiers::none(), 1), Click::Cursor);
        assert_eq!(click(&Modifiers::none(), 2), Click::Open);
        assert_eq!(click(&Modifiers::secondary_key(), 1), Click::AddPick);
        assert_eq!(click(&Modifiers::secondary_key(), 2), Click::AddPick);
        assert_eq!(click(&shift(), 1), Click::Range);
        assert_eq!(click(&shift(), 2), Click::Open);
    }
}
