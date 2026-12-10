use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use qol_desktop_settings::gsettings;

use super::super::EXTENSIONS;
use super::IconThemePlatform;

const FALLBACK_THEME: &str = "hicolor";
const PIXMAPS: &str = "/usr/share/pixmaps";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SizeKind {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IconDir {
    path: String,
    size: u32,
    scale: u32,
    min: u32,
    max: u32,
    threshold: u32,
    kind: SizeKind,
}

struct Theme {
    roots: Vec<PathBuf>,
    dirs: Vec<IconDir>,
}

pub(in crate::icon_theme) struct Themes {
    themes: Vec<Theme>,
    pixmaps: Vec<PathBuf>,
}

impl IconThemePlatform for Themes {
    fn load() -> Self {
        let mut bases = Vec::new();
        if let Some(home) = std::env::var_os("HOME") {
            bases.push(PathBuf::from(home).join(".icons"));
        }
        bases.extend(
            crate::desktop::xdg_data_dirs()
                .iter()
                .map(|dir| dir.join("icons")),
        );
        Self {
            pixmaps: vec![PathBuf::from(PIXMAPS)],
            ..Self::from_dirs(&current_theme(), &bases)
        }
    }

    fn from_dirs(theme: &str, bases: &[PathBuf]) -> Self {
        let mut themes = Vec::new();
        let mut seen = HashSet::new();
        collect_theme(theme, bases, &mut themes, &mut seen);
        collect_theme(FALLBACK_THEME, bases, &mut themes, &mut seen);
        Self {
            themes,
            pixmaps: Vec::new(),
        }
    }

    fn find(&self, name: &str, size: u32) -> Option<PathBuf> {
        self.themes
            .iter()
            .find_map(|theme| theme.find(name, size))
            .or_else(|| {
                self.pixmaps
                    .iter()
                    .flat_map(|dir| EXTENSIONS.map(|ext| dir.join(format!("{name}.{ext}"))))
                    .find(|candidate| candidate.is_file())
            })
    }
}

fn current_theme() -> String {
    let cinnamon_first = std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|desktop| desktop.to_ascii_lowercase().contains("cinnamon"));
    let schemas = if cinnamon_first {
        [
            "org.cinnamon.desktop.interface",
            "org.gnome.desktop.interface",
        ]
    } else {
        [
            "org.gnome.desktop.interface",
            "org.cinnamon.desktop.interface",
        ]
    };
    schemas
        .into_iter()
        .find_map(gsettings_icon_theme)
        .or_else(gtk_settings_icon_theme)
        .unwrap_or_else(|| FALLBACK_THEME.to_owned())
}

fn gsettings_icon_theme(schema: &str) -> Option<String> {
    let value = gsettings::get(schema, "icon-theme").ok()?;
    (!value.is_empty()).then_some(value)
}

fn gtk_settings_icon_theme() -> Option<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    let content = fs::read_to_string(config.join("gtk-3.0/settings.ini")).ok()?;
    content.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "gtk-icon-theme-name")
            .then(|| value.trim().trim_matches('"').to_owned())
            .filter(|value| !value.is_empty())
    })
}

fn collect_theme(
    name: &str,
    bases: &[PathBuf],
    themes: &mut Vec<Theme>,
    seen: &mut HashSet<String>,
) {
    if !seen.insert(name.to_owned()) {
        return;
    }
    let roots: Vec<PathBuf> = bases
        .iter()
        .map(|base| base.join(name))
        .filter(|root| root.is_dir())
        .collect();
    let Some(index) = roots
        .iter()
        .find_map(|root| fs::read_to_string(root.join("index.theme")).ok())
    else {
        return;
    };
    let (parents, dirs) = parse_index(&index);
    themes.push(Theme { roots, dirs });
    for parent in parents {
        collect_theme(&parent, bases, themes, seen);
    }
}

impl Theme {
    fn find(&self, name: &str, size: u32) -> Option<PathBuf> {
        let mut best: Option<((bool, u32), PathBuf)> = None;
        for dir in &self.dirs {
            let rank = dir.rank(size);
            if best.as_ref().is_some_and(|(nearest, _)| *nearest <= rank) {
                continue;
            }
            let found = self.roots.iter().find_map(|root| {
                EXTENSIONS
                    .map(|ext| root.join(&dir.path).join(format!("{name}.{ext}")))
                    .into_iter()
                    .find(|candidate| candidate.is_file())
            });
            if let Some(found) = found {
                best = Some((rank, found));
            }
        }
        best.map(|(_, found)| found)
    }
}

impl IconDir {
    fn rank(&self, size: u32) -> (bool, u32) {
        let (low, high) = match self.kind {
            SizeKind::Fixed => (self.size, self.size),
            SizeKind::Scalable => (self.min, self.max),
            SizeKind::Threshold => (
                self.size.saturating_sub(self.threshold),
                self.size + self.threshold,
            ),
        };
        let (low, high) = (low * self.scale, high * self.scale);
        if high < size {
            (true, size - high)
        } else {
            (false, low.max(size))
        }
    }
}

fn parse_index(content: &str) -> (Vec<String>, Vec<IconDir>) {
    let mut sections: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut current = String::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            current = section.to_owned();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            sections
                .entry(current.clone())
                .or_default()
                .insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    let head = sections.get("Icon Theme");
    let list = |key: &str| -> Vec<String> {
        head.and_then(|head| head.get(key))
            .map(|value| {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let parents = list("Inherits");
    let dirs = list("Directories")
        .into_iter()
        .chain(list("ScaledDirectories"))
        .filter_map(|path| {
            let section = sections.get(&path)?;
            let number = |key: &str| section.get(key).and_then(|value| value.parse::<u32>().ok());
            let size = number("Size")?;
            Some(IconDir {
                size,
                scale: number("Scale").unwrap_or(1).max(1),
                min: number("MinSize").unwrap_or(size),
                max: number("MaxSize").unwrap_or(size),
                threshold: number("Threshold").unwrap_or(2),
                kind: match section.get("Type").map(String::as_str) {
                    Some("Fixed") => SizeKind::Fixed,
                    Some("Scalable") => SizeKind::Scalable,
                    _ => SizeKind::Threshold,
                },
                path,
            })
        })
        .collect();
    (parents, dirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INDEX: &str = "[Icon Theme]\nName=Test\nInherits=Parent, hicolor\n\
        Directories=16x16/apps,48x48/apps,scalable/mimetypes,24x24/actions,32x32/legacy\n\
        ScaledDirectories=24x24@2x/apps\n\n\
        [16x16/apps]\nContext=Applications\nSize=16\nType=Fixed\n\n\
        [48x48/apps]\nContext=Applications\nSize=48\nType=Fixed\n\n\
        [scalable/mimetypes]\nContext=MimeTypes\nSize=16\nMinSize=8\nMaxSize=512\nType=Scalable\n\n\
        [24x24/actions]\nContext=Actions\nSize=24\n\n\
        [32x32/legacy]\nContext=Legacy\nSize=32\nType=Fixed\n\n\
        [24x24@2x/apps]\nContext=Applications\nSize=24\nScale=2\nType=Fixed\n";

    #[test]
    fn index_parses_parents_and_dirs() {
        let (parents, dirs) = parse_index(INDEX);
        assert_eq!(parents, vec!["Parent".to_owned(), "hicolor".to_owned()]);
        let paths: Vec<_> = dirs.iter().map(|dir| dir.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "16x16/apps",
                "48x48/apps",
                "scalable/mimetypes",
                "24x24/actions",
                "32x32/legacy",
                "24x24@2x/apps",
            ]
        );
        let rank = |path: &str, size: u32| {
            dirs.iter()
                .find(|dir| dir.path == path)
                .map(|dir| dir.rank(size))
                .unwrap()
        };
        let cases = [
            ("48x48/apps", 48, (false, 48)),
            ("24x24@2x/apps", 48, (false, 48)),
            ("scalable/mimetypes", 48, (false, 48)),
            ("scalable/mimetypes", 128, (false, 128)),
            ("16x16/apps", 48, (true, 32)),
            ("48x48/apps", 128, (true, 80)),
            ("24x24/actions", 24, (false, 24)),
        ];
        for (path, size, expected) in cases {
            assert_eq!(rank(path, size), expected, "{path} at {size}");
        }
    }

    #[test]
    fn theme_lookup_prefers_the_nearest_size_and_falls_back_to_parents() {
        let base = tempfile::TempDir::new().unwrap();
        let theme = base.path().join("Test");
        let parent = base.path().join("Parent");
        for (root, file) in [
            (&theme, "16x16/apps/editor.png"),
            (&theme, "48x48/apps/editor.svg"),
            (&parent, "48x48/apps/terminal.png"),
            (&theme, "scalable/mimetypes/text-x-generic.svg"),
            (&theme, "24x24/actions/cs-date-time.png"),
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(theme.join("index.theme"), INDEX).unwrap();
        fs::write(
            parent.join("index.theme"),
            "[Icon Theme]\nDirectories=48x48/apps\n[48x48/apps]\nContext=Applications\nSize=48\nType=Fixed\n",
        )
        .unwrap();
        let lookup = Themes::from_dirs("Test", &[base.path().to_path_buf()]);
        assert_eq!(
            lookup.find("editor", 48),
            Some(theme.join("48x48/apps/editor.svg"))
        );
        assert_eq!(
            lookup.find("terminal", 48),
            Some(parent.join("48x48/apps/terminal.png"))
        );
        assert_eq!(
            lookup.find("text-x-generic", 48),
            Some(theme.join("scalable/mimetypes/text-x-generic.svg"))
        );
        assert_eq!(
            lookup.find("cs-date-time", 48),
            Some(theme.join("24x24/actions/cs-date-time.png"))
        );
    }

    #[test]
    fn the_smallest_icon_at_least_the_asked_size_wins_over_a_nearer_smaller_one() {
        let base = tempfile::TempDir::new().unwrap();
        let theme = base.path().join("hicolor");
        for file in [
            "48x48/apps/game.png",
            "256x256/apps/game.png",
            "512x512/apps/game.png",
            "32x32/apps/tiny.png",
        ] {
            let path = theme.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(
            theme.join("index.theme"),
            "[Icon Theme]\nDirectories=32x32/apps,48x48/apps,256x256/apps,512x512/apps\n\
             [32x32/apps]\nSize=32\nType=Fixed\n[48x48/apps]\nSize=48\nType=Fixed\n\
             [256x256/apps]\nSize=256\nType=Fixed\n[512x512/apps]\nSize=512\nType=Fixed\n",
        )
        .unwrap();
        let lookup = Themes::from_dirs("hicolor", &[base.path().to_path_buf()]);
        let cases = [
            ("game", 32, "48x48/apps/game.png"),
            ("game", 48, "48x48/apps/game.png"),
            ("game", 128, "256x256/apps/game.png"),
            ("game", 1024, "512x512/apps/game.png"),
            ("tiny", 128, "32x32/apps/tiny.png"),
        ];
        for (name, size, expected) in cases {
            assert_eq!(
                lookup.find(name, size),
                Some(theme.join(expected)),
                "{name} at {size}"
            );
        }
    }

    #[test]
    fn a_user_icon_folder_without_its_own_index_is_searched() {
        let system = tempfile::TempDir::new().unwrap();
        let user = tempfile::TempDir::new().unwrap();
        let index = system.path().join("hicolor/index.theme");
        fs::create_dir_all(index.parent().unwrap()).unwrap();
        fs::write(
            index,
            "[Icon Theme]\nDirectories=256x256/apps\n[256x256/apps]\nSize=256\nType=Fixed\n",
        )
        .unwrap();
        let icon = user.path().join("hicolor/256x256/apps/game-launcher.png");
        fs::create_dir_all(icon.parent().unwrap()).unwrap();
        fs::write(&icon, "").unwrap();

        let lookup = Themes::from_dirs(
            "Missing",
            &[user.path().to_path_buf(), system.path().to_path_buf()],
        );

        assert_eq!(lookup.find("game-launcher", 48), Some(icon));
        assert_eq!(lookup.find("other", 48), None);
    }
}
