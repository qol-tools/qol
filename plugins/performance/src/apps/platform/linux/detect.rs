use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use qol_process::ProcessEntry;

use crate::apps::{AppRow, CensusError};

use super::desktop::{self, Entry};
use super::folder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub(super) exe: PathBuf,
    pub(super) process: String,
}

pub(crate) fn detect() -> Result<Vec<AppRow>, CensusError> {
    let entries = qol_process::processes().map_err(|error| CensusError::Io(error.to_string()))?;
    let candidates = app_copies(&entries, image_of, is_app_dir);
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let known = desktop::scan(&desktop::application_dirs(home.as_deref()));
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    let resolve = |program: &str| {
        desktop::locate(program, &search_path, home.as_deref())
            .and_then(|path| path.canonicalize().ok())
    };
    Ok(identified(
        &candidates,
        &known,
        &search_path,
        home.as_deref(),
        resolve,
    ))
}

fn image_of(pid: u32) -> Option<PathBuf> {
    qol_process::process_image_path(pid).ok()
}

fn is_app_dir(dir: &Path) -> bool {
    let resources = dir.join(folder::RESOURCES_DIR);
    resources.is_dir() && folder::is_app_folder(&names_in(dir), &names_in(&resources))
}

fn names_in(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .map(|listing| {
            listing
                .flatten()
                .filter_map(|file| file.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn app_copies(
    entries: &[ProcessEntry],
    image_of: impl Fn(u32) -> Option<PathBuf>,
    qualifies: impl Fn(&Path) -> bool,
) -> Vec<Candidate> {
    let images: HashMap<u32, PathBuf> = entries
        .iter()
        .filter_map(|entry| image_of(entry.pid).map(|image| (entry.pid, image)))
        .collect();
    let mut ordered: Vec<&ProcessEntry> = entries.iter().collect();
    ordered.sort_by_key(|entry| entry.pid);
    let mut verdicts: HashMap<PathBuf, bool> = HashMap::new();
    let mut found: Vec<Candidate> = Vec::new();
    for entry in ordered {
        let Some(image) = images.get(&entry.pid) else {
            continue;
        };
        let Some(dir) = image.parent() else {
            continue;
        };
        let parent_dir = images.get(&entry.parent).and_then(|parent| parent.parent());
        if parent_dir == Some(dir) {
            continue;
        }
        let app = *verdicts
            .entry(dir.to_path_buf())
            .or_insert_with(|| qualifies(dir));
        let seen = found
            .iter()
            .any(|candidate| candidate.exe.parent() == Some(dir));
        if app && !seen {
            found.push(Candidate {
                exe: image.clone(),
                process: entry.exe.clone(),
            });
        }
    }
    found
}

pub(super) fn identified(
    candidates: &[Candidate],
    known: &[Entry],
    search_path: &OsStr,
    home: Option<&Path>,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<AppRow> {
    candidates
        .iter()
        .filter_map(|candidate| {
            let entry = desktop::identify(known, &candidate.exe, &resolve)?;
            Some(AppRow::detected(
                entry.id.clone(),
                entry.name.clone(),
                desktop::command_of(entry, &candidate.exe, search_path, home),
                candidate.process.clone(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn entry(pid: u32, parent: u32, exe: &str) -> ProcessEntry {
        ProcessEntry {
            pid,
            parent,
            exe: exe.into(),
        }
    }

    fn images(pairs: &'static [(u32, &'static str)]) -> impl Fn(u32) -> Option<PathBuf> {
        move |pid: u32| {
            pairs
                .iter()
                .find(|(known, _)| *known == pid)
                .map(|(_, image)| PathBuf::from(image))
        }
    }

    fn under_apps(dir: &Path) -> bool {
        dir.starts_with("/apps")
    }

    fn known(id: &str, program: &str) -> Entry {
        Entry {
            id: id.into(),
            name: id.to_uppercase(),
            program: Some(program.into()),
            wm_class: None,
            system: true,
        }
    }

    #[test]
    fn an_app_is_the_top_process_of_a_running_app_folder() {
        let entries = [
            entry(1, 0, "systemd"),
            entry(10, 1, "Alpha"),
            entry(11, 10, "Alpha"),
            entry(12, 10, "alpha_crashpad"),
            entry(20, 1, "bash"),
            entry(21, 20, "Beta"),
            entry(30, 1, "hidden"),
            entry(40, 1, "Alpha"),
        ];
        let image = images(&[
            (1, "/usr/lib/systemd"),
            (10, "/apps/a/Alpha"),
            (11, "/apps/a/Alpha"),
            (12, "/apps/a/alpha_crashpad"),
            (20, "/usr/bin/bash"),
            (21, "/apps/b/Beta"),
            (40, "/apps/a/Alpha"),
        ]);

        let found = app_copies(&entries, image, under_apps);

        assert_eq!(
            found,
            [
                Candidate {
                    exe: PathBuf::from("/apps/a/Alpha"),
                    process: "Alpha".into()
                },
                Candidate {
                    exe: PathBuf::from("/apps/b/Beta"),
                    process: "Beta".into()
                },
            ]
        );
    }

    #[test]
    fn a_folder_is_judged_once_however_many_processes_run_from_it() {
        let entries = [
            entry(1, 0, "init"),
            entry(2, 1, "tool"),
            entry(3, 1, "tool"),
            entry(4, 1, "other"),
        ];
        let image = images(&[
            (1, "/sys/init"),
            (2, "/usr/bin/tool"),
            (3, "/usr/bin/tool"),
            (4, "/usr/bin/other"),
        ]);
        let asked = Cell::new(0);

        let found = app_copies(&entries, image, |_| {
            asked.set(asked.get() + 1);
            false
        });

        assert!(found.is_empty());
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn no_running_process_means_no_app() {
        assert!(app_copies(&[], |_| None, |_| true).is_empty());
        assert!(app_copies(&[entry(5, 1, "x")], |_| None, |_| true).is_empty());
    }

    #[test]
    fn a_candidate_becomes_the_app_its_desktop_entry_names() {
        let candidates = [
            Candidate {
                exe: PathBuf::from("/opt/slack/slack"),
                process: "slack".into(),
            },
            Candidate {
                exe: PathBuf::from("/home/a/.config/discord/app-1/Discord"),
                process: "Discord".into(),
            },
            Candidate {
                exe: PathBuf::from("/opt/stranger/stranger"),
                process: "stranger".into(),
            },
        ];
        let entries = [
            known("slack", "/usr/bin/slack"),
            Entry {
                wm_class: Some("discord".into()),
                ..known("discord", "/usr/bin/discord")
            },
        ];
        let resolve = |program: &str| match program {
            "/usr/bin/slack" => Some(PathBuf::from("/opt/slack/slack")),
            "/usr/bin/discord" => Some(PathBuf::from("/usr/bin/discord")),
            _ => None,
        };

        let apps = identified(&candidates, &entries, OsStr::new(""), None, resolve);

        assert_eq!(
            apps,
            [
                AppRow::detected("slack", "SLACK", "/usr/bin/slack", "slack"),
                AppRow::detected("discord", "DISCORD", "/usr/bin/discord", "Discord"),
            ]
        );
    }

    #[test]
    fn a_real_folder_is_recognised_by_its_files_and_never_by_its_name() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("anything");
        let plain = root.path().join("plain");
        let half = root.path().join("half");
        for dir in [&app, &plain, &half] {
            fs::create_dir_all(dir.join("resources")).unwrap();
        }
        fs::write(app.join("resources.pak"), "").unwrap();
        fs::write(app.join("resources").join("app.asar"), "").unwrap();
        fs::write(plain.join("resources.pak"), "").unwrap();
        fs::write(half.join("resources").join("app.asar"), "").unwrap();

        assert!(is_app_dir(&app));
        assert!(!is_app_dir(&plain));
        assert!(!is_app_dir(&half));
        assert!(!is_app_dir(&root.path().join("missing")));
    }
}
