use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use qol_sync::Mutex;

mod platform;

use platform::{IconThemePlatform, Themes};

const EXTENSIONS: [&str; 2] = ["png", "svg"];

type Memo = Mutex<HashMap<(String, u32), Option<PathBuf>>>;

pub struct IconTheme(Themes);

impl IconTheme {
    pub fn load() -> Self {
        Self(Themes::load())
    }

    pub fn from_dirs(theme: &str, bases: &[PathBuf]) -> Self {
        Self(Themes::from_dirs(theme, bases))
    }

    pub fn has(&self, name: &str) -> bool {
        self.find(name, 0).is_some()
    }

    pub fn find(&self, name: &str, size: u32) -> Option<PathBuf> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        self.0.find(strip_image_extension(name), size)
    }
}

pub fn icon_path(name: &str, size: u32) -> Option<PathBuf> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let as_path = Path::new(name);
    if as_path.is_absolute() {
        return (is_renderable(as_path) && as_path.is_file()).then(|| as_path.to_path_buf());
    }
    let key = (name.to_owned(), size);
    if let Some(found) = memo().lock().get(&key).cloned() {
        return found;
    }
    let found = shared().find(name, size);
    memo().lock().insert(key, found.clone());
    found
}

fn memo() -> &'static Memo {
    static MEMO: OnceLock<Memo> = OnceLock::new();
    MEMO.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shared() -> &'static IconTheme {
    static THEME: OnceLock<IconTheme> = OnceLock::new();
    THEME.get_or_init(IconTheme::load)
}

fn is_renderable(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn strip_image_extension(name: &str) -> &str {
    name.rsplit_once('.')
        .filter(|(_, ext)| EXTENSIONS.contains(ext) || *ext == "xpm")
        .map_or(name, |(stem, _)| stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_extensions_are_stripped_from_icon_names() {
        assert_eq!(strip_image_extension("firefox.png"), "firefox");
        assert_eq!(
            strip_image_extension("org.gnome.Terminal"),
            "org.gnome.Terminal"
        );
        assert_eq!(strip_image_extension("legacy.xpm"), "legacy");
    }
}
