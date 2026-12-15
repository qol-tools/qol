use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use qol_host_session::{HostMutation, Lifetime, MutationId, SessionSnapshot};
use serde::{Deserialize, Serialize};

pub(super) const RECORD_ID: &str = "portal-route";
const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Entry {
    Folder { path: PathBuf },
    File { path: PathBuf, content: String },
    Link { path: PathBuf, target: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnDisk {
    Ours,
    Absent,
    Other,
}

impl Entry {
    pub(super) fn path(&self) -> &Path {
        match self {
            Entry::Folder { path } | Entry::File { path, .. } | Entry::Link { path, .. } => path,
        }
    }

    pub(super) fn is_folder(&self) -> bool {
        matches!(self, Entry::Folder { .. })
    }

    pub(super) fn on_disk(&self) -> OnDisk {
        let metadata = match fs::symlink_metadata(self.path()) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return OnDisk::Absent,
            Err(_) => return OnDisk::Other,
        };
        let ours = match self {
            Entry::Folder { .. } => metadata.is_dir(),
            Entry::File { path, content } => {
                metadata.is_file() && fs::read_to_string(path).is_ok_and(|text| text == *content)
            }
            Entry::Link { path, target } => {
                metadata.file_type().is_symlink()
                    && fs::read_link(path).is_ok_and(|link| link == *target)
            }
        };
        if ours {
            OnDisk::Ours
        } else {
            OnDisk::Other
        }
    }

    pub(super) fn put(&self) -> io::Result<()> {
        match self {
            Entry::Folder { path } => fs::create_dir(path),
            Entry::File { path, content } => qol_fs::atomic_write(path, content.as_bytes()),
            Entry::Link { path, target } => std::os::unix::fs::symlink(target, path),
        }
    }

    fn remove(&self) -> io::Result<()> {
        match self {
            Entry::Folder { path } => fs::remove_dir(path),
            Entry::File { path, .. } | Entry::Link { path, .. } => fs::remove_file(path),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    schema_version: u32,
    id: String,
    pub(super) owner_pid: u32,
    pub(super) complete: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) restoring: bool,
    pub(super) offered_before: Vec<String>,
    pub(super) entries: Vec<Entry>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct TakenAway {
    pub(super) spared: Vec<PathBuf>,
    pub(super) failed: Vec<String>,
}

impl Record {
    pub(super) fn new(owner_pid: u32, offered_before: Vec<String>, entries: Vec<Entry>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            id: RECORD_ID.to_string(),
            owner_pid,
            complete: false,
            restoring: false,
            offered_before,
            entries,
        }
    }

    pub(super) fn completed(&self) -> Self {
        Self {
            complete: true,
            ..self.clone()
        }
    }

    pub(super) fn owned_by(&self, owner_pid: u32) -> Self {
        Self {
            owner_pid,
            ..self.clone()
        }
    }

    pub(super) fn adoptable(&self, planned: &[Entry]) -> bool {
        self.complete
            && files(&self.entries) == files(planned)
            && self
                .entries
                .iter()
                .all(|entry| entry.on_disk() == OnDisk::Ours)
    }

    pub(super) fn touches_host(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.on_disk() == OnDisk::Ours)
    }

    pub(super) fn take_away(&self) -> TakenAway {
        let mut taken = TakenAway::default();
        for entry in self.entries.iter().rev() {
            let path = entry.path().to_path_buf();
            match entry.on_disk() {
                OnDisk::Absent => {}
                OnDisk::Other => taken.spared.push(path),
                OnDisk::Ours => match entry.remove() {
                    Ok(()) => {}
                    Err(error) if entry.is_folder() => {
                        log::debug!("{} stays: {error}", path.display());
                        taken.spared.push(path);
                    }
                    Err(error) => taken.failed.push(format!("{}: {error}", path.display())),
                },
            }
        }
        taken
    }
}

fn files(entries: &[Entry]) -> Vec<&Entry> {
    entries.iter().filter(|entry| !entry.is_folder()).collect()
}

impl SessionSnapshot for Record {
    const SCHEMA_VERSION: u32 = SCHEMA_VERSION;
    const SUBDIR: &'static str = crate::PLUGIN_ID;

    fn id(&self) -> &str {
        &self.id
    }

    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

pub(super) struct RouteClaim(pub(super) Record);

impl HostMutation for RouteClaim {
    type Snapshot = Record;

    fn owner(&self) -> &str {
        crate::PLUGIN_ID
    }

    fn id(&self) -> MutationId {
        RECORD_ID.to_string()
    }

    fn lifetime(&self) -> Lifetime {
        Lifetime::PortableSession
    }

    fn capture(&self) -> anyhow::Result<Record> {
        Ok(self.0.clone())
    }

    fn restore(record: Record) -> anyhow::Result<()> {
        let taken = record.take_away();
        for path in &taken.spared {
            log::warn!(
                "{} was left in place, because qol did not write it as it is now",
                path.display()
            );
        }
        if taken.failed.is_empty() {
            return Ok(());
        }
        anyhow::bail!(
            "could not remove part of the portal route: {}",
            taken.failed.join("; ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_ours_only_while_it_is_exactly_what_qol_wrote() {
        let root = tempfile::tempdir().unwrap();
        let file = Entry::File {
            path: root.path().join("a.conf"),
            content: "[a]\nb=c\n".into(),
        };
        let link = Entry::Link {
            path: root.path().join("b.portal"),
            target: root.path().join("system/b.portal"),
        };
        let folder = Entry::Folder {
            path: root.path().join("folder"),
        };
        for entry in [&file, &link, &folder] {
            assert_eq!(entry.on_disk(), OnDisk::Absent, "entry: {entry:?}");
            entry.put().unwrap();
            assert_eq!(entry.on_disk(), OnDisk::Ours, "entry: {entry:?}");
        }

        fs::write(file.path(), "[a]\nb=c\nd=e\n").unwrap();
        assert_eq!(file.on_disk(), OnDisk::Other);
        fs::remove_file(link.path()).unwrap();
        std::os::unix::fs::symlink(root.path().join("elsewhere"), link.path()).unwrap();
        assert_eq!(link.on_disk(), OnDisk::Other);
        fs::remove_file(link.path()).unwrap();
        fs::write(link.path(), "a file, not a link").unwrap();
        assert_eq!(link.on_disk(), OnDisk::Other);
        fs::remove_dir(folder.path()).unwrap();
        fs::write(folder.path(), "a file, not a folder").unwrap();
        assert_eq!(folder.on_disk(), OnDisk::Other);
    }

    #[test]
    fn a_record_survives_its_ledger_round_trip() {
        let record = Record::new(
            7,
            vec!["org.freedesktop.portal.Settings".into()],
            vec![
                Entry::Folder {
                    path: PathBuf::from("/a/b"),
                },
                Entry::File {
                    path: PathBuf::from("/a/b/c.conf"),
                    content: "x".into(),
                },
                Entry::Link {
                    path: PathBuf::from("/a/b/d.portal"),
                    target: PathBuf::from("/e/d.portal"),
                },
            ],
        )
        .completed();
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);
        assert_eq!(record.id(), RECORD_ID);
        assert_eq!(RouteClaim(record.clone()).id(), RECORD_ID);
        assert_eq!(RouteClaim(record).lifetime(), Lifetime::PortableSession);
    }
}
