use std::path::PathBuf;

pub(super) trait IconThemePlatform: Sized {
    fn load() -> Self;
    fn from_dirs(theme: &str, bases: &[PathBuf]) -> Self;
    fn find(&self, name: &str, size: u32) -> Option<PathBuf>;
}

#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) use fallback::Themes;
#[cfg(target_os = "linux")]
pub(super) use linux::Themes;
