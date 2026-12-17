use std::path::{Path, PathBuf};

use serde_json::Value;

const FOREGROUND: &str = "window foreground";
const OTHER_MEANS: &str = "foreground by other means";

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn entry(name: &str) -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners[name].take()
}

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::String(one) => vec![one.clone()],
        many => many
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect(),
    }
}

fn rust_sources(path: &Path, found: &mut Vec<String>) {
    if path.is_file() {
        found.push(std::fs::read_to_string(path).unwrap());
        return;
    }
    for item in std::fs::read_dir(path).unwrap() {
        let path = item.unwrap().path();
        if path.is_dir() || path.extension().is_some_and(|ext| ext == "rs") {
            rust_sources(&path, found);
        }
    }
}

fn sources_of(folders: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for folder in folders {
        rust_sources(&workspace().join(folder), &mut found);
    }
    found
}

fn names(source: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    source.match_indices(word).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let after = source[at + word.len()..].chars().next();
        !part(before) && !part(after)
    })
}

fn types(source: &str, text: &str) -> bool {
    source.contains(&format!("\"{text}\""))
}

fn every_exception_still_holds(entry: &Value) {
    let texts = strings(&entry["texts"]);
    for item in entry["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let text = item["text"].as_str().unwrap();
        let source = std::fs::read_to_string(workspace().join(path)).unwrap();
        let held = if texts.iter().any(|owned| owned == text) {
            types(&source, text)
        } else {
            names(&source, text)
        };
        assert!(held, "{path} no longer has {text}, so drop its exception");
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

#[test]
fn the_foreground_owners_are_the_strategies_and_the_primitives_they_call() {
    let owners = strings(&entry(FOREGROUND)["owner"]);
    assert_eq!(
        owners,
        [
            "libs/windowing/src/foreground/",
            "libs/windowing/src/platform/windows/",
            "libs/windowing/src/platform/linux/active_window.rs",
        ]
    );
    for owner in owners {
        assert!(workspace().join(&owner).exists(), "{owner}");
    }
}

#[test]
fn every_guarded_foreground_text_is_typed_by_an_owner() {
    let foreground = entry(FOREGROUND);
    let sources = sources_of(&strings(&foreground["owner"]));
    for text in strings(&foreground["texts"]) {
        assert!(
            sources.iter().any(|source| types(source, &text)),
            "no foreground owner types {text}, so it guards nothing it owns"
        );
    }
}

#[test]
fn every_guarded_foreground_path_is_named_by_an_owner() {
    let foreground = entry(FOREGROUND);
    let sources = sources_of(&strings(&foreground["owner"]));
    for path in strings(&foreground["paths"]) {
        assert!(
            sources.iter().any(|source| names(source, &path)),
            "no foreground owner names {path}, so it guards nothing it owns"
        );
    }
}

#[test]
fn the_foreground_advice_names_functions_the_facade_exports() {
    let foreground = entry(FOREGROUND);
    let advice = foreground["use"].as_str().unwrap();
    assert!(advice.starts_with("qol_windowing::foreground"), "{advice}");
    let facade =
        std::fs::read_to_string(workspace().join("libs/windowing/src/foreground/mod.rs")).unwrap();
    for function in ["request", "cancel", "cancel_pending", "wait", "front_self"] {
        assert!(names(advice, function), "the advice never names {function}");
        assert!(
            facade.contains(&format!("pub fn {function}(")),
            "qol_windowing::foreground has no pub fn {function}"
        );
    }
    let reader = std::fs::read_to_string(
        workspace().join("libs/windowing/src/platform/linux/active_window.rs"),
    )
    .unwrap();
    assert!(names(advice, "ActiveWindow"), "{advice}");
    assert!(reader.contains("pub struct ActiveWindow"));
}

#[test]
fn every_foreground_exception_still_names_its_text_and_says_why() {
    every_exception_still_holds(&entry(FOREGROUND));
}

#[test]
fn the_other_means_are_spellings_no_foreground_owner_uses() {
    let other = entry(OTHER_MEANS);
    let sources = sources_of(&strings(&entry(FOREGROUND)["owner"]));
    for text in strings(&other["texts"]) {
        assert!(
            !sources.iter().any(|source| types(source, &text)),
            "a foreground owner types {text}; move it to the {FOREGROUND} entry"
        );
    }
    for path in strings(&other["paths"]) {
        assert!(
            !sources.iter().any(|source| names(source, &path)),
            "a foreground owner names {path}; move it to the {FOREGROUND} entry"
        );
    }
}

#[test]
fn the_other_means_belong_to_the_guest_drivers_alone() {
    let other = entry(OTHER_MEANS);
    let owners = strings(&other["owner"]);
    assert_eq!(owners, ["tools/cli/src/commands/emu/"]);
    assert!(workspace().join(&owners[0]).is_dir());
    assert!(other["use"]
        .as_str()
        .unwrap()
        .starts_with("qol_windowing::foreground::request"));
}

#[test]
fn every_other_means_exception_still_names_its_text_and_says_why() {
    every_exception_still_holds(&entry(OTHER_MEANS));
}
