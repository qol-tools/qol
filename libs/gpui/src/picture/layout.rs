use gpui::{point, px, size, Bounds, Pixels, Point, Size};

use super::zoom::Zoom;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureLayout {
    pub rect: Bounds<Pixels>,
    pub scale: f32,
}

pub fn picture_layout(
    source: (f32, f32),
    room: Size<Pixels>,
    zoom: Zoom,
    pan: Point<Pixels>,
) -> PictureLayout {
    let room_extent = room_extent(room);
    let scale = zoom.scale(source, room_extent);
    let drawn = (source.0 * scale, source.1 * scale);
    let pan = clamp_pan(source, room, zoom, pan);
    PictureLayout {
        rect: Bounds {
            origin: point(
                px(centered(room_extent.0, drawn.0) + f32::from(pan.x)),
                px(centered(room_extent.1, drawn.1) + f32::from(pan.y)),
            ),
            size: size(px(drawn.0), px(drawn.1)),
        },
        scale,
    }
}

pub fn clamp_pan(
    source: (f32, f32),
    room: Size<Pixels>,
    zoom: Zoom,
    pan: Point<Pixels>,
) -> Point<Pixels> {
    let room_extent = room_extent(room);
    let scale = zoom.scale(source, room_extent);
    point(
        px(clamp_axis(
            room_extent.0,
            source.0 * scale,
            f32::from(pan.x),
        )),
        px(clamp_axis(
            room_extent.1,
            source.1 * scale,
            f32::from(pan.y),
        )),
    )
}

pub(super) fn room_extent(room: Size<Pixels>) -> (f32, f32) {
    (f32::from(room.width), f32::from(room.height))
}

pub(super) fn centered(room: f32, drawn: f32) -> f32 {
    (room - drawn) / 2.0
}

fn clamp_axis(room: f32, drawn: f32, pan: f32) -> f32 {
    if drawn <= room {
        return 0.0;
    }
    let reach = (drawn - room) / 2.0;
    pan.clamp(-reach, reach)
}

#[cfg(test)]
mod tests {
    use super::{clamp_pan, picture_layout};
    use crate::picture::zoom::Zoom;
    use gpui::{point, px, size, Pixels, Point, Size};
    use proptest::prelude::*;

    const SOURCE: (f32, f32) = (400.0, 200.0);

    fn room(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    fn pan(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn numbers(layout: super::PictureLayout) -> (f32, f32, f32, f32) {
        (
            f32::from(layout.rect.origin.x),
            f32::from(layout.rect.origin.y),
            f32::from(layout.rect.size.width),
            f32::from(layout.rect.size.height),
        )
    }

    #[test]
    fn a_fitted_picture_is_letterboxed_in_the_middle() {
        let layout = picture_layout(SOURCE, room(200.0, 200.0), Zoom::Fit, pan(30.0, 30.0));
        assert_eq!(layout.scale, 0.5);
        assert_eq!(numbers(layout), (0.0, 50.0, 200.0, 100.0));
    }

    #[test]
    fn a_small_picture_at_actual_size_sits_in_the_middle() {
        let layout = picture_layout(
            (100.0, 50.0),
            room(300.0, 200.0),
            Zoom::Scale(1.0),
            pan(0.0, 0.0),
        );
        assert_eq!(numbers(layout), (100.0, 75.0, 100.0, 50.0));
    }

    #[test]
    fn a_zoomed_picture_is_centred_until_it_is_panned() {
        let layout = picture_layout(SOURCE, room(200.0, 200.0), Zoom::Scale(1.0), pan(0.0, 0.0));
        assert_eq!(numbers(layout), (-100.0, 0.0, 400.0, 200.0));
        let moved = picture_layout(SOURCE, room(200.0, 200.0), Zoom::Scale(1.0), pan(40.0, 0.0));
        assert_eq!(numbers(moved), (-60.0, 0.0, 400.0, 200.0));
    }

    #[test]
    fn a_pan_stops_at_the_picture_edge() {
        let at_left = clamp_pan(
            SOURCE,
            room(200.0, 200.0),
            Zoom::Scale(1.0),
            pan(500.0, 0.0),
        );
        assert_eq!(at_left, pan(100.0, 0.0));
        let at_right = clamp_pan(
            SOURCE,
            room(200.0, 200.0),
            Zoom::Scale(1.0),
            pan(-500.0, 0.0),
        );
        assert_eq!(at_right, pan(-100.0, 0.0));
        let edge = picture_layout(
            SOURCE,
            room(200.0, 200.0),
            Zoom::Scale(1.0),
            pan(500.0, 0.0),
        );
        assert_eq!(f32::from(edge.rect.origin.x), 0.0);
    }

    #[test]
    fn an_axis_that_fits_takes_no_pan() {
        let clamped = clamp_pan(
            SOURCE,
            room(200.0, 400.0),
            Zoom::Scale(1.0),
            pan(50.0, 50.0),
        );
        assert_eq!(clamped, pan(50.0, 0.0));
        let fitted = clamp_pan(SOURCE, room(200.0, 200.0), Zoom::Fit, pan(50.0, 50.0));
        assert_eq!(fitted, pan(0.0, 0.0));
    }

    #[test]
    fn a_picture_with_no_size_draws_nothing_at_a_scale() {
        let layout = picture_layout(
            (0.0, 0.0),
            room(100.0, 100.0),
            Zoom::Scale(2.0),
            pan(0.0, 0.0),
        );
        assert_eq!(numbers(layout), (50.0, 50.0, 0.0, 0.0));
    }

    proptest! {
        #[test]
        fn the_picture_never_leaves_a_gap_it_could_fill(
            width in 1.0f32..4000.0,
            height in 1.0f32..4000.0,
            room_width in 1.0f32..2000.0,
            room_height in 1.0f32..2000.0,
            scale in 0.05f32..8.0,
            pan_x in -5000.0f32..5000.0,
            pan_y in -5000.0f32..5000.0,
        ) {
            let layout = picture_layout(
                (width, height),
                room(room_width, room_height),
                Zoom::Scale(scale),
                pan(pan_x, pan_y),
            );
            let (x, y, w, h) = numbers(layout);
            let slack = 0.1;
            if w > room_width {
                prop_assert!(x <= slack && x + w >= room_width - slack);
            } else {
                prop_assert!(x >= -slack && x + w <= room_width + slack);
            }
            if h > room_height {
                prop_assert!(y <= slack && y + h >= room_height - slack);
            } else {
                prop_assert!(y >= -slack && y + h <= room_height + slack);
            }
        }
    }
}
