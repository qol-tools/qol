use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, px, rgb, size, AnyElement, App, ClickEvent, Context, Div, EventEmitter, FocusHandle,
    Focusable, KeyDownEvent, MouseMoveEvent, Pixels, RenderImage, SharedString, Size, Stateful,
    Window,
};
use qol_theme::{
    TextStyle, HEIGHT_CONTROL, HEIGHT_HINT_BAR, LINE, SPACE_CELL, SPACE_INSET, SPACE_PAD,
    SPACE_TIGHT,
};

use super::arrange;
use super::grid::{self, GridLayout};
use super::keys::{pressed, GridCommand, GridMoment, ANSWERS, MOVES};
use super::model::{GridEvent, GroupLayout, SourceGroup, SourceTile, TileRect};
use super::navigate::{self, Direction};
use super::selection;
use super::tiles;
use crate::image_registry::REGISTRY;
use crate::kit::{kit, Kit};
use crate::scroll_list::SelectionScroll;
use crate::scrollbar::ScrollSource;
use crate::surface::{PanelDragArea, SurfaceDismisser};
use crate::text::TextStyled;

const TILE_WIDTH: f32 = 320.0;
const GRID_COLUMNS: usize = 3;
const EMPTY_HEIGHT: f32 = 160.0;
const GRID_ROWS_SHOWN: usize = 2;

pub struct SourceGrid {
    heading: SharedString,
    groups: Vec<SourceGroup>,
    active: usize,
    selected: Option<SharedString>,
    stage_width: f32,
    sized_for: usize,
    surface: Option<SurfaceDismisser>,
    scroll: SelectionScroll,
    retired: Vec<Arc<RenderImage>>,
    focus_handle: FocusHandle,
}

fn images(tile: &SourceTile) -> impl Iterator<Item = &Arc<RenderImage>> {
    tile.icon.iter().chain(tile.preview.iter())
}

fn tab_bar_height(groups: usize) -> f32 {
    if groups > 1 {
        HEIGHT_CONTROL
    } else {
        0.0
    }
}

fn chrome_height(groups: usize) -> f32 {
    tab_bar_height(groups) + HEIGHT_HINT_BAR + 2.0 * LINE + 2.0 * SPACE_PAD
}

fn columns_of(groups: &[SourceGroup]) -> usize {
    groups
        .iter()
        .map(|group| match group.layout {
            GroupLayout::Arranged => group.tiles.len(),
            GroupLayout::Grid => GRID_COLUMNS,
        })
        .max()
        .unwrap_or(1)
        .max(1)
}

fn content_width(columns: usize) -> f32 {
    columns as f32 * TILE_WIDTH + (columns - 1) as f32 * SPACE_CELL
}

fn window_width(columns: usize) -> f32 {
    content_width(columns) + 2.0 * LINE + 2.0 * SPACE_PAD
}

fn grid_layout(groups: &[SourceGroup], width: f32) -> GridLayout {
    grid::layout(width, columns_of(groups), SPACE_CELL)
}

fn stage_height(groups: &[SourceGroup], active: usize, width: f32) -> f32 {
    let Some(group) = groups.get(active) else {
        return EMPTY_HEIGHT;
    };
    if group.tiles.is_empty() {
        return EMPTY_HEIGHT;
    }
    let layout = grid_layout(groups, width);
    let shown = match group.layout {
        GroupLayout::Arranged => group.tiles.len(),
        GroupLayout::Grid => group.tiles.len().min(GRID_ROWS_SHOWN * layout.columns),
    };
    grid::content_height(shown, &layout, SPACE_CELL)
}

fn display_order(group: &SourceGroup) -> Vec<usize> {
    match group.layout {
        GroupLayout::Arranged => {
            let bounds: Vec<Option<TileRect>> =
                group.tiles.iter().map(|tile| tile.bounds).collect();
            arrange::display_order(&bounds)
        }
        GroupLayout::Grid => (0..group.tiles.len()).collect(),
    }
}

impl SourceGrid {
    pub fn new(
        heading: SharedString,
        groups: Vec<SourceGroup>,
        selected: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
        for image in groups
            .iter()
            .flat_map(|group| &group.tiles)
            .flat_map(images)
        {
            REGISTRY.retain(image);
        }
        cx.on_release(|grid: &mut SourceGrid, cx: &mut App| grid.release_all(cx))
            .detach();
        let (active, selected) = selection::initial(&groups, selected.as_ref());
        let width = content_width(columns_of(&groups));
        Self {
            heading,
            groups,
            active,
            selected,
            stage_width: width,
            sized_for: 0,
            surface: None,
            scroll: SelectionScroll::new(),
            retired: Vec::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn with_surface(mut self, surface: SurfaceDismisser) -> Self {
        self.surface = Some(surface);
        self
    }

    pub fn preferred_size(groups: &[SourceGroup]) -> Size<Pixels> {
        let columns = columns_of(groups);
        let stage = stage_height(groups, 0, content_width(columns));
        size(
            px(window_width(columns)),
            px(stage + chrome_height(groups.len())),
        )
    }

    pub fn set_preview(&mut self, id: &str, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        let found = self
            .groups
            .iter_mut()
            .flat_map(|group| group.tiles.iter_mut())
            .find(|tile| tile.id.as_str() == id);
        let Some(tile) = found else {
            return;
        };
        REGISTRY.retain(&image);
        if let Some(old) = tile.preview.replace(image) {
            self.retired.push(old);
        }
        cx.notify();
    }

    pub fn set_tiles(&mut self, group: usize, tiles: Vec<SourceTile>, cx: &mut Context<Self>) {
        let Some(target) = self.groups.get_mut(group) else {
            return;
        };
        for image in tiles.iter().flat_map(images) {
            REGISTRY.retain(image);
        }
        let old = std::mem::replace(&mut target.tiles, tiles);
        for tile in old {
            self.retired
                .extend([tile.icon, tile.preview].into_iter().flatten());
        }
        self.scroll.refollow();
        if group == self.active {
            let kept = selection::reconcile(self.selected.as_ref(), &self.groups[group].tiles);
            self.select(kept, cx);
        }
        cx.notify();
    }

    pub fn selected(&self) -> Option<&SourceTile> {
        let index = self.selected_index()?;
        self.tiles().get(index)
    }

    fn tiles(&self) -> &[SourceTile] {
        self.groups
            .get(self.active)
            .map(|group| group.tiles.as_slice())
            .unwrap_or_default()
    }

    fn selected_index(&self) -> Option<usize> {
        selection::index_of(self.tiles(), self.selected.as_ref()?.as_str())
    }

    fn release_all(&mut self, cx: &mut App) {
        for group in std::mem::take(&mut self.groups) {
            for tile in group.tiles {
                for image in [tile.icon, tile.preview].into_iter().flatten() {
                    REGISTRY.release(image, cx, None);
                }
            }
        }
        for image in std::mem::take(&mut self.retired) {
            REGISTRY.release(image, cx, None);
        }
    }

    fn release_retired(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for image in std::mem::take(&mut self.retired) {
            REGISTRY.release(image, cx, Some(&mut *window));
        }
    }

    fn select(&mut self, id: Option<SharedString>, cx: &mut Context<Self>) {
        if self.selected == id {
            return;
        }
        self.selected = id.clone();
        cx.emit(GridEvent::Selected(id));
        cx.notify();
    }

    fn switch_group(&mut self, to: usize, cx: &mut Context<Self>) {
        if to == self.active || to >= self.groups.len() {
            return;
        }
        self.active = to;
        self.scroll.rewind();
        let first = selection::first(self.tiles());
        self.select(first, cx);
        cx.notify();
    }

    fn rects(&self) -> Vec<TileRect> {
        let Some(group) = self.groups.get(self.active) else {
            return Vec::new();
        };
        let layout = grid_layout(&self.groups, self.stage_width);
        let cells = grid::cells(group.tiles.len(), &layout, SPACE_CELL);
        let mut placed = cells.clone();
        for (position, index) in display_order(group).into_iter().enumerate() {
            placed[index] = cells[position];
        }
        placed
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected().map(|tile| tile.id.clone()) {
            cx.emit(GridEvent::Chose(id));
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(GridEvent::Cancelled);
    }

    fn click(&mut self, index: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        if !event.standard_click() {
            return;
        }
        let Some(id) = self.tiles().get(index).map(|tile| tile.id.clone()) else {
            return;
        };
        self.select(Some(id), cx);
        self.choose(cx);
    }

    fn click_group(&mut self, index: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        if event.standard_click() {
            self.switch_group(index, cx);
        }
    }

    fn navigate(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let Some(from) = self.selected_index() else {
            let first = selection::first(self.tiles());
            self.select(first, cx);
            return;
        };
        let Some(to) = navigate::step(&self.rects(), from, direction, false) else {
            self.leave_group(direction, cx);
            return;
        };
        let id = self.tiles().get(to).map(|tile| tile.id.clone());
        self.select(id, cx);
    }

    fn leave_group(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let target = match direction {
            Direction::Down => self.active + 1,
            Direction::Up => match self.active.checked_sub(1) {
                Some(target) => target,
                None => return,
            },
            Direction::Left | Direction::Right => return,
        };
        self.switch_group(target, cx);
    }

    pub(super) fn can_move(&self) -> bool {
        let Some(from) = self.selected_index() else {
            return !self.tiles().is_empty();
        };
        if self.groups.len() > 1 {
            return true;
        }
        let rects = self.rects();
        [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ]
        .into_iter()
        .any(|direction| navigate::step(&rects, from, direction, false).is_some())
    }

    fn moment(&self) -> GridMoment {
        GridMoment {
            can_move: self.can_move(),
            can_switch: self.groups.len() > 1,
            can_choose: self.selected_index().is_some(),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(command) = pressed(&event.keystroke, &self.moment()) else {
            return;
        };
        self.run(command, cx);
        cx.stop_propagation();
    }

    fn run(&mut self, command: GridCommand, cx: &mut Context<Self>) {
        match command {
            GridCommand::Left => self.navigate(Direction::Left, cx),
            GridCommand::Right => self.navigate(Direction::Right, cx),
            GridCommand::Up => self.navigate(Direction::Up, cx),
            GridCommand::Down => self.navigate(Direction::Down, cx),
            GridCommand::NextGroup => self.cycle_group(false, cx),
            GridCommand::PreviousGroup => self.cycle_group(true, cx),
            GridCommand::Cancel => self.cancel(cx),
            GridCommand::Choose => self.choose(cx),
        }
    }

    fn cycle_group(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let next = selection::next_group(self.active, self.groups.len(), backwards);
        self.switch_group(next, cx);
    }

    fn render_tabs(&self, kit: Kit, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(SPACE_TIGHT))
            .h(px(tab_bar_height(self.groups.len())))
            .px(px(SPACE_PAD))
            .children(self.groups.iter().enumerate().map(|(index, group)| {
                tiles::group_tab(index, group.title.clone(), index == self.active, kit).on_click(
                    cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.click_group(index, event, cx)
                    }),
                )
            }))
    }

    fn render_stage(&self, kit: Kit, cx: &Context<Self>) -> AnyElement {
        let Some(group) = self.groups.get(self.active) else {
            return div().flex_1().into_any_element();
        };
        if group.tiles.is_empty() {
            return div()
                .flex_1()
                .min_h_0()
                .child(kit.empty(group.empty.clone(), None))
                .into_any_element();
        }
        self.render_tiles(group, kit, cx)
    }

    fn render_tiles(&self, group: &SourceGroup, kit: Kit, cx: &Context<Self>) -> AnyElement {
        let selected = self.selected_index();
        let layout = grid_layout(&self.groups, self.stage_width);
        let order = display_order(group);
        let count = order.len();
        let rows = grid::row_count(count, layout.columns);
        let selected_position =
            selected.and_then(|index| order.iter().position(|placed| *placed == index));
        self.scroll.follow(
            selected_position.map(|position| grid::row_of(position, layout.columns)),
            None,
            px(SPACE_INSET),
        );
        let row_elements = (0..rows).map(|row| {
            let first = row * layout.columns;
            let last = (first + layout.columns).min(count);
            div()
                .flex_none()
                .flex()
                .flex_row()
                .gap(px(SPACE_CELL))
                .h(px(layout.cell_height))
                .children(order[first..last].iter().map(|&index| {
                    let tile = &group.tiles[index];
                    let id = tile.id.clone();
                    tiles::source_tile(index, tile, &layout, selected == Some(index), kit)
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            if event.pressed_button.is_none() {
                                this.select(Some(id.clone()), cx);
                            }
                        }))
                        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            this.click(index, event, cx)
                        }))
                }))
        });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("qol-source-grid-scroll")
                    .track_scroll(self.scroll.handle())
                    .size_full()
                    .overflow_y_scroll()
                    .p(px(SPACE_PAD))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_CELL))
                    .children(row_elements),
            )
            .child(kit.scroll_cue(
                "qol-source-grid-bar",
                ScrollSource::Handle {
                    handle: self.scroll.handle().clone(),
                    children: rows,
                },
                kit.grounds.pane,
            ))
            .into_any_element()
    }

    fn render_footer(&self, kit: Kit, cx: &Context<Self>) -> impl IntoElement {
        let detail = self
            .selected()
            .map(|tile| tile.detail.clone())
            .unwrap_or_default();
        let compact = self.stage_width < TILE_WIDTH * 2.0;
        let now = self.moment();
        let bar = kit
            .hint_bar()
            .when(compact, |bar| bar.gap(px(SPACE_INSET)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_PAD))
                    .h_full()
                    .panel_drag_area()
                    .child(
                        div()
                            .text(TextStyle::Title)
                            .text_color(rgb(kit.grounds.pane.ink))
                            .child(self.heading.clone()),
                    )
                    .when(!compact, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text(TextStyle::Detail)
                                .text_color(rgb(kit.grounds.pane.soft))
                                .child(detail),
                        )
                    }),
            );
        let bar = if compact {
            bar
        } else {
            MOVES.legend_in(bar, &now, f32::INFINITY)
        };
        bar.children(self.answer_buttons(&now, cx))
    }

    fn answer_buttons(&self, now: &GridMoment, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let words = ANSWERS.offers(now).into_iter().map(|offer| offer.label);
        ANSWERS
            .legend_buttons(now, "qol-source-grid-answer", |command| {
                cx.listener(move |this, _, _, cx| this.run(command, cx))
            })
            .into_iter()
            .zip(words)
            .map(|(button, word)| {
                button.debug_selector(move || format!("qol-source-grid-{}", word.text()))
            })
            .collect()
    }
}

impl EventEmitter<GridEvent> for SourceGrid {}

impl Focusable for SourceGrid {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SourceGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        self.stage_width = (f32::from(viewport.width) - 2.0 * LINE - 2.0 * SPACE_PAD).max(0.0);
        if self.sized_for != self.active {
            self.sized_for = self.active;
            if let Some(surface) = &self.surface {
                let height = chrome_height(self.groups.len())
                    + stage_height(&self.groups, self.active, self.stage_width);
                surface.resize_window(size(viewport.width, px(height)), window);
            }
        }
        self.release_retired(window, cx);
        let kit = kit();
        kit.window()
            .id("qol-source-grid")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .text_color(rgb(kit.grounds.pane.ink))
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _window, cx| this.on_key(event, cx)),
            )
            .when(self.groups.len() > 1, |root| {
                root.child(self.render_tabs(kit, cx))
            })
            .child(self.render_stage(kit, cx))
            .child(self.render_footer(kit, cx))
    }
}
