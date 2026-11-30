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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_with_an_exec_bit_is_executable() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, mode: u32| {
            let path = dir.path().join(name);
            std::fs::write(&path, "x").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            path
        };
        let tool = file("tool", 0o755);
        let owner_only = file("owner-only", 0o700);
        let plain = file("plain", 0o644);
        let live = dir.path().join("live");
        std::os::unix::fs::symlink(&tool, &live).unwrap();
        let dangling = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("gone"), &dangling).unwrap();
        let cases = [
            (tool, true),
            (owner_only, true),
            (live, true),
            (plain, false),
            (dangling, false),
            (dir.path().to_path_buf(), false),
        ];
        for (path, expected) in cases {
            assert_eq!(is_executable(&path), expected, "{}", path.display());
        }
    }
}
