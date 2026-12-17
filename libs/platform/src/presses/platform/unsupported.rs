use std::time::Duration;

use super::{Press, PressClockApi, PressClockUnreadable};

pub(crate) struct PressClock;

impl PressClockApi for PressClock {
    fn since_last(&self, _press: Press) -> Result<Duration, PressClockUnreadable> {
        Err(PressClockUnreadable)
    }
}
