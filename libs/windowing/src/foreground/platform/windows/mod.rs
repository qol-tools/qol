use std::time::Duration;

use qol_platform::InputMark;

use super::{Asserted, Looked, Strategy};
use crate::focus::{Cadence, Front, Lacks, Lead, Refusal, Rival, Seen};
use crate::foreground::{AppTarget, Hazard, Target};
use crate::platform::windows::Window;

pub(in crate::foreground) struct Platform;

pub(in crate::foreground) struct Aim {
    window: Window,
}

impl Strategy for Platform {
    type Aim = Aim;

    const SETTLE: Duration = Duration::ZERO;

    fn connect() -> Result<Self, Refusal> {
        Ok(Self)
    }

    fn front_self() -> Result<(), Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn cadence(&self, _lead: Lead, _hazard: Hazard) -> Cadence {
        Cadence::UNWATCHED
    }

    fn aim(&mut self, target: &Target, _lead: Lead) -> Result<Aim, Refusal> {
        match target {
            Target::Window(id) => Window::from_id(id)
                .filter(|window| window.exists())
                .map(|window| Aim { window })
                .ok_or(Refusal::NoSuchTarget),
            Target::App(AppTarget::Pid(_) | AppTarget::Id(_)) => {
                Err(Refusal::Unsupported(Lacks::AppTarget))
            }
        }
    }

    fn pid(&self, aim: &Aim) -> Option<u32> {
        aim.window.pid()
    }

    fn assert(&mut self, aim: &mut Aim, _attempt: u8, _detail: bool) -> Result<Asserted, Refusal> {
        if aim.window.raise_to_foreground() {
            Ok(Asserted::default())
        } else {
            Err(Refusal::AssertFailed)
        }
    }

    fn look(&mut self, aim: &mut Aim, mark: &InputMark, _detail: bool) -> Looked {
        let front = if !aim.window.exists() {
            Front::Gone
        } else if Window::foreground().is_some_and(|front| front.id() == aim.window.id()) {
            Front::Target
        } else {
            Front::Other(Rival::Unknown)
        };
        Looked {
            seen: Seen {
                at: mark.elapsed(),
                front,
                presses: mark.presses().ok(),
                pointer_on_target: false,
            },
            facts: Vec::new(),
        }
    }

    fn hand_back(&mut self, _pid: u32) -> Result<(), Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn lacks_trust(&self) -> bool {
        false
    }
}
