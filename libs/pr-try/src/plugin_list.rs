use anyhow::Result;
use qol_dev_build::registry::{
    load_registry, registry_path, save_registry, Entry, Registry, Slot, SlotSource,
};
use std::path::Path;

pub(crate) fn kept(config: &Path) -> bool {
    registry_path(config).is_file()
}

pub(crate) fn lists(config: &Path, id: &str) -> Result<bool> {
    Ok(load(config)?.entries.iter().any(|entry| entry.id == id))
}

pub(crate) fn add(config: &Path, id: &str, folder: &Path) -> Result<()> {
    let mut registry = load(config)?;
    if registry.entries.iter().any(|entry| entry.id == id) {
        return Ok(());
    }
    registry.entries.push(Entry {
        id: id.to_string(),
        active: Slot {
            path: folder.to_path_buf(),
            source: SlotSource::ReleaseAsset,
        },
        fallback: None,
    });
    registry
        .entries
        .sort_by(|left, right| left.id.cmp(&right.id));
    save_registry(config, &registry).map_err(anyhow::Error::msg)
}

pub(crate) fn remove(config: &Path, id: &str, folder: &Path) -> Result<()> {
    let mut registry = load(config)?;
    let listed = registry.entries.len();
    registry
        .entries
        .retain(|entry| !added_here(entry, id, folder));
    if registry.entries.len() == listed {
        return Ok(());
    }
    save_registry(config, &registry).map_err(anyhow::Error::msg)
}

fn added_here(entry: &Entry, id: &str, folder: &Path) -> bool {
    entry.id == id
        && entry.fallback.is_none()
        && entry.active.path == folder
        && matches!(entry.active.source, SlotSource::ReleaseAsset)
}

fn load(config: &Path) -> Result<Registry> {
    load_registry(config).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn listed(config: &Path) -> Vec<Entry> {
        load(config).unwrap().entries
    }

    #[test]
    fn an_added_plugin_is_listed_once_and_removed_again() {
        let config = tempfile::tempdir().unwrap();
        assert!(!kept(config.path()));
        let folder = config.path().join("plugins/qol-demo");
        add(config.path(), "qol-demo", &folder).unwrap();
        add(config.path(), "qol-demo", &folder).unwrap();
        assert!(kept(config.path()));
        assert!(lists(config.path(), "qol-demo").unwrap());
        assert_eq!(listed(config.path()).len(), 1);
        remove(config.path(), "qol-demo", &folder).unwrap();
        remove(config.path(), "qol-demo", &folder).unwrap();
        assert!(!lists(config.path(), "qol-demo").unwrap());
    }

    #[test]
    fn removal_leaves_every_entry_the_try_did_not_add() {
        let config = tempfile::tempdir().unwrap();
        let folder = config.path().join("plugins/qol-demo");
        let release = |path: &str| Slot {
            path: PathBuf::from(path),
            source: SlotSource::ReleaseAsset,
        };
        let linked = Slot {
            path: PathBuf::from("/src/qol-demo"),
            source: SlotSource::DevLink {
                origin_path: PathBuf::from("/src/qol-demo"),
            },
        };
        let cases = [
            (
                "another plugin",
                "qol-other",
                release(folder.to_str().unwrap()),
                None,
            ),
            (
                "another folder",
                "qol-demo",
                release("/elsewhere/qol-demo"),
                None,
            ),
            ("a dev link", "qol-demo", linked, None),
            (
                "a fallback",
                "qol-demo",
                release(folder.to_str().unwrap()),
                Some(release("/old/qol-demo")),
            ),
        ];
        for (case, id, active, fallback) in cases {
            let entry = Entry {
                id: id.to_string(),
                active,
                fallback,
            };
            save_registry(
                config.path(),
                &Registry {
                    entries: vec![entry.clone()],
                    ..Registry::default()
                },
            )
            .unwrap();
            remove(config.path(), "qol-demo", &folder).unwrap();
            assert_eq!(listed(config.path()), [entry], "case: {case}");
        }
    }
}
