#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) use fallback::{files, put, put_files, run_holder};
#[cfg(target_os = "linux")]
pub(crate) use linux::{files, put, put_files, run_holder};
#[cfg(target_os = "macos")]
pub(crate) use macos::{files, put, put_files, run_holder};
#[cfg(target_os = "windows")]
pub(crate) use windows::{files, put, put_files, run_holder};
