#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) use fallback::{extensions, is_executable, system_dirs};
#[cfg(target_os = "linux")]
pub(super) use linux::{extensions, is_executable, system_dirs};
#[cfg(target_os = "macos")]
pub(super) use macos::{extensions, is_executable, system_dirs};
#[cfg(windows)]
pub(super) use windows::{extensions, is_executable, system_dirs};
