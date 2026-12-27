use crate::word::Word;
use std::cell::Cell;
use std::rc::Rc;

use gpui::*;
use qol_config::contract::{interpolate_row_template, resolve_row_toggle, ResolvedRowToggle};

use super::super::components::{
    settings_action_spinner, settings_description, settings_query_spinner, settings_swatch_tile,
    settings_tag, settings_tagged_label_group, ChoiceArt, ConfirmationAnswer, RowGround,
    SettingsConfirmation, SettingsFeature, SettingsRow, SettingsValueTone, SettingsWell,
};
use super::super::rows::{
    begin_list_item_action, inline_empty_text, inline_item_indices, inline_line_count,
    inline_slot_index, inline_slot_item, is_inline_list, item_control_index, list_item_actions,
    member_on, page_chain, page_sections_for, page_switch_plan, selected_list_item, set_member,
    ListItem, Row, RowControl, RowQueryState, RowSection, ITEM_ROW_MEMBER,
};
use super::super::SettingsDestination;
use super::list_card::{item_card_rows, item_card_sync, value_tone};
use super::{
    action_refresh_payload, opens_a_card, opens_a_page, parsed_color, row_description, Level,
    LevelHeader, SettingsPanelView,
};
use crate::phantom_nav::NavAxis;

const INLINE_ID_STRIDE: usize = 1000;

pub(super) struct PendingToggle {
    pub(super) prompt: SettingsConfirmation,
    pub(super) row_index: usize,
    item_id: String,
    turn_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineBehavior {
    Open,
    Feature(bool),
    Toggle(bool),
    ReadOnly,
}

impl InlineBehavior {
    pub(super) fn hint(self) -> Option<Word> {
        match self {
            Self::Open | Self::Feature(_) => Some(Word::OPEN),
            Self::Toggle(_) => Some(Word::FLIP),
            Self::ReadOnly => None,
        }
    }
}

fn toggle_question(
    root_rows: &[Row],
    row_index: usize,
    item_id: &str,
    turn_on: bool,
) -> Option<SettingsConfirmation> {
    let RowControl::List { actions, items, .. } = &root_rows.get(row_index)?.control else {
        return None;
    };
    let spec = actions.row_toggle.as_ref()?;
    let item = items.iter().find(|item| item.id == item_id)?;
    if item.pending {
        return None;
    }
    let toggle = resolve_row_toggle(spec, &item.data);
    if toggle.on == turn_on {
        return None;
    }
    confirm_question(&toggle, turn_on)
}

pub(super) fn card_toggle_item(
    root_rows: &[Row],
    origin_row: usize,
    slot: usize,
) -> Option<(&ListItem, InlineBehavior)> {
    let RowControl::List {
        actions,
        items,
        filter,
        ..
    } = &root_rows.get(origin_row)?.control
    else {
        return None;
    };
    actions.row_toggle.as_ref()?;
    let item = selected_list_item(actions, items, filter, slot)?;
    Some((item, inline_behavior(root_rows, origin_row, item)))
}

pub(super) fn inline_behavior(
    root_rows: &[Row],
    row_index: usize,
    item: &ListItem,
) -> InlineBehavior {
    let Some(RowControl::List { actions, .. }) = root_rows.get(row_index).map(|row| &row.control)
    else {
        return InlineBehavior::ReadOnly;
    };
    let on = actions
        .row_toggle
        .as_ref()
        .map(|spec| resolve_row_toggle(spec, &item.data).on);
    let opens = !item_card_rows(root_rows, row_index, item).is_empty();
    match (opens, on) {
        (true, Some(on)) => InlineBehavior::Feature(on),
        (true, None) => InlineBehavior::Open,
        (false, Some(on)) => InlineBehavior::Toggle(on),
        (false, None) => InlineBehavior::ReadOnly,
    }
}

pub(super) fn selected_member(root_rows: &[Row], level: &Level) -> Option<(usize, String, String)> {
    item_member_at(root_rows, level, level.selected)
}

pub(super) fn item_member_at(
    root_rows: &[Row],
    level: &Level,
    index: usize,
) -> Option<(usize, String, String)> {
    let card = level.list_item.as_ref()?;
    let RowControl::List { actions, items, .. } = &root_rows.get(card.origin_row)?.control else {
        return None;
    };
    let item = items.iter().find(|item| item.id == card.item_id)?;
    let action = list_item_actions(actions, item).into_iter().nth(index)?;
    let (field, member) = action.member_of.zip(action.member)?;
    Some((card.origin_row, field, member))
}

fn inline_state(root_rows: &[Row], row_index: usize, item_id: &str) -> Option<bool> {
    let RowControl::List { actions, items, .. } = &root_rows.get(row_index)?.control else {
        return None;
    };
    let item = items.iter().find(|item| item.id == item_id)?;
    Some(resolve_row_toggle(actions.row_toggle.as_ref()?, &item.data).on)
}

fn confirm_question(toggle: &ResolvedRowToggle, turn_on: bool) -> Option<SettingsConfirmation> {
    let confirm = toggle.confirm_for(turn_on)?;
    Some(SettingsConfirmation::new(
        confirm.title.clone(),
        confirm.detail.clone(),
        confirm.yes.clone(),
    ))
}

pub(super) enum SwitchTarget {
    Page(usize),
    Inline { row: usize, item_id: String },
    Member,
    Control,
}

pub(super) fn page_level(
    origin_row: usize,
    destination: SettingsDestination,
    sections: Vec<RowSection>,
    row_count: usize,
) -> Level {
    Level {
        rows: Vec::new(),
        sections,
        selected: 0,
        active_section: None,
        selected_section: 0,
        body_scroll: crate::scroll_list::SelectionScroll::new(),
        active_control: None,
        row_bounds: (0..row_count).map(|_| Rc::new(Cell::new(None))).collect(),
        header: LevelHeader::Page(destination),
        origin_row: Some(origin_row),
        object_array: None,
        display_layout: None,
        list_card: false,
        live_card: false,
        choose: None,
        entries: None,
        form: None,
        question: None,
        list_item: None,
    }
}

pub(super) fn row_is_selectable(row: &Row, needle: Option<&str>) -> bool {
    !is_inline_list(&row.control) || !inline_item_indices(&row.control, needle).is_empty()
}

pub(super) fn complete_page_switch(
    stack: &mut [Level],
    source: usize,
    id: &str,
    failure: Option<String>,
) {
    let Some(root) = stack.first_mut() else {
        return;
    };
    let Some(RowControl::Subpage {
        switch: Some(switch),
        ..
    }) = root
        .rows
        .iter_mut()
        .find(|row| row.source == source && row.id == id)
        .map(|row| &mut row.control)
    else {
        return;
    };
    switch.pending = false;
    switch.error = failure;
}

impl SettingsPanelView {
    pub(super) fn selectable_rows(&self) -> Vec<usize> {
        let needle = self.filter_needle();
        self.current_visible_rows()
            .into_iter()
            .filter(|index| {
                self.level_rows()
                    .get(*index)
                    .is_some_and(|row| row_is_selectable(row, needle.as_deref()))
            })
            .collect()
    }

    pub(super) fn open_page(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.level_rows().get(row_index) else {
            return;
        };
        let (label, source, field) = (row.label.clone(), row.source, row.id.clone());
        let sections = page_sections_for(&self.root().sections, source, &field);
        if sections.is_empty() {
            return;
        }
        let Some(destination) = self.card_destination(&label, cx) else {
            return;
        };
        let row_count = self.root().rows.len();
        let child = page_level(row_index, destination.clone(), sections, row_count);
        self.push_card(destination, child);
        let first = self.selectable_rows().into_iter().next().unwrap_or(0);
        self.level_mut().selected = first;
        self.sync_scroll();
    }

    pub(super) fn land_on_paged_hit(&mut self, row: usize, cx: &mut Context<Self>) -> bool {
        if self.stack.len() != 1 {
            return false;
        }
        let chain = page_chain(&self.root().rows, &self.root().sections, row);
        if chain.is_empty() {
            return false;
        }
        let control = &self.root().rows[row].control;
        let item_index = if is_inline_list(control) {
            inline_slot_index(
                control,
                self.filter_needle().as_deref(),
                self.inline_slot(row),
            )
        } else {
            None
        };
        self.land_on_search_hit(row, cx);
        for link in chain {
            self.open_page(link, cx);
        }
        self.level_mut().selected = row;
        if let Some(index) = item_index {
            self.set_inline_slot(row, index);
        }
        self.sync_scroll();
        true
    }

    pub(super) fn opens_after_landing(&self, row: usize) -> bool {
        self.level_rows().get(row).is_some_and(|row| {
            opens_a_card(&row.control) || opens_a_page(&row.control) || is_inline_list(&row.control)
        })
    }

    pub(super) fn render_page_link(&self, index: usize, cx: &mut Context<Self>) -> SettingsRow {
        let row = &self.level_rows()[index];
        let selected = index == self.level().selected;
        let focused = self.body_has_focus();
        let ground = RowGround::of(selected, focused);
        let (status, switch) = match &row.control {
            RowControl::Subpage { status, switch } => (status.as_deref(), switch.as_deref()),
            _ => (None, None),
        };
        let stored = if let RowControl::PageToggle(on) = row.control {
            Some(on)
        } else {
            None
        };
        let text = match status {
            Some(status) if status.error.is_some() => "unavailable".to_string(),
            Some(status) => status
                .label
                .clone()
                .unwrap_or_else(|| "\u{2013}".to_string()),
            None => String::new(),
        };
        let state = self.query_state_of(row);
        let description = row_description(row, &state, &self.applied_query_payloads);
        let loading = matches!(state, RowQueryState::Loading);
        let tone = status
            .filter(|status| status.error.is_none())
            .map_or(SettingsValueTone::Muted, |status| value_tone(status.tone));
        let tag =
            (!loading && !text.is_empty()).then(|| settings_tag(text, tone, ground, self.kit));
        let label_group =
            settings_tagged_label_group(row.label.clone(), tag, description, ground, self.kit);
        let mut line = SettingsRow::setting(("settings-page-link", index), self.kit)
            .selected(selected, focused)
            .child(label_group)
            .child(self.row_bounds_canvas(index))
            .only_selects(!self.click_acts(index))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.standard_click() {
                    return;
                }
                this.click_row(index, window, cx);
            }));
        if loading {
            line = line.opens(true).child(settings_query_spinner(
                ("settings-page-spinner", index),
                ground,
                self.kit,
            ));
        } else if let Some(switch) = switch {
            let on = switch.active && switch.error.is_none();
            if switch.pending {
                line = line.child(settings_action_spinner(
                    ("settings-page-working", index),
                    self.kit,
                ));
            }
            line = line.child(self.page_feature(index, on, ground, cx));
        } else if let Some(on) = stored {
            line = line.child(self.page_feature(index, on, ground, cx));
        } else {
            line = line.opens(true);
        }
        line
    }

    fn page_feature(
        &self,
        index: usize,
        on: bool,
        ground: RowGround,
        cx: &mut Context<Self>,
    ) -> SettingsFeature {
        SettingsFeature::new(on, None, ground, self.kit).on_toggle(
            ("settings-page-switch", index),
            cx.listener(move |this, _, _, cx| {
                this.level_mut().selected = index;
                this.take_pointer_keys();
                this.dispatch_page_switch(index, None, cx);
                cx.notify();
            }),
        )
    }

    pub(super) fn dispatch_page_switch(
        &mut self,
        row_index: usize,
        turn_on: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.level_rows().get(row_index).map(|row| &row.control),
            Some(RowControl::PageToggle(_))
        ) {
            self.level_mut().selected = row_index;
            self.toggle(turn_on);
            return;
        }
        let ready = matches!(self.row_query_state(row_index), RowQueryState::Ready);
        let Some(row) = self.level_rows().get(row_index) else {
            return;
        };
        let RowControl::Subpage {
            switch: Some(switch),
            ..
        } = &row.control
        else {
            return;
        };
        let Some(action) = page_switch_plan(switch, ready, turn_on).map(str::to_owned) else {
            return;
        };
        let source = row.source;
        let row_id = row.id.clone();
        let refresh_query = switch.active_query.clone();
        let refresh_value_from = switch.active_value_from.clone();
        let Some(runtime) = self
            .source_for(row_index)
            .map(|source| source.runtime.clone())
        else {
            return;
        };
        if let Some(RowControl::Subpage {
            switch: Some(switch),
            ..
        }) = self
            .level_rows_mut()
            .get_mut(row_index)
            .map(|row| &mut row.control)
        {
            switch.pending = true;
            switch.error = None;
        }
        self.pause_runtime_poll();
        let rearm_generation = self.runtime_poll_generation;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let (result, refreshed) = async_cx
                    .background_spawn(async move {
                        let result = runtime.run_action(&action, serde_json::Value::Null);
                        let refreshed = result.is_ok().then(|| {
                            let payload =
                                action_refresh_payload(&result, refresh_value_from.as_deref());
                            let answer = payload
                                .map(Ok)
                                .unwrap_or_else(|| runtime.query(&refresh_query));
                            (refresh_query, answer)
                        });
                        (result, refreshed)
                    })
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    complete_page_switch(&mut this.stack, source, &row_id, result.err());
                    if let Some((query, answer)) = refreshed {
                        this.apply_query(source, &query, answer, cx);
                    }
                    if rearm_generation == this.runtime_poll_generation {
                        this.start_runtime_poll(Some(this.runtime.poll_interval), cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn inline_slot(&self, row_index: usize) -> usize {
        let needle = self.filter_needle();
        let Some(row) = self.level_rows().get(row_index) else {
            return 0;
        };
        let RowControl::List { list, .. } = &row.control else {
            return 0;
        };
        let count = inline_item_indices(&row.control, needle.as_deref()).len();
        list.selected.min(count.saturating_sub(1))
    }

    pub(super) fn selected_inline_offset(&self, row_index: usize) -> usize {
        match self.level_rows().get(row_index) {
            Some(row) if is_inline_list(&row.control) => self.inline_slot(row_index),
            _ => 0,
        }
    }

    pub(super) fn row_weights(&self) -> impl Fn(usize) -> usize + '_ {
        let needle = self.filter_needle();
        move |index| match self.level_rows().get(index) {
            Some(row) if is_inline_list(&row.control) => {
                inline_line_count(&row.control, needle.as_deref())
            }
            _ => 1,
        }
    }

    fn set_inline_slot(&mut self, row_index: usize, slot: usize) {
        if let Some(RowControl::List { list, .. }) = self
            .level_rows_mut()
            .get_mut(row_index)
            .map(|row| &mut row.control)
        {
            list.selected = slot;
        }
    }

    pub(super) fn step_inline_slot(&mut self, direction: isize) -> bool {
        let selected = self.level().selected;
        let needle = self.filter_needle();
        let count = match self.level_rows().get(selected) {
            Some(row) if is_inline_list(&row.control) => {
                inline_item_indices(&row.control, needle.as_deref()).len()
            }
            _ => return false,
        };
        let slot = self.inline_slot(selected) as isize;
        let next = slot + direction;
        if count == 0 || next < 0 || next >= count as isize {
            return false;
        }
        self.set_inline_slot(selected, next as usize);
        self.sync_scroll();
        true
    }

    pub(super) fn enter_inline_row(&mut self, direction: isize) {
        let selected = self.level().selected;
        let needle = self.filter_needle();
        let count = match self.level_rows().get(selected) {
            Some(row) if is_inline_list(&row.control) => {
                inline_item_indices(&row.control, needle.as_deref()).len()
            }
            _ => return,
        };
        let slot = if direction < 0 {
            count.saturating_sub(1)
        } else {
            0
        };
        self.set_inline_slot(selected, slot);
    }

    fn selected_inline_item(&self, row_index: usize) -> Option<(&ListItem, InlineBehavior)> {
        let needle = self.filter_needle();
        let slot = self.inline_slot(row_index);
        let row = self.root().rows.get(row_index)?;
        let item = inline_slot_item(&row.control, needle.as_deref(), slot)?;
        if item.pending {
            return None;
        }
        Some((item, inline_behavior(&self.root().rows, row_index, item)))
    }

    pub(super) fn inline_enter_hint(&self, row_index: usize) -> Option<Word> {
        let (_, behavior) = self.selected_inline_item(row_index)?;
        behavior.hint()
    }

    pub(super) fn activate_inline_item(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let Some((item, behavior)) = self.selected_inline_item(row_index) else {
            return;
        };
        let item_id = item.id.clone();
        match behavior {
            InlineBehavior::Open | InlineBehavior::Feature(_) => {
                self.open_item_card(row_index, &item_id, cx)
            }
            InlineBehavior::Toggle(on) => self.dispatch_inline_toggle(row_index, &item_id, !on, cx),
            InlineBehavior::ReadOnly => {}
        }
    }

    pub(super) fn flip_inline_item(
        &mut self,
        row_index: usize,
        item_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(RowControl::List { actions, items, .. }) =
            self.root().rows.get(row_index).map(|row| &row.control)
        else {
            return;
        };
        let Some(spec) = actions.row_toggle.as_ref() else {
            return;
        };
        let Some(item) = items.iter().find(|item| item.id == item_id) else {
            return;
        };
        let on = resolve_row_toggle(spec, &item.data).on;
        self.dispatch_inline_toggle(row_index, item_id, !on, cx);
    }

    fn selected_card_toggle(&self) -> Option<(usize, &ListItem, InlineBehavior)> {
        let level = self.level();
        if !level.list_card {
            return None;
        }
        let origin_row = level.origin_row?;
        let slot = level.selected.checked_sub(self.list_card_offset())?;
        let (item, behavior) = card_toggle_item(&self.root().rows, origin_row, slot)?;
        Some((origin_row, item, behavior))
    }

    pub(super) fn toggle_card_item(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((origin_row, item, behavior)) = self.selected_card_toggle() else {
            return false;
        };
        if item.pending {
            return true;
        }
        let InlineBehavior::Toggle(on) = behavior else {
            return false;
        };
        let item_id = item.id.clone();
        self.dispatch_inline_toggle(origin_row, &item_id, !on, cx);
        true
    }

    pub(super) fn inline_behavior_end(
        &self,
        line: SettingsRow,
        behavior: InlineBehavior,
        art: Option<ChoiceArt>,
        ground: RowGround,
        switch_id: impl Into<ElementId>,
        on_switch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> SettingsRow {
        match behavior {
            InlineBehavior::Feature(on) => line.child(
                SettingsFeature::new(on, art, ground, self.kit).on_toggle(switch_id, on_switch),
            ),
            InlineBehavior::Toggle(on) => line
                .children(
                    art.map(|art| SettingsWell::new(art, ground, self.kit).into_any_element()),
                )
                .child(self.render_toggle_value(on, ground)),
            InlineBehavior::Open | InlineBehavior::ReadOnly => line.children(
                art.map(|art| SettingsWell::new(art, ground, self.kit).into_any_element()),
            ),
        }
    }

    pub(super) fn render_inline_lines(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let row = &self.level_rows()[index];
        let needle = self.filter_needle();
        let indices = inline_item_indices(&row.control, needle.as_deref());
        let RowControl::List { actions, items, .. } = &row.control else {
            return Vec::new();
        };
        if indices.is_empty() {
            return vec![div()
                .id(("settings-inline-empty", index))
                .flex()
                .flex_row()
                .items_center()
                .w_full()
                .h(px(qol_theme::HEIGHT_SETTING_ROW))
                .px(px(qol_theme::SPACE_INSET))
                .child(settings_description(
                    inline_empty_text(&row.control),
                    RowGround::Pane,
                    self.kit,
                ))
                .into_any_element()];
        }
        let current = self.inline_slot(index);
        let focused = self.body_has_focus();
        indices
            .iter()
            .enumerate()
            .map(|(slot, item_index)| {
                let item = &items[*item_index];
                let selected = index == self.level().selected && slot == current;
                let ground = RowGround::of(selected, focused);
                let behavior = inline_behavior(&self.root().rows, index, item);
                let value = item
                    .error
                    .clone()
                    .or_else(|| item.badge.clone())
                    .unwrap_or_default();
                let tone = if item.error.is_some() {
                    SettingsValueTone::Danger
                } else {
                    value_tone(item.effective_badge_tone())
                };
                let swatch = actions.swatch.as_deref().and_then(|template| {
                    parsed_color(&interpolate_row_template(template, &item.data))
                });
                let key = index * INLINE_ID_STRIDE + slot;
                let tag = (!value.is_empty()).then(|| settings_tag(value, tone, ground, self.kit));
                let label_group = settings_tagged_label_group(
                    item.label.clone(),
                    tag,
                    item.subtitle.clone().map(SharedString::from),
                    ground,
                    self.kit,
                );
                let art = inline_item_art(item);
                let lit = !matches!(
                    behavior,
                    InlineBehavior::Toggle(false) | InlineBehavior::Feature(false)
                );
                let mut line = SettingsRow::setting(("settings-inline-item", key), self.kit)
                    .selected(selected, focused)
                    .opens(behavior == InlineBehavior::Open)
                    .only_selects(behavior == InlineBehavior::ReadOnly)
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !event.standard_click() {
                            return;
                        }
                        this.set_inline_slot(index, slot);
                        this.click_row(index, window, cx);
                        this.sync_scroll();
                    }));
                if let Some(color) = swatch {
                    line = line.child(settings_swatch_tile(color, lit, self.kit));
                }
                line = line.child(label_group);
                if item.pending {
                    line = line.child(settings_action_spinner(
                        ("settings-inline-spinner", key),
                        self.kit,
                    ));
                }
                let item_id = item.id.clone();
                line = self.inline_behavior_end(
                    line,
                    behavior,
                    art,
                    ground,
                    ("settings-inline-switch", key),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.level_mut().selected = index;
                        this.set_inline_slot(index, slot);
                        this.take_pointer_keys();
                        this.flip_inline_item(index, &item_id, cx);
                        cx.notify();
                    }),
                );
                line.into_any_element()
            })
            .collect()
    }

    fn dispatch_inline_toggle(
        &mut self,
        row_index: usize,
        item_id: &str,
        turn_on: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = toggle_question(&self.root().rows, row_index, item_id, turn_on) {
            self.pending_toggle = Some(PendingToggle {
                prompt,
                row_index,
                item_id: item_id.to_string(),
                turn_on,
            });
            cx.notify();
            return;
        }
        self.run_inline_toggle(row_index, item_id, turn_on, cx);
    }

    pub(super) fn answer_pending_toggle(
        &mut self,
        answer: ConfirmationAnswer,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_toggle.take() else {
            return;
        };
        if answer == ConfirmationAnswer::Confirm {
            self.run_inline_toggle(pending.row_index, &pending.item_id, pending.turn_on, cx);
        }
        cx.notify();
    }

    fn run_inline_toggle(
        &mut self,
        row_index: usize,
        item_id: &str,
        turn_on: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self
            .root_source_for(row_index)
            .map(|source| source.runtime.clone())
        else {
            return;
        };
        let Some(RowControl::List { actions, items, .. }) = self
            .root_mut()
            .rows
            .get_mut(row_index)
            .map(|row| &mut row.control)
        else {
            return;
        };
        let Some(spec) = actions.row_toggle.clone() else {
            return;
        };
        let Some(item) = items.iter_mut().find(|item| item.id == item_id) else {
            return;
        };
        let toggle = resolve_row_toggle(&spec, &item.data);
        if toggle.on == turn_on {
            return;
        }
        let action = if turn_on {
            toggle.turn_on
        } else {
            toggle.turn_off
        };
        let Some(action) = begin_list_item_action(item, action) else {
            return;
        };
        let item_id = item.id.clone();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let result = async_cx
                    .background_spawn(
                        async move { runtime.run_action(&action.action, action.input) },
                    )
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    if let Err(error) = result {
                        this.set_list_action_error(row_index, &item_id, error);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn switch_target(&self) -> Option<SwitchTarget> {
        let level = self.level();
        if level.list_item.is_some() {
            let row = level.rows.get(level.selected)?;
            if row.variant.as_deref() == Some(ITEM_ROW_MEMBER) {
                return Some(SwitchTarget::Member);
            }
            return (item_control_index(row).is_some()
                && matches!(row.control, RowControl::Toggle(_)))
            .then_some(SwitchTarget::Control);
        }
        if level.list_card {
            let (row, item, _) = self.selected_card_toggle()?;
            return (!item.pending).then(|| SwitchTarget::Inline {
                row,
                item_id: item.id.clone(),
            });
        }
        if level.live_card
            || level.choose.is_some()
            || level.entries.is_some()
            || level.form.is_some()
            || level.display_layout.is_some()
        {
            return None;
        }
        let selected = level.selected;
        let row = self.level_rows().get(selected)?;
        match &row.control {
            RowControl::PageToggle(_)
            | RowControl::Subpage {
                switch: Some(_), ..
            } => Some(SwitchTarget::Page(selected)),
            RowControl::List { actions, .. } if actions.inline && actions.row_toggle.is_some() => {
                let needle = self.filter_needle();
                let item =
                    inline_slot_item(&row.control, needle.as_deref(), self.inline_slot(selected))?;
                (!item.pending).then(|| SwitchTarget::Inline {
                    row: selected,
                    item_id: item.id.clone(),
                })
            }
            RowControl::Page
            | RowControl::Subpage { .. }
            | RowControl::Toggle(_)
            | RowControl::Select { .. }
            | RowControl::MultiSelect { .. }
            | RowControl::Number { .. }
            | RowControl::Text(_)
            | RowControl::TextList(_)
            | RowControl::Color(_)
            | RowControl::Placement(_)
            | RowControl::Action { .. }
            | RowControl::Status { .. }
            | RowControl::QrCode { .. }
            | RowControl::List { .. }
            | RowControl::Gamepad { .. }
            | RowControl::DisplayLayout(_)
            | RowControl::ObjectArray(_)
            | RowControl::Unsupported { .. } => None,
        }
    }

    pub(super) fn turn_switch(&mut self, turn_on: bool, cx: &mut Context<Self>) {
        let Some(target) = self.switch_target() else {
            return;
        };
        let direction = if turn_on { 1.0 } else { -1.0 };
        if self.nav_guard.swallow(NavAxis::Horizontal, direction) {
            return;
        }
        match target {
            SwitchTarget::Page(row) => self.dispatch_page_switch(row, Some(turn_on), cx),
            SwitchTarget::Inline { row, item_id } => {
                self.dispatch_inline_toggle(row, &item_id, turn_on, cx)
            }
            SwitchTarget::Member => {
                self.flip_item_member(Some(turn_on), cx);
            }
            SwitchTarget::Control => {
                self.flip_item_control(Some(turn_on), cx);
            }
        }
    }

    pub(super) fn flip_item_control(
        &mut self,
        turn_on: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let selected = self.level().selected;
        let Some(row) = self.level_rows_mut().get_mut(selected) else {
            return false;
        };
        if item_control_index(row).is_none() {
            return false;
        }
        let RowControl::Toggle(on) = &mut row.control else {
            return false;
        };
        let target = turn_on.unwrap_or(!*on);
        if target == *on {
            return true;
        }
        *on = target;
        let Some(action) = row.action.clone() else {
            return true;
        };
        self.dispatch_row_action(selected, &action, serde_json::Value::Null, cx);
        cx.notify();
        true
    }

    pub(super) fn flip_item_member(
        &mut self,
        turn_on: Option<bool>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((origin_row, field, member)) = selected_member(&self.root().rows, self.level())
        else {
            return false;
        };
        let now = member_on(&self.root().rows, origin_row, &field, &member);
        let target = turn_on.unwrap_or(!now);
        if target == now {
            return true;
        }
        if !set_member(
            self.root_mut().rows.as_mut_slice(),
            origin_row,
            &field,
            &member,
            target,
        ) {
            return true;
        }
        self.persist();
        let (root, levels) = self.stack.split_at_mut(1);
        if let Some(level) = levels.last_mut() {
            item_card_sync(&root[0].rows, level);
        }
        self.height_revision += 1;
        cx.notify();
        true
    }

    pub(super) fn sync_inline_item_card(&mut self, query: &str, cx: &mut Context<Self>) -> bool {
        let front = self.stack.len() - 1;
        if front == 0 {
            return false;
        }
        let Some(card) = self.stack[front].list_item.as_ref() else {
            return false;
        };
        if self.stack[front - 1].list_card {
            return false;
        }
        let Some(RowControl::List {
            query: row_query, ..
        }) = self
            .root()
            .rows
            .get(card.origin_row)
            .map(|row| &row.control)
        else {
            return true;
        };
        if row_query != query {
            return true;
        }
        let (root, levels) = self.stack.split_at_mut(1);
        let close = item_card_sync(&root[0].rows, &mut levels[front - 1]);
        self.height_revision += 1;
        if close {
            self.pop_card(cx);
        }
        true
    }

    pub(super) fn switch_state(&self) -> Option<bool> {
        let level = self.level();
        match self.switch_target()? {
            SwitchTarget::Page(row) => self.page_switch_state(row),
            SwitchTarget::Inline { row, item_id } => inline_state(&self.root().rows, row, &item_id),
            SwitchTarget::Member => {
                let rows = &self.root().rows;
                let (origin_row, field, member) = selected_member(rows, level)?;
                Some(member_on(rows, origin_row, &field, &member))
            }
            SwitchTarget::Control => {
                let row = level.rows.get(level.selected)?;
                Some(matches!(row.control, RowControl::Toggle(true)))
            }
        }
    }

    fn page_switch_state(&self, row_index: usize) -> Option<bool> {
        let row = self.level_rows().get(row_index)?;
        if let RowControl::PageToggle(on) = &row.control {
            return Some(*on);
        }
        let RowControl::Subpage {
            switch: Some(switch),
            ..
        } = &row.control
        else {
            return None;
        };
        let ready = matches!(self.row_query_state(row_index), RowQueryState::Ready);
        page_switch_plan(switch, ready, None).map(|_| switch.active)
    }
}

fn inline_item_art(item: &ListItem) -> Option<ChoiceArt> {
    let picture = item.data.get("picture")?.as_str()?;
    qol_config::contract::is_picture_spec(picture).then(|| ChoiceArt::Picture(picture.to_string()))
}

#[cfg(test)]
mod tests {
    use super::super::super::components::ConfirmationAnswer;
    use super::super::super::rows::{
        apply_runtime_query, page_chain, rows_from_resolved, sections_from_resolved, ListItem,
        PageSwitch,
    };
    use super::super::super::SettingsDestination;
    use super::super::tests::{level, list_row};
    use super::{
        card_toggle_item, complete_page_switch, confirm_question, inline_behavior, page_level,
        row_is_selectable, toggle_question, InlineBehavior,
    };
    use super::{Row, RowControl, RowSection};
    use crate::word::Word;
    use qol_config::contract::{
        resolve_row_toggle, RowControlKind, RowControlSpec, RowToggleConfirmSpec, RowToggleSpec,
    };

    fn confirming_toggle(on: bool, off: bool) -> RowToggleSpec {
        let confirm = |title: &str| RowToggleConfirmSpec {
            title: title.into(),
            detail: "Detail for {name}.".into(),
            yes: "Do it".into(),
        };
        RowToggleSpec {
            action: "enable".into(),
            active_action: "disable".into(),
            active_when: "enabled".into(),
            input: None,
            confirm_on: on.then(|| confirm("Turn on {name}?")),
            confirm_off: off.then(|| confirm("Turn off {name}?")),
        }
    }

    fn section(rows: Vec<usize>) -> RowSection {
        RowSection {
            label: "Paired".into(),
            description: None,
            rows,
            source: 0,
            device_kind: None,
            page: Some("bluetooth_page".into()),
        }
    }

    fn item(id: &str) -> ListItem {
        ListItem {
            id: id.into(),
            label: id.into(),
            subtitle: None,
            accent: None,
            badge: None,
            badge_tone: None,
            data: serde_json::Value::Null,
            pending: false,
            error: None,
        }
    }

    #[test]
    fn a_page_level_shares_the_root_rows_and_holds_only_its_sections() {
        let sections = vec![section(vec![1, 2])];
        let child = page_level(
            3,
            SettingsDestination::from_static("Bluetooth"),
            sections.clone(),
            5,
        );
        assert!(child.is_page());
        assert!(child.rows.is_empty());
        assert_eq!(child.sections, sections);
        assert_eq!(child.row_bounds.len(), 5);
        assert_eq!(child.origin_row, Some(3));
        assert!(!level(0).is_page());
    }

    #[test]
    fn an_inline_list_is_selectable_only_while_it_has_items_to_show() {
        let mut row = list_row();
        let RowControl::List { actions, .. } = &mut row.control else {
            unreachable!();
        };
        actions.inline = true;
        assert!(!row_is_selectable(&row, None));
        let RowControl::List { items, .. } = &mut row.control else {
            unreachable!();
        };
        items.push(item("a"));
        assert!(row_is_selectable(&row, None));
        assert!(!row_is_selectable(&row, Some("zzz")));
        assert!(row_is_selectable(&list_row(), None));
    }

    #[test]
    fn an_inline_item_opens_only_when_it_has_something_to_show() {
        let mut row = list_row();
        let RowControl::List { actions, .. } = &mut row.control else {
            unreachable!();
        };
        actions.inline = true;
        let behavior = inline_behavior(std::slice::from_ref(&row), 0, &item("a"));
        assert_eq!(behavior, InlineBehavior::ReadOnly);
        assert_eq!(behavior.hint(), None);
        let RowControl::List { actions, .. } = &mut row.control else {
            unreachable!();
        };
        actions.row_toggle = Some(confirming_toggle(false, false));
        actions.controls.push(RowControlSpec {
            control: RowControlKind::Switch,
            label: "Light".into(),
            description: None,
            value_from: "on".into(),
            action: "toggle".into(),
            active_action: None,
            input: None,
            min: None,
            max: None,
            step: None,
            unit: None,
            variant: None,
        });
        let behavior = inline_behavior(&[row], 0, &item("a"));
        assert_eq!(behavior, InlineBehavior::Feature(false));
        assert_eq!(behavior.hint(), Some(Word::OPEN));
    }

    fn apps_rows() -> Vec<Row> {
        let contract = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/performance/qol-config.toml");
        let spec = qol_config::contract::parse_spec(&contract).expect("performance contract");
        let resolved = qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("performance config");
        let mut rows = rows_from_resolved(&resolved, 0);
        let payload = serde_json::json!({"items": [
            {"id": "a", "name": "First", "on": false},
            {"id": "b", "name": "Second", "on": true}
        ]});
        apply_runtime_query(&mut rows, 0, "apps", Ok(payload), &|_, _| false);
        rows
    }

    fn apps_index(rows: &[Row]) -> usize {
        rows.iter().position(|row| row.id == "apps").expect("apps")
    }

    #[test]
    fn screen_sharing_lists_its_apps_on_a_card_that_reaches_the_page() {
        let contract = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins/performance/qol-config.toml");
        let spec = qol_config::contract::parse_spec(&contract).expect("performance contract");
        let resolved = qol_config::normalized::resolve_config(&spec, &serde_json::json!({}))
            .expect("performance config");
        let rows = rows_from_resolved(&resolved, 0);
        let sections = sections_from_resolved(&resolved, &rows, 0);
        let index = |id: &str| rows.iter().position(|row| row.id == id).expect(id);
        let page = index("screen_sharing");
        assert!(page_chain(&rows, &sections, page).is_empty());
        for field in [index("apps"), index("offer_faster_paths")] {
            assert_eq!(page_chain(&rows, &sections, field), [page]);
        }
        let RowControl::List { actions, .. } = &rows[index("apps")].control else {
            panic!("expected apps list");
        };
        assert!(!actions.inline);
        assert!(actions.row_toggle.is_some());
    }

    #[test]
    fn a_list_card_row_shows_its_switch_state_and_says_flip() {
        let rows = apps_rows();
        let apps = apps_index(&rows);
        for (slot, id, on) in [(0, "a", false), (1, "b", true)] {
            let (item, behavior) = card_toggle_item(&rows, apps, slot).expect("app row");
            assert_eq!(item.id, id);
            assert_eq!(behavior, InlineBehavior::Toggle(on));
            assert_eq!(behavior.hint(), Some(Word::FLIP));
        }
        assert!(card_toggle_item(&rows, apps, 2).is_none());
        assert!(card_toggle_item(&rows, apps + 100, 0).is_none());
    }

    #[test]
    fn a_list_card_without_a_row_toggle_has_no_switch() {
        let mut row = list_row();
        let RowControl::List { items, .. } = &mut row.control else {
            unreachable!();
        };
        items.push(item("a"));
        assert!(card_toggle_item(&[row], 0, 0).is_none());
    }

    #[test]
    fn enter_on_an_off_app_asks_and_confirming_runs_the_turn_on_action() {
        let rows = apps_rows();
        let apps = apps_index(&rows);
        let mut question = toggle_question(&rows, apps, "a", true).expect("asks first");
        assert!(question.title.contains("First"));
        assert_eq!(question.action, "Turn on");
        assert_eq!(
            question.on_key("return", false),
            Some(ConfirmationAnswer::Confirm)
        );
        let RowControl::List { actions, items, .. } = &rows[apps].control else {
            panic!("expected apps list");
        };
        let spec = actions.row_toggle.as_ref().expect("app switch");
        let first = items.iter().find(|item| item.id == "a").expect("a");
        let toggle = resolve_row_toggle(spec, &first.data);
        assert!(!toggle.on);
        assert_eq!(toggle.turn_on.action, "turn_on");
        assert_eq!(toggle.turn_on.input, serde_json::json!({"app": "a"}));
    }

    #[test]
    fn enter_on_an_on_app_asks_to_turn_it_off() {
        let rows = apps_rows();
        let apps = apps_index(&rows);
        let question = toggle_question(&rows, apps, "b", false).expect("asks first");
        assert!(question.title.contains("Second"));
        assert_eq!(question.action, "Turn off");
    }

    #[test]
    fn right_on_an_off_app_asks_to_turn_on_and_left_does_nothing() {
        let rows = apps_rows();
        let apps = apps_index(&rows);
        assert!(toggle_question(&rows, apps, "a", true).is_some());
        assert!(toggle_question(&rows, apps, "a", false).is_none());
        assert!(toggle_question(&rows, apps, "b", true).is_none());
        assert!(toggle_question(&rows, apps, "b", false).is_some());
    }

    #[test]
    fn a_pending_app_asks_nothing() {
        let mut rows = apps_rows();
        let apps = apps_index(&rows);
        let RowControl::List { items, .. } = &mut rows[apps].control else {
            panic!("expected apps list");
        };
        items[0].pending = true;
        assert!(toggle_question(&rows, apps, "a", true).is_none());
    }

    #[test]
    fn a_list_card_item_with_an_item_card_opens_it_instead_of_flipping() {
        let mut row = list_row();
        let RowControl::List { actions, items, .. } = &mut row.control else {
            unreachable!();
        };
        actions.row_toggle = Some(confirming_toggle(false, false));
        actions.controls.push(RowControlSpec {
            control: RowControlKind::Switch,
            label: "Light".into(),
            description: None,
            value_from: "on".into(),
            action: "toggle".into(),
            active_action: None,
            input: None,
            min: None,
            max: None,
            step: None,
            unit: None,
            variant: None,
        });
        items.push(item("a"));
        let (_, behavior) = card_toggle_item(&[row], 0, 0).expect("row");
        assert_eq!(behavior, InlineBehavior::Feature(false));
        assert_eq!(behavior.hint(), Some(Word::OPEN));
        assert_ne!(behavior, InlineBehavior::Toggle(false));
    }

    #[test]
    fn weighted_offsets_count_every_line_of_an_inline_list() {
        let sections = vec![vec![0, 1, 2]];
        let weight = |index: usize| if index == 1 { 3 } else { 1 };
        let offset =
            |row: usize| super::super::body_child_offset_with(&sections, &[true], row, &weight);
        assert_eq!(offset(0), Some(1));
        assert_eq!(offset(1), Some(2));
        assert_eq!(offset(2), Some(5));
    }

    #[test]
    fn finishing_a_page_switch_clears_the_wait_and_keeps_the_failure() {
        let mut row = list_row();
        row.id = "bluetooth_page".into();
        row.control = RowControl::Subpage {
            status: None,
            switch: Some(Box::new(PageSwitch {
                action: "enable".into(),
                active_action: Some("disable".into()),
                active_query: "status".into(),
                active_value_from: None,
                active: false,
                pending: true,
                error: None,
            })),
        };
        let mut root = level(0);
        root.rows = vec![row];
        let mut stack = vec![root];
        complete_page_switch(&mut stack, 0, "bluetooth_page", Some("no adapter".into()));
        let RowControl::Subpage {
            switch: Some(switch),
            ..
        } = &stack[0].rows[0].control
        else {
            unreachable!();
        };
        assert!(!switch.pending);
        assert_eq!(switch.error.as_deref(), Some("no adapter"));
    }

    #[test]
    fn a_confirming_toggle_asks_the_question_of_the_direction_it_flips() {
        let row = serde_json::json!({ "name": "Zed", "enabled": false });
        let toggle = resolve_row_toggle(&confirming_toggle(true, true), &row);
        let on = confirm_question(&toggle, true).expect("question when turning on");
        assert_eq!(on.title, "Turn on Zed?");
        assert_eq!(on.detail, "Detail for Zed.");
        assert_eq!(on.action, "Do it");
        let off = confirm_question(&toggle, false).expect("question when turning off");
        assert_eq!(off.title, "Turn off Zed?");
    }

    #[test]
    fn a_toggle_without_a_confirm_for_the_direction_asks_nothing() {
        let row = serde_json::json!({ "name": "Zed", "enabled": false });
        let only_on = resolve_row_toggle(&confirming_toggle(true, false), &row);
        assert!(confirm_question(&only_on, true).is_some());
        assert!(confirm_question(&only_on, false).is_none());
        let plain = resolve_row_toggle(&confirming_toggle(false, false), &row);
        assert!(confirm_question(&plain, true).is_none());
        assert!(confirm_question(&plain, false).is_none());
    }
}
