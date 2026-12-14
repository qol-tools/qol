#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) use fallback::capture_scaled;
#[cfg(target_os = "linux")]
pub(super) use linux::capture_scaled;
