use std::process::Command;
use std::thread;
use std::time::Duration;

use qol_windowing::MonitorBounds;

use super::fullscreen_pin;
use super::scripts;
use super::system::{run_cinnamon_eval, run_status};

const SETTLE_POLL: Duration = Duration::from_millis(10);
const SETTLE_CHECKS: u32 = 120;
const SETTLED_AFTER: u32 = 20;
const NO_MONITOR: i32 = -1;

pub fn move_monitor(script: &str, reveal_taskbar_after_move: bool) -> Result<(), String> {
    let report = move_window(&CinnamonDesktop, script)?;
    if reveal_taskbar_after_move && report.from != report.to && !report.fullscreen {
        reveal_taskbar()?;
    }
    Ok(())
}

trait Desktop {
    fn eval(&self, script: &str) -> Result<String, String>;

    fn release_fullscreen_pin(&self, xid: u32) -> Result<(), String>;

    fn pause(&self);
}

struct CinnamonDesktop;

impl Desktop for CinnamonDesktop {
    fn eval(&self, script: &str) -> Result<String, String> {
        run_cinnamon_eval(script)
    }

    fn release_fullscreen_pin(&self, xid: u32) -> Result<(), String> {
        fullscreen_pin::release(xid)
    }

    fn pause(&self) {
        thread::sleep(SETTLE_POLL);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct MoveReport {
    from: i32,
    to: i32,
    landed: i32,
    fullscreen: bool,
    xid: u32,
}

impl MoveReport {
    fn parse(output: &str) -> Option<Self> {
        let (from, to) = parse_monitor_move(output)?;
        Some(Self {
            from,
            to,
            landed: field(output, "landed=")?.parse().ok()?,
            fullscreen: field(output, "fullscreen=")? == "true",
            xid: field(output, "xid=")?.parse().ok()?,
        })
    }
}

fn move_window(desktop: &impl Desktop, script: &str) -> Result<MoveReport, String> {
    let output = desktop.eval(script)?;
    let report = MoveReport::parse(&output)
        .ok_or_else(|| format!("Cinnamon answered the monitor move with {output:?}"))?;
    if report.from == report.to {
        return Ok(report);
    }
    if report.fullscreen {
        keep_on_target(desktop, &report)?;
    } else if report.landed != report.to {
        return Err(format!(
            "The window stayed on monitor {} instead of moving to monitor {}",
            report.landed, report.to
        ));
    }
    Ok(report)
}

fn keep_on_target(desktop: &impl Desktop, report: &MoveReport) -> Result<(), String> {
    let place = scripts::place_on_monitor_script(report.xid, report.to);
    let mut landed = report.landed;
    let mut settled = 0;
    for _ in 0..SETTLE_CHECKS {
        if landed == report.to {
            settled += 1;
            if settled == SETTLED_AFTER {
                return Ok(());
            }
        } else {
            settled = 0;
            desktop.release_fullscreen_pin(report.xid)?;
        }
        desktop.pause();
        landed = monitor_after(&desktop.eval(&place)?);
    }
    Err(format!(
        "The fullscreen window did not stay on monitor {}: it was last on monitor {landed}",
        report.to
    ))
}

fn monitor_after(output: &str) -> i32 {
    field(output, "landed=")
        .and_then(|landed| landed.parse().ok())
        .unwrap_or(NO_MONITOR)
}

fn parse_monitor_move(output: &str) -> Option<(i32, i32)> {
    let section = output.split("Moved from monitor ").nth(1)?;
    let (from_raw, tail) = section.split_once(" to ")?;
    let (to_raw, _) = tail.split_once(" |")?;
    let from = from_raw.trim().parse::<i32>().ok()?;
    let to = to_raw.trim().parse::<i32>().ok()?;
    Some((from, to))
}

fn field<'a>(output: &'a str, key: &str) -> Option<&'a str> {
    let value = output.split(key).nth(1)?;
    let digits = value.strip_prefix('-').unwrap_or(value);
    let end = digits
        .find(|character: char| !character.is_ascii_alphanumeric())
        .unwrap_or(digits.len());
    Some(&value[..value.len() - digits.len() + end])
}

fn reveal_taskbar() -> Result<(), String> {
    let output = Command::new("xdotool")
        .args(["getmouselocation", "--shell"])
        .output()
        .map_err(|error| format!("Failed to run xdotool: {error}"))?;

    if !output.status.success() {
        return Err("Failed to read mouse location".to_string());
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let mut x = None;
    let mut y = None;
    for line in raw.lines() {
        if let Some(value) = line.strip_prefix("X=") {
            x = value.parse::<i32>().ok();
        }
        if let Some(value) = line.strip_prefix("Y=") {
            y = value.parse::<i32>().ok();
        }
    }

    let x = x.ok_or_else(|| "Missing mouse X coordinate".to_string())?;
    let y = y.ok_or_else(|| "Missing mouse Y coordinate".to_string())?;

    let (edge_x, edge_y) = display_edge_point(x, y)?;

    run_status(
        "xdotool",
        &[
            "mousemove",
            "--sync",
            &edge_x.to_string(),
            &edge_y.to_string(),
        ],
    )?;
    thread::sleep(Duration::from_millis(100));
    run_status("xdotool", &["mousemove", &x.to_string(), &y.to_string()])?;
    Ok(())
}

fn display_edge_point(pointer_x: i32, pointer_y: i32) -> Result<(i32, i32), String> {
    if let Some(bounds) = xrandr_monitor_bounds()
        .into_iter()
        .find(|bounds| bounds.contains(pointer_x, pointer_y))
    {
        let edge_x = pointer_x.clamp(bounds.left(), bounds.right());
        let edge_y = bounds.bottom();
        return Ok((edge_x, edge_y));
    }

    display_edge_point_from_root_geometry()
}

fn display_edge_point_from_root_geometry() -> Result<(i32, i32), String> {
    let output = Command::new("xdotool")
        .arg("getdisplaygeometry")
        .output()
        .map_err(|error| format!("Failed to run xdotool: {error}"))?;

    if !output.status.success() {
        return Err("Failed to read display geometry".to_string());
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let mut parts = raw.split_whitespace();
    let width = parts
        .next()
        .and_then(|value| value.parse::<i32>().ok())
        .ok_or_else(|| "Missing display width".to_string())?;
    let height = parts
        .next()
        .and_then(|value| value.parse::<i32>().ok())
        .ok_or_else(|| "Missing display height".to_string())?;

    Ok((width.saturating_sub(1), height.saturating_sub(1)))
}

trait MonitorBoundsExt {
    fn left(self) -> i32;

    fn right(self) -> i32;

    fn bottom(self) -> i32;

    fn contains(self, px: i32, py: i32) -> bool;
}

impl MonitorBoundsExt for MonitorBounds {
    fn left(self) -> i32 {
        self.x as i32
    }

    fn right(self) -> i32 {
        (self.x as i32)
            .saturating_add(self.width as i32)
            .saturating_sub(1)
    }

    fn bottom(self) -> i32 {
        (self.y as i32)
            .saturating_add(self.height as i32)
            .saturating_sub(1)
    }

    fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x as i32
            && px < (self.x as i32).saturating_add(self.width as i32)
            && py >= self.y as i32
            && py < (self.y as i32).saturating_add(self.height as i32)
    }
}

fn xrandr_monitor_bounds() -> Vec<MonitorBounds> {
    let output = match Command::new("xrandr").arg("--current").output() {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    qol_runtime::display::x11::parse_monitors(&stdout)
        .into_iter()
        .map(|monitor| monitor.bounds)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::{move_window, scripts, Desktop, MoveReport, SETTLED_AFTER, SETTLE_CHECKS};

    const RELATIVE_MOVE: &str = "move one monitor to the right";
    const XID: u32 = 222_298_113;

    struct FakeDesktop {
        monitors: i32,
        monitor: Cell<i32>,
        fullscreen: bool,
        pinned: Cell<bool>,
        pin_lets_go: bool,
        release_lag: u32,
        release_on_its_way: Cell<Option<u32>>,
        reclaims: RefCell<Vec<(u32, i32)>>,
        releases: Cell<u32>,
        relative_moves: Cell<u32>,
        placements: Cell<u32>,
        garbled: bool,
    }

    impl FakeDesktop {
        fn window(fullscreen: bool, pinned: bool) -> Self {
            Self {
                monitors: 3,
                monitor: Cell::new(0),
                fullscreen,
                pinned: Cell::new(pinned),
                pin_lets_go: true,
                release_lag: 0,
                release_on_its_way: Cell::new(None),
                reclaims: RefCell::new(Vec::new()),
                releases: Cell::new(0),
                relative_moves: Cell::new(0),
                placements: Cell::new(0),
                garbled: false,
            }
        }

        fn reclaiming(self, reclaims: impl IntoIterator<Item = (u32, i32)>) -> Self {
            self.reclaims.borrow_mut().extend(reclaims);
            self
        }

        fn move_to(&self, monitor: i32) {
            if !self.pinned.get() {
                self.monitor.set(monitor);
            }
        }

        fn deliver_release(&self) {
            match self.release_on_its_way.get() {
                Some(0) => {
                    self.pinned.set(false);
                    self.release_on_its_way.set(None);
                }
                Some(placements) => self.release_on_its_way.set(Some(placements - 1)),
                None => {}
            }
        }

        fn let_the_game_reclaim(&self) {
            let placement = self.placements.get();
            let reclaimed = self
                .reclaims
                .borrow()
                .iter()
                .find(|(at, _)| *at == placement)
                .map(|(_, monitor)| *monitor);
            if let Some(monitor) = reclaimed {
                self.monitor.set(monitor);
                self.pinned.set(true);
            }
        }
    }

    impl Desktop for FakeDesktop {
        fn eval(&self, script: &str) -> Result<String, String> {
            if self.garbled {
                return Ok("\"undefined\"".into());
            }
            if script == RELATIVE_MOVE {
                self.relative_moves.set(self.relative_moves.get() + 1);
                let from = self.monitor.get();
                let to = (from + 1) % self.monitors;
                self.move_to(to);
                return Ok(format!(
                    "\"Moved from monitor {from} to {to} | fullscreen={} | landed={} | xid={XID}\"",
                    self.fullscreen,
                    self.monitor.get()
                ));
            }
            assert_eq!(
                script,
                scripts::place_on_monitor_script(XID, 1),
                "the window is placed by xid on the monitor the first move named"
            );
            self.placements.set(self.placements.get() + 1);
            self.deliver_release();
            self.let_the_game_reclaim();
            self.move_to(1);
            Ok(format!("\"landed={}\"", self.monitor.get()))
        }

        fn release_fullscreen_pin(&self, xid: u32) -> Result<(), String> {
            assert_eq!(xid, XID);
            self.releases.set(self.releases.get() + 1);
            if self.pin_lets_go && self.release_on_its_way.get().is_none() {
                self.release_on_its_way.set(Some(self.release_lag));
            }
            Ok(())
        }

        fn pause(&self) {}
    }

    #[test]
    fn reads_the_reply_cinnamon_sends() {
        let report = |landed, fullscreen| MoveReport {
            from: 0,
            to: 1,
            landed,
            fullscreen,
            xid: XID,
        };
        let cases = [
            (
                "\"Moved from monitor 0 to 1 | fullscreen=true | landed=0 | xid=222298113\"",
                Some(report(0, true)),
            ),
            (
                "\"Moved from monitor 0 to 1 | fullscreen=false | landed=1 | xid=222298113\"",
                Some(report(1, false)),
            ),
            (
                "\"Moved from monitor 0 to 1 | fullscreen=false | landed=-1 | xid=222298113\"",
                Some(report(-1, false)),
            ),
            ("\"Moved from monitor 0 to 1\"", None),
            (
                "\"Moved from monitor 0 to 1 | fullscreen=true | landed= | xid=222298113\"",
                None,
            ),
            (
                "\"Moved from monitor 0 to 1 | fullscreen=true | landed=0 | xid=-5\"",
                None,
            ),
        ];

        for (reply, expected) in cases {
            assert_eq!(MoveReport::parse(reply), expected, "reply: {reply}");
        }
    }

    #[test]
    fn a_window_that_is_not_fullscreen_moves_in_one_step() {
        let desktop = FakeDesktop::window(false, false);

        let report = move_window(&desktop, RELATIVE_MOVE).unwrap();

        assert_eq!((report.from, report.to, report.landed), (0, 1, 1));
        assert_eq!(desktop.releases.get(), 0);
        assert_eq!(desktop.placements.get(), 0);
    }

    #[test]
    fn a_fullscreen_window_that_moved_is_watched_until_it_has_stayed() {
        let desktop = FakeDesktop::window(true, false);

        move_window(&desktop, RELATIVE_MOVE).unwrap();

        assert_eq!(desktop.monitor.get(), 1);
        assert_eq!(desktop.releases.get(), 0);
        assert_eq!(desktop.placements.get(), SETTLED_AFTER - 1);
        assert_eq!(desktop.relative_moves.get(), 1);
    }

    #[test]
    fn a_pinned_fullscreen_window_is_released_and_lands_one_monitor_over() {
        for release_lag in 0..4 {
            let desktop = FakeDesktop {
                release_lag,
                ..FakeDesktop::window(true, true)
            };

            move_window(&desktop, RELATIVE_MOVE).unwrap();

            assert_eq!(desktop.monitor.get(), 1, "release_lag={release_lag}");
            assert!(desktop.releases.get() >= 1, "release_lag={release_lag}");
            assert_eq!(
                desktop.relative_moves.get(),
                1,
                "release_lag={release_lag}: a second relative move would carry the window two monitors over"
            );
        }
    }

    #[test]
    fn a_window_the_game_claims_back_is_released_again_wherever_that_happens() {
        for pinned in [false, true] {
            for release_lag in 0..3 {
                for reclaimed_at in 1..SETTLED_AFTER + 4 {
                    for stale_monitor in [0, 2] {
                        let desktop = FakeDesktop {
                            release_lag,
                            ..FakeDesktop::window(true, pinned)
                        }
                        .reclaiming([(reclaimed_at, stale_monitor)]);
                        let case = format!(
                            "pinned={pinned} release_lag={release_lag} reclaimed_at={reclaimed_at} stale_monitor={stale_monitor}"
                        );

                        move_window(&desktop, RELATIVE_MOVE).unwrap();

                        assert_eq!(desktop.relative_moves.get(), 1, "{case}");
                        if desktop.placements.get() >= reclaimed_at {
                            assert_eq!(desktop.monitor.get(), 1, "{case}");
                            assert!(desktop.releases.get() >= 1, "{case}");
                            assert!(
                                desktop.placements.get() >= reclaimed_at + SETTLED_AFTER,
                                "{case}: the window must stay for the whole wait after the game claimed it back"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_fullscreen_window_whose_pin_never_lets_go_is_an_error() {
        let desktop = FakeDesktop {
            pin_lets_go: false,
            ..FakeDesktop::window(true, true)
        };

        let error = move_window(&desktop, RELATIVE_MOVE).unwrap_err();

        assert!(
            error.contains("did not stay on monitor 1: it was last on monitor 0"),
            "{error}"
        );
        assert_eq!(desktop.placements.get(), SETTLE_CHECKS);
        assert_eq!(desktop.relative_moves.get(), 1);
    }

    #[test]
    fn a_game_that_claims_its_monitor_back_every_time_ends_in_an_error() {
        let desktop = FakeDesktop::window(true, false)
            .reclaiming((1..=SETTLE_CHECKS).map(|placement| (placement, 2)));

        let error = move_window(&desktop, RELATIVE_MOVE).unwrap_err();

        assert!(
            error.contains("did not stay on monitor 1: it was last on monitor 2"),
            "{error}"
        );
        assert_eq!(desktop.placements.get(), SETTLE_CHECKS);
        assert_eq!(desktop.relative_moves.get(), 1);
    }

    #[test]
    fn a_window_that_stayed_without_being_fullscreen_is_an_error() {
        let desktop = FakeDesktop::window(false, true);

        let error = move_window(&desktop, RELATIVE_MOVE).unwrap_err();

        assert!(
            error.contains("stayed on monitor 0 instead of moving to monitor 1"),
            "{error}"
        );
        assert_eq!(desktop.releases.get(), 0);
        assert_eq!(desktop.placements.get(), 0);
    }

    #[test]
    fn a_single_monitor_leaves_even_a_pinned_fullscreen_window_alone() {
        let desktop = FakeDesktop {
            monitors: 1,
            ..FakeDesktop::window(true, true)
        };

        let report = move_window(&desktop, RELATIVE_MOVE).unwrap();

        assert_eq!((report.from, report.to), (0, 0));
        assert_eq!(desktop.releases.get(), 0);
        assert_eq!(desktop.placements.get(), 0);
    }

    #[test]
    fn a_reply_without_the_report_is_an_error() {
        let desktop = FakeDesktop {
            garbled: true,
            ..FakeDesktop::window(false, false)
        };

        let error = move_window(&desktop, RELATIVE_MOVE).unwrap_err();

        assert!(error.contains("undefined"), "{error}");
        assert_eq!(desktop.releases.get(), 0);
    }
}
