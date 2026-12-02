use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::store::Store;

pub const SCHEMA: &str = "qol-memory-ingest-state-v1";

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FileState {
    pub offset: u64,
    pub size: u64,
    pub mtime_ms: u64,
    pub inode: u64,
    #[serde(default)]
    pub head: String,
    pub session: Option<String>,
    pub cwd: Option<String>,
    #[serde(default)]
    pub parser: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_question: Option<super::qa::Question>,
}

pub const SAVE_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct IngestState {
    files: BTreeMap<PathBuf, FileState>,
    dirty: bool,
    saved_at: Option<Instant>,
}

#[derive(serde::Deserialize)]
struct StateFile {
    schema: String,
    #[serde(default)]
    files: BTreeMap<PathBuf, FileState>,
}

#[derive(serde::Serialize)]
struct StateFileRef<'a> {
    schema: &'static str,
    files: &'a BTreeMap<PathBuf, FileState>,
}

impl IngestState {
    pub fn load(store: &Store) -> IngestState {
        let Ok(text) = std::fs::read_to_string(store.ingest_state_path()) else {
            return IngestState::default();
        };
        let Ok(parsed) = serde_json::from_str::<StateFile>(&text) else {
            return IngestState::default();
        };
        if parsed.schema != SCHEMA {
            return IngestState::default();
        }
        IngestState {
            files: parsed.files,
            ..IngestState::default()
        }
    }

    pub fn get(&self, path: &Path) -> Option<&FileState> {
        self.files.get(path)
    }

    pub fn set(&mut self, path: &Path, state: FileState) {
        self.files.insert(path.to_path_buf(), state);
        self.dirty = true;
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self, store: &Store) -> anyhow::Result<()> {
        let mut text = serde_json::to_vec(&StateFileRef {
            schema: SCHEMA,
            files: &self.files,
        })?;
        text.push(b'\n');
        qol_fs::atomic_write(&store.ingest_state_path(), &text)?;
        self.dirty = false;
        self.saved_at = Some(Instant::now());
        Ok(())
    }

    pub fn save_if_due(&mut self, store: &Store) -> anyhow::Result<()> {
        let due = self
            .saved_at
            .is_none_or(|saved_at| saved_at.elapsed() >= SAVE_INTERVAL);
        if self.dirty && due {
            self.save(store)?;
        }
        Ok(())
    }

    pub fn flush(&mut self, store: &Store) -> anyhow::Result<()> {
        if self.dirty {
            self.save(store)?;
        }
        Ok(())
    }
}

pub fn inode_of(metadata: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::ino(metadata)
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        0
    }
}

pub const HEAD_BYTES: u64 = 256;

pub fn head_of(path: &Path) -> String {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut head = Vec::new();
    if file.take(HEAD_BYTES).read_to_end(&mut head).is_err() {
        return String::new();
    }
    head.iter().map(|byte| format!("{byte:02x}")).collect()
}
