use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::*;
use qol_config::contract::resolve_slider_action;

use super::super::commit::{self, Phase, Settle, Step, Writing, SETTLE_AFTER};
use super::super::components::{
    display_layout_ghost, display_layout_stage, display_layout_tile, settings_action_spinner,
    settings_action_word, settings_busy_message, settings_description, settings_label_group,
    settings_message, settings_tag, settings_tagged_label_group, ChoiceArt, DisplayLayoutTile,
    RowGround, SettingsFeedback, SettingsHint, SettingsRow, SettingsValueTone, SettingsWell,
    TileArt,
};
use super::super::display_layout::{
    mode_label, nudge_step, Display, DisplayLayoutState, ModeOption, Rect, Written,
};
use super::super::form_nav::adjacent_visible_row;
use super::super::rows::{Row, RowControl, RowQueryState, RowSection};
use super::super::{SettingsDestination, SettingsRuntime};
use super::choose_card::{label_parts, ChooseOrigin, ChooseState, ChooseTile};
use super::list_card::{
    slider_percent_label, slider_track, slider_value_from_fraction, stepped_slider_value,
    SliderTrackStyle,
};
use super::{slider_fraction, Level, LevelHeader, SettingsPanelView};
use crate::key::Key;

const DISPLAY_LAYOUT_STAGE_PAD: f32 = qol_theme::SPACE_INSET;

#[derive(Default)]
pub(super) struct DisplayLayoutMotion {
    step: usize,
    from: BTreeMap<String, Rect>,
}

pub(super) struct DisplayLayoutLeft {
    source: usize,
    origin_row: usize,
    runtime: SettingsRuntime,
    state: DisplayLayoutState,
}

impl SettingsPanelView {
    pub(super) fn on_display_layout_card_key(
        &mut self,
        key: &str,
        shift: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let selected = self.level().selected;
        let editing = self
            .level()
            .display_layout
            .as_ref()
            .is_some_and(|state| state.editing());
        match display_layout_card_action(selected, editing, key, shift) {
            DisplayLayoutCardAction::Nudge(dx, dy) => {
                self.stage_display_layout_nudge(dx, dy);
                cx.notify();
                true
            }
            DisplayLayoutCardAction::CycleDisplays(step) => {
                if let Some(state) = self.level_mut().display_layout.as_mut() {
                    state.cycle(step);
                }
                cx.notify();
                true
            }
            DisplayLayoutCardAction::StepAcross(step) => {
                if let Some(state) = self.level_mut().display_layout.as_mut() {
                    state.step_across(step);
                }
                cx.notify();
                true
            }
            DisplayLayoutCardAction::ToggleEditing => {
                self.toggle_display_layout_carry(cx);
                true
            }
            DisplayLayoutCardAction::OpenModePicker => {
                self.open_display_mode_card(cx);
                cx.notify();
                true
            }
            DisplayLayoutCardAction::ChoosePrimary => {
                self.choose_display_layout_primary(cx);
                cx.notify();
                true
            }
            DisplayLayoutCardAction::MoveSelection(step) => {
                let selected = self.level().selected;
                let rows = &self.level().sections[0].rows;
                let next = adjacent_visible_row(rows, selected, step as isize);
                self.level_mut().selected = next;
                self.sync_scroll();
                cx.notify();
                true
            }
            DisplayLayoutCardAction::StepBrightness(direction) => {
                self.step_display_layout_brightness(direction, cx);
                cx.notify();
                true
            }
            DisplayLayoutCardAction::Consume => true,
            DisplayLayoutCardAction::PutBack => self.put_display_layout_back(cx),
            DisplayLayoutCardAction::FallThrough => false,
        }
    }

    fn open_display_mode_card(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.level().display_layout.as_ref() else {
            return;
        };
        if state.modes_for_selected().is_empty() || !state.modes_writable() {
            return;
        }
        let source = self
            .level()
            .sections
            .first()
            .map(|section| section.source)
            .unwrap_or(0);
        let label = RESOLUTION_LABEL;
        let Some(destination) = self.card_destination(label, cx) else {
            return;
        };
        let section = RowSection {
            label: label.to_string(),
            description: Some(RESOLUTION_CARD_DESCRIPTION.to_string()),
            rows: Vec::new(),
            source,
            device_kind: None,
            page: None,
        };
        let child = Level {
            rows: Vec::new(),
            sections: vec![section],
            selected: 0,
            active_section: None,
            selected_section: 0,
            body_scroll: crate::scroll_list::SelectionScroll::new(),
            active_control: None,
            row_bounds: Vec::new(),
            header: LevelHeader::Card(destination.clone()),
            origin_row: Some(DISPLAY_LAYOUT_RESOLUTION_ROW),
            object_array: None,
            display_layout: None,
            list_card: false,
            live_card: false,
            choose: Some(ChooseState {
                origin: ChooseOrigin::DisplayModes,
                highlighted: None,
            }),
            entries: None,
            form: None,
            question: None,
            list_item: None,
        };
        self.push_card(destination, child);
        self.sync_scroll();
    }

    fn toggle_display_layout_carry(&mut self, cx: &mut Context<Self>) {
        let step = match front_display_layout(&mut self.stack) {
            Some(state) => toggle_carry(state, &mut self.display_settle),
            None => return,
        };
        self.run_display_settle(step, cx);
        cx.notify();
    }

    fn put_display_layout_back(&mut self, cx: &mut Context<Self>) -> bool {
        self.display_layout_press = None;
        let Some(state) = front_display_layout(&mut self.stack) else {
            return false;
        };
        let put_back = put_everything_back(state, &mut self.display_settle);
        cx.notify();
        put_back
    }

    fn choose_display_layout_primary(&mut self, cx: &mut Context<Self>) {
        let step = match front_display_layout(&mut self.stack) {
            Some(state) => choose_primary(state, &mut self.display_settle),
            None => return,
        };
        self.run_display_settle(step, cx);
    }

    fn set_display_layout_brightness(
        &mut self,
        display_id: &str,
        fraction: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        let Some(slider) = self
            .level()
            .display_layout
            .as_ref()
            .and_then(|state| state.bindings().slider.clone())
        else {
            return;
        };
        let value = slider_value_from_fraction(slider.min, slider.max, slider.step, fraction);
        let value = value.round().clamp(0.0, 255.0) as u8;
        let Some(state) = self.level_mut().display_layout.as_mut() else {
            return;
        };
        if !state.set_brightness(display_id, value) {
            return;
        }
        self.schedule_slider_dispatch(
            origin_row,
            display_id.to_string(),
            cx,
            |this, row, id, cx| this.dispatch_display_layout_brightness(row, &id, cx),
        );
        cx.notify();
    }

    fn step_display_layout_brightness(&mut self, direction: i32, cx: &mut Context<Self>) {
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        let Some((id, current, slider)) = self.level().display_layout.as_ref().and_then(|state| {
            let slider = state.bindings().slider.clone()?;
            let display = state.selected()?;
            Some((display.id.clone(), display.brightness?, slider))
        }) else {
            return;
        };
        let next = stepped_slider_value(
            f64::from(current),
            f64::from(direction),
            slider.min,
            slider.max,
            slider.step,
        );
        let next = next.round().clamp(0.0, 255.0) as u8;
        let Some(state) = self.level_mut().display_layout.as_mut() else {
            return;
        };
        if !state.set_brightness(&id, next) {
            return;
        }
        self.schedule_slider_dispatch(origin_row, id, cx, |this, row, id, cx| {
            this.dispatch_display_layout_brightness(row, &id, cx)
        });
    }

    #[must_use]
    fn dispatch_display_layout_brightness(
        &mut self,
        row: usize,
        display_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<Task<()>> {
        let runtime = self
            .root_source_for(row)
            .map(|source| source.runtime.clone())?;
        self.slider_pending.remove(&(row, display_id.to_string()));
        let state = self.level().display_layout.as_ref()?;
        let slider = state.bindings().slider.clone()?;
        let value = state
            .displays()
            .iter()
            .find(|display| display.id == display_id)
            .and_then(|display| display.brightness)?;
        let resolved = resolve_slider_action(
            &slider,
            &serde_json::json!({ "id": display_id }),
            f64::from(value),
        );
        Some(cx.spawn(move |_this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let async_cx = cx.clone();
            async move {
                let _ = async_cx
                    .background_spawn(async move {
                        runtime.run_action(&resolved.action, resolved.input)
                    })
                    .await;
            }
        }))
    }

    fn stage_display_layout_nudge(&mut self, dx: i32, dy: i32) {
        self.change_display_layout(|state| state.nudge(dx, dy));
    }

    fn change_display_layout(&mut self, change: impl FnOnce(&mut DisplayLayoutState) -> bool) {
        let (width, height) = self.display_layout_viewport();
        let Some(state) = self.level_mut().display_layout.as_mut() else {
            return;
        };
        state.set_viewport(width, height, DISPLAY_LAYOUT_STAGE_PAD);
        let before: BTreeMap<String, Rect> = state
            .displays()
            .iter()
            .map(|display| (display.id.clone(), state.rect_of(display)))
            .collect();
        if !change(state) {
            return;
        }
        let selected = state.selected_id().map(str::to_string);
        let moved: BTreeMap<String, Rect> = state
            .displays()
            .iter()
            .filter_map(|display| {
                let from = *before.get(&display.id)?;
                (from != state.rect_of(display)).then(|| (display.id.clone(), from))
            })
            .collect();
        if moved.keys().any(|id| Some(id) != selected.as_ref()) {
            self.display_layout_motion = DisplayLayoutMotion {
                step: self.display_layout_motion.step + 1,
                from: moved,
            };
        }
    }

    pub(super) fn choose_display_mode(&mut self, pick: usize, cx: &mut Context<Self>) {
        let Some(parent) = self.stack.len().checked_sub(2) else {
            return;
        };
        let Some(state) = self.stack[parent].display_layout.as_mut() else {
            return;
        };
        let Some(option) = state.modes_for_selected().get(pick).cloned() else {
            return;
        };
        let step = choose_mode(state, &mut self.display_settle, &option);
        self.run_display_settle(step, cx);
        self.pop_card(cx);
    }

    fn display_layout_index(&self) -> Option<usize> {
        self.stack
            .iter()
            .position(|level| level.display_layout.is_some())
    }

    fn run_display_settle(&mut self, step: Step, cx: &mut Context<Self>) {
        match step {
            Step::Rest => {}
            Step::Arm(generation) => self.arm_display_settle(generation, cx),
            Step::Write => self.start_display_write(cx),
        }
    }

    fn arm_display_settle(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                async_cx.background_executor().timer(SETTLE_AFTER).await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    let step = this.display_settle.elapsed(generation);
                    this.run_display_settle(step, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn start_display_write(&mut self, cx: &mut Context<Self>) {
        let mut step = Step::Write;
        while step == Step::Write {
            if self.begin_display_write(cx) {
                return;
            }
            step = self.display_settle.written(true);
        }
    }

    fn begin_display_write(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((origin_row, runtime, plan)) = self.plan_display_write() else {
            return false;
        };
        let WritePlan { steps, written } = plan;
        cx.spawn(move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut async_cx = cx.clone();
            async move {
                let outcome = async_cx
                    .background_spawn(async move {
                        for (action, input) in steps {
                            if let Err(message) = runtime.run_action(&action, input) {
                                return Some(message);
                            }
                        }
                        None
                    })
                    .await;
                let _ = this.update(&mut async_cx, |this, cx| {
                    this.display_layout_written(origin_row, written, outcome, cx);
                });
            }
        })
        .detach();
        true
    }

    fn plan_display_write(&mut self) -> Option<(usize, SettingsRuntime, WritePlan)> {
        let Some(index) = self.display_layout_index() else {
            let mut left = self.display_layout_left.take()?;
            let plan = plan_write(&mut left.state)?;
            return Some((left.origin_row, left.runtime, plan));
        };
        let origin_row = self.stack[index].origin_row?;
        let runtime = self.root_source_for(origin_row)?.runtime.clone();
        let plan = plan_write(self.stack[index].display_layout.as_mut()?)?;
        Some((origin_row, runtime, plan))
    }

    fn display_layout_written(
        &mut self,
        origin_row: usize,
        written: Written,
        outcome: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let succeeded = outcome.is_none();
        let index = self.display_layout_index();
        let state = match index {
            Some(index) => self.stack[index].display_layout.as_mut(),
            None => self
                .display_layout_left
                .as_mut()
                .map(|left| &mut left.state),
        };
        let step = settle_write(
            state,
            &mut self.display_settle,
            &written,
            outcome.as_deref(),
        );
        match index {
            Some(index) if succeeded => self.commit_display_layout_to_root(index),
            None if succeeded => {
                if let Some(RowControl::DisplayLayout(root)) = self
                    .stack
                    .first_mut()
                    .and_then(|root| root.rows.get_mut(origin_row))
                    .map(|row| &mut row.control)
                {
                    root.finish_write(&written);
                }
            }
            Some(_) | None => self.display_layout_press = None,
        }
        if step != Step::Write {
            self.display_layout_left = None;
        }
        self.run_display_settle(step, cx);
        cx.notify();
    }

    pub(super) fn close_display_layout(&mut self, cx: &mut Context<Self>) {
        self.leave_display_layout(cx);
        if !self.display_settle.has_a_write_waiting() {
            return;
        }
        let Some(level) = self
            .stack
            .iter()
            .find(|level| level.display_layout.is_some())
        else {
            return;
        };
        let (Some(origin_row), Some(state)) = (level.origin_row, level.display_layout.clone())
        else {
            return;
        };
        let Some(source) = self.root().rows.get(origin_row).map(|row| row.source) else {
            return;
        };
        let Some(runtime) = self
            .sources
            .get(source)
            .map(|source| source.runtime.clone())
        else {
            return;
        };
        self.display_layout_left = Some(DisplayLayoutLeft {
            source,
            origin_row,
            runtime,
            state,
        });
    }

    pub(super) fn leave_display_layout(&mut self, cx: &mut Context<Self>) {
        self.display_layout_press = None;
        let state = self
            .stack
            .iter_mut()
            .find_map(|level| level.display_layout.as_mut());
        let step = leave(state, &mut self.display_settle);
        self.run_display_settle(step, cx);
    }

    fn commit_display_layout_to_root(&mut self, index: usize) {
        if index == 0 || index >= self.stack.len() {
            return;
        }
        let (root, cards) = self.stack.split_at_mut(1);
        display_layout_card_commit(&mut root[0].rows, &cards[index - 1]);
        self.height_revision += 1;
    }

    fn display_layout_viewport(&self) -> (f32, f32) {
        let (width, height) = self.display_layout_stage.get();
        if width > 0.0 && height > 0.0 {
            return (width, height);
        }
        let fallback_width = super::super::PANEL_WIDE_WIDTH - 2.0 * qol_theme::SPACE_PAD;
        (fallback_width, super::super::PANEL_DISPLAY_LAYOUT_HEIGHT)
    }

    fn drag_display_layout_to(&mut self, position: Point<Pixels>) -> bool {
        let Some((_, origin)) = self.display_layout_press.as_ref() else {
            return false;
        };
        let dx = (position.x - origin.x).to_f64() as f32;
        let dy = (position.y - origin.y).to_f64() as f32;
        let (width, height) = self.display_layout_viewport();
        let Some(state) = self.level_mut().display_layout.as_mut() else {
            return false;
        };
        state.set_viewport(width, height, DISPLAY_LAYOUT_STAGE_PAD);
        state.drag_delta(dx, dy)
    }

    fn finish_display_layout_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.display_layout_press.take().is_none() {
            return false;
        }
        let Some(state) = front_display_layout(&mut self.stack) else {
            return false;
        };
        let (moved, step) = release_tile(state, &mut self.display_settle);
        self.run_display_settle(step, cx);
        moved
    }

    pub(super) fn sync_display_layout_card(&mut self, query: &str) {
        if self.stack.len() <= 1 {
            return;
        }
        let matches = match self.level().display_layout.as_ref() {
            Some(state) => {
                let bindings = state.bindings();
                bindings.query.as_str() == query || bindings.active_query.as_deref() == Some(query)
            }
            None => false,
        };
        if !matches {
            return;
        }
        let Some(origin_row) = self.level().origin_row else {
            return;
        };
        let (root, front) = self.stack.split_at_mut(1);
        let dragged = self.slider_drag.as_ref();
        let pending = &self.slider_pending;
        let flights = &self.slider_flights;
        display_layout_card_sync(
            &mut root[0].rows,
            front.last_mut().expect("front level"),
            &|display_id| {
                let key = (origin_row, display_id.to_string());
                dragged == Some(&key) || pending.contains(&key) || flights.is_flying(&key)
            },
        );
        self.height_revision += 1;
    }

    pub(super) fn open_display_layout_card(&mut self, row_index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.level_rows().get(row_index) else {
            return;
        };
        let RowControl::DisplayLayout(state) = &row.control else {
            return;
        };
        let label = row.label.clone();
        let source = row.source;
        let description = self.sources[row.source]
            .copy
            .get(&row.id)
            .and_then(|copy| copy.card_description.clone());
        let state = state.as_ref().clone();
        self.display_layout_motion.from.clear();
        let Some(destination) = self.card_destination(&label, cx) else {
            return;
        };
        let state = match self.display_layout_left.take() {
            Some(left) if left.source == source && left.origin_row == row_index => left.state,
            Some(_) | None => state,
        };
        let child = display_layout_card_level(
            &label,
            source,
            state,
            row_index,
            destination.clone(),
            description,
        );
        self.push_card(destination, child);
        self.sync_scroll();
    }

    fn display_layout_loading(&self) -> bool {
        self.level()
            .origin_row
            .and_then(|row| self.root().rows.get(row))
            .is_some_and(|row| self.query_state_of(row) == RowQueryState::Loading)
    }

    pub(super) fn render_display_layout_card(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(state) = self.level().display_layout.as_ref() else {
            return Vec::new();
        };
        let palette = self.kit;
        let mut staged = state.clone();
        let (stage_width, stage_height) = self.display_layout_viewport();
        staged.set_viewport(stage_width, stage_height, DISPLAY_LAYOUT_STAGE_PAD);
        let selected_id = staged.selected_id().map(str::to_string);
        let fit = staged.fit();
        let stage_viewport = Rc::clone(&self.display_layout_stage);
        let stage_entity = cx.weak_entity();
        let drag_entity = stage_entity.clone();
        let stage_bounds = canvas(
            move |bounds, window, _cx| {
                let next = (
                    bounds.size.width.to_f64() as f32,
                    bounds.size.height.to_f64() as f32,
                );
                if stage_viewport.get() == next {
                    return;
                }
                stage_viewport.set(next);
                let entity = stage_entity.clone();
                window.on_next_frame(move |_, cx| {
                    let _ = entity.update(cx, |_, cx| cx.notify());
                });
            },
            move |_, _, window, _| {
                watch_display_layout_drag(window, drag_entity.clone());
            },
        )
        .absolute()
        .inset_0();
        let mut stage = display_layout_stage(palette, super::super::PANEL_DISPLAY_LAYOUT_HEIGHT)
            .child(stage_bounds);
        match fit {
            Some(fit) => {
                let preview = staged.drag_preview();
                let dragged = preview.as_ref().map(|(id, _, _)| id.as_str());
                let tile_at = |index: usize, display: &Display, rect: Rect, conflicted: bool| {
                    let press_id = display.id.clone();
                    let tile = DisplayLayoutTile {
                        connector: display.connector.clone(),
                        resolution: display.resolution(),
                        left: fit.to_client_x(rect.x),
                        top: fit.to_client_y(rect.y),
                        width: fit.to_client_width(rect.width),
                        height: fit.to_client_height(rect.height),
                        selected: selected_id.as_deref() == Some(display.id.as_str()),
                        primary: staged.is_primary(display),
                        conflicted,
                    };
                    display_layout_tile(index, &tile, palette)
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.level_mut().selected = DISPLAY_LAYOUT_STAGE_ROW;
                                let (width, height) = this.display_layout_viewport();
                                if let Some(state) = front_display_layout(&mut this.stack) {
                                    state.set_viewport(width, height, DISPLAY_LAYOUT_STAGE_PAD);
                                    if lift_tile(state, &mut this.display_settle, &press_id) {
                                        this.display_layout_press =
                                            Some((press_id.clone(), event.position));
                                    }
                                }
                                cx.notify();
                            }),
                        )
                };
                for (index, display) in staged.displays().iter().enumerate() {
                    if dragged == Some(display.id.as_str()) {
                        continue;
                    }
                    let rect = staged.rect_of(display);
                    let conflicted = staged.conflicts(&display.id);
                    let tile = tile_at(index, display, rect, conflicted);
                    stage = match self.display_layout_motion.from.get(&display.id) {
                        Some(from) => {
                            let start = (fit.to_client_x(from.x), fit.to_client_y(from.y));
                            let end = (fit.to_client_x(rect.x), fit.to_client_y(rect.y));
                            let id = format!(
                                "settings-display-layout-swap-{index}-{}",
                                self.display_layout_motion.step
                            );
                            stage.child(tile.with_animation(
                                ElementId::Name(id.into()),
                                crate::motion::animation(qol_theme::Motion::SETTLE),
                                move |tile, delta| {
                                    tile.left(px(start.0 + (end.0 - start.0) * delta))
                                        .top(px(start.1 + (end.1 - start.1) * delta))
                                },
                            ))
                        }
                        None => stage.child(tile),
                    };
                }
                if let Some((dragged_id, pointer, landing)) = preview {
                    if let Some((dragged_index, display)) = staged
                        .displays()
                        .iter()
                        .enumerate()
                        .find(|(_, display)| display.id == dragged_id)
                    {
                        let ghost = display_layout_ghost(
                            fit.to_client_x(landing.x),
                            fit.to_client_y(landing.y),
                            fit.to_client_width(landing.width),
                            fit.to_client_height(landing.height),
                            palette,
                        );
                        stage = stage.child(ghost);
                        let tile = tile_at(dragged_index, display, pointer, false);
                        stage = stage.child(tile);
                    }
                }
            }
            None if self.display_layout_loading() => {
                stage = stage.child(settings_busy_message(
                    "settings-display-layout-loading",
                    "Loading displays",
                    palette,
                ));
            }
            None => {
                stage = stage.child(settings_message("No displays detected", false, palette));
            }
        }
        let mut stage_row = div()
            .id(("settings-display-layout-stage", 0usize))
            .flex()
            .flex_col()
            .w_full()
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                this.level_mut().selected = DISPLAY_LAYOUT_STAGE_ROW;
                cx.notify();
            }))
            .child(stage);
        stage_row = self.mark_selected(
            stage_row,
            display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_STAGE_ROW),
        );
        let resolution_ground = RowGround::of(
            display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_RESOLUTION_ROW),
            self.body_has_focus(),
        );
        let selected_connector: Option<SharedString> = staged
            .selected()
            .map(|display| display.connector.clone().into());
        let options = staged.modes_for_selected();
        let modes_available = !options.is_empty() && staged.modes_writable();
        let staged_mode = staged.selected_id().and_then(|id| staged.staged_mode(id));
        let (mode_word, mode_art) = match staged_mode {
            Some(mode) => (
                mode.label(),
                format!("display-mode:{}x{}", mode.width, mode.height),
            ),
            None => match staged.selected() {
                Some(display) => {
                    let width = u32::try_from(display.width).unwrap_or(0);
                    let height = u32::try_from(display.height).unwrap_or(0);
                    (
                        mode_label(width, height, display.refresh_hz),
                        format!("display-mode:{width}x{height}"),
                    )
                }
                None => (String::new(), String::new()),
            },
        };
        let mode_tag = (modes_available && !mode_word.is_empty()).then(|| {
            settings_tag(
                mode_word,
                SettingsValueTone::Normal,
                resolution_ground,
                palette,
            )
        });
        let mut mode_value = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(qol_theme::SPACE_INSET));
        if staged.pending() {
            mode_value = mode_value.child(settings_action_spinner(
                ("settings-display-layout-spinner", 0usize),
                palette,
            ));
        }
        if modes_available {
            mode_value = mode_value.child(SettingsWell::new(
                ChoiceArt::Picture(mode_art),
                resolution_ground,
                palette,
            ));
        } else {
            mode_value = mode_value.child(settings_description(
                "unavailable",
                resolution_ground,
                palette,
            ));
        }
        let mode_row = SettingsRow::rule(("settings-display-layout-mode", 0usize), palette)
            .selected(
                display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_RESOLUTION_ROW),
                self.body_has_focus(),
            )
            .child(settings_tagged_label_group(
                RESOLUTION_LABEL,
                mode_tag,
                selected_connector.clone(),
                resolution_ground,
                palette,
            ))
            .child(mode_value)
            .opens(modes_available)
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                if !event.standard_click() {
                    return;
                }
                cx.stop_propagation();
                this.level_mut().selected = DISPLAY_LAYOUT_RESOLUTION_ROW;
                this.take_pointer_keys();
                this.open_display_mode_card(cx);
                cx.notify();
            }));
        let mode_control = div().child(mode_row);
        let primary_ground = RowGround::of(
            display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_PRIMARY_ROW),
            self.body_has_focus(),
        );
        let selected_is_primary = staged.selected().map(|display| staged.is_primary(display));
        let primary_value = match selected_is_primary {
            Some(true) => settings_tag(
                "primary",
                SettingsValueTone::Normal,
                primary_ground,
                palette,
            ),
            Some(false) => settings_action_word(
                ("settings-display-layout-primary", 0usize),
                "make primary",
                false,
                primary_ground,
                palette,
            ),
            None => settings_description("unavailable", primary_ground, palette),
        };
        let primary_row =
            SettingsRow::rule(("settings-display-layout-primary-row", 0usize), palette)
                .selected(
                    display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_PRIMARY_ROW),
                    self.body_has_focus(),
                )
                .child(settings_label_group(
                    "Primary display",
                    selected_connector.clone(),
                    primary_ground,
                    palette,
                ))
                .child(primary_value)
                .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                    if !event.standard_click() {
                        return;
                    }
                    cx.stop_propagation();
                    this.level_mut().selected = DISPLAY_LAYOUT_PRIMARY_ROW;
                    this.take_pointer_keys();
                    this.choose_display_layout_primary(cx);
                    cx.notify();
                }));
        let mut primary_body = div()
            .flex()
            .flex_col()
            .gap(px(qol_theme::SPACE_TIGHT))
            .child(primary_row);
        if staged
            .selected()
            .is_some_and(|display| staged.conflicts(&display.id))
        {
            primary_body =
                primary_body.child(SettingsFeedback::new("This display overlaps another", true));
        }
        if let Some(error) = staged.error() {
            primary_body = primary_body.child(SettingsFeedback::new(error.to_string(), true));
        }
        let slider = staged.bindings().slider.clone();
        let brightness_ground = RowGround::of(
            display_layout_row_selected(self.level().selected, DISPLAY_LAYOUT_BRIGHTNESS_ROW),
            self.body_has_focus(),
        );
        let brightness_body = match slider.as_ref() {
            Some(spec) => {
                let selected_display = staged.selected();
                let brightness = selected_display.and_then(|display| display.brightness);
                let value_element = match brightness {
                    Some(value) => {
                        let value = f64::from(value);
                        let fraction = slider_fraction(value, Some(spec.min), Some(spec.max));
                        let percent = slider_percent_label(spec.min, spec.max, value);
                        let display_id = selected_display
                            .map(|display| display.id.clone())
                            .unwrap_or_default();
                        let track_id = display_id.clone();
                        let down_id = display_id.clone();
                        let move_id = display_id;
                        let track_row = self
                            .level()
                            .origin_row
                            .unwrap_or(DISPLAY_LAYOUT_BRIGHTNESS_ROW);
                        slider_track(
                            cx,
                            track_row,
                            track_id,
                            SliderTrackStyle {
                                fraction,
                                percent,
                                ground: brightness_ground,
                                kit: self.kit,
                            },
                            move |panel: &mut SettingsPanelView,
                                  _row: usize,
                                  fraction: f32,
                                  cx: &mut Context<SettingsPanelView>| {
                                panel.level_mut().selected = DISPLAY_LAYOUT_BRIGHTNESS_ROW;
                                panel.take_pointer_keys();
                                panel.set_display_layout_brightness(&down_id, fraction, cx);
                            },
                            move |panel: &mut SettingsPanelView,
                                  _row: usize,
                                  fraction: f32,
                                  cx: &mut Context<SettingsPanelView>| {
                                panel.set_display_layout_brightness(&move_id, fraction, cx);
                                cx.notify();
                            },
                            |_: &mut SettingsPanelView,
                             _: usize,
                             _: &mut Context<SettingsPanelView>| {},
                        )
                        .into_any_element()
                    }
                    None => settings_description("unavailable", brightness_ground, palette)
                        .into_any_element(),
                };
                SettingsRow::rule(("settings-display-layout-brightness", 0usize), palette)
                    .selected(
                        display_layout_row_selected(
                            self.level().selected,
                            DISPLAY_LAYOUT_BRIGHTNESS_ROW,
                        ),
                        self.body_has_focus(),
                    )
                    .child(settings_label_group(
                        "Brightness",
                        selected_connector,
                        brightness_ground,
                        palette,
                    ))
                    .child(value_element)
                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                        if !event.standard_click() {
                            return;
                        }
                        this.level_mut().selected = DISPLAY_LAYOUT_BRIGHTNESS_ROW;
                        this.take_pointer_keys();
                        cx.notify();
                    }))
                    .into_any_element()
            }
            None => div().into_any_element(),
        };
        let rows = [
            (DISPLAY_LAYOUT_STAGE_ROW, stage_row.into_any_element()),
            (DISPLAY_LAYOUT_BRIGHTNESS_ROW, brightness_body),
            (
                DISPLAY_LAYOUT_RESOLUTION_ROW,
                mode_control.into_any_element(),
            ),
            (DISPLAY_LAYOUT_PRIMARY_ROW, primary_body.into_any_element()),
        ];
        let visible = self.current_visible_rows();
        rows.into_iter()
            .filter(|(index, _)| visible.contains(index))
            .map(|(_, row)| row)
            .collect()
    }
}

fn watch_display_layout_drag(window: &mut Window, view: WeakEntity<SettingsPanelView>) {
    let move_view = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let _ = move_view.update(cx, |panel, cx| {
            if panel.display_layout_press.is_none() {
                return;
            }
            if event.dragging() {
                if panel.drag_display_layout_to(event.position) {
                    cx.notify();
                }
            } else {
                panel.finish_display_layout_drag(cx);
                cx.notify();
            }
        });
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
            return;
        }
        let _ = view.update(cx, |panel, cx| {
            if panel.display_layout_press.is_some() {
                panel.finish_display_layout_drag(cx);
                cx.notify();
            }
        });
    });
}

const DISPLAY_LAYOUT_STAGE_ROW: usize = 0;
const DISPLAY_LAYOUT_BRIGHTNESS_ROW: usize = 1;
const DISPLAY_LAYOUT_RESOLUTION_ROW: usize = 2;
const DISPLAY_LAYOUT_PRIMARY_ROW: usize = 3;
const UNWRITABLE_ARRANGEMENT: &str = "This arrangement cannot be written";
const RESOLUTION_LABEL: &str = "Resolution and refresh";
const RESOLUTION_CARD_DESCRIPTION: &str = "Size and refresh for this display.";

pub(super) fn display_mode_tiles(state: &DisplayLayoutState) -> Vec<ChooseTile> {
    let staged_token = state
        .selected_id()
        .and_then(|id| state.staged_mode(id))
        .map(|mode| mode.token);
    state
        .modes_for_selected()
        .into_iter()
        .map(|option| {
            let (name, detail) = label_parts(&option.label);
            ChooseTile {
                value: Some(option.token.to_string()),
                name: name.to_string(),
                detail: detail.map(str::to_string),
                art: TileArt::Picture(format!("display-mode:{}x{}", option.width, option.height)),
                saved: staged_token.map_or(option.current, |token| token == option.token),
            }
        })
        .collect()
}

fn display_layout_row_selected(selected: usize, index: usize) -> bool {
    selected == index
}

fn display_layout_card_row_indices(has_slider: bool) -> Vec<usize> {
    let mut rows = vec![DISPLAY_LAYOUT_STAGE_ROW];
    if has_slider {
        rows.push(DISPLAY_LAYOUT_BRIGHTNESS_ROW);
    }
    rows.extend([DISPLAY_LAYOUT_RESOLUTION_ROW, DISPLAY_LAYOUT_PRIMARY_ROW]);
    rows
}

fn display_layout_card_row(id: &str, label: &str, source: usize) -> Row {
    Row {
        id: id.to_string(),
        section_id: None,
        section_label: None,
        label: label.to_string(),
        description: None,
        placeholder: None,
        variant: None,
        config_key: String::new(),
        default: qol_config::contract::FieldDefault::String(String::new()),
        stream: None,
        action: None,
        visibility: None,
        source,
        control: RowControl::Text(String::new()),
    }
}

fn display_layout_card_level(
    label: &str,
    source: usize,
    state: DisplayLayoutState,
    origin_row: usize,
    destination: SettingsDestination,
    description: Option<String>,
) -> Level {
    let has_slider = state.bindings().slider.is_some();
    let mut rows = vec![display_layout_card_row(
        "display_layout_stage",
        label,
        source,
    )];
    rows.push(display_layout_card_row(
        "display_layout_brightness",
        "Brightness",
        source,
    ));
    rows.push(display_layout_card_row(
        "display_layout_mode",
        RESOLUTION_LABEL,
        source,
    ));
    rows.push(display_layout_card_row(
        "display_layout_primary",
        "Primary display",
        source,
    ));
    let section = RowSection {
        label: label.to_string(),
        description,
        rows: display_layout_card_row_indices(has_slider),
        source,
        device_kind: None,
        page: None,
    };
    let row_bounds = (0..rows.len()).map(|_| Rc::new(Cell::new(None))).collect();
    Level {
        rows,
        sections: vec![section],
        selected: DISPLAY_LAYOUT_STAGE_ROW,
        active_section: None,
        selected_section: 0,
        body_scroll: crate::scroll_list::SelectionScroll::new(),
        active_control: None,
        row_bounds,
        header: LevelHeader::Card(destination),
        origin_row: Some(origin_row),
        object_array: None,
        display_layout: Some(state),
        list_card: false,
        live_card: false,
        choose: None,
        entries: None,
        form: None,
        question: None,
        list_item: None,
    }
}

fn display_layout_card_sync(
    root_rows: &mut [Row],
    level: &mut Level,
    sliding: &dyn Fn(&str) -> bool,
) {
    let Some(origin_row) = level.origin_row else {
        return;
    };
    let Some(RowControl::DisplayLayout(fresh)) = root_rows.get(origin_row).map(|row| &row.control)
    else {
        return;
    };
    let Some(card) = level.display_layout.as_mut() else {
        return;
    };
    let held: Vec<(String, u8)> = card
        .displays()
        .iter()
        .filter(|display| sliding(&display.id))
        .filter_map(|display| Some((display.id.clone(), display.brightness?)))
        .collect();
    card.adopt_fresh(fresh);
    for (display_id, brightness) in held {
        card.set_brightness(&display_id, brightness);
    }
}

fn front_display_layout(stack: &mut [Level]) -> Option<&mut DisplayLayoutState> {
    stack.last_mut()?.display_layout.as_mut()
}

fn toggle_carry(state: &mut DisplayLayoutState, settle: &mut Settle) -> Step {
    if !state.editing() {
        state.set_editing(true);
        settle.lift();
        return Step::Rest;
    }
    state.set_editing(false);
    settle.put_down(state.has_staged_edits())
}

fn lift_tile(state: &mut DisplayLayoutState, settle: &mut Settle, id: &str) -> bool {
    if !state.begin_drag(id) {
        return false;
    }
    state.set_editing(false);
    settle.lift();
    true
}

fn release_tile(state: &mut DisplayLayoutState, settle: &mut Settle) -> (bool, Step) {
    let moved = state.end_drag();
    (moved, settle.put_down(state.has_staged_edits()))
}

fn choose_primary(state: &mut DisplayLayoutState, settle: &mut Settle) -> Step {
    let Some(id) = state.selected_id().map(str::to_string) else {
        return Step::Rest;
    };
    if state.primary_id() == Some(id.as_str()) {
        return Step::Rest;
    }
    state.select(&id);
    state.set_primary();
    state.set_editing(false);
    settle.choose()
}

fn choose_mode(state: &mut DisplayLayoutState, settle: &mut Settle, option: &ModeOption) -> Step {
    state.stage_mode(option);
    state.set_editing(false);
    settle.choose()
}

fn put_everything_back(state: &mut DisplayLayoutState, settle: &mut Settle) -> bool {
    let settled = settle.has_something_to_put_back();
    settle.put_back();
    let staged = state.editing() || state.has_staged_edits();
    state.abort_commit();
    staged || settled
}

fn leave(state: Option<&mut DisplayLayoutState>, settle: &mut Settle) -> Step {
    let carried = settle.phase() == Phase::Carrying;
    let step = settle.leave();
    if let Some(state) = state.filter(|_| carried) {
        state.abort_commit();
    }
    step
}

struct WritePlan {
    steps: Vec<(String, serde_json::Value)>,
    written: Written,
}

fn plan_write(state: &mut DisplayLayoutState) -> Option<WritePlan> {
    if !state.has_staged_edits() {
        return None;
    }
    if !state.is_committable() {
        state.abort_commit();
        state.set_error(Some(UNWRITABLE_ARRANGEMENT.to_string()));
        return None;
    }
    let steps = display_layout_dispatch_steps(state);
    if steps.is_empty() {
        return None;
    }
    let writing = state.writing_kind();
    state.set_writing(Some(writing));
    state.set_error(None);
    Some(WritePlan {
        steps,
        written: state.written(),
    })
}

fn settle_write(
    state: Option<&mut DisplayLayoutState>,
    settle: &mut Settle,
    written: &Written,
    outcome: Option<&str>,
) -> Step {
    let step = settle.written(outcome.is_none());
    let Some(state) = state else {
        return step;
    };
    state.set_writing(None);
    match outcome {
        None => state.finish_write(written),
        Some(message) => {
            state.abort_commit();
            state.set_error(Some(message.to_string()));
        }
    }
    step
}

fn display_layout_card_commit(root_rows: &mut [Row], level: &Level) {
    let Some(origin_row) = level.origin_row else {
        return;
    };
    let Some(card) = level.display_layout.as_ref() else {
        return;
    };
    let Some(RowControl::DisplayLayout(root)) =
        root_rows.get_mut(origin_row).map(|row| &mut row.control)
    else {
        return;
    };
    let mut written = card.clone();
    written.abort_commit();
    **root = written;
}

fn display_layout_dispatch_steps(state: &DisplayLayoutState) -> Vec<(String, serde_json::Value)> {
    let bindings = state.bindings();
    let mut steps = Vec::new();
    for intent in state.pending_mode_intents() {
        let action = match intent.action() {
            "set_mode" => bindings
                .active_action
                .clone()
                .unwrap_or_else(|| intent.action().to_string()),
            _ => bindings.action.clone(),
        };
        steps.push((action, intent.input()));
    }
    if let Some(intent) = state.arrange_intent() {
        steps.push((bindings.action.clone(), intent.input()));
    }
    steps
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayLayoutCardAction {
    Nudge(i32, i32),
    CycleDisplays(i32),
    StepAcross(i32),
    ToggleEditing,
    OpenModePicker,
    ChoosePrimary,
    MoveSelection(i32),
    StepBrightness(i32),
    Consume,
    PutBack,
    FallThrough,
}

fn display_layout_card_action(
    selected: usize,
    editing: bool,
    key: &str,
    shift: bool,
) -> DisplayLayoutCardAction {
    if editing && selected == DISPLAY_LAYOUT_STAGE_ROW {
        let step = nudge_step(shift);
        match key {
            "up" => return DisplayLayoutCardAction::Nudge(0, -step),
            "down" => return DisplayLayoutCardAction::Nudge(0, step),
            "left" => return DisplayLayoutCardAction::Nudge(-step, 0),
            "right" => return DisplayLayoutCardAction::Nudge(step, 0),
            "tab" => return DisplayLayoutCardAction::CycleDisplays(if shift { -1 } else { 1 }),
            _ => {}
        }
    }
    match key {
        "up" => DisplayLayoutCardAction::MoveSelection(-1),
        "down" => DisplayLayoutCardAction::MoveSelection(1),
        "enter" | "return" | "space" => match selected {
            DISPLAY_LAYOUT_STAGE_ROW => DisplayLayoutCardAction::ToggleEditing,
            DISPLAY_LAYOUT_BRIGHTNESS_ROW => DisplayLayoutCardAction::Consume,
            DISPLAY_LAYOUT_RESOLUTION_ROW => DisplayLayoutCardAction::OpenModePicker,
            DISPLAY_LAYOUT_PRIMARY_ROW => DisplayLayoutCardAction::ChoosePrimary,
            _ => DisplayLayoutCardAction::FallThrough,
        },
        "left" | "right" if selected == DISPLAY_LAYOUT_STAGE_ROW => {
            DisplayLayoutCardAction::StepAcross(if key == "left" { -1 } else { 1 })
        }
        "left" | "right" if selected == DISPLAY_LAYOUT_BRIGHTNESS_ROW => {
            DisplayLayoutCardAction::StepBrightness(if key == "left" { -1 } else { 1 })
        }
        "escape" => DisplayLayoutCardAction::PutBack,
        _ => DisplayLayoutCardAction::FallThrough,
    }
}

pub(super) fn arrows_hint(selected: usize, editing: bool) -> Option<&'static str> {
    (selected == DISPLAY_LAYOUT_STAGE_ROW && !editing).then_some("display")
}

pub(super) fn arrow_hints(selected: usize, editing: bool) -> Vec<SettingsHint> {
    match (selected, editing) {
        (DISPLAY_LAYOUT_STAGE_ROW, true) => vec![
            SettingsHint::new(Key::ARROWS, "nudge"),
            SettingsHint::new(Key::TAB, "display"),
        ],
        (DISPLAY_LAYOUT_BRIGHTNESS_ROW, _) => {
            vec![SettingsHint::new(Key::LEFT_RIGHT, "brightness")]
        }
        _ => arrows_hint(selected, editing)
            .map(|label| SettingsHint::new(Key::LEFT_RIGHT, label))
            .into_iter()
            .collect(),
    }
}

pub(super) fn moves_selection(selected: usize, editing: bool) -> bool {
    !(editing && selected == DISPLAY_LAYOUT_STAGE_ROW)
}

pub(super) fn enter_hint(selected: usize, state: &DisplayLayoutState) -> Option<&'static str> {
    match selected {
        DISPLAY_LAYOUT_STAGE_ROW if state.editing() => Some("put down"),
        DISPLAY_LAYOUT_STAGE_ROW => Some("lift"),
        DISPLAY_LAYOUT_RESOLUTION_ROW => Some("choose"),
        DISPLAY_LAYOUT_PRIMARY_ROW => state
            .selected()
            .is_some_and(|display| !state.is_primary(display))
            .then_some("make primary"),
        _ => None,
    }
}

pub(super) fn busy_hint(phase: Phase, writing: Option<Writing>) -> Option<SettingsHint> {
    match (phase, writing) {
        (Phase::Settling, _) => Some(commit::words::settling()),
        (Phase::Idle | Phase::Carrying | Phase::Writing, writing) => writing.map(Writing::hint),
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::display_layout::{DisplayLayoutBindings, DisplayLayoutState};
    use super::super::super::form_nav::adjacent_visible_row;
    use super::super::super::rows::{Row, RowControl};
    use super::super::super::SettingsDestination;
    use super::super::tests::{level, rows, source_section};
    use crate::key::Key;
    use crate::settings_panel::commit::{Phase, Settle, Step, Writing};
    use crate::settings_panel::components::TileArt;

    fn brightness_slider() -> qol_config::contract::RowSliderSpec {
        serde_json::from_value(serde_json::json!({
            "value_from": "brightness",
            "min": 0,
            "max": 100,
            "step": 5,
            "action": "set_brightness",
            "input": { "id": "{id}", "value": "{value}" },
        }))
        .expect("brightness slider spec")
    }

    fn display_layout_state() -> DisplayLayoutState {
        let mut state = DisplayLayoutState::new(DisplayLayoutBindings::new(
            "layout",
            Some("modes".to_string()),
            "arrange",
            Some("set_mode".to_string()),
            Some(brightness_slider()),
        ));
        state.set_viewport(
            624.0,
            super::super::super::PANEL_DISPLAY_LAYOUT_HEIGHT,
            super::DISPLAY_LAYOUT_STAGE_PAD,
        );
        state.load_layout(&serde_json::json!([
            {
                "id": "alpha",
                "connector": "card0-DP-1",
                "x": 0,
                "y": 0,
                "width": 3840,
                "height": 2160,
                "refresh_hz": 60,
                "primary": true,
                "brightness": 80,
            },
            {
                "id": "beta",
                "connector": "card0-DP-2",
                "x": 3840,
                "y": 0,
                "width": 1920,
                "height": 1080,
                "refresh_hz": 60,
                "primary": false,
                "brightness": 40,
            }
        ]));
        state
    }

    fn display_layout_state_without_slider() -> DisplayLayoutState {
        let mut state = DisplayLayoutState::new(DisplayLayoutBindings::new(
            "layout",
            Some("modes".to_string()),
            "arrange",
            Some("set_mode".to_string()),
            None,
        ));
        state.set_viewport(
            624.0,
            super::super::super::PANEL_DISPLAY_LAYOUT_HEIGHT,
            super::DISPLAY_LAYOUT_STAGE_PAD,
        );
        state.load_layout(&serde_json::json!([{
            "id": "alpha",
            "connector": "card0-DP-1",
            "x": 0,
            "y": 0,
            "width": 3840,
            "height": 2160,
            "refresh_hz": 60,
            "primary": true,
        }]));
        state
    }

    fn display_layout_row() -> Row {
        let mut row = rows(&[false]).remove(0);
        row.id = "arrangement".into();
        row.label = "Arrangement".into();
        row.control = RowControl::DisplayLayout(Box::new(display_layout_state()));
        row
    }

    fn display_layout_mode_rows() -> serde_json::Value {
        serde_json::json!([{
            "id": "beta#7",
            "display_id": "beta",
            "connector": "card0-DP-2",
            "token": 7,
            "width": 2560,
            "height": 1440,
            "refresh_hz": 60,
            "label": "2560x1440@60",
            "detail": "available mode",
            "current": false,
            "writable": true,
            "selectable": true,
        }])
    }

    #[test]
    fn the_slider_binding_decides_whether_the_brightness_row_exists() {
        let with_slider = super::display_layout_card_level(
            "Displays",
            0,
            display_layout_state(),
            0,
            SettingsDestination::from_static("Displays"),
            None,
        );
        assert_eq!(with_slider.sections[0].rows.len(), 4);
        assert_eq!(with_slider.sections[0].rows, vec![0, 1, 2, 3]);
        let mut selected = super::DISPLAY_LAYOUT_STAGE_ROW;
        let mut walked = vec![selected];
        for _ in 0..3 {
            selected = adjacent_visible_row(&with_slider.sections[0].rows, selected, 1);
            walked.push(selected);
        }
        assert_eq!(
            walked,
            vec![0, 1, 2, 3],
            "navigation walks every row in order"
        );

        let without_slider = super::display_layout_card_level(
            "Displays",
            0,
            display_layout_state_without_slider(),
            0,
            SettingsDestination::from_static("Displays"),
            None,
        );
        assert_eq!(without_slider.sections[0].rows.len(), 3);
        assert_eq!(
            without_slider.sections[0].rows,
            vec![0, 2, 3],
            "the brightness row is skipped without a slider binding"
        );
        assert_eq!(
            adjacent_visible_row(
                &without_slider.sections[0].rows,
                super::DISPLAY_LAYOUT_STAGE_ROW,
                1
            ),
            super::DISPLAY_LAYOUT_RESOLUTION_ROW
        );
    }

    #[test]
    fn a_display_layout_card_level_exposes_four_rows_and_starts_on_the_stage() {
        let mut state = display_layout_state();
        state.load_modes(&display_layout_mode_rows());
        let card = super::display_layout_card_level(
            "Displays",
            2,
            state,
            4,
            SettingsDestination::from_static("Displays"),
            None,
        );
        assert_eq!(card.origin_row, Some(4));
        assert_eq!(card.selected, super::DISPLAY_LAYOUT_STAGE_ROW);
        assert_eq!(card.rows.len(), 4);
        let labels: Vec<&str> = card.rows.iter().map(|row| row.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Displays",
                "Brightness",
                "Resolution and refresh",
                "Primary display",
            ]
        );
        let ids: Vec<&str> = card.rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "display_layout_stage",
                "display_layout_brightness",
                "display_layout_mode",
                "display_layout_primary",
            ]
        );
        assert!(card.rows.iter().all(|row| row.source == 2));
        for row in &card.rows {
            assert!(matches!(&row.control, RowControl::Text(value) if value.is_empty()));
        }
        assert_eq!(card.sections.len(), 1);
        assert_eq!(card.sections[0].rows, vec![0, 1, 2, 3]);
        assert_eq!(card.row_bounds.len(), 4);
        let state = card.display_layout.as_ref().expect("card state");
        assert_eq!(state.displays().len(), 2);
        assert_eq!(state.modes_for("beta").len(), 1);
        assert_eq!(super::super::card_enter_hint(&card), Some("lift"));
    }

    #[test]
    fn only_the_selected_card_row_paints_selected() {
        let card = super::display_layout_card_level(
            "Arrangement",
            0,
            display_layout_state(),
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        for selected in 0..card.rows.len() {
            let painted: Vec<usize> = (0..card.rows.len())
                .filter(|index| super::display_layout_row_selected(selected, *index))
                .collect();
            assert_eq!(painted, vec![selected]);
        }
    }

    #[test]
    fn up_and_down_move_the_card_selection_until_the_stage_is_editing() {
        let card = super::display_layout_card_level(
            "Arrangement",
            0,
            display_layout_state(),
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        let visible = card.sections[0].rows.clone();
        assert_eq!(
            adjacent_visible_row(&visible, card.selected, 1),
            super::DISPLAY_LAYOUT_BRIGHTNESS_ROW
        );
        assert_eq!(
            adjacent_visible_row(&visible, card.selected, -1),
            super::DISPLAY_LAYOUT_STAGE_ROW
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, false, "down", false),
            super::DisplayLayoutCardAction::MoveSelection(1)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, false, "up", false),
            super::DisplayLayoutCardAction::MoveSelection(-1)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "down", false),
            super::DisplayLayoutCardAction::Nudge(0, 10)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "down", true),
            super::DisplayLayoutCardAction::Nudge(0, 1)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "up", false),
            super::DisplayLayoutCardAction::Nudge(0, -10)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "left", false),
            super::DisplayLayoutCardAction::Nudge(-10, 0)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "right", true),
            super::DisplayLayoutCardAction::Nudge(1, 0)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "tab", false),
            super::DisplayLayoutCardAction::CycleDisplays(1)
        );
        assert_eq!(
            super::display_layout_card_action(card.selected, true, "tab", true),
            super::DisplayLayoutCardAction::CycleDisplays(-1)
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_RESOLUTION_ROW,
                true,
                "down",
                false,
            ),
            super::DisplayLayoutCardAction::MoveSelection(1),
            "edit mode only nudges while the stage row is selected"
        );
    }

    #[test]
    fn the_display_layout_card_walks_the_four_rows_without_wrapping() {
        let mut card = super::display_layout_card_level(
            "Displays",
            0,
            display_layout_state(),
            0,
            SettingsDestination::from_static("Displays"),
            None,
        );
        let down = super::DisplayLayoutCardAction::MoveSelection(1);
        let rows = card.sections[0].rows.clone();
        for expected in [
            super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
            super::DISPLAY_LAYOUT_RESOLUTION_ROW,
            super::DISPLAY_LAYOUT_PRIMARY_ROW,
        ] {
            assert_eq!(
                super::display_layout_card_action(card.selected, false, "down", false),
                down
            );
            card.selected = adjacent_visible_row(&rows, card.selected, 1);
            assert_eq!(card.selected, expected);
            let painted: Vec<usize> = (0..card.rows.len())
                .filter(|index| super::display_layout_row_selected(card.selected, *index))
                .collect();
            assert_eq!(painted, vec![expected]);
        }
        assert_eq!(
            super::display_layout_card_action(card.selected, false, "down", false),
            down
        );
        assert_eq!(
            adjacent_visible_row(&rows, card.selected, 1),
            super::DISPLAY_LAYOUT_PRIMARY_ROW,
            "down at the primary row stays"
        );
        assert_eq!(
            super::display_layout_card_action(super::DISPLAY_LAYOUT_STAGE_ROW, false, "up", false,),
            super::DisplayLayoutCardAction::MoveSelection(-1)
        );
        assert_eq!(
            adjacent_visible_row(&rows, super::DISPLAY_LAYOUT_STAGE_ROW, -1),
            super::DISPLAY_LAYOUT_STAGE_ROW,
            "up at the stage row stays"
        );
    }

    #[test]
    fn enter_on_a_card_row_targets_that_row() {
        let cases = [
            (
                super::DISPLAY_LAYOUT_STAGE_ROW,
                super::DisplayLayoutCardAction::ToggleEditing,
            ),
            (
                super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
                super::DisplayLayoutCardAction::Consume,
            ),
            (
                super::DISPLAY_LAYOUT_RESOLUTION_ROW,
                super::DisplayLayoutCardAction::OpenModePicker,
            ),
            (
                super::DISPLAY_LAYOUT_PRIMARY_ROW,
                super::DisplayLayoutCardAction::ChoosePrimary,
            ),
        ];
        for (selected, expected) in cases {
            for key in ["enter", "return", "space"] {
                assert_eq!(
                    super::display_layout_card_action(selected, false, key, false),
                    expected,
                    "key: {key} row: {selected}"
                );
            }
        }
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_STAGE_ROW,
                true,
                "enter",
                false,
            ),
            super::DisplayLayoutCardAction::ToggleEditing
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
                false,
                "left",
                false,
            ),
            super::DisplayLayoutCardAction::StepBrightness(-1)
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
                false,
                "right",
                false,
            ),
            super::DisplayLayoutCardAction::StepBrightness(1)
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_PRIMARY_ROW,
                false,
                "left",
                false,
            ),
            super::DisplayLayoutCardAction::FallThrough
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_PRIMARY_ROW,
                false,
                "right",
                false,
            ),
            super::DisplayLayoutCardAction::FallThrough
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_STAGE_ROW,
                false,
                "left",
                false
            ),
            super::DisplayLayoutCardAction::StepAcross(-1)
        );
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_STAGE_ROW,
                false,
                "right",
                false
            ),
            super::DisplayLayoutCardAction::StepAcross(1)
        );
        assert_eq!(
            super::arrows_hint(super::DISPLAY_LAYOUT_STAGE_ROW, false),
            Some("display")
        );
        assert_eq!(
            super::arrows_hint(super::DISPLAY_LAYOUT_STAGE_ROW, true),
            None
        );
        assert_eq!(
            super::arrows_hint(super::DISPLAY_LAYOUT_BRIGHTNESS_ROW, false),
            None
        );
        let labels = |selected: usize, editing: bool| {
            super::arrow_hints(selected, editing)
                .into_iter()
                .map(|hint| (hint.key, hint.label.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(super::DISPLAY_LAYOUT_STAGE_ROW, false),
            [(Some(Key::LEFT_RIGHT), "display".to_string())]
        );
        assert_eq!(
            labels(super::DISPLAY_LAYOUT_STAGE_ROW, true),
            [
                (Some(Key::ARROWS), "nudge".to_string()),
                (Some(Key::TAB), "display".to_string())
            ]
        );
        for editing in [false, true] {
            assert_eq!(
                labels(super::DISPLAY_LAYOUT_BRIGHTNESS_ROW, editing),
                [(Some(Key::LEFT_RIGHT), "brightness".to_string())]
            );
        }
        assert!(labels(super::DISPLAY_LAYOUT_PRIMARY_ROW, false).is_empty());
        assert!(!super::moves_selection(
            super::DISPLAY_LAYOUT_STAGE_ROW,
            true
        ));
        assert!(super::moves_selection(
            super::DISPLAY_LAYOUT_STAGE_ROW,
            false
        ));
        assert!(super::moves_selection(
            super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
            true
        ));
        assert_eq!(
            super::display_layout_card_action(
                super::DISPLAY_LAYOUT_RESOLUTION_ROW,
                false,
                "right",
                false,
            ),
            super::DisplayLayoutCardAction::FallThrough,
            "the panel has no horizontal select convention to follow"
        );
    }

    #[test]
    fn escape_puts_everything_back_whether_carrying_or_not() {
        for row in [
            super::DISPLAY_LAYOUT_STAGE_ROW,
            super::DISPLAY_LAYOUT_BRIGHTNESS_ROW,
            super::DISPLAY_LAYOUT_RESOLUTION_ROW,
            super::DISPLAY_LAYOUT_PRIMARY_ROW,
        ] {
            for editing in [false, true] {
                assert_eq!(
                    super::display_layout_card_action(row, editing, "escape", false),
                    super::DisplayLayoutCardAction::PutBack,
                    "row: {row} editing: {editing}"
                );
            }
        }
    }

    #[test]
    fn the_card_enter_hint_follows_the_selected_row() {
        let cases = [
            (super::DISPLAY_LAYOUT_STAGE_ROW, Some("lift")),
            (super::DISPLAY_LAYOUT_BRIGHTNESS_ROW, None),
            (super::DISPLAY_LAYOUT_RESOLUTION_ROW, Some("choose")),
            (super::DISPLAY_LAYOUT_PRIMARY_ROW, None),
        ];
        for (selected, expected) in cases {
            let mut card = super::display_layout_card_level(
                "Displays",
                0,
                display_layout_state(),
                0,
                SettingsDestination::from_static("Displays"),
                None,
            );
            card.selected = selected;
            assert_eq!(
                super::super::card_enter_hint(&card),
                expected,
                "row: {selected}"
            );
        }
        let mut state = display_layout_state();
        state.select("beta");
        assert_eq!(
            super::enter_hint(super::DISPLAY_LAYOUT_PRIMARY_ROW, &state),
            Some("make primary")
        );
        state.set_editing(true);
        assert_eq!(
            super::enter_hint(super::DISPLAY_LAYOUT_STAGE_ROW, &state),
            Some("put down")
        );
    }

    #[test]
    fn a_write_dispatches_set_mode_before_arrange() {
        let mut state = display_layout_state();
        state.load_modes(&display_layout_mode_rows());
        let option = state.modes_for("beta").remove(0);
        assert!(state.stage_mode(&option).is_some());
        assert!(state.select("beta"));
        assert!(state.nudge(0, -10));
        let steps = super::display_layout_dispatch_steps(&state);
        assert_eq!(
            steps,
            vec![
                (
                    "set_mode".to_string(),
                    serde_json::json!({
                        "id": "beta",
                        "token": 7,
                        "width": 2560,
                        "height": 1440,
                        "refresh": 60,
                    })
                ),
                (
                    "arrange".to_string(),
                    serde_json::json!({
                        "placements": [
                            { "id": "alpha", "x": 0, "y": 10 },
                            { "id": "beta", "x": 3840, "y": 0 },
                        ],
                        "primary": "alpha",
                    })
                ),
            ]
        );
    }

    #[test]
    fn popping_the_card_leaves_the_root_state_untouched() {
        let mut root = level(0);
        root.rows = vec![display_layout_row()];
        root.sections = vec![source_section("Arrangement", 0, vec![0])];
        let mut card_state = display_layout_state();
        assert!(card_state.select("beta"));
        assert!(card_state.nudge(0, 33));
        let card = super::display_layout_card_level(
            "Arrangement",
            0,
            card_state,
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        let mut stack = vec![root, card];
        assert!(super::super::pop_level(&mut stack).is_some());
        let RowControl::DisplayLayout(root_state) = &stack[0].rows[0].control else {
            panic!("expected the root display layout row");
        };
        let beta = root_state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        assert_eq!(beta.y, 0, "popping never writes an unsettled edit");
        assert!(root_state.staged_mode("beta").is_none());
    }

    #[test]
    fn a_successful_write_replaces_the_committed_root_baseline() {
        let mut root = vec![display_layout_row()];
        let mut card_state = display_layout_state();
        assert!(card_state.select("beta"));
        assert!(card_state.nudge(0, 33));
        let written = card_state.written();
        card_state.finish_write(&written);
        let card = super::display_layout_card_level(
            "Arrangement",
            0,
            card_state,
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        super::display_layout_card_commit(&mut root, &card);
        let RowControl::DisplayLayout(root_state) = &root[0].control else {
            panic!("expected the root display layout row");
        };
        let beta = root_state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        assert_eq!(beta.y, 33);
        assert!(!root_state.has_staged_edits());
    }

    #[test]
    fn a_layout_poll_merges_fresh_geometry_into_the_open_card() {
        let mut root = vec![display_layout_row()];
        let mut card_state = display_layout_state();
        assert!(card_state.select("beta"));
        assert!(card_state.nudge(0, 21));
        let mut card = super::display_layout_card_level(
            "Arrangement",
            0,
            card_state,
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        let RowControl::DisplayLayout(fresh) = &mut root[0].control else {
            panic!("expected the root display layout row");
        };
        fresh.load_layout(&serde_json::json!([
            {
                "id": "alpha",
                "connector": "card0-DP-1",
                "x": 0,
                "y": 0,
                "width": 3840,
                "height": 2160,
                "refresh_hz": 60,
                "primary": true,
            },
            {
                "id": "beta",
                "connector": "card0-DP-2",
                "x": 2000,
                "y": 0,
                "width": 1920,
                "height": 1080,
                "refresh_hz": 60,
                "primary": false,
                "brightness": 55,
            }
        ]));
        super::display_layout_card_sync(&mut root, &mut card, &|_| false);
        let state = card.display_layout.as_ref().expect("card state");
        let beta = state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        assert_eq!(beta.x, 2000, "fresh geometry lands");
        assert_eq!(state.rect_of(beta).y, 21, "the staged edit survives");
        assert_eq!(beta.brightness, Some(55), "brightness follows the poll");
    }

    #[test]
    fn a_layout_poll_leaves_the_brightness_being_slid() {
        let mut root = vec![display_layout_row()];
        let mut card_state = display_layout_state();
        assert!(card_state.set_brightness("beta", 90));
        let mut card = super::display_layout_card_level(
            "Arrangement",
            0,
            card_state,
            0,
            SettingsDestination::from_static("Arrangement"),
            None,
        );
        let RowControl::DisplayLayout(fresh) = &mut root[0].control else {
            panic!("expected the root display layout row");
        };
        fresh.load_layout(&serde_json::json!([
            {
                "id": "alpha",
                "connector": "card0-DP-1",
                "x": 0,
                "y": 0,
                "width": 3840,
                "height": 2160,
                "refresh_hz": 60,
                "primary": true,
                "brightness": 20,
            },
            {
                "id": "beta",
                "connector": "card0-DP-2",
                "x": 2000,
                "y": 0,
                "width": 1920,
                "height": 1080,
                "refresh_hz": 60,
                "primary": false,
                "brightness": 40,
            }
        ]));
        super::display_layout_card_sync(&mut root, &mut card, &|id| id == "beta");
        let state = card.display_layout.as_ref().expect("card state");
        let brightness = |id: &str| {
            state
                .displays()
                .iter()
                .find(|display| display.id == id)
                .and_then(|display| display.brightness)
        };
        let beta_x = state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .map(|display| display.x);
        assert_eq!(beta_x, Some(2000), "fresh geometry still lands");
        assert_eq!(
            brightness("beta"),
            Some(90),
            "the slid value survives the poll"
        );
        assert_eq!(
            brightness("alpha"),
            Some(20),
            "other displays follow the poll"
        );
    }

    fn beta_y(state: &DisplayLayoutState) -> i32 {
        let beta = state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        state.rect_of(beta).y
    }

    fn host_beta_y(state: &DisplayLayoutState) -> i32 {
        state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta")
            .y
    }

    fn carry_beta_down(state: &mut DisplayLayoutState, settle: &mut Settle, by: i32) -> Step {
        assert!(state.select("beta"));
        assert_eq!(super::toggle_carry(state, settle), Step::Rest);
        assert!(state.nudge(0, by));
        super::toggle_carry(state, settle)
    }

    #[test]
    fn putting_a_carried_display_down_arms_the_settle_and_the_stage_follows() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert_eq!(settle.phase(), Phase::Carrying);
        assert!(state.editing());
        assert!(state.nudge(0, 12));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Arm(1));
        assert_eq!(settle.phase(), Phase::Settling);
        assert!(!state.editing());
        assert_eq!(beta_y(&state), 12, "the drawn stage follows the moved tile");
        assert_eq!(host_beta_y(&state), 0, "the host has not been written");
    }

    #[test]
    fn lifting_and_putting_down_without_a_move_arms_nothing() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn another_move_starts_the_three_seconds_again_and_only_the_last_one_writes() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert_eq!(carry_beta_down(&mut state, &mut settle, 12), Step::Arm(1));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert_eq!(settle.phase(), Phase::Carrying);
        assert_eq!(
            settle.elapsed(1),
            Step::Rest,
            "a lifted display is not written"
        );
        assert!(state.nudge(0, 8));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Arm(2));
        assert_eq!(settle.elapsed(1), Step::Rest);
        assert_eq!(settle.elapsed(2), Step::Write);
        let plan = super::plan_write(&mut state).expect("a plan");
        assert_eq!(
            state.writing(),
            Some(Writing::Arrangement),
            "the hint bar says what is being written"
        );
        let arrange = plan.steps.last().expect("an arrange step");
        assert_eq!(arrange.0, "arrange");
        assert_eq!(arrange.1["placements"][1]["y"], 20);
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &plan.written, None),
            Step::Rest
        );
        assert_eq!(host_beta_y(&state), 20);
        assert!(!state.has_staged_edits());
        assert_eq!(state.writing(), None);
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn escape_puts_every_display_back_while_carrying_and_while_settling() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert!(state.nudge(0, 9));
        assert!(super::put_everything_back(&mut state, &mut settle));
        assert!(!state.editing());
        assert!(!state.has_staged_edits());
        assert_eq!(settle.phase(), Phase::Idle);
        assert_eq!(carry_beta_down(&mut state, &mut settle, 9), Step::Arm(1));
        assert!(super::put_everything_back(&mut state, &mut settle));
        assert_eq!(beta_y(&state), 0);
        assert_eq!(settle.phase(), Phase::Idle);
        assert_eq!(settle.elapsed(1), Step::Rest, "the settle never writes");
        assert!(
            !super::put_everything_back(&mut state, &mut settle),
            "with nothing to put back escape falls through to the pop"
        );
    }

    #[test]
    fn leaving_with_a_settle_armed_writes_at_once_and_leaving_mid_carry_puts_back() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert_eq!(carry_beta_down(&mut state, &mut settle, 12), Step::Arm(1));
        assert_eq!(super::leave(Some(&mut state), &mut settle), Step::Write);
        assert_eq!(settle.phase(), Phase::Writing);
        assert!(state.has_staged_edits(), "the write still has to run");
        assert_eq!(settle.elapsed(1), Step::Rest);

        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::toggle_carry(&mut state, &mut settle), Step::Rest);
        assert!(state.nudge(0, 12));
        assert_eq!(super::leave(Some(&mut state), &mut settle), Step::Rest);
        assert!(
            !state.has_staged_edits(),
            "a display never put down is put back"
        );
        assert_eq!(settle.phase(), Phase::Idle);

        let mut settle = Settle::default();
        assert_eq!(super::leave(None, &mut settle), Step::Rest);
    }

    #[test]
    fn a_resolution_choice_while_a_move_settles_writes_everything_in_one_run() {
        let mut state = display_layout_state();
        state.load_modes(&display_layout_mode_rows());
        let mut settle = Settle::default();
        assert_eq!(carry_beta_down(&mut state, &mut settle, 12), Step::Arm(1));
        let option = state.modes_for("beta").remove(0);
        assert_eq!(
            super::choose_mode(&mut state, &mut settle, &option),
            Step::Write
        );
        assert_eq!(settle.elapsed(1), Step::Rest);
        let plan = super::plan_write(&mut state).expect("a plan");
        let actions: Vec<&str> = plan
            .steps
            .iter()
            .map(|(action, _)| action.as_str())
            .collect();
        assert_eq!(actions, ["set_mode", "arrange"]);
        assert_eq!(plan.steps[0].1["token"], 7);
        assert_eq!(plan.steps[1].1["placements"][1]["y"], 12);
        assert_eq!(state.writing(), Some(Writing::Resolution));
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &plan.written, None),
            Step::Rest
        );
        assert!(!state.has_staged_edits());
        let beta = state
            .displays()
            .iter()
            .find(|display| display.id == "beta")
            .expect("beta");
        assert_eq!((beta.width, beta.height, beta.y), (2560, 1440, 12));
    }

    #[test]
    fn choosing_the_primary_writes_at_once_and_only_when_it_changes() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("alpha"));
        assert_eq!(
            super::choose_primary(&mut state, &mut settle),
            Step::Rest,
            "the primary display is already primary"
        );
        assert_eq!(settle.phase(), Phase::Idle);
        assert!(state.select("beta"));
        assert_eq!(super::choose_primary(&mut state, &mut settle), Step::Write);
        let plan = super::plan_write(&mut state).expect("a plan");
        assert_eq!(state.writing(), Some(Writing::Primary));
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].1["primary"], "beta");
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &plan.written, None),
            Step::Rest
        );
        assert_eq!(state.primary_id(), Some("beta"));
        assert!(!state.has_staged_edits());
    }

    #[test]
    fn a_change_made_during_a_write_is_written_when_that_write_ends() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::choose_primary(&mut state, &mut settle), Step::Write);
        let first = super::plan_write(&mut state).expect("the first plan");
        assert_eq!(carry_beta_down(&mut state, &mut settle, 15), Step::Arm(1));
        assert_eq!(
            settle.elapsed(1),
            Step::Rest,
            "the settle ends while the first write is in flight"
        );
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &first.written, None),
            Step::Write,
            "the waiting change is written as the write ends"
        );
        assert_eq!(state.primary_id(), Some("beta"));
        assert!(
            state.has_staged_edits(),
            "the newer move was not part of the first write"
        );
        let second = super::plan_write(&mut state).expect("the second plan");
        assert_eq!(state.writing(), Some(Writing::Arrangement));
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &second.written, None),
            Step::Rest
        );
        assert_eq!(host_beta_y(&state), 15);
        assert!(!state.has_staged_edits());
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn a_move_put_down_during_a_write_is_still_written_after_the_card_is_left() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::choose_primary(&mut state, &mut settle), Step::Write);
        let first = super::plan_write(&mut state).expect("the first plan");
        assert_eq!(carry_beta_down(&mut state, &mut settle, 15), Step::Arm(1));
        assert!(!settle.has_a_write_waiting());
        assert_eq!(super::leave(Some(&mut state), &mut settle), Step::Rest);
        assert!(
            settle.has_a_write_waiting(),
            "the move waits behind the write in flight"
        );
        let mut left = state.clone();
        assert_eq!(
            super::settle_write(Some(&mut left), &mut settle, &first.written, None),
            Step::Write,
            "the state kept from the closed card is written as the write ends"
        );
        let second = super::plan_write(&mut left).expect("the plan of the kept state");
        assert_eq!(
            super::settle_write(Some(&mut left), &mut settle, &second.written, None),
            Step::Rest
        );
        assert_eq!(host_beta_y(&left), 15);
        assert!(!settle.has_a_write_waiting());
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn a_failed_write_shows_its_error_and_goes_back_to_what_the_host_has() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert_eq!(carry_beta_down(&mut state, &mut settle, 12), Step::Arm(1));
        assert_eq!(settle.elapsed(1), Step::Write);
        let plan = super::plan_write(&mut state).expect("a plan");
        assert_eq!(
            super::settle_write(
                Some(&mut state),
                &mut settle,
                &plan.written,
                Some("the display refused the arrangement"),
            ),
            Step::Rest
        );
        assert_eq!(state.error(), Some("the display refused the arrangement"));
        assert!(!state.has_staged_edits());
        assert_eq!(beta_y(&state), 0);
        assert_eq!(state.writing(), None);
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn a_failed_write_forgets_what_waited_behind_it() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(state.select("beta"));
        assert_eq!(super::choose_primary(&mut state, &mut settle), Step::Write);
        let plan = super::plan_write(&mut state).expect("a plan");
        assert_eq!(carry_beta_down(&mut state, &mut settle, 15), Step::Arm(1));
        assert_eq!(settle.elapsed(1), Step::Rest);
        assert_eq!(
            super::settle_write(Some(&mut state), &mut settle, &plan.written, Some("no")),
            Step::Rest
        );
        assert!(!state.has_staged_edits());
        assert_eq!(settle.phase(), Phase::Idle);
    }

    #[test]
    fn an_arrangement_the_host_cannot_take_is_put_back_with_a_sentence() {
        let mut state = display_layout_state();
        state.load_layout(&serde_json::json!([
            {
                "id": "alpha", "connector": "card0-DP-1", "x": 0, "y": 0,
                "width": 3840, "height": 2160, "refresh_hz": 60, "primary": true,
            },
            {
                "id": "beta", "connector": "card0-DP-2", "x": 3840, "y": 0,
                "width": 1920, "height": 1080, "refresh_hz": 60, "primary": true,
            }
        ]));
        assert!(state.select("beta"));
        assert!(state.nudge(0, 12));
        assert!(state.has_staged_edits());
        assert!(super::plan_write(&mut state).is_none());
        assert!(!state.has_staged_edits());
        assert_eq!(state.error(), Some(super::UNWRITABLE_ARRANGEMENT));
    }

    #[test]
    fn a_write_with_nothing_staged_plans_nothing() {
        let mut state = display_layout_state();
        assert!(super::plan_write(&mut state).is_none());
        assert_eq!(state.writing(), None);
    }

    #[test]
    fn a_mouse_drag_is_lift_move_and_put_down_in_one() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(super::lift_tile(&mut state, &mut settle, "beta"));
        assert_eq!(settle.phase(), Phase::Carrying);
        assert!(!state.editing());
        assert!(state.drag_delta(0.0, 150.0));
        assert_eq!(
            super::release_tile(&mut state, &mut settle),
            (true, Step::Arm(1))
        );
        assert_eq!(settle.phase(), Phase::Settling);
        assert!(!super::lift_tile(&mut state, &mut settle, "missing"));
    }

    #[test]
    fn a_click_on_a_tile_with_nothing_moved_arms_nothing() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert!(super::lift_tile(&mut state, &mut settle, "beta"));
        assert_eq!(
            super::release_tile(&mut state, &mut settle),
            (false, Step::Rest)
        );
        assert_eq!(settle.phase(), Phase::Idle);
        assert_eq!(state.selected_id(), Some("beta"));
    }

    #[test]
    fn a_click_on_a_tile_while_settling_starts_the_three_seconds_again() {
        let mut state = display_layout_state();
        let mut settle = Settle::default();
        assert_eq!(carry_beta_down(&mut state, &mut settle, 12), Step::Arm(1));
        assert!(super::lift_tile(&mut state, &mut settle, "alpha"));
        assert_eq!(settle.elapsed(1), Step::Rest);
        assert_eq!(
            super::release_tile(&mut state, &mut settle),
            (false, Step::Arm(2))
        );
        assert_eq!(beta_y(&state), 12, "the settled move stays put");
    }

    #[test]
    fn the_hint_bar_says_what_is_settling_or_being_written() {
        use crate::settings_panel::commit::Phase::{Carrying, Idle, Settling, Writing as Busy};
        let cases = [
            (Idle, None, None),
            (Carrying, None, None),
            (Settling, None, Some("writes in 3 s")),
            (Settling, Some(Writing::Resolution), Some("writes in 3 s")),
            (
                Busy,
                Some(Writing::Arrangement),
                Some("writing the arrangement"),
            ),
            (
                Busy,
                Some(Writing::Resolution),
                Some("changing the resolution"),
            ),
            (
                Busy,
                Some(Writing::Primary),
                Some("setting the primary display"),
            ),
            (
                Carrying,
                Some(Writing::Arrangement),
                Some("writing the arrangement"),
            ),
            (Busy, None, None),
        ];
        for (phase, writing, expected) in cases {
            let hint = super::busy_hint(phase, writing);
            assert_eq!(
                hint.as_ref().map(|hint| hint.label.to_string()),
                expected.map(str::to_string),
                "case: {phase:?} {writing:?}"
            );
            assert!(
                hint.as_ref()
                    .is_none_or(|hint| hint.busy && hint.key.is_none()),
                "case: {phase:?} {writing:?}"
            );
        }
    }

    #[test]
    fn display_mode_tiles_tick_the_staged_mode_else_the_current_one() {
        let mut state = display_layout_state();
        state.load_modes(&serde_json::json!([
            {
                "id": "alpha#11",
                "display_id": "alpha",
                "connector": "card0-DP-1",
                "token": 11,
                "width": 3840,
                "height": 2160,
                "refresh_hz": 60,
                "label": "3840x2160 \u{00b7} 60 Hz",
                "detail": "current mode",
                "current": true,
                "writable": true,
                "selectable": false,
            },
            {
                "id": "alpha#12",
                "display_id": "alpha",
                "connector": "card0-DP-1",
                "token": 12,
                "width": 2560,
                "height": 1440,
                "refresh_hz": 165,
                "label": "2560x1440 \u{00b7} 165 Hz",
                "detail": "available mode",
                "current": false,
                "writable": true,
                "selectable": true,
            }
        ]));
        let tiles = super::display_mode_tiles(&state);
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].value.as_deref(), Some("11"));
        assert_eq!(tiles[0].name, "3840x2160");
        assert_eq!(tiles[0].detail.as_deref(), Some("60 Hz"));
        assert_eq!(
            tiles[0].art,
            TileArt::Picture("display-mode:3840x2160".to_string())
        );
        assert!(tiles[0].saved);
        assert!(!tiles[1].saved, "the current mode opens ticked");
        let option = state.modes_for("alpha").remove(1);
        assert!(state.stage_mode(&option).is_some());
        let tiles = super::display_mode_tiles(&state);
        assert!(!tiles[0].saved);
        assert!(tiles[1].saved, "the staged mode takes the tick");
    }
}
