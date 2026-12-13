#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{install, prepare, remove, state};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{install, prepare, remove, state};
