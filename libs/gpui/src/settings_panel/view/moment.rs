use gpui::App;

use super::super::commit::words;
use super::super::rows::{page_chain, page_sections_for, Row, RowControl, RowQueryState};
use super::super::CustomHints;
use super::keys::{Leaving, PanelMoment, Scene, PANEL_KEYS};
use super::list_card::{item_action_word, list_item_word};
use super::{action_dispatch_plan, ActiveControl, SettingsPanelView};
use crate::word::{HintLabel, Word};

impl SettingsPanelView {
    pub(super) fn panel_moment(&self) -> PanelMoment {
        let scene = self.scene();
        let on_body = scene == Scene::Body;
        let enter = if on_body { self.enter_label() } else { None };
        PanelMoment {
            scene,
            filter_open: self.filter_open,
            takes_filter: !self.filter_open && self.level().active_control.is_none(),
            finder: self.finder().is_some(),
            number: self.edits_a_number(),
            enters: enter.is_some() || (on_body && self.enters_quietly()),
            enter,
            moves: self.arrows_move(scene),
            slides: self.list_card_slides(),
            switch: self.switch_state(),
            leaving: self.leaving(),
        }
    }

    pub(super) fn card_has_own_keys(&self) -> bool {
        let level = self.level();
        self.stack.len() > 1
            && (level.question.is_some()
                || level.form.is_some()
                || level.entries.is_some()
                || level.choose.is_some()
                || level.display_layout.is_some()
                || (level.live_card && self.placement_spot().is_some()))
    }

    pub(super) fn selection_moves(&self) -> bool {
        let selected = self.level().selected;
        self.selectable_rows().iter().any(|row| *row != selected)
            || self.row_weights()(selected) > 1
    }

    pub(super) fn takes_edit(&self, row: usize) -> bool {
        !matches!(
            self.row_query_state(row),
            RowQueryState::Unavailable(_) | RowQueryState::Absent
        )
    }

    pub(super) fn shown_hints(&self, cx: &App) -> CustomHints {
        if self.custom_page_shown() && self.body_has_focus() {
            return self
                .custom_view()
                .and_then(|custom| custom.hints(cx))
                .unwrap_or(CustomHints {
                    left: Vec::new(),
                    right: Vec::new(),
                });
        }
        let now = self.panel_moment();
        let mut hints = if now.scene == Scene::Card {
            self.own_card_hints(&now)
        } else {
            PANEL_KEYS.settings_hints(&now)
        };
        let busy = self
            .display_busy_hint()
            .filter(|_| now.scene != Scene::Rail);
        if let Some(busy) = busy {
            hints.left.insert(0, busy);
        }
        hints
    }

    fn own_card_hints(&self, now: &PanelMoment) -> CustomHints {
        let level = self.level();
        if let Some(question) = level.question.as_ref() {
            return question.hints();
        }
        if level.choose.is_some() {
            return self.choose_hints();
        }
        if let Some(hints) = self.entry_card_hints() {
            return hints;
        }
        let Some(mut hints) = self.display_layout_card_hints() else {
            return self.placement_card_hints();
        };
        hints.left.extend(PANEL_KEYS.settings_hints(now).left);
        hints
    }

    fn scene(&self) -> Scene {
        if self.rail_has_key_focus() {
            return Scene::Rail;
        }
        if !self.filter_open && self.card_has_own_keys() {
            return Scene::Card;
        }
        if !self.filter_open && self.device_list_has_focus() {
            return Scene::Devices;
        }
        match &self.level().active_control {
            Some(ActiveControl::Wheel(_)) => Scene::Wheel,
            Some(ActiveControl::Edit(_)) if !self.filter_open => Scene::Edit,
            Some(ActiveControl::Edit(_)) | None => Scene::Body,
        }
    }

    fn leaving(&self) -> Leaving {
        if self.inside_a_device() {
            return Leaving::Device;
        }
        if self.filter_open || self.finder().is_some() {
            return Leaving::Back;
        }
        if self.filtering() {
            return Leaving::Search;
        }
        if self.stack.len() == 1 {
            return Leaving::Close;
        }
        Leaving::Back
    }

    fn edits_a_number(&self) -> bool {
        matches!(self.level().active_control, Some(ActiveControl::Edit(_)))
            && self.selected_number_spec().is_some()
    }

    fn arrows_move(&self, scene: Scene) -> bool {
        if scene == Scene::Devices {
            return self
                .device_pane()
                .is_some_and(|pane| pane.devices.len() > 1);
        }
        self.selection_moves()
    }

    fn selection_shows(&self) -> bool {
        self.current_visible_rows().contains(&self.level().selected)
    }

    fn enter_label(&self) -> Option<HintLabel> {
        let level = self.level();
        if matches!(level.active_control, Some(ActiveControl::Edit(_))) {
            return Some(words::CONFIRM.into());
        }
        if self.card_has_own_keys() {
            return None;
        }
        if level.live_card {
            return next_pad_word(self.level_rows().get(level.selected)?).map(HintLabel::from);
        }
        let any_selection_counts = level.list_card && !self.filter_open;
        if !any_selection_counts && !self.selection_shows() {
            return None;
        }
        if self.finder().is_some() {
            return self.finder_enter_hint();
        }
        self.enter_word().map(HintLabel::from)
    }

    fn enter_word(&self) -> Option<Word> {
        let level = self.level();
        if level.list_card {
            return list_item_word(&self.root().rows, level.origin_row?, level.selected);
        }
        if level.list_item.is_some() && self.item_control_action(level.selected).is_none() {
            return item_action_word(&self.root().rows, level, level.selected);
        }
        if self.paged_hit(level.selected) && !self.opens_after_landing(level.selected) {
            return Some(Word::OPEN);
        }
        self.row_word(level.selected)
    }

    pub(super) fn click_acts(&self, index: usize) -> bool {
        let level = self.level();
        if level.list_item.is_some() {
            return self.item_control_action(index).is_some()
                || item_action_word(&self.root().rows, level, index).is_some();
        }
        let shows_a_code = self
            .level_rows()
            .get(index)
            .is_some_and(|row| matches!(row.control, RowControl::QrCode { .. }));
        shows_a_code || self.paged_hit(index) || self.row_word(index).is_some()
    }

    fn row_word(&self, selected: usize) -> Option<Word> {
        let row = self.level_rows().get(selected)?;
        match &row.control {
            RowControl::Page => Some(Word::OPEN),
            RowControl::Subpage { .. } | RowControl::PageToggle(_) => {
                (self.filtering() || self.has_a_page(row)).then_some(Word::OPEN)
            }
            RowControl::Toggle(_) => Some(Word::FLIP),
            RowControl::Action { .. } => action_word(row, &self.row_query_state(selected)),
            RowControl::Select { .. } | RowControl::MultiSelect { .. } | RowControl::Color(_) => {
                Some(Word::CHOOSE)
            }
            RowControl::List { actions, .. } if actions.inline => self.inline_enter_hint(selected),
            RowControl::List { items, finder, .. } => {
                (!items.is_empty() || finder.is_some()).then_some(Word::OPEN)
            }
            RowControl::ObjectArray(_) | RowControl::TextList(_) => Some(Word::EDIT),
            RowControl::Number { .. } | RowControl::Text(_) => {
                self.takes_edit(selected).then_some(Word::EDIT)
            }
            RowControl::DisplayLayout(_)
            | RowControl::Placement(_)
            | RowControl::Gamepad { .. } => Some(Word::OPEN),
            RowControl::Status { .. }
            | RowControl::QrCode { .. }
            | RowControl::Unsupported { .. } => None,
        }
    }

    fn enters_quietly(&self) -> bool {
        let level = self.level();
        if level.live_card
            || level.list_card
            || level.list_item.is_some()
            || self.card_has_own_keys()
            || !self.selection_shows()
        {
            return false;
        }
        let on_a_code = matches!(
            self.level_rows()
                .get(level.selected)
                .map(|row| &row.control),
            Some(RowControl::QrCode { .. })
        );
        on_a_code || self.paged_hit(level.selected)
    }

    fn paged_hit(&self, row: usize) -> bool {
        self.filtering()
            && self.stack.len() == 1
            && !page_chain(&self.root().rows, &self.root().sections, row).is_empty()
    }

    fn has_a_page(&self, row: &Row) -> bool {
        !page_sections_for(&self.root().sections, row.source, &row.id).is_empty()
    }
}

pub(super) fn next_pad_word(row: &Row) -> Option<Word> {
    let RowControl::Gamepad { monitor, .. } = &row.control else {
        return None;
    };
    (monitor.controllers.len() > 1).then_some(Word::NEXT)
}

fn action_word(row: &Row, query_state: &RowQueryState) -> Option<Word> {
    action_dispatch_plan(&row.control, query_state)?;
    if row.variant.as_deref() == Some("toggle") {
        return Some(Word::FLIP);
    }
    Some(Word::RUN)
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::super::section_tests::{opened_with, state};
    use super::super::tests::{rows, source_section};
    use super::super::SettingsPanelState;
    use super::{
        action_word, words, Leaving, PanelMoment, RowControl, RowQueryState, Scene,
        SettingsPanelView, Word,
    };

    fn opened(
        controls: Vec<RowControl>,
        cx: &mut TestAppContext,
    ) -> (Entity<SettingsPanelView>, &mut VisualTestContext) {
        let mut rows = rows(&vec![false; controls.len()]);
        let sections = vec![source_section("Testing", 0, (0..rows.len()).collect())];
        for (row, control) in rows.iter_mut().zip(controls) {
            row.control = control;
        }
        let shown = SettingsPanelState {
            rows,
            sections,
            ..state()
        };
        opened_with(shown, cx)
    }

    fn moment(view: &Entity<SettingsPanelView>, cx: &VisualTestContext) -> PanelMoment {
        view.read_with(cx, |view, _| view.panel_moment())
    }

    fn text() -> RowControl {
        RowControl::Text("stored".into())
    }

    #[gpui::test]
    fn a_lone_row_has_nowhere_to_move(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![text()], cx);
        let now = moment(&view, cx);
        assert_eq!(now.scene, Scene::Body);
        assert_eq!(now.enter, Some(Word::EDIT.into()));
        assert!(!now.moves);
    }

    #[gpui::test]
    fn a_second_row_can_be_moved_to(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![text(), text()], cx);
        assert!(moment(&view, cx).moves);
    }

    #[gpui::test]
    fn a_switch_whose_page_is_empty_opens_nothing(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![RowControl::PageToggle(false)], cx);
        let now = moment(&view, cx);
        assert_eq!(now.enter, None);
        assert!(!now.enters);
        assert_eq!(now.switch, Some(false));
    }

    #[gpui::test]
    fn a_click_acts_only_on_a_row_that_opens_or_does_something(cx: &mut TestAppContext) {
        let status = RowControl::Unsupported {
            kind: qol_config::contract::FieldKind::Status,
            reason: "no query".into(),
        };
        let controls = vec![
            RowControl::Toggle(false),
            text(),
            RowControl::Page,
            RowControl::PageToggle(false),
            status,
        ];
        let (view, cx) = opened(controls, cx);
        let acts = view.read_with(cx, |view, _| {
            (0..5).map(|row| view.click_acts(row)).collect::<Vec<_>>()
        });
        assert_eq!(acts, [true, true, true, false, false]);
    }

    #[gpui::test]
    fn enter_in_the_filter_closes_it_and_edits_the_row(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![text()], cx);
        cx.simulate_keystrokes("l");
        let typing = moment(&view, cx);
        assert!(typing.filter_open);
        assert!(!typing.takes_filter);
        assert_eq!(typing.enter, Some(Word::EDIT.into()));

        cx.simulate_keystrokes("enter");
        let editing = moment(&view, cx);
        assert!(!editing.filter_open);
        assert_eq!(editing.scene, Scene::Edit);

        cx.simulate_keystrokes("escape");
        let left = moment(&view, cx);
        assert_eq!(left.scene, Scene::Body);
        assert_eq!(left.leaving, Leaving::Search);

        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |view, _| view.filter.is_empty()));
        assert_eq!(moment(&view, cx).leaving, Leaving::Close);
    }

    #[gpui::test]
    fn the_filter_types_and_erases_at_its_caret(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![text()], cx);
        cx.simulate_keystrokes("l b left a");
        let typed = view.read_with(cx, |view, _| view.filter.clone());
        assert_eq!((typed.text(), typed.cursor()), ("lab", 2));
        cx.simulate_keystrokes("home delete end");
        let typed = view.read_with(cx, |view, _| view.filter.clone());
        assert_eq!((typed.text(), typed.cursor()), ("ab", 2));
        assert!(moment(&view, cx).filter_open);
    }

    #[gpui::test]
    fn an_edit_under_the_open_filter_is_what_enter_confirms(cx: &mut TestAppContext) {
        let (view, cx) = opened(vec![text()], cx);
        view.update(cx, |view, _| {
            view.begin_edit();
            view.open_filter(None);
        });
        let now = moment(&view, cx);
        assert_eq!(now.scene, Scene::Body);
        assert_eq!(now.enter, Some(words::CONFIRM.into()));
    }

    #[test]
    fn an_action_that_cannot_run_yet_has_no_enter_word() {
        let mut row = rows(&[false]).remove(0);
        row.control = RowControl::Action {
            action: "start".into(),
            active_action: None,
            active_label: None,
            active_query: Some("status".into()),
            active_value_from: None,
            state_labels: Default::default(),
            active: false,
            pending: false,
            error: None,
        };
        assert_eq!(action_word(&row, &RowQueryState::Loading), None);
        assert_eq!(action_word(&row, &RowQueryState::Ready), Some(Word::RUN));
        row.variant = Some("toggle".into());
        assert_eq!(action_word(&row, &RowQueryState::Ready), Some(Word::FLIP));
        let RowControl::Action { pending, .. } = &mut row.control else {
            unreachable!();
        };
        *pending = true;
        assert_eq!(action_word(&row, &RowQueryState::Ready), None);
    }
}
