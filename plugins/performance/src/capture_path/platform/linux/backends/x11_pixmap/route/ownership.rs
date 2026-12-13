use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::Path;

pub(super) struct Ownership {
    _held: File,
}

impl Ownership {
    pub(super) fn take(lock: &Path) -> Result<Option<Ownership>, String> {
        if let Some(parent) = lock.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("{} could not be created: {error}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock)
            .map_err(|error| format!("{} could not be opened: {error}", lock.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Ownership { _held: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => {
                Err(format!("{} could not be locked: {error}", lock.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_owner_at_a_time_and_the_next_once_it_lets_go() {
        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join("a/route.lock");

        let first = Ownership::take(&lock).unwrap();
        assert!(first.is_some());
        assert!(Ownership::take(&lock).unwrap().is_none());

        drop(first);
        assert!(Ownership::take(&lock).unwrap().is_some());
    }
}
