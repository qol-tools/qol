use std::time::Duration;

pub const SETTLE_AFTER: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Carrying,
    Settling,
    Writing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Rest,
    Arm(u64),
    Write,
}

#[derive(Clone, Debug, Default)]
pub struct Settle {
    carrying: bool,
    armed: Option<u64>,
    queued: bool,
    writing: bool,
    generation: u64,
}

impl Settle {
    pub fn phase(&self) -> Phase {
        if self.carrying {
            Phase::Carrying
        } else if self.armed.is_some() {
            Phase::Settling
        } else if self.writing {
            Phase::Writing
        } else {
            Phase::Idle
        }
    }

    pub fn has_something_to_put_back(&self) -> bool {
        self.carrying || self.armed.is_some() || self.queued
    }

    pub fn has_a_write_waiting(&self) -> bool {
        self.queued
    }

    pub fn lift(&mut self) {
        self.carrying = true;
        self.armed = None;
    }

    pub fn put_down(&mut self, staged: bool) -> Step {
        self.carrying = false;
        if self.queued {
            return self.request();
        }
        if !staged {
            return Step::Rest;
        }
        self.generation = self.generation.wrapping_add(1);
        self.armed = Some(self.generation);
        Step::Arm(self.generation)
    }

    pub fn elapsed(&mut self, generation: u64) -> Step {
        if self.armed != Some(generation) {
            return Step::Rest;
        }
        self.armed = None;
        self.request()
    }

    pub fn choose(&mut self) -> Step {
        self.carrying = false;
        self.armed = None;
        self.request()
    }

    pub fn leave(&mut self) -> Step {
        let settling = self.armed.take().is_some() || self.queued;
        self.carrying = false;
        if !settling {
            return Step::Rest;
        }
        self.request()
    }

    pub fn put_back(&mut self) {
        self.carrying = false;
        self.armed = None;
        self.queued = false;
    }

    pub fn written(&mut self, succeeded: bool) -> Step {
        self.writing = false;
        if !succeeded {
            self.put_back();
            return Step::Rest;
        }
        if self.queued && !self.carrying {
            return self.request();
        }
        Step::Rest
    }

    fn request(&mut self) -> Step {
        if self.carrying || self.writing {
            self.queued = true;
            return Step::Rest;
        }
        self.queued = false;
        self.writing = true;
        Step::Write
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, Settle, Step, SETTLE_AFTER};

    #[derive(Clone, Copy, Debug)]
    enum Event {
        Lift,
        PutDown(bool),
        Elapsed(u64),
        Choose,
        Leave,
        PutBack,
        Written(bool),
    }

    type Case = (&'static str, Vec<(Event, Step)>, Phase);

    fn run(settle: &mut Settle, event: Event) -> Step {
        match event {
            Event::Lift => {
                settle.lift();
                Step::Rest
            }
            Event::PutDown(staged) => settle.put_down(staged),
            Event::Elapsed(generation) => settle.elapsed(generation),
            Event::Choose => settle.choose(),
            Event::Leave => settle.leave(),
            Event::PutBack => {
                settle.put_back();
                Step::Rest
            }
            Event::Written(succeeded) => settle.written(succeeded),
        }
    }

    #[test]
    fn the_settle_lasts_three_seconds() {
        assert_eq!(SETTLE_AFTER.as_secs(), 3);
        assert_eq!(SETTLE_AFTER.subsec_nanos(), 0);
    }

    #[test]
    fn every_sequence_ends_where_the_table_says() {
        use Event::*;
        let cases: Vec<Case> = vec![
            ("a new settle rests", vec![], Phase::Idle),
            ("lifting carries", vec![(Lift, Step::Rest)], Phase::Carrying),
            (
                "putting down a move arms the settle",
                vec![(Lift, Step::Rest), (PutDown(true), Step::Arm(1))],
                Phase::Settling,
            ),
            (
                "putting down with nothing moved arms nothing",
                vec![(Lift, Step::Rest), (PutDown(false), Step::Rest)],
                Phase::Idle,
            ),
            (
                "the settle ending writes",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Elapsed(1), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "a write ending rests",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Elapsed(1), Step::Write),
                    (Written(true), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "another move starts the three seconds again",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(2)),
                    (Elapsed(1), Step::Rest),
                ],
                Phase::Settling,
            ),
            (
                "the newest timer is the one that writes",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(2)),
                    (Elapsed(1), Step::Rest),
                    (Elapsed(2), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "a timer that fires mid carry writes nothing",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Lift, Step::Rest),
                    (Elapsed(1), Step::Rest),
                ],
                Phase::Carrying,
            ),
            (
                "escape while carrying puts everything back",
                vec![(Lift, Step::Rest), (PutBack, Step::Rest)],
                Phase::Idle,
            ),
            (
                "escape while settling stops the timer for good",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (PutBack, Step::Rest),
                    (Elapsed(1), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "leaving while settling writes at once",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Leave, Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "the stale timer after a flush writes nothing more",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Leave, Step::Write),
                    (Elapsed(1), Step::Rest),
                    (Written(true), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "leaving with nothing settling writes nothing",
                vec![(Leave, Step::Rest)],
                Phase::Idle,
            ),
            (
                "leaving while carrying puts the display back, not down",
                vec![(Lift, Step::Rest), (Leave, Step::Rest)],
                Phase::Idle,
            ),
            (
                "choosing writes everything at once",
                vec![(Choose, Step::Write)],
                Phase::Writing,
            ),
            (
                "choosing while settling writes at once and ends the settle",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Choose, Step::Write),
                    (Elapsed(1), Step::Rest),
                ],
                Phase::Writing,
            ),
            (
                "a choice during a write waits for the write",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Written(true), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "a queued write runs once and then rests",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Written(true), Step::Write),
                    (Written(true), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "two choices during a write are one write",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Choose, Step::Rest),
                    (Written(true), Step::Write),
                    (Written(true), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "the settle ending during a write waits for the write",
                vec![
                    (Choose, Step::Write),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Elapsed(1), Step::Rest),
                    (Written(true), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "leaving during a write queues the settled move",
                vec![
                    (Choose, Step::Write),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Leave, Step::Rest),
                    (Written(true), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "a move being settled shows while a write is in flight",
                vec![
                    (Choose, Step::Write),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                ],
                Phase::Settling,
            ),
            (
                "a failed write forgets everything that waited",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Written(false), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "a failed write stops a settle that was armed",
                vec![
                    (Choose, Step::Write),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Written(false), Step::Rest),
                    (Elapsed(1), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "a queued write waits for the display being carried",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Lift, Step::Rest),
                    (Written(true), Step::Rest),
                ],
                Phase::Carrying,
            ),
            (
                "the display put down then writes the queued write at once",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (Lift, Step::Rest),
                    (Written(true), Step::Rest),
                    (PutDown(true), Step::Write),
                ],
                Phase::Writing,
            ),
            (
                "escape clears a queued write as well",
                vec![
                    (Choose, Step::Write),
                    (Choose, Step::Rest),
                    (PutBack, Step::Rest),
                    (Written(true), Step::Rest),
                ],
                Phase::Idle,
            ),
            (
                "escape during a write keeps the write in flight",
                vec![(Choose, Step::Write), (PutBack, Step::Rest)],
                Phase::Writing,
            ),
            (
                "a settle can be armed again after a write",
                vec![
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(1)),
                    (Elapsed(1), Step::Write),
                    (Written(true), Step::Rest),
                    (Lift, Step::Rest),
                    (PutDown(true), Step::Arm(2)),
                ],
                Phase::Settling,
            ),
        ];
        for (name, events, phase) in cases {
            let mut settle = Settle::default();
            for (index, (event, expected)) in events.into_iter().enumerate() {
                assert_eq!(
                    run(&mut settle, event),
                    expected,
                    "case: {name} event {index}: {event:?}"
                );
            }
            assert_eq!(settle.phase(), phase, "case: {name}");
        }
    }

    #[test]
    fn something_to_put_back_follows_what_is_carried_settling_or_queued() {
        let mut settle = Settle::default();
        assert!(!settle.has_something_to_put_back());
        settle.lift();
        assert!(settle.has_something_to_put_back());
        settle.put_down(true);
        assert!(settle.has_something_to_put_back());
        assert_eq!(settle.elapsed(1), Step::Write);
        assert!(!settle.has_something_to_put_back());
        assert_eq!(settle.written(true), Step::Rest);
        assert_eq!(settle.choose(), Step::Write);
        assert!(!settle.has_something_to_put_back());
        assert_eq!(settle.choose(), Step::Rest);
        assert!(settle.has_something_to_put_back());
    }

    #[test]
    fn a_write_waits_only_behind_the_one_that_runs() {
        let mut settle = Settle::default();
        assert!(!settle.has_a_write_waiting());
        assert_eq!(settle.choose(), Step::Write);
        assert!(!settle.has_a_write_waiting());
        assert_eq!(settle.choose(), Step::Rest);
        assert!(settle.has_a_write_waiting());
        assert_eq!(settle.written(true), Step::Write);
        assert!(!settle.has_a_write_waiting());
    }

    #[test]
    fn only_one_write_runs_at_a_time() {
        let mut settle = Settle::default();
        let steps = [
            settle.choose(),
            settle.choose(),
            settle.leave(),
            settle.choose(),
        ];
        let writes = steps.iter().filter(|step| **step == Step::Write).count();
        assert_eq!(writes, 1, "steps: {steps:?}");
        assert_eq!(settle.written(true), Step::Write);
        assert_eq!(settle.written(true), Step::Rest);
    }
}
