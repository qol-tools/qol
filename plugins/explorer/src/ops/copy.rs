use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::platform;
use super::run::partial_variant;

const CHUNK: usize = 1 << 20;
const PARTIAL_VARIANTS: u32 = 99;

pub(super) const ALREADY_THERE: &str = "that folder is already there";

pub(super) trait Meter {
    fn advance(&mut self, bytes: u64);

    fn stopped(&self) -> bool {
        false
    }
}

#[derive(Debug)]
struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("it was stopped before it finished")
    }
}

impl std::error::Error for Stopped {}

pub(super) fn was_stopped(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Stopped>())
}

#[derive(Debug)]
struct Unconfirmed(io::Error);

impl fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the drive could not confirm the copy was saved ({})",
            self.0
        )
    }
}

impl std::error::Error for Unconfirmed {}

pub(super) fn was_unconfirmed(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<Unconfirmed>())
}

fn keep_going(meter: &dyn Meter) -> io::Result<()> {
    if meter.stopped() {
        return Err(io::Error::other(Stopped));
    }
    Ok(())
}

pub(super) struct Copied {
    path: PathBuf,
    folder: bool,
    len: u64,
    modified: Option<SystemTime>,
}

impl Copied {
    fn entry(path: &Path, meta: &Metadata) -> Self {
        Self {
            path: path.to_path_buf(),
            folder: meta.is_dir(),
            len: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

pub(super) fn copy_to(
    src: &Path,
    target: &Path,
    meter: &mut dyn Meter,
    sync: bool,
) -> io::Result<Vec<Copied>> {
    let meta = fs::symlink_metadata(src)?;
    let (partial, created) = reserve(src, &meta, target)?;
    let mut copied = Vec::new();
    let outcome = fill(src, &partial, &meta, created, meter, &mut copied, sync)
        .and_then(|()| qol_fs::rename_noreplace(&partial, target));
    if let Err(error) = outcome {
        if let Err(cleanup) = remove_all(&partial) {
            log::warn!(
                "could not remove the half-finished copy {}: {cleanup}",
                partial.display()
            );
            if !was_stopped(&error) {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "{error}, and its half-finished copy {} could not be removed",
                        partial.display()
                    ),
                ));
            }
        }
        return Err(error);
    }
    if sync {
        if let Some(parent) = target.parent() {
            if let Err(error) = qol_fs::sync_directory(parent) {
                return Err(io::Error::new(error.kind(), Unconfirmed(error)));
            }
        }
    }
    Ok(copied)
}

enum Created {
    File(File),
    Folder,
    Link,
}

fn reserve(src: &Path, meta: &Metadata, target: &Path) -> io::Result<(PathBuf, Created)> {
    for number in 1..=PARTIAL_VARIANTS {
        let partial = partial_variant(target, number)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "it has no name"))?;
        match create(src, &partial, meta) {
            Ok(created) => return Ok((partial, created)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many half-finished copies of it are already there",
    ))
}

fn create(src: &Path, dst: &Path, meta: &Metadata) -> io::Result<Created> {
    if meta.file_type().is_symlink() {
        platform::copy_link(src, dst)?;
        return Ok(Created::Link);
    }
    if meta.is_file() {
        return platform::new_file(dst).map(Created::File);
    }
    if !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "it is a special system file, not something that can be copied",
        ));
    }
    platform::new_dir(dst)?;
    Ok(Created::Folder)
}

fn copy_node(
    src: &Path,
    dst: &Path,
    meter: &mut dyn Meter,
    copied: &mut Vec<Copied>,
    sync: bool,
) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    let created = create(src, dst, &meta)?;
    fill(src, dst, &meta, created, meter, copied, sync)
}

fn fill(
    src: &Path,
    dst: &Path,
    meta: &Metadata,
    created: Created,
    meter: &mut dyn Meter,
    copied: &mut Vec<Copied>,
    sync: bool,
) -> io::Result<()> {
    match created {
        Created::Link => copied.push(Copied::entry(src, meta)),
        Created::File(writer) => {
            let read = write_verified(src, writer, meter, sync)?;
            copied.push(Copied::entry(src, &read));
        }
        Created::Folder => {
            copied.push(Copied::entry(src, meta));
            let mut children = fs::read_dir(src)?.collect::<io::Result<Vec<_>>>()?;
            children.sort_by_key(|entry| entry.file_name());
            for child in children {
                keep_going(meter)?;
                let inner = dst.join(child.file_name());
                copy_node(&child.path(), &inner, meter, copied, sync)?;
            }
            if let Ok(handle) = platform::open_dir(dst) {
                platform::keep_mode(&handle, meta)?;
                if let Ok(modified) = meta.modified() {
                    let _ = handle.set_modified(modified);
                }
            }
            if sync {
                qol_fs::sync_directory(dst)?;
            }
        }
    }
    Ok(())
}

fn write_verified(
    src: &Path,
    mut writer: File,
    meter: &mut dyn Meter,
    sync: bool,
) -> io::Result<Metadata> {
    let mut reader = File::open(src)?;
    let meta = reader.metadata()?;
    let mut buffer = vec![0u8; CHUNK];
    let mut written = 0u64;
    loop {
        keep_going(meter)?;
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read])?;
        written += read as u64;
        meter.advance(read as u64);
    }
    writer.flush()?;
    if let Ok(modified) = meta.modified() {
        writer.set_modified(modified)?;
    }
    platform::keep_mode(&writer, &meta)?;
    if written != meta.len() || writer.metadata()?.len() != written {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the copy came out a different size",
        ));
    }
    if sync {
        writer.sync_all()?;
    }
    Ok(meta)
}

pub(super) fn same_object(a: &Path, b: &Path) -> bool {
    let identity = |path: &Path| {
        let meta = fs::metadata(path).ok()?;
        qol_fs::file_identity(path, &meta)
    };
    match (identity(a), identity(b)) {
        (Some(left), Some(right)) => left.device == right.device && left.index == right.index,
        _ => matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(left), Ok(right)) if left == right
        ),
    }
}

pub(super) fn same_entry(a: &Path, b: &Path) -> bool {
    let plain =
        |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| !meta.file_type().is_symlink());
    plain(a) && plain(b) && same_object(a, b)
}

pub(super) fn same_link(a: &Path, b: &Path) -> bool {
    matches!((fs::read_link(a), fs::read_link(b)), (Ok(left), Ok(right)) if left == right)
}

pub(super) fn same_content(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) else {
        return false;
    };
    if !ma.is_file() || !mb.is_file() || ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (File::open(a), File::open(b)) else {
        return false;
    };
    let mut left = vec![0u8; CHUNK];
    let mut right = vec![0u8; CHUNK];
    loop {
        let Ok(read) = fa.read(&mut left) else {
            return false;
        };
        if read == 0 {
            return true;
        }
        if fb.read_exact(&mut right[..read]).is_err() || left[..read] != right[..read] {
            return false;
        }
    }
}

pub(super) fn remove_all(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

pub(super) fn remove_copied(copied: &[Copied]) -> io::Result<()> {
    for entry in copied.iter().rev() {
        if entry.folder {
            fs::remove_dir(&entry.path)?;
            continue;
        }
        let meta = fs::symlink_metadata(&entry.path)?;
        if meta.len() != entry.len || meta.modified().ok() != entry.modified {
            return Err(io::Error::other(
                "it changed while it was being copied, so it was left where it is",
            ));
        }
        fs::remove_file(&entry.path)?;
    }
    Ok(())
}
