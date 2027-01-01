use crate::word::{HintLabel, Word};
use std::cell::Cell;
use std::rc::Rc;

use gpui::*;
use qol_config::contract::{is_picture_spec, resolve_slider_action, ResolvedRowAction};

use super::super::components::{
    settings_action_spinner, settings_tag, settings_tagged_label_group, tile_art, ChoiceArt,
    FinderPickEnd, RowGround, SettingsFinderLead, SettingsFinderPick, SettingsRow,
    SettingsValueTone,
};
use super::super::rows::{
    begin_list_item_action, filtered_list_items, item_control_rows, list_item_actions,
    list_slider_value, member_on, primary_list_item_action, selected_list_item, ListActions,
    ListFinder, ListItem, ListSlider, Row, RowControl, RowSection, SliderHold, ITEM_ROW_DANGER,
    ITEM_ROW_MEMBER,
};
use super::super::SettingsDestination;
use super::card_slider::CardSlider;
use super::subpages::{card_toggle_item, inline_behavior, item_member_at, InlineBehavior};
use super::{Level, LevelHeader, ListItemCard, SettingsPanelView};
use crate::phantom_nav::NavAxis;
use crate::pictures::PictureContext;
use crate::search_mark::MarkState;
use crate::settings_panel::number_slider::numbers::round_to_step_precision;
use crate::status_indicator::StatusTone;

pub(super) const SLIDER_DISPATCH_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(30);
pub(super) const SLIDER_HOLD_DURATION: std::time::Duration = std::time::Duration::from_secs(10);
pub(super) const FINDER_LEAD_ROW: &str = "finder:lead";
const FINDER_GROUP_KEY: &str = "group";
const FINDER_SIGNAL_KEY: &str = "signal";
const FINDER_PICTURE_KEY: &str = "picture";
const FINDER_SIGNAL_BARS: u64 = 4;

pub(super) struct FinderBody {
    pub(super) summary: Option<(String, bool)>,
    pub(super) empty: FinderEmpty,
}

pub(super) enum FinderEmpty {
    Unmatched(String),
    Told(String, Option<String>),
}

impl SettingsPanelView {
    fn slider_rows(&mut self) -> &mut [Row] {
        if list_card_index(&self.stack).is_some() {
            self.root_mut().rows.as_mut_slice()
        } else {
            self.level_rows_mut()
        }
    }

    pub(super) fn finder(&self) -> Option<&ListFinder> {
        if !self.level().list_card {
            return None;
        }
        let origin_row = self.level().origin_row?;
        match &self.root().rows.get(origin_row)?.control {
            RowControl::List {
                finder: Some(finder),
                ..
            } => Some(finder),
            _ => None,
        }
    }

    pub(super) fn list_card_offset(&self) -> usize {
        usize::from(self.finder().is_some())
    }

    pub(super) fn sync_list_card(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.stack.len() <= 1 {
            return;
        }
        if self.sync_inline_item_card(query, cx) {
            return;
        }
        let front = self.stack.len() - 1;
        let Some(list_index) = list_card_index(&self.stack) else {
            return;
        };
        let Some(origin_row) = self.stack[list_index].origin_row else {
            return;
        };
        let Some(parent) = self.root().rows.get(origin_row) else {
            return;
        };
        let RowControl::List {
            query: row_query, ..
        } = &parent.control
        else {
            return;
        };
        if row_query.as_str() != query {
            return;
        }
        let (root, levels) = self.stack.split_at_mut(1);
        list_card_sync(&mut root[0].rows, &mut levels[list_index - 1]);
        let close = list_index < front && item_card_sync(&root[0].rows, &mut levels[front - 1]);
        self.height_revision += 1;
        if close {
            self.pop_card(cx);
        }
    }

    pub(super) fn slide_list_card(&mut self, direction: f64, cx: &mut Context<Self>) {
        if self.nav_guard.swallow(NavAxis::Horizontal, direction) {
            return;
        }
        self.step_card_list_slider(direction, cx);
    }

    pub(super) fn list_card_slides(&self) -> bool {
        if !self.level().list_card {
            return false;
        }
        let row = self
            .level()
            .origin_row
            .and_then(|origin_row| self.root().rows.get(origin_row));
        let Some(RowControl::List {
            actions,
            slider: Some(_),
            items,
            filter,
            ..
        }) = row.map(|row| &row.control)
        else {
            return false;
        };
        self.level()
            .selected
            .checked_sub(self.list_card_offset())
            .is_some_and(|slot| selected_list_item(actions, items, filter, slot).is_some())
    }

    pub(super) fn open_list_card_item(&mut self, cx: &mut Context<Self>) {
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        if self.finder().is_some() {
            match self.level().selected.checked_sub(1) {
                None => self.run_finder_lead(origin_row, cx),
                Some(slot) => self.run_finder_pick(origin_row, slot, cx),
            }
            return;
        }
        if self.toggle_card_item(cx) {
            return;
        }
        let slot = self.level().selected;
        let Some(item) = openable_item(&self.root().rows, origin_row, slot) else {
            return;
        };
        let item_id = item.id.clone();
        self.open_item_card(origin_row, &item_id, cx);
    }

    pub(super) fn open_item_card(
        &mut self,
        origin_row: usize,
        item_id: &str,
        cx: &mut Context<Self>,
    ) {
        let (label, description) = {
            let Some(parent) = self.root().rows.get(origin_row) else {
                return;
            };
            let RowControl::List { items, .. } = &parent.control else {
                return;
            };
            let Some(item) = items.iter().find(|item| item.id == item_id) else {
                return;
            };
            (item.label.clone(), item.subtitle.clone())
        };
        let Some(destination) = self.card_destination(&label, cx) else {
            return;
        };
        let child = {
            let Some(parent) = self.root().rows.get(origin_row) else {
                return;
            };
            let RowControl::List { items, .. } = &parent.control else {
                return;
            };
            let Some(item) = items.iter().find(|item| item.id == item_id) else {
                return;
            };
            let Some(child) = list_item_card_level(
                origin_row,
                item_id,
                &label,
                description,
                destination.clone(),
                &self.root().rows,
                item,
            ) else {
                return;
            };
            child
        };
        self.push_card(destination, child);
        self.sync_scroll();
    }

    fn run_finder_lead(&mut self, origin_row: usize, cx: &mut Context<Self>) {
        let Some(runtime) = self
            .root_source_for(origin_row)
            .map(|source| source.runtime.clone())
        else {
            return;
        };
        let Some(row) = self.root_mut().rows.get_mut(origin_row) else {
            return;
        };
        let source = row.source;
        let RowControl::List {
            query,
            finder: Some(finder),
            ..
        } = &mut row.control
        else {
            return;
        };
        if finder.pending {
            return;
        }
        let Some(action) = finder.actions().into_iter().next() else {
            return;
        };
        finder.pending = true;
        finder.error = None;
        let query = query.clone();
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let (result, refreshed) = async_cx
                    .background_spawn(async move {
                        let result = runtime.run_action(&action.action, action.input);
                        let refreshed = result.is_ok().then(|| runtime.query(&query));
                        (result, refreshed.map(|refreshed| (query, refreshed)))
                    })
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    if let Some(RowControl::List {
                        finder: Some(finder),
                        ..
                    }) = this
                        .root_mut()
                        .rows
                        .get_mut(origin_row)
                        .map(|row| &mut row.control)
                    {
                        finder.pending = false;
                        finder.error = result.err();
                    }
                    if let Some((query, refreshed)) = refreshed {
                        this.apply_query(source, &query, refreshed, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_finder_pick(&mut self, origin_row: usize, slot: usize, cx: &mut Context<Self>) {
        let Some(RowControl::List {
            actions,
            items,
            filter,
            ..
        }) = self.root().rows.get(origin_row).map(|row| &row.control)
        else {
            return;
        };
        let Some(item) = selected_list_item(actions, items, filter, slot) else {
            return;
        };
        if item.pending {
            return;
        }
        let Some(action) = primary_list_item_action(actions, item) else {
            return;
        };
        let item_id = item.id.clone();
        match action.open.clone() {
            Some(field) => self.open_list_target(origin_row, &field, &item_id, cx),
            None => self.dispatch_resolved_list_action(origin_row, &item_id, action, cx),
        }
    }

    fn open_list_target(
        &mut self,
        origin_row: usize,
        field: &str,
        item_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = list_target(&self.root().rows, origin_row, field) else {
            return;
        };
        let slot = match &self.root().rows[target].control {
            RowControl::List {
                actions,
                items,
                filter,
                ..
            } => filtered_list_items(actions, items, filter)
                .iter()
                .position(|index| items[*index].id == item_id)
                .unwrap_or(0),
            _ => return,
        };
        let detached = matches!(
            &self.root().rows[target].control,
            RowControl::List { actions, .. } if actions.detached
        );
        self.drop_slider_press();
        self.closing = false;
        if !detached {
            self.stack.truncate(1);
            self.card_marks.clear();
            self.filter_open = false;
            self.filter.clear();
            self.root_mut().selected = target;
        }
        if let RowControl::List { list, .. } = &mut self.root_mut().rows[target].control {
            list.selected = slot;
        }
        self.open_list_card(target, cx);
        cx.notify();
    }

    pub(super) fn finder_enter_hint(&self) -> Option<HintLabel> {
        let finder = self.finder()?;
        let Some(slot) = self.level().selected.checked_sub(1) else {
            if finder.pending {
                return None;
            }
            return finder
                .actions()
                .into_iter()
                .next()
                .map(|action| HintLabel::from_plugin(&action.label));
        };
        let origin_row = self.level().origin_row?;
        let RowControl::List {
            actions,
            items,
            filter,
            ..
        } = &self.root().rows.get(origin_row)?.control
        else {
            return None;
        };
        let item = selected_list_item(actions, items, filter, slot)?;
        if item.pending {
            return None;
        }
        let action = primary_list_item_action(actions, item)?;
        let Some(field) = action.open.as_deref() else {
            return Some(HintLabel::from_plugin(&action.label));
        };
        let rows = &self.root().rows;
        let target = rows[list_target(rows, origin_row, field)?]
            .label
            .to_lowercase();
        Some(HintLabel::from_plugin(&action.label).within(&target))
    }

    pub(super) fn finder_body(&self) -> Option<FinderBody> {
        let finder = self.finder()?;
        let origin_row = self.level().origin_row?;
        let RowControl::List { items, .. } = &self.root().rows.get(origin_row)?.control else {
            return None;
        };
        let typed = self.filter.text().trim();
        let filtering = !typed.is_empty();
        let shown = self
            .current_visible_rows()
            .iter()
            .filter(|row| **row > 0)
            .count();
        let state = finder.state();
        let summary = if filtering && !items.is_empty() {
            Some((format!("matching \u{201c}{typed}\u{201d}"), false))
        } else {
            finder
                .summary
                .clone()
                .map(|summary| (summary, state == MarkState::Live))
        };
        let empty = if filtering && !items.is_empty() && shown == 0 {
            FinderEmpty::Unmatched(typed.to_string())
        } else {
            finder.empty.as_ref().map_or_else(
                || FinderEmpty::Told(finder.items_label.clone(), None),
                |empty| FinderEmpty::Told(empty.title.clone(), empty.detail.clone()),
            )
        };
        Some(FinderBody { summary, empty })
    }

    fn render_finder_row(
        &self,
        finder: &ListFinder,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.level().selected;
        let focused = self.body_has_focus();
        let click = cx.listener(move |this, event: &ClickEvent, _, cx| {
            if !event.standard_click() {
                return;
            }
            this.level_mut().selected = index;
            this.open_list_card_item(cx);
            cx.notify();
        });
        let Some(slot) = index.checked_sub(1) else {
            return SettingsFinderLead::new(
                "settings-finder-lead",
                finder.label(),
                finder.state(),
                self.kit,
                click,
            )
            .subtitle(finder.subtitle().map(SharedString::from))
            .selected(selected, focused)
            .into_any_element();
        };
        let Some(RowControl::List {
            actions,
            items,
            filter,
            ..
        }) = self
            .level()
            .origin_row
            .and_then(|origin_row| self.root().rows.get(origin_row))
            .map(|row| &row.control)
        else {
            return div()
                .id(("settings-finder-empty", index))
                .into_any_element();
        };
        let Some(item) = selected_list_item(actions, items, filter, slot) else {
            return div()
                .id(("settings-finder-empty", index))
                .into_any_element();
        };
        let context = PictureContext::for_accent(
            qol_theme::runtime_theme().mode,
            qol_theme::runtime_accent_key(),
        );
        let signal = item
            .data
            .get(FINDER_SIGNAL_KEY)
            .and_then(serde_json::Value::as_u64)
            .map(|level| level.min(FINDER_SIGNAL_BARS) as u8)
            .filter(|level| *level > 0);
        SettingsFinderPick::new(
            ("settings-finder-pick", index),
            item.label.clone(),
            finder_art(actions, item),
            context,
            self.kit,
            click,
        )
        .subtitle(item.subtitle.clone().map(SharedString::from))
        .end(finder_pick_end(actions, item, selected && focused))
        .signal(signal)
        .under(self.finder_group_start(index).map(SharedString::from))
        .selected(selected, focused)
        .into_any_element()
    }

    fn finder_group_start(&self, index: usize) -> Option<String> {
        let origin_row = self.level().origin_row?;
        let RowControl::List {
            actions,
            items,
            filter,
            ..
        } = &self.root().rows.get(origin_row)?.control
        else {
            return None;
        };
        let group_of = |row: usize| {
            selected_list_item(actions, items, filter, row.checked_sub(1)?)
                .and_then(finder_item_group)
        };
        let group = group_of(index)?;
        let previous = self
            .current_visible_rows()
            .into_iter()
            .rfind(|row| *row > 0 && *row < index)
            .and_then(group_of);
        (previous.as_deref() != Some(group.as_str())).then_some(group)
    }

    fn dispatch_resolved_list_action(
        &mut self,
        row_index: usize,
        item_id: &str,
        action: ResolvedRowAction,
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
        let Some(item) = items.iter_mut().find(|item| item.id == item_id) else {
            return;
        };
        if !list_item_actions(actions, item).contains(&action) {
            return;
        }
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

    pub(super) fn run_item_card_action(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.level().list_item.as_ref() else {
            return;
        };
        let origin_row = card.origin_row;
        let item_id = card.item_id.clone();
        let selected = self.level().selected;
        if self
            .level_rows()
            .get(selected)
            .is_some_and(|row| row.variant.as_deref() == Some(ITEM_ROW_MEMBER))
        {
            self.flip_item_member(None, cx);
            return;
        }
        let Some((item, action)) = item_action_at(&self.root().rows, self.level(), selected) else {
            return;
        };
        let pending = item.pending;
        if let Some(field) = action.open.clone() {
            self.open_list_target(origin_row, &field, &item_id, cx);
            return;
        }
        if pending {
            return;
        }
        self.dispatch_resolved_list_action(origin_row, &item_id, action, cx);
        self.pop_card(cx);
    }

    pub(super) fn set_list_action_error(&mut self, row_index: usize, item_id: &str, error: String) {
        let Some(RowControl::List { items, .. }) = self
            .root_mut()
            .rows
            .get_mut(row_index)
            .map(|row| &mut row.control)
        else {
            return;
        };
        let Some(item) = items.iter_mut().find(|item| item.id == item_id) else {
            return;
        };
        item.pending = false;
        item.error = Some(error);
    }

    fn step_card_list_slider(&mut self, direction: f64, cx: &mut Context<Self>) {
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        let Some(slot) = self.level().selected.checked_sub(self.list_card_offset()) else {
            return;
        };
        let Some(RowControl::List {
            actions,
            slider,
            items,
            filter,
            ..
        }) = self
            .root_mut()
            .rows
            .get_mut(origin_row)
            .map(|row| &mut row.control)
        else {
            return;
        };
        let Some(slider) = slider else {
            return;
        };
        let Some(item) = selected_list_item(actions, items, filter, slot) else {
            return;
        };
        if step_list_slider(slider, item, direction) {
            let item_id = item.id.clone();
            self.schedule_slider_dispatch(origin_row, item_id, cx, |this, row, id, cx| {
                this.dispatch_list_slider(row, &id, cx)
            });
        }
    }

    fn set_list_slider_value(
        &mut self,
        row_index: usize,
        item_id: &str,
        value: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(RowControl::List { slider, items, .. }) = self
            .slider_rows()
            .get_mut(row_index)
            .map(|row| &mut row.control)
        else {
            return;
        };
        let Some(slider) = slider else {
            return;
        };
        let Some(item) = items.iter().find(|item| item.id == item_id) else {
            return;
        };
        if list_slider_value(&slider.spec, &slider.values, item) == value {
            return;
        }
        slider.values.insert(
            item_id.to_string(),
            SliderHold {
                value,
                dispatched: None,
                until: std::time::Instant::now() + SLIDER_HOLD_DURATION,
            },
        );
        self.schedule_slider_dispatch(row_index, item_id.to_string(), cx, |this, row, id, cx| {
            this.dispatch_list_slider(row, &id, cx)
        });
    }

    #[must_use]
    fn dispatch_list_slider(
        &mut self,
        row_index: usize,
        item_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let runtime = self
            .root_source_for(row_index)
            .map(|source| source.runtime.clone())?;
        self.slider_pending
            .remove(&(row_index, item_id.to_string()));
        let (action, item_id) =
            resolve_list_slider_dispatch(self.slider_rows(), row_index, item_id)?;
        Some(cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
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
                        super::super::rows::clear_slider_hold(
                            this.slider_rows(),
                            row_index,
                            &item_id,
                        );
                    }
                    cx.notify();
                });
            }
        }))
    }

    pub(super) fn open_list_card(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let (label, config_key, source, description) = match self.root().rows.get(row_index) {
            Some(row) => (
                row.label.clone(),
                row.config_key.clone(),
                row.source,
                self.sources[row.source]
                    .copy
                    .get(&row.id)
                    .and_then(|copy| copy.card_description.clone()),
            ),
            None => return,
        };
        let Some(destination) = self.card_destination(&label, cx) else {
            return;
        };
        let Some(row) = self.root().rows.get(row_index) else {
            return;
        };
        let RowControl::List {
            actions,
            items,
            filter,
            list,
            finder,
            ..
        } = &row.control
        else {
            return;
        };
        let child = list_card_level(
            ListCardOrigin {
                label: &label,
                config_key: &config_key,
                source,
                row: row_index,
            },
            ListCardBody {
                actions,
                items,
                filter,
                finder: finder.as_deref(),
            },
            list.selected,
            destination.clone(),
            description,
        );
        self.push_card(destination, child);
        self.sync_scroll();
    }

    fn render_list_slider_element(
        &self,
        row_index: usize,
        cell: ListSliderCell<'_>,
        row: RowGround,
        cx: &mut Context<Self>,
    ) -> Div {
        let ListSliderCell {
            slot,
            slider,
            item,
            value,
        } = cell;
        let item_id = item.id.clone();
        self.render_card_slider(
            CardSlider {
                key: (row_index, item_id.clone()),
                value,
                min: slider.spec.min,
                max: slider.spec.max,
                step: slider.spec.step,
                row,
            },
            move |panel: &mut SettingsPanelView| {
                panel.level_mut().selected = slot;
                panel.take_pointer_keys();
            },
            move |panel: &mut SettingsPanelView,
                  value: f64,
                  cx: &mut Context<SettingsPanelView>| {
                panel.set_list_slider_value(row_index, &item_id, value, cx);
            },
            cx,
        )
    }

    pub(super) fn render_list_card_item(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        if let Some(finder) = self.finder() {
            return self.render_finder_row(finder, index, cx);
        }
        let Some(origin_row) = self.level().origin_row else {
            return div()
                .id(("settings-list-card-empty", index))
                .into_any_element();
        };
        let Some(RowControl::List {
            actions,
            slider,
            items,
            filter,
            ..
        }) = self.root().rows.get(origin_row).map(|row| &row.control)
        else {
            return div()
                .id(("settings-list-card-empty", index))
                .into_any_element();
        };
        let Some(item) = selected_list_item(actions, items, filter, index) else {
            return div()
                .id(("settings-list-card-empty", index))
                .into_any_element();
        };
        let selected = index == self.level().selected;
        let row = RowGround::of(selected, self.body_has_focus());
        let word = list_item_value_text(item);
        let tag = (!word.is_empty())
            .then(|| settings_tag(word, list_card_word_tone(item), row, self.kit));
        let behavior = inline_behavior(&self.root().rows, origin_row, item);
        let mut line = SettingsRow::rule(("settings-list-card-item", index), self.kit)
            .selected(selected, self.body_has_focus())
            .opens(behavior == InlineBehavior::Open)
            .only_selects(list_item_word(&self.root().rows, origin_row, index).is_none())
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                this.level_mut().selected = index;
                this.open_list_card_item(cx);
                cx.notify();
            }))
            .child(settings_tagged_label_group(
                item.label.clone(),
                tag,
                None,
                row,
                self.kit,
            ));
        if item.pending {
            line = line.child(settings_action_spinner(
                ("settings-list-card-spinner", index),
                self.kit,
            ));
        }
        let item_id = item.id.clone();
        line = self.inline_behavior_end(
            line,
            behavior,
            None,
            row,
            ("settings-list-card-switch", index),
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.level_mut().selected = index;
                this.take_pointer_keys();
                this.flip_inline_item(origin_row, &item_id, cx);
                cx.notify();
            }),
        );
        if let Some((slider, value)) = slider.as_deref().and_then(|slider| {
            list_card_slider_value(slider, actions, items, filter, index)
                .map(|value| (slider, value))
        }) {
            let cell = ListSliderCell {
                slot: index,
                slider,
                item,
                value,
            };
            line = line.child(self.render_list_slider_element(origin_row, cell, row, cx));
        }
        line.into_any_element()
    }
}

fn finder_art(actions: &ListActions, item: &ListItem) -> ChoiceArt {
    let own = item
        .data
        .get(FINDER_PICTURE_KEY)
        .and_then(serde_json::Value::as_str)
        .filter(|picture| is_picture_spec(picture));
    let picture = own.or(actions.picture.as_deref());
    ChoiceArt::Picture(picture.map_or_else(|| tile_art(&item.label), str::to_string))
}

fn list_card_word_tone(item: &ListItem) -> SettingsValueTone {
    if item.error.is_some() {
        return SettingsValueTone::Danger;
    }
    if item.badge.is_some() {
        return value_tone(item.effective_badge_tone());
    }
    SettingsValueTone::Normal
}

fn finder_item_group(item: &ListItem) -> Option<String> {
    item.data
        .get(FINDER_GROUP_KEY)
        .and_then(serde_json::Value::as_str)
        .filter(|group| !group.is_empty())
        .map(str::to_string)
}

fn finder_pick_end(actions: &ListActions, item: &ListItem, band: bool) -> FinderPickEnd {
    let badge = item.badge.clone().unwrap_or_default();
    if band {
        if item.pending {
            return FinderPickEnd::Action {
                text: badge.into(),
                working: true,
            };
        }
        if let Some(action) = primary_list_item_action(actions, item) {
            return FinderPickEnd::Action {
                text: action.label.into(),
                working: false,
            };
        }
    }
    if badge.is_empty() && !item.pending {
        return FinderPickEnd::None;
    }
    FinderPickEnd::Word {
        text: badge.into(),
        tone: value_tone(item.effective_badge_tone()),
        working: item.pending,
    }
}

pub(super) fn value_tone(tone: StatusTone) -> SettingsValueTone {
    match tone {
        StatusTone::Success => SettingsValueTone::Success,
        StatusTone::Danger => SettingsValueTone::Danger,
        StatusTone::Warning => SettingsValueTone::Attention,
        StatusTone::Accent | StatusTone::Muted => SettingsValueTone::Normal,
    }
}

pub(super) fn stepped_slider_value(
    current: f64,
    direction: f64,
    min: f64,
    max: f64,
    step: f64,
) -> f64 {
    let next = round_to_step_precision(current + direction * step, step);
    next.clamp(min, max)
}

fn step_list_slider(slider: &mut ListSlider, item: &ListItem, direction: f64) -> bool {
    let current = list_slider_value(&slider.spec, &slider.values, item);
    let next = stepped_slider_value(
        current,
        direction,
        slider.spec.min,
        slider.spec.max,
        slider.spec.step,
    );
    if next == current {
        return false;
    }
    slider.values.insert(
        item.id.clone(),
        SliderHold {
            value: next,
            dispatched: None,
            until: std::time::Instant::now() + SLIDER_HOLD_DURATION,
        },
    );
    true
}

fn list_card_slider_value(
    slider: &ListSlider,
    actions: &ListActions,
    items: &[ListItem],
    filter: &str,
    slot: usize,
) -> Option<f64> {
    let item = selected_list_item(actions, items, filter, slot)?;
    Some(list_slider_value(&slider.spec, &slider.values, item))
}

fn resolve_list_slider_dispatch(
    rows: &mut [Row],
    row_index: usize,
    item_id: &str,
) -> Option<(ResolvedRowAction, String)> {
    let RowControl::List { slider, items, .. } =
        rows.get_mut(row_index).map(|row| &mut row.control)?
    else {
        return None;
    };
    let slider = slider.as_mut()?;
    let item = items.iter().find(|item| item.id == item_id)?;
    let value = list_slider_value(&slider.spec, &slider.values, item);
    if let Some(hold) = slider.values.get_mut(item_id) {
        hold.dispatched = Some(value);
    }
    Some((
        resolve_slider_action(&slider.spec, &item.data, value),
        item.id.clone(),
    ))
}

fn list_item_value_text(item: &ListItem) -> String {
    item.error
        .clone()
        .or_else(|| item.badge.clone())
        .or_else(|| item.subtitle.clone())
        .unwrap_or_default()
}

fn list_card_child_rows(
    _label: &str,
    key: &str,
    source: usize,
    items: &[ListItem],
    visible: &[usize],
) -> Vec<Row> {
    visible
        .iter()
        .map(|item_index| {
            let item = &items[*item_index];
            Row {
                id: item.id.clone(),
                section_id: None,
                section_label: None,
                label: item.label.clone(),
                description: None,
                placeholder: None,
                variant: None,
                config_key: key.to_string(),
                default: qol_config::contract::FieldDefault::String(String::new()),
                stream: None,
                action: None,
                visibility: None,
                source,
                control: RowControl::Text(list_item_value_text(item)),
            }
        })
        .collect()
}

struct ListSliderCell<'a> {
    slot: usize,
    slider: &'a ListSlider,
    item: &'a super::super::rows::ListItem,
    value: f64,
}

struct ListCardOrigin<'a> {
    label: &'a str,
    config_key: &'a str,
    source: usize,
    row: usize,
}

struct ListCardBody<'a> {
    actions: &'a ListActions,
    items: &'a [ListItem],
    filter: &'a str,
    finder: Option<&'a ListFinder>,
}

fn list_card_body(
    origin: &ListCardOrigin,
    body: ListCardBody,
    description: Option<String>,
) -> (Vec<Row>, Vec<RowSection>) {
    let visible = filtered_list_items(body.actions, body.items, body.filter);
    let mut rows = Vec::new();
    let mut sections = Vec::new();
    if let Some(finder) = body.finder {
        rows.push(finder_lead_row(origin.config_key, origin.source, finder));
        sections.push(RowSection {
            label: finder.lead.label.clone(),
            description: finder.description(),
            rows: vec![0],
            source: origin.source,
            device_kind: None,
            page: None,
        });
    }
    let offset = rows.len();
    rows.extend(list_card_child_rows(
        origin.label,
        origin.config_key,
        origin.source,
        body.items,
        &visible,
    ));
    sections.push(RowSection {
        label: body
            .finder
            .map(|finder| finder.items_label.clone())
            .unwrap_or_else(|| origin.label.to_string()),
        description,
        rows: (offset..rows.len()).collect(),
        source: origin.source,
        device_kind: None,
        page: None,
    });
    (rows, sections)
}

fn finder_lead_row(key: &str, source: usize, finder: &ListFinder) -> Row {
    Row {
        id: FINDER_LEAD_ROW.to_string(),
        section_id: None,
        section_label: None,
        label: finder.label(),
        description: finder.subtitle(),
        placeholder: None,
        variant: None,
        config_key: key.to_string(),
        default: qol_config::contract::FieldDefault::String(String::new()),
        stream: None,
        action: None,
        visibility: None,
        source,
        control: RowControl::Text(String::new()),
    }
}

fn list_card_level(
    origin: ListCardOrigin,
    body: ListCardBody,
    selected_slot: usize,
    destination: SettingsDestination,
    description: Option<String>,
) -> Level {
    let finder = body.finder.is_some();
    let (rows, sections) = list_card_body(&origin, body, description);
    let row_bounds = (0..rows.len()).map(|_| Rc::new(Cell::new(None))).collect();
    let selected = if finder {
        0
    } else {
        selected_slot.min(rows.len().saturating_sub(1))
    };
    Level {
        rows,
        sections,
        selected,
        active_section: None,
        selected_section: 0,
        body_scroll: crate::scroll_list::SelectionScroll::new(),
        active_control: None,
        row_bounds,
        header: LevelHeader::Card(destination),
        origin_row: Some(origin.row),
        object_array: None,
        display_layout: None,
        list_card: true,
        live_card: false,
        choose: None,
        entries: None,
        form: None,
        question: None,
        list_item: None,
    }
}

fn openable_item(root_rows: &[Row], origin_row: usize, slot: usize) -> Option<&ListItem> {
    let RowControl::List {
        actions,
        items,
        filter,
        ..
    } = &root_rows.get(origin_row)?.control
    else {
        return None;
    };
    let item = selected_list_item(actions, items, filter, slot)?;
    let opens = !item_card_rows(root_rows, origin_row, item).is_empty();
    (opens && !item.pending).then_some(item)
}

pub(super) fn list_item_word(root_rows: &[Row], origin_row: usize, slot: usize) -> Option<Word> {
    if let Some((item, InlineBehavior::Toggle(_))) = card_toggle_item(root_rows, origin_row, slot) {
        return (!item.pending).then_some(Word::FLIP);
    }
    openable_item(root_rows, origin_row, slot).map(|_| Word::OPEN)
}

fn list_target(root_rows: &[Row], origin_row: usize, field: &str) -> Option<usize> {
    let source = root_rows.get(origin_row)?.source;
    root_rows
        .iter()
        .position(|row| row.source == source && row.id == field)
        .filter(|target| matches!(root_rows[*target].control, RowControl::List { .. }))
}

fn item_action_at<'a>(
    root_rows: &'a [Row],
    level: &Level,
    index: usize,
) -> Option<(&'a ListItem, ResolvedRowAction)> {
    let card = level.list_item.as_ref()?;
    let action_id = &level.rows.get(index)?.id;
    let RowControl::List { actions, items, .. } = &root_rows.get(card.origin_row)?.control else {
        return None;
    };
    let item = items.iter().find(|item| item.id == card.item_id)?;
    let action = list_item_actions(actions, item)
        .into_iter()
        .find(|action| item_action_row_id(action) == *action_id)?;
    Some((item, action))
}

pub(super) fn item_action_word(root_rows: &[Row], level: &Level, index: usize) -> Option<Word> {
    let card = level.list_item.as_ref()?;
    if level.rows.get(index)?.variant.as_deref() == Some(ITEM_ROW_MEMBER) {
        return item_member_at(root_rows, level, index).map(|_| Word::FLIP);
    }
    let (item, action) = item_action_at(root_rows, level, index)?;
    let runs = match action.open.as_deref() {
        Some(field) => list_target(root_rows, card.origin_row, field).is_some(),
        None => !item.pending,
    };
    runs.then_some(Word::RUN)
}

fn item_action_row_id(action: &ResolvedRowAction) -> String {
    match action.open.as_deref() {
        Some(field) => format!("open:{field}"),
        None => action.action.clone(),
    }
}

pub(super) fn item_member_row_id(field: &str, member: &str) -> String {
    format!("member:{field}:{member}")
}

pub(super) fn item_card_rows(root_rows: &[Row], origin_row: usize, item: &ListItem) -> Vec<Row> {
    let Some(list_row) = root_rows.get(origin_row) else {
        return Vec::new();
    };
    let RowControl::List {
        actions, item_card, ..
    } = &list_row.control
    else {
        return Vec::new();
    };
    let mut rows = item_control_rows(list_row, actions, item);
    let action_rows = list_item_actions(actions, item)
        .into_iter()
        .map(|action| {
            let member = action.member_of.clone().zip(action.member.clone());
            let (id, variant, control) = match member {
                Some((field, member)) => (
                    item_member_row_id(&field, &member),
                    Some(ITEM_ROW_MEMBER.to_string()),
                    RowControl::Toggle(member_on(root_rows, origin_row, &field, &member)),
                ),
                None => (
                    item_action_row_id(&action),
                    action.danger.then(|| ITEM_ROW_DANGER.to_string()),
                    RowControl::Text(String::new()),
                ),
            };
            Row {
                id,
                section_id: None,
                section_label: None,
                label: action.label,
                description: action.description,
                placeholder: None,
                variant,
                config_key: list_row.config_key.clone(),
                default: qol_config::contract::FieldDefault::String(String::new()),
                stream: None,
                action: None,
                visibility: None,
                source: list_row.source,
                control,
            }
        })
        .collect::<Vec<_>>();
    rows.extend(action_rows);
    rows.extend(
        item_card
            .as_deref()
            .and_then(|field| item_card_input_row(root_rows, field, &item.label)),
    );
    rows
}

/// The list's gamepad field, narrowed to the one pad this card is about.
fn item_card_input_row(root_rows: &[Row], field: &str, item_label: &str) -> Option<Row> {
    let row = root_rows.iter().find(|row| row.id == field)?;
    let RowControl::Gamepad { query, monitor } = &row.control else {
        return None;
    };
    Some(Row {
        id: row.id.clone(),
        section_id: None,
        section_label: None,
        label: row.label.clone(),
        description: row.description.clone(),
        placeholder: None,
        variant: None,
        config_key: row.config_key.clone(),
        default: row.default.clone(),
        stream: None,
        action: None,
        visibility: None,
        source: row.source,
        control: RowControl::Gamepad {
            query: query.clone(),
            monitor: monitor.scoped_to(item_label),
        },
    })
}

pub(super) fn item_card_input_sync(root_rows: &[Row], level: &mut Level, query: &str) -> bool {
    let Some(card) = level.list_item.as_ref() else {
        return false;
    };
    let Some(RowControl::List { items, .. }) =
        root_rows.get(card.origin_row).map(|row| &row.control)
    else {
        return false;
    };
    let Some(item) = items.iter().find(|item| item.id == card.item_id) else {
        return false;
    };
    let mut changed = false;
    for row in &mut level.rows {
        let RowControl::Gamepad {
            query: row_query, ..
        } = &row.control
        else {
            continue;
        };
        if row_query != query {
            continue;
        }
        if let Some(fresh) = item_card_input_row(root_rows, &row.id, &item.label) {
            row.control = fresh.control;
            changed = true;
        }
    }
    changed
}

fn list_item_card_level(
    origin_row: usize,
    item_id: &str,
    label: &str,
    description: Option<String>,
    destination: SettingsDestination,
    root_rows: &[Row],
    item: &ListItem,
) -> Option<Level> {
    let row = root_rows.get(origin_row)?;
    let rows = item_card_rows(root_rows, origin_row, item);
    let section = RowSection {
        label: label.to_string(),
        description,
        rows: (0..rows.len()).collect(),
        source: row.source,
        device_kind: None,
        page: None,
    };
    let row_bounds = (0..rows.len()).map(|_| Rc::new(Cell::new(None))).collect();
    Some(Level {
        rows,
        sections: vec![section],
        selected: 0,
        active_section: None,
        selected_section: 0,
        body_scroll: crate::scroll_list::SelectionScroll::new(),
        active_control: None,
        row_bounds,
        header: LevelHeader::Card(destination),
        origin_row: Some(origin_row),
        object_array: None,
        display_layout: None,
        list_card: false,
        live_card: false,
        choose: None,
        entries: None,
        form: None,
        question: None,
        list_item: Some(ListItemCard {
            origin_row,
            item_id: item_id.to_string(),
        }),
    })
}

pub(super) fn list_card_activity<'a>(level: &Level, root_rows: &'a [Row]) -> Option<&'a str> {
    if !level.list_card {
        return None;
    }
    let row = root_rows.get(level.origin_row?)?;
    let RowControl::List {
        active_query: Some(_),
        active_label,
        active: true,
        finder: None,
        ..
    } = &row.control
    else {
        return None;
    };
    Some(active_label.as_deref().unwrap_or("Live"))
}

fn list_card_index(stack: &[Level]) -> Option<usize> {
    let front = stack.len().checked_sub(1)?;
    if stack[front].list_card {
        return Some(front);
    }
    let list = front.checked_sub(1)?;
    (stack[front].list_item.is_some() && stack[list].list_card).then_some(list)
}

pub(super) fn item_card_sync(root_rows: &[Row], level: &mut Level) -> bool {
    let Some(card) = level.list_item.as_ref() else {
        return false;
    };
    let origin_row = card.origin_row;
    let item_id = card.item_id.clone();
    let selected_id = level.rows.get(level.selected).map(|row| row.id.clone());
    let Some(row) = root_rows.get(origin_row) else {
        return true;
    };
    let RowControl::List { items, .. } = &row.control else {
        return true;
    };
    let Some(item) = items.iter().find(|item| item.id == item_id) else {
        return true;
    };
    let rows = item_card_rows(root_rows, origin_row, item);
    if rows.is_empty() {
        return true;
    }
    let selected = selected_id
        .and_then(|id| rows.iter().position(|row| row.id == id))
        .unwrap_or(0);
    level.rows = rows;
    level.row_bounds = (0..level.rows.len())
        .map(|_| Rc::new(Cell::new(None)))
        .collect();
    level.selected = selected;
    false
}

fn list_card_sync(root_rows: &mut [Row], level: &mut Level) {
    let Some(origin_row) = level.origin_row else {
        return;
    };
    let selected = level.selected;
    let selected_id = level.rows.get(selected).map(|row| row.id.clone());
    let description = level
        .sections
        .last()
        .and_then(|section| section.description.clone());
    let (label, config_key, source) = {
        let Some(parent) = root_rows.get(origin_row) else {
            return;
        };
        (
            parent.label.clone(),
            parent.config_key.clone(),
            parent.source,
        )
    };
    let Some(RowControl::List {
        actions,
        items,
        filter,
        list,
        finder,
        ..
    }) = root_rows.get_mut(origin_row).map(|row| &mut row.control)
    else {
        return;
    };
    let offset = usize::from(finder.is_some());
    let visible = filtered_list_items(actions, items, filter);
    let visible_ids = visible
        .iter()
        .map(|slot| items[*slot].id.clone())
        .collect::<Vec<_>>();
    let last = (visible.len() + offset).saturating_sub(1);
    let next = match selected_id {
        Some(id) if offset > 0 && id == FINDER_LEAD_ROW => 0,
        Some(id) => visible_ids
            .iter()
            .position(|candidate| candidate == &id)
            .map(|slot| slot + offset)
            .unwrap_or_else(|| selected.min(last)),
        None => selected.min(last),
    };
    list.selected = next.saturating_sub(offset);
    list.sync(visible.len());
    let origin = ListCardOrigin {
        label: &label,
        config_key: &config_key,
        source,
        row: origin_row,
    };
    let (rows, sections) = list_card_body(
        &origin,
        ListCardBody {
            actions,
            items,
            filter,
            finder: finder.as_deref(),
        },
        description,
    );
    level.rows = rows;
    level.sections = sections;
    level.row_bounds = (0..level.rows.len())
        .map(|_| Rc::new(Cell::new(None)))
        .collect();
    level.selected = next;
}

#[cfg(test)]
mod tests {
    use super::super::super::rows::{
        list_slider_value, member_on, selected_list_item, set_member, MemberStore, Row, RowControl,
        SliderHold, ITEM_ROW_DANGER, ITEM_ROW_MEMBER,
    };
    use super::super::super::SettingsDestination;
    use super::super::tests::{level, list_row};
    use super::super::Level;
    use super::{
        finder_art, item_card_input_sync, item_card_sync, list_card_slider_value,
        list_item_card_level, step_list_slider, stepped_slider_value, ListActions,
    };
    use crate::phantom_nav::{NavAxis, PhantomNavGuard};
    use crate::settings_panel::components::ChoiceArt;
    use crate::settings_panel::number_slider::numbers::slider_value_from_fraction;
    use crate::settings_panel::view::card_slider::range_percent;
    use crate::word::Word;
    use qol_config::contract::RowActionSpec;

    #[test]
    fn row_slider_steps_align_and_clamp_to_the_contract_range() {
        let cases = [
            (50.0, 1.0, 0.0, 100.0, 10.0, 60.0),
            (50.0, -1.0, 0.0, 100.0, 10.0, 40.0),
            (95.0, 1.0, 0.0, 100.0, 10.0, 100.0),
            (5.0, -1.0, 0.0, 100.0, 10.0, 0.0),
            (0.0, -1.0, 0.0, 100.0, 10.0, 0.0),
            (0.25, 1.0, 0.0, 1.0, 0.1, 0.4),
            (0.99, 1.0, 0.0, 1.0, 0.1, 1.0),
        ];
        for (current, direction, min, max, step, expected) in cases {
            assert_eq!(
                stepped_slider_value(current, direction, min, max, step),
                expected,
                "current={current} direction={direction} range={min}..{max} step={step}"
            );
        }
    }

    #[test]
    fn row_slider_click_fractions_map_to_aligned_values_and_percents() {
        let value_cases = [
            (0.0, 100.0, 10.0, 0.5, 50.0),
            (0.0, 100.0, 10.0, 0.33, 30.0),
            (0.0, 100.0, 10.0, 0.67, 70.0),
            (0.0, 100.0, 10.0, 0.0, 0.0),
            (0.0, 100.0, 10.0, 1.0, 100.0),
            (5.0, 250.0, 5.0, 0.4, 105.0),
            (5.0, 250.0, 5.0, 0.0, 5.0),
        ];
        for (min, max, step, fraction, expected) in value_cases {
            assert_eq!(
                slider_value_from_fraction(min, max, step, fraction),
                expected,
                "min={min} max={max} step={step} fraction={fraction}"
            );
        }

        let percent_cases = [
            (0.0, 100.0, 42.0, "42"),
            (0.0, 100.0, 0.0, "0"),
            (0.0, 100.0, 100.0, "100"),
            (5.0, 250.0, 105.0, "41"),
            (5.0, 250.0, 5.0, "0"),
            (0.0, 1.0, 0.25, "25"),
        ];
        for (min, max, value, expected) in percent_cases {
            assert_eq!(
                range_percent(min, max, value),
                expected,
                "min={min} max={max} value={value}"
            );
        }
    }

    #[test]
    fn right_then_left_within_phantom_window_steps_slider_once() {
        let mut guard = PhantomNavGuard::new();
        let (min, max, step) = (0.0, 100.0, 10.0);
        let mut value = 50.0;

        assert!(!guard.swallow(NavAxis::Horizontal, 1.0));
        value = stepped_slider_value(value, 1.0, min, max, step);
        assert_eq!(value, 60.0);

        assert!(
            guard.swallow(NavAxis::Horizontal, -1.0),
            "a left arriving within the phantom window must be swallowed"
        );
        assert_eq!(
            value, 60.0,
            "the slider holds at one step after a real right and a phantom left"
        );
    }

    fn listed_row(items: Vec<super::super::super::rows::ListItem>) -> Row {
        let mut row = list_row();
        let RowControl::List { items: stored, .. } = &mut row.control else {
            unreachable!();
        };
        *stored = items;
        row
    }

    fn list_item(id: &str, name: &str) -> super::super::super::rows::ListItem {
        super::super::super::rows::ListItem {
            id: id.into(),
            label: name.into(),
            subtitle: None,
            accent: None,
            badge: None,
            badge_tone: None,
            data: serde_json::Value::Null,
            pending: false,
            error: None,
        }
    }

    fn hold(row: &mut Row) {
        let RowControl::List { items, .. } = &mut row.control else {
            unreachable!();
        };
        for item in items {
            item.pending = true;
        }
    }

    fn list_card_fixture() -> (Vec<Row>, Level) {
        let mut root = level(0);
        root.rows = vec![listed_row(vec![
            list_item("a", "Alpha"),
            list_item("b", "Beta"),
            list_item("c", "Gamma"),
        ])];
        let RowControl::List {
            actions,
            items,
            filter,
            list,
            ..
        } = &root.rows[0].control
        else {
            unreachable!();
        };
        let child = super::list_card_level(
            super::ListCardOrigin {
                label: "Devices",
                config_key: "devices",
                source: 0,
                row: 0,
            },
            super::ListCardBody {
                actions,
                items,
                filter,
                finder: None,
            },
            list.selected,
            SettingsDestination::from_static("Devices"),
            None,
        );
        (root.rows, child)
    }

    #[test]
    fn a_list_card_opened_from_a_search_hit_shows_every_item() {
        let (rows, card) = list_card_fixture();
        let needle = Some("items");
        assert!(
            super::super::row_matches(&rows[0], "items"),
            "the parent row is a search hit"
        );
        assert!(super::super::opens_a_card(&rows[0].control));
        assert!(
            super::super::filtered_visible_rows(&card.rows, &card.sections, 1, needle, 0)
                .is_empty(),
            "the panel needle hides every item it does not name"
        );
        assert_eq!(
            super::super::filtered_visible_rows(&card.rows, &card.sections, 1, None, 0).len(),
            3,
            "opening the card ends the search, so every item shows"
        );
    }

    #[test]
    fn open_list_card_reads_search_activity_from_live_parent_queries() {
        let (mut rows, card) = list_card_fixture();
        let RowControl::List {
            active_query,
            active_value_from,
            active_label,
            ..
        } = &mut rows[0].control
        else {
            unreachable!();
        };
        *active_query = Some("search_status".into());
        *active_value_from = Some("searching".into());
        *active_label = Some("Searching".into());
        for (active, label) in [(false, None), (true, Some("Searching")), (false, None)] {
            super::super::super::rows::apply_runtime_query(
                &mut rows,
                0,
                "search_status",
                Ok(serde_json::json!({"searching":active})),
                &|_, _| false,
            );
            assert_eq!(super::list_card_activity(&card, &rows), label);
        }
    }

    fn action_spec(
        action: &str,
        label: &str,
        description: Option<&str>,
        when: Option<&str>,
    ) -> RowActionSpec {
        RowActionSpec {
            action: action.into(),
            open: None,
            input: None,
            label: Some(label.into()),
            description: description.map(str::to_string),
            key: None,
            when: when.map(str::to_string),
            member_of: None,
            member: None,
            tone: None,
        }
    }

    fn item_card_fixture() -> (Vec<Row>, Level) {
        let mut root = level(0);
        let mut row = listed_row(vec![list_item("a", "Alpha")]);
        let RowControl::List { actions, .. } = &mut row.control else {
            unreachable!();
        };
        actions.primary = Some(action_spec(
            "connect",
            "Connect",
            Some("Connects it."),
            None,
        ));
        actions.additional = vec![
            action_spec("disconnect", "Disconnect", Some("Drops it."), None),
            action_spec("remove", "Remove", None, None),
        ];
        root.rows = vec![row];
        let item = {
            let RowControl::List { items, .. } = &root.rows[0].control else {
                unreachable!();
            };
            items.iter().find(|item| item.id == "a").expect("item")
        };
        let child = list_item_card_level(
            0,
            "a",
            "Alpha",
            None,
            SettingsDestination::from_static("Alpha"),
            &root.rows,
            item,
        )
        .expect("item card level");
        (root.rows, child)
    }

    fn pad_input(names: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "available": true,
            "source": "linux-evdev",
            "items": names.iter().map(|name| serde_json::json!({
                "name": name,
                "vendor": 1406,
                "product": 8201,
                "connection": {"transport": "bluetooth", "signal": null, "adapter": null},
                "state": {"mapping": "standard", "buttons": [], "axes": []},
            })).collect::<Vec<_>>(),
        })
    }

    fn input_row(names: &[&str]) -> Row {
        let mut monitor = crate::gamepad::GamepadMonitor::default();
        monitor.apply_query(Ok(pad_input(names)));
        Row {
            id: "input_test".into(),
            section_id: None,
            section_label: None,
            label: "Controller Input".into(),
            description: None,
            placeholder: None,
            variant: None,
            config_key: "input_test".into(),
            default: qol_config::contract::FieldDefault::String(String::new()),
            stream: None,
            action: None,
            visibility: None,
            source: 0,
            control: RowControl::Gamepad {
                query: "pad_input".into(),
                monitor,
            },
        }
    }

    fn pad_card(item_card: Option<&str>, item_label: &str, pads: &[&str]) -> (Vec<Row>, Level) {
        let mut row = listed_row(vec![list_item("a", item_label)]);
        let RowControl::List {
            item_card: stored, ..
        } = &mut row.control
        else {
            unreachable!();
        };
        *stored = item_card.map(str::to_string);
        let root_rows = vec![row, input_row(pads)];
        let RowControl::List { items, .. } = &root_rows[0].control else {
            unreachable!();
        };
        let child = list_item_card_level(
            0,
            "a",
            item_label,
            None,
            SettingsDestination::from_static("Pad"),
            &root_rows,
            &items[0],
        )
        .expect("item card level");
        (root_rows, child)
    }

    fn card_pads(level: &Level) -> Option<Vec<String>> {
        level.rows.iter().find_map(|row| match &row.control {
            RowControl::Gamepad { monitor, .. } => Some(
                monitor
                    .controllers
                    .iter()
                    .map(|controller| controller.name.clone())
                    .collect(),
            ),
            _ => None,
        })
    }

    #[test]
    fn an_item_card_shows_only_its_own_pads_input() {
        let cases = [
            (
                "the card's pad among others",
                Some("input_test"),
                "Pro Controller",
                vec!["Xbox Controller", "Pro Controller"],
                Some(vec!["Pro Controller".to_string()]),
            ),
            (
                "the card's pad is silent",
                Some("input_test"),
                "Pro Controller",
                vec!["Xbox Controller"],
                Some(Vec::new()),
            ),
            (
                "the list declares no card input",
                None,
                "Pro Controller",
                vec!["Pro Controller"],
                None,
            ),
        ];
        for (label, item_card, item_label, pads, expected) in cases {
            let (_, card) = pad_card(item_card, item_label, &pads);
            assert_eq!(card_pads(&card), expected, "case: {label}");
        }
    }

    #[test]
    fn an_item_card_follows_live_input_for_its_query_only() {
        let (mut root_rows, mut card) = pad_card(Some("input_test"), "Pro Controller", &[]);
        assert_eq!(card_pads(&card), Some(Vec::new()));
        let RowControl::Gamepad { monitor, .. } = &mut root_rows[1].control else {
            unreachable!();
        };
        monitor.apply_query(Ok(pad_input(&["Pro Controller"])));

        assert!(!item_card_input_sync(&root_rows, &mut card, "pads"));
        assert_eq!(card_pads(&card), Some(Vec::new()));
        assert!(item_card_input_sync(&root_rows, &mut card, "pad_input"));
        assert_eq!(card_pads(&card), Some(vec!["Pro Controller".to_string()]));
    }

    #[test]
    fn an_item_card_lists_actions_in_order_with_descriptions() {
        let (_, child) = item_card_fixture();
        assert_eq!(child.rows.len(), 3);
        assert_eq!(child.rows[0].label, "Connect");
        assert_eq!(child.rows[0].description.as_deref(), Some("Connects it."));
        assert_eq!(child.rows[1].label, "Disconnect");
        assert_eq!(child.rows[1].description.as_deref(), Some("Drops it."));
        assert_eq!(child.rows[2].label, "Remove");
        assert_eq!(child.rows[2].description, None);
        assert!(matches!(&child.rows[0].control, RowControl::Text(value) if value.is_empty()));
        assert_eq!(child.sections[0].label, "Alpha");
        assert_eq!(
            child.header,
            super::super::LevelHeader::Card(SettingsDestination::from_static("Alpha"))
        );
    }

    fn membership_fixture() -> (Vec<Row>, Level) {
        let mut root = level(0);
        let mut row = listed_row(vec![super::super::super::rows::ListItem {
            data: serde_json::json!({ "id": "a", "address": "AA:AA" }),
            ..list_item("a", "Alpha")
        }]);
        let RowControl::List { actions, .. } = &mut row.control else {
            unreachable!();
        };
        actions.primary = Some(action_spec("connect", "Connect", None, None));
        actions.additional = vec![
            RowActionSpec {
                member_of: Some("kept".into()),
                member: Some("{address}".into()),
                ..action_spec("", "Keep", Some("Keeps it."), None)
            },
            RowActionSpec {
                tone: Some("danger".into()),
                ..action_spec("remove", "Forget", None, None)
            },
        ];
        actions.members.insert(
            "kept".into(),
            MemberStore {
                config_key: "kept".into(),
                values: vec!["AA:AA".into()],
            },
        );
        root.rows = vec![row];
        let item = {
            let RowControl::List { items, .. } = &root.rows[0].control else {
                unreachable!();
            };
            items.iter().find(|item| item.id == "a").expect("item")
        };
        let child = list_item_card_level(
            0,
            "a",
            "Alpha",
            None,
            SettingsDestination::from_static("Alpha"),
            &root.rows,
            item,
        )
        .expect("item card level");
        (root.rows, child)
    }

    #[test]
    fn an_item_card_draws_a_membership_action_as_a_toggle_and_marks_a_danger_action() {
        let (_, child) = membership_fixture();
        assert_eq!(child.rows.len(), 3);
        assert_eq!(child.rows[0].variant, None);
        assert_eq!(child.rows[1].label, "Keep");
        assert_eq!(child.rows[1].description.as_deref(), Some("Keeps it."));
        assert_eq!(child.rows[1].variant.as_deref(), Some(ITEM_ROW_MEMBER));
        assert!(matches!(child.rows[1].control, RowControl::Toggle(true)));
        assert_eq!(child.rows[2].label, "Forget");
        assert_eq!(child.rows[2].variant.as_deref(), Some(ITEM_ROW_DANGER));
        assert!(matches!(child.rows[2].control, RowControl::Text(_)));
    }

    #[test]
    fn flipping_membership_writes_the_stored_string_and_redraws_the_toggle() {
        let (mut rows, mut child) = membership_fixture();
        child.selected = 1;
        assert!(set_member(&mut rows, 0, "kept", "AA:AA", false));
        assert!(!member_on(&rows, 0, "kept", "AA:AA"));
        assert!(!item_card_sync(&rows, &mut child));
        assert!(matches!(child.rows[1].control, RowControl::Toggle(false)));
        assert_eq!(child.selected, 1);
        assert!(set_member(&mut rows, 0, "kept", "AA:AA", true));
        assert!(!item_card_sync(&rows, &mut child));
        assert!(matches!(child.rows[1].control, RowControl::Toggle(true)));
        assert_eq!(
            super::super::super::rows::merged_config(&serde_json::json!({}), &rows)["kept"],
            serde_json::json!(["AA:AA"])
        );
    }

    #[test]
    fn an_item_card_highlight_starts_on_the_primary_action() {
        let (_, child) = item_card_fixture();
        assert_eq!(child.selected, 0);
        assert_eq!(child.rows[child.selected].id, "connect");
        assert_eq!(child.rows[child.selected].label, "Connect");
    }

    #[test]
    fn an_item_card_resync_keeps_the_highlight_on_the_same_action() {
        let (mut rows, mut child) = item_card_fixture();
        child.selected = 2;
        let RowControl::List { actions, .. } = &mut rows[0].control else {
            unreachable!();
        };
        actions.additional = vec![
            action_spec("remove", "Remove", None, None),
            action_spec("disconnect", "Disconnect", Some("Drops it."), None),
        ];
        assert!(!item_card_sync(&rows, &mut child));
        assert_eq!(child.selected, 1);
        assert_eq!(child.rows[child.selected].id, "remove");
        assert_eq!(child.rows.len(), 3);
    }

    #[test]
    fn an_item_card_resync_reports_when_the_card_must_close() {
        let (mut rows, mut child) = item_card_fixture();
        let RowControl::List { items, .. } = &mut rows[0].control else {
            unreachable!();
        };
        items.clear();
        assert!(item_card_sync(&rows, &mut child));

        let (mut rows, mut child) = item_card_fixture();
        let RowControl::List { actions, .. } = &mut rows[0].control else {
            unreachable!();
        };
        actions.primary = None;
        actions.additional.clear();
        assert!(item_card_sync(&rows, &mut child));
    }

    #[test]
    fn a_lone_pad_has_no_next_pad() {
        for (names, expected) in [
            (vec![], None),
            (vec!["Pro Controller"], None),
            (vec!["Pro Controller", "Xbox Controller"], Some(Word::NEXT)),
        ] {
            let word = super::super::moment::next_pad_word(&input_row(&names));
            assert_eq!(word, expected, "{names:?}");
        }
    }

    #[test]
    fn an_item_action_that_opens_a_list_needs_that_list() {
        let (mut root, mut item) = item_card_fixture();
        let RowControl::List { actions, .. } = &mut root[0].control else {
            unreachable!();
        };
        actions.primary = Some(RowActionSpec {
            open: Some("nowhere".into()),
            ..action_spec("", "Show", None, None)
        });
        item.rows[0].id = "open:nowhere".into();
        assert_eq!(super::item_action_word(&root, &item, item.selected), None);
        let mut target = list_row();
        target.id = "nowhere".into();
        target.source = root[0].source;
        root.push(target);
        assert_eq!(
            super::item_action_word(&root, &item, item.selected),
            Some(Word::RUN)
        );
    }

    #[test]
    fn a_list_item_opens_only_when_its_card_holds_something() {
        let (mut root, _) = item_card_fixture();
        let opens = |root: &[Row]| {
            let RowControl::List { items, .. } = &root[0].control else {
                unreachable!();
            };
            let arrow = super::inline_behavior(root, 0, &items[0]) == super::InlineBehavior::Open;
            let enter = super::list_item_word(root, 0, 0) == Some(Word::OPEN);
            assert_eq!(arrow, enter, "the arrow and the key say the same");
            arrow
        };
        assert!(opens(&root));
        let RowControl::List { actions, .. } = &mut root[0].control else {
            unreachable!();
        };
        actions.primary = Some(action_spec("lead", "Lead", None, Some("can_lead")));
        actions.additional.clear();
        assert!(!opens(&root), "its one action is not offered");
        let RowControl::List { actions, .. } = &mut root[0].control else {
            unreachable!();
        };
        actions.controls = vec![qol_config::contract::RowControlSpec {
            control: qol_config::contract::RowControlKind::Color,
            label: "Dot colour".into(),
            description: None,
            value_from: "color".into(),
            action: "set_color".into(),
            active_action: None,
            input: None,
            min: None,
            max: None,
            step: None,
            unit: None,
            variant: None,
        }];
        assert!(opens(&root), "a control to set is enough");
    }

    #[test]
    fn enter_words_follow_what_an_item_can_do() {
        let (mut root, _) = item_card_fixture();
        assert_eq!(super::list_item_word(&root, 0, 0), Some(Word::OPEN));
        assert_eq!(super::list_item_word(&root, 0, 1), None, "no such item");
        hold(&mut root[0]);
        assert_eq!(super::list_item_word(&root, 0, 0), None, "still running");
        let (plain, _) = list_card_fixture();
        assert_eq!(
            super::list_item_word(&plain, 0, 0),
            None,
            "an item without a card or an action opens nothing"
        );

        let (mut root, item) = item_card_fixture();
        assert_eq!(
            super::item_action_word(&root, &item, item.selected),
            Some(Word::RUN)
        );
        hold(&mut root[0]);
        assert_eq!(
            super::item_action_word(&root, &item, item.selected),
            None,
            "still running"
        );
        let (root, mut pad) = pad_card(Some("input_test"), "Pro Controller", &[]);
        pad.selected = pad.rows.len() - 1;
        assert_eq!(
            super::item_action_word(&root, &pad, pad.selected),
            None,
            "the card's input test has nothing to run"
        );
    }

    #[test]
    fn a_found_thing_shows_its_own_picture_then_its_lists_then_letters() {
        let list = |picture: Option<&str>| ListActions {
            picture: picture.map(str::to_string),
            ..ListActions::default()
        };
        let plain = list_item("a", "Alpha");
        let mut own = list_item("b", "Beta");
        own.data = serde_json::json!({ "picture": "mouse" });
        let mut unknown = list_item("c", "Gamma");
        unknown.data = serde_json::json!({ "picture": "no-such-picture" });
        let cases = [
            (Some("bluetooth:device"), &own, "mouse"),
            (Some("bluetooth:device"), &plain, "bluetooth:device"),
            (Some("bluetooth:device"), &unknown, "bluetooth:device"),
            (None, &plain, "letters:A"),
        ];
        for (picture, item, expected) in cases {
            assert_eq!(
                finder_art(&list(picture), item),
                ChoiceArt::Picture(expected.to_string())
            );
        }
    }

    #[test]
    fn list_card_child_rows_builds_one_row_per_item() {
        let items = vec![
            super::super::super::rows::ListItem {
                id: "aa:bb".into(),
                label: "Headphones".into(),
                subtitle: Some("Sony WH-1000XM4".into()),
                accent: None,
                badge: Some("Connected".into()),
                badge_tone: None,
                data: serde_json::Value::Null,
                pending: false,
                error: None,
            },
            list_item("cc:dd", "Keyboard"),
        ];
        let rows = super::list_card_child_rows("Devices", "devices", 2, &items, &[0, 1]);
        assert_eq!(rows.len(), 2);
        for (slot, row) in rows.iter().enumerate() {
            assert_eq!(row.label, items[slot].label);
            assert_eq!(row.id, items[slot].id);
            assert_eq!(row.config_key, "devices");
            assert_eq!(row.source, 2);
        }
        assert!(matches!(
            &rows[0].control,
            RowControl::Text(value) if value == "Connected"
        ));
        assert!(matches!(
            &rows[1].control,
            RowControl::Text(value) if value.is_empty()
        ));
    }

    #[test]
    fn a_list_card_rebuild_keeps_the_selection_on_the_same_item() {
        let (mut rows, mut child) = list_card_fixture();
        child.selected = 1;
        super::super::super::rows::apply_runtime_query(
            &mut rows,
            0,
            "items",
            Ok(serde_json::json!({"items": [
                {"id": "c", "name": "Gamma"},
                {"id": "a", "name": "Alpha"},
                {"id": "b", "name": "Beta"},
            ]})),
            &|_, _| false,
        );
        super::list_card_sync(&mut rows, &mut child);
        assert_eq!(child.rows.len(), 3);
        assert_eq!(child.selected, 2);
        assert_eq!(child.rows[child.selected].id, "b");
        let RowControl::List {
            list: root_list, ..
        } = &rows[0].control
        else {
            unreachable!();
        };
        assert_eq!(root_list.selected, 2);
    }

    #[test]
    fn a_list_card_rebuild_clamps_when_the_selected_item_disappears() {
        let (mut rows, mut child) = list_card_fixture();
        child.selected = 1;
        super::super::super::rows::apply_runtime_query(
            &mut rows,
            0,
            "items",
            Ok(serde_json::json!({"items": [
                {"id": "a", "name": "Alpha"},
                {"id": "c", "name": "Gamma"},
            ]})),
            &|_, _| false,
        );
        super::list_card_sync(&mut rows, &mut child);
        assert_eq!(child.rows.len(), 2);
        assert_eq!(child.selected, 1);
        assert_eq!(child.rows[child.selected].id, "c");
        super::super::super::rows::apply_runtime_query(
            &mut rows,
            0,
            "items",
            Ok(serde_json::json!({"items": []})),
            &|_, _| false,
        );
        super::list_card_sync(&mut rows, &mut child);
        assert_eq!(child.rows.len(), 0);
        assert_eq!(child.selected, 0);
        let RowControl::List {
            list: root_list, ..
        } = &rows[0].control
        else {
            unreachable!();
        };
        assert_eq!(root_list.selected, 0);
    }

    fn list_item_with_value(
        id: &str,
        name: &str,
        level: f64,
    ) -> super::super::super::rows::ListItem {
        let mut item = list_item(id, name);
        item.data = serde_json::json!({ "level": level });
        item
    }

    fn slider_list_row() -> Row {
        let mut row = listed_row(vec![
            list_item_with_value("a", "Alpha", 0.3),
            list_item_with_value("b", "Beta", 0.8),
        ]);
        let RowControl::List { slider, .. } = &mut row.control else {
            unreachable!();
        };
        *slider = Some(Box::new(super::super::super::rows::ListSlider {
            spec: qol_config::contract::RowSliderSpec {
                value_from: "level".into(),
                min: 0.0,
                max: 1.0,
                step: 0.1,
                action: "set_level".into(),
                input: None,
            },
            values: std::collections::HashMap::new(),
        }));
        row
    }

    fn slider_card_fixture() -> (Vec<Row>, Level) {
        let mut root = level(0);
        root.rows = vec![slider_list_row()];
        let RowControl::List {
            actions,
            items,
            filter,
            list,
            ..
        } = &root.rows[0].control
        else {
            unreachable!();
        };
        let child = super::list_card_level(
            super::ListCardOrigin {
                label: "Devices",
                config_key: "devices",
                source: 0,
                row: 0,
            },
            super::ListCardBody {
                actions,
                items,
                filter,
                finder: None,
            },
            list.selected,
            SettingsDestination::from_static("Devices"),
            None,
        );
        (root.rows, child)
    }

    #[test]
    fn a_card_slider_row_exposes_the_same_value_list_slider_value_returns() {
        let (mut rows, mut child) = slider_card_fixture();
        child.selected = 1;
        let RowControl::List {
            actions,
            slider,
            items,
            filter,
            ..
        } = &mut rows[0].control
        else {
            unreachable!();
        };
        slider.as_mut().unwrap().values.insert(
            "b".into(),
            SliderHold {
                value: 0.55,
                dispatched: Some(0.55),
                until: std::time::Instant::now() + super::SLIDER_HOLD_DURATION,
            },
        );
        let slider = slider.as_deref().unwrap();
        let held = list_slider_value(&slider.spec, &slider.values, &items[1]);
        assert_eq!(
            held, 0.55,
            "the hold wins over the item data while it lasts"
        );
        assert_eq!(
            list_card_slider_value(slider, actions, items, filter, child.selected),
            Some(held),
            "the card row for the selected slot shows the root list value for its item"
        );
        assert_eq!(
            list_card_slider_value(slider, actions, items, filter, 0),
            Some(list_slider_value(&slider.spec, &slider.values, &items[0])),
        );
    }

    #[test]
    fn card_slider_stepping_lands_on_the_item_the_well_would_step() {
        let (mut rows, mut child) = slider_card_fixture();
        let RowControl::List {
            actions,
            slider,
            items,
            filter,
            list,
            ..
        } = &mut rows[0].control
        else {
            unreachable!();
        };
        child.selected = 1;
        list.selected = child.selected;
        let card_item = selected_list_item(actions, items, filter, child.selected).unwrap();
        let well_item = selected_list_item(actions, items, filter, list.selected).unwrap();
        assert_eq!(card_item.id, "b");
        assert_eq!(well_item.id, card_item.id);
        let slider = slider.as_mut().unwrap();
        assert!(step_list_slider(slider, card_item, 1.0));
        let hold = slider
            .values
            .get(&well_item.id)
            .expect("the step records the hold under the id the well would step");
        assert_eq!(hold.value, 0.9);
    }

    const FINDER_SPEC: &str = r#"
schema_version = 1

[field.find]
type = "list"
label = "Find devices"
query = "nearby"
row_label = "{name}"
items_label = "found devices"

[field.find.lead]
label = "search"
row_label = "{label}"

[[field.find.lead.actions]]
action = "start_search"
label = "Search"
when = "can_start"

[[field.find.row_actions]]
action = "pair_device"
label = "Pair"
when = "can_pair"
"#;

    fn finder_fixture(payload: serde_json::Value) -> (Vec<Row>, Level) {
        let spec = qol_config::contract::parse_spec_str(FINDER_SPEC).unwrap();
        let resolved =
            qol_config::normalized::resolve_config(&spec, &serde_json::json!({})).unwrap();
        let mut rows = super::super::super::rows::rows_from_resolved(&resolved, 0);
        super::super::super::rows::apply_runtime_query(
            &mut rows,
            0,
            "nearby",
            Ok(payload),
            &|_, _| false,
        );
        let RowControl::List {
            actions,
            items,
            filter,
            list,
            finder,
            ..
        } = &rows[0].control
        else {
            unreachable!();
        };
        let child = super::list_card_level(
            super::ListCardOrigin {
                label: "Find devices",
                config_key: "find",
                source: 0,
                row: 0,
            },
            super::ListCardBody {
                actions,
                items,
                filter,
                finder: finder.as_deref(),
            },
            list.selected,
            SettingsDestination::from_static("Find devices"),
            None,
        );
        (rows, child)
    }

    fn nearby(names: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "lead": { "label": "Search nearby", "can_start": true },
            "items": names
                .iter()
                .map(|name| serde_json::json!({ "address": name, "name": name, "can_pair": true }))
                .collect::<Vec<_>>(),
        })
    }

    #[test]
    fn a_finder_card_leads_with_its_search_row_above_the_found_items() {
        let (_, child) = finder_fixture(nearby(&["Keys", "Mouse"]));
        let ids = child
            .rows
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, [super::FINDER_LEAD_ROW, "Keys", "Mouse"]);
        assert_eq!(child.rows[0].label, "Search nearby");
        assert_eq!(child.selected, 0, "the card opens on the search row");
        let sections = child
            .sections
            .iter()
            .map(|section| (section.label.as_str(), section.rows.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            sections,
            [("search", vec![0]), ("found devices", vec![1, 2])]
        );
    }

    #[test]
    fn a_finder_rebuild_keeps_the_selection_on_the_same_row_past_the_lead() {
        let (mut rows, mut child) = finder_fixture(nearby(&["Keys", "Mouse"]));
        child.selected = 2;
        super::super::super::rows::apply_runtime_query(
            &mut rows,
            0,
            "nearby",
            Ok(nearby(&["Mouse", "Pad", "Keys"])),
            &|_, _| false,
        );
        super::list_card_sync(&mut rows, &mut child);
        assert_eq!(child.rows[child.selected].id, "Mouse");
        assert_eq!(child.selected, 1);
        let RowControl::List { list, .. } = &rows[0].control else {
            unreachable!();
        };
        assert_eq!(list.selected, 0, "the item slot skips the search row");

        child.selected = 0;
        super::list_card_sync(&mut rows, &mut child);
        assert_eq!(child.rows[child.selected].id, super::FINDER_LEAD_ROW);
    }

    #[test]
    fn a_finder_pick_ends_in_its_verb_when_selected_and_its_state_word_otherwise() {
        use crate::settings_panel::components::{FinderPickEnd, SettingsValueTone};
        let (rows, _) = finder_fixture(serde_json::json!({ "items": [] }));
        let RowControl::List { actions, .. } = &rows[0].control else {
            unreachable!();
        };
        let item = |data: serde_json::Value| {
            let mut item = list_item("a", "Keys");
            item.badge = data["badge"].as_str().map(str::to_string);
            item.badge_tone = data["badge_tone"]
                .as_str()
                .and_then(super::StatusTone::from_contract);
            item.pending = data["action_pending"].as_bool().unwrap_or(false);
            item.data = data;
            item
        };
        let word = |text: &str, tone, working| FinderPickEnd::Word {
            text: text.to_string().into(),
            tone,
            working,
        };
        let action = |text: &str, working| FinderPickEnd::Action {
            text: text.to_string().into(),
            working,
        };
        let pairing = serde_json::json!({ "badge": "Pairing", "action_pending": true });
        let failed = serde_json::json!({ "badge": "Could not pair", "badge_tone": "danger" });
        let paired = serde_json::json!({ "badge": "Paired", "badge_tone": "success" });
        let cases = [
            (
                serde_json::json!({ "can_pair": true }),
                true,
                action("Pair", false),
            ),
            (
                serde_json::json!({ "can_pair": true }),
                false,
                FinderPickEnd::None,
            ),
            (pairing.clone(), true, action("Pairing", true)),
            (
                pairing,
                false,
                word("Pairing", SettingsValueTone::Normal, true),
            ),
            (
                failed,
                false,
                word("Could not pair", SettingsValueTone::Danger, false),
            ),
            (
                paired,
                false,
                word("Paired", SettingsValueTone::Success, false),
            ),
        ];
        for (data, band, expected) in cases {
            let label = format!("{data} band={band}");
            assert_eq!(
                super::finder_pick_end(actions, &item(data), band),
                expected,
                "{label}"
            );
        }
    }
}
