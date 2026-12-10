use gpui::{point, px, size, Bounds, Pixels, Point, Size};

use crate::dead_zone::{self, DeadZone};

pub const CORNER_MARGIN: f32 = 24.0;
pub const TOP_CENTER_MARGIN: f32 = 48.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Corner(Corner),
    TopCenter,
    Center,
    Spot { across: f32, down: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorPlacement {
    anchor: Anchor,
    margin: f32,
}

impl MonitorPlacement {
    pub const fn corner(corner: Corner, margin: f32) -> Self {
        Self {
            anchor: Anchor::Corner(corner),
            margin,
        }
    }

    pub const fn top_center(margin: f32) -> Self {
        Self {
            anchor: Anchor::TopCenter,
            margin,
        }
    }

    pub const fn raised(self, by: f32) -> Self {
        Self {
            anchor: self.anchor,
            margin: self.margin - by,
        }
    }

    pub const fn center() -> Self {
        Self {
            anchor: Anchor::Center,
            margin: CORNER_MARGIN,
        }
    }

    pub fn spot(across: f32, down: f32, margin: f32) -> Self {
        Self {
            anchor: Anchor::Spot {
                across: unit(across),
                down: unit(down),
            },
            margin,
        }
    }

    pub fn fractions(self) -> (f32, f32) {
        match self.anchor {
            Anchor::Corner(Corner::TopLeft) => (0.0, 0.0),
            Anchor::Corner(Corner::TopRight) => (1.0, 0.0),
            Anchor::Corner(Corner::BottomLeft) => (0.0, 1.0),
            Anchor::Corner(Corner::BottomRight) => (1.0, 1.0),
            Anchor::TopCenter => (0.5, 0.0),
            Anchor::Center => (0.5, 1.0 / 3.0),
            Anchor::Spot { across, down } => (across, down),
        }
    }

    pub fn bounds(self, monitor: Bounds<Pixels>, content: Size<Pixels>) -> Bounds<Pixels> {
        let content = clamped_to_monitor(content, monitor, self.margin);
        match self.anchor {
            Anchor::Corner(corner) => corner_bounds(monitor, corner, content, self.margin),
            Anchor::TopCenter => top_center_bounds(monitor, content, self.margin),
            Anchor::Center => centered_bounds(monitor, content),
            Anchor::Spot { across, down } => {
                spot_bounds(monitor, content, across, down, self.margin)
            }
        }
    }

    pub(crate) fn memory_label(self) -> String {
        format!("{:?}:{}", self.anchor, self.margin)
    }

    pub fn resized(self, current: Bounds<Pixels>, content: Size<Pixels>) -> Bounds<Pixels> {
        if let Anchor::Spot { across, down } = self.anchor {
            return Bounds::new(
                point(
                    current.origin.x + (current.size.width - content.width) * across,
                    current.origin.y + (current.size.height - content.height) * down,
                ),
                content,
            );
        }
        let x = match self.anchor {
            Anchor::Corner(Corner::TopLeft | Corner::BottomLeft) => current.origin.x,
            Anchor::Corner(Corner::TopRight | Corner::BottomRight) => {
                current.origin.x + current.size.width - content.width
            }
            Anchor::TopCenter | Anchor::Center | Anchor::Spot { .. } => {
                current.origin.x + (current.size.width - content.width) / 2.0
            }
        };
        let y = match self.anchor {
            Anchor::Corner(Corner::TopLeft | Corner::TopRight) | Anchor::TopCenter => {
                current.origin.y
            }
            Anchor::Corner(Corner::BottomLeft | Corner::BottomRight) => {
                current.origin.y + current.size.height - content.height
            }
            Anchor::Center | Anchor::Spot { .. } => {
                current.origin.y + (current.size.height - content.height) / 2.0
            }
        };
        Bounds::new(point(x, y), content)
    }

    pub fn clear_area(
        self,
        monitor: Bounds<Pixels>,
        content: Size<Pixels>,
        zones: &[DeadZone],
    ) -> Bounds<Pixels> {
        let mut area = monitor;
        for _ in 0..zones.len() {
            let next = dead_zone::clear_area(area, self.bounds(area, content), zones);
            if next == area {
                break;
            }
            area = next;
        }
        area
    }

    pub fn clear_bounds(
        self,
        monitor: Bounds<Pixels>,
        content: Size<Pixels>,
        zones: &[DeadZone],
    ) -> Bounds<Pixels> {
        self.bounds(self.clear_area(monitor, content, zones), content)
    }

    pub fn projected_bounds(
        self,
        monitor: Bounds<Pixels>,
        content: Size<Pixels>,
        viewport: Bounds<Pixels>,
        zones: &[DeadZone],
    ) -> Option<Bounds<Pixels>> {
        project_bounds(self.clear_bounds(monitor, content, zones), viewport)
    }
}

pub fn anchor_placement(anchor: &str) -> Option<MonitorPlacement> {
    match anchor {
        "top-center" => Some(MonitorPlacement::top_center(TOP_CENTER_MARGIN)),
        "top-left" => Some(MonitorPlacement::corner(Corner::TopLeft, CORNER_MARGIN)),
        "top-right" => Some(MonitorPlacement::corner(Corner::TopRight, CORNER_MARGIN)),
        "bottom-left" => Some(MonitorPlacement::corner(Corner::BottomLeft, CORNER_MARGIN)),
        "bottom-right" => Some(MonitorPlacement::corner(Corner::BottomRight, CORNER_MARGIN)),
        "center" => Some(MonitorPlacement::center()),
        _ => None,
    }
}

pub fn clamp_origin_to_monitor(
    monitor: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    margin: f32,
) -> Bounds<Pixels> {
    let margin = px(margin);
    let min_x = monitor.origin.x + margin;
    let min_y = monitor.origin.y + margin;
    let max_x = monitor.origin.x + monitor.size.width - bounds.size.width - margin;
    let max_y = monitor.origin.y + monitor.size.height - bounds.size.height - margin;
    Bounds::new(
        point(
            bounds.origin.x.min(max_x).max(min_x),
            bounds.origin.y.min(max_y).max(min_y),
        ),
        bounds.size,
    )
}

pub fn monitor_at_point(
    monitors: &[Bounds<Pixels>],
    point: Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    monitors
        .iter()
        .copied()
        .find(|bounds| bounds_contains(*bounds, point))
}

pub fn nearest_monitor(
    monitors: &[Bounds<Pixels>],
    point: Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    monitor_at_point(monitors, point).or_else(|| {
        monitors
            .iter()
            .copied()
            .min_by(|a, b| distance_to(*a, point).total_cmp(&distance_to(*b, point)))
    })
}

pub fn drop_down_bounds(
    anchor: Bounds<Pixels>,
    content: Size<Pixels>,
    monitor: Bounds<Pixels>,
    margin: f32,
) -> Bounds<Pixels> {
    let below = anchor.origin.y + anchor.size.height;
    let room_below = monitor.origin.y + monitor.size.height - px(margin);
    let y = if below + content.height <= room_below {
        below
    } else {
        anchor.origin.y - content.height
    };
    let x = anchor.origin.x + anchor.size.width - content.width;
    clamp_origin_to_monitor(monitor, Bounds::new(point(x, y), content), margin)
}

fn distance_to(bounds: Bounds<Pixels>, point: Point<Pixels>) -> f64 {
    let (x, y) = (point.x.to_f64(), point.y.to_f64());
    let left = bounds.origin.x.to_f64();
    let top = bounds.origin.y.to_f64();
    let right = left + bounds.size.width.to_f64();
    let bottom = top + bounds.size.height.to_f64();
    let dx = (left - x).max(x - right).max(0.0);
    let dy = (top - y).max(y - bottom).max(0.0);
    dx.hypot(dy)
}

pub fn intersect_bounds(left: Bounds<Pixels>, right: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let x = left.origin.x.to_f64().max(right.origin.x.to_f64());
    let y = left.origin.y.to_f64().max(right.origin.y.to_f64());
    let right_edge = (left.origin.x + left.size.width)
        .to_f64()
        .min((right.origin.x + right.size.width).to_f64());
    let bottom_edge = (left.origin.y + left.size.height)
        .to_f64()
        .min((right.origin.y + right.size.height).to_f64());
    let width = right_edge - x;
    let height = bottom_edge - y;
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px(width as f32), px(height as f32)),
    ))
}

pub fn project_bounds(global: Bounds<Pixels>, viewport: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let clipped = intersect_bounds(global, viewport)?;
    Some(Bounds::new(
        point(
            clipped.origin.x - viewport.origin.x,
            clipped.origin.y - viewport.origin.y,
        ),
        clipped.size,
    ))
}

fn bounds_contains(bounds: Bounds<Pixels>, point: Point<Pixels>) -> bool {
    point.x >= bounds.origin.x
        && point.x < bounds.origin.x + bounds.size.width
        && point.y >= bounds.origin.y
        && point.y < bounds.origin.y + bounds.size.height
}

fn clamped_to_monitor(content: Size<Pixels>, monitor: Bounds<Pixels>, margin: f32) -> Size<Pixels> {
    size(
        clamped_axis(content.width, monitor.size.width, margin),
        clamped_axis(content.height, monitor.size.height, margin),
    )
}

fn clamped_axis(content: Pixels, extent: Pixels, margin: f32) -> Pixels {
    let minimum = if extent < px(1.0) { extent } else { px(1.0) };
    let available = extent - px(2.0 * margin);
    let maximum = if available < minimum {
        minimum
    } else {
        available
    };
    if content > maximum {
        maximum
    } else {
        content
    }
}

fn edge_margin(extent: Pixels, content: Pixels, requested: f32) -> Pixels {
    let available = (extent - content) / 2.0;
    if available <= px(0.0) {
        px(0.0)
    } else if px(requested) > available {
        available
    } else {
        px(requested)
    }
}

fn corner_bounds(
    monitor: Bounds<Pixels>,
    corner: Corner,
    content: Size<Pixels>,
    margin: f32,
) -> Bounds<Pixels> {
    let margin_x = edge_margin(monitor.size.width, content.width, margin);
    let margin_y = edge_margin(monitor.size.height, content.height, margin);
    let min_x = monitor.origin.x + margin_x;
    let max_x = monitor.origin.x + monitor.size.width - content.width - margin_x;
    let min_y = monitor.origin.y + margin_y;
    let max_y = monitor.origin.y + monitor.size.height - content.height - margin_y;
    let x = match corner {
        Corner::TopLeft | Corner::BottomLeft => min_x,
        Corner::TopRight | Corner::BottomRight => max_x,
    };
    let y = match corner {
        Corner::TopLeft | Corner::TopRight => min_y,
        Corner::BottomLeft | Corner::BottomRight => max_y,
    };
    Bounds::new(point(x, y), content)
}

fn top_center_bounds(
    monitor: Bounds<Pixels>,
    content: Size<Pixels>,
    margin: f32,
) -> Bounds<Pixels> {
    let margin_y = edge_margin(monitor.size.height, content.height, margin);
    Bounds::new(
        point(
            monitor.origin.x + (monitor.size.width - content.width) / 2.0,
            monitor.origin.y + margin_y,
        ),
        content,
    )
}

fn unit(fraction: f32) -> f32 {
    if fraction.is_nan() {
        0.0
    } else {
        fraction.clamp(0.0, 1.0)
    }
}

fn spot_bounds(
    monitor: Bounds<Pixels>,
    content: Size<Pixels>,
    across: f32,
    down: f32,
    margin: f32,
) -> Bounds<Pixels> {
    let margin_x = edge_margin(monitor.size.width, content.width, margin);
    let margin_y = edge_margin(monitor.size.height, content.height, margin);
    let travel_x = monitor.size.width - content.width - margin_x * 2.0;
    let travel_y = monitor.size.height - content.height - margin_y * 2.0;
    Bounds::new(
        point(
            monitor.origin.x + margin_x + travel_x * across,
            monitor.origin.y + margin_y + travel_y * down,
        ),
        content,
    )
}

fn centered_bounds(monitor: Bounds<Pixels>, content: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(
            monitor.origin.x + (monitor.size.width - content.width) / 2.0,
            monitor.origin.y + (monitor.size.height - content.height) / 3.0,
        ),
        content,
    )
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size, Bounds};

    use proptest::prelude::*;

    use super::{
        clamp_origin_to_monitor, drop_down_bounds, intersect_bounds, monitor_at_point,
        nearest_monitor, project_bounds, Anchor, Corner, MonitorPlacement, CORNER_MARGIN,
    };
    use crate::dead_zone::{DeadZone, Edge};

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn three_monitors() -> [Bounds<gpui::Pixels>; 3] {
        [
            rect(0.0, 0.0, 1920.0, 1080.0),
            rect(1920.0, 0.0, 2560.0, 1440.0),
            rect(4480.0, 0.0, 2560.0, 1440.0),
        ]
    }

    fn notch() -> DeadZone {
        DeadZone {
            edge: Edge::Top,
            bounds: Bounds::new(point(px(663.5), px(0.0)), size(px(185.0), px(32.0))),
        }
    }

    #[test]
    fn clamping_leaves_an_on_screen_window_untouched() {
        let monitor = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let window = Bounds::new(point(px(100.0), px(80.0)), size(px(360.0), px(400.0)));
        assert_eq!(clamp_origin_to_monitor(monitor, window, 12.0), window);
    }

    #[test]
    fn clamping_pulls_an_off_screen_window_back_inside_the_margin() {
        let monitor = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let below = Bounds::new(point(px(100.0), px(1100.0)), size(px(360.0), px(400.0)));
        assert_eq!(
            clamp_origin_to_monitor(monitor, below, 12.0)
                .origin
                .y
                .to_f64(),
            1080.0 - 400.0 - 12.0
        );
        let off_left = Bounds::new(point(px(-300.0), px(80.0)), size(px(360.0), px(400.0)));
        assert_eq!(
            clamp_origin_to_monitor(monitor, off_left, 12.0)
                .origin
                .x
                .to_f64(),
            12.0
        );
    }

    #[test]
    fn clamping_pins_an_oversized_window_to_the_top_left_margin() {
        let monitor = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(300.0)));
        let oversized = Bounds::new(point(px(900.0), px(900.0)), size(px(2000.0), px(1500.0)));
        let clamped = clamp_origin_to_monitor(monitor, oversized, 8.0);
        assert_eq!(clamped.origin.x.to_f64(), 8.0);
        assert_eq!(clamped.origin.y.to_f64(), 8.0);
    }

    #[test]
    fn placements_share_monitor_relative_geometry() {
        let monitor = Bounds::new(point(px(2560.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let content = size(px(520.0), px(78.0));
        let cases = [
            (
                MonitorPlacement::top_center(48.0),
                Anchor::TopCenter,
                (3260.0, 48.0),
            ),
            (
                MonitorPlacement::corner(Corner::BottomRight, 24.0),
                Anchor::Corner(Corner::BottomRight),
                (3936.0, 978.0),
            ),
            (MonitorPlacement::center(), Anchor::Center, (3260.0, 334.0)),
        ];

        for (placement, anchor, expected) in cases {
            assert_eq!(placement.anchor, anchor);
            let bounds = placement.bounds(monitor, content);
            assert_eq!(
                (bounds.origin.x.to_f64(), bounds.origin.y.to_f64()),
                expected
            );
        }
    }

    #[test]
    fn monitor_resolution_uses_physical_topology() {
        let primary = Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)));
        let secondary = Bounds::new(point(px(2560.0), px(0.0)), size(px(1920.0), px(1080.0)));

        assert_eq!(
            monitor_at_point(&[primary, secondary], point(px(3000.0), px(500.0))),
            Some(secondary)
        );
        assert_eq!(
            monitor_at_point(&[primary, secondary], point(px(2000.0), px(500.0))),
            Some(primary)
        );
    }

    #[test]
    fn projection_converts_global_bounds_to_viewport_coordinates() {
        let viewport = Bounds::new(point(px(2560.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let global = Bounds::new(point(px(3260.0), px(48.0)), size(px(520.0), px(78.0)));

        assert_eq!(
            project_bounds(global, viewport),
            Some(Bounds::new(
                point(px(700.0), px(48.0)),
                size(px(520.0), px(78.0))
            ))
        );
        assert_eq!(
            intersect_bounds(
                global,
                Bounds::new(point(px(0.0), px(0.0)), size(px(2560.0), px(1440.0)))
            ),
            None
        );
    }

    #[test]
    fn placement_stays_inside_negative_and_tiny_monitor_bounds() {
        let monitor = Bounds::new(point(px(-20.0), px(-10.0)), size(px(20.0), px(10.0)));
        let bounds = MonitorPlacement::corner(Corner::BottomRight, 24.0)
            .bounds(monitor, size(px(340.0), px(76.0)));

        assert_eq!(
            bounds,
            Bounds::new(point(px(-10.5), px(-5.5)), size(px(1.0), px(1.0)))
        );
    }

    #[test]
    fn a_spot_travels_between_the_margins() {
        let monitor = Bounds::new(point(px(1920.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let content = size(px(400.0), px(100.0));
        let cases = [
            ((0.0, 0.0), (1944.0, 24.0)),
            ((1.0, 1.0), (3416.0, 956.0)),
            ((0.5, 0.5), (2680.0, 490.0)),
            ((0.25, 0.75), (2312.0, 723.0)),
        ];
        for ((across, down), expected) in cases {
            let bounds = MonitorPlacement::spot(across, down, 24.0).bounds(monitor, content);
            assert_eq!(
                (bounds.origin.x.to_f64(), bounds.origin.y.to_f64()),
                expected,
                "{across},{down}"
            );
        }
        assert_eq!(
            MonitorPlacement::spot(1.0, 1.0, CORNER_MARGIN).bounds(monitor, content),
            MonitorPlacement::corner(Corner::BottomRight, CORNER_MARGIN).bounds(monitor, content)
        );
        assert_eq!(
            MonitorPlacement::spot(2.0, f32::NAN, 24.0).fractions(),
            (1.0, 0.0)
        );
    }

    #[test]
    fn every_anchor_names_its_fractions() {
        let cases = [
            (MonitorPlacement::corner(Corner::TopLeft, 24.0), (0.0, 0.0)),
            (MonitorPlacement::corner(Corner::TopRight, 24.0), (1.0, 0.0)),
            (
                MonitorPlacement::corner(Corner::BottomLeft, 24.0),
                (0.0, 1.0),
            ),
            (
                MonitorPlacement::corner(Corner::BottomRight, 24.0),
                (1.0, 1.0),
            ),
            (MonitorPlacement::top_center(48.0), (0.5, 0.0)),
            (MonitorPlacement::spot(0.3, 0.6, 24.0), (0.3, 0.6)),
        ];
        for (placement, fractions) in cases {
            assert_eq!(placement.fractions(), fractions, "{placement:?}");
        }
    }

    #[test]
    fn a_resized_spot_keeps_its_fraction_of_the_room_fixed() {
        let current = Bounds::new(point(px(100.0), px(200.0)), size(px(400.0), px(100.0)));
        let wider = size(px(500.0), px(300.0));
        let resized = MonitorPlacement::spot(0.25, 1.0, 24.0).resized(current, wider);
        assert_eq!(resized.origin, point(px(75.0), px(0.0)));
        assert_eq!(resized.size, wider);
    }

    #[test]
    fn resized_keeps_the_anchored_edges_fixed() {
        let current = Bounds::new(point(px(1458.0), px(1201.0)), size(px(440.0), px(68.0)));
        let taller = size(px(440.0), px(200.0));

        let bottom_right =
            MonitorPlacement::corner(Corner::BottomRight, 24.0).resized(current, taller);
        assert_eq!(bottom_right.origin, point(px(1458.0), px(1069.0)));
        assert_eq!(bottom_right.size, taller);

        let top_left = MonitorPlacement::corner(Corner::TopLeft, 24.0).resized(current, taller);
        assert_eq!(top_left.origin, current.origin);

        let center = MonitorPlacement::center().resized(current, taller);
        assert_eq!(center.origin, point(px(1458.0), px(1135.0)));
    }

    #[test]
    fn placements_move_below_a_dead_zone_they_would_land_on() {
        let laptop = Bounds::new(point(px(0.0), px(0.0)), size(px(1512.0), px(982.0)));
        let chip = size(px(300.0), px(30.0));
        let cases = [
            (
                MonitorPlacement::top_center(12.0),
                point(px(606.0), px(44.0)),
            ),
            (
                MonitorPlacement::top_center(48.0),
                point(px(606.0), px(48.0)),
            ),
            (
                MonitorPlacement::corner(Corner::TopLeft, 12.0),
                point(px(12.0), px(12.0)),
            ),
            (
                MonitorPlacement::corner(Corner::BottomRight, 12.0),
                point(px(1200.0), px(940.0)),
            ),
        ];
        for (placement, origin) in cases {
            assert_eq!(
                placement.clear_bounds(laptop, chip, &[notch()]).origin,
                origin,
                "{placement:?}"
            );
        }
    }

    #[test]
    fn placements_without_dead_zones_keep_their_monitor_geometry() {
        let monitor = Bounds::new(point(px(2560.0), px(0.0)), size(px(1920.0), px(1080.0)));
        let content = size(px(300.0), px(30.0));
        let placement = MonitorPlacement::top_center(12.0);
        assert_eq!(
            placement.clear_bounds(monitor, content, &[]),
            placement.bounds(monitor, content)
        );
        assert_eq!(placement.clear_area(monitor, content, &[]), monitor);
    }

    #[test]
    fn a_drop_down_opens_below_flips_above_and_stays_inside_its_monitor() {
        let content = size(px(218.0), px(218.0));
        let cases = [
            (
                rect(216.0, 280.0, 488.0, 36.0),
                rect(0.0, 0.0, 1000.0, 1080.0),
                (486.0, 316.0),
            ),
            (
                rect(216.0, 880.0, 488.0, 36.0),
                rect(0.0, 0.0, 1000.0, 1080.0),
                (486.0, 662.0),
            ),
            (
                rect(916.0, 180.0, 488.0, 36.0),
                rect(0.0, 0.0, 1000.0, 1080.0),
                (774.0, 216.0),
            ),
            (
                rect(757.0, 967.0, 46.0, 46.0),
                rect(0.0, 0.0, 1920.0, 1080.0),
                (585.0, 749.0),
            ),
            (
                rect(10.0, 100.0, 46.0, 46.0),
                rect(0.0, 0.0, 1920.0, 1080.0),
                (8.0, 146.0),
            ),
            (
                rect(1930.0, 1400.0, 46.0, 30.0),
                rect(1920.0, 0.0, 2560.0, 1440.0),
                (1928.0, 1182.0),
            ),
        ];
        for (anchor, monitor, expected) in cases {
            let placed = drop_down_bounds(anchor, content, monitor, 8.0);
            assert_eq!(
                (placed.origin.x.to_f64(), placed.origin.y.to_f64()),
                expected,
                "anchor {anchor:?} on {monitor:?}"
            );
            assert_eq!(placed.size, content);
        }
    }

    #[test]
    fn the_nearest_monitor_holds_the_point_or_lies_closest_to_it() {
        let [left, middle, right] = three_monitors();
        let cases = [
            ((500.0, 500.0), Some(left)),
            ((3000.0, 1300.0), Some(middle)),
            ((7039.0, 1439.0), Some(right)),
            ((1000.0, 1300.0), Some(left)),
            ((1900.0, 1400.0), Some(middle)),
            ((-50.0, -50.0), Some(left)),
        ];
        for ((x, y), expected) in cases {
            assert_eq!(
                nearest_monitor(&three_monitors(), point(px(x), px(y))),
                expected,
                "point {x},{y}"
            );
        }
        assert_eq!(nearest_monitor(&[], point(px(0.0), px(0.0))), None);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn a_drop_down_never_leaves_the_monitor_that_holds_its_anchor(
            index in 0usize..3,
            across in 0.0f32..=1.0,
            down in 0.0f32..=1.0,
        ) {
            let monitors = three_monitors();
            let monitor = monitors[index];
            let travel = monitor.size - size(px(46.0), px(46.0));
            let anchor = Bounds::new(
                point(
                    monitor.origin.x + travel.width * across,
                    monitor.origin.y + travel.height * down,
                ),
                size(px(46.0), px(46.0)),
            );
            prop_assert_eq!(nearest_monitor(&monitors, anchor.center()), Some(monitor));
            let placed = drop_down_bounds(anchor, size(px(218.0), px(218.0)), monitor, 8.0);
            let inner = Bounds::new(
                monitor.origin + point(px(8.0), px(8.0)),
                monitor.size - size(px(16.0), px(16.0)),
            );
            prop_assert!(placed.origin.x >= inner.origin.x);
            prop_assert!(placed.origin.y >= inner.origin.y);
            prop_assert!(placed.origin.x + placed.size.width <= inner.origin.x + inner.size.width);
            prop_assert!(placed.origin.y + placed.size.height <= inner.origin.y + inner.size.height);
        }
    }
}
