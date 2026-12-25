use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::installation;

const INSTALL_LIMIT: Duration = Duration::from_secs(10 * 60);
const INSTALL_SCRIPT: &str = include_str!("install-package.sh");

pub(super) fn install(
    package: &Path,
    digest: &str,
    target: &Path,
    version: Option<&str>,
) -> Result<()> {
    let binary = unpacked_binary(package, target)?;
    installation::verify(&binary, version)?;
    let args = script_args(package, digest)?;
    qol_host_fixes::elevation::run_privileged_long(
        qol_conventions::artifact::TRAY_PACKAGE_NAME,
        INSTALL_SCRIPT,
        &args,
        INSTALL_LIMIT,
    )
    .context("the package could not be installed")?;
    verify_installed(target, version)?;
    log::info!("[self-update] installed the verified package");
    Ok(())
}

fn verify_installed(target: &Path, version: Option<&str>) -> Result<()> {
    installation::verify(target, version).context(crate::updates::InstalledButFailing)
}

fn unpacked_binary(package: &Path, target: &Path) -> Result<PathBuf> {
    let unpacked = package.with_extension("unpacked");
    let output = Command::new("dpkg-deb")
        .arg("--extract")
        .args([package, unpacked.as_path()])
        .stdin(Stdio::null())
        .output()
        .context("Could not run dpkg-deb")?;
    if !output.status.success() {
        bail!(
            "dpkg-deb could not unpack the update ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let relative = target
        .strip_prefix("/")
        .context("the installed tray has no absolute path")?;
    Ok(unpacked.join(relative))
}

fn script_args(package: &Path, digest: &str) -> Result<Vec<String>> {
    let sha256 = digest
        .strip_prefix("sha256:")
        .context("the update has no sha256 digest")?;
    let package = package
        .to_str()
        .context("the update's path is not readable text")?;
    Ok(vec![package.to_string(), sha256.to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;

    struct Run {
        succeeded: bool,
        output: String,
        installed: Option<String>,
        left_behind: usize,
    }

    fn run(package: &[u8], digest: &str, apt_exit: i32) -> Run {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let temp = dir.path().join("temp");
        std::fs::create_dir(&bin).unwrap();
        std::fs::create_dir(&temp).unwrap();
        let record = dir.path().join("record");
        let apt = bin.join("apt-get");
        std::fs::write(
            &apt,
            format!(
                "#!/bin/sh\nfor last; do :; done\necho \"$*\" > '{0}'\ncat \"$last\" >> '{0}'\nexit {apt_exit}\n",
                record.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&apt, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.path().join("update.deb");
        std::fs::write(&file, package).unwrap();
        let output = Command::new("/bin/sh")
            .args(["-c", INSTALL_SCRIPT, "qol-tray"])
            .args(script_args(&file, digest).unwrap())
            .env("TMPDIR", &temp)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        Run {
            succeeded: output.status.success(),
            output: String::from_utf8_lossy(&output.stdout).into_owned(),
            installed: std::fs::read_to_string(&record).ok(),
            left_behind: std::fs::read_dir(&temp).unwrap().count(),
        }
    }

    fn digest(bytes: &[u8]) -> String {
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    #[test]
    fn root_installs_only_the_exact_package_that_was_verified() {
        let good = run(b"package", &digest(b"package"), 0);
        assert!(good.succeeded, "{}", good.output);
        let installed = good.installed.unwrap();
        assert!(installed.starts_with("install "), "{installed}");
        assert!(installed.contains("--no-remove"), "{installed}");
        assert!(installed.ends_with("package"), "{installed}");
        assert_eq!(good.left_behind, 0);

        let swapped = run(b"something else", &digest(b"package"), 0);
        assert!(!swapped.succeeded);
        assert_eq!(swapped.installed, None);
        assert!(swapped.output.contains("changed"), "{}", swapped.output);
        assert_eq!(swapped.left_behind, 0);

        let refused = run(b"package", &digest(b"package"), 100);
        assert!(!refused.succeeded);
        assert_eq!(refused.left_behind, 0);
    }

    #[test]
    fn a_package_without_a_sha256_digest_never_reaches_root() {
        assert!(script_args(Path::new("/tmp/update.deb"), "md5:00").is_err());
    }

    #[test]
    fn a_broken_package_is_refused_before_the_password_window() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("update.deb");
        std::fs::write(&file, b"not a package").unwrap();
        assert!(unpacked_binary(&file, Path::new("/usr/bin/qol-tray")).is_err());
    }

    #[test]
    fn a_failing_tray_after_the_install_is_not_reported_as_kept() {
        let dir = tempfile::tempdir().unwrap();
        let installed = dir.path().join("qol-tray");
        std::fs::write(&installed, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
        let error = verify_installed(&installed, Some("1.2.3")).unwrap_err();
        for error in [
            error,
            anyhow::Error::from(crate::updates::IncompatibleUpdate)
                .context(crate::updates::InstalledButFailing),
        ] {
            assert_eq!(
                crate::updates::plain_update_failure(&error),
                crate::updates::InstalledButFailing.to_string()
            );
        }
    }
}
