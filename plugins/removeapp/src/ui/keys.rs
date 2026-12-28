use qol_gpui::keymap::{Binding, Hint};
use qol_gpui::list_keys;
use qol_gpui::{HintLabel, Word};

use super::{Mode, PrimaryAction, REMOVE_KEY};
use crate::core::PackageManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Step,
    Select,
    Back,
    QuitApp,
    TrashAnyway,
    Primary,
    ToggleDisposal,
    Continue,
    Leave,
    Quit,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Moment {
    pub(super) mode: Mode,
    pub(super) removable: bool,
    pub(super) running: bool,
    pub(super) primary: PrimaryAction,
    pub(super) manager: Option<PackageManager>,
}

impl qol_gpui::keymap::Command<Moment> for Command {
    fn enabled(self, now: &Moment) -> bool {
        match self {
            Self::Select => now.removable,
            Self::QuitApp => now.running,
            Self::Primary => now.primary != PrimaryAction::Blocked,
            Self::ToggleDisposal => now.primary == PrimaryAction::Remove,
            Self::Step
            | Self::Back
            | Self::TrashAnyway
            | Self::Continue
            | Self::Leave
            | Self::Quit => true,
        }
    }
}

fn picking(now: &Moment) -> bool {
    now.mode == Mode::Picking
}

fn confirming(now: &Moment) -> bool {
    now.mode == Mode::Confirming
}

fn waiting(now: &Moment) -> bool {
    matches!(now.mode, Mode::Working { closable: true, .. })
}

fn done(now: &Moment) -> bool {
    now.mode == Mode::Done
}

fn primary_word(now: &Moment) -> Option<HintLabel> {
    match now.primary {
        PrimaryAction::Blocked => None,
        PrimaryAction::Remove => Some(Word::CONFIRM.into()),
        PrimaryAction::Package => Some(match now.manager {
            None | Some(PackageManager::Apt) => Word::UNINSTALL.into(),
            Some(manager) => Word::UNINSTALL.with(manager.label()),
        }),
    }
}

pub(super) const KEYS: &[Binding<Command, Moment>] = &[
    Binding {
        id: "step",
        action: Some(Command::Step),
        keys: list_keys::BESIDE_TEXT,
        shown: None,
        hint: None,
        when: picking,
    },
    Binding {
        id: "select",
        action: Some(Command::Select),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::SELECT, 1)),
        when: picking,
    },
    Binding {
        id: "remove",
        action: Some(Command::Select),
        keys: &["Platform+Backspace"],
        shown: Some(REMOVE_KEY),
        hint: Some(Hint::new(Word::REMOVE, 1)),
        when: picking,
    },
    Binding {
        id: "leave",
        action: Some(Command::Leave),
        keys: &["Escape"],
        shown: None,
        hint: None,
        when: picking,
    },
    Binding {
        id: "quit_app",
        action: Some(Command::QuitApp),
        keys: &["Q"],
        shown: None,
        hint: Some(Hint::new(Word::QUIT_APP, 1)),
        when: confirming,
    },
    Binding {
        id: "primary",
        action: Some(Command::Primary),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(primary_word, 1)),
        when: confirming,
    },
    Binding {
        id: "disposal",
        action: Some(Command::ToggleDisposal),
        keys: &["D", "Tab"],
        shown: None,
        hint: Some(Hint::new(Word::TRASH_OR_DELETE, 1)),
        when: confirming,
    },
    Binding {
        id: "trash_anyway",
        action: Some(Command::TrashAnyway),
        keys: &["T"],
        shown: None,
        hint: Some(Hint::new(Word::TRASH_ANYWAY, 1)),
        when: confirming,
    },
    Binding {
        id: "back",
        action: Some(Command::Back),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 1)),
        when: confirming,
    },
    Binding {
        id: "stop_waiting",
        action: Some(Command::Quit),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::CLOSE, 1)),
        when: waiting,
    },
    Binding {
        id: "continue",
        action: Some(Command::Continue),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::CONTINUE, 1)),
        when: done,
    },
    Binding {
        id: "close",
        action: Some(Command::Quit),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::CLOSE, 1)),
        when: done,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;
    use qol_gpui::keymap::Keymap;

    use super::{Command, Moment, KEYS};
    use crate::core::PackageManager;
    use crate::ui::{Mode, PrimaryAction};

    fn at(mode: Mode) -> Moment {
        Moment {
            mode,
            removable: true,
            running: false,
            primary: PrimaryAction::Remove,
            manager: None,
        }
    }

    fn press(key: &str, now: &Moment) -> Option<Command> {
        let stroke = Keystroke::parse(key).expect("a readable key");
        Keymap::fixed(KEYS).action(&stroke, now)
    }

    fn words(now: &Moment) -> Vec<String> {
        Keymap::fixed(KEYS)
            .offers(now)
            .iter()
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn confirm_screen_maps_each_key_to_its_command() {
        let cases = [
            ("escape", Some(Command::Back)),
            ("t", Some(Command::TrashAnyway)),
            ("enter", Some(Command::Primary)),
            ("d", Some(Command::ToggleDisposal)),
            ("tab", Some(Command::ToggleDisposal)),
            ("q", None),
            ("u", None),
            ("space", None),
            ("backspace", None),
        ];
        for (key, expected) in cases {
            assert_eq!(press(key, &at(Mode::Confirming)), expected, "key: {key}");
        }
    }

    #[test]
    fn a_running_app_offers_to_quit_and_holds_the_removal() {
        let now = Moment {
            running: true,
            primary: PrimaryAction::Blocked,
            ..at(Mode::Confirming)
        };
        assert_eq!(press("q", &now), Some(Command::QuitApp));
        assert_eq!(press("enter", &now), None);
        assert_eq!(press("d", &now), None);
        assert_eq!(words(&now), ["quit app", "move to trash anyway", "back"]);
    }

    #[test]
    fn a_packaged_app_names_its_installer() {
        let now = Moment {
            primary: PrimaryAction::Package,
            manager: Some(PackageManager::Homebrew),
            ..at(Mode::Confirming)
        };
        assert_eq!(
            words(&now),
            ["uninstall with Homebrew", "move to trash anyway", "back"]
        );
    }

    #[test]
    fn a_list_without_a_removable_app_offers_no_removal() {
        let now = Moment {
            removable: false,
            ..at(Mode::Picking)
        };
        assert_eq!(press("enter", &now), None);
        assert!(words(&now).is_empty());
        assert_eq!(words(&at(Mode::Picking)), ["select", "remove"]);
    }

    #[test]
    fn the_remove_chord_starts_a_removal_and_a_plain_backspace_edits_the_search() {
        let picking = at(Mode::Picking);
        assert_eq!(press("super-backspace", &picking), Some(Command::Select));
        assert_eq!(press("backspace", &picking), None);
    }

    #[test]
    fn the_list_keys_move_the_apps_and_leave_home_and_end_to_the_search() {
        let picking = at(Mode::Picking);
        for key in ["up", "down", "pageup", "pagedown"] {
            assert_eq!(press(key, &picking), Some(Command::Step), "{key}");
        }
        for key in ["home", "end"] {
            assert_eq!(press(key, &picking), None, "{key}");
        }
    }

    #[test]
    fn escape_steps_back_in_the_list_and_closes_the_done_screen() {
        assert_eq!(press("escape", &at(Mode::Picking)), Some(Command::Leave));
        assert_eq!(press("escape", &at(Mode::Confirming)), Some(Command::Back));
        assert_eq!(press("escape", &at(Mode::Done)), Some(Command::Quit));
    }

    #[test]
    fn completed_screen_only_handles_enter_and_escape() {
        let cases = [
            ("enter", Some(Command::Continue)),
            ("escape", Some(Command::Quit)),
            ("u", None),
            ("space", None),
            ("q", None),
        ];
        for (key, expected) in cases {
            assert_eq!(press(key, &at(Mode::Done)), expected, "key: {key}");
        }
    }

    #[test]
    fn only_escape_closes_an_uninstall_wait_and_nothing_stops_a_removal() {
        let working = |closable| {
            at(Mode::Working {
                label: "Removing",
                closable,
            })
        };
        for key in ["enter", "q", "t", "d", "backspace"] {
            assert_eq!(press(key, &working(true)), None, "key: {key}");
        }
        assert_eq!(press("escape", &working(true)), Some(Command::Quit));
        assert_eq!(press("escape", &working(false)), None);
    }
}
