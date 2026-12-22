use anyhow::{bail, ensure, Result};
use x11rb::connection::Connection;
use x11rb::protocol::randr::{ConnectionExt as _, MonitorInfo, NotifyMask};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ConfigureWindowAux, ConnectionExt as _, CreateGCAux, EventMask, Gcontext, StackMode, Window,
    WindowClass,
};
use x11rb::protocol::Event;

use super::{hierarchy::Plan, Display};

const COLORS: [u32; 6] = [0x205ed2, 0xc53559, 0x087763, 0x7738c6, 0xa14b10, 0x26526e];
const WIDTH: u16 = 40;
const HEIGHT: u16 = 20;

fn offset(position: i32, start: i16, extent: u16, size: u16, gap: i32) -> i32 {
    let start = i32::from(start);
    let edge = start + i32::from(extent.saturating_sub(size));
    if position + gap <= edge {
        position + gap
    } else {
        (position - gap - i32::from(size)).clamp(start, edge)
    }
}

fn place(monitors: &[MonitorInfo], x: i32, y: i32) -> Option<(i32, i32)> {
    let inside = |position: i32, start: i16, extent: u16| {
        (i32::from(start)..i32::from(start) + i32::from(extent)).contains(&position)
    };
    let monitor = monitors
        .iter()
        .find(|m| inside(x, m.x, m.width) && inside(y, m.y, m.height))
        .or(monitors.first())?;
    Some((
        offset(x, monitor.x, monitor.width, WIDTH, 14),
        offset(y, monitor.y, monitor.height, HEIGHT, 18),
    ))
}

impl Display {
    fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(self
            .conn
            .randr_get_monitors(self.root, true)?
            .reply()?
            .monitors)
    }
}

struct Label {
    pointer: u16,
    moved: bool,
    window: Window,
    gc: Gcontext,
    text: String,
}

impl Label {
    fn create(
        display: &Display,
        monitors: &[MonitorInfo],
        pointer: u16,
        index: usize,
    ) -> Result<Self> {
        let conn = &display.conn;
        let window = conn.generate_id()?;
        let color = COLORS[index % COLORS.len()];
        let attributes = qol_platform::native::overlay::configure_overlay_window(color)
            .event_mask(EventMask::EXPOSURE);
        conn.create_window(
            0,
            window,
            display.root,
            0,
            0,
            WIDTH,
            HEIGHT,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &attributes,
        )?
        .check()?;
        qol_platform::native::overlay::pass_clicks_through(conn, window)?.check()?;
        let gc = conn.generate_id()?;
        conn.create_gc(
            gc,
            window,
            &CreateGCAux::new().foreground(0xffffff).background(color),
        )?
        .check()?;
        let label = Self {
            pointer,
            moved: false,
            window,
            gc,
            text: format!("P{}", index + 1),
        };
        label.position(display, monitors)?;
        conn.map_window(window)?.check()?;
        Ok(label)
    }

    fn position(&self, display: &Display, monitors: &[MonitorInfo]) -> Result<()> {
        let conn = &display.conn;
        let pos = conn
            .xinput_xi_query_pointer(display.root, self.pointer)?
            .reply()?;
        let Some((x, y)) = place(monitors, pos.root_x >> 16, pos.root_y >> 16) else {
            return Ok(());
        };
        let geometry = ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .stack_mode(StackMode::ABOVE);
        conn.configure_window(self.window, &geometry)?;
        Ok(())
    }
}

pub(super) fn track(
    display: &Display,
    plan: &Plan,
    pointers: &[u16],
    window: Window,
) -> Result<()> {
    let conn = &display.conn;
    conn.randr_select_input(display.root, NotifyMask::SCREEN_CHANGE)?
        .check()?;
    let mut monitors = display.monitors()?;
    let mut labels = pointers
        .iter()
        .enumerate()
        .map(|(i, &id)| Label::create(display, &monitors, id, i))
        .collect::<Result<Vec<_>>>()?;
    loop {
        let mut event = conn.wait_for_event()?;
        for index in 0..128 {
            match event {
                Event::ClientMessage(event) if event.window == window => return Ok(()),
                Event::SelectionClear(event) if event.owner == window => {
                    bail!("lost multi-cursor ownership")
                }
                Event::XinputHierarchy(_) => {
                    ensure!(
                        plan.intact(&display.devices()?),
                        "a pointer lost its mouse or a device was reassigned"
                    );
                }
                Event::XinputRawMotion(event) => {
                    if let Some(label) = labels
                        .iter_mut()
                        .find(|label| label.pointer == event.deviceid)
                    {
                        label.moved = true;
                    }
                }
                Event::RandrScreenChangeNotify(_) => {
                    monitors = display.monitors()?;
                    for label in &mut labels {
                        label.moved = true;
                    }
                }
                Event::Expose(event) => {
                    if let Some(label) = labels.iter().find(|label| label.window == event.window) {
                        conn.image_text8(label.window, label.gc, 6, 15, label.text.as_bytes())?;
                    }
                }
                Event::Error(error) => bail!("X11 cursor error: {error:?}"),
                _ => (),
            }
            if index == 127 {
                break;
            }
            let Some(next) = conn.poll_for_event()? else {
                break;
            };
            event = next;
        }
        for label in &mut labels {
            if label.moved {
                label.position(display, &monitors)?;
                label.moved = false;
            }
        }
        conn.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::{place, MonitorInfo};

    fn monitor(x: i16, y: i16, width: u16, height: u16) -> MonitorInfo {
        MonitorInfo {
            x,
            y,
            width,
            height,
            ..Default::default()
        }
    }

    #[test]
    fn labels_stay_on_the_monitor_that_holds_the_pointer() {
        let monitors = [monitor(0, 0, 2560, 1440), monitor(2560, 0, 1920, 1080)];
        for (pointer, label) in [
            ((100, 100), (114, 118)),
            ((2559, 1439), (2505, 1401)),
            ((2560, 1079), (2574, 1041)),
            ((4479, 0), (4425, 18)),
        ] {
            assert_eq!(place(&monitors, pointer.0, pointer.1), Some(label));
        }
        assert_eq!(place(&[], 100, 100), None);
    }
}
