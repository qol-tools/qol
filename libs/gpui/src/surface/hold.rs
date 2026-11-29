use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AsyncApp, Bounds, Pixels};

use crate::popup_window::WindowGeometrySession;

const HOLD_STEP: Duration = Duration::from_millis(30);
const HOLD_CHECKS: usize = 24;

type NativeRect = (i32, i32, u32, u32);

fn native_rect(bounds: Bounds<Pixels>) -> NativeRect {
    (
        bounds.origin.x.to_f64().round() as i32,
        bounds.origin.y.to_f64().round() as i32,
        bounds.size.width.to_f64().round().max(1.0) as u32,
        bounds.size.height.to_f64().round().max(1.0) as u32,
    )
}

fn keep(session: &WindowGeometrySession, wanted: NativeRect) {
    if session.bounds() != Some(wanted) {
        session.set_bounds(wanted.0, wanted.1, wanted.2, wanted.3);
    }
}

pub(super) fn hold_bounds(
    title: &str,
    bounds: Bounds<Pixels>,
    visible: Rc<Cell<bool>>,
    cx: &mut App,
) {
    let Some(session) = crate::popup_window::window_geometry_session(title) else {
        return;
    };
    let wanted = native_rect(bounds);
    keep(&session, wanted);
    cx.spawn(async move |cx: &mut AsyncApp| {
        for _ in 0..HOLD_CHECKS {
            cx.background_executor().timer(HOLD_STEP).await;
            if !visible.get() {
                return;
            }
            keep(&session, wanted);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::native_rect;
    use gpui::{point, px, size, Bounds};

    #[test]
    fn held_bounds_are_whole_pixels_and_never_empty() {
        let cases = [
            ((0.0, 798.0, 1280.0, 2.0), (0, 798, 1280, 2)),
            ((1278.0, 2.0, 2.0, 796.0), (1278, 2, 2, 796)),
            ((-1920.0, 119.6, 1919.5, 0.2), (-1920, 120, 1920, 1)),
        ];
        for ((x, y, width, height), expected) in cases {
            let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            assert_eq!(native_rect(bounds), expected, "{x},{y} {width}x{height}");
        }
    }
}
