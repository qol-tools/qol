use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, img, px, relative, rgb, rgba, AnyElement, CursorStyle, Div, ObjectFit, RenderImage,
    SharedString, Stateful,
};
use qol_theme::{
    translucent, Alpha, TextStyle, HEIGHT_CONTROL, HEIGHT_INLINE, OPACITY_REST, RADIUS_CONTROL,
    SPACE_CELL, SPACE_SNUG,
};

use super::grid::GridLayout;
use super::model::SourceTile;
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

fn resolution(detail: &str) -> Option<&str> {
    detail.split(" · ").find(|part| part.contains('×'))
}

fn caption_strip(tile: &SourceTile, selected: bool, kit: Kit) -> Div {
    let pane = kit.grounds.pane;
    let name_ink = if selected {
        kit.palette.accent_ink
    } else {
        pane.ink
    };
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(SPACE_SNUG))
        .h(px(HEIGHT_CONTROL))
        .px(px(SPACE_CELL))
        .bg(rgba(translucent(pane.bg, Alpha::Strong)))
        .when_some(tile.icon.clone(), |row, icon| {
            row.child(img(icon).flex_none().w(px(ICON_SIZE)).h(px(ICON_SIZE)))
        })
        .child(
            div()
                .min_w_0()
                .text(TextStyle::Name)
                .text_color(rgb(name_ink))
                .child(tile.label.clone()),
        )
        .when_some(tile.caption.clone(), |row, caption| {
            row.child(
                div()
                    .flex_none()
                    .min_w_0()
                    .max_w(relative(CAPTION_SHARE))
                    .text(TextStyle::Detail)
                    .text_color(rgb(pane.soft))
                    .child(caption),
            )
        })
        .when_some(resolution(&tile.detail), |row, size| {
            row.child(
                div()
                    .flex_none()
                    .ml_auto()
                    .text(TextStyle::Detail)
                    .text_color(rgb(pane.soft))
                    .child(SharedString::from(size.to_owned())),
            )
        })
}

pub(super) fn source_tile(
    index: usize,
    tile: &SourceTile,
    grid: &GridLayout,
    selected: bool,
    kit: Kit,
) -> Stateful<Div> {
    let pane = kit.grounds.pane;
    let picture = kit.pointable(
        kit.picture_ground()
            .child(preview_fill(tile.preview.as_ref()))
            .child(caption_strip(tile, selected, kit)),
        rgb(pane.lift),
    );
    div()
        .id(("qol-source-tile", index))
        .debug_selector(move || format!("qol-source-tile-{index}"))
        .relative()
        .flex_none()
        .w(px(grid.cell_width))
        .h(px(grid.cell_height))
        .cursor(CursorStyle::PointingHand)
        .opacity(if selected { 1.0 } else { OPACITY_REST })
        .child(picture)
        .when(selected, |root| {
            root.children(kit.focus_ring(pane, 0.0, 0.0))
        })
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

#[cfg(test)]
mod tests {
    use super::resolution;

    #[test]
    fn the_resolution_is_the_part_of_the_detail_that_has_a_size() {
        assert_eq!(resolution("DP-2 · 2560×1440 · 165 Hz"), Some("2560×1440"));
        assert_eq!(resolution("firefox · 1280×720"), Some("1280×720"));
        assert_eq!(resolution("1920×1080"), Some("1920×1080"));
        assert_eq!(resolution("no size here"), None);
        assert_eq!(resolution(""), None);
    }
}
