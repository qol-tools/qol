use anyhow::{bail, ensure, Result};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{
    ClipOrdering, ConfigureWindowAux, ConnectionExt as _, CreateGCAux, EventMask, Gcontext,
    StackMode, Window, WindowClass,
};
use x11rb::protocol::Event;

use super::{hierarchy::Plan, Display};

const COLORS: [u32; 6] = [0x205ed2, 0xc53559, 0x087763, 0x7738c6, 0xa14b10, 0x26526e];
const WIDTH: u16 = 40;
const HEIGHT: u16 = 20;

fn offset(position: i32, extent: u16, size: u16, gap: i32) -> i32 {
    let edge = i32::from(extent.saturating_sub(size));
    if position + gap <= edge {
        position + gap
    } else {
        (position - gap - i32::from(size)).clamp(0, edge)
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
    fn create(display: &Display, pointer: u16, index: usize) -> Result<Self> {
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
        conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        )?
        .check()?;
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
        label.position(display)?;
        conn.map_window(window)?.check()?;
        Ok(label)
    }

    fn position(&self, display: &Display) -> Result<()> {
        let conn = &display.conn;
        let pos = conn
            .xinput_xi_query_pointer(display.root, self.pointer)?
            .reply()?;
        let screen = display.screen();
        let geometry = ConfigureWindowAux::new()
            .x(offset(pos.root_x >> 16, screen.width_in_pixels, WIDTH, 14))
            .y(offset(
                pos.root_y >> 16,
                screen.height_in_pixels,
                HEIGHT,
                18,
            ))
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
    let mut labels = pointers
        .iter()
        .enumerate()
        .map(|(i, &id)| Label::create(display, id, i))
        .collect::<Result<Vec<_>>>()?;
    let conn = &display.conn;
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
                label.position(display)?;
                label.moved = false;
            }
        }
        conn.flush()?;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn labels_flip_at_the_far_edge_of_the_shared_desktop() {
        assert_eq!(super::offset(1919, 5760, 40, 14), 1933);
        assert_eq!(super::offset(5759, 5760, 40, 14), 5705);
    }
}
