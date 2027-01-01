#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod uri;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) use fallback::{open, probe};
#[cfg(target_os = "linux")]
pub(super) use linux::{open, probe};
#[cfg(target_os = "macos")]
pub(super) use macos::{open, probe};
