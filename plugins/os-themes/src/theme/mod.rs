mod platform;

use anyhow::Result;

use crate::session::{RestoreMode, RestoreReport};
use platform::ThemePlatform;

pub(crate) use platform::Platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorScheme {
    Light,
    Dark,
}

impl ColorScheme {
    fn opposite(self) -> Self {
        match self {
            ColorScheme::Light => ColorScheme::Dark,
            ColorScheme::Dark => ColorScheme::Light,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
    }

    pub fn is_dark(self) -> bool {
        self == ColorScheme::Dark
    }
}

pub fn current() -> Result<ColorScheme> {
    Platform.current_scheme()
}

pub fn toggle() -> Result<ColorScheme> {
    set(current()?.opposite())
}

pub fn set(target: ColorScheme) -> Result<ColorScheme> {
    Platform.apply_scheme(target)?;
    Ok(target)
}

pub fn restore(mode: RestoreMode, report: &mut RestoreReport) {
    Platform.restore(mode, report);
}
