mod platform;

use std::time::{Duration, Instant};

use platform::{PressClock, PressClockApi};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Press {
    Pointer,
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PressClockUnreadable;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Presses {
    pub pointer: Option<Duration>,
    pub key: Option<Duration>,
}

impl Presses {
    pub fn any(&self) -> bool {
        self.pointer.is_some() || self.key.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct InputMark {
    at: Instant,
}

impl InputMark {
    pub fn now() -> Self {
        Self { at: Instant::now() }
    }

    pub fn elapsed(&self) -> Duration {
        self.at.elapsed()
    }

    pub fn presses(&self) -> Result<Presses, PressClockUnreadable> {
        let elapsed = self.elapsed();
        Ok(Presses {
            pointer: pressed_at(elapsed, PressClock.since_last(Press::Pointer)?),
            key: pressed_at(elapsed, PressClock.since_last(Press::Key)?),
        })
    }
}

fn pressed_at(marked_for: Duration, since_last_press: Duration) -> Option<Duration> {
    (since_last_press < marked_for).then(|| marked_for - since_last_press)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn a_press_counts_only_when_it_came_after_the_mark() {
        let cases = [
            ("pressed 40 ms after the mark", 100, 60, Some(40)),
            ("pressed right at the mark", 100, 100, None),
            ("pressed before the mark", 100, 250, None),
            ("pressed just now", 100, 0, Some(100)),
            ("no time since the mark", 0, 0, None),
        ];
        for (case, marked_for, since_last_press, expected) in cases {
            assert_eq!(
                pressed_at(ms(marked_for), ms(since_last_press)),
                expected.map(ms),
                "case: {case}"
            );
        }
    }

    #[test]
    fn presses_report_any_press_of_either_kind() {
        let cases = [
            (None, None, false),
            (Some(ms(3)), None, true),
            (None, Some(ms(3)), true),
            (Some(ms(3)), Some(ms(9)), true),
        ];
        for (pointer, key, expected) in cases {
            assert_eq!(Presses { pointer, key }.any(), expected);
        }
    }

    #[test]
    fn a_mark_reads_the_clock_or_says_it_cannot() {
        let mark = InputMark::now();
        match mark.presses() {
            Ok(presses) => {
                let bound = mark.elapsed();
                assert!(presses.pointer.is_none_or(|at| at <= bound));
                assert!(presses.key.is_none_or(|at| at <= bound));
            }
            Err(unreadable) => assert_eq!(unreadable, PressClockUnreadable),
        }
    }
}
