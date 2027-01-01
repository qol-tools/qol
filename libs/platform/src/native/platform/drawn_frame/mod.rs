#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub(crate) use linux::atom;
#[cfg(target_os = "linux")]
pub use linux::wait_for_frame;
