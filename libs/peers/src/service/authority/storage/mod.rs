mod platform;

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod faults;

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
pub(super) use faults::fail_next_create;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

use super::{snapshot, state::State, AuthorityError};
use crate::AuthorityLifetime;

pub(super) enum Storage {
    Session,
    Persistent(platform::Store),
}

impl Storage {
    pub fn create(root: &Path, state: &State) -> Result<Self, AuthorityError> {
        let bytes = snapshot::encode(state)?;
        let root: PathBuf = root.components().collect();
        if std::fs::symlink_metadata(&root).is_ok() {
            return Err(AuthorityError::AlreadyExists);
        }
        let staging = staging_root(&root)?;
        let created = platform::Store::create(&staging);
        if matches!(created, Err(AuthorityError::AlreadyExists)) {
            return Err(AuthorityError::AlreadyExists);
        }
        let published = created.and_then(|mut store| {
            #[cfg(all(
                test,
                any(target_os = "linux", target_os = "macos", target_os = "windows")
            ))]
            faults::arm_created(&mut store);
            store.write(&bytes)?;
            store.publish(&root)
        });
        if published.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        published.map(Self::Persistent)
    }

    pub fn open(root: &Path) -> Result<Self, AuthorityError> {
        platform::Store::open(root).map(Self::Persistent)
    }

    pub fn lifetime(&self) -> AuthorityLifetime {
        match self {
            Self::Session => AuthorityLifetime::Session,
            Self::Persistent(_) => AuthorityLifetime::Persistent,
        }
    }

    pub fn read(&self) -> Result<Zeroizing<Vec<u8>>, AuthorityError> {
        match self {
            Self::Session => Err(AuthorityError::MissingStore),
            Self::Persistent(store) => store.read(),
        }
    }

    pub fn encode(&self, state: &State) -> Result<Option<Zeroizing<Vec<u8>>>, AuthorityError> {
        match self {
            Self::Session => {
                snapshot::encode(state)?;
                Ok(None)
            }
            Self::Persistent(_) => snapshot::encode(state).map(Some),
        }
    }

    pub fn publish(&mut self, bytes: Option<&[u8]>) -> Result<(), AuthorityError> {
        match (self, bytes) {
            (Self::Session, None) => Ok(()),
            (Self::Persistent(store), Some(bytes)) => store.write(bytes),
            (Self::Session, Some(_)) | (Self::Persistent(_), None) => Err(AuthorityError::Storage),
        }
    }

    pub fn commit(&mut self, state: &State) -> Result<(), AuthorityError> {
        let bytes = self.encode(state)?;
        self.publish(bytes.as_ref().map(|bytes| bytes.as_slice()))
    }
}

fn staging_root(root: &Path) -> Result<PathBuf, AuthorityError> {
    let name = root.file_name().ok_or(AuthorityError::UnsafeStore)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut staged = OsString::from(".");
    staged.push(name);
    staged.push(format!(".new-{}-{stamp}", std::process::id()));
    Ok(root.with_file_name(staged))
}

#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
pub(super) use platform::CommitFault;
