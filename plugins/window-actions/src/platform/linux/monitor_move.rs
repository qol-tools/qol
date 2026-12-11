use std::process::Command;
use std::thread;
use std::time::Duration;

use qol_windowing::MonitorBounds;

use super::fullscreen_pin;
use super::scripts;
use super::system::{run_cinnamon_eval, run_status};

const PIN_RELEASE_ATTEMPTS: u32 = 100;
const PIN_RELEASE_POLL: Duration = Duration::from_millis(10);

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
        thread::sleep(PIN_RELEASE_POLL);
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
    if report.landed == report.to {
        return Ok(report);
    }
    if !report.fullscreen {
        return Err(format!(
            "The window stayed on monitor {} instead of moving to monitor {}",
            report.landed, report.to
        ));
    }
    desktop.release_fullscreen_pin(report.xid)?;
    place_released_window(desktop, &report)?;
    Ok(report)
}

fn place_released_window(desktop: &impl Desktop, report: &MoveReport) -> Result<(), String> {
    let script = scripts::place_on_monitor_script(report.xid, report.to);
    for _ in 0..PIN_RELEASE_ATTEMPTS {
        let output = desktop.eval(&script)?;
        if field(&output, "landed=").and_then(|landed| landed.parse().ok()) == Some(report.to) {
            return Ok(());
        }
        desktop.pause();
    }
    Err(format!(
        "The fullscreen window stayed on monitor {} after its monitor pin was released",
        report.landed
    ))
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

    use super::{move_window, scripts, Desktop, MoveReport, PIN_RELEASE_ATTEMPTS};

    const RELATIVE_MOVE: &str = "move one monitor to the right";
    const XID: u32 = 222_298_113;

    struct FakeDesktop {
        monitor: Cell<i32>,
        fullscreen: bool,
        pinned: Cell<bool>,
        release_reaches_cinnamon_after: Cell<Option<u32>>,
        releases: Cell<u32>,
        relative_moves: Cell<u32>,
        placements: Cell<u32>,
        garbled: bool,
        scripts: RefCell<Vec<String>>,
    }

    impl FakeDesktop {
        fn window(fullscreen: bool, pinned: bool) -> Self {
            Self {
                monitor: Cell::new(0),
                fullscreen,
                pinned: Cell::new(pinned),
                release_reaches_cinnamon_after: Cell::new(None),
                releases: Cell::new(0),
                relative_moves: Cell::new(0),
                placements: Cell::new(0),
                garbled: false,
                scripts: RefCell::new(Vec::new()),
            }
        }

        fn release_lagging_by(self, placements: u32) -> Self {
            self.release_reaches_cinnamon_after.set(Some(placements));
            self
        }

        fn move_to(&self, monitor: i32) {
            if !self.pinned.get() {
                self.monitor.set(monitor);
            }
        }

        fn settle_release(&self) {
            let Some(lag) = self.release_reaches_cinnamon_after.get() else {
                return;
            };
            if self.releases.get() > 0 && self.placements.get() > lag {
                self.pinned.set(false);
            }
        }
    }

    impl Desktop for FakeDesktop {
        fn eval(&self, script: &str) -> Result<String, String> {
            self.scripts.borrow_mut().push(script.to_owned());
            if self.garbled {
                return Ok("\"undefined\"".into());
            }
            if script == RELATIVE_MOVE {
                self.relative_moves.set(self.relative_moves.get() + 1);
                let from = self.monitor.get();
                let to = from + 1;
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
                "a stayed window is placed by xid on the monitor the first move named"
            );
            self.placements.set(self.placements.get() + 1);
            self.settle_release();
            self.move_to(1);
            Ok(format!("\"landed={}\"", self.monitor.get()))
        }

        fn release_fullscreen_pin(&self, xid: u32) -> Result<(), String> {
            assert_eq!(xid, XID);
            self.releases.set(self.releases.get() + 1);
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
    fn a_window_that_moved_needs_nothing_more() {
        for fullscreen in [false, true] {
            let desktop = FakeDesktop::window(fullscreen, false);

            let report = move_window(&desktop, RELATIVE_MOVE).unwrap();

            assert_eq!((report.from, report.to, report.landed), (0, 1, 1));
            assert_eq!(desktop.releases.get(), 0, "fullscreen={fullscreen}");
            assert_eq!(desktop.scripts.borrow().len(), 1, "fullscreen={fullscreen}");
        }
    }

    #[test]
    fn a_pinned_fullscreen_window_is_released_and_lands_one_monitor_over() {
        for lag in 0..4 {
            let desktop = FakeDesktop::window(true, true).release_lagging_by(lag);

            move_window(&desktop, RELATIVE_MOVE).unwrap();

            assert_eq!(desktop.monitor.get(), 1, "lag={lag}");
            assert_eq!(desktop.releases.get(), 1, "lag={lag}");
            assert_eq!(
                desktop.relative_moves.get(),
                1,
                "lag={lag}: a second relative move would carry the window two monitors over"
            );
            assert_eq!(desktop.placements.get(), lag + 1, "lag={lag}");
        }
    }

    #[test]
    fn a_fullscreen_window_that_never_lands_is_an_error() {
        let desktop = FakeDesktop::window(true, true);

        let error = move_window(&desktop, RELATIVE_MOVE).unwrap_err();

        assert!(error.contains("stayed on monitor 0"), "{error}");
        assert_eq!(desktop.releases.get(), 1);
        assert_eq!(desktop.placements.get(), PIN_RELEASE_ATTEMPTS);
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
        assert_eq!(desktop.scripts.borrow().len(), 1);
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
