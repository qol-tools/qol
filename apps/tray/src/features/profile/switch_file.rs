use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Serialize, Deserialize)]
struct Switch {
    enabled: bool,
}

pub(super) fn read(path: &Path, unset: bool) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Switch>(&text).ok())
        .map_or(unset, |switch| switch.enabled)
}

pub(super) fn write(path: &Path, enabled: bool) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("{} has no folder", path.display()))?;
    std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let body = serde_json::to_vec_pretty(&Switch { enabled })?;
    qol_fs::atomic_write(path, &body).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_keeps_its_value_and_falls_back_when_it_was_never_stored() {
        for unset in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("core").join("switch.json");
            assert_eq!(read(&path, unset), unset);
            write(&path, !unset).unwrap();
            assert_eq!(read(&path, unset), !unset);
            write(&path, unset).unwrap();
            assert_eq!(read(&path, unset), unset);
            for broken in ["not json", "{}", ""] {
                std::fs::write(&path, broken).unwrap();
                assert_eq!(read(&path, unset), unset, "{broken:?}");
            }
        }
    }
}
