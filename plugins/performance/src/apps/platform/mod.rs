#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{detect, entry_listed, running, store_dir};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{detect, entry_listed, running, store_dir};
