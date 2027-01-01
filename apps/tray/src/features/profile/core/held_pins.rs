use super::{PluginLockEntry, PluginsLock};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const HELD_PINS_FILE: &str = "plugin-held-pins.json";

pub(super) type HeldPins = BTreeMap<String, String>;

pub(super) fn load() -> HeldPins {
    path()
        .ok()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn record(pinned: &[PluginLockEntry], installing: &[PluginLockEntry]) -> Result<()> {
    let mut held = load();
    let before = held.clone();
    for (pinned, installing) in pinned.iter().zip(installing) {
        if pinned.version != installing.version {
            held.insert(installing.id.clone(), installing.version.clone());
        }
    }
    if held == before {
        return Ok(());
    }
    save(&held)
}

pub(super) fn still_held(installed: &[(&str, &str)]) -> Result<HeldPins> {
    let mut held = load();
    let before = held.len();
    held.retain(|id, version| installed.contains(&(id.as_str(), version.as_str())));
    if held.len() != before {
        save(&held)?;
    }
    Ok(held)
}

pub(super) fn keep(lock: &mut [PluginLockEntry], existing: &PluginsLock, held: &HeldPins) {
    for entry in lock {
        if held.get(&entry.id) != Some(&entry.version) {
            continue;
        }
        if let Some(pinned) = existing.plugins.iter().rfind(|pin| pin.id == entry.id) {
            entry.version = pinned.version.clone();
        }
    }
}

pub(super) fn as_installed(plugins_dir: &Path, lock: &[PluginLockEntry]) -> Vec<PluginLockEntry> {
    let held = load();
    let mut entries = lock.to_vec();
    for entry in &mut entries {
        let Some(substitute) = held.get(&entry.id) else {
            continue;
        };
        let installed = super::plugins_lock::read_plugin_version(&plugins_dir.join(&entry.id));
        if installed.as_ref() == Ok(substitute) {
            entry.version = substitute.clone();
        }
    }
    entries
}

fn save(held: &HeldPins) -> Result<()> {
    crate::file_io::write_pretty_json(&path()?, held)
}

fn path() -> Result<PathBuf> {
    Ok(crate::paths::base_data_dir()?.join(HELD_PINS_FILE))
}
