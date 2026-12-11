use gpui::{point, px, Pixels, Point, ScrollDelta};

pub const WHEEL_LINE: f32 = 40.0;
pub const PIXELS_PER_NOTCH: f32 = 60.0;

pub fn scroll_offset(delta: &ScrollDelta) -> Point<Pixels> {
    delta.pixel_delta(px(WHEEL_LINE))
}

pub fn sideways(offset: Point<Pixels>) -> Point<Pixels> {
    let along = if f32::from(offset.x) != 0.0 {
        offset.x
    } else {
        offset.y
    };
    point(along, px(0.0))
}

pub fn notches(delta: &ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines(lines) => dominant(lines.x, lines.y),
        ScrollDelta::Pixels(pixels) => {
            dominant(f32::from(pixels.x), f32::from(pixels.y)) / PIXELS_PER_NOTCH
        }
    }
}

fn dominant(x: f32, y: f32) -> f32 {
    if y != 0.0 {
        y
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::{notches, scroll_offset, sideways, PIXELS_PER_NOTCH, WHEEL_LINE};
    use gpui::{point, px, ScrollDelta};

    #[test]
    fn a_wheel_notch_scrolls_by_whole_lines() {
        let offset = scroll_offset(&ScrollDelta::Lines(point(0.0, -3.0)));
        assert_eq!(offset, point(px(0.0), px(-3.0 * WHEEL_LINE)));
        let exact = scroll_offset(&ScrollDelta::Pixels(point(px(4.0), px(-7.0))));
        assert_eq!(exact, point(px(4.0), px(-7.0)));
    }

    #[test]
    fn sideways_scrolling_takes_whichever_axis_the_wheel_moved() {
        assert_eq!(
            sideways(point(px(0.0), px(-120.0))),
            point(px(-120.0), px(0.0))
        );
        assert_eq!(
            sideways(point(px(-120.0), px(0.0))),
            point(px(-120.0), px(0.0))
        );
        assert_eq!(
            sideways(point(px(30.0), px(-120.0))),
            point(px(30.0), px(0.0))
        );
    }

    #[test]
    fn notches_follow_the_wheel_on_either_axis() {
        assert_eq!(notches(&ScrollDelta::Lines(point(0.0, 3.0))), 3.0);
        assert_eq!(notches(&ScrollDelta::Lines(point(-3.0, 0.0))), -3.0);
        assert_eq!(
            notches(&ScrollDelta::Pixels(point(px(0.0), px(-PIXELS_PER_NOTCH)))),
            -1.0
        );
        assert_eq!(notches(&ScrollDelta::Lines(point(0.0, 0.0))), 0.0);
    }
}
