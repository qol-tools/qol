use crate::watch::Change;
use crate::AudioError;

pub(crate) enum ChangeWatch {}

pub(crate) fn watch_changes(
    on_change: Box<dyn Fn(Change) + Send>,
) -> Result<Option<ChangeWatch>, AudioError> {
    drop(on_change);
    Ok(None)
}
