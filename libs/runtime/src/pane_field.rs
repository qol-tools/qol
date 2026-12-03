//! Pane field vocabulary.
//!
//! `PaneField` is the closed-set serde rename map that pins the wire
//! vocabulary of plugin manifests (parsed by qol-plugin-api).
//! qol-plugin-api re-exports `PaneField`; the canonical definition
//! lives here because qol-plugin-api already depends on qol-runtime and
//! the reverse direction would cycle.

use serde::{Deserialize, Serialize};

/// Fields a plugin may declare it needs from a pane snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PaneField {
    #[serde(rename = "foreground.exe")]
    ForegroundExe,
    #[serde(rename = "foreground.pid")]
    ForegroundPid,
    #[serde(rename = "foreground.cwd")]
    ForegroundCwd,
    #[serde(rename = "foreground.argv")]
    ForegroundArgv,
    /// Full argv (every element, untruncated). Requires this *in
    /// addition* to `ForegroundArgv` so a plugin that only needs the
    /// program path does not also see secrets embedded in later argv
    /// elements.
    #[serde(rename = "foreground.argv-full")]
    ForegroundArgvFull,
    #[serde(rename = "title")]
    Title,
    #[serde(rename = "cwd")]
    Cwd,
}
