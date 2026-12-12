use crate::capture_path::PathError;

pub(crate) fn publish(_on_node: &mut dyn FnMut(u32)) -> Result<(), PathError> {
    Err(PathError::NotBuilt("the PipeWire video source"))
}
