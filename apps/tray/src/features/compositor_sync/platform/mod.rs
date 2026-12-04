#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) use fallback::{
    diagnosis, recheck_after_monitor_change, release_on_exit, spawn_startup_report,
};
#[cfg(target_os = "linux")]
pub(super) use linux::{
    diagnosis, recheck_after_monitor_change, release_on_exit, spawn_startup_report,
};
