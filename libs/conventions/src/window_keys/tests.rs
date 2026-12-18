use std::collections::HashSet;

use super::*;

fn passes_key_rule(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

#[test]
fn every_key_is_unique_and_a_valid_state_file_name() {
    let mut seen = HashSet::new();
    for key in ALL {
        assert!(passes_key_rule(key.as_str()), "{}", key.as_str());
        assert!(seen.insert(*key), "duplicate {}", key.as_str());
    }
    assert_eq!(seen.len(), 8);
}

#[test]
fn keys_keep_the_names_of_the_files_already_saved() {
    let names: Vec<&str> = ALL.iter().map(|key| key.as_str()).collect();
    assert_eq!(
        names,
        [
            "settings",
            "qol-explorer",
            "qol-cli-sessions",
            "qol-removeapp",
            "image-viewer",
            "qol-shot-editor",
            "launcher",
            "qol-performance-picker",
        ]
    );
}

#[test]
fn summoned_windows_come_to_the_active_screen_and_workspace_windows_stay() {
    let workspace: Vec<&str> = ALL
        .iter()
        .filter(|key| key.screen() == ScreenStrategy::Workspace)
        .map(|key| key.as_str())
        .collect();
    assert_eq!(
        workspace,
        ["qol-explorer", "image-viewer", "qol-shot-editor"]
    );
    assert_eq!(SETTINGS.screen(), ScreenStrategy::Summoned);
}
