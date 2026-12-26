use anyhow::{bail, Context, Result};
use qol_host_fixes::elevation::{run_privileged_long, StillRunning};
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
    let verify = |binary: &Path| installation::verify(binary, version);
    install_with(package, digest, target, verify, |args| {
        run_privileged_long(
            qol_conventions::artifact::TRAY_PACKAGE_NAME,
            INSTALL_SCRIPT,
            args,
            INSTALL_LIMIT,
        )
    })
}

fn install_with(
    package: &Path,
    digest: &str,
    target: &Path,
    verify: impl Fn(&Path) -> Result<()>,
    run_as_root: impl FnOnce(&[String]) -> Result<()>,
) -> Result<()> {
    verify(&unpacked_binary(package, target)?)?;
    let args = script_args(package, digest)?;
    let Err(error) = run_as_root(&args) else {
        verify(target).context(crate::updates::InstalledButFailing)?;
        log::info!("[self-update] installed the verified package");
        return Ok(());
    };
    if error.is::<StillRunning>() || verify(target).is_err() {
        return Err(error.context("the package could not be installed"));
    }
    log::warn!("[self-update] the package is installed, though its installer failed: {error:#}");
    Ok(())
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
    use crate::updates::{IncompatibleUpdate, InstalledButFailing};
    use qol_host_fixes::elevation::PromptTimedOut;
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;

    struct Run {
        succeeded: bool,
        output: String,
        temp: PathBuf,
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
                "#!/bin/sh\nfor last; do :; done\necho \"$*\" > '{0}'\ncat \"$last\" >> '{0}'\necho working\necho 'E: apt is locked' >&2\nexit {apt_exit}\n",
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
            temp,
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
        let (command, content) = installed.split_once('\n').unwrap();
        assert_eq!(content, "package");
        let file = Path::new(command.rsplit(' ').next().unwrap());
        assert!(file.starts_with(&good.temp), "{command}");
        assert_eq!(file.file_name().unwrap(), "qol-tray.deb", "{command}");
        assert_eq!(good.output, "", "a closed output must not stop apt");
        assert_eq!(good.left_behind, 0);

        let swapped = run(b"something else", &digest(b"package"), 0);
        assert!(!swapped.succeeded);
        assert_eq!(swapped.installed, None);
        assert!(swapped.output.contains("changed"), "{}", swapped.output);
        assert_eq!(swapped.left_behind, 0);

        let refused = run(b"package", &digest(b"package"), 100);
        assert!(!refused.succeeded);
        assert!(
            refused.output.ends_with("E: apt is locked\n"),
            "{}",
            refused.output
        );
        assert_eq!(refused.left_behind, 0);
    }

    #[test]
    fn a_package_without_a_sha256_digest_never_reaches_root() {
        assert!(script_args(Path::new("/tmp/update.deb"), "md5:00").is_err());
    }

    fn package(dir: &Path) -> PathBuf {
        let root = dir.join("root");
        std::fs::create_dir_all(root.join("DEBIAN")).unwrap();
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::write(root.join("usr/bin/qol-tray"), "new").unwrap();
        std::fs::write(
            root.join("DEBIAN/control"),
            "Package: qol-tray\nVersion: 1.2.3\nArchitecture: all\nMaintainer: qol\nDescription: test\n",
        )
        .unwrap();
        let file = dir.join("update.deb");
        let built = Command::new("dpkg-deb")
            .args(["--root-owner-group", "--build"])
            .args([&root, &file])
            .output()
            .unwrap();
        assert!(built.status.success(), "{built:?}");
        file
    }

    #[test]
    fn a_refused_download_never_opens_the_password_window() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.deb");
        std::fs::write(&broken, b"not a package").unwrap();
        for file in [broken, package(dir.path())] {
            let refused = install_with(
                &file,
                &digest(b"package"),
                Path::new("/usr/bin/qol-tray"),
                |binary| {
                    assert_eq!(std::fs::read(binary).unwrap(), b"new");
                    Err(IncompatibleUpdate.into())
                },
                |_| panic!("the password window opened for {}", file.display()),
            );
            assert!(refused.is_err(), "{}", file.display());
        }
    }

    #[test]
    fn what_is_installed_decides_the_outcome_once_root_was_asked() {
        let kept = "The password window was not answered, so your current version was kept";
        let failing = InstalledButFailing.to_string();
        type Outcome = fn() -> Result<()>;
        let cases: [(Outcome, Outcome, Option<&str>); 6] = [
            (|| Ok(()), || Ok(()), None),
            (|| Ok(()), || Err(IncompatibleUpdate.into()), Some(&failing)),
            (|| Ok(()), || bail!("another version"), Some(&failing)),
            (|| bail!("a later step failed"), || Ok(()), None),
            (
                || Err(PromptTimedOut.into()),
                || bail!("another version"),
                Some(kept),
            ),
            (
                || {
                    Err(StillRunning {
                        limit: INSTALL_LIMIT,
                    }
                    .into())
                },
                || Ok(()),
                Some(crate::updates::UPDATE_UNFINISHED),
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        let file = package(dir.path());
        let target = Path::new("/usr/bin/qol-tray");
        for (index, (as_root, installed, message)) in cases.into_iter().enumerate() {
            let result = install_with(
                &file,
                &digest(b"package"),
                target,
                |binary| {
                    if binary == target {
                        installed()
                    } else {
                        Ok(())
                    }
                },
                |_| as_root(),
            );
            let said = result
                .err()
                .map(|error| crate::updates::plain_update_failure(&error));
            assert_eq!(said.as_deref(), message, "case {index}");
        }
    }
}
