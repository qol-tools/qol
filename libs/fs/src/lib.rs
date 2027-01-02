mod file_uri;
mod platform;

pub use file_uri::{file_uri, file_uri_bytes};
pub use platform::{file_identity, rename_noreplace};

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use tempfile::Builder;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub device: u64,
    pub index: u128,
    pub links: u64,
}

pub fn is_lowercase_sha256_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub fn atomic_write(path: &Path, content: &[u8]) -> io::Result<()> {
    atomic_write_inner(path, content, false, false, None)
}

pub fn atomic_write_durable(path: &Path, content: &[u8]) -> io::Result<()> {
    atomic_write_inner(path, content, true, false, None)
}

pub fn atomic_write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    atomic_write_inner(path, content, true, true, None)
}

pub fn atomic_write_durable_mode(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    atomic_write_inner(path, content, true, false, Some(mode))
}

pub fn sync_directory(path: &Path) -> io::Result<()> {
    platform::sync_parent(path)
}

#[cfg(unix)]
pub fn sync_directory_fd(dir: &std::fs::File) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    let result = unsafe { libc::fsync(dir.as_raw_fd()) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::EINVAL) || error.raw_os_error() == Some(libc::EROFS) {
        return Ok(());
    }
    Err(error)
}

#[cfg(not(unix))]
pub fn sync_directory_fd(_dir: &std::fs::File) -> io::Result<()> {
    Ok(())
}

pub fn prepare_file_removal(path: &Path) -> io::Result<()> {
    platform::prepare_file_removal(path)
}

pub fn create_private_dir(path: &Path) -> io::Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() || !metadata.file_type().is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private directory path is not a directory",
            ));
        }
    }
    fs::create_dir_all(path)?;
    platform::set_private_dir(path)
}

pub fn ensure_private_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private file path is a symlink",
        ));
    }
    platform::ensure_private_file(path, &metadata)
}

pub fn recreate_private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private directory path is a symlink",
            ));
        }
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "private directory path is not a directory",
            ));
        }
        Ok(_) => fs::remove_dir_all(path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    create_private_dir(path)
}

pub fn copy_dir_all(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = destination.join(entry.file_name());
        if kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing to copy symlink {}", entry.path().display()),
            ));
        }
        if kind.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

pub fn move_file(source: &Path, destination: &Path) -> io::Result<()> {
    match fs::rename(source, destination) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            copy_then_remove(source, destination)
        }
        result => result,
    }
}

fn atomic_write_inner(
    path: &Path,
    content: &[u8],
    durable: bool,
    private: bool,
    mode: Option<u32>,
) -> io::Result<()> {
    let parent = parent_dir(path);
    fs::create_dir_all(parent)?;
    let prefix = temp_prefix(path);
    let mut temp = Builder::new()
        .prefix(&prefix)
        .suffix(".tmp")
        .tempfile_in(parent)?;
    if let Some(mode) = mode {
        platform::set_mode(temp.as_file(), mode)?;
    } else if private {
        platform::set_private(temp.as_file())?;
    } else {
        preserve_permissions(path, temp.as_file())?;
    }
    temp.as_file_mut().write_all(content)?;
    if durable {
        temp.as_file().sync_all()?;
    }
    let staged = temp.into_temp_path().keep().map_err(|error| error.error)?;
    if let Err(error) = fs::rename(&staged, path) {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    if durable {
        platform::sync_parent(parent)?;
    }
    Ok(())
}

fn copy_then_remove(source: &Path, destination: &Path) -> io::Result<()> {
    let staged = Builder::new()
        .prefix(&temp_prefix(destination))
        .suffix(".tmp")
        .tempfile_in(parent_dir(destination))?
        .into_temp_path();
    fs::copy(source, &staged)?;
    staged.persist(destination).map_err(|error| error.error)?;
    let _ = fs::remove_file(source);
    Ok(())
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn temp_prefix(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let name = name.chars().take(32).collect::<String>();
    format!(".{name}.")
}

fn preserve_permissions(path: &Path, file: &fs::File) -> io::Result<()> {
    let permissions = match fs::metadata(path) {
        Ok(metadata) => metadata.permissions(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    file.set_permissions(permissions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn copy_dir_all_copies_nested_files_and_refuses_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir_all(source.join("inner")).unwrap();
        fs::write(source.join("top.json"), "1").unwrap();
        fs::write(source.join("inner/deep.json"), "2").unwrap();
        let destination = temp.path().join("destination");
        copy_dir_all(&source, &destination).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("top.json")).unwrap(),
            "1"
        );
        assert_eq!(
            fs::read_to_string(destination.join("inner/deep.json")).unwrap(),
            "2"
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(source.join("top.json"), source.join("link")).unwrap();
            let refused = copy_dir_all(&source, &temp.path().join("again")).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn rename_noreplace_moves_onto_a_free_name() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("from");
        let to = temp.path().join("to");
        fs::write(&from, "x").unwrap();

        rename_noreplace(&from, &to).unwrap();

        assert!(!from.exists());
        assert_eq!(fs::read_to_string(&to).unwrap(), "x");
    }

    #[test]
    fn rename_noreplace_refuses_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("from");
        let to = temp.path().join("to");
        fs::write(&from, "incoming").unwrap();
        fs::write(&to, "existing").unwrap();

        let refused = rename_noreplace(&from, &to).unwrap_err();

        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&from).unwrap(), "incoming");
        assert_eq!(fs::read_to_string(&to).unwrap(), "existing");
    }

    #[test]
    fn rename_noreplace_refuses_an_existing_directory() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("from");
        let to = temp.path().join("to");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("incoming"), "incoming").unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(to.join("existing"), "existing").unwrap();

        let refused = rename_noreplace(&from, &to).unwrap_err();

        assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read_to_string(from.join("incoming")).unwrap(),
            "incoming"
        );
        assert_eq!(fs::read_to_string(to.join("existing")).unwrap(), "existing");
        assert!(!to.join("incoming").exists());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn hard_links_share_one_identity_and_count_every_link() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original");
        let link = temp.path().join("link");
        let other = temp.path().join("other");
        fs::write(&original, "x").unwrap();
        fs::hard_link(&original, &link).unwrap();
        fs::write(&other, "x").unwrap();
        let identity = |path: &Path| {
            file_identity(path, &fs::symlink_metadata(path).unwrap()).expect("identity")
        };

        assert_eq!(identity(&original), identity(&link));
        assert_eq!(identity(&original).links, 2);
        assert_ne!(identity(&original).index, identity(&other).index);
        assert_eq!(identity(&other).links, 1);
    }

    #[test]
    fn atomic_write_creates_parents_and_writes_exact_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/state.json");

        atomic_write(&path, b"new content").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new content");
        assert!(temp_files(path.parent().unwrap(), "state.json").is_empty());
    }

    #[test]
    fn atomic_write_replaces_existing_content_without_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        fs::write(&path, b"old content").unwrap();

        atomic_write(&path, b"new content").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"new content");
        assert!(temp_files(dir.path(), "state.json").is_empty());
    }

    #[test]
    fn atomic_write_publishes_long_filenames_without_leftovers() {
        let names = [
            format!("{}-1790784000.json", "x".repeat(230)),
            "x".repeat(255),
            format!("{}.json", "界".repeat(80)),
            format!("{}.json", "𐍈".repeat(60)),
        ];
        for name in names {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(&name);
            for payload in [b"initial".as_slice(), b"replacement".as_slice()] {
                atomic_write(&path, payload).unwrap_or_else(|error| {
                    panic!("failed to publish {}-byte filename: {error}", name.len())
                });
                assert_eq!(fs::read(&path).unwrap(), payload, "filename: {name}");
                let entries = fs::read_dir(dir.path())
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .collect::<Vec<_>>();
                assert_eq!(
                    entries.as_slice(),
                    std::slice::from_ref(&path),
                    "filename: {name}"
                );
            }
        }
    }

    #[test]
    fn atomic_write_durable_writes_exact_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/state.json");

        atomic_write_durable(&path, b"durable content").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"durable content");
        assert!(temp_files(path.parent().unwrap(), "state.json").is_empty());
    }

    #[test]
    fn atomic_write_private_replaces_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        atomic_write_private(&path, b"secret").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"secret");
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_durable_mode_publishes_the_explicit_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");

        atomic_write_durable_mode(&path, b"payload", 0o644).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        assert_eq!(fs::read(&path).unwrap(), b"payload");
        assert!(temp_files(dir.path(), "policy.json").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_private_uses_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");

        atomic_write_private(&path, b"secret").unwrap();

        let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn private_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("private");

        create_private_dir(&path).unwrap();

        let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn ensure_private_file_tightens_a_wide_mode_and_refuses_a_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let wide = dir.path().join("wide");
        fs::write(&wide, b"x").unwrap();
        fs::set_permissions(&wide, fs::Permissions::from_mode(0o644)).unwrap();
        ensure_private_file(&wide).unwrap();
        assert_eq!(
            fs::metadata(&wide).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let tight = dir.path().join("tight");
        fs::write(&tight, b"x").unwrap();
        fs::set_permissions(&tight, fs::Permissions::from_mode(0o600)).unwrap();
        ensure_private_file(&tight).unwrap();
        assert_eq!(
            fs::metadata(&tight).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let target = dir.path().join("target");
        let link = dir.path().join("link");
        fs::write(&target, b"x").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&target, &link).unwrap();
        let error = ensure_private_file(&link).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }

    #[test]
    fn prepared_read_only_file_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload");
        fs::write(&path, b"payload").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();

        prepare_file_removal(&path).unwrap();
        fs::remove_file(&path).unwrap();

        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn recreate_private_directory_rejects_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let link = dir.path().join("link");
        fs::create_dir(&target).unwrap();
        symlink(&target, &link).unwrap();

        let error = recreate_private_dir(&link).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(target.is_dir());
    }

    #[test]
    fn directory_sync_is_cross_platform() {
        let dir = tempfile::tempdir().unwrap();

        sync_directory(dir.path()).unwrap();
    }

    #[test]
    fn failed_persist_removes_the_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("occupied");
        fs::create_dir(&path).unwrap();

        assert!(atomic_write(&path, b"content").is_err());

        assert!(path.is_dir());
        assert!(temp_files(dir.path(), "occupied").is_empty());
    }

    #[test]
    fn concurrent_writers_never_publish_partial_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = Arc::new(dir.path().join("state.json"));
        let payloads = (0..16)
            .map(|index| format!("payload-{index}-{}", "x".repeat(index * 64)))
            .collect::<Vec<_>>();
        let barrier = Arc::new(Barrier::new(payloads.len()));
        let writers = payloads
            .iter()
            .cloned()
            .map(|payload| {
                let path = Arc::clone(&path);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    atomic_write(&path, payload.as_bytes()).unwrap();
                })
            })
            .collect::<Vec<_>>();

        for writer in writers {
            writer.join().unwrap();
        }

        let published = fs::read_to_string(path.as_ref()).unwrap();
        assert!(
            payloads.contains(&published),
            "partial content: {published:?}"
        );
        assert!(temp_files(dir.path(), "state.json").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn replacement_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        atomic_write(&path, b"new").unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    #[test]
    fn a_move_across_filesystems_copies_through_a_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old/state.json");
        let destination = dir.path().join("new/state.json");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&source, "ranking").unwrap();

        copy_then_remove(&source, &destination).unwrap();

        assert_eq!(fs::read_to_string(&destination).unwrap(), "ranking");
        assert!(!source.exists());
        assert!(temp_files(destination.parent().unwrap(), "state.json").is_empty());
    }

    #[test]
    fn a_failed_copy_leaves_no_destination_and_keeps_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("old");
        let destination = dir.path().join("new/state.json");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();

        copy_then_remove(&source, &destination).unwrap_err();

        assert!(!destination.exists());
        assert!(source.exists());
        assert!(temp_files(destination.parent().unwrap(), "state.json").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_source_that_cannot_be_removed_still_completes_the_move() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("old");
        let source = locked.join("state.json");
        let destination = dir.path().join("new/state.json");
        fs::create_dir_all(&locked).unwrap();
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&source, "ranking").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

        let moved = copy_then_remove(&source, &destination);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

        moved.unwrap();
        assert_eq!(fs::read_to_string(&destination).unwrap(), "ranking");
    }

    fn temp_files(parent: &Path, target_name: &str) -> Vec<std::path::PathBuf> {
        let prefix = format!(".{target_name}.");
        fs::read_dir(parent)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(&prefix) && name.ends_with(".tmp")
            })
            .map(|entry| entry.path())
            .collect()
    }
}
