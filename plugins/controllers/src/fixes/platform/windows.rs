use super::super::state::SystemPaths;
use super::FixPlatform;
use anyhow::{bail, Result};
use qol_runtime::NotHere;
use std::path::{Path, PathBuf};

const NO_DRIVER_FIX: NotHere = NotHere::new(
    &["apply_fixes"],
    "Windows drives controllers through its own drivers, so no driver fix applies",
);
const NO_RAW_ACCESS_GUARD: NotHere = NotHere::new(
    &["reclaim_controller"],
    "Windows has no rule that guards raw controller access",
);

pub(super) struct Platform;

impl FixPlatform for Platform {
    fn system_paths() -> SystemPaths {
        SystemPaths {
            modprobe_dir: None,
            sys_module_dir: None,
        }
    }

    fn live_quirk_path(_driver: &str) -> Option<String> {
        None
    }

    fn authorization_available() -> bool {
        false
    }

    fn apply(_conf: &str, _writes: &[(String, String)]) -> Result<()> {
        bail!(NO_DRIVER_FIX)
    }

    fn hidraw_guard_path() -> Option<PathBuf> {
        None
    }

    fn install_hidraw_guard(_path: &Path, _content: &str) -> Result<()> {
        bail!(NO_RAW_ACCESS_GUARD)
    }
}
