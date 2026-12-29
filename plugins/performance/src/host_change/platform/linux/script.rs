use std::path::{Path, PathBuf};

use qol_host_fixes::elevation::PrivilegedExit;

use super::digest::sha256_hex;
use crate::host_change::{ChangeError, Undone};

pub(super) type Run<'a> = &'a dyn Fn(&str, &str, &[String]) -> anyhow::Result<()>;

const NO_DIVERT: i32 = 20;
const CHANGED: i32 = 21;
const NOT_WRITTEN: i32 = 22;
const EDITED: i32 = 23;
const DIVERT_FAILED: i32 = 24;

const TURN_ON_LABEL: &str = "qol-performance-turn-on";
const TURN_OFF_LABEL: &str = "qol-performance-turn-off";

const INSTALL_SCRIPT: &str = r#"set -eu
LC_ALL=C
export LC_ALL
launcher=$1
real=$2
content=$3
sum=$4
command -v dpkg-divert >/dev/null 2>&1 || exit 20
[ -f "$launcher" ] && [ ! -h "$launcher" ] || exit 21
[ ! -e "$real" ] && [ ! -h "$real" ] || exit 21
list=$(dpkg-divert --list "$launcher") || exit 21
[ -z "$list" ] || exit 21
diverted=0
tmp="$launcher.qol-$$"
rollback() {
    status=$?
    trap - EXIT
    if [ "$diverted" -eq 1 ]; then
        rm -f -- "$tmp" "$launcher"
        dpkg-divert --quiet --local --rename --remove "$launcher" || true
    fi
    exit "$status"
}
trap rollback EXIT
trap 'exit 1' HUP INT TERM
dpkg-divert --quiet --local --rename --divert "$real" --add "$launcher" || exit 24
diverted=1
printf '%s' "$content" > "$tmp"
chmod 0755 "$tmp"
mv -f -- "$tmp" "$launcher"
actual=$(sha256sum -- "$launcher" | cut -d' ' -f1)
[ "$actual" = "$sum" ] || exit 22
diverted=0
"#;

const REMOVE_SCRIPT: &str = r#"set -eu
LC_ALL=C
export LC_ALL
launcher=$1
real=$2
sum=$3
command -v dpkg-divert >/dev/null 2>&1 || exit 20
list=$(dpkg-divert --list "$launcher")
[ "$list" = "local diversion of $launcher to $real" ] || exit 21
backup=
if [ -e "$launcher" ] || [ -h "$launcher" ]; then
    [ -f "$launcher" ] && [ ! -h "$launcher" ] || exit 23
    actual=$(sha256sum -- "$launcher" | cut -d' ' -f1)
    [ "$actual" = "$sum" ] || exit 23
    backup="$launcher.qol-undo-$$"
    mv -- "$launcher" "$backup"
fi
if ! dpkg-divert --quiet --local --rename --remove "$launcher"; then
    if [ -n "$backup" ]; then
        mv -f -- "$backup" "$launcher"
    fi
    exit 24
fi
if [ ! -e "$launcher" ]; then
    if [ -n "$backup" ]; then
        mv -f -- "$backup" "$launcher"
    fi
    exit 22
fi
if [ -n "$backup" ]; then
    rm -f -- "$backup"
fi
"#;

pub(super) fn real_path(launcher: &Path) -> PathBuf {
    let mut real = launcher.as_os_str().to_owned();
    real.push(".qol-real");
    PathBuf::from(real)
}

pub(super) fn install(run: Run<'_>, launcher: &Path, wrapper: &str) -> Result<(), ChangeError> {
    let args = [
        launcher.display().to_string(),
        real_path(launcher).display().to_string(),
        wrapper.to_string(),
        sha256_hex(&[wrapper.as_bytes()]),
    ];
    run(TURN_ON_LABEL, INSTALL_SCRIPT, &args).map_err(|error| {
        match exit_code(error) {
        Err(error) => error,
        Ok(NO_DIVERT) => ChangeError::Unavailable(
            "This computer has no dpkg, so qol cannot move the launcher aside safely.".to_string(),
        ),
        Ok(CHANGED) => changed(),
        Ok(NOT_WRITTEN) => ChangeError::Failed(
            "The starter script did not check out after it was written, so everything was put back."
                .to_string(),
        ),
        Ok(DIVERT_FAILED) => ChangeError::Failed(
            "The system would not move the launcher aside. Nothing was changed.".to_string(),
        ),
        Ok(code) => unexpected(code),
    }
    })
}

pub(super) fn remove(
    run: Run<'_>,
    launcher: &Path,
    wrapper_sha: &str,
) -> Result<Undone<PathBuf>, ChangeError> {
    let args = [
        launcher.display().to_string(),
        real_path(launcher).display().to_string(),
        wrapper_sha.to_string(),
    ];
    match run(TURN_OFF_LABEL, REMOVE_SCRIPT, &args) {
        Ok(()) => Ok(Undone::Restored(launcher.to_path_buf())),
        Err(error) => match exit_code(error) {
            Err(error) => Err(error),
            Ok(EDITED) => Ok(Undone::LeftUserChange(format!(
                "The starter script at {} was changed after qol wrote it, so it was left as it is.",
                launcher.display()
            ))),
            Ok(CHANGED) => Err(changed()),
            Ok(NO_DIVERT) => Err(ChangeError::Unavailable(
                "This computer has no dpkg, so qol cannot move the launcher back.".to_string(),
            )),
            Ok(NOT_WRITTEN) => Err(ChangeError::Failed(
                "The real launcher did not come back, so the starter script was kept.".to_string(),
            )),
            Ok(DIVERT_FAILED) => Err(ChangeError::Failed(
                "The system would not move the launcher back. Nothing was changed.".to_string(),
            )),
            Ok(code) => Err(unexpected(code)),
        },
    }
}

fn exit_code(error: anyhow::Error) -> Result<i32, ChangeError> {
    let Some(exit) = error.downcast_ref::<PrivilegedExit>() else {
        return Err(unfinished(format!("{error:#}")));
    };
    if exit.dismissed() {
        return Err(ChangeError::Dismissed);
    }
    if exit.not_authorized() {
        return Err(ChangeError::Refused(
            "The password was not accepted, so nothing was changed.".to_string(),
        ));
    }
    exit.code().ok_or_else(|| unfinished(exit))
}

fn changed() -> ChangeError {
    ChangeError::Refused(
        "The launcher changed since qol looked at it, so nothing was touched. Try again."
            .to_string(),
    )
}

fn unexpected(code: i32) -> ChangeError {
    log::warn!("the system change stopped with code {code}");
    ChangeError::Failed("The system change did not finish. Nothing was kept.".to_string())
}

fn unfinished(error: impl std::fmt::Display) -> ChangeError {
    log::warn!("the system change did not finish: {error}");
    ChangeError::Failed("The system change did not finish. Try again.".to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus};

    use tempfile::TempDir;

    use super::*;

    const STUB: &str = r#"#!/bin/sh
dir=$(dirname "$0")
db="$dir/diversions"
action=
divert=
file=
while [ $# -gt 0 ]; do
    case "$1" in
        --add) action=add ;;
        --remove) action=remove ;;
        --list) action=list ;;
        --divert) shift; divert=$1 ;;
        --*) ;;
        *) file=$1 ;;
    esac
    shift
done
case "$action" in
    list)
        if [ -f "$db" ]; then
            line=$(cat "$db")
            case "$line" in
                "local diversion of $file to "*) echo "$line" ;;
            esac
        fi
        ;;
    add)
        mv "$file" "$divert"
        echo "local diversion of $file to $divert" > "$db"
        ;;
    remove)
        [ ! -f "$dir/fail-remove" ] || exit 2
        [ ! -f "$dir/skip-restore" ] || exit 0
        [ ! -e "$file" ] || exit 2
        line=$(cat "$db")
        mv "${line##* to }" "$file"
        rm -f "$db"
        ;;
esac
exit 0
"#;

    struct Rig {
        dir: TempDir,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let stub = dir.path().join("bin");
            fs::create_dir(&stub).unwrap();
            fs::write(stub.join("dpkg-divert"), STUB).unwrap();
            fs::set_permissions(stub.join("dpkg-divert"), fs::Permissions::from_mode(0o755))
                .unwrap();
            fs::write(dir.path().join("discord"), "original\n").unwrap();
            Self { dir }
        }

        fn launcher(&self) -> PathBuf {
            self.dir.path().join("discord")
        }

        fn run(&self, label: &str, script: &str, args: &[String]) -> anyhow::Result<()> {
            let path = format!(
                "{}:{}",
                self.dir.path().join("bin").display(),
                std::env::var("PATH").unwrap_or_default()
            );
            let status = Command::new("sh")
                .arg("-c")
                .arg(script)
                .arg(label)
                .args(args)
                .env("PATH", path)
                .status()?;
            PrivilegedExit::check(status)
        }
    }

    fn wrapper() -> String {
        "#!/bin/sh\nexec /usr/bin/true\n".to_string()
    }

    #[test]
    fn turning_on_moves_the_launcher_aside_and_turning_off_puts_it_back() {
        let rig = Rig::new();
        let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
        let launcher = rig.launcher();
        let real = real_path(&launcher);

        install(&run, &launcher, &wrapper()).unwrap();
        assert_eq!(fs::read_to_string(&launcher).unwrap(), wrapper());
        assert_eq!(fs::read_to_string(&real).unwrap(), "original\n");
        let mode = fs::metadata(&launcher).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);

        let sum = sha256_hex(&[wrapper().as_bytes()]);
        assert_eq!(
            remove(&run, &launcher, &sum),
            Ok(Undone::Restored(launcher.clone()))
        );
        assert_eq!(fs::read_to_string(&launcher).unwrap(), "original\n");
        assert!(!real.exists());
    }

    #[test]
    fn a_failed_remove_keeps_the_starter_and_can_be_retried() {
        for failure in ["fail-remove", "skip-restore"] {
            let rig = Rig::new();
            let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
            let launcher = rig.launcher();
            let marker = rig.dir.path().join("bin").join(failure);
            install(&run, &launcher, &wrapper()).unwrap();
            let sum = sha256_hex(&[wrapper().as_bytes()]);
            fs::write(&marker, "").unwrap();
            assert!(matches!(
                remove(&run, &launcher, &sum),
                Err(ChangeError::Failed(_))
            ));
            assert_eq!(fs::read_to_string(&launcher).unwrap(), wrapper());
            assert_eq!(
                fs::read_to_string(real_path(&launcher)).unwrap(),
                "original\n"
            );
            fs::remove_file(marker).unwrap();
            assert_eq!(
                remove(&run, &launcher, &sum),
                Ok(Undone::Restored(launcher.clone()))
            );
        }
    }

    #[test]
    fn turning_on_twice_is_refused_and_leaves_the_first_change_alone() {
        let rig = Rig::new();
        let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
        let launcher = rig.launcher();
        install(&run, &launcher, &wrapper()).unwrap();
        let second = install(&run, &launcher, &wrapper());
        assert!(matches!(second, Err(ChangeError::Refused(_))), "{second:?}");
        assert_eq!(fs::read_to_string(&launcher).unwrap(), wrapper());
    }

    #[test]
    fn a_starter_that_was_edited_is_left_in_place() {
        let rig = Rig::new();
        let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
        let launcher = rig.launcher();
        install(&run, &launcher, &wrapper()).unwrap();
        fs::write(&launcher, "mine\n").unwrap();
        let sum = sha256_hex(&[wrapper().as_bytes()]);
        let undone = remove(&run, &launcher, &sum).unwrap();
        assert!(matches!(undone, Undone::LeftUserChange(_)), "{undone:?}");
        assert_eq!(fs::read_to_string(&launcher).unwrap(), "mine\n");
        assert!(real_path(&launcher).exists());
    }

    #[test]
    fn a_starter_that_vanished_is_replaced_by_the_real_launcher() {
        let rig = Rig::new();
        let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
        let launcher = rig.launcher();
        install(&run, &launcher, &wrapper()).unwrap();
        fs::remove_file(&launcher).unwrap();
        assert_eq!(
            remove(&run, &launcher, ""),
            Ok(Undone::Restored(launcher.clone()))
        );
        assert_eq!(fs::read_to_string(&launcher).unwrap(), "original\n");
    }

    #[test]
    fn a_failed_write_puts_the_launcher_back() {
        let rig = Rig::new();
        let run = |l: &str, s: &str, a: &[String]| rig.run(l, s, a);
        let launcher = rig.launcher();
        let args = [
            launcher.display().to_string(),
            real_path(&launcher).display().to_string(),
            wrapper(),
            "0".repeat(64),
        ];
        let error = run(TURN_ON_LABEL, INSTALL_SCRIPT, &args).unwrap_err();
        assert_eq!(exit_code(error), Ok(NOT_WRITTEN));
        assert_eq!(fs::read_to_string(&launcher).unwrap(), "original\n");
        assert!(!real_path(&launcher).exists());
    }

    #[test]
    fn exit_statuses_become_plain_errors() {
        let failing = |code: i32| -> anyhow::Error {
            PrivilegedExit::check(ExitStatus::from_raw(code << 8)).unwrap_err()
        };
        assert_eq!(exit_code(failing(126)), Err(ChangeError::Dismissed));
        assert!(matches!(
            exit_code(failing(127)),
            Err(ChangeError::Refused(_))
        ));
        assert_eq!(exit_code(failing(21)), Ok(21));
        assert!(matches!(
            exit_code(anyhow::anyhow!("pkexec is missing")),
            Err(ChangeError::Failed(_))
        ));
        let run = |_: &str, _: &str, _: &[String]| -> anyhow::Result<()> { Err(failing(99)) };
        let error = install(&run, Path::new("/usr/bin/app"), "x").unwrap_err();
        assert!(matches!(error, ChangeError::Failed(_)));
        let run = |_: &str, _: &str, _: &[String]| -> anyhow::Result<()> { Err(failing(126)) };
        assert_eq!(
            remove(&run, Path::new("/usr/bin/app"), "x"),
            Err(ChangeError::Dismissed)
        );
    }
}
