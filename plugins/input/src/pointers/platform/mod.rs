#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{inventory, recover, run, run_until, supported, watch, Remote};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{inventory, recover, run, run_until, supported, watch, Remote};
