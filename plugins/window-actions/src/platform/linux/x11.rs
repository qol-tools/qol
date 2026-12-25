use std::fmt::Display;

use qol_windowing::platform::linux::active_window::ActiveWindow;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};
use x11rb::rust_connection::RustConnection;
use x11rb::NONE;

const CHANGE_STATE: &[u8] = b"WM_CHANGE_STATE";
const ICONIC_STATE: u32 = 3;

pub(super) struct Desktop {
    conn: RustConnection,
    root: u32,
}

impl Desktop {
    pub(super) fn connect() -> Result<Self, String> {
        let (conn, screen) =
            x11rb::connect(None).map_err(|error| failed("connect to the X server", error))?;
        let root = conn
            .setup()
            .roots
            .get(screen)
            .ok_or_else(|| failed("find the X screen", screen))?
            .root;
        Ok(Self { conn, root })
    }

    pub(super) fn atom(&self, name: &[u8]) -> Result<u32, String> {
        Ok(self
            .conn
            .intern_atom(false, name)
            .map_err(|error| failed("ask for a window atom", error))?
            .reply()
            .map_err(|error| failed("read a window atom", error))?
            .atom)
    }

    pub(super) fn ask_window_manager(&self, message: ClientMessageEvent) -> Result<(), String> {
        let to_window_manager = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        self.conn
            .send_event(false, self.root, to_window_manager, message)
            .map_err(|error| failed("send the window request", error))?
            .check()
            .map_err(|error| failed("deliver the window request", error))
    }

    pub(super) fn active_window(&self) -> Option<u32> {
        ActiveWindow::on(&self.conn)?.read(&self.conn, self.root)
    }

    pub(super) fn minimize(&self, window: u32) -> Result<(), String> {
        let atom = self.atom(CHANGE_STATE)?;
        self.ask_window_manager(minimize_message(window, atom))
    }

    pub(super) fn pointer(&self) -> Result<(i32, i32), String> {
        let reply = self
            .conn
            .query_pointer(self.root)
            .map_err(|error| failed("ask for the mouse position", error))?
            .reply()
            .map_err(|error| failed("read the mouse position", error))?;
        Ok((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    pub(super) fn move_pointer(&self, x: i32, y: i32) -> Result<(), String> {
        self.conn
            .warp_pointer(NONE, self.root, 0, 0, 0, 0, coordinate(x), coordinate(y))
            .map_err(|error| failed("move the mouse", error))?
            .check()
            .map_err(|error| failed("move the mouse", error))
    }

    pub(super) fn size(&self) -> Result<(i32, i32), String> {
        let reply = self
            .conn
            .get_geometry(self.root)
            .map_err(|error| failed("ask for the desktop size", error))?
            .reply()
            .map_err(|error| failed("read the desktop size", error))?;
        Ok((i32::from(reply.width), i32::from(reply.height)))
    }
}

fn minimize_message(window: u32, atom: u32) -> ClientMessageEvent {
    ClientMessageEvent::new(32, window, atom, [ICONIC_STATE, 0, 0, 0, 0])
}

fn coordinate(value: i32) -> i16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

fn failed(step: &str, error: impl Display) -> String {
    format!("Failed to {step}: {error}")
}

#[cfg(test)]
mod tests {
    use super::{coordinate, minimize_message};

    #[test]
    fn a_minimize_request_names_the_window_and_the_iconic_state() {
        let message = minimize_message(0x0d40_0001, 77);

        assert_eq!(message.format, 32);
        assert_eq!(message.window, 0x0d40_0001);
        assert_eq!(message.type_, 77);
        assert_eq!(message.data.as_data32(), [3, 0, 0, 0, 0]);
    }

    #[test]
    fn a_pointer_coordinate_stays_in_the_range_of_the_protocol() {
        for (value, expected) in [
            (0, 0),
            (3839, 3839),
            (-5, -5),
            (40_000, i16::MAX),
            (-40_000, i16::MIN),
        ] {
            assert_eq!(coordinate(value), expected);
        }
    }
}
