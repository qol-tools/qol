use std::convert::Infallible;
use std::fmt;

use crate::capture_path::{PathError, Shims};

const SHIMS_NOT_BUILT: &str = "the start shims";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartRequest {
    pub command: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    NotBuilt,
}

impl fmt::Display for StartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt => formatter.write_str("starting an app on the path is not built yet"),
        }
    }
}

impl std::error::Error for StartError {}

pub fn run(_request: &StartRequest) -> Result<Infallible, StartError> {
    Err(StartError::NotBuilt)
}

pub struct AppShims;

impl Shims for AppShims {
    fn install_shims(&self) -> Result<(), PathError> {
        Err(PathError::NotBuilt(SHIMS_NOT_BUILT))
    }

    fn remove_shims(&self) -> Result<(), PathError> {
        Err(PathError::NotBuilt(SHIMS_NOT_BUILT))
    }

    fn running_on_path(&self) -> Result<Vec<u32>, PathError> {
        Err(PathError::NotBuilt(SHIMS_NOT_BUILT))
    }
}
