use std::ffi::CStr;

pub mod active_window;
pub mod change_state;
pub mod server_time;

pub const ENLARGED_CURSOR: &CStr = c"qol-enlarged-cursor";
