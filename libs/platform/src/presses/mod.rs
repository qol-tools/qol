mod feed;
mod platform;

use std::time::{Duration, Instant};

pub use feed::{watch_presses, PressEvent, PressSubscription, PressedButton, Unobservable};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Press {
    Pointer,
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PressClockUnreadable;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Presses {
    pub pointer: Option<Duration>,
    pub key: Result<Option<Duration>, PressClockUnreadable>,
}

impl Default for Presses {
    fn default() -> Self {
        Self {
            pointer: None,
            key: Ok(None),
        }
    }
}

impl Presses {
    pub fn any(&self) -> bool {
        self.pointer.is_some() || matches!(self.key, Ok(Some(_)))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct InputMark {
    at: Instant,
}

impl InputMark {
    pub fn now() -> Self {
        feed::started();
        Self { at: Instant::now() }
    }

    pub fn elapsed(&self) -> Duration {
        self.at.elapsed()
    }

    pub fn presses(&self) -> Result<Presses, PressClockUnreadable> {
        feed::started().presses_since(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn presses_report_any_press_of_either_kind() {
        let cases = [
            (None, Ok(None), false),
            (Some(ms(3)), Ok(None), true),
            (None, Ok(Some(ms(3))), true),
            (Some(ms(3)), Ok(Some(ms(9))), true),
            (None, Err(PressClockUnreadable), false),
            (Some(ms(3)), Err(PressClockUnreadable), true),
        ];
        for (pointer, key, expected) in cases {
            assert_eq!(Presses { pointer, key }.any(), expected);
        }
    }

    #[test]
    fn a_mark_reads_the_observer_or_says_it_cannot() {
        let mark = InputMark::now();
        match mark.presses() {
            Ok(presses) => {
                let bound = mark.elapsed();
                assert!(presses.pointer.is_none_or(|at| at <= bound));
                assert!(!matches!(presses.key, Ok(Some(at)) if at > bound));
            }
            Err(unreadable) => assert_eq!(unreadable, PressClockUnreadable),
        }
    }
}
