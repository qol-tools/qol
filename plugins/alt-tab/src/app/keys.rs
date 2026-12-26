use std::sync::LazyLock;

use qol_gpui::keymap::{Binding, Hint, Keymap};
use qol_gpui::{Key, Word};

use crate::picker::state::PickerState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerCommand {
    Next,
    Previous,
    CloseWindow,
    QuitApp,
    Minimize,
    Right,
    Left,
    Down,
    Up,
    Activate,
    Dismiss,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PickerMoment {
    windows: usize,
    selected: bool,
}

impl PickerMoment {
    pub(crate) fn of(state: &PickerState) -> Self {
        Self {
            windows: state.windows.len(),
            selected: state.selected_window_id().is_some(),
        }
    }

    fn can_move(&self) -> bool {
        self.windows > 1 || (self.windows == 1 && !self.selected)
    }
}

impl qol_gpui::keymap::Command<PickerMoment> for PickerCommand {
    fn enabled(self, now: &PickerMoment) -> bool {
        match self {
            Self::Dismiss => true,
            Self::Activate | Self::CloseWindow | Self::QuitApp | Self::Minimize => now.selected,
            Self::Next | Self::Previous | Self::Right | Self::Left | Self::Down | Self::Up => {
                now.can_move()
            }
        }
    }
}

pub(crate) static HEADER: LazyLock<Keymap<PickerCommand, PickerMoment>> =
    LazyLock::new(|| Keymap::fixed(HEADER_KEYS));
pub(crate) static FOOTER: LazyLock<Keymap<PickerCommand, PickerMoment>> =
    LazyLock::new(|| Keymap::fixed(FOOTER_KEYS));

const HEADER_KEYS: &[Binding<PickerCommand, PickerMoment>] = &[
    Binding {
        id: "right",
        action: Some(PickerCommand::Right),
        keys: &["Right"],
        shown: Some(Key::ARROWS),
        hint: Some(Hint::new(Word::MOVE, 1)),
        when: |_| true,
    },
    Binding {
        id: "left",
        action: Some(PickerCommand::Left),
        keys: &["Left"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "down",
        action: Some(PickerCommand::Down),
        keys: &["Down"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "up",
        action: Some(PickerCommand::Up),
        keys: &["Up"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "switch",
        action: Some(PickerCommand::Activate),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::new(Word::SWITCH, 1)),
        when: |_| true,
    },
    Binding {
        id: "close",
        action: Some(PickerCommand::Dismiss),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::CLOSE, 1)),
        when: |_| true,
    },
];

const FOOTER_KEYS: &[Binding<PickerCommand, PickerMoment>] = &[
    Binding {
        id: "next",
        action: Some(PickerCommand::Next),
        keys: &["Tab"],
        shown: Some(Key::TAB.alt()),
        hint: Some(Hint::new(Word::NEXT, 3)),
        when: |_| true,
    },
    Binding {
        id: "previous",
        action: Some(PickerCommand::Previous),
        keys: &["Shift+Tab"],
        shown: Some(Key::TAB.alt().shift()),
        hint: Some(Hint::new(Word::PREVIOUS, 2)),
        when: |_| true,
    },
    Binding {
        id: "close_window",
        action: Some(PickerCommand::CloseWindow),
        keys: &["W"],
        shown: None,
        hint: Some(Hint::new(Word::CLOSE_WINDOW, 1)),
        when: |_| true,
    },
    Binding {
        id: "quit_app",
        action: Some(PickerCommand::QuitApp),
        keys: &["Q"],
        shown: None,
        hint: None,
        when: |_| true,
    },
    Binding {
        id: "minimize",
        action: Some(PickerCommand::Minimize),
        keys: &["R"],
        shown: None,
        hint: None,
        when: |_| true,
    },
];

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::{PickerCommand, PickerMoment, FOOTER, HEADER};

    fn at(windows: usize, selected: bool) -> PickerMoment {
        PickerMoment { windows, selected }
    }

    fn footer(now: &PickerMoment) -> Vec<String> {
        FOOTER
            .offers(now)
            .iter()
            .map(|offer| offer.label.text().to_owned())
            .collect()
    }

    #[test]
    fn a_picker_without_windows_offers_only_to_close() {
        let now = at(0, false);
        assert!(footer(&now).is_empty());
        let header: Vec<_> = HEADER.offers(&now).iter().map(|o| o.command).collect();
        assert_eq!(header, [Some(PickerCommand::Dismiss)]);
        for key in ["tab", "w", "q", "r"] {
            let stroke = Keystroke::parse(key).expect("a readable key");
            assert_eq!(FOOTER.action(&stroke, &now), None, "key: {key}");
        }
    }

    #[test]
    fn a_single_window_can_be_closed_but_not_cycled() {
        assert_eq!(footer(&at(1, true)), ["close window"]);
        assert_eq!(footer(&at(2, true)), ["next", "previous", "close window"]);
    }
}
