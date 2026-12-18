use std::sync::OnceLock;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass,
};
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const TIME_PROBE_PROPERTY: &[u8] = b"_QOL_SERVER_TIME";

static BASELINE: OnceLock<(u32, Instant)> = OnceLock::new();

pub fn ensure_baseline(conn: &impl Connection, root: u32) -> Option<()> {
    if BASELINE.get().is_some() {
        return Some(());
    }
    let baseline = read_server_time(conn, root)?;
    let _ = BASELINE.set(baseline);
    Some(())
}

pub fn now() -> Option<u32> {
    let (server_ms, at) = *BASELINE.get()?;
    Some(advanced(server_ms, at.elapsed()))
}

fn advanced(server_ms: u32, elapsed: Duration) -> u32 {
    server_ms.wrapping_add(elapsed.as_millis() as u32)
}

fn read_server_time(conn: &impl Connection, root: u32) -> Option<(u32, Instant)> {
    let window = conn.generate_id().ok()?;
    conn.create_window(
        0,
        window,
        root,
        -100,
        -100,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .ok()?;
    let property = conn
        .intern_atom(false, TIME_PROBE_PROPERTY)
        .ok()?
        .reply()
        .ok()?
        .atom;
    let empty: &[u8] = &[];
    conn.change_property8(PropMode::APPEND, window, property, AtomEnum::STRING, empty)
        .ok()?;
    conn.flush().ok()?;

    let time = loop {
        let Event::PropertyNotify(notify) = conn.wait_for_event().ok()? else {
            continue;
        };
        if notify.window == window {
            break notify.time;
        }
    };
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
    Some((time, Instant::now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_time_advances_with_the_local_clock_and_wraps() {
        let cases = [
            ("no time passed", 1_000, 0, 1_000),
            ("a second passed", 1_000, 1_000, 2_000),
            ("wraps past the 32 bit end", u32::MAX - 5, 10, 4),
            (
                "a long uptime wraps more than once",
                7,
                u64::from(u32::MAX) + 1,
                7,
            ),
        ];
        for (case, server_ms, elapsed_ms, expected) in cases {
            assert_eq!(
                advanced(server_ms, Duration::from_millis(elapsed_ms)),
                expected,
                "case: {case}"
            );
        }
    }
}
