use std::fs::{self, DirEntry};
use std::io;
use std::path::{Path, PathBuf};

use super::platform;

#[cfg(test)]
#[path = "mounts_tests.rs"]
mod tests;

const TOP: &str = "it is the top of a drive";
const UNCHECKED: &str =
    "it could not be checked for a drive mounted inside it, so it was left alone";

struct Drives<'a> {
    volume: &'a dyn Fn(&Path) -> io::Result<u64>,
    mounted_link: &'a dyn Fn(&Path) -> bool,
}

enum Leads {
    Away,
    Deeper,
    Nowhere,
}

enum Looked {
    Away(PathBuf),
    Folders(Vec<PathBuf>),
}

pub(super) fn reason(path: &Path) -> Option<String> {
    found(path, true)
}

pub(super) fn reason_inside(path: &Path) -> Option<String> {
    found(path, false)
}

fn found(path: &Path, top_counts: bool) -> Option<String> {
    let folder = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !folder {
        return None;
    }
    match listed(path) {
        Ok((real, points)) => told(&points, &real, top_counts),
        Err(error) => {
            if error.kind() != io::ErrorKind::Unsupported {
                log::warn!(
                    "the mounted drives could not be listed for {}, so its folders are compared by drive: {error}",
                    path.display()
                );
            }
            let system = Drives {
                volume: &platform::volume_of,
                mounted_link: &platform::mounts_a_drive,
            };
            walked(path, top_counts, &system)
        }
    }
}

fn listed(path: &Path) -> io::Result<(PathBuf, Vec<PathBuf>)> {
    let points = crate::places::mount_points()?;
    Ok((fs::canonicalize(path)?, points))
}

fn told(points: &[PathBuf], folder: &Path, top_counts: bool) -> Option<String> {
    let deepest = points
        .iter()
        .filter(|point| point.starts_with(folder))
        .max_by_key(|point| point.components().count())?;
    if deepest != folder {
        return Some(inside(deepest));
    }
    top_counts.then(|| TOP.to_string())
}

fn walked(folder: &Path, top_counts: bool, drives: &Drives<'_>) -> Option<String> {
    crossed(folder, top_counts, drives).unwrap_or_else(|error| {
        log::warn!(
            "{} could not be checked for a drive mounted inside it: {error}",
            folder.display()
        );
        Some(UNCHECKED.to_string())
    })
}

fn crossed(folder: &Path, top_counts: bool, drives: &Drives<'_>) -> io::Result<Option<String>> {
    let Some(home) = unless_gone((drives.volume)(folder))? else {
        return Ok(None);
    };
    if top_counts && tops_a_drive(folder, home, drives)? {
        return Ok(Some(TOP.to_string()));
    }
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(next) = waiting.pop() {
        match unless_gone(looked_in(&next, home, drives))? {
            Some(Looked::Away(at)) => return Ok(Some(inside(&at))),
            Some(Looked::Folders(folders)) => waiting.extend(folders),
            None => {}
        }
    }
    Ok(None)
}

fn tops_a_drive(folder: &Path, home: u64, drives: &Drives<'_>) -> io::Result<bool> {
    match folder.parent() {
        Some(parent) => Ok((drives.volume)(parent)? != home),
        None => Ok(true),
    }
}

fn looked_in(folder: &Path, home: u64, drives: &Drives<'_>) -> io::Result<Looked> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        match leads(&entry, home, drives)? {
            Leads::Away => return Ok(Looked::Away(entry.path())),
            Leads::Deeper => folders.push(entry.path()),
            Leads::Nowhere => {}
        }
    }
    Ok(Looked::Folders(folders))
}

fn leads(entry: &DirEntry, home: u64, drives: &Drives<'_>) -> io::Result<Leads> {
    let Some(kind) = unless_gone(entry.file_type())? else {
        return Ok(Leads::Nowhere);
    };
    if kind.is_symlink() {
        let mounted = (drives.mounted_link)(&entry.path());
        return Ok(if mounted { Leads::Away } else { Leads::Nowhere });
    }
    if !kind.is_dir() {
        return Ok(Leads::Nowhere);
    }
    match unless_gone((drives.volume)(&entry.path()))? {
        Some(on) if on == home => Ok(Leads::Deeper),
        Some(_) => Ok(Leads::Away),
        None => Ok(Leads::Nowhere),
    }
}

fn unless_gone<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn inside(at: &Path) -> String {
    format!("another drive is mounted inside it, at {}", at.display())
}
