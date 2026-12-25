use std::time::{Duration, Instant};

use x11rb::protocol::xproto::Window;

pub(super) const REREAD: Duration = Duration::from_millis(60);
const SETTLE: Duration = Duration::from_millis(300);
const ANSWER: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(super) struct Motion {
    since: Instant,
    pub last: Instant,
    pub held: bool,
    over: Option<Window>,
    left: Option<(Window, Instant)>,
}

impl Motion {
    pub fn starting(now: Instant) -> Self {
        Self {
            since: now,
            last: now,
            held: false,
            over: None,
            left: None,
        }
    }

    pub fn over(&mut self, outermost: Option<Window>, now: Instant) {
        if self.over != outermost {
            self.left = self.over.map(|window| (window, now));
            self.over = outermost;
        }
    }

    fn touched(&self, outermost: Option<Window>, now: Instant) -> bool {
        self.over == outermost
            || self.left.is_some_and(|(window, at)| {
                Some(window) == outermost && now.duration_since(at) <= ANSWER
            })
    }

    pub fn note(&mut self, now: Instant) -> bool {
        let started = !self.recent(now);
        if started {
            self.since = now;
        }
        self.last = now;
        started
    }

    pub fn due(&self, read_at: Instant) -> Option<Instant> {
        let due = read_at + REREAD;
        (due <= self.last + SETTLE).then_some(due)
    }

    pub fn answered(&self, now: Instant) -> bool {
        self.just_moved(now) && now.duration_since(self.since) >= REREAD
    }

    pub fn just_moved(&self, now: Instant) -> bool {
        now.duration_since(self.last) <= ANSWER
    }

    fn recent(&self, now: Instant) -> bool {
        now.duration_since(self.last) <= SETTLE
    }
}

pub(super) struct Seat {
    pub pointer: u16,
    pub motion: Motion,
}

impl Seat {
    pub fn caused_change(&self, seats: &[Seat], now: Instant) -> bool {
        self.motion.held
            || self.motion.just_moved(now)
            || !seats.iter().any(|seat| {
                seat.pointer != self.pointer
                    && seat.motion.touched(self.motion.over, now)
                    && (seat.motion.held || seat.motion.recent(now))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_belongs_to_the_mouse_that_moved_in_the_window() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let seat = |pointer: u16, outermost: Window, moved: u64| {
            let mut motion = Motion::starting(at(moved));
            motion.over(Some(outermost), at(moved));
            Seat { pointer, motion }
        };
        let cases = [
            ("the other moves here", 1, 990, false),
            ("the other moves elsewhere", 2, 990, true),
            ("nobody moves", 1, 500, true),
        ];
        for (case, window, moved, expected) in cases {
            let seats = [seat(2, 1, 0), seat(14, window, moved)];
            let caused = seats[0].caused_change(&seats, at(1000));
            assert_eq!(caused, expected, "case: {case}");
        }
        let mut leaving = [seat(2, 1, 0), seat(14, 1, 900)];
        leaving[1].motion.over(Some(2), at(950));
        for (now, expected) in [(1000, false), (1100, true)] {
            let caused = leaving[0].caused_change(&leaving, at(now));
            assert_eq!(caused, expected, "left at 950, asked at {now}");
        }
        let mut pressing = [seat(2, 1, 0), seat(14, 1, 500)];
        pressing[1].motion.held = true;
        assert!(!pressing[0].caused_change(&pressing, at(1000)));
        assert!(pressing[1].caused_change(&pressing, at(1000)));
        let both = [seat(2, 1, 950), seat(14, 1, 990)];
        assert!(both.iter().all(|seat| seat.caused_change(&both, at(1000))));
    }

    #[test]
    fn a_window_gets_time_to_answer_a_new_motion() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut motion = Motion::starting(start);
        assert!(motion.note(at(1000)));
        assert!(!motion.answered(at(1000)));
        assert!(!motion.note(at(1050)));
        assert!(motion.answered(at(1060)));
        assert!(!motion.answered(at(1200)));
        assert_eq!(motion.due(at(1060)), Some(at(1120)));
        assert_eq!(motion.due(at(1300)), None);
    }
}
