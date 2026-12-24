mod platform;

use std::sync::mpsc::Receiver;
use std::time::Instant;

use qol_platform::{Press, PressEvent, PressSubscription};

pub(crate) struct Monitor {
    _presses: PressSubscription,
    since: Instant,
    hit: platform::HitTest,
}

impl Monitor {
    pub(crate) fn dismisses(&self, event: PressEvent) -> bool {
        counts(event, self.since) && self.hit.pointer_outside(event.button)
    }
}

pub(crate) fn start(window_title: &str) -> Option<(Monitor, Receiver<PressEvent>)> {
    let hit = platform::hit_test(window_title)?;
    let since = Instant::now();
    let (presses, events) = qol_platform::watch_presses().ok()?;
    Some((
        Monitor {
            _presses: presses,
            since,
            hit,
        },
        events,
    ))
}

fn counts(event: PressEvent, since: Instant) -> bool {
    event.press == Press::Pointer && event.at >= since
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ArmState {
    #[default]
    Idle,
    Armed,
    Unsupported,
}

impl ArmState {
    pub(crate) fn should_start(self, is_showing: bool) -> bool {
        matches!(self, ArmState::Idle) && is_showing
    }

    pub(crate) fn started(self, ok: bool) -> ArmState {
        if ok {
            ArmState::Armed
        } else {
            ArmState::Unsupported
        }
    }

    pub(crate) fn stopped(self) -> ArmState {
        match self {
            ArmState::Armed => ArmState::Idle,
            ArmState::Idle => ArmState::Idle,
            ArmState::Unsupported => ArmState::Unsupported,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{counts, ArmState, Press, PressEvent};
    use std::time::{Duration, Instant};

    #[test]
    fn only_a_pointer_press_after_arming_can_dismiss() {
        let since = Instant::now();
        let before = since.checked_sub(Duration::from_millis(5)).unwrap_or(since);
        let after = since + Duration::from_millis(5);
        let cases = [
            ("click after arming", Press::Pointer, after, true),
            ("click at arming", Press::Pointer, since, true),
            (
                "click queued before arming",
                Press::Pointer,
                before,
                before == since,
            ),
            ("key after arming", Press::Key, after, false),
        ];
        for (case, press, at, expected) in cases {
            let event = PressEvent {
                press,
                at,
                escape: false,
                button: None,
            };
            assert_eq!(counts(event, since), expected, "case: {case}");
        }
    }

    #[test]
    fn arm_starts_only_when_idle_and_showing() {
        let cases = [
            (ArmState::Idle, true, true),
            (ArmState::Idle, false, false),
            (ArmState::Armed, true, false),
            (ArmState::Unsupported, true, false),
        ];
        for (state, showing, expected) in cases {
            assert_eq!(
                state.should_start(showing),
                expected,
                "state={state:?} showing={showing}"
            );
        }
    }

    #[test]
    fn failed_start_is_recorded_and_never_retried() {
        let after_failure = ArmState::Idle.started(false);
        assert_eq!(after_failure, ArmState::Unsupported);
        assert!(!after_failure.should_start(true));
        assert_eq!(after_failure.stopped(), ArmState::Unsupported);
        assert!(!after_failure.stopped().should_start(true));
    }

    #[test]
    fn stopping_an_armed_monitor_allows_re_arming() {
        let armed = ArmState::Idle.started(true);
        assert_eq!(armed, ArmState::Armed);
        assert_eq!(armed.stopped(), ArmState::Idle);
        assert!(armed.stopped().should_start(true));
    }
}
