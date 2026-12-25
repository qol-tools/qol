use std::path::Path;

use qol_platform::Os;
use serde_json::Value;

fn entry(name: &str) -> Value {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = std::fs::read_to_string(root.join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners[name].take()
}

fn os_entry() -> Value {
    entry("os")
}

fn display_entry() -> Value {
    entry("display server")
}

fn strings(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap())
        .collect()
}

fn assert_exceptions_hold(entry: &Value) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for item in entry["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let text = item["text"].as_str().unwrap();
        let source = std::fs::read_to_string(root.join(path)).unwrap();
        assert!(
            source.contains(&format!("\"{text}\"")),
            "{path} no longer has {text}"
        );
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

#[test]
fn rulebook_names_match_os() {
    assert_eq!(strings(&os_entry()["names"]), Os::ALL.map(Os::name));
}

#[test]
fn rulebook_labels_match_os() {
    assert_eq!(strings(&os_entry()["labels"]), Os::ALL.map(Os::label));
}

#[test]
fn rulebook_owner_is_the_os_module() {
    let owner = os_entry()["owner"].as_str().unwrap().to_string();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(owner, "libs/platform/src/os/");
    assert!(root.join(&owner).join("mod.rs").is_file());
}

#[test]
fn every_exception_names_a_file_that_exists() {
    assert_exceptions_hold(&os_entry());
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

#[test]
fn display_rulebook_owner_is_the_platform_crate() {
    let owner = display_entry()["owner"].as_str().unwrap().to_string();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(owner, "libs/platform/src/");
    assert!(root.join(&owner).join("lib.rs").is_file());
}

#[test]
fn every_display_text_is_read_by_the_owner() {
    let display = display_entry();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    rust_sources(&root.join(display["owner"].as_str().unwrap()), &mut sources);
    for text in strings(&display["texts"]) {
        let quoted = format!("\"{text}\"");
        assert!(
            sources.iter().any(|source| source.contains(&quoted)),
            "the display server owner no longer reads {text}"
        );
    }
}

#[test]
fn every_display_exception_names_a_file_that_exists() {
    assert_exceptions_hold(&display_entry());
}

const PRESSES_OWNER: &str = "libs/platform/src/presses/";
const HOOKS_PRIMITIVE: &str = "libs/platform/src/native/platform/windows/hooks.rs";

fn presses_entry() -> Value {
    entry("input presses")
}

fn names(source: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    source.match_indices(word).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let after = source[at + word.len()..].chars().next();
        !part(before) && !part(after)
    })
}

fn presses_owner_sources() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    rust_sources(&root.join(PRESSES_OWNER), &mut sources);
    sources
}

#[test]
fn the_presses_are_owned_by_the_presses_module_and_the_hook_primitive() {
    let entry = presses_entry();
    let owners = strings(&entry["owner"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert_eq!(owners, [PRESSES_OWNER, HOOKS_PRIMITIVE]);
    assert!(root.join(PRESSES_OWNER).join("mod.rs").is_file());
    assert!(root.join(HOOKS_PRIMITIVE).is_file());
}

#[test]
fn every_way_a_press_strategy_observes_is_guarded() {
    let entry = presses_entry();
    let guarded = strings(&entry["paths"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let strategies = root.join(PRESSES_OWNER).join("platform");
    for file in ["macos.rs", "linux.rs", "windows.rs"] {
        let source = std::fs::read_to_string(strategies.join(file)).unwrap();
        assert!(
            guarded.iter().any(|path| names(&source, path)),
            "the entry guards nothing {file} observes presses with"
        );
    }
    let hooks = std::fs::read_to_string(root.join(HOOKS_PRIMITIVE)).unwrap();
    assert!(guarded.iter().any(|path| names(&hooks, path)));
}

#[test]
fn the_polled_press_clocks_are_retired_everywhere_the_owner_included() {
    let entry = presses_entry();
    let guarded = strings(&entry["paths"]);
    let retired = strings(&entry["calls"]);
    assert!(!retired.is_empty());
    assert!(strings(&entry["entry_points"]).is_empty());
    let sources = presses_owner_sources();
    for clock in retired {
        assert!(guarded.contains(&clock), "the entry must refuse {clock}");
        assert!(
            sources.iter().all(|source| !names(source, clock)),
            "the press owner reads {clock}, which updates on a slow tick and misses a fresh press"
        );
    }
}

#[test]
fn the_presses_advice_names_the_api_the_crate_exports() {
    let entry = presses_entry();
    let advice = entry["use"].as_str().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lib = std::fs::read_to_string(root.join("libs/platform/src/lib.rs")).unwrap();
    let sources = presses_owner_sources();
    assert!(
        advice.starts_with("qol_platform::watch_presses()"),
        "{advice}"
    );
    for exported in ["watch_presses", "InputMark", "PressSubscription"] {
        assert!(
            advice.contains(exported),
            "the advice never names {exported}"
        );
        assert!(names(&lib, exported), "lib.rs does not export {exported}");
    }
    for function in ["watch_presses", "now", "presses"] {
        assert!(
            advice.contains(&format!("{function}()")),
            "the advice never names {function}()"
        );
        assert!(
            sources
                .iter()
                .any(|source| source.contains(&format!("pub fn {function}("))),
            "the press owner has no pub fn {function}"
        );
    }
}

fn assert_guarded_exceptions_hold(entry: &Value) {
    let texts = strings(&entry["texts"]);
    let paths = strings(&entry["paths"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for item in entry["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let text = item["text"].as_str().unwrap();
        let source = std::fs::read_to_string(root.join(path)).unwrap();
        let quoted = texts.contains(&text) && source.contains(&format!("\"{text}\""));
        let named = paths.contains(&text) && names(&source, text);
        let held = quoted || named;
        assert!(held, "{path} no longer has {text}, so drop its exception");
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

#[test]
fn every_presses_exception_still_holds() {
    assert_guarded_exceptions_hold(&presses_entry());
}

const CURSOR_OWNER: &str = "libs/platform/src/native/platform/cursor/";

#[test]
fn every_cursor_exception_still_holds() {
    assert_guarded_exceptions_hold(&entry("cursor position"));
}

#[test]
fn the_cursor_advice_names_the_api_the_owner_exports() {
    let entry = entry("cursor position");
    let advice = entry["use"].as_str().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let owner = std::fs::read_to_string(root.join(CURSOR_OWNER).join("linux.rs")).unwrap();
    assert!(strings(&entry["owner"]).contains(&CURSOR_OWNER));
    for (function, call) in [
        ("on", "CursorInUse::on("),
        ("read", "read("),
        ("warp", "warp("),
        ("of", "Pointer::of("),
    ] {
        assert!(advice.contains(call), "the advice never names {call}");
        assert!(
            names(&owner, &format!("pub fn {function}")),
            "the cursor owner has no pub fn {function}"
        );
    }
}

#[test]
fn the_vendored_window_layer_reads_the_cursor_through_its_owner() {
    let entry = entry("cursor position");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = Vec::new();
    rust_sources(
        &root.join("vendor/gpui/src/platform/linux/x11"),
        &mut sources,
    );
    assert!(sources.iter().any(|source| names(source, "CursorInUse")));
    for read in strings(&entry["paths"]) {
        assert!(
            sources.iter().all(|source| !names(source, read)),
            "vendored gpui reads the cursor by hand with {read}"
        );
    }
}

#[test]
fn every_screen_picture_exception_still_holds() {
    assert_guarded_exceptions_hold(&entry("screen picture"));
}

#[test]
fn the_screen_grab_hides_the_drawn_cursors() {
    let entry = entry("screen picture");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let owners = strings(&entry["owner"]);
    let call = "without_drawn_cursors";
    assert!(entry["use"].as_str().unwrap().contains(call));
    let [hides, grabs] = owners[..] else {
        panic!("the entry names the hiding module and the grabbing file");
    };
    let hides = std::fs::read_to_string(root.join(hides).join("linux.rs")).unwrap();
    let grabs = std::fs::read_to_string(root.join(grabs)).unwrap();
    assert!(names(&hides, &format!("pub fn {call}")));
    assert!(names(&grabs, call), "the grab no longer hides the cursors");
}
