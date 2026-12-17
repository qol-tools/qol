use std::time::Duration;

use qol_platform::InputMark;

use super::{Asserted, Looked, Strategy};
use crate::focus::{Cadence, Front, Lacks, Lead, Refusal, Seen};
use crate::foreground::{Hazard, Target};

const UNSUPPORTED: Refusal = Refusal::Unsupported(Lacks::Platform);

pub(in crate::foreground) struct Platform;

pub(in crate::foreground) struct Aim;

impl Strategy for Platform {
    type Aim = Aim;

    const SETTLE: Duration = Duration::ZERO;

    fn connect() -> Result<Self, Refusal> {
        Err(UNSUPPORTED)
    }

    fn front_self() -> Result<(), Refusal> {
        Err(UNSUPPORTED)
    }

    fn cadence(&self, _lead: Lead, _hazard: Hazard) -> Cadence {
        Cadence::UNWATCHED
    }

    fn aim(&mut self, _target: &Target, _lead: Lead) -> Result<Aim, Refusal> {
        Err(UNSUPPORTED)
    }

    fn pid(&self, _aim: &Aim) -> Option<u32> {
        None
    }

    fn assert(&mut self, _aim: &mut Aim, _attempt: u8, _detail: bool) -> Result<Asserted, Refusal> {
        Err(UNSUPPORTED)
    }

    fn look(&mut self, _aim: &mut Aim, mark: &InputMark, _detail: bool) -> Looked {
        Looked {
            seen: Seen {
                at: mark.elapsed(),
                front: Front::Gone,
                presses: None,
                pointer_on_target: false,
            },
            facts: Vec::new(),
        }
    }

    fn hand_back(&mut self, _pid: u32) -> Result<(), Refusal> {
        Err(UNSUPPORTED)
    }

    fn lacks_trust(&self) -> bool {
        false
    }
}
