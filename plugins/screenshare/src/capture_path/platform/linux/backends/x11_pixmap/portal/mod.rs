use std::sync::Arc;

use crate::capture_path::{PathError, Picker};

mod session;

pub(crate) const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.qol";

pub(crate) fn serve(picker: Arc<dyn Picker>) -> Result<(), PathError> {
    session::serve(picker)
}
