#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{
    create_executable, ensure_state_dir, exec, is_executable, login_age, running_copies, shim_dir,
    state_dir, OPENERS,
};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{
    create_executable, ensure_state_dir, exec, is_executable, login_age, running_copies, shim_dir,
    state_dir, OPENERS,
};
