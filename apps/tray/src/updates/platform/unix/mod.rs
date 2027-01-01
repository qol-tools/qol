use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) fn install_cli(source: &Path, target: &Path, built: SystemTime) -> Result<()> {
    let staged = stage(source, target)?;
    super::cli::date(&staged, built)?;
    super::cli::probe(&staged)?;
    std::fs::rename(&staged, target).context("Failed to replace the installed qol")
}

pub(super) fn stage(source: &Path, target: &Path) -> Result<tempfile::TempPath> {
    let parent = target
        .parent()
        .context("Update destination has no parent")?;
    let staged = tempfile::Builder::new()
        .prefix(".qol-tray-update-")
        .tempfile_in(parent)
        .context("Failed to create update staging file")?
        .into_temp_path();
    std::fs::copy(source, &staged).context("Failed to stage update")?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    Ok(staged)
}

pub(super) fn extract_tar_gz_entry(archive: &Path, name: &str, want_dir: bool) -> Result<PathBuf> {
    let tar_gz = std::fs::File::open(archive)?;
    let tar = flate2::read::GzDecoder::new(tar_gz);
    let mut reader = tar::Archive::new(tar);

    let extract_dir = archive.with_extension("extracted");
    qol_fs::recreate_private_dir(&extract_dir)?;
    for entry in reader.entries()? {
        let mut entry = entry?;
        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() && !entry_type.is_dir() {
            anyhow::bail!("update archive contains a link or special file");
        }
        let path = entry.path()?;
        if path.components().any(|component| {
            !matches!(
                component,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            anyhow::bail!("update archive contains an unsafe path");
        }
        if !entry.unpack_in(&extract_dir)? {
            anyhow::bail!("update archive entry escapes the extraction directory");
        }
    }

    for entry in walkdir::WalkDir::new(&extract_dir).max_depth(2) {
        let entry = entry?;
        if want_dir && entry.file_type().is_dir() && entry.file_name().to_string_lossy() == name {
            return Ok(entry.into_path());
        }
        if !want_dir && entry.file_type().is_file() && entry.file_name().to_string_lossy() == name {
            return Ok(entry.into_path());
        }
    }

    if want_dir {
        anyhow::bail!("Directory '{name}' not found in archive");
    }

    anyhow::bail!("Binary '{name}' not found in archive")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_working_command_replaces_the_installed_one_and_keeps_its_date() {
        let built = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let cases = [
            ("#!/bin/sh\nexit 0\n", true),
            ("#!/bin/sh\nexit 1\n", false),
        ];
        for (script, works) in cases {
            let folder = tempfile::tempdir().unwrap();
            let source = folder.path().join("download");
            let target = folder.path().join("bin/qol");
            std::fs::create_dir(target.parent().unwrap()).unwrap();
            std::fs::write(&source, script).unwrap();
            std::fs::write(&target, "old").unwrap();

            assert_eq!(
                install_cli(&source, &target, built).is_ok(),
                works,
                "{script}"
            );

            let installed = std::fs::read_to_string(&target).unwrap();
            assert_eq!(installed, if works { script } else { "old" });
            let metadata = std::fs::metadata(&target).unwrap();
            assert_eq!(metadata.modified().unwrap() == built, works, "{script}");
            let files = std::fs::read_dir(target.parent().unwrap()).unwrap().count();
            assert_eq!(files, 1, "{script}");
        }
    }

    fn create_test_tar_gz(dir: &Path, bundle_name: &str, binary_name: &str) -> PathBuf {
        let archive_path = dir.join("test.tar.gz");
        let buf = Vec::new();
        let encoder = flate2::write::GzEncoder::new(buf, flate2::Compression::fast());
        let mut tar = tar::Builder::new(encoder);

        let content = b"fake binary content";
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(
            &mut header,
            format!("{bundle_name}/{binary_name}"),
            &content[..],
        )
        .unwrap();

        let encoder = tar.into_inner().unwrap();
        let bytes = encoder.finish().unwrap();
        std::fs::write(&archive_path, bytes).unwrap();
        archive_path
    }

    fn create_test_tar_gz_dir(dir: &Path, bundle_name: &str, dir_name: &str) -> PathBuf {
        let archive_path = dir.join("dir-test.tar.gz");
        let buf = Vec::new();
        let encoder = flate2::write::GzEncoder::new(buf, flate2::Compression::fast());
        let mut tar = tar::Builder::new(encoder);

        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_mode(0o755);
        header.set_size(0);
        header.set_cksum();
        tar.append_data(
            &mut header,
            format!("{bundle_name}/{dir_name}/"),
            std::io::empty(),
        )
        .unwrap();

        let encoder = tar.into_inner().unwrap();
        let bytes = encoder.finish().unwrap();
        std::fs::write(&archive_path, bytes).unwrap();
        archive_path
    }

    fn create_symlink_tar_gz(dir: &Path) -> PathBuf {
        let archive_path = dir.join("symlink-test.tar.gz");
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_mode(0o777);
        header.set_size(0);
        header.set_link_name("/tmp/target").unwrap();
        header.set_cksum();
        tar.append_data(&mut header, "bundle/qol-tray", std::io::empty())
            .unwrap();
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        std::fs::write(&archive_path, bytes).unwrap();
        archive_path
    }

    #[test]
    fn extract_finds_binary_at_depth_one() {
        let dir = tempfile::tempdir().unwrap();
        let archive = create_test_tar_gz(dir.path(), "qol-tray-linux-x86_64", "qol-tray");
        let result = extract_tar_gz_entry(&archive, "qol-tray", false);
        assert!(result.is_ok(), "{}", result.unwrap_err());
        let path = result.unwrap();
        assert_eq!(path.file_name().unwrap(), "qol-tray");
        assert_eq!(std::fs::read(&path).unwrap(), b"fake binary content");
    }

    #[test]
    fn extract_fails_when_binary_missing() {
        let dir = tempfile::tempdir().unwrap();
        let archive = create_test_tar_gz(dir.path(), "bundle", "other-binary");
        let result = extract_tar_gz_entry(&archive, "qol-tray", false);
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("not found"));
    }

    #[test]
    fn extract_rejects_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let archive = create_symlink_tar_gz(dir.path());
        let error = extract_tar_gz_entry(&archive, "qol-tray", false).unwrap_err();
        assert!(error.to_string().contains("link or special"));
    }

    #[test]
    fn extract_finds_directory_at_depth_one() {
        let dir = tempfile::tempdir().unwrap();
        let archive = create_test_tar_gz_dir(dir.path(), "bundle", "QoL Tray.app");
        let result = extract_tar_gz_entry(&archive, "QoL Tray.app", true);
        assert!(result.is_ok(), "{}", result.unwrap_err());
        let path = result.unwrap();
        assert_eq!(path.file_name().unwrap(), "QoL Tray.app");
        assert!(path.is_dir());
    }
}
