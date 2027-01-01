use serde::{de::DeserializeOwned, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn path(file_name: &str) -> Option<PathBuf> {
    qol_config::data_dir().map(|dir| dir.join(file_name))
}

pub(crate) fn write<T: Serialize>(path: &Path, entries: &[T]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let json = serde_json::to_vec_pretty(entries)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Vec<T> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}
