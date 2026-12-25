use qol_gpui::popup_window::WindowGeometrySession;
use qol_platform::PressedButton;
use qol_windowing::platform::windows::Window;
use qol_windowing::WindowRect;

pub(crate) struct HitTest {
    window: WindowGeometrySession,
}

impl HitTest {
    pub(crate) fn pointer_outside(&self, _pressed: Option<PressedButton>) -> bool {
        !pointer_over(&self.window)
    }
}

pub(crate) fn hit_test(window_title: &str) -> Option<HitTest> {
    qol_gpui::popup_window::window_geometry_session(window_title).map(|window| HitTest { window })
}

fn pointer_over(window: &WindowGeometrySession) -> bool {
    match (window.bounds(), window.pointer_root()) {
        (Some(bounds), Some(point)) => {
            let region = Window::from_id(&window.id()).and_then(Window::region);
            point_inside(bounds, point) && in_region(region, point)
        }
        _ => false,
    }
}

fn point_inside((left, top, width, height): (i32, i32, u32, u32), (x, y): (i32, i32)) -> bool {
    let (x, y) = (i64::from(x), i64::from(y));
    let (left, top) = (i64::from(left), i64::from(top));
    x >= left && x < left + i64::from(width) && y >= top && y < top + i64::from(height)
}

fn in_region(region: Option<WindowRect>, (x, y): (i32, i32)) -> bool {
    let (x, y) = (f64::from(x), f64::from(y));
    region.is_none_or(|region| {
        x >= region.x
            && x < region.x + region.width
            && y >= region.y
            && y < region.y + region.height
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_inside_counts_left_and_top_edges_only() {
        let bounds = (10, 20, 100, 50);
        let cases = [
            ((10, 20), true),
            ((60, 45), true),
            ((109, 69), true),
            ((110, 45), false),
            ((60, 70), false),
            ((9, 45), false),
            ((60, 19), false),
            ((-5, -5), false),
        ];
        for (point, expected) in cases {
            assert_eq!(point_inside(bounds, point), expected, "point={point:?}");
        }
    }

    #[test]
    fn a_window_region_clips_the_hit_test() {
        let region = WindowRect {
            x: 200.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        };
        let cases = [
            (None, (5, 5), true),
            (Some(region), (200, 0), true),
            (Some(region), (599, 299), true),
            (Some(region), (600, 100), false),
            (Some(region), (300, 300), false),
            (Some(region), (5, 5), false),
        ];
        for (region, point, expected) in cases {
            assert_eq!(
                in_region(region, point),
                expected,
                "region={region:?} point={point:?}"
            );
        }
    }

    #[test]
    fn pointer_inside_handles_negative_origin_monitors() {
        let bounds = (-1920, -200, 800, 600);
        assert!(point_inside(bounds, (-1500, 0)));
        assert!(!point_inside(bounds, (-1120, 0)));
        assert!(!point_inside((0, 0, 0, 0), (0, 0)));
    }
}
