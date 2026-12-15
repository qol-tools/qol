#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(target_os = "linux"))]
mod unsupported;

#[cfg(target_os = "linux")]
pub(super) use linux::on_stop;
#[cfg(not(target_os = "linux"))]
pub(super) use unsupported::on_stop;
