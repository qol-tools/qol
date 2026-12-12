use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::platform;
use super::shim;

pub(super) fn real_program(
    name: &str,
    search_path: &OsStr,
    own_shim: Option<&Path>,
) -> Option<PathBuf> {
    let own = own_shim.and_then(|path| path.canonicalize().ok());
    std::env::split_paths(search_path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(name))
        .find(|candidate| launchable(candidate, own.as_deref()))
}

pub(super) fn holds_dir(search_path: &OsStr, dir: &Path) -> bool {
    let wanted = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    std::env::split_paths(search_path)
        .any(|entry| entry == dir || entry.canonicalize().is_ok_and(|entry| entry == wanted))
}

fn launchable(candidate: &Path, own: Option<&Path>) -> bool {
    if !platform::is_executable(candidate) {
        return false;
    }
    if own.is_some_and(|own| candidate.canonicalize().is_ok_and(|real| real == own)) {
        return false;
    }
    !shim::is_ours(candidate).unwrap_or(false)
}
