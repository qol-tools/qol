use anyhow::Result;

use super::{switch_file, ProfileScopeStore};

pub(crate) fn enabled() -> Result<bool> {
    let store = ProfileScopeStore::from_active()?;
    Ok(switch_file::read(&store.driver_hold_path(), true))
}

pub(crate) fn set(enabled: bool) -> Result<()> {
    let store = ProfileScopeStore::from_active()?;
    switch_file::write(&store.driver_hold_path(), enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_on_until_turned_off_and_syncs_with_the_profile() {
        let root = tempfile::tempdir().unwrap();
        let _paths = crate::paths::push_test_path_root(root.path());
        let store = ProfileScopeStore::from_active().unwrap();
        assert!(store.driver_hold_path().starts_with(store.core_dir()));
        assert!(enabled().unwrap());
        set(false).unwrap();
        assert!(!enabled().unwrap());
    }
}
