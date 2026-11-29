#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) use fallback::{diagnosis, spawn_startup_report};
#[cfg(target_os = "linux")]
pub(super) use linux::{diagnosis, spawn_startup_report};
