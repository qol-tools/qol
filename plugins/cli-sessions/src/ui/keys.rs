use std::sync::LazyLock;

use gpui::{Keystroke, Modifiers};
use qol_gpui::keymap::{Binding, Command, Hint, Keymap};
use qol_gpui::list_keys;
use qol_gpui::Word;
use qol_sessions_engine::SWITCHBOARD_KEY;

use crate::session::registry::SessionState;
use crate::session::status::Status;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanelCommand {
    NextControl,
    PreviousControl,
    Unfold,
    LeaveStrip,
    Step,
    NextImplementer,
    PreviousImplementer,
    Focus,
    Acknowledge,
    Wake,
    Fold,
    Close,
    Leave,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PanelMoment {
    folded: bool,
    rows: usize,
    reachable: bool,
    your_turn: bool,
    wakeable: bool,
    drives: bool,
}

impl PanelMoment {
    pub(super) fn of(rows: &[SessionState], selected: Option<usize>, folded: bool) -> Self {
        let selected = selected.and_then(|index| rows.get(index));
        Self {
            folded,
            rows: rows.len(),
            reachable: selected.is_some_and(|row| row.park.is_some() || row.binding().is_some()),
            your_turn: selected.is_some_and(|row| row.status == Status::YourTurn),
            wakeable: selected
                .and_then(|row| row.key.as_deref())
                .is_some_and(|key| key != SWITCHBOARD_KEY),
            drives: rows.iter().any(|row| !row.driving.is_empty()),
        }
    }
}

impl Command<PanelMoment> for PanelCommand {
    fn enabled(self, now: &PanelMoment) -> bool {
        match self {
            Self::Step => now.rows > 0,
            Self::NextImplementer | Self::PreviousImplementer => now.drives,
            Self::Focus => now.reachable,
            Self::Acknowledge => now.your_turn,
            Self::Wake => now.wakeable,
            Self::NextControl
            | Self::PreviousControl
            | Self::Unfold
            | Self::LeaveStrip
            | Self::Fold
            | Self::Close
            | Self::Leave => true,
        }
    }
}

fn folded(now: &PanelMoment) -> bool {
    now.folded
}

fn unfolded(now: &PanelMoment) -> bool {
    !now.folded
}

pub(super) static PANEL: LazyLock<Keymap<PanelCommand, PanelMoment>> =
    LazyLock::new(|| Keymap::fixed(PANEL_KEYS));

const PANEL_KEYS: &[Binding<PanelCommand, PanelMoment>] = &[
    Binding {
        id: "next_control",
        action: Some(PanelCommand::NextControl),
        keys: &["Tab"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "previous_control",
        action: Some(PanelCommand::PreviousControl),
        keys: &["Shift+Tab"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "unfold",
        action: Some(PanelCommand::Unfold),
        keys: &["Enter", "Space", "Up", "Alt+S"],
        shown: None,
        hint: None,
        when: folded,
    },
    Binding {
        id: "leave_strip",
        action: Some(PanelCommand::LeaveStrip),
        keys: &["Escape"],
        shown: None,
        hint: None,
        when: folded,
    },
    Binding {
        id: "step",
        action: Some(PanelCommand::Step),
        keys: list_keys::ALL,
        shown: None,
        hint: None,
        when: unfolded,
    },
    Binding {
        id: "letters",
        action: Some(PanelCommand::Step),
        keys: &["J", "K"],
        shown: None,
        hint: None,
        when: unfolded,
    },
    Binding {
        id: "next_implementer",
        action: Some(PanelCommand::NextImplementer),
        keys: &["Right", "L"],
        shown: None,
        hint: None,
        when: unfolded,
    },
    Binding {
        id: "previous_implementer",
        action: Some(PanelCommand::PreviousImplementer),
        keys: &["Left", "H"],
        shown: None,
        hint: None,
        when: unfolded,
    },
    Binding {
        id: "focus",
        action: Some(PanelCommand::Focus),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::FOCUS, 1)),
        when: unfolded,
    },
    Binding {
        id: "acknowledge",
        action: Some(PanelCommand::Acknowledge),
        keys: &["A"],
        shown: None,
        hint: Some(Hint::new(Word::ACK, 1)),
        when: unfolded,
    },
    Binding {
        id: "wake",
        action: Some(PanelCommand::Wake),
        keys: &["W"],
        shown: None,
        hint: Some(Hint::new(Word::WAKE, 1)),
        when: unfolded,
    },
    Binding {
        id: "fold",
        action: Some(PanelCommand::Fold),
        keys: &["Alt+S"],
        shown: None,
        hint: Some(Hint::new(Word::FOLD, 1)),
        when: unfolded,
    },
    Binding {
        id: "close",
        action: Some(PanelCommand::Close),
        keys: &["Platform+W"],
        shown: None,
        hint: None,
        when: unfolded,
    },
    Binding {
        id: "leave",
        action: Some(PanelCommand::Leave),
        keys: &["Escape"],
        shown: None,
        hint: None,
        when: unfolded,
    },
];

pub(super) fn pressed(keystroke: &Keystroke, now: &PanelMoment) -> Option<PanelCommand> {
    let stroke = Keystroke {
        modifiers: telling_modifiers(keystroke),
        ..keystroke.clone()
    };
    PANEL.action(&stroke, now)
}

fn telling_modifiers(keystroke: &Keystroke) -> Modifiers {
    let held = keystroke.modifiers;
    let none = Modifiers::default();
    match keystroke.key.as_str() {
        "tab" => Modifiers {
            shift: held.shift,
            ..none
        },
        "s" => Modifiers {
            alt: held.alt,
            ..none
        },
        "w" if held.platform => Modifiers {
            platform: true,
            ..none
        },
        "a" | "w" => held,
        _ => none,
    }
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{pressed, PanelCommand, PanelMoment, PANEL};

    const READY: PanelMoment = PanelMoment {
        folded: false,
        rows: 2,
        reachable: true,
        your_turn: true,
        wakeable: true,
        drives: true,
    };

    fn press(key: &str, now: &PanelMoment) -> Option<PanelCommand> {
        pressed(&Keystroke::parse(key).expect("a readable key"), now)
    }

    fn words(now: &PanelMoment) -> Vec<String> {
        PANEL
            .offers(now)
            .iter()
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn every_key_of_the_open_panel_has_its_command() {
        let cases = [
            ("tab", Some(PanelCommand::NextControl)),
            ("shift-tab", Some(PanelCommand::PreviousControl)),
            ("down", Some(PanelCommand::Step)),
            ("j", Some(PanelCommand::Step)),
            ("shift-up", Some(PanelCommand::Step)),
            ("k", Some(PanelCommand::Step)),
            ("pagedown", Some(PanelCommand::Step)),
            ("home", Some(PanelCommand::Step)),
            ("right", Some(PanelCommand::NextImplementer)),
            ("l", Some(PanelCommand::NextImplementer)),
            ("left", Some(PanelCommand::PreviousImplementer)),
            ("h", Some(PanelCommand::PreviousImplementer)),
            ("enter", Some(PanelCommand::Focus)),
            ("ctrl-enter", Some(PanelCommand::Focus)),
            ("a", Some(PanelCommand::Acknowledge)),
            ("ctrl-a", None),
            ("w", Some(PanelCommand::Wake)),
            ("shift-w", None),
            ("cmd-w", Some(PanelCommand::Close)),
            ("alt-s", Some(PanelCommand::Fold)),
            ("s", None),
            ("escape", Some(PanelCommand::Leave)),
            ("x", None),
        ];
        for (key, expected) in cases {
            assert_eq!(press(key, &READY), expected, "key: {key}");
        }
        assert_eq!(words(&READY), ["focus", "ack", "wake", "fold"]);
    }

    #[test]
    fn the_strip_keeps_its_own_keys() {
        let now = PanelMoment {
            folded: true,
            ..READY
        };
        for key in ["enter", "space", "up", "alt-s"] {
            assert_eq!(press(key, &now), Some(PanelCommand::Unfold), "key: {key}");
        }
        assert_eq!(press("escape", &now), Some(PanelCommand::LeaveStrip));
        assert_eq!(press("tab", &now), Some(PanelCommand::NextControl));
        for key in ["down", "a", "s", "w", "cmd-w", "x"] {
            assert_eq!(press(key, &now), None, "key: {key}");
        }
    }

    #[test]
    fn a_panel_without_sessions_only_folds() {
        let now = PanelMoment::default();
        assert_eq!(words(&now), ["fold"]);
        for key in ["enter", "a", "w", "down", "right"] {
            assert_eq!(press(key, &now), None, "key: {key}");
        }
    }

    #[test]
    fn only_a_session_whose_turn_is_yours_can_be_acknowledged() {
        let now = PanelMoment {
            your_turn: false,
            ..READY
        };
        assert_eq!(words(&now), ["focus", "wake", "fold"]);
        assert_eq!(press("a", &now), None);
    }

    #[test]
    fn a_session_without_a_wakeable_key_cannot_be_woken() {
        let now = PanelMoment {
            wakeable: false,
            ..READY
        };
        assert_eq!(words(&now), ["focus", "ack", "fold"]);
        assert_eq!(press("w", &now), None);
        assert_eq!(press("cmd-w", &now), Some(PanelCommand::Close));
    }
}
