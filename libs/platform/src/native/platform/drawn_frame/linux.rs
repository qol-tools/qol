use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::sync::{ConnectionExt as _, Int64};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ColormapAlloc, ConnectionExt as _, PropMode, Window, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::native::overlay::{configure_overlay_window, pass_clicks_through, transparent_visual};
use crate::native::x11_events::next_event;

const FRAME_SHOWN: &[u8] = b"_NET_WM_FRAME_TIMINGS";
const FRAME_LIMIT: Duration = Duration::from_millis(600);
const UNREPORTED_FRAME: Duration = Duration::from_millis(48);
const MARKED_FRAME: u32 = 2;

pub(crate) fn atom(conn: &impl Connection, name: &[u8]) -> Result<Atom, ReplyOrIdError> {
    Ok(conn.intern_atom(false, name)?.reply()?.atom)
}

fn reports_frames(
    conn: &impl Connection,
    root: Window,
    shown: Atom,
) -> Result<bool, ReplyOrIdError> {
    let supported = atom(conn, b"_NET_SUPPORTED")?;
    let supported = conn
        .get_property(false, root, supported, AtomEnum::ATOM, 0, 4096)?
        .reply()?;
    Ok(supported
        .value32()
        .is_some_and(|mut atoms| atoms.any(|atom| atom == shown)))
}

fn marked_window(
    conn: &impl Connection,
    root: Window,
    visual: u32,
) -> Result<Window, ReplyOrIdError> {
    conn.sync_initialize(3, 1)?.reply()?;
    let frame = Int64 {
        hi: 0,
        lo: MARKED_FRAME,
    };
    let counters = [conn.generate_id()?, conn.generate_id()?];
    for counter in counters {
        conn.sync_create_counter(counter, frame)?.check()?;
    }
    let (window, colormap) = (conn.generate_id()?, conn.generate_id()?);
    conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?
        .check()?;
    let attributes = configure_overlay_window(0)
        .border_pixel(0)
        .colormap(colormap);
    conn.create_window(
        32,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &attributes,
    )?
    .check()?;
    pass_clicks_through(conn, window)?.check()?;
    let counter = atom(conn, b"_NET_WM_SYNC_REQUEST_COUNTER")?;
    conn.change_property32(
        PropMode::REPLACE,
        window,
        counter,
        AtomEnum::CARDINAL,
        &counters,
    )?
    .check()?;
    conn.map_window(window)?.check()?;
    Ok(window)
}

fn shows(event: &Event, window: Window, shown: Atom) -> bool {
    matches!(event, Event::ClientMessage(event)
        if event.window == window
            && event.type_ == shown
            && event.data.as_data32()[..2] == [MARKED_FRAME, 0])
}

pub fn wait_for_frame(conn: &RustConnection, root: Window) -> Result<(), ReplyOrIdError> {
    let shown = atom(conn, FRAME_SHOWN)?;
    let visual = transparent_visual(conn, root);
    let Some(visual) = visual.filter(|_| reports_frames(conn, root, shown).unwrap_or(false)) else {
        std::thread::sleep(UNREPORTED_FRAME);
        return Ok(());
    };
    let window = marked_window(conn, root, visual)?;
    let deadline = Instant::now() + FRAME_LIMIT;
    let reported = loop {
        match next_event(conn, deadline)? {
            Some(event) if shows(&event, window, shown) => break true,
            Some(_) => (),
            None => break false,
        }
    };
    if !reported {
        log::warn!("the desktop reported no new frame within {FRAME_LIMIT:?}");
    }
    conn.destroy_window(window)?.check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use x11rb::protocol::xproto::ClientMessageEvent;

    use super::*;

    #[test]
    fn only_the_marked_frame_of_the_marked_window_counts() {
        let cases: [(Window, Atom, [u32; 5], bool); 5] = [
            (7, 9, [2, 0, 0, 0, 0], true),
            (8, 9, [2, 0, 0, 0, 0], false),
            (7, 5, [2, 0, 0, 0, 0], false),
            (7, 9, [1, 0, 0, 0, 0], false),
            (7, 9, [2, 1, 0, 0, 0], false),
        ];
        for (window, kind, data, counts) in cases {
            let event = Event::ClientMessage(ClientMessageEvent::new(32, window, kind, data));
            assert_eq!(shows(&event, 7, 9), counts, "{window} {kind} {data:?}");
        }
    }
}
