use std::sync::LazyLock;

use gpui::{Keystroke, Modifiers};
use qol_gpui::keymap::{Binding, Command, Hint, Keymap};
use qol_gpui::list_keys::{self, ListStep};
use qol_gpui::{HintLabel, Key, Word};

use super::flow_pane::{enter_label, sheet_enter_label};
use super::state::LauncherState;
use crate::flow::FlowEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileCommand {
    NextChoice,
    PreviousChoice,
}

pub(super) struct FileMoment {
    pub(super) choosing: bool,
}

impl Command<FileMoment> for FileCommand {
    fn enabled(self, now: &FileMoment) -> bool {
        now.choosing
    }
}

pub(super) static FILE_KEYS: LazyLock<Keymap<FileCommand, FileMoment>> =
    LazyLock::new(|| Keymap::fixed(FILE_TABLE));

const FILE_TABLE: &[Binding<FileCommand, FileMoment>] = &[
    Binding {
        id: "next_choice",
        action: Some(FileCommand::NextChoice),
        keys: &["Tab"],
        shown: None,
        hint: Some(Hint::new(Word::NEXT, 1)),
        when: |_| true,
    },
    Binding {
        id: "previous_choice",
        action: Some(FileCommand::PreviousChoice),
        keys: &["Shift+Tab"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 1)),
        when: |_| true,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FlowCommand {
    Enter,
    Activate,
    OpenSheet,
    CloseSheet,
    Down,
    Up,
    ScrollDown,
    ScrollUp,
    CloseDetail,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowPane {
    Trail,
    Detail,
    Preview,
    Sheet,
}

pub(super) struct FlowMoment {
    pane: FlowPane,
    pub(super) rows: usize,
    selected: usize,
    list_focused: bool,
    overflows: bool,
    enter: HintLabel,
}

impl FlowMoment {
    pub(super) fn of(state: &LauncherState, rows: usize) -> Option<Self> {
        let entry = &state.flow.as_ref()?.entry;
        let pane = pane_of(state);
        Some(Self {
            pane,
            rows,
            selected: state.scroll_list.selected,
            list_focused: state.list_focused,
            overflows: state.detail_overflows,
            enter: match pane {
                FlowPane::Trail => trail_enter_label(entry),
                FlowPane::Detail => Word::COPY.into(),
                FlowPane::Preview => enter_label(entry),
                FlowPane::Sheet => sheet_enter_label(entry),
            },
        })
    }

    pub(super) fn lists(&self) -> bool {
        matches!(self.pane, FlowPane::Trail | FlowPane::Preview)
    }

    pub(super) fn enters_list(&self) -> bool {
        self.pane == FlowPane::Preview && !self.list_focused && self.rows > 0
    }

    pub(super) fn leaves_list(&self) -> bool {
        self.pane == FlowPane::Preview && self.list_focused && self.selected == 0
    }

    fn has_row(&self) -> bool {
        self.selected < self.rows
    }

    fn on_trail(&self, word: Word) -> Option<HintLabel> {
        (self.pane == FlowPane::Trail).then(|| word.into())
    }
}

fn pane_of(state: &LauncherState) -> FlowPane {
    match (state.flow_preview(), state.flow_sheet_open()) {
        (true, true) => FlowPane::Sheet,
        (true, false) => FlowPane::Preview,
        (false, _) if state.flow_detail_open() => FlowPane::Detail,
        (false, _) => FlowPane::Trail,
    }
}

fn trail_enter_label(entry: &FlowEntry) -> HintLabel {
    entry
        .row_actions
        .first()
        .and_then(|action| action.label.as_deref())
        .map_or(Word::COPY.into(), HintLabel::from_plugin)
}

impl Command<FlowMoment> for FlowCommand {
    fn enabled(self, now: &FlowMoment) -> bool {
        match self {
            Self::Enter | Self::Activate | Self::OpenSheet => now.has_row(),
            Self::Down => now.enters_list() || now.selected + 1 < now.rows,
            Self::Up => now.leaves_list() || now.selected > 0,
            Self::ScrollDown | Self::ScrollUp => now.has_row() && now.overflows,
            Self::CloseSheet | Self::CloseDetail | Self::Exit => true,
        }
    }
}

pub(super) static FLOW_KEYS: LazyLock<Keymap<FlowCommand, FlowMoment>> =
    LazyLock::new(|| Keymap::fixed(FLOW_TABLE));

const FLOW_TABLE: &[Binding<FlowCommand, FlowMoment>] = &[
    Binding {
        id: "enter",
        action: Some(FlowCommand::Enter),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(|now: &FlowMoment| Some(now.enter.clone()), 3)),
        when: FlowMoment::lists,
    },
    Binding {
        id: "activate",
        action: Some(FlowCommand::Activate),
        keys: &["Enter"],
        shown: None,
        hint: Some(Hint::asks(|now: &FlowMoment| Some(now.enter.clone()), 3)),
        when: |now| !now.lists(),
    },
    Binding {
        id: "open_sheet",
        action: Some(FlowCommand::OpenSheet),
        keys: &["Space"],
        shown: None,
        hint: Some(Hint::new(Word::PREVIEW, 1)),
        when: |now| now.pane == FlowPane::Preview && now.list_focused,
    },
    Binding {
        id: "down",
        action: Some(FlowCommand::Down),
        keys: list_keys::ONWARD,
        shown: None,
        hint: Some(Hint::asks(
            |now: &FlowMoment| now.on_trail(Word::BACK_IN_TIME),
            1,
        )),
        when: |now| now.pane != FlowPane::Detail,
    },
    Binding {
        id: "up",
        action: Some(FlowCommand::Up),
        keys: list_keys::BACK,
        shown: None,
        hint: Some(Hint::asks(
            |now: &FlowMoment| now.on_trail(Word::FORWARD),
            1,
        )),
        when: |now| now.pane != FlowPane::Detail,
    },
    Binding {
        id: "scroll_down",
        action: Some(FlowCommand::ScrollDown),
        keys: &["Down"],
        shown: Some(Key::UP_DOWN),
        hint: Some(Hint::new(Word::SCROLL, 1)),
        when: |now| now.pane == FlowPane::Detail,
    },
    Binding {
        id: "scroll_up",
        action: Some(FlowCommand::ScrollUp),
        keys: &["Up"],
        shown: None,
        hint: None,
        when: |now| now.pane == FlowPane::Detail,
    },
    Binding {
        id: "close_detail",
        action: Some(FlowCommand::CloseDetail),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 2)),
        when: |now| now.pane == FlowPane::Detail,
    },
    Binding {
        id: "close_sheet",
        action: Some(FlowCommand::CloseSheet),
        keys: &["Escape", "Space"],
        shown: None,
        hint: Some(Hint::new(Word::BACK, 2)),
        when: |now| now.pane == FlowPane::Sheet,
    },
    Binding {
        id: "exit",
        action: Some(FlowCommand::Exit),
        keys: &["Escape"],
        shown: None,
        hint: Some(Hint::asks(|now: &FlowMoment| now.on_trail(Word::BACK), 2)),
        when: FlowMoment::lists,
    },
];

pub(super) fn file_stroke(key: &str, modifiers: &Modifiers) -> Keystroke {
    let told = Modifiers {
        shift: modifiers.shift,
        ..Modifiers::default()
    };
    stroke_of(key, if key == "tab" { told } else { *modifiers })
}

pub(super) fn flow_stroke(keystroke: &Keystroke, now: &FlowMoment) -> Keystroke {
    let (key, modifiers) = (keystroke.key.as_str(), &keystroke.modifiers);
    let secondary = modifiers.secondary();
    let told = match key {
        _ if ListStep::beside_text(keystroke).is_some() => {
            now.pane != FlowPane::Detail && secondary
        }
        "space" => now.pane != FlowPane::Sheet && (secondary || modifiers.control),
        "enter" | "escape" | "esc" => false,
        _ => true,
    };
    let key = if key == "esc" { "escape" } else { key };
    stroke_of(
        key,
        if told {
            *modifiers
        } else {
            Modifiers::default()
        },
    )
}

fn stroke_of(key: &str, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        modifiers,
        key: key.to_owned(),
        key_char: None,
    }
}

#[cfg(test)]
mod tests {
    use gpui::Modifiers;
    use qol_gpui::{HintLabel, Word};
    use qol_plugin_api::launcher_flows::{FlowEnter, FlowPanel};

    use super::{FileMoment, FlowMoment, FILE_KEYS, FLOW_KEYS};
    use crate::flow::FlowEntry;
    use crate::ui::input::InputEffect;
    use crate::ui::state::LauncherState;

    const ROWS: usize = 3;

    fn flow(panel: FlowPanel, enter: FlowEnter) -> LauncherState {
        let mut state = LauncherState::new();
        state.enter_flow(FlowEntry {
            plugin_id: "qol-memory".to_string(),
            title: "qol memory".to_string(),
            prompt: "Ask memory".to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: None,
            enter,
            panel,
            detail: None,
        });
        state
    }

    fn trail(selected: usize) -> LauncherState {
        let mut state = flow(FlowPanel::default(), FlowEnter::Detail);
        state.scroll_list.selected = selected;
        state
    }

    fn preview() -> LauncherState {
        flow(FlowPanel::Preview, FlowEnter::Copy)
    }

    fn offered(state: &LauncherState, rows: usize) -> Vec<HintLabel> {
        let now = FlowMoment::of(state, rows).expect("an open flow");
        FLOW_KEYS
            .offers(&now)
            .into_iter()
            .map(|offer| offer.label)
            .collect()
    }

    fn labels(words: &[Word]) -> Vec<HintLabel> {
        words.iter().map(|word| (*word).into()).collect()
    }

    fn press(state: &mut LauncherState, key: &str, rows: usize) -> InputEffect {
        state.press_key(key, &Modifiers::none(), rows)
    }

    #[test]
    fn a_trail_without_memories_only_goes_back() {
        assert_eq!(offered(&trail(0), 0), labels(&[Word::BACK]));
        for key in ["enter", "down", "up"] {
            let effect = press(&mut trail(0), key, 0);
            assert_eq!(effect, InputEffect::Ignore, "key: {key}");
        }
        assert_eq!(press(&mut trail(0), "escape", 0), InputEffect::FlowExit);
    }

    #[test]
    fn a_trail_offers_only_the_directions_that_have_a_memory() {
        let cases: [(usize, &[Word], &str); 2] = [
            (0, &[Word::COPY, Word::BACK_IN_TIME, Word::BACK], "up"),
            (2, &[Word::COPY, Word::FORWARD, Word::BACK], "down"),
        ];
        for (selected, words, dead) in cases {
            let mut state = trail(selected);
            assert_eq!(offered(&state, ROWS), labels(words), "at {selected}");
            assert_eq!(press(&mut state, dead, ROWS), InputEffect::Ignore);
            assert_eq!(state.scroll_list.selected, selected);
        }
        let middle = [Word::COPY, Word::BACK_IN_TIME, Word::FORWARD, Word::BACK];
        assert_eq!(offered(&trail(1), ROWS), labels(&middle));
    }

    #[test]
    fn a_memory_that_fits_has_nothing_to_scroll() {
        let mut state = trail(0);
        assert!(state.open_flow_detail());
        assert_eq!(offered(&state, ROWS), labels(&[Word::COPY, Word::BACK]));
        for key in ["up", "down"] {
            let effect = press(&mut state, key, ROWS);
            assert_eq!(effect, InputEffect::Ignore, "key: {key}");
        }
        state.detail_overflows = true;
        assert_eq!(
            offered(&state, ROWS),
            labels(&[Word::COPY, Word::SCROLL, Word::BACK])
        );
        assert_eq!(
            state.press_key("down", &Modifiers::secondary_key(), ROWS),
            InputEffect::FlowDetailScrollDown
        );
    }

    #[test]
    fn space_previews_only_while_the_list_has_focus() {
        let mut state = preview();
        assert_eq!(offered(&state, ROWS), labels(&[Word::COPY]));
        assert_eq!(
            press(&mut state, "space", ROWS),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), " ");

        press(&mut state, "down", ROWS);
        assert_eq!(offered(&state, ROWS), labels(&[Word::COPY, Word::PREVIEW]));
        assert_eq!(press(&mut state, "space", ROWS), InputEffect::FlowSheet);
        assert!(offered(&preview(), 0).is_empty());
    }

    #[test]
    fn tab_is_offered_only_while_a_file_is_being_chosen() {
        let offers = |choosing| -> Vec<HintLabel> {
            FILE_KEYS
                .offers(&FileMoment { choosing })
                .into_iter()
                .map(|offer| offer.label)
                .collect()
        };
        assert_eq!(offers(true), labels(&[Word::NEXT, Word::BACK]));
        assert!(offers(false).is_empty());
    }
}
