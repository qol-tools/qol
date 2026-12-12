use crate::capture_path::{PathError, Pick, Picker};

pub(super) struct ChildPicker;

impl Picker for ChildPicker {
    fn pick(&self, _preselect: Option<&str>) -> Result<Pick, PathError> {
        Err(PathError::NotBuilt("the picker child"))
    }
}
