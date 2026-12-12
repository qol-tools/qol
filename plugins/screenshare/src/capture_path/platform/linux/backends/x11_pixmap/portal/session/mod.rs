use std::sync::Arc;

use crate::capture_path::{PathError, Picker};

pub(super) fn serve(_picker: Arc<dyn Picker>) -> Result<(), PathError> {
    Err(PathError::NotBuilt("the ScreenCast portal session"))
}
