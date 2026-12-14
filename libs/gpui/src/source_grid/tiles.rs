use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, img, px, relative, rgb, rgba, AnyElement, CursorStyle, Div, ObjectFit, RenderImage,
    SharedString, Stateful,
};
use qol_theme::{
    translucent, Alpha, Ground, TextStyle, HEIGHT_INLINE, RADIUS_CONTROL, SPACE_CELL, SPACE_INSET,
    SPACE_SNUG, SPACE_TIGHT,
};

use super::grid::GridLayout;
use super::model::{SourceTile, TileRect};
use crate::kit::Kit;
use crate::text::TextStyled;

const ICON_SIZE: f32 = 16.0;
const CAPTION_SHARE: f32 = 0.45;

fn preview_fill(preview: Option<&Arc<RenderImage>>) -> AnyElement {
    match preview {
        Some(image) => img(image.clone())
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div().size_full().into_any_element(),
    }
}

fn label_row(tile: &SourceTile, ground: Ground) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SPACE_SNUG))
        .w_full()
        .h(px(HEIGHT_INLINE))
        .px(px(SPACE_INSET))
        .when_some(tile.icon.clone(), |row, icon| {
            row.child(img(icon).flex_none().w(px(ICON_SIZE)).h(px(ICON_SIZE)))
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text(TextStyle::ListName)
                .text_color(rgb(ground.ink))
                .child(tile.label.clone()),
        )
        .when_some(tile.caption.clone(), |row, caption| {
            row.child(
                div()
                    .flex_none()
                    .min_w_0()
                    .max_w(relative(CAPTION_SHARE))
                    .text(TextStyle::Detail)
                    .text_color(rgb(ground.soft))
                    .child(caption),
            )
        })
}

pub(super) fn arranged(
    index: usize,
    tile: &SourceTile,
    rect: TileRect,
    selected: bool,
    kit: Kit,
) -> Stateful<Div> {
    let pane = kit.grounds.pane;
    let ground = kit.highlight_ground(selected);
    let strip = if selected {
        rgb(ground.bg)
    } else {
        rgba(translucent(pane.bg, Alpha::Strong))
    };
    let body = kit.pointable(
        div()
            .w_full()
            .h_full()
            .relative()
            .overflow_hidden()
            .rounded(px(RADIUS_CONTROL))
            .bg(rgba(pane.well.packed()))
            .child(preview_fill(tile.preview.as_ref()))
            .child(
                label_row(tile, ground)
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .bg(strip),
            ),
        rgb(pane.lift),
    );
    div()
        .id(("qol-source-tile", index))
        .debug_selector(move || format!("qol-source-tile-{index}"))
        .absolute()
        .left(px(rect.x))
        .top(px(rect.y))
        .w(px(rect.width))
        .h(px(rect.height))
        .cursor(CursorStyle::PointingHand)
        .child(body)
        .when(selected, |tile| {
            tile.children(kit.focus_ring(pane, RADIUS_CONTROL, 0.0))
        })
}

pub(super) fn grid_cell(
    index: usize,
    tile: &SourceTile,
    grid: &GridLayout,
    selected: bool,
    kit: Kit,
) -> Stateful<Div> {
    let pane = kit.grounds.pane;
    let ground = kit.highlight_ground(selected);
    let preview = div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(grid.preview_height))
        .child(
            kit.pointable(
                div()
                    .w_full()
                    .h_full()
                    .overflow_hidden()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(rgba(pane.well.packed()))
                    .child(preview_fill(tile.preview.as_ref())),
                rgb(pane.lift),
            ),
        )
        .when(selected, |preview| {
            preview.children(kit.focus_ring(pane, RADIUS_CONTROL, 0.0))
        });
    let caption = kit
        .highlight(label_row(tile, ground), selected)
        .rounded(px(RADIUS_CONTROL));
    div()
        .id(("qol-source-tile", index))
        .debug_selector(move || format!("qol-source-tile-{index}"))
        .flex_none()
        .w(px(grid.cell_width))
        .h(px(grid.cell_height))
        .flex()
        .flex_col()
        .gap(px(SPACE_TIGHT))
        .cursor(CursorStyle::PointingHand)
        .child(preview)
        .child(caption)
}

pub(super) fn group_tab(
    index: usize,
    title: SharedString,
    active: bool,
    kit: Kit,
) -> Stateful<Div> {
    let ground = kit.highlight_ground(active);
    let ink = if active { ground.ink } else { ground.soft };
    kit.highlight(
        div()
            .id(("qol-source-group", index))
            .debug_selector(move || format!("qol-source-group-{index}"))
            .flex_none()
            .flex()
            .items_center()
            .h(px(HEIGHT_INLINE))
            .px(px(SPACE_CELL))
            .cursor(CursorStyle::PointingHand)
            .text(TextStyle::ListName)
            .text_color(rgb(ink))
            .child(title),
        active,
    )
    .rounded(px(RADIUS_CONTROL))
}
