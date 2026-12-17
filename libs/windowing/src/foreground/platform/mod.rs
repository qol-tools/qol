use std::time::Duration;

use qol_platform::InputMark;

use super::{Fact, Hazard, Target};
use crate::focus::{Cadence, Lead, Refusal, Seen};

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(super) use fallback::Platform;
#[cfg(target_os = "linux")]
pub(super) use linux::Platform;
#[cfg(target_os = "macos")]
pub(super) use macos::Platform;
#[cfg(target_os = "windows")]
pub(super) use windows::Platform;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Asserted {
    pub(super) forced: bool,
    pub(super) stamp: Option<u32>,
    pub(super) facts: Vec<Fact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Looked {
    pub(super) seen: Seen,
    pub(super) facts: Vec<Fact>,
}

pub(super) trait Strategy: Sized {
    type Aim;

    const SETTLE: Duration;

    const HAND_BACK_FRESH_FOR: Duration = Duration::from_millis(500);

    fn connect() -> Result<Self, Refusal>;

    fn front_self() -> Result<(), Refusal>;

    fn cadence(&self, lead: Lead, hazard: Hazard) -> Cadence;

    fn aim(&mut self, target: &Target, lead: Lead) -> Result<Self::Aim, Refusal>;

    fn pid(&self, aim: &Self::Aim) -> Option<u32>;

    fn assert(
        &mut self,
        aim: &mut Self::Aim,
        attempt: u8,
        detail: bool,
    ) -> Result<Asserted, Refusal>;

    fn look(&mut self, aim: &mut Self::Aim, mark: &InputMark, detail: bool) -> Looked;

    fn hand_back(&mut self, pid: u32) -> Result<(), Refusal>;

    fn lacks_trust(&self) -> bool;
}
