#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{color_name, inventory, recover, run, run_until, supported, watch, Stopper};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{
    color_name, inventory, recover, run, run_until, supported, watch, Stopper,
};
