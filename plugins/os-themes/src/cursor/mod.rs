pub(crate) mod control;
mod platform;

use anyhow::Result;

use crate::config::Config;

pub use control::{idle_until_stopped, RunControl, RunState};
pub use platform::{CursorPlatform, Platform};

pub fn recover() {
    Platform.recover();
}

pub trait CursorEffect: Send + Sync {
    fn run(&self, config: &Config, control: &dyn RunControl) -> Result<()>;
}
