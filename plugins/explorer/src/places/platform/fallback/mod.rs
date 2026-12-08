use std::ffi::OsStr;
use std::fs::{DirEntry, FileType, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use crate::listing::EntryKind;
use crate::places::{Mount, PlaceKind};

pub(crate) fn user_folders(_home: &Path) -> Vec<(PlaceKind, PathBuf)> {
    Vec::new()
}

pub(crate) fn system_root() -> PathBuf {
    PathBuf::from("/")
}

pub(crate) fn mounts() -> Vec<Mount> {
    log::warn!("drives are not listed on this platform");
    Vec::new()
}

pub(crate) fn mount_points() -> io::Result<Vec<PathBuf>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "mounted file systems are not listed on this platform",
    ))
}

pub(crate) fn is_executable(_metadata: &Metadata) -> bool {
    false
}

pub(crate) fn is_hidden(name: &OsStr, _metadata: &Metadata) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

pub(crate) fn is_hidden_item(item: &DirEntry) -> bool {
    item.file_name().as_encoded_bytes().starts_with(b".")
}

#[cfg(test)]
pub(crate) fn hide(path: &Path) {
    let metadata = std::fs::metadata(path).unwrap();
    assert!(is_hidden(path.file_name().unwrap(), &metadata), "{path:?}");
}

pub(crate) fn file_id(_metadata: &Metadata) -> Option<(u64, u64)> {
    None
}

pub(crate) fn special_kind(_file_type: &FileType) -> Option<EntryKind> {
    None
}

pub(crate) fn is_pseudo_fs(_folder: &Path) -> bool {
    false
}

pub(crate) fn is_link_loop(_error: &io::Error) -> bool {
    false
}
