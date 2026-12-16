use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use super::entry::Entry;

pub const FILE_NAME: &str = "activity.jsonl";
const LOCK_NAME: &str = "activity.lock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub entries: usize,
    pub bytes: usize,
}

pub const BOUNDS: Bounds = Bounds {
    entries: 2000,
    bytes: 512 * 1024,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    pub entries: Vec<Entry>,
    pub unreadable: usize,
}

pub fn folder() -> Option<PathBuf> {
    qol_config::data_subdir(crate::PLUGIN_ID)
}

pub fn file() -> Option<PathBuf> {
    folder().map(|folder| folder.join(FILE_NAME))
}

pub fn append(folder: &Path, entries: &[Entry], bounds: Bounds) -> io::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    qol_fs::create_private_dir(folder)?;
    let lock = lock(folder)?;
    let path = folder.join(FILE_NAME);
    let existing = read_bytes(&path)?;
    let fresh = entries
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    let mut lines: Vec<&[u8]> = existing
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .collect();
    lines.extend(fresh.iter().map(String::as_bytes));
    let kept = newest_within(&lines, bounds);
    let mut out = Vec::with_capacity(kept.iter().map(|line| line.len() + 1).sum());
    for line in kept {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    qol_fs::atomic_write_private(&path, &out)?;
    drop(lock);
    Ok(())
}

pub fn read(path: &Path) -> io::Result<Read> {
    let bytes = read_bytes(path)?;
    let mut read = Read::default();
    for line in bytes.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            continue;
        }
        match serde_json::from_slice::<Entry>(line) {
            Ok(entry) => read.entries.push(entry),
            Err(_) => read.unreadable += 1,
        }
    }
    Ok(read)
}

fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn lock(folder: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK_NAME))?;
    file.lock()?;
    Ok(file)
}

pub(super) fn newest_within<'a, 'b>(lines: &'b [&'a [u8]], bounds: Bounds) -> &'b [&'a [u8]] {
    let mut start = lines.len();
    let mut bytes = 0;
    while start > 0 && lines.len() - start < bounds.entries {
        let next = bytes + lines[start - 1].len() + 1;
        if next > bounds.bytes {
            break;
        }
        bytes = next;
        start -= 1;
    }
    &lines[start..]
}
