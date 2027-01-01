use anyhow::Result;

use super::{switch_file, ProfileScopeStore};

pub(crate) fn enabled() -> bool {
    ProfileScopeStore::from_active()
        .is_ok_and(|store| switch_file::read(&store.pull_request_builds_path(), false))
}

pub(crate) fn set(enabled: bool) -> Result<()> {
    let store = ProfileScopeStore::from_active()?;
    switch_file::write(&store.pull_request_builds_path(), enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_lives_in_the_device_folder_that_never_syncs() {
        let root = tempfile::tempdir().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        let store = ProfileScopeStore::from_active().unwrap();
        assert!(store
            .pull_request_builds_path()
            .starts_with(store.device_dir()));
        assert!(!enabled());
        set(true).unwrap();
        assert!(enabled());
    }
}
