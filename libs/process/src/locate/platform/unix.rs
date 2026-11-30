use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub(in crate::locate) fn extensions() -> Vec<String> {
    Vec::new()
}

pub(in crate::locate) fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub(super) fn dirs(items: &[&str]) -> Vec<PathBuf> {
    items.iter().map(PathBuf::from).collect()
}
