use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub at_ms: u64,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u32>,
    #[serde(flatten)]
    pub event: Event,
}

impl Entry {
    pub fn now(window: Window, event: Event) -> Self {
        Self {
            at_ms: now_ms(),
            pid: std::process::id(),
            window: Some(window.number()),
            event,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Window(u32);

static NEXT_WINDOW: AtomicU32 = AtomicU32::new(1);

impl Window {
    pub fn next() -> Self {
        Self(NEXT_WINDOW.fetch_add(1, Ordering::Relaxed))
    }

    pub fn number(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Entered {
        folder: String,
        via: Via,
    },
    Acted {
        act: Act,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<Mode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        of: Option<Act>,
        outcome: Outcome,
        items: usize,
        #[serde(default, skip_serializing_if = "is_zero")]
        failed: usize,
        folder: String,
    },
    Opened(Phases),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Phases {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_ready_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn_ms: Option<u64>,
    pub shown_ms: u64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub kept_ready: bool,
}

impl Event {
    pub fn entered(folder: &Path, via: Via) -> Self {
        Self::Entered {
            folder: folder.to_string_lossy().into_owned(),
            via,
        }
    }

    pub fn acted(act: Act, folder: &Path, done: Done) -> Self {
        Self::Acted {
            act,
            mode: done.mode,
            of: done.of,
            outcome: done.outcome,
            items: done.items,
            failed: done.failed,
            folder: folder.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Done {
    pub outcome: Outcome,
    pub items: usize,
    pub failed: usize,
    pub mode: Option<Mode>,
    pub of: Option<Act>,
}

impl Done {
    pub fn counted(items: usize, failed: usize) -> Self {
        let outcome = match (items, failed) {
            (_, 0) => Outcome::Done,
            (0, _) => Outcome::Failed,
            _ => Outcome::Partial,
        };
        Self {
            outcome,
            items,
            failed,
            ..Self::default()
        }
    }

    pub fn ended(outcome: Outcome, items: usize) -> Self {
        Self {
            outcome,
            items,
            ..Self::default()
        }
    }

    pub fn in_mode(self, mode: Option<Mode>) -> Self {
        Self { mode, ..self }
    }

    pub fn undoing(self, of: Option<Act>) -> Self {
        Self { of, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    Start,
    Key,
    Click,
    Menu,
    PathField,
    Pin,
    Drive,
    Crumb,
    Back,
    Forward,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Copy,
    Cut,
    Paste,
    Drop,
    Duplicate,
    Trash,
    Delete,
    Rename,
    NewFolder,
    NewFile,
    Undo,
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Done,
    Partial,
    Failed,
    Stopped,
    Cancelled,
}

impl Via {
    pub fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Key => "key",
            Self::Click => "click",
            Self::Menu => "menu",
            Self::PathField => "path_field",
            Self::Pin => "pin",
            Self::Drive => "drive",
            Self::Crumb => "crumb",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Up => "up",
        }
    }
}

impl Act {
    pub fn key(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Cut => "cut",
            Self::Paste => "paste",
            Self::Drop => "drop",
            Self::Duplicate => "duplicate",
            Self::Trash => "trash",
            Self::Delete => "delete",
            Self::Rename => "rename",
            Self::NewFolder => "new_folder",
            Self::NewFile => "new_file",
            Self::Undo => "undo",
            Self::Redo => "redo",
        }
    }
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Move => "move",
        }
    }
}

impl Outcome {
    pub fn key(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Cancelled => "cancelled",
        }
    }
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
