use std::path::{Path, PathBuf};

use serde_json::Value;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn clipboard_entry() -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners["clipboard tools"].take()
}

#[test]
fn rulebook_owner_is_this_crate() {
    let owner = clipboard_entry()["owner"].as_str().unwrap().to_string();
    assert_eq!(owner, "libs/clipboard-owner/src/");
    assert!(workspace().join(&owner).join("lib.rs").is_file());
}

#[test]
fn the_tool_the_owner_still_runs_is_guarded() {
    let owner = clipboard_entry();
    let source = std::fs::read_to_string(
        workspace().join("libs/clipboard-owner/src/platform/linux/wayland.rs"),
    )
    .unwrap();
    let guarded: Vec<&str> = owner["texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|text| text.as_str().unwrap())
        .collect();
    assert!(source.contains("const TOOL: &str = \"wl-copy\";"));
    for tool in ["wl-copy", "xclip", "xsel"] {
        assert!(guarded.contains(&tool), "{tool} is not guarded");
    }
}

#[test]
fn the_advice_names_the_functions_of_the_owner() {
    let lib = std::fs::read_to_string(workspace().join("libs/clipboard-owner/src/lib.rs")).unwrap();
    let entry = clipboard_entry();
    let advice = entry["use"].as_str().unwrap();
    for name in ["put_text", "put_png", "put_files"] {
        assert!(advice.contains(name), "the advice never names {name}");
        assert!(lib.contains(&format!("pub fn {name}(")), "{name} is gone");
    }
}
