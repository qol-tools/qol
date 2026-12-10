use std::path::PathBuf;

use super::IconThemePlatform;

pub(in crate::icon_theme) struct Themes;

impl IconThemePlatform for Themes {
    fn load() -> Self {
        Self
    }

    fn from_dirs(_theme: &str, _bases: &[PathBuf]) -> Self {
        Self
    }

    fn find(&self, _name: &str, _size: u32) -> Option<PathBuf> {
        None
    }
}
