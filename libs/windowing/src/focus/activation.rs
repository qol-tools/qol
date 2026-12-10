use std::time::Duration;

use super::{FocusCall, FocusMachine, FocusReply, Step, Wait};

pub const REASSERT_STEPS_MS: [u64; 5] = [16, 24, 40, 60, 100];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Activation {
    target: u32,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Start,
    Requested { next_step: usize },
    Waiting { step: usize },
    Checking { step: usize },
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivationEnd {
    Parked,
    Newer(u32),
    Dead,
}

impl Activation {
    pub fn new(target: u32) -> Self {
        Self {
            target,
            state: State::Start,
        }
    }

    fn request(&self, next_step: usize) -> (State, Step<ActivationEnd>) {
        (
            State::Requested { next_step },
            Step::Call(FocusCall::RequestActivation(self.target)),
        )
    }
}

fn end(outcome: ActivationEnd) -> (State, Step<ActivationEnd>) {
    (State::Ended, Step::End(outcome))
}

impl FocusMachine for Activation {
    type End = ActivationEnd;

    fn resume(&mut self, reply: FocusReply) -> Step<ActivationEnd> {
        let (state, step) = match (self.state, reply) {
            (State::Start, _) => self.request(0),
            (State::Requested { next_step }, FocusReply::Sent) => {
                match REASSERT_STEPS_MS.get(next_step) {
                    Some(&ms) => (
                        State::Waiting { step: next_step },
                        Step::Call(FocusCall::Wait(Duration::from_millis(ms))),
                    ),
                    None => end(ActivationEnd::Parked),
                }
            }
            (State::Waiting { step }, FocusReply::Waited(Wait::Elapsed)) => (
                State::Checking { step },
                Step::Call(FocusCall::ActiveWindow),
            ),
            (State::Waiting { .. }, FocusReply::Waited(Wait::Newer(window))) => {
                end(ActivationEnd::Newer(window))
            }
            (State::Checking { .. }, FocusReply::Window(Some(active))) if active == self.target => {
                end(ActivationEnd::Parked)
            }
            (State::Checking { step }, FocusReply::Window(_)) => self.request(step + 1),
            (State::Ended, _) => end(ActivationEnd::Parked),
            _ => end(ActivationEnd::Dead),
        };
        self.state = state;
        step
    }
}
