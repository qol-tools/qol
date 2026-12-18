use crate::devices::Direction;
use crate::platform;
use crate::AudioError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Volume(Direction),
    Mute(Direction),
    DefaultDevice(Direction),
    Devices,
}

pub struct Watch {
    _platform: platform::ChangeWatch,
}

pub fn watch(on_change: impl Fn(Change) + Send + 'static) -> Result<Option<Watch>, AudioError> {
    Ok(
        platform::watch_changes(Box::new(on_change))?.map(|platform| Watch {
            _platform: platform,
        }),
    )
}
