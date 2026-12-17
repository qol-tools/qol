use std::path::{Path, PathBuf};

use serde_json::Value;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn opener_entry() -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners["desktop opener"].take()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_string())
        .collect()
}

fn rust_sources(dir: &Path, found: &mut Vec<String>) {
    for item in std::fs::read_dir(dir).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(std::fs::read_to_string(&path).unwrap());
        }
    }
}

fn owner_sources() -> Vec<String> {
    let mut found = Vec::new();
    let owner = opener_entry()["owner"].as_str().unwrap().to_string();
    rust_sources(&workspace().join(owner), &mut found);
    found
}

#[test]
fn the_desktop_opener_is_owned_by_desktop_integration() {
    let owner = opener_entry()["owner"].as_str().unwrap().to_string();
    assert_eq!(owner, "libs/apps/src/desktop_integration/");
    assert!(workspace().join(&owner).join("mod.rs").is_file());
}

#[test]
fn every_guarded_opener_text_is_typed_by_the_owner() {
    let opener = opener_entry();
    let sources = owner_sources();
    for text in strings(&opener["texts"]) {
        let quoted = format!("\"{text}\"");
        assert!(
            sources.iter().any(|source| source.contains(&quoted)),
            "desktop integration no longer runs {text}"
        );
    }
    for prefix in strings(&opener["prefixes"]) {
        let opening = format!("\"{prefix}");
        assert!(
            sources.iter().any(|source| source.contains(&opening)),
            "desktop integration no longer builds an argument that starts with {prefix}"
        );
    }
}

#[test]
fn the_opener_advice_names_public_functions_of_the_owner() {
    let opener = opener_entry();
    let advice = opener["use"].as_str().unwrap();
    assert!(
        advice.starts_with("qol_apps::desktop_integration"),
        "{advice}"
    );
    let facade =
        std::fs::read_to_string(workspace().join("libs/apps/src/desktop_integration/mod.rs"))
            .unwrap();
    for function in [
        "open_with_default_app",
        "open_with_handler",
        "open_terminal_in",
        "reveal_in_file_manager",
    ] {
        assert!(
            advice.contains(function),
            "the advice never names {function}"
        );
        assert!(
            facade.contains(&format!("pub fn {function}(")),
            "qol_apps::desktop_integration has no pub fn {function}"
        );
    }
}

#[test]
fn every_opener_exception_still_types_its_text_and_says_why() {
    for item in opener_entry()["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let text = item["text"].as_str().unwrap();
        let source = std::fs::read_to_string(workspace().join(path)).unwrap();
        assert!(
            source.contains(&format!("\"{text}\"")),
            "{path} no longer has {text}, so drop its exception"
        );
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}
