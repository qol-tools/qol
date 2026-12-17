use std::time::Duration;

use super::{Press, PressClockApi, PressClockUnreadable};

const HID_SYSTEM_STATE: i32 = 1;
const LEFT_MOUSE_DOWN: u32 = 1;
const RIGHT_MOUSE_DOWN: u32 = 3;
const KEY_DOWN: u32 = 10;
const OTHER_MOUSE_DOWN: u32 = 25;
const POINTER_PRESSES: [u32; 3] = [LEFT_MOUSE_DOWN, RIGHT_MOUSE_DOWN, OTHER_MOUSE_DOWN];
const KEY_PRESSES: [u32; 1] = [KEY_DOWN];

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

pub(crate) struct PressClock;

impl PressClockApi for PressClock {
    fn since_last(&self, press: Press) -> Result<Duration, PressClockUnreadable> {
        let events: &[u32] = match press {
            Press::Pointer => &POINTER_PRESSES,
            Press::Key => &KEY_PRESSES,
        };
        events
            .iter()
            .map(|event| {
                whole_seconds(unsafe {
                    CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, *event)
                })
            })
            .min()
            .ok_or(PressClockUnreadable)
    }
}

fn whole_seconds(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_the_clock_cannot_express_counts_as_never_pressed() {
        let cases = [
            ("a plain reading", 0.25, Duration::from_millis(250)),
            ("not a number", f64::NAN, Duration::MAX),
            ("negative", -1.0, Duration::MAX),
            ("infinite", f64::INFINITY, Duration::MAX),
        ];
        for (case, seconds, expected) in cases {
            assert_eq!(whole_seconds(seconds), expected, "case: {case}");
        }
    }

    #[test]
    fn both_kinds_of_press_are_readable() {
        assert!(PressClock.since_last(Press::Pointer).is_ok());
        assert!(PressClock.since_last(Press::Key).is_ok());
    }
}
