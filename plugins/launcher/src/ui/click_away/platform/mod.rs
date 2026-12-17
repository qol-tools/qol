#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) use fallback::{hit_test, HitTest};
#[cfg(target_os = "linux")]
pub(crate) use linux::{hit_test, HitTest};
#[cfg(target_os = "macos")]
pub(crate) use macos::{hit_test, HitTest};
#[cfg(target_os = "windows")]
pub(crate) use windows::{hit_test, HitTest};
