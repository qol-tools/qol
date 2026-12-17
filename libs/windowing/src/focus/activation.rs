use std::time::Duration;

use super::{
    millis, Cadence, End, FocusCall, FocusMachine, FocusReply, Front, Lead, Pursuit, Rival, Seen,
    Step, Wait,
};

pub const REASSERT_STEPS_MS: [u64; 5] = [16, 24, 40, 60, 100];

const REASSERT_STEPS: [Duration; 5] = millis(REASSERT_STEPS_MS);

pub const X11_CADENCE: Cadence = Cadence {
    looks: &REASSERT_STEPS,
    undo_window: Duration::ZERO,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Activation {
    target: u32,
    pursuit: Pursuit,
    waited: Duration,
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
            pursuit: Pursuit::new(Lead::Assert, X11_CADENCE, Duration::MAX),
            waited: Duration::ZERO,
        }
    }

    fn seen(&self, active: Option<u32>) -> Seen {
        Seen {
            at: self.waited,
            front: if active == Some(self.target) {
                Front::Target
            } else {
                Front::Other(Rival::Unknown)
            },
            presses: None,
            pointer_on_target: false,
        }
    }
}

impl FocusMachine for Activation {
    type End = ActivationEnd;

    fn resume(&mut self, reply: FocusReply) -> Step<ActivationEnd> {
        let reply = match reply {
            FocusReply::Waited(Wait::Newer(window)) => {
                return Step::End(ActivationEnd::Newer(window))
            }
            FocusReply::Waited(Wait::Closed) => return Step::End(ActivationEnd::Dead),
            FocusReply::Window(active) => FocusReply::Seen(self.seen(active)),
            other => other,
        };
        match self.pursuit.resume(reply) {
            Step::Call(FocusCall::Assert(_)) => {
                Step::Call(FocusCall::RequestActivation(self.target))
            }
            Step::Call(FocusCall::Look) => Step::Call(FocusCall::ActiveWindow),
            Step::Call(FocusCall::Wait(step)) => {
                self.waited = self.waited.saturating_add(step);
                Step::Call(FocusCall::Wait(step))
            }
            Step::Call(other) => Step::Call(other),
            Step::End(End::Settled | End::Unwatched) => Step::End(ActivationEnd::Parked),
            Step::End(
                End::Yielded(_)
                | End::Superseded
                | End::TargetGone
                | End::NeverAppeared
                | End::Lost(_)
                | End::Refused(_),
            ) => Step::End(ActivationEnd::Dead),
        }
    }
}
