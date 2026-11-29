#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) use fallback::{diagnosis, release_on_exit, spawn_startup_report};
#[cfg(target_os = "linux")]
pub(super) use linux::{diagnosis, release_on_exit, spawn_startup_report};
