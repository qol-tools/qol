#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureError {
    NotBuilt,
}

pub(crate) fn open(_monitor: &str, _embed_cursor: bool) -> Result<(), CaptureError> {
    Err(CaptureError::NotBuilt)
}
