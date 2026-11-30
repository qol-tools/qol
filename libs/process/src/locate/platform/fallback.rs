use std::path::{Path, PathBuf};

pub(in crate::locate) fn extensions() -> Vec<String> {
    Vec::new()
}

pub(in crate::locate) fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub(in crate::locate) fn system_dirs() -> Vec<PathBuf> {
    ["/usr/local/bin", "/usr/bin", "/bin"]
        .iter()
        .map(PathBuf::from)
        .collect()
}
