use std::fmt::Display;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};

const FULLSCREEN_MONITORS: &[u8] = b"_NET_WM_FULLSCREEN_MONITORS";
const NO_MONITOR: u32 = u32::MAX;
const FROM_USER_ACTION: u32 = 2;

pub(super) fn release(window: u32) -> Result<(), String> {
    let (conn, screen) =
        x11rb::connect(None).map_err(|error| failed("connect to the X server", error))?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or_else(|| failed("find the X screen", screen))?
        .root;
    let atom = conn
        .intern_atom(false, FULLSCREEN_MONITORS)
        .map_err(|error| failed("ask for the fullscreen monitors atom", error))?
        .reply()
        .map_err(|error| failed("read the fullscreen monitors atom", error))?
        .atom;
    let to_window_manager = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
    conn.send_event(
        false,
        root,
        to_window_manager,
        release_message(window, atom),
    )
    .map_err(|error| failed("send the fullscreen monitors release", error))?
    .check()
    .map_err(|error| failed("deliver the fullscreen monitors release", error))?;
    Ok(())
}

fn release_message(window: u32, atom: u32) -> ClientMessageEvent {
    ClientMessageEvent::new(
        32,
        window,
        atom,
        [
            NO_MONITOR,
            NO_MONITOR,
            NO_MONITOR,
            NO_MONITOR,
            FROM_USER_ACTION,
        ],
    )
}

fn failed(step: &str, error: impl Display) -> String {
    format!("Failed to {step}: {error}")
}

#[cfg(test)]
mod tests {
    use super::{release_message, FROM_USER_ACTION, NO_MONITOR};

    #[test]
    fn the_release_names_no_monitor_on_any_edge() {
        let message = release_message(0x0d40_0001, 481);

        assert_eq!(message.format, 32);
        assert_eq!(message.window, 0x0d40_0001);
        assert_eq!(message.type_, 481);
        assert_eq!(
            message.data.as_data32(),
            [
                NO_MONITOR,
                NO_MONITOR,
                NO_MONITOR,
                NO_MONITOR,
                FROM_USER_ACTION
            ]
        );
        assert_eq!(
            NO_MONITOR as i32, -1,
            "Muffin reads each edge as a signed monitor index and clears the pin when none matches"
        );
    }
}
