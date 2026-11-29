use gpui::{point, px, size, Bounds, Pixels, Point, Size};

use crate::placement::MonitorPlacement;
use crate::selection_frame::EDGE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    const ALL: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Strip {
    pub(super) edge: Edge,
    pub(super) size: Size<Pixels>,
    pub(super) placement: MonitorPlacement,
    offset: Point<Pixels>,
}

impl Strip {
    fn new(edge: Edge, size: Size<Pixels>, across: f32, down: f32, offset: Point<Pixels>) -> Self {
        Self {
            edge,
            size,
            placement: MonitorPlacement::spot(across, down, 0.0),
            offset,
        }
    }

    pub(super) fn frame(&self, display: Size<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            point(px(0.0) - self.offset.x, px(0.0) - self.offset.y),
            display,
        )
    }
}

pub(super) fn strips(display: Size<Pixels>) -> Vec<Strip> {
    let edge = px(EDGE);
    if display.width <= edge * 2.0 || display.height <= edge * 2.0 {
        return Vec::new();
    }
    let across = size(display.width, edge);
    let down = size(edge, display.height - edge * 2.0);
    Edge::ALL
        .into_iter()
        .map(|which| match which {
            Edge::Top => Strip::new(which, across, 0.0, 0.0, point(px(0.0), px(0.0))),
            Edge::Bottom => Strip::new(
                which,
                across,
                0.0,
                1.0,
                point(px(0.0), display.height - edge),
            ),
            Edge::Left => Strip::new(which, down, 0.0, 0.5, point(px(0.0), edge)),
            Edge::Right => Strip::new(which, down, 1.0, 0.5, point(display.width - edge, edge)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{strips, Edge};
    use crate::placement::intersect_bounds;
    use crate::selection_frame::EDGE;
    use gpui::{point, px, size, Bounds, Pixels, Size};

    fn display(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    fn area(bounds: Bounds<Pixels>) -> f64 {
        bounds.size.width.to_f64() * bounds.size.height.to_f64()
    }

    fn placed(display: Size<Pixels>, origin: (f32, f32)) -> Vec<(Edge, Bounds<Pixels>)> {
        let monitor = Bounds::new(point(px(origin.0), px(origin.1)), display);
        strips(display)
            .into_iter()
            .map(|strip| (strip.edge, strip.placement.bounds(monitor, strip.size)))
            .collect()
    }

    #[test]
    fn four_strips_sit_on_the_four_edges_of_the_display() {
        let found = placed(display(1920.0, 1080.0), (0.0, 0.0));
        let expected = [
            (Edge::Top, (0.0, 0.0, 1920.0, EDGE)),
            (Edge::Bottom, (0.0, 1080.0 - EDGE, 1920.0, EDGE)),
            (Edge::Left, (0.0, EDGE, EDGE, 1080.0 - EDGE * 2.0)),
            (
                Edge::Right,
                (1920.0 - EDGE, EDGE, EDGE, 1080.0 - EDGE * 2.0),
            ),
        ];
        assert_eq!(found.len(), expected.len());
        for ((edge, bounds), (want_edge, (x, y, width, height))) in found.into_iter().zip(expected)
        {
            assert_eq!(edge, want_edge);
            let actual = (
                bounds.origin.x.to_f64(),
                bounds.origin.y.to_f64(),
                bounds.size.width.to_f64(),
                bounds.size.height.to_f64(),
            );
            let wanted = (
                f64::from(x),
                f64::from(y),
                f64::from(width),
                f64::from(height),
            );
            assert_eq!(actual, wanted, "{edge:?}");
        }
    }

    #[test]
    fn strips_follow_a_display_that_does_not_start_at_the_origin() {
        let origin = (2560.0, -240.0);
        let found = placed(display(1920.0, 1080.0), origin);
        let top = found[0].1;
        assert_eq!(top.origin.x.to_f64(), 2560.0);
        assert_eq!(top.origin.y.to_f64(), -240.0);
        let right = found[3].1;
        assert_eq!(right.origin.x.to_f64(), f64::from(2560.0 + 1920.0 - EDGE));
        assert_eq!(right.origin.y.to_f64(), f64::from(-240.0 + EDGE));
    }

    #[test]
    fn strips_cover_the_ring_once_and_never_overlap() {
        for (width, height) in [(1920.0, 1080.0), (2560.0, 1440.0), (1440.0, 900.0)] {
            let found = placed(display(width, height), (0.0, 0.0));
            let covered: f64 = found.iter().map(|(_, bounds)| area(*bounds)).sum();
            let inner = f64::from(width - EDGE * 2.0) * f64::from(height - EDGE * 2.0);
            assert_eq!(covered, f64::from(width) * f64::from(height) - inner);
            for (index, (_, first)) in found.iter().enumerate() {
                for (_, second) in &found[index + 1..] {
                    assert_eq!(intersect_bounds(*first, *second), None);
                }
            }
        }
    }

    #[test]
    fn each_strip_draws_the_display_frame_shifted_to_its_own_corner() {
        let shown = display(1920.0, 1080.0);
        let origins: Vec<(f64, f64)> = strips(shown)
            .iter()
            .map(|strip| {
                let frame = strip.frame(shown);
                assert_eq!(frame.size, shown);
                (frame.origin.x.to_f64(), frame.origin.y.to_f64())
            })
            .collect();
        let edge = f64::from(EDGE);
        assert_eq!(
            origins,
            [
                (0.0, 0.0),
                (0.0, -(1080.0 - edge)),
                (0.0, -edge),
                (-(1920.0 - edge), -edge),
            ]
        );
    }

    #[test]
    fn a_display_with_no_room_inside_the_edge_gets_no_strips() {
        assert!(strips(display(1920.0, EDGE * 2.0)).is_empty());
        assert!(strips(display(EDGE * 2.0, 1080.0)).is_empty());
        assert!(strips(display(0.0, 0.0)).is_empty());
    }
}
