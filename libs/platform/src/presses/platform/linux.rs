use std::collections::BTreeSet;
use std::time::Duration;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ConnectError;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::super::feed::{Feed, PressedButton, Unobservable};
use super::super::Press;
use crate::LinuxDisplayBackend;

const ALL_MASTER_DEVICES: u16 = 1;
const ESCAPE_KEYSYM: u32 = 0xff1b;
const SCROLL_BUTTONS: std::ops::RangeInclusive<u32> = 4..=7;
const RAW_EVENTS_AT_ALL_TIMES: (u16, u16) = (2, 1);

struct Keyboard {
    modifiers: BTreeSet<u32>,
    escape: BTreeSet<u32>,
}

pub(in super::super) fn start(feed: &'static Feed) {
    if crate::linux_display_backend() == LinuxDisplayBackend::Wayland {
        feed.refused(Unobservable::WaylandSession);
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("qol-presses".into())
        .spawn(move || listen(feed));
    if spawned.is_err() {
        feed.refused(Unobservable::Failed);
    }
}

fn listen(feed: &'static Feed) {
    let (conn, keyboard) = match connect() {
        Ok(connected) => connected,
        Err(refusal) => {
            feed.refused(refusal);
            return;
        }
    };
    feed.live(true);
    loop {
        match conn.wait_for_event() {
            Ok(Event::XinputRawButtonPress(event)) if !SCROLL_BUTTONS.contains(&event.detail) => {
                let button = PressedButton {
                    pointer: event.deviceid,
                    number: event.detail,
                };
                feed.record(Press::Pointer, Duration::ZERO, false, Some(button));
            }
            Ok(Event::XinputRawKeyPress(event)) => {
                let repeat = event.flags.contains(xinput::KeyEventFlags::KEY_REPEAT);
                if !repeat && !keyboard.modifiers.contains(&event.detail) {
                    let escape = keyboard.escape.contains(&event.detail);
                    feed.note(Press::Key, Duration::ZERO, escape);
                }
            }
            Ok(_) => {}
            Err(_) => {
                feed.refused(Unobservable::Failed);
                return;
            }
        }
    }
}

fn connect() -> Result<(RustConnection, Keyboard), Unobservable> {
    let (conn, screen) = RustConnection::connect(None).map_err(|error| match error {
        ConnectError::DisplayParsingError(_) => Unobservable::NoDisplay,
        _ => Unobservable::Failed,
    })?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .ok_or(Unobservable::Failed)?
        .root;
    if conn
        .extension_information(xinput::X11_EXTENSION_NAME)
        .ok()
        .flatten()
        .is_none()
    {
        return Err(Unobservable::Unsupported);
    }
    let (major, minor) = RAW_EVENTS_AT_ALL_TIMES;
    let version = conn
        .xinput_xi_query_version(major, minor)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .ok_or(Unobservable::Failed)?;
    if (version.major_version, version.minor_version) < RAW_EVENTS_AT_ALL_TIMES {
        return Err(Unobservable::Unsupported);
    }
    let keyboard = keyboard(&conn).ok_or(Unobservable::Failed)?;
    conn.xinput_xi_select_events(
        root,
        &[xinput::EventMask {
            deviceid: ALL_MASTER_DEVICES,
            mask: vec![xinput::XIEventMask::RAW_BUTTON_PRESS | xinput::XIEventMask::RAW_KEY_PRESS],
        }],
    )
    .ok()
    .and_then(|cookie| cookie.check().ok())
    .ok_or(Unobservable::Failed)?;
    conn.flush().map_err(|_| Unobservable::Failed)?;
    Ok((conn, keyboard))
}

fn keyboard(conn: &RustConnection) -> Option<Keyboard> {
    let modifiers = conn.get_modifier_mapping().ok()?.reply().ok()?.keycodes;
    let setup = conn.setup();
    let (first, last) = (setup.min_keycode, setup.max_keycode);
    let mapping = conn
        .get_keyboard_mapping(first, last.saturating_sub(first).saturating_add(1))
        .ok()?
        .reply()
        .ok()?;
    Some(Keyboard {
        modifiers: modifiers
            .into_iter()
            .filter(|code| *code != 0)
            .map(u32::from)
            .collect(),
        escape: keycodes_for(
            ESCAPE_KEYSYM,
            first,
            mapping.keysyms_per_keycode,
            &mapping.keysyms,
        ),
    })
}

fn keycodes_for(keysym: u32, first: u8, per_keycode: u8, keysyms: &[u32]) -> BTreeSet<u32> {
    let per_keycode = usize::from(per_keycode.max(1));
    keysyms
        .chunks(per_keycode)
        .zip(u32::from(first)..)
        .filter(|(syms, _)| syms.contains(&keysym))
        .map(|(_, code)| code)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keysym_is_found_on_every_keycode_that_carries_it() {
        let keysyms = [0x61, 0x41, ESCAPE_KEYSYM, 0, 0x62, ESCAPE_KEYSYM];
        let cases = [
            ("two keys type it", ESCAPE_KEYSYM, 8, 2, vec![9, 10]),
            ("one keysym per keycode", 0x41, 8, 1, vec![9]),
            ("nothing types it", 0x63, 8, 2, vec![]),
            ("a zero width is read as one", 0x61, 8, 0, vec![8]),
        ];
        for (case, keysym, first, per_keycode, expected) in cases {
            assert_eq!(
                keycodes_for(keysym, first, per_keycode, &keysyms),
                expected.into_iter().collect::<BTreeSet<u32>>(),
                "case: {case}"
            );
        }
    }

    #[test]
    fn a_wheel_step_is_never_a_press() {
        let cases = [(1, false), (3, false), (4, true), (7, true), (8, false)];
        for (button, scroll) in cases {
            assert_eq!(SCROLL_BUTTONS.contains(&button), scroll, "button {button}");
        }
    }
}
