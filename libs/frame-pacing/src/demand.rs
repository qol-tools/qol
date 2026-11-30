use std::cell::Cell;

pub const IDLE_FRAMES_BEFORE_PARK: u32 = 30;

#[derive(Debug, Default)]
pub struct FrameDemand {
    idle_frames: Cell<u32>,
    parked: Cell<bool>,
    wake_pending: Cell<bool>,
}

impl FrameDemand {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn frame(&self, idle: bool) {
        let idle_frames = if idle {
            self.idle_frames.get().saturating_add(1)
        } else {
            0
        };
        self.idle_frames.set(idle_frames);
    }

    pub fn request(&self) -> bool {
        self.idle_frames.set(0);
        self.parked.get() && !self.wake_pending.replace(true)
    }

    pub fn should_park(&self) -> bool {
        !self.parked.get() && self.idle_frames.get() >= IDLE_FRAMES_BEFORE_PARK
    }

    pub fn park(&self) {
        self.parked.set(true);
        self.wake_pending.set(false);
    }

    pub fn is_parked(&self) -> bool {
        self.parked.get()
    }

    pub fn take_wake(&self) -> bool {
        self.wake_pending.replace(false)
    }

    pub fn unpark(&self) {
        self.parked.set(false);
        self.wake_pending.set(false);
        self.idle_frames.set(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Idle(u32),
        Busy,
        Request,
        Park,
        Unpark,
    }

    fn run(steps: &[Step]) -> (FrameDemand, Vec<bool>) {
        let demand = FrameDemand::new();
        let mut wakes = Vec::new();
        for step in steps {
            match *step {
                Step::Idle(frames) => (0..frames).for_each(|_| demand.frame(true)),
                Step::Busy => demand.frame(false),
                Step::Request => wakes.push(demand.request()),
                Step::Park => demand.park(),
                Step::Unpark => demand.unpark(),
            }
        }
        (demand, wakes)
    }

    #[test]
    fn a_loop_parks_only_after_enough_idle_frames_in_a_row() {
        let cases: &[(&[Step], bool)] = &[
            (&[], false),
            (&[Step::Idle(IDLE_FRAMES_BEFORE_PARK - 1)], false),
            (&[Step::Idle(IDLE_FRAMES_BEFORE_PARK)], true),
            (&[Step::Idle(IDLE_FRAMES_BEFORE_PARK * 4)], true),
            (
                &[
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK - 1),
                    Step::Busy,
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK - 1),
                ],
                false,
            ),
            (
                &[
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK - 1),
                    Step::Request,
                    Step::Idle(1),
                ],
                false,
            ),
            (&[Step::Idle(IDLE_FRAMES_BEFORE_PARK), Step::Request], false),
            (&[Step::Idle(IDLE_FRAMES_BEFORE_PARK), Step::Park], false),
            (
                &[
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK),
                    Step::Park,
                    Step::Unpark,
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK - 1),
                ],
                false,
            ),
            (
                &[
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK),
                    Step::Park,
                    Step::Unpark,
                    Step::Idle(IDLE_FRAMES_BEFORE_PARK),
                ],
                true,
            ),
        ];
        for (steps, parks) in cases {
            let (demand, _) = run(steps);
            assert_eq!(demand.should_park(), *parks, "{steps:?}");
        }
    }

    #[test]
    fn a_parked_loop_is_woken_once_until_it_runs_again() {
        let cases: &[(&[Step], &[bool])] = &[
            (&[Step::Request, Step::Request], &[false, false]),
            (&[Step::Park, Step::Request], &[true]),
            (&[Step::Park, Step::Request, Step::Request], &[true, false]),
            (
                &[Step::Park, Step::Request, Step::Unpark, Step::Request],
                &[true, false],
            ),
            (
                &[
                    Step::Park,
                    Step::Request,
                    Step::Unpark,
                    Step::Park,
                    Step::Request,
                ],
                &[true, true],
            ),
        ];
        for (steps, wakes) in cases {
            let (_, seen) = run(steps);
            assert_eq!(seen, *wakes, "{steps:?}");
        }
    }

    #[test]
    fn a_taken_wake_is_cleared_and_a_later_request_wakes_again() {
        let demand = FrameDemand::new();
        demand.park();
        assert!(!demand.take_wake());
        assert!(demand.request());
        assert!(demand.take_wake());
        assert!(!demand.take_wake());
        assert!(demand.is_parked());
        assert!(demand.request());
    }
}
