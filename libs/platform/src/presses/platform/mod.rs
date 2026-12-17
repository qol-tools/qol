use std::time::Duration;

use super::{Press, PressClockUnreadable};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "macos"))]
mod unsupported;

#[cfg(target_os = "macos")]
pub(super) use macos::PressClock;
#[cfg(not(target_os = "macos"))]
pub(super) use unsupported::PressClock;

pub(super) trait PressClockApi {
    fn since_last(&self, press: Press) -> Result<Duration, PressClockUnreadable>;
}
