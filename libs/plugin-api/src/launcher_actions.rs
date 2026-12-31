use crate::launcher_list;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const ACTIONS_FILE_NAME: &str = "launcher-actions.json";

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ActionEntry {
    pub plugin_id: String,
    pub plugin: String,
    pub action: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default)]
    pub toggles: bool,
}

impl ActionEntry {
    pub fn key(&self) -> String {
        format!("{}/{}", self.plugin_id, self.action)
    }
}

pub fn actions_path() -> Option<PathBuf> {
    launcher_list::path(ACTIONS_FILE_NAME)
}

pub fn write_actions(path: &Path, entries: &[ActionEntry]) -> io::Result<()> {
    launcher_list::write(path, entries)
}

pub fn read_actions(path: &Path) -> Vec<ActionEntry> {
    launcher_list::read(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_through_a_file_in_a_new_directory() {
        let dir = std::env::temp_dir().join(format!(
            "qol-plugin-api-launcher-actions-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(ACTIONS_FILE_NAME);
        let entries = vec![ActionEntry {
            plugin_id: "qol-sound".to_string(),
            plugin: "Sound".to_string(),
            action: "toggle-mute".to_string(),
            label: "Toggle output mute".to_string(),
            picture: Some("speaker:muted".to_string()),
            toggles: true,
        }];

        write_actions(&path, &entries).unwrap();

        assert_eq!(read_actions(&path), entries);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
