use super::keys::{
    file_stroke, flow_stroke, FileCommand, FileMoment, FlowCommand, FlowMoment, FILE_KEYS,
    FLOW_KEYS,
};
use super::state::{EdgeHit, LauncherState, NavDirection, PanelItem};
use crate::discovery::search::SearchMode;
use gpui::Keystroke;
use qol_gpui::list_keys::ListStep;
use qol_gpui::text_edit::{apply_edit_key, Clipboard, EditKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEffect {
    Ignore,
    Navigate,
    QueryChanged,
    Launch,
    OpenFolder,
    CopyPath,
    CopyName,
    Dismiss,
    BoostUp,
    BoostDown,
    Tune { narrower: bool, changed: bool },
    FlowQueryChanged,
    FlowActivate,
    FlowDetail,
    FlowDetailClose,
    FlowDetailScrollUp,
    FlowDetailScrollDown,
    FlowExit,
    FlowDislike,
    FlowSheet,
    FlowRowAction(usize),
}

impl LauncherState {
    pub fn apply_key(
        &mut self,
        keystroke: &Keystroke,
        clipboard: &dyn Clipboard,
        result_count: usize,
    ) -> InputEffect {
        if let Some(now) = FlowMoment::of(self, result_count) {
            return self.apply_flow_key(keystroke, clipboard, &now);
        }
        let key = keystroke.key.as_str();
        let modifiers = &keystroke.modifiers;
        let secondary = modifiers.secondary();
        let shift = modifiers.shift;
        let alt = modifiers.alt;
        let boost = (secondary || alt) && !shift && (self.list_focused || self.query.is_empty());
        #[cfg(debug_assertions)]
        if matches!(key, "left" | "right") {
            log::debug!(
                "key={key:?} secondary={secondary} control={} shift={shift} alt={alt}",
                modifiers.control
            );
        }
        let in_panel = self.mode == SearchMode::Files && self.list_focused;
        let stroke = file_stroke(key, modifiers);
        if let Some(command) = FILE_KEYS.action(&stroke, &FileMoment { choosing: in_panel }) {
            return self.step_panel(command);
        }
        if let Some(step) = ListStep::beside_text(keystroke).filter(|_| !secondary) {
            return self.step_results(step, result_count);
        }
        match key {
            "escape" | "esc" => {
                self.step_back_from(InputEffect::QueryChanged, InputEffect::Dismiss)
            }
            "up" if secondary => InputEffect::Tune {
                narrower: true,
                changed: self.decrease_fuzziness(),
            },
            "down" if secondary => InputEffect::Tune {
                narrower: false,
                changed: self.increase_fuzziness(),
            },
            "tab" => {
                self.cycle_mode(shift);
                InputEffect::QueryChanged
            }
            "left" if boost => InputEffect::BoostDown,
            "right" if boost => InputEffect::BoostUp,
            "enter" if shift && !secondary && !alt => InputEffect::OpenFolder,
            "enter" if in_panel && !secondary && !alt => match self.panel {
                PanelItem::Open => InputEffect::Launch,
                PanelItem::OpenFolder => InputEffect::OpenFolder,
                PanelItem::CopyPath => InputEffect::CopyPath,
                PanelItem::CopyName => InputEffect::CopyName,
            },
            "enter" => InputEffect::Launch,
            _ => match self.edit_query(keystroke, clipboard) {
                EditKey::Changed => InputEffect::QueryChanged,
                EditKey::Handled => {
                    self.list_focused &= !moves_caret(keystroke);
                    InputEffect::Navigate
                }
                EditKey::Ignored => InputEffect::Ignore,
            },
        }
    }

    fn step_results(&mut self, step: ListStep, result_count: usize) -> InputEffect {
        if self.is_phantom_reversal(NavDirection::of(step)) {
            return InputEffect::Ignore;
        }
        if self.list_focused && step.back() && self.scroll_list.selected == 0 {
            self.list_focused = false;
            return InputEffect::Navigate;
        }
        if !self.list_focused && !step.back() {
            self.enter_list(step, result_count);
            return InputEffect::Navigate;
        }
        self.step_selection(step, result_count);
        InputEffect::Navigate
    }

    fn enter_list(&mut self, step: ListStep, result_count: usize) {
        if result_count == 0 {
            return;
        }
        self.list_focused = true;
        if step.reach(false, true, true) {
            self.step_selection(step, result_count);
            return;
        }
        self.register_nav(NavDirection::of(step));
        self.reveal_flow_selection();
    }

    fn edit_query(&mut self, keystroke: &Keystroke, clipboard: &dyn Clipboard) -> EditKey {
        let outcome = apply_edit_key(&mut self.query, keystroke, clipboard);
        if outcome == EditKey::Changed {
            self.clear_launch_error();
        }
        outcome
    }

    fn apply_flow_key(
        &mut self,
        keystroke: &Keystroke,
        clipboard: &dyn Clipboard,
        now: &FlowMoment,
    ) -> InputEffect {
        let key = keystroke.key.as_str();
        let modifiers = &keystroke.modifiers;
        let row_action = now
            .lists()
            .then(|| self.keyed_row_action(key, modifiers, now.rows))
            .flatten();
        if let Some(index) = row_action {
            return InputEffect::FlowRowAction(index);
        }
        let stroke = flow_stroke(keystroke, now);
        if let Some(command) = FLOW_KEYS.action(&stroke, now) {
            return self.run_flow(command, keystroke, now);
        }
        if !now.lists() {
            return InputEffect::Ignore;
        }
        if key == "x" && modifiers.alt {
            return InputEffect::FlowDislike;
        }
        match self.edit_query(keystroke, clipboard) {
            EditKey::Changed => {
                self.list_focused = false;
                InputEffect::FlowQueryChanged
            }
            EditKey::Handled => InputEffect::Navigate,
            EditKey::Ignored => InputEffect::Ignore,
        }
    }

    fn run_flow(
        &mut self,
        command: FlowCommand,
        keystroke: &Keystroke,
        now: &FlowMoment,
    ) -> InputEffect {
        match command {
            FlowCommand::Enter => self.flow_enter_effect(),
            FlowCommand::Activate => InputEffect::FlowActivate,
            FlowCommand::OpenSheet | FlowCommand::CloseSheet => InputEffect::FlowSheet,
            FlowCommand::Down | FlowCommand::Up => {
                if let Some(step) = ListStep::of(keystroke) {
                    self.step_flow(step, now);
                }
                InputEffect::Navigate
            }
            FlowCommand::ScrollDown => InputEffect::FlowDetailScrollDown,
            FlowCommand::ScrollUp => InputEffect::FlowDetailScrollUp,
            FlowCommand::CloseDetail => InputEffect::FlowDetailClose,
            FlowCommand::Exit => {
                self.step_back_from(InputEffect::FlowQueryChanged, InputEffect::FlowExit)
            }
        }
    }

    fn step_back_from(&mut self, cleared: InputEffect, left: InputEffect) -> InputEffect {
        if !self.escape_clears_text || !self.query.step_back() {
            return left;
        }
        self.list_focused = false;
        self.clear_launch_error();
        cleared
    }

    fn step_flow(&mut self, step: ListStep, now: &FlowMoment) {
        if step.back() && now.leaves_list() {
            self.list_focused = false;
            return;
        }
        if !step.back() && now.enters_list() {
            self.enter_list(step, now.rows);
            return;
        }
        self.step_selection(step, now.rows);
    }

    fn step_panel(&mut self, command: FileCommand) -> InputEffect {
        self.panel = match command {
            FileCommand::NextChoice => self.panel.step(false),
            FileCommand::PreviousChoice => self.panel.step(true),
        };
        InputEffect::Navigate
    }

    pub(in crate::ui) fn step_selection(&mut self, step: ListStep, result_count: usize) {
        if result_count == 0 {
            return;
        }
        let from = self.scroll_list.selected;
        self.scroll_list.step(step, result_count);
        let moved = self.scroll_list.selected != from;
        self.previous_selected = moved.then_some(from);
        self.edge_hit = (!moved).then_some(if step.back() {
            EdgeHit::Top
        } else {
            EdgeHit::Bottom
        });
        self.register_nav(NavDirection::of(step));
        self.reveal_flow_selection();
    }

    pub(in crate::ui) fn reveal_flow_selection(&self) {
        if self.flow_preview() {
            self.flow_scroll.reveal(self.scroll_list.selected);
        }
    }
}

fn moves_caret(keystroke: &Keystroke) -> bool {
    match keystroke.key.as_str() {
        "left" | "right" | "home" | "end" => true,
        "a" => keystroke.modifiers.secondary(),
        _ => false,
    }
}

#[cfg(test)]
impl LauncherState {
    pub(in crate::ui) fn press_key(
        &mut self,
        key: &str,
        modifiers: &gpui::Modifiers,
        result_count: usize,
    ) -> InputEffect {
        let keystroke = Keystroke {
            modifiers: *modifiers,
            key: key.to_string(),
            key_char: None,
        }
        .with_simulated_ime();
        let clipboard = qol_gpui::text_edit::MemoryClipboard::default();
        self.apply_key(&keystroke, &clipboard, result_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::search::Fuzziness;
    use crate::flow::FlowEntry;
    use gpui::Modifiers;
    use qol_gpui::text_edit::{self, MemoryClipboard, Span};

    fn mods(secondary: bool, control: bool, shift: bool, alt: bool) -> Modifiers {
        let mut modifiers = if secondary {
            Modifiers::secondary_key()
        } else {
            Modifiers::none()
        };
        modifiers.control |= control;
        modifiers.shift = shift;
        modifiers.alt = alt;
        modifiers
    }

    fn word() -> Modifiers {
        [Modifiers::control(), Modifiers::alt(), Modifiers::command()]
            .into_iter()
            .find(|modifiers| text_edit::span(modifiers) == Span::Word)
            .expect("every platform maps a modifier to word motion")
    }

    fn typed(query: &str) -> LauncherState {
        let mut state = LauncherState::new();
        for ch in query.chars() {
            let key = if ch == ' ' {
                "space".to_string()
            } else {
                ch.to_string()
            };
            state.press_key(&key, &mods(false, false, false, false), 0);
        }
        state
    }

    fn paste(state: &mut LauncherState, text: &str) -> InputEffect {
        let keystroke = Keystroke {
            modifiers: Modifiers::secondary_key(),
            key: "v".to_string(),
            key_char: None,
        };
        state.apply_key(&keystroke, &MemoryClipboard::holding(text), 0)
    }

    #[test]
    fn shift_enter_requests_containing_folder() {
        let mut state = LauncherState::new();
        assert_eq!(
            state.press_key("enter", &mods(false, false, true, false), 1),
            InputEffect::OpenFolder
        );
        assert_eq!(
            state.press_key("enter", &Modifiers::none(), 1),
            InputEffect::Launch
        );
    }

    #[test]
    fn word_backspace_deletes_the_word_and_trailing_separators() {
        for (query, cursor, expect_query, expect_cursor) in [
            ("qol memory", 10, "qol ", 4),
            ("qol memory ", 11, "qol ", 4),
            ("qol-shot", 8, "qol-", 4),
            ("qol memory", 5, "qol emory", 4),
            ("qol memory", 0, "qol memory", 0),
        ] {
            let mut state = typed(query);
            state.query.set_cursor(cursor);
            let effect = state.press_key("backspace", &word(), 0);
            assert_eq!(state.query.text(), expect_query, "{query:?} at {cursor}");
            assert_eq!(state.query.cursor(), expect_cursor, "{query:?} at {cursor}");
            let changed = query != expect_query;
            assert_eq!(effect == InputEffect::QueryChanged, changed);
        }
    }

    #[test]
    fn word_delete_removes_the_next_word() {
        for (query, cursor, expect_query) in [
            ("qol memory", 0, " memory"),
            ("qol memory", 3, "qol"),
            ("qol  memory", 3, "qol"),
            ("qol memory", 10, "qol memory"),
        ] {
            let mut state = typed(query);
            state.query.set_cursor(cursor);
            state.press_key("delete", &word(), 0);
            assert_eq!(state.query.text(), expect_query, "{query:?} at {cursor}");
            assert_eq!(state.query.cursor(), cursor);
        }
    }

    #[test]
    fn word_backspace_deletes_a_word_in_flow_mode() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        state.press_key("m", &mods(false, false, false, false), 3);
        state.press_key("e", &mods(false, false, false, false), 3);
        assert_eq!(
            state.press_key("backspace", &word(), 3),
            InputEffect::FlowQueryChanged
        );
        assert!(state.query.is_empty());
    }

    #[test]
    fn query_and_mode_changes_clear_launch_errors() {
        let mut state = LauncherState::new();
        state.set_launch_error(qol_runtime::could_not("open the file"));

        assert_eq!(
            state.press_key("x", &mods(false, false, false, false), 0),
            InputEffect::QueryChanged
        );
        assert!(state.launch_error.is_none());

        state.set_launch_error(qol_runtime::could_not("open the file"));
        assert_eq!(
            state.press_key("tab", &mods(false, false, false, false), 0),
            InputEffect::QueryChanged
        );
        assert!(state.launch_error.is_none());
    }

    #[test]
    fn tab_switches_modes_in_the_field_and_walks_the_panel_in_file_results() {
        let plain = Modifiers::none();
        let shift = mods(false, false, true, false);
        let mut state = typed("re");
        assert_eq!(state.press_key("tab", &plain, 3), InputEffect::QueryChanged);
        assert_eq!(state.mode, SearchMode::Files);

        state.press_key("down", &plain, 3);
        assert!(state.list_focused);
        assert_eq!(state.press_key("tab", &plain, 3), InputEffect::Navigate);
        assert_eq!(state.press_key("tab", &plain, 3), InputEffect::Navigate);
        assert_eq!(state.panel, PanelItem::CopyPath);
        assert_eq!(state.mode, SearchMode::Files);
        assert_eq!(state.press_key("tab", &shift, 3), InputEffect::Navigate);
        assert_eq!(state.panel, PanelItem::OpenFolder);
        assert_eq!(state.press_key("tab", &plain, 3), InputEffect::Navigate);

        state.last_nav_at = None;
        state.press_key("down", &plain, 3);
        assert_eq!(
            state.panel,
            PanelItem::CopyPath,
            "moving the chosen file keeps the panel choice"
        );
        state.press_key("x", &plain, 3);
        state.reset_results_position();
        assert_eq!(
            state.panel,
            PanelItem::CopyPath,
            "typing keeps the panel choice"
        );
        assert!(!state.list_focused);
        assert_eq!(state.press_key("tab", &plain, 3), InputEffect::QueryChanged);
        assert_eq!(state.mode, SearchMode::Apps);
    }

    #[test]
    fn enter_in_file_results_runs_the_panel_choice() {
        let plain = Modifiers::none();
        let mut state = typed("re");
        state.mode = SearchMode::Files;
        state.list_focused = true;
        for (item, effect) in [
            (PanelItem::Open, InputEffect::Launch),
            (PanelItem::OpenFolder, InputEffect::OpenFolder),
            (PanelItem::CopyPath, InputEffect::CopyPath),
            (PanelItem::CopyName, InputEffect::CopyName),
        ] {
            state.panel = item;
            assert_eq!(state.press_key("enter", &plain, 3), effect, "{item:?}");
        }
        state.list_focused = false;
        assert_eq!(state.press_key("enter", &plain, 3), InputEffect::Launch);
    }

    #[test]
    fn escape_clears_the_query_before_closing() {
        let plain = Modifiers::none();
        let mut state = typed("term");
        assert_eq!(
            state.press_key("escape", &plain, 3),
            InputEffect::QueryChanged
        );
        assert!(state.query.is_empty());
        assert_eq!(state.press_key("escape", &plain, 3), InputEffect::Dismiss);
    }

    #[test]
    fn escape_closes_at_once_when_clearing_is_off() {
        let mut state = typed("term");
        state.escape_clears_text = false;
        assert_eq!(
            state.press_key("escape", &Modifiers::none(), 3),
            InputEffect::Dismiss
        );
    }

    #[test]
    fn shifted_word_arrows_select_words() {
        let mut state = typed("qol memory");
        let select_word = Modifiers {
            shift: true,
            ..word()
        };
        assert_eq!(
            state.press_key("left", &select_word, 0),
            InputEffect::Navigate
        );
        assert_eq!(state.query.cursor(), 4);
        assert_eq!(state.query.selected_range(), Some((4, 10)));
        state.press_key("left", &select_word, 0);
        assert_eq!(state.query.cursor(), 0);
        state.press_key("right", &select_word, 0);
        assert_eq!(state.query.cursor(), 3);
        assert_eq!(state.query.selected_range(), Some((3, 10)));
    }

    #[test]
    fn shifted_word_arrows_select_words_in_flow_mode() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        for key in ["a", "b", "space", "c"] {
            state.press_key(key, &mods(false, false, false, false), 3);
        }
        let select_word = Modifiers {
            shift: true,
            ..word()
        };
        assert_eq!(
            state.press_key("left", &select_word, 3),
            InputEffect::Navigate
        );
        assert_eq!(state.query.cursor(), 3);
        state.press_key("left", &select_word, 3);
        assert_eq!(state.query.cursor(), 0);
        assert_eq!(state.query.selected_range(), Some((0, 4)));
    }

    fn boost_modifiers() -> [Modifiers; 2] {
        [Modifiers::secondary_key(), Modifiers::alt()]
    }

    #[test]
    fn arrows_boost_with_secondary_or_alt_without_moving_the_caret() {
        for modifiers in boost_modifiers() {
            let mut state = typed("rank");
            state.list_focused = true;
            assert_eq!(
                state.press_key("right", &modifiers, 0),
                InputEffect::BoostUp,
                "{modifiers:?}"
            );
            assert_eq!(state.query.cursor(), 4, "{modifiers:?}");
            assert_eq!(
                state.press_key("left", &modifiers, 0),
                InputEffect::BoostDown,
                "{modifiers:?}"
            );
            assert_eq!(state.query.cursor(), 4, "{modifiers:?}");
        }
    }

    #[test]
    fn arrows_boost_the_chosen_row_from_an_empty_search_box() {
        for modifiers in boost_modifiers() {
            let mut state = LauncherState::new();
            assert!(!state.list_focused);
            assert_eq!(
                state.press_key("right", &modifiers, 3),
                InputEffect::BoostUp,
                "{modifiers:?}"
            );
            assert_eq!(
                state.press_key("left", &modifiers, 3),
                InputEffect::BoostDown,
                "{modifiers:?}"
            );
        }
    }

    #[test]
    fn word_arrows_jump_words_while_the_search_box_has_focus() {
        let mut state = typed("qol memory");
        assert_eq!(state.press_key("left", &word(), 3), InputEffect::Navigate);
        assert_eq!(state.query.cursor(), 4);
        assert_eq!(state.press_key("right", &word(), 3), InputEffect::Navigate);
        assert_eq!(state.query.cursor(), 10);
    }

    #[test]
    fn down_moves_focus_into_the_list_and_up_from_the_top_returns_it() {
        let secondary = Modifiers::secondary_key();
        let plain = Modifiers::none();
        let mut state = typed("rank");
        assert!(!state.list_focused);

        state.press_key("down", &plain, 3);
        assert!(state.list_focused);
        assert_eq!(
            state.scroll_list.selected, 0,
            "the first down enters the list on the first result"
        );
        state.press_key("down", &plain, 3);
        assert_eq!(state.scroll_list.selected, 1);
        assert_eq!(
            state.press_key("right", &secondary, 3),
            InputEffect::BoostUp
        );

        state.last_nav_at = None;
        state.press_key("up", &plain, 3);
        assert!(state.list_focused, "row 1 to row 0 stays in the list");
        assert_eq!(state.scroll_list.selected, 0);

        state.last_nav_at = None;
        assert_eq!(state.press_key("up", &plain, 3), InputEffect::Navigate);
        assert!(
            !state.list_focused,
            "up from the top row goes to the search box"
        );
        assert_eq!(state.scroll_list.selected, 0);
        assert_ne!(
            state.press_key("right", &secondary, 3),
            InputEffect::BoostUp
        );
    }

    #[test]
    fn caret_keys_and_new_results_hand_focus_back_to_the_search_box() {
        let mut state = typed("rank");
        state.list_focused = true;
        state.press_key("left", &Modifiers::none(), 3);
        assert!(!state.list_focused);

        state.list_focused = true;
        state.reset_results_position();
        assert!(!state.list_focused);
    }

    #[test]
    fn down_with_no_results_keeps_focus_in_the_search_box() {
        let mut state = typed("zzz");
        state.press_key("down", &Modifiers::none(), 0);
        assert!(!state.list_focused);
    }

    #[test]
    fn fast_direction_reversal_is_ignored_as_phantom() {
        let mut state = LauncherState::new();
        state.list_focused = true;

        assert_eq!(
            state.press_key("down", &mods(false, false, false, false), 7),
            InputEffect::Navigate
        );
        assert_eq!(state.scroll_list.selected, 1);

        assert_eq!(
            state.press_key("up", &mods(false, false, false, false), 7),
            InputEffect::Ignore,
            "an up arriving within the phantom window must not move"
        );
        assert_eq!(
            state.scroll_list.selected, 1,
            "selection holds against the phantom up"
        );
    }

    #[test]
    fn deliberate_reversal_after_delay_still_navigates() {
        use std::time::{Duration, Instant};

        let mut state = LauncherState::new();
        state.list_focused = true;
        state.press_key("down", &mods(false, false, false, false), 7);
        assert_eq!(state.scroll_list.selected, 1);

        state.last_nav_at = Some(Instant::now() - Duration::from_millis(250));
        assert_eq!(
            state.press_key("up", &mods(false, false, false, false), 7),
            InputEffect::Navigate,
            "a human-paced reversal is real navigation"
        );
        assert_eq!(state.scroll_list.selected, 0);
    }

    #[test]
    fn repeated_same_direction_is_never_treated_as_phantom() {
        let mut state = LauncherState::new();
        state.list_focused = true;
        let cases = [1usize, 2, 3, 4];
        for expected in cases {
            assert_eq!(
                state.press_key("down", &mods(false, false, false, false), 7),
                InputEffect::Navigate,
                "down #{expected} must navigate"
            );
            assert_eq!(
                state.scroll_list.selected, expected,
                "down #{expected} advances"
            );
        }
    }

    #[test]
    fn down_uses_freshly_filtered_count_not_stale_store() {
        use crate::discovery::entry_store::EntryStore;
        use crate::discovery::{AppEntry, FileEntry};
        use std::sync::Arc;

        let app = |name: &str| AppEntry {
            name: name.to_string(),
            exec: vec!["x".to_string()],
            path: std::path::PathBuf::from("/a/b/c"),
        };
        let apps = Arc::new(vec![
            app("Foobar"),
            app("Foobar Nightly"),
            app("Foobar Studio"),
        ]);
        let files: Arc<Vec<FileEntry>> = Arc::new(Vec::new());
        let flows: Arc<Vec<crate::flow::FlowEntry>> = Arc::new(Vec::new());
        let mut store = EntryStore::new(apps, files, flows, Arc::new(Vec::new()));

        let mut state = LauncherState::new();
        state.mode = SearchMode::Apps;
        state.query = text_edit::TextField::with_text("foo");

        assert_eq!(
            store.result_count(),
            0,
            "store stays unfiltered until ensure_filtered runs for the current query"
        );

        store.ensure_filtered(state.query.text(), state.mode, state.fuzziness);
        let result_count = store.result_count();
        assert!(
            result_count >= 2,
            "query should match multiple apps, got {result_count}"
        );

        state.list_focused = true;
        let effect = state.press_key("down", &mods(false, false, false, false), result_count);
        assert_eq!(effect, InputEffect::Navigate);
        assert_eq!(
            state.scroll_list.selected, 1,
            "down advances once navigation reads the live count, not the stale 0"
        );
    }

    #[test]
    fn secondary_shortcuts_still_work() {
        let mut state = LauncherState::new();
        state.query = text_edit::TextField::with_text("abc");
        state.query.set_cursor(1);

        assert_eq!(
            state.press_key("a", &mods(true, false, false, false), 0),
            InputEffect::Navigate
        );
        assert_eq!(state.query.selected_range(), Some((0, 3)));

        assert_eq!(state.fuzziness, Fuzziness::Balanced);
        assert_eq!(
            state.press_key("down", &mods(true, false, false, false), 0),
            InputEffect::Tune {
                narrower: false,
                changed: true
            }
        );
        assert_eq!(state.fuzziness, Fuzziness::Loose);
        assert_eq!(
            state.press_key("down", &mods(true, false, false, false), 0),
            InputEffect::Tune {
                narrower: false,
                changed: false
            }
        );
    }

    fn flow_entry(title: &str) -> FlowEntry {
        FlowEntry {
            plugin_id: "qol-memory".to_string(),
            title: title.to_string(),
            prompt: "Ask memory".to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: None,
            enter: Default::default(),
            panel: Default::default(),
            detail: None,
        }
    }

    #[test]
    fn pasting_into_a_flow_query_reports_a_flow_query_change() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(
            paste(&mut state, "recent bug findings in qol-monorepo"),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), "recent bug findings in qol-monorepo");
    }

    #[test]
    fn pasting_outside_a_flow_reports_a_query_change_and_an_empty_paste_changes_nothing() {
        let mut state = LauncherState::new();

        assert_eq!(paste(&mut state, "firefox"), InputEffect::QueryChanged);
        assert_eq!(state.query.text(), "firefox");
        assert_eq!(paste(&mut state, ""), InputEffect::Navigate);
        assert_eq!(state.query.text(), "firefox");
    }

    #[test]
    fn undo_and_redo_walk_the_query_in_and_out_of_a_flow() {
        for (flow, changed) in [
            (false, InputEffect::QueryChanged),
            (true, InputEffect::FlowQueryChanged),
        ] {
            let mut state = LauncherState::new();
            if flow {
                state.enter_flow(flow_entry("qol memory"));
            }
            for key in ["f", "i", "r", "e"] {
                state.press_key(key, &Modifiers::none(), 0);
            }
            let secondary = Modifiers::secondary_key();
            assert_eq!(state.press_key("z", &secondary, 0), changed);
            assert_eq!(state.query.text(), "");
            assert_eq!(
                state.press_key("z", &secondary, 0),
                InputEffect::Navigate,
                "nothing is left to undo"
            );
            assert_eq!(state.press_key("y", &secondary, 0), changed);
            assert_eq!(state.query.text(), "fire");
        }
    }

    #[test]
    fn a_cut_query_leaves_the_text_on_the_clipboard() {
        let mut state = typed("firefox");
        let clipboard = MemoryClipboard::default();
        let press = |state: &mut LauncherState, key: &str| {
            let keystroke = Keystroke {
                modifiers: Modifiers::secondary_key(),
                key: key.to_string(),
                key_char: None,
            };
            state.apply_key(&keystroke, &clipboard, 0)
        };
        press(&mut state, "a");
        assert_eq!(press(&mut state, "x"), InputEffect::QueryChanged);
        assert!(state.query.is_empty());
        assert_eq!(clipboard.read().as_deref(), Some("firefox"));
        assert_eq!(press(&mut state, "v"), InputEffect::QueryChanged);
        assert_eq!(state.query.text(), "firefox");
    }

    #[test]
    fn flow_alt_x_reports_flow_dislike_and_bare_x_still_types() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(
            state.press_key("x", &mods(false, false, false, true), 3),
            InputEffect::FlowDislike
        );

        assert_eq!(
            state.press_key("x", &mods(false, false, false, false), 3),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), "x");
    }

    #[test]
    fn flow_escape_exits_and_enter_opens_detail() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(
            state.press_key("escape", &mods(false, false, false, false), 3),
            InputEffect::FlowExit
        );

        state.enter_flow(flow_entry("qol memory"));
        assert_eq!(
            state.press_key("enter", &mods(false, false, false, false), 3),
            InputEffect::FlowDetail
        );

        state.exit_flow();
        assert!(state.flow.is_none());
    }

    #[test]
    fn escape_in_a_flow_clears_the_query_before_leaving_it() {
        let plain = mods(false, false, false, false);
        for (clears, first) in [
            (true, InputEffect::FlowQueryChanged),
            (false, InputEffect::FlowExit),
        ] {
            let mut state = LauncherState::new();
            state.escape_clears_text = clears;
            state.enter_flow(flow_entry("qol memory"));
            state.query = text_edit::TextField::with_text("seed");
            assert_eq!(state.press_key("escape", &plain, 3), first);
            assert_eq!(state.query.is_empty(), clears);
            assert_eq!(state.press_key("escape", &plain, 3), InputEffect::FlowExit);
        }
    }

    #[test]
    fn open_detail_routes_keys_and_shields_the_query() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));
        state.query = text_edit::TextField::with_text("seed");
        state.detail_overflows = true;
        assert!(state.open_flow_detail());

        assert_eq!(
            state.press_key("escape", &mods(false, false, false, false), 3),
            InputEffect::FlowDetailClose
        );
        assert_eq!(
            state.press_key("enter", &mods(false, false, false, false), 3),
            InputEffect::FlowActivate
        );
        assert_eq!(
            state.press_key("x", &mods(false, false, false, false), 3),
            InputEffect::Ignore
        );
        assert_eq!(state.query.text(), "seed");
        assert_eq!(state.query.cursor(), 4);

        assert_eq!(
            state.press_key("down", &mods(false, false, false, false), 3),
            InputEffect::FlowDetailScrollDown
        );
        assert_eq!(
            state.press_key("up", &mods(false, false, false, false), 3),
            InputEffect::FlowDetailScrollUp
        );
        assert_eq!(
            state.scroll_list.selected, 0,
            "arrows scroll the open memory, never move between memories"
        );
    }

    #[test]
    fn page_keys_jump_a_page_and_stop_at_both_ends() {
        let plain = Modifiers::none();
        let count = 50;
        let mut state = typed("re");
        let page = state.scroll_list.max_visible - 1;
        for (key, selected, focused) in [
            ("pagedown", page, true),
            ("pagedown", page * 2, true),
            ("pageup", page, true),
            ("pageup", 0, true),
            ("pageup", 0, false),
        ] {
            state.last_nav_at = None;
            assert_eq!(state.press_key(key, &plain, count), InputEffect::Navigate);
            assert_eq!(state.scroll_list.selected, selected, "{key}");
            assert_eq!(state.list_focused, focused, "{key}");
        }
        for _ in 0..count {
            state.press_key("pagedown", &plain, count);
        }
        assert_eq!(state.scroll_list.selected, count - 1);
        assert_eq!(state.edge_hit, Some(EdgeHit::Bottom));
        assert_eq!(
            state.press_key("home", &plain, count),
            InputEffect::Navigate
        );
        assert_eq!(state.scroll_list.selected, count - 1);
        assert!(!state.list_focused, "home goes to the start of the search");
    }

    #[test]
    fn only_a_key_that_moves_the_caret_leaves_the_list() {
        let secondary = Modifiers::secondary_key();
        let plain = Modifiers::none();
        for (key, modifiers, stays) in [
            ("c", secondary, true),
            ("x", secondary, true),
            ("a", secondary, false),
            ("left", plain, false),
            ("end", plain, false),
        ] {
            let mut state = typed("re");
            state.press_key("down", &plain, 3);
            state.press_key(key, &modifiers, 3);
            assert_eq!(state.list_focused, stays, "{key}");
        }
    }

    #[test]
    fn flow_tab_is_ignored() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(
            state.press_key("tab", &mods(false, false, false, false), 3),
            InputEffect::Ignore
        );
        for modifiers in boost_modifiers() {
            assert_eq!(
                state.press_key("right", &modifiers, 3),
                InputEffect::Navigate,
                "{modifiers:?} moves the caret, flows have no ranking"
            );
        }
        assert_eq!(state.mode, SearchMode::Apps);
        assert_eq!(state.fuzziness, Fuzziness::Balanced);
    }

    #[test]
    fn flow_typing_reports_flow_query_changed() {
        let mut state = LauncherState::new();
        state.enter_flow(flow_entry("qol memory"));

        assert_eq!(
            state.press_key("m", &mods(false, false, false, false), 3),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), "m");

        assert_eq!(
            state.press_key("space", &mods(false, false, false, false), 3),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), "m ");

        assert_eq!(
            state.press_key("backspace", &mods(false, false, false, false), 3),
            InputEffect::FlowQueryChanged
        );
        assert_eq!(state.query.text(), "m");

        assert_eq!(
            state.press_key("backspace", &mods(false, false, false, false), 3),
            InputEffect::FlowQueryChanged
        );
        assert!(state.query.is_empty());

        assert_eq!(
            state.press_key("backspace", &mods(false, false, false, false), 3),
            InputEffect::Navigate
        );
        assert!(state.query.is_empty());

        assert_eq!(
            state.press_key("up", &mods(false, false, false, false), 3),
            InputEffect::Ignore
        );
        assert_eq!(state.scroll_list.selected, 0);
    }
}
