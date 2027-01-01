use std::time::{Duration, Instant};

use x11rb::protocol::xproto::Window;

pub(super) const REREAD: Duration = Duration::from_millis(60);
const SETTLE: Duration = Duration::from_millis(300);
const ANSWER: Duration = Duration::from_millis(100);
const LATE_ANSWER: Duration = Duration::from_millis(900);

#[derive(Clone)]
pub(super) struct Motion {
    since: Instant,
    pub last: Instant,
    pub held: bool,
    over: Option<Window>,
    left: Vec<(Option<Window>, Instant)>,
}

impl Motion {
    pub fn starting(now: Instant) -> Self {
        Self {
            since: now,
            last: now,
            held: false,
            over: None,
            left: Vec::new(),
        }
    }

    pub fn over(&mut self, outermost: Option<Window>, now: Instant) {
        if self.over != outermost {
            self.left.retain(|&(_, at)| awaited(at, now));
            self.left.push((self.over, now));
            self.over = outermost;
        }
    }

    fn awaits(&self, outermost: Option<Window>, now: Instant) -> bool {
        (self.held && self.over == outermost)
            || self.last_in(outermost).is_some_and(|at| awaited(at, now))
    }

    fn last_in(&self, outermost: Option<Window>) -> Option<Instant> {
        self.left
            .iter()
            .copied()
            .chain([(self.over, self.last)])
            .filter(|&(window, _)| window == outermost)
            .map(|(_, at)| at)
            .max()
    }

    pub fn note(&mut self, now: Instant) -> bool {
        let started = !self.recent(now);
        if started {
            self.since = now;
        }
        self.last = now;
        started
    }

    fn due(&self, read_at: Instant) -> Option<Instant> {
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
    pub fn due(&self, seats: &[Seat], read_at: Instant) -> Option<Instant> {
        let due = read_at + REREAD;
        self.motion.due(read_at).or_else(|| {
            seats
                .iter()
                .filter(|seat| seat.pointer != self.pointer)
                .filter_map(|seat| seat.motion.last_in(self.motion.over))
                .any(|at| awaited(at, due))
                .then_some(due)
        })
    }

    pub fn caused_change(&self, seats: &[Seat], now: Instant) -> bool {
        self.motion.held
            || self.motion.just_moved(now)
            || !seats.iter().any(|seat| {
                seat.pointer != self.pointer && seat.motion.awaits(self.motion.over, now)
            })
    }
}

fn awaited(at: Instant, now: Instant) -> bool {
    now.duration_since(at) <= LATE_ANSWER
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
            ("the other moves here", 1, 1990, false),
            ("the other moves elsewhere", 2, 1990, true),
            ("the window answers late", 1, 1100, false),
            ("nobody moves", 1, 1099, true),
        ];
        for (case, window, moved, expected) in cases {
            let seats = [seat(2, 1, 0), seat(14, window, moved)];
            let caused = seats[0].caused_change(&seats, at(2000));
            assert_eq!(caused, expected, "case: {case}");
        }
        let mut leaving = [seat(2, 1, 0), seat(14, 1, 900)];
        leaving[1].motion.over(Some(2), at(950));
        leaving[1].motion.over(None, at(1000));
        leaving[1].motion.over(Some(3), at(1050));
        for (now, expected) in [(1100, false), (1850, false), (1851, true)] {
            leaving[1].motion.last = at(now);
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
    fn a_still_mouse_is_read_while_another_may_change_its_window() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let seat = |pointer: u16, outermost: Window, moved: u64| {
            let mut motion = Motion::starting(at(moved));
            motion.over(Some(outermost), at(moved));
            Seat { pointer, motion }
        };
        let gone = |from: Window| {
            let mut other = seat(14, from, 1900);
            other.motion.over(Some(9), at(2000));
            other.motion.last = at(5000);
            other
        };
        let cases = [
            ("another moved here", seat(14, 1, 2000), 2840, true),
            ("another settled here", seat(14, 1, 2000), 2841, false),
            ("another moves elsewhere", seat(14, 2, 2000), 2000, false),
            ("another just left", gone(1), 2840, true),
            ("another left a while ago", gone(1), 2841, false),
            ("another left elsewhere", gone(2), 2000, false),
        ];
        for (case, other, read, expected) in cases {
            let seats = [seat(2, 1, 0), other];
            let due = seats[0].due(&seats, at(read));
            assert_eq!(due, expected.then(|| at(read + 60)), "case: {case}");
        }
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
