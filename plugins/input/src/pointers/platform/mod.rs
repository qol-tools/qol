use super::Inventory;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux::{inventory, recover, run, supported};
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::{inventory, recover, run, supported};
