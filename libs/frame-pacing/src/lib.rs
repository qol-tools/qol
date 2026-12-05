mod demand;
mod stale_surface;

use std::time::Duration;

pub use demand::{FrameDemand, IDLE_FRAMES_BEFORE_PARK};
pub use stale_surface::{
    names_out_of_date_frame, note_unpresented_frame, unpresented_frames, SurfaceRebuild,
    SURFACE_REBUILD_RETRY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub area: Rect,
    pub frame_period: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeTiming {
    pub dot_clock: u32,
    pub htotal: u16,
    pub vtotal: u16,
    pub interlaced: bool,
    pub double_scan: bool,
}

const FASTEST_FRAME_PERIOD: Duration = Duration::from_millis(1);
const SLOWEST_FRAME_PERIOD: Duration = Duration::from_millis(100);
const RETARGET_TOLERANCE_PER_MILLE: u128 = 10;

pub fn mode_frame_period(mode: ModeTiming) -> Option<Duration> {
    let mut lines = u128::from(mode.vtotal);
    if mode.double_scan {
        lines *= 2;
    }
    let mut pixels_per_refresh = u128::from(mode.htotal) * lines;
    if mode.interlaced {
        pixels_per_refresh /= 2;
    }
    if mode.dot_clock == 0 || pixels_per_refresh == 0 {
        return None;
    }
    let nanos = pixels_per_refresh * 1_000_000_000 / u128::from(mode.dot_clock);
    let period = Duration::from_nanos(u64::try_from(nanos).ok()?);
    (FASTEST_FRAME_PERIOD..=SLOWEST_FRAME_PERIOD)
        .contains(&period)
        .then_some(period)
}

pub fn window_frame_period(monitors: &[Monitor], window: Rect) -> Option<Duration> {
    monitors
        .iter()
        .filter(|monitor| overlap_area(monitor.area, window) > 0)
        .map(|monitor| monitor.frame_period)
        .min()
        .or_else(|| nearest_monitor(monitors, window).map(|monitor| monitor.frame_period))
}

pub fn should_retarget(current: Duration, wanted: Duration) -> bool {
    current.abs_diff(wanted).as_nanos() * 1000 > current.as_nanos() * RETARGET_TOLERANCE_PER_MILLE
}

fn overlap_area(a: Rect, b: Rect) -> i64 {
    let width = span_overlap(a.x, a.width, b.x, b.width);
    let height = span_overlap(a.y, a.height, b.y, b.height);
    width * height
}

fn span_overlap(start_a: i32, len_a: u32, start_b: i32, len_b: u32) -> i64 {
    let end_a = i64::from(start_a) + i64::from(len_a);
    let end_b = i64::from(start_b) + i64::from(len_b);
    (end_a.min(end_b) - i64::from(start_a).max(i64::from(start_b))).max(0)
}

fn nearest_monitor(monitors: &[Monitor], window: Rect) -> Option<&Monitor> {
    let center_x = i64::from(window.x) + i64::from(window.width) / 2;
    let center_y = i64::from(window.y) + i64::from(window.height) / 2;
    monitors.iter().min_by_key(|monitor| {
        let dx = distance_outside(center_x, monitor.area.x, monitor.area.width);
        let dy = distance_outside(center_y, monitor.area.y, monitor.area.height);
        dx * dx + dy * dy
    })
}

fn distance_outside(point: i64, start: i32, len: u32) -> i64 {
    let start = i64::from(start);
    let end = start + i64::from(len);
    if point < start {
        start - point
    } else if point >= end {
        point - end + 1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LG_165: ModeTiming = ModeTiming {
        dot_clock: 699_500_000,
        htotal: 2720,
        vtotal: 1559,
        interlaced: false,
        double_scan: false,
    };
    const ODYSSEY_165: ModeTiming = ModeTiming {
        dot_clock: 647_500_000,
        htotal: 2650,
        vtotal: 1481,
        interlaced: false,
        double_scan: false,
    };
    const HDMI_60: ModeTiming = ModeTiming {
        dot_clock: 148_500_000,
        htotal: 2200,
        vtotal: 1125,
        interlaced: false,
        double_scan: false,
    };

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn period(mode: ModeTiming) -> Duration {
        mode_frame_period(mode).expect("valid mode")
    }

    fn desk() -> Vec<Monitor> {
        vec![
            Monitor {
                area: rect(1920, 0, 2560, 1440),
                frame_period: period(LG_165),
            },
            Monitor {
                area: rect(0, 0, 1920, 1080),
                frame_period: period(HDMI_60),
            },
            Monitor {
                area: rect(4480, 0, 2560, 1440),
                frame_period: period(ODYSSEY_165),
            },
        ]
    }

    #[test]
    fn mode_timings_give_their_refresh_period() {
        let cases = [
            (LG_165, Some(6_062_158)),
            (ODYSSEY_165, Some(6_061_235)),
            (HDMI_60, Some(16_666_666)),
            (
                ModeTiming {
                    interlaced: true,
                    ..HDMI_60
                },
                Some(8_333_333),
            ),
            (
                ModeTiming {
                    double_scan: true,
                    ..HDMI_60
                },
                Some(33_333_333),
            ),
            (
                ModeTiming {
                    dot_clock: 0,
                    ..HDMI_60
                },
                None,
            ),
            (
                ModeTiming {
                    htotal: 0,
                    ..HDMI_60
                },
                None,
            ),
            (
                ModeTiming {
                    vtotal: 0,
                    ..HDMI_60
                },
                None,
            ),
            (
                ModeTiming {
                    dot_clock: 1,
                    ..HDMI_60
                },
                None,
            ),
            (
                ModeTiming {
                    dot_clock: u32::MAX,
                    htotal: 1,
                    vtotal: 1,
                    ..HDMI_60
                },
                None,
            ),
        ];
        for (mode, nanos) in cases {
            assert_eq!(
                mode_frame_period(mode),
                nanos.map(Duration::from_nanos),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn a_window_is_paced_by_the_fastest_monitor_it_touches() {
        let lg = period(LG_165);
        let hdmi = period(HDMI_60);
        let odyssey = period(ODYSSEY_165);
        let cases = [
            ("on the 60 Hz monitor", rect(100, 100, 800, 600), Some(hdmi)),
            ("on the primary", rect(2400, 200, 1100, 800), Some(lg)),
            (
                "on the right monitor",
                rect(5000, 100, 900, 700),
                Some(odyssey),
            ),
            (
                "across the 60/165 seam",
                rect(1800, 100, 400, 300),
                Some(lg),
            ),
            (
                "one pixel over the seam",
                rect(1000, 100, 921, 300),
                Some(lg),
            ),
            (
                "touching the seam only",
                rect(1000, 100, 920, 300),
                Some(hdmi),
            ),
            (
                "across both 165 Hz monitors",
                rect(4000, 100, 900, 300),
                Some(odyssey),
            ),
            (
                "below the short monitor",
                rect(400, 1200, 300, 200),
                Some(hdmi),
            ),
            ("left of everything", rect(-900, 100, 300, 200), Some(hdmi)),
            (
                "far right of everything",
                rect(9000, 100, 300, 200),
                Some(odyssey),
            ),
            ("zero sized on the primary", rect(2500, 500, 0, 0), Some(lg)),
            ("zero sized on the 60 Hz", rect(500, 500, 0, 0), Some(hdmi)),
        ];
        for (name, window, expected) in cases {
            assert_eq!(window_frame_period(&desk(), window), expected, "{name}");
        }
    }

    #[test]
    fn the_first_monitor_no_longer_decides_for_every_window() {
        let mut hdmi_first = desk();
        hdmi_first.rotate_right(2);
        assert_eq!(hdmi_first[0].area, rect(0, 0, 1920, 1080));
        assert_eq!(
            window_frame_period(&hdmi_first, rect(2400, 200, 1100, 800)),
            Some(period(LG_165))
        );
    }

    #[test]
    fn no_monitor_gives_no_period() {
        assert_eq!(window_frame_period(&[], rect(0, 0, 100, 100)), None);
    }

    #[test]
    fn only_a_real_rate_change_retargets() {
        let lg = period(LG_165);
        let cases = [
            (lg, lg, false),
            (lg, period(ODYSSEY_165), false),
            (period(HDMI_60), lg, true),
            (lg, period(HDMI_60), true),
            (
                Duration::from_micros(10_000),
                Duration::from_micros(10_099),
                false,
            ),
            (
                Duration::from_micros(10_000),
                Duration::from_micros(10_101),
                true,
            ),
        ];
        for (current, wanted, expected) in cases {
            assert_eq!(
                should_retarget(current, wanted),
                expected,
                "{current:?} -> {wanted:?}"
            );
        }
    }
}
