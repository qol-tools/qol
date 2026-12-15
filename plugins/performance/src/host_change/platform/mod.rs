#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{install, is_wrapper, prepare, remove, state};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{install, is_wrapper, prepare, remove, state};
