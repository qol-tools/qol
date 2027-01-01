mod behavior;
mod detail;
mod rows;

pub use behavior::{FlowEnter, FlowPanel};
pub use detail::{DetailText, FlowDetail};
pub use rows::{thumb_url, Badge, FlowRow, FlowRows, Preview, Tag, Tone};

use crate::launcher_list;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const FLOWS_FILE_NAME: &str = "launcher-flows.json";

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct FlowEntry {
    pub plugin_id: String,
    pub title: String,
    pub prompt: String,
    pub query: String,
    #[serde(default)]
    pub row_actions: Vec<qol_config::contract::RowActionSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub enter: FlowEnter,
    #[serde(default)]
    pub panel: FlowPanel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub fn flows_path() -> Option<PathBuf> {
    launcher_list::path(FLOWS_FILE_NAME)
}

pub fn write_flows(path: &Path, entries: &[FlowEntry]) -> io::Result<()> {
    launcher_list::write(path, entries)
}

pub fn read_flows(path: &Path) -> Vec<FlowEntry> {
    launcher_list::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qol-plugin-api-launcher-flows-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sample_entries() -> Vec<FlowEntry> {
        vec![FlowEntry {
            plugin_id: "qol-memory".to_string(),
            title: "qol memory".to_string(),
            prompt: "Ask memory".to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: Some(PathBuf::from("/icons/memory.svg")),
            enter: FlowEnter::Copy,
            panel: FlowPanel::Preview,
            detail: Some("detail".to_string()),
        }]
    }

    #[test]
    fn flows_round_trip_through_a_temp_file() {
        let dir = temp_path("round-trip");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FLOWS_FILE_NAME);
        let entries = sample_entries();

        write_flows(&path, &entries).unwrap();

        assert_eq!(read_flows(&path), entries);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entries_written_before_enter_and_panel_read_as_defaults() {
        let raw = r#"[{"plugin_id":"qol-memory","title":"qol memory","prompt":"Ask memory","query":"rows"}]"#;

        let entries: Vec<FlowEntry> = serde_json::from_str(raw).unwrap();

        assert_eq!(entries[0].enter, FlowEnter::Detail);
        assert_eq!(entries[0].panel, FlowPanel::None);
        assert_eq!(entries[0].detail, None);
    }

    #[test]
    fn read_flows_tolerates_missing_and_garbage() {
        let dir = temp_path("missing-and-garbage");
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.json");
        let garbage = dir.join("garbage.json");
        std::fs::write(&garbage, b"{ not json").unwrap();

        assert!(read_flows(&missing).is_empty());
        assert!(read_flows(&garbage).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
