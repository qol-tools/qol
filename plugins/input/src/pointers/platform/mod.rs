use super::Inventory;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(super) use linux::{inventory, recover, run};
#[cfg(not(target_os = "linux"))]
pub(super) use unsupported::{inventory, recover, run};
