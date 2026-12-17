use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

pub trait Clock {
    fn now(&self) -> Instant;

    fn sleep(&self, duration: Duration);
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[derive(Debug)]
pub struct SimClock {
    start: Instant,
    limit: Duration,
    elapsed: Cell<Duration>,
    sleeps: RefCell<Vec<Duration>>,
}

impl SimClock {
    pub fn new(limit: Duration) -> Self {
        Self {
            start: Instant::now(),
            limit,
            elapsed: Cell::new(Duration::ZERO),
            sleeps: RefCell::new(Vec::new()),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.elapsed.get()
    }

    pub fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.borrow().clone()
    }

    pub fn advance(&self, duration: Duration) {
        let elapsed = self.elapsed.get().saturating_add(duration);
        self.elapsed.set(elapsed);
        assert!(
            elapsed <= self.limit,
            "the simulation passed its limit of {:?} of simulated time; the code under test never finished",
            self.limit
        );
    }
}

impl Clock for SimClock {
    fn now(&self) -> Instant {
        self.start + self.elapsed.get()
    }

    fn sleep(&self, duration: Duration) {
        self.sleeps.borrow_mut().push(duration);
        self.advance(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn now_moves_by_exactly_the_time_slept_and_advanced() {
        let cases: [(&str, &[u64], &[u64]); 5] = [
            ("nothing happens", &[], &[]),
            ("one sleep", &[1_000], &[]),
            ("many sleeps", &[3_000, 3_000, 5_000, 1], &[]),
            ("only advances", &[], &[900_000]),
            ("sleeps and advances", &[1, 2, 4], &[60_000, 7]),
        ];
        for (case, sleeps, advances) in cases {
            let clock = SimClock::new(LIMIT);
            let started = clock.now();
            for millis in sleeps {
                clock.sleep(Duration::from_millis(*millis));
            }
            for millis in advances {
                clock.advance(Duration::from_millis(*millis));
            }
            let total = Duration::from_millis(sleeps.iter().chain(advances).sum());
            assert_eq!(clock.elapsed(), total, "case: {case}");
            assert_eq!(clock.now() - started, total, "case: {case}");
            assert_eq!(
                clock.sleeps(),
                sleeps
                    .iter()
                    .map(|millis| Duration::from_millis(*millis))
                    .collect::<Vec<_>>(),
                "an advance is not a sleep of the code under test, case: {case}"
            );
        }
    }

    #[test]
    fn time_stands_still_between_sleeps() {
        let clock = SimClock::new(LIMIT);
        let first = clock.now();
        let second = clock.now();
        assert_eq!(first, second);
    }

    #[test]
    fn a_simulation_may_run_up_to_its_limit() {
        let clock = SimClock::new(Duration::from_secs(30));
        clock.sleep(Duration::from_secs(30));
        assert_eq!(clock.elapsed(), Duration::from_secs(30));
    }

    #[test]
    #[should_panic(expected = "the code under test never finished")]
    fn a_simulation_past_its_limit_fails_instead_of_running_forever() {
        let clock = SimClock::new(Duration::from_secs(30));
        loop {
            clock.sleep(Duration::from_secs(1));
        }
    }

    #[test]
    fn the_system_clock_follows_real_time() {
        let clock = SystemClock;
        let started = clock.now();
        clock.sleep(Duration::from_millis(1));
        assert!(clock.now() - started >= Duration::from_millis(1));
    }
}
