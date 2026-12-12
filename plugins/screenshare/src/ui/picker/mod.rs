use std::fmt;

use crate::capture_path::Pick;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickError {
    NotBuilt,
}

impl fmt::Display for PickError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt => formatter.write_str("the monitor picker is not built yet"),
        }
    }
}

impl std::error::Error for PickError {}

pub fn pick(_preselect: Option<&str>) -> Result<Pick, PickError> {
    Err(PickError::NotBuilt)
}
