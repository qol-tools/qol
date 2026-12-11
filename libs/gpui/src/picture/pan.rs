use gpui::{point, px, Pixels, Point, Size};

use super::layout::{centered, clamp_pan, room_extent};
use super::zoom::Zoom;

pub fn scrolled_pan(
    source: (f32, f32),
    room: Size<Pixels>,
    zoom: Zoom,
    pan: Point<Pixels>,
    offset: Point<Pixels>,
) -> Point<Pixels> {
    let pan = clamp_pan(source, room, zoom, pan);
    clamp_pan(source, room, zoom, pan + offset)
}

pub fn zoomed_pan(
    source: (f32, f32),
    room: Size<Pixels>,
    from: Zoom,
    pan: Point<Pixels>,
    to: Zoom,
    anchor: Point<Pixels>,
) -> Point<Pixels> {
    let extent = room_extent(room);
    let before = from.scale(source, extent);
    let after = to.scale(source, extent);
    if !before.is_finite() || before <= 0.0 || !after.is_finite() {
        return clamp_pan(source, room, to, Point::default());
    }
    let pan = clamp_pan(source, room, from, pan);
    let ratio = after / before;
    let axis = |room: f32, size: f32, pan: f32, anchor: f32| {
        let origin = centered(room, size * before) + pan;
        let moved = anchor - (anchor - origin) * ratio;
        moved - centered(room, size * after)
    };
    let wanted = point(
        px(axis(
            extent.0,
            source.0,
            f32::from(pan.x),
            f32::from(anchor.x),
        )),
        px(axis(
            extent.1,
            source.1,
            f32::from(pan.y),
            f32::from(anchor.y),
        )),
    );
    clamp_pan(source, room, to, wanted)
}

#[cfg(test)]
mod tests {
    use super::{scrolled_pan, zoomed_pan};
    use crate::picture::layout::picture_layout;
    use crate::picture::zoom::Zoom;
    use gpui::{point, px, size, Pixels, Point, Size};
    use proptest::prelude::*;

    const TALL: (f32, f32) = (400.0, 2000.0);

    fn room(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn source_point(
        source: (f32, f32),
        room: Size<Pixels>,
        zoom: Zoom,
        pan: Point<Pixels>,
        anchor: Point<Pixels>,
    ) -> (f32, f32) {
        let layout = picture_layout(source, room, zoom, pan);
        (
            (f32::from(anchor.x) - f32::from(layout.rect.origin.x)) / layout.scale,
            (f32::from(anchor.y) - f32::from(layout.rect.origin.y)) / layout.scale,
        )
    }

    #[test]
    fn a_picture_that_fits_does_not_scroll() {
        let fitted = scrolled_pan(
            TALL,
            room(800.0, 600.0),
            Zoom::Fit,
            at(0.0, 0.0),
            at(0.0, -120.0),
        );
        assert_eq!(fitted, at(0.0, 0.0));
        let small = scrolled_pan(
            (100.0, 100.0),
            room(800.0, 600.0),
            Zoom::Scale(1.0),
            at(0.0, 0.0),
            at(-120.0, -120.0),
        );
        assert_eq!(small, at(0.0, 0.0));
    }

    #[test]
    fn a_tall_picture_scrolls_down_and_stops_at_its_bottom() {
        let space = room(800.0, 600.0);
        let once = scrolled_pan(TALL, space, Zoom::Scale(1.0), at(0.0, 0.0), at(0.0, -120.0));
        assert_eq!(once, at(0.0, -120.0));
        let far = scrolled_pan(TALL, space, Zoom::Scale(1.0), once, at(0.0, -5000.0));
        assert_eq!(far, at(0.0, -700.0));
        let back = scrolled_pan(TALL, space, Zoom::Scale(1.0), far, at(0.0, 5000.0));
        assert_eq!(back, at(0.0, 700.0));
    }

    #[test]
    fn only_the_axis_that_overflows_scrolls() {
        let moved = scrolled_pan(
            TALL,
            room(800.0, 600.0),
            Zoom::Scale(1.0),
            at(0.0, 0.0),
            at(-90.0, -90.0),
        );
        assert_eq!(moved, at(0.0, -90.0));
        let wide = scrolled_pan(
            (3000.0, 300.0),
            room(800.0, 600.0),
            Zoom::Scale(1.0),
            at(0.0, 0.0),
            at(-90.0, -90.0),
        );
        assert_eq!(wide, at(-90.0, 0.0));
    }

    #[test]
    fn a_pan_from_before_a_resize_is_clamped_before_it_moves() {
        let moved = scrolled_pan(
            TALL,
            room(800.0, 600.0),
            Zoom::Scale(1.0),
            at(0.0, -5000.0),
            at(0.0, 100.0),
        );
        assert_eq!(moved, at(0.0, -600.0));
    }

    #[test]
    fn zooming_at_the_middle_keeps_the_picture_centred() {
        let space = room(200.0, 200.0);
        let pan = zoomed_pan(
            (1000.0, 1000.0),
            space,
            Zoom::Scale(1.0),
            at(0.0, 0.0),
            Zoom::Scale(2.0),
            at(100.0, 100.0),
        );
        assert_eq!(pan, at(0.0, 0.0));
    }

    #[test]
    fn zooming_at_the_pointer_keeps_the_spot_under_it() {
        let source = (1000.0, 1000.0);
        let space = room(200.0, 200.0);
        let anchor = at(50.0, 50.0);
        let pan = zoomed_pan(
            source,
            space,
            Zoom::Scale(1.0),
            at(0.0, 0.0),
            Zoom::Scale(2.0),
            anchor,
        );
        assert_eq!(pan, at(50.0, 50.0));
        assert_eq!(
            source_point(source, space, Zoom::Scale(1.0), at(0.0, 0.0), anchor),
            source_point(source, space, Zoom::Scale(2.0), pan, anchor)
        );
    }

    #[test]
    fn zooming_out_to_a_fitting_size_centres_the_picture() {
        let pan = zoomed_pan(
            (1000.0, 1000.0),
            room(200.0, 200.0),
            Zoom::Scale(1.0),
            at(300.0, -300.0),
            Zoom::Fit,
            at(10.0, 10.0),
        );
        assert_eq!(pan, at(0.0, 0.0));
    }

    #[test]
    fn zooming_a_picture_with_no_size_lands_in_the_middle() {
        let pan = zoomed_pan(
            (0.0, 0.0),
            room(200.0, 200.0),
            Zoom::Scale(0.0),
            at(40.0, 40.0),
            Zoom::Scale(2.0),
            at(10.0, 10.0),
        );
        assert_eq!(pan, at(0.0, 0.0));
    }

    proptest! {
        #[test]
        fn the_spot_under_the_pointer_stays_unless_an_edge_stops_it(
            width in 100.0f32..4000.0,
            height in 100.0f32..4000.0,
            room_width in 100.0f32..1500.0,
            room_height in 100.0f32..1500.0,
            from in 0.05f32..8.0,
            to in 0.05f32..8.0,
            pan_x in -3000.0f32..3000.0,
            pan_y in -3000.0f32..3000.0,
            anchor_x in 0.0f32..1.0,
            anchor_y in 0.0f32..1.0,
        ) {
            let source = (width, height);
            let space = room(room_width, room_height);
            let anchor = at(anchor_x * room_width, anchor_y * room_height);
            let pan = zoomed_pan(source, space, Zoom::Scale(from), at(pan_x, pan_y), Zoom::Scale(to), anchor);
            let drawn = (width * to, height * to);
            let reach = ((drawn.0 - room_width) / 2.0, (drawn.1 - room_height) / 2.0);
            let before = source_point(source, space, Zoom::Scale(from), at(pan_x, pan_y), anchor);
            let after = source_point(source, space, Zoom::Scale(to), pan, anchor);
            let free_x = reach.0 > 1.0 && f32::from(pan.x).abs() < reach.0 - 0.5;
            let free_y = reach.1 > 1.0 && f32::from(pan.y).abs() < reach.1 - 0.5;
            if free_x {
                prop_assert!((before.0 - after.0).abs() <= 0.01 * width.max(1.0));
            }
            if free_y {
                prop_assert!((before.1 - after.1).abs() <= 0.01 * height.max(1.0));
            }
        }
    }
}
