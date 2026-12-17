use std::ffi::c_void;
use std::time::Duration;

use core_foundation::base::TCFType;
use core_foundation::mach_port::{CFMachPort, CFMachPortRef};
use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop};

use super::super::feed::{Feed, Unobservable};
use super::super::Press;
use crate::{permission_status, Permission};

type EventRef = *mut c_void;
type TapProxy = *mut c_void;
type TapCallback = extern "C" fn(TapProxy, u32, EventRef, *mut c_void) -> EventRef;

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const LISTEN_ONLY: u32 = 1;
const LEFT_MOUSE_DOWN: u32 = 1;
const RIGHT_MOUSE_DOWN: u32 = 3;
const KEY_DOWN: u32 = 10;
const OTHER_MOUSE_DOWN: u32 = 25;
const DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const KEYBOARD_AUTOREPEAT: u32 = 8;
const KEYBOARD_KEYCODE: u32 = 9;
const ESCAPE_KEYCODE: i64 = 53;
const POINTER_PRESSES: [u32; 3] = [LEFT_MOUSE_DOWN, RIGHT_MOUSE_DOWN, OTHER_MOUSE_DOWN];

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: TapCallback,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetTimestamp(event: EventRef) -> u64;
    fn CGEventGetIntegerValueField(event: EventRef, field: u32) -> i64;
    fn CGPreflightListenEventAccess() -> bool;
}

struct Tap {
    feed: &'static Feed,
    keys: bool,
    port: CFMachPortRef,
}

pub(in super::super) fn start(feed: &'static Feed) {
    let spawned = std::thread::Builder::new()
        .name("qol-presses".into())
        .spawn(move || listen(feed));
    if spawned.is_err() {
        feed.refused(Unobservable::Failed);
    }
}

fn listen(feed: &'static Feed) {
    let keys = keys_permitted();
    let tap = Box::into_raw(Box::new(Tap {
        feed,
        keys,
        port: std::ptr::null_mut(),
    }));
    let port = unsafe {
        CGEventTapCreate(
            SESSION_TAP,
            HEAD_INSERT,
            LISTEN_ONLY,
            interest(keys),
            on_event,
            tap.cast(),
        )
    };
    if port.is_null() {
        drop(unsafe { Box::from_raw(tap) });
        feed.refused(Unobservable::Failed);
        return;
    }
    unsafe { (*tap).port = port };
    let port = unsafe { CFMachPort::wrap_under_create_rule(port) };
    let Ok(source) = port.create_runloop_source(0) else {
        feed.refused(Unobservable::Failed);
        return;
    };
    CFRunLoop::get_current().add_source(&source, unsafe { kCFRunLoopCommonModes });
    feed.live(keys);
    CFRunLoop::run_current();
    feed.refused(Unobservable::Failed);
}

fn keys_permitted() -> bool {
    let listen = unsafe { CGPreflightListenEventAccess() };
    listen || permission_status(Permission::InputCapture).is_allowed()
}

fn interest(keys: bool) -> u64 {
    let pointer = POINTER_PRESSES
        .iter()
        .fold(0, |mask, kind| mask | (1u64 << kind));
    if keys {
        pointer | (1u64 << KEY_DOWN)
    } else {
        pointer
    }
}

extern "C" fn on_event(
    _proxy: TapProxy,
    kind: u32,
    event: EventRef,
    user_info: *mut c_void,
) -> EventRef {
    let tap = unsafe { &*user_info.cast::<Tap>() };
    match kind {
        DISABLED_BY_TIMEOUT | DISABLED_BY_USER_INPUT => {
            unsafe { CGEventTapEnable(tap.port, true) };
            tap.feed.live(tap.keys);
        }
        KEY_DOWN if field(event, KEYBOARD_AUTOREPEAT) == 0 => {
            let escape = field(event, KEYBOARD_KEYCODE) == ESCAPE_KEYCODE;
            tap.feed.note(Press::Key, age(event), escape);
        }
        kind if POINTER_PRESSES.contains(&kind) => {
            tap.feed.note(Press::Pointer, age(event), false);
        }
        _ => {}
    }
    event
}

fn field(event: EventRef, field: u32) -> i64 {
    unsafe { CGEventGetIntegerValueField(event, field) }
}

fn age(event: EventRef) -> Duration {
    age_from(uptime_nanos(), unsafe { CGEventGetTimestamp(event) })
}

fn age_from(now_nanos: Option<u64>, stamp_nanos: u64) -> Duration {
    match now_nanos {
        Some(now) if stamp_nanos != 0 => Duration::from_nanos(now.saturating_sub(stamp_nanos)),
        _ => Duration::ZERO,
    }
}

fn uptime_nanos() -> Option<u64> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut now) } != 0 {
        return None;
    }
    let seconds = u64::try_from(now.tv_sec).ok()?;
    let nanos = u64::try_from(now.tv_nsec).ok()?;
    seconds.checked_mul(1_000_000_000)?.checked_add(nanos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tap_listens_for_every_button_and_for_keys_only_when_allowed() {
        let pointer = (1 << 1) | (1 << 3) | (1 << 25);
        assert_eq!(interest(false), pointer);
        assert_eq!(interest(true), pointer | (1 << 10));
    }

    #[test]
    fn an_event_age_is_read_on_the_clock_its_stamp_was_taken_on() {
        let cases = [
            ("40 ms old", Some(1_040_000_000), 1_000_000_000, 40),
            (
                "stamped after the reading",
                Some(1_000_000_000),
                1_000_000_500,
                0,
            ),
            ("no stamp", Some(1_000_000_000), 0, 0),
            ("no clock", None, 1_000_000_000, 0),
        ];
        for (case, now, stamp, millis) in cases {
            assert_eq!(
                age_from(now, stamp),
                Duration::from_millis(millis),
                "case: {case}"
            );
        }
    }

    #[test]
    fn the_uptime_clock_moves_forward() {
        let first = uptime_nanos().unwrap();
        let second = uptime_nanos().unwrap();
        assert!(second >= first);
    }
}
