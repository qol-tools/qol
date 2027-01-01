use gpui::prelude::*;
use gpui::{div, px, rgb, Bounds, Div, Pixels, SharedString};
use qol_theme::{runtime_theme, TextStyle, LINE, SPACE_SNUG, SPACE_STACK};

use crate::text::TextStyled;

pub const EDGE: f32 = LINE * 2.0;

const RING_MIN_SIDE: f32 = LINE * 4.0;
const LABEL_HEIGHT: f32 = 26.0;
const LABEL_INSET: f32 = qol_theme::SPACE_CELL;

pub fn frame(bounds: Bounds<Pixels>) -> Div {
    let system = runtime_theme().system;
    let outer = div()
        .absolute()
        .left(bounds.origin.x)
        .top(bounds.origin.y)
        .w(bounds.size.width)
        .h(bounds.size.height)
        .border(px(LINE))
        .border_color(rgb(system.accent));

    if !has_inner_ring(bounds) {
        return outer;
    }

    outer.child(
        div()
            .absolute()
            .left(px(LINE))
            .top(px(LINE))
            .w(bounds.size.width - px(LINE * 2.0))
            .h(bounds.size.height - px(LINE * 2.0))
            .border(px(LINE))
            .border_color(rgb(system.surface_raised)),
    )
}

fn has_inner_ring(bounds: Bounds<Pixels>) -> bool {
    bounds.size.width > px(RING_MIN_SIDE) && bounds.size.height > px(RING_MIN_SIDE)
}

pub struct Label {
    title: SharedString,
}

impl Label {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
        }
    }

    pub fn centered_in(self, bounds: Bounds<Pixels>) -> impl IntoElement {
        let system = runtime_theme().system;
        let top =
            f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0 - LABEL_HEIGHT / 2.0;
        div()
            .absolute()
            .left(px(f32::from(bounds.origin.x) + LABEL_INSET))
            .top(px(top))
            .w(px(f32::from(bounds.size.width) - LABEL_INSET * 2.0))
            .h(px(LABEL_HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .px(px(SPACE_SNUG))
                    .py(px(SPACE_STACK))
                    .text_center()
                    .text(TextStyle::Code)
                    .text_color(rgb(system.accent_ink))
                    .bg(rgb(system.surface_raised))
                    .border(px(LINE))
                    .border_color(rgb(system.accent))
                    .child(self.title),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{has_inner_ring, EDGE};
    use gpui::{point, px, size, Bounds};

    fn of(width: f32, height: f32) -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(height)))
    }

    #[test]
    fn the_edge_is_the_outer_line_and_the_inner_line() {
        assert_eq!(EDGE, 2.0);
    }

    #[test]
    fn a_selection_too_small_for_two_rings_draws_only_the_outer_one() {
        assert!(has_inner_ring(of(5.0, 5.0)));
        assert!(!has_inner_ring(of(4.0, 100.0)));
        assert!(!has_inner_ring(of(100.0, 4.0)));
        assert!(!has_inner_ring(of(0.0, 0.0)));
    }
}
