use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use qol_apps::icon_theme;

const UNKNOWN_FILE_ICONS: [&str; 2] = ["unknown", "text-x-generic"];

#[derive(Default)]
struct MimeDb {
    by_suffix: HashMap<String, (u32, String)>,
    by_name: HashMap<String, (u32, String)>,
    icons: HashMap<String, String>,
    generic: HashMap<String, String>,
}

pub(super) fn file_icon(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    mime_db()
        .icon_names(name)
        .iter()
        .map(String::as_str)
        .chain(UNKNOWN_FILE_ICONS)
        .find_map(|name| icon_theme::icon_path(name, super::super::ICON_PIXELS))
}

fn mime_db() -> &'static MimeDb {
    static DB: OnceLock<MimeDb> = OnceLock::new();
    DB.get_or_init(|| MimeDb::load(&qol_apps::desktop::xdg_data_dirs()))
}

impl MimeDb {
    fn load(data_dirs: &[PathBuf]) -> Self {
        let mut db = Self::default();
        for dir in data_dirs.iter().rev().map(|dir| dir.join("mime")) {
            if let Ok(globs) = fs::read_to_string(dir.join("globs2")) {
                db.add_globs(&globs);
            }
            if let Ok(icons) = fs::read_to_string(dir.join("icons")) {
                add_pairs(&mut db.icons, &icons);
            }
            if let Ok(generic) = fs::read_to_string(dir.join("generic-icons")) {
                add_pairs(&mut db.generic, &generic);
            }
        }
        db
    }

    fn add_globs(&mut self, content: &str) {
        for line in content.lines().filter(|line| !line.starts_with('#')) {
            let mut parts = line.splitn(4, ':');
            let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Ok(weight) = weight.parse::<u32>() else {
                continue;
            };
            let entry = (weight, mime.to_owned());
            if let Some(suffix) = glob.strip_prefix("*.") {
                if !suffix.contains(['*', '?', '[']) {
                    keep_heavier(&mut self.by_suffix, suffix.to_lowercase(), entry);
                }
            } else if !glob.contains(['*', '?', '[']) {
                keep_heavier(&mut self.by_name, glob.to_lowercase(), entry);
            }
        }
    }

    fn mime_for(&self, file_name: &str) -> Option<&str> {
        let lower = file_name.to_lowercase();
        if let Some((_, mime)) = self.by_name.get(&lower) {
            return Some(mime);
        }
        lower
            .match_indices('.')
            .filter_map(|(at, _)| {
                self.by_suffix
                    .get(&lower[at + 1..])
                    .map(|entry| (lower.len() - at, entry))
            })
            .max_by_key(|(length, (weight, _))| (*weight, *length))
            .map(|(_, (_, mime))| mime.as_str())
    }

    fn icon_names(&self, file_name: &str) -> Vec<String> {
        let Some(mime) = self.mime_for(file_name) else {
            return Vec::new();
        };
        let media = mime.split('/').next().unwrap_or(mime);
        self.icons
            .get(mime)
            .cloned()
            .into_iter()
            .chain([mime.replace('/', "-")])
            .chain(self.generic.get(mime).cloned())
            .chain([format!("{media}-x-generic")])
            .collect()
    }
}

fn keep_heavier(map: &mut HashMap<String, (u32, String)>, key: String, entry: (u32, String)) {
    match map.get(&key) {
        Some((weight, _)) if *weight >= entry.0 => {}
        _ => {
            map.insert(key, entry);
        }
    }
}

fn add_pairs(map: &mut HashMap<String, String>, content: &str) {
    for line in content.lines().filter(|line| !line.starts_with('#')) {
        if let Some((mime, icon)) = line.split_once(':') {
            map.insert(mime.trim().to_owned(), icon.trim().to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_names_follow_the_heaviest_longest_glob() {
        let mut db = MimeDb::default();
        db.add_globs(
            "50:text/x-rust:*.rs\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n\
             50:text/x-makefile:makefile\n",
        );
        add_pairs(&mut db.generic, "text/x-rust:text-x-generic\n");
        assert_eq!(db.mime_for("render.RS"), Some("text/x-rust"));
        assert_eq!(db.mime_for("Makefile"), Some("text/x-makefile"));
        assert_eq!(
            db.mime_for("backup.tar.gz"),
            Some("application/x-compressed-tar")
        );
        assert_eq!(db.mime_for("notes"), None);
        assert_eq!(
            db.icon_names("render.rs"),
            vec![
                "text-x-rust".to_owned(),
                "text-x-generic".to_owned(),
                "text-x-generic".to_owned(),
            ]
        );
    }
}
