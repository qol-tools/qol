use crate::capture_path::PathError;

const NOT_BUILT: &str = "the portal route";

pub(crate) fn apply() -> Result<(), PathError> {
    Err(PathError::NotBuilt(NOT_BUILT))
}

pub(crate) fn verify() -> Result<(), PathError> {
    Err(PathError::NotBuilt(NOT_BUILT))
}

pub(crate) fn restore() -> Result<(), PathError> {
    Err(PathError::NotBuilt(NOT_BUILT))
}

pub(crate) fn claimed() -> Result<bool, PathError> {
    Err(PathError::NotBuilt(NOT_BUILT))
}
