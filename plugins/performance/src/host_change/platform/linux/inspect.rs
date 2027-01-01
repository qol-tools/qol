use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::apps::AppRow;

use super::dpkg::{self, Diversion};
use super::mount::read_only;
use super::script::real_path;
use super::wrapper;

const GENERAL_LAUNCHERS: [&str; 30] = [
    "sh",
    "bash",
    "dash",
    "zsh",
    "fish",
    "ksh",
    "csh",
    "tcsh",
    "env",
    "sudo",
    "su",
    "doas",
    "pkexec",
    "runuser",
    "setpriv",
    "nohup",
    "nice",
    "timeout",
    "xargs",
    "flatpak",
    "snap",
    "firejail",
    "bwrap",
    "python3",
    "perl",
    "ruby",
    "node",
    "java",
    "xdg-open",
    "systemd-run",
];
const RAISED_RIGHTS: u32 = 0o6000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Inspection {
    Off(PathBuf),
    Ours(PathBuf, Standing),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Standing {
    Intact(String),
    Drifted(Drift),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Drift {
    WrapperEdited,
    WrapperMissing,
    RealMissing,
}

impl Drift {
    pub(super) fn text(self, app: &AppRow, launcher: &Path) -> String {
        match self {
            Self::WrapperEdited => format!(
                "The starter script for {} at {} was changed after qol wrote it.",
                app.name,
                launcher.display()
            ),
            Self::WrapperMissing => format!(
                "The starter script for {} is gone from {}.",
                app.name,
                launcher.display()
            ),
            Self::RealMissing => format!(
                "The real {} launcher that qol moved aside is missing from {}.",
                app.name,
                real_path(launcher).display()
            ),
        }
    }
}

pub(super) fn inspect(app: &AppRow) -> Inspection {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let Some(launcher) = launcher_of(&app.command, &path, home.as_deref()) else {
        return Inspection::Unavailable(format!(
            "{} is not installed in a system folder.",
            app.name
        ));
    };
    let text = launcher.display().to_string();
    let real = real_path(&launcher);
    match dpkg::diversion(&text, &real.display().to_string()) {
        Err(why) => Inspection::Unavailable(why),
        Ok(Diversion::Ours) => {
            let standing = standing(&launcher, &real);
            Inspection::Ours(launcher, standing)
        }
        Ok(Diversion::Other) => Inspection::Unavailable(format!(
            "Another tool already moved {text} aside, so qol will not touch it."
        )),
        Ok(Diversion::None) => untouched(launcher, &text, &real),
    }
}

fn untouched(launcher: PathBuf, text: &str, real: &Path) -> Inspection {
    if general_launcher(&launcher) {
        return Inspection::Unavailable(format!(
            "{text} starts other programs, so qol will not touch it."
        ));
    }
    if let Err(why) = plain_root_file(&launcher) {
        return Inspection::Unavailable(why);
    }
    if fs::symlink_metadata(real).is_ok() {
        return Inspection::Unavailable(format!(
            "{} already exists, so qol will not move {text} there.",
            real.display()
        ));
    }
    let dir = launcher.parent().unwrap_or(Path::new("/"));
    match read_only(dir) {
        Ok(false) => {}
        Ok(true) => {
            return Inspection::Unavailable(format!(
                "The system folder {} is read-only.",
                dir.display()
            ))
        }
        Err(error) => {
            log::warn!(
                "cannot tell whether {} is read-only: {error}",
                dir.display()
            );
            return Inspection::Unavailable(format!(
                "qol cannot tell whether {} can be changed.",
                dir.display()
            ));
        }
    }
    match dpkg::owns(text) {
        Ok(true) => Inspection::Off(launcher),
        Ok(false) => Inspection::Unavailable(format!(
            "No installed package owns {text}, so qol will not touch it."
        )),
        Err(why) => Inspection::Unavailable(why),
    }
}

fn standing(launcher: &Path, real: &Path) -> Standing {
    if fs::symlink_metadata(real).is_err() {
        return Standing::Drifted(Drift::RealMissing);
    }
    match fs::symlink_metadata(launcher) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Standing::Drifted(Drift::WrapperMissing)
        }
        Ok(metadata) if metadata.is_file() => {}
        _ => return Standing::Drifted(Drift::WrapperEdited),
    }
    fs::read(launcher)
        .ok()
        .and_then(|content| wrapper::verdict(&content))
        .map_or(Standing::Drifted(Drift::WrapperEdited), Standing::Intact)
}

fn launcher_of(command: &str, search: &OsStr, home: Option<&Path>) -> Option<PathBuf> {
    if !Path::new(command).is_absolute() {
        return find(command, search, home);
    }
    Some(PathBuf::from(command))
        .filter(|candidate| {
            fs::symlink_metadata(candidate).is_ok()
                || fs::symlink_metadata(real_path(candidate)).is_ok()
        })
        .filter(|candidate| candidate.to_str().is_some())
}

fn find(command: &str, search: &OsStr, home: Option<&Path>) -> Option<PathBuf> {
    std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .filter(|dir| !home.is_some_and(|home| dir.starts_with(home)))
        .map(|dir| dir.join(command))
        .find(|candidate| fs::symlink_metadata(candidate).is_ok())
        .filter(|candidate| candidate.to_str().is_some())
}

fn plain_root_file(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not look at {}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a plain file.", path.display()));
    }
    if metadata.uid() != 0 {
        return Err(format!("{} is not owned by the system.", path.display()));
    }
    if metadata.mode() & RAISED_RIGHTS != 0 {
        return Err(format!(
            "{} runs with raised rights, so qol will not touch it.",
            path.display()
        ));
    }
    Ok(())
}

fn general_launcher(launcher: &Path) -> bool {
    launcher
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| GENERAL_LAUNCHERS.contains(&name))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn search(dirs: &[&Path]) -> std::ffi::OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn the_launcher_is_the_first_match_outside_the_home_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let mine = home.join("bin");
        let system = root.path().join("usr-bin");
        let later = root.path().join("later");
        for dir in [&mine, &system, &later] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("app"), "x").unwrap();
        }
        let found = find("app", &search(&[&mine, &system, &later]), Some(&home));
        assert_eq!(found, Some(system.join("app")));
        assert_eq!(find("app", &search(&[&mine]), Some(&home)), None);
        assert_eq!(find("missing", &search(&[&system]), Some(&home)), None);
        assert_eq!(find("app", &search(&[&mine]), None), Some(mine.join("app")));
    }

    #[test]
    fn an_absolute_command_is_the_launcher_where_it_stands_and_a_bare_one_is_searched() {
        let root = tempfile::tempdir().unwrap();
        let system = root.path().join("usr-bin");
        fs::create_dir_all(&system).unwrap();
        fs::write(system.join("app"), "x").unwrap();
        let named = system.join("app");
        let elsewhere = search(&[root.path()]);

        assert_eq!(
            launcher_of(named.to_str().unwrap(), &elsewhere, None),
            Some(named.clone())
        );
        assert_eq!(
            launcher_of(system.join("gone").to_str().unwrap(), &elsewhere, None),
            None
        );
        assert_eq!(launcher_of("app", &search(&[&system]), None), Some(named));
        assert_eq!(launcher_of("app", &elsewhere, None), None);
        let gone = system.join("gone");
        fs::write(real_path(&gone), "original").unwrap();
        assert_eq!(
            launcher_of(gone.to_str().unwrap(), &elsewhere, None),
            Some(gone.clone())
        );
    }

    #[test]
    fn relative_search_entries_are_ignored() {
        let found = find("app", OsStr::new("relative/bin:."), None);
        assert_eq!(found, None);
    }

    #[test]
    fn only_a_plain_file_owned_by_the_system_passes() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("file");
        fs::write(&file, "x").unwrap();
        let link = root.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(plain_root_file(root.path()).unwrap_err().contains("plain"));
        assert!(plain_root_file(&link).unwrap_err().contains("plain"));
        assert!(plain_root_file(&root.path().join("gone")).is_err());
        let owned_by_system = fs::metadata(&file).unwrap().uid() == 0;
        assert_eq!(plain_root_file(&file).is_ok(), owned_by_system);
    }

    #[test]
    fn a_shell_interpreter_or_privilege_tool_is_never_wrapped() {
        for name in ["sh", "bash", "env", "sudo", "pkexec", "flatpak", "python3"] {
            assert!(
                general_launcher(&Path::new("/usr/bin").join(name)),
                "{name}"
            );
        }
        for name in ["discord", "slack", "code"] {
            assert!(
                !general_launcher(&Path::new("/usr/bin").join(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_wrapper_that_is_missing_edited_or_alone_shows_as_drift() {
        let root = tempfile::tempdir().unwrap();
        let launcher = root.path().join("app");
        let real = real_path(&launcher);
        assert_eq!(
            standing(&launcher, &real),
            Standing::Drifted(Drift::RealMissing)
        );
        fs::write(&real, "real").unwrap();
        assert_eq!(
            standing(&launcher, &real),
            Standing::Drifted(Drift::WrapperMissing)
        );
        fs::write(&launcher, "#!/bin/sh\necho mine\n").unwrap();
        assert_eq!(
            standing(&launcher, &real),
            Standing::Drifted(Drift::WrapperEdited)
        );
        let ours = wrapper::render(Path::new("/opt/qol/performance"), "app", &real).unwrap();
        fs::write(&launcher, &ours).unwrap();
        assert!(matches!(standing(&launcher, &real), Standing::Intact(_)));
        fs::remove_file(&launcher).unwrap();
        fs::create_dir(&launcher).unwrap();
        assert_eq!(
            standing(&launcher, &real),
            Standing::Drifted(Drift::WrapperEdited)
        );
    }
}
