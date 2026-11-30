use std::path::PathBuf;

pub(in crate::locate) use super::unix::{extensions, is_executable};

pub(in crate::locate) fn system_dirs() -> Vec<PathBuf> {
    super::unix::dirs(&[
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ])
}
