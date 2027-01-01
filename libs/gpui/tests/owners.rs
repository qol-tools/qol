use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use qol_gpui::ActionMark;
use serde_json::Value;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn chrome_entry() -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners["window chrome"].take()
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
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(std::fs::read_to_string(&path).unwrap());
        }
    }
}

fn owner_sources() -> Vec<String> {
    let mut found = Vec::new();
    for folder in strings(&chrome_entry()["owner"]) {
        rust_sources(&workspace().join(folder), &mut found);
    }
    found
}

fn defines(source: &str, function: &str) -> bool {
    source.contains(&format!("fn {function}("))
}

#[test]
fn rulebook_owners_are_the_window_platform_folders() {
    let folders = strings(&chrome_entry()["owner"]);
    assert_eq!(
        folders,
        [
            "libs/gpui/src/popup_window/platform/",
            "libs/gpui/src/platform/",
            "libs/platform/src/native/platform/overlay/"
        ]
    );
    for folder in folders {
        assert!(
            workspace().join(&folder).join("mod.rs").is_file(),
            "{folder}"
        );
    }
}

#[test]
fn every_entry_point_is_defined_in_an_owner_folder() {
    let sources = owner_sources();
    for function in strings(&chrome_entry()["entry_points"]) {
        assert!(
            sources.iter().any(|source| defines(source, &function)),
            "{function} is not defined in the window chrome owners"
        );
    }
}

#[test]
fn every_exception_names_a_function_that_exists() {
    for item in chrome_entry()["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let function = item["text"].as_str().unwrap();
        let source = std::fs::read_to_string(workspace().join(path)).unwrap();
        assert!(
            defines(&source, function),
            "{path} no longer has {function}"
        );
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

fn marks_entry() -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners["action marks"].take()
}

fn drawn_by_marks() -> BTreeSet<String> {
    ActionMark::ALL
        .iter()
        .flat_map(|mark| mark.drawn_by().iter().map(|item| item.to_string()))
        .collect()
}

#[test]
fn action_marks_are_owned_by_the_kit() {
    assert_eq!(marks_entry()["owner"].as_str(), Some("libs/gpui/"));
}

#[test]
fn action_mark_paths_are_what_the_marks_draw_with() {
    let listed: BTreeSet<String> = strings(&marks_entry()["paths"]).into_iter().collect();
    assert_eq!(listed, drawn_by_marks());
}

#[test]
fn every_action_mark_path_names_a_kit_item() {
    let kit = workspace().join("libs/gpui/src");
    for item in drawn_by_marks() {
        let (owner, name) = item.split_once("::").unwrap();
        let (file, shape) = match owner {
            "Icon" => ("icon.rs", format!("Self::{name} =>")),
            "pictures" => ("pictures/raster.rs", format!("pub fn {name}(")),
            "Busy" => ("busy.rs", format!("pub fn {name}(")),
            other => panic!("{item}: no kit file draws {other}"),
        };
        let source = std::fs::read_to_string(kit.join(file)).unwrap();
        assert!(
            source.contains(&shape),
            "{item} is not in libs/gpui/src/{file}"
        );
    }
}

fn scroll_entry() -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners["scroll geometry"].take()
}

#[test]
fn scroll_geometry_is_owned_by_the_shared_scroll_files() {
    let files = strings(&scroll_entry()["owner"]);
    assert_eq!(
        files,
        ["libs/gpui/src/scrollbar.rs", "libs/gpui/src/scroll_list.rs"]
    );
    for file in files {
        assert!(workspace().join(&file).is_file(), "{file}");
    }
}

#[test]
fn every_scroll_geometry_path_is_a_gpui_scroll_method() {
    let elements = workspace().join("vendor/gpui/src/elements");
    let sources: Vec<String> = ["div.rs", "list.rs"]
        .iter()
        .map(|file| std::fs::read_to_string(elements.join(file)).unwrap())
        .collect();
    for name in strings(&scroll_entry()["paths"]) {
        assert!(
            sources
                .iter()
                .any(|source| source.contains(&format!("pub fn {name}("))),
            "{name} is not a scroll method in vendor/gpui/src/elements"
        );
    }
}

#[test]
fn scroll_geometry_names_kit_items_that_exist() {
    let entry = scroll_entry();
    let named = entry["use"].as_str().unwrap();
    let kit = workspace().join("libs/gpui/src");
    for (file, shape, item) in [
        ("kit.rs", "pub fn scroll_cue(", "scroll_cue"),
        ("scrollbar.rs", "pub enum ScrollSource", "ScrollSource"),
        (
            "scroll_list.rs",
            "pub struct SelectionScroll",
            "SelectionScroll",
        ),
        ("scroll_list.rs", "pub struct ScrollList", "ScrollList"),
        (
            "scroll_list.rs",
            "pub fn scroll_handle_by(",
            "scroll_handle_by",
        ),
    ] {
        assert!(named.contains(item), "the use text does not name {item}");
        let source = std::fs::read_to_string(kit.join(file)).unwrap();
        assert!(
            source.contains(shape),
            "{item} is not in libs/gpui/src/{file}"
        );
    }
}

#[test]
fn every_scroll_geometry_exception_says_why() {
    for item in scroll_entry()["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        assert!(workspace().join(path).is_file(), "{path}");
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

fn entry(name: &str) -> Value {
    let text = std::fs::read_to_string(workspace().join(".qac/owners.json")).unwrap();
    let mut owners: Value = serde_json::from_str(&text).unwrap();
    owners[name].take()
}

fn names(source: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    source.match_indices(word).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let after = source[at + word.len()..].chars().next();
        !part(before) && !part(after)
    })
}

fn folder_sources(folder: &str) -> Vec<String> {
    let mut found = Vec::new();
    rust_sources(&workspace().join(folder), &mut found);
    found
}

fn read(relative: &str) -> String {
    std::fs::read_to_string(workspace().join(relative)).unwrap()
}

fn every_exception_is_kept_honest(entry: &Value, word_of: impl Fn(&Value) -> String) {
    for item in entry["allow"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let word = word_of(item);
        assert!(
            names(&read(path), &word),
            "{path} no longer names {word}, so drop its exception"
        );
        assert!(
            item["why"].as_str().is_some_and(|why| !why.is_empty()),
            "{path} needs a why"
        );
    }
}

#[test]
fn window_input_is_owned_by_the_kit_and_the_overlay_sources() {
    let window_input = entry("window input");
    assert_eq!(
        strings(&window_input["owner"]),
        [
            "libs/gpui/src/",
            "libs/platform/src/native/platform/overlay/"
        ]
    );
    assert!(workspace().join("libs/gpui/src/lib.rs").is_file());
    assert!(workspace()
        .join("libs/platform/src/native/platform/overlay/mod.rs")
        .is_file());
    assert_eq!(window_input["scope"].as_str(), Some("production"));
}

#[test]
fn every_window_input_path_is_still_used_by_the_kit() {
    let sources = folder_sources("libs/gpui/src/");
    for path in strings(&entry("window input")["paths"]) {
        assert!(
            sources.iter().any(|source| names(source, &path)),
            "{path} is not used in libs/gpui/src, so drop it from the window input entry"
        );
    }
}

#[test]
fn window_input_names_kit_items_that_exist() {
    let window_input = entry("window input");
    let named = window_input["use"].as_str().unwrap();
    for (file, shape, item) in [
        (
            "libs/gpui/src/monitor_frame/mod.rs",
            "pub struct MonitorFrame",
            "MonitorFrame",
        ),
        (
            "libs/platform/src/native/platform/overlay/linux.rs",
            "pub fn pass_clicks_through",
            "pass_clicks_through",
        ),
        (
            "libs/gpui/src/toast/shape.rs",
            "set_input_region",
            "input region",
        ),
    ] {
        assert!(named.contains(item), "the use text does not name {item}");
        assert!(read(file).contains(shape), "{item} is not in {file}");
    }
}

#[test]
fn every_window_adapter_can_show_a_window_that_lets_clicks_through() {
    let folder = workspace().join("libs/gpui/src/popup_window/platform");
    let adapters: Vec<_> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .filter(|path| path.file_name().is_some_and(|name| name != "mod.rs"))
        .collect();
    assert_eq!(adapters.len(), 4);
    for adapter in adapters {
        let source = std::fs::read_to_string(&adapter).unwrap();
        assert!(
            defines(&source, "show_window_passive_by_title"),
            "{} has no passive show",
            adapter.display()
        );
    }
}

#[test]
fn every_window_input_exception_says_why() {
    every_exception_is_kept_honest(&entry("window input"), |item| {
        item["text"].as_str().unwrap().to_string()
    });
}

#[test]
fn the_system_palette_is_owned_by_the_kit_and_the_theme() {
    let palette = entry("system palette");
    assert_eq!(
        strings(&palette["owner"]),
        ["libs/gpui/src/", "libs/theme/src/"]
    );
    for folder in strings(&palette["owner"]) {
        assert!(
            workspace().join(&folder).join("lib.rs").is_file(),
            "{folder}"
        );
    }
    assert_eq!(palette["scope"].as_str(), Some("production"));
}

#[test]
fn the_system_palette_path_is_the_theme_reader_the_theme_defines() {
    let palette = entry("system palette");
    let paths = strings(&palette["paths"]);
    assert_eq!(paths, ["runtime_theme"]);
    assert!(defines(&read("libs/theme/src/lib.rs"), &paths[0]));
}

#[test]
fn the_kit_reads_the_runtime_theme_for_every_window() {
    let named = entry("system palette")["use"].as_str().unwrap().to_string();
    for (file, shape, item) in [
        (
            "libs/gpui/src/kit.rs",
            "pub fn kit()",
            "qol_gpui::kit::kit()",
        ),
        (
            "libs/gpui/src/selection_frame.rs",
            "pub fn frame(",
            "qol_gpui::selection_frame",
        ),
    ] {
        assert!(named.contains(item), "the use text does not name {item}");
        let source = read(file);
        assert!(source.contains(shape), "{item} is not in {file}");
        assert!(
            names(&source, "runtime_theme"),
            "{file} no longer reads the runtime theme"
        );
    }
}

#[test]
fn every_system_palette_exception_says_why() {
    every_exception_is_kept_honest(&entry("system palette"), |item| {
        item["text"].as_str().unwrap().to_string()
    });
}

#[test]
fn the_apply_step_is_owned_by_the_commit_module() {
    let apply = entry("apply step");
    assert_eq!(
        apply["owner"].as_str(),
        Some("libs/gpui/src/settings_panel/commit/")
    );
    assert!(workspace()
        .join("libs/gpui/src/settings_panel/commit/mod.rs")
        .is_file());
    assert_eq!(apply["scope"].as_str(), Some("production"));
}

#[test]
fn the_apply_step_guards_the_retired_words_and_every_word_the_module_owns() {
    use qol_gpui::settings_panel::commit::words;

    let texts = strings(&entry("apply step")["texts"]);
    for retired in ["Apply", "apply", "Apply changes", "Save", "save"] {
        assert!(
            texts.iter().any(|text| text == retired),
            "{retired} is not guarded"
        );
    }
    for owned in [
        words::CONFIRM.text(),
        words::SAVE_QUESTION_TITLE,
        words::SAVE_ANSWER,
        words::SAVE_VERB.text(),
        words::DISCARD_ANSWER,
    ] {
        assert!(
            texts.iter().any(|text| text == owned),
            "{owned} is owned by commit::words but not guarded"
        );
    }
}

#[test]
fn the_apply_step_owner_folder_keeps_every_owned_word_as_a_literal() {
    let sources = folder_sources("libs/gpui/src/settings_panel/commit/");
    for text in [
        "save",
        "Save changes",
        "save changes",
        "Discard changes",
        "Apply",
        "apply",
        "Apply changes",
    ] {
        let literal = format!("\"{text}\"");
        assert!(
            sources.iter().any(|source| source.contains(&literal)),
            "{literal} is not in the commit folder, so drop it from the apply step entry"
        );
    }
}

#[test]
fn the_apply_step_use_text_names_the_commit_items_that_exist() {
    let named = entry("apply step")["use"].as_str().unwrap().to_string();
    for (file, shape, item) in [
        (
            "libs/gpui/src/settings_panel/commit/settle.rs",
            "pub struct Settle",
            "Settle",
        ),
        (
            "libs/gpui/src/settings_panel/commit/words.rs",
            "pub const CONFIRM",
            "commit::words",
        ),
    ] {
        assert!(named.contains(item), "the use text does not name {item}");
        assert!(read(file).contains(shape), "{item} is not in {file}");
    }
}

#[test]
fn every_apply_step_exception_still_names_its_text_and_says_why() {
    every_exception_is_kept_honest(&entry("apply step"), |item| {
        format!("\"{}\"", item["text"].as_str().unwrap())
    });
}

#[test]
fn the_popup_focus_retry_is_owned_by_the_gpui_popup_sources() {
    let retry = entry("popup focus retry");
    let owners = strings(&retry["owner"]);
    assert_eq!(
        owners,
        ["libs/gpui/src/platform/", "libs/gpui/src/popup_window/"]
    );
    for owner in &owners {
        assert!(workspace().join(owner).join("mod.rs").is_file(), "{owner}");
    }
    let sources: Vec<String> = owners
        .iter()
        .flat_map(|owner| folder_sources(owner))
        .collect();
    for path in strings(&retry["paths"]) {
        assert!(
            sources
                .iter()
                .any(|source| source.contains(&format!("pub fn {path}<"))),
            "no popup focus retry owner defines {path}"
        );
    }
}

#[test]
fn the_popup_focus_retry_advice_names_the_popup_entry_point_that_exists() {
    let retry = entry("popup focus retry");
    let advice = retry["use"].as_str().unwrap();
    assert!(
        advice.starts_with("qol_gpui::popup_window::reassert_focus_until_held"),
        "{advice}"
    );
    assert!(read("libs/gpui/src/popup_window/mod.rs").contains("pub fn reassert_focus_until_held("));
    assert!(
        names(advice, "qol_windowing::foreground::request"),
        "{advice}"
    );
}

#[test]
fn every_popup_focus_retry_exception_still_names_the_driver_and_says_why() {
    every_exception_is_kept_honest(&entry("popup focus retry"), |item| {
        item["text"].as_str().unwrap().to_string()
    });
}

#[test]
fn focus_requests_are_owned_by_the_popup_platform_alone() {
    let focus = entry("focus requests");
    assert_eq!(
        focus["owner"].as_str(),
        Some("libs/gpui/src/popup_window/platform/")
    );
    assert!(focus["use"]
        .as_str()
        .unwrap()
        .starts_with("qol_windowing::foreground::request"));
}

#[test]
fn the_popup_reaches_the_foreground_owner_only_through_its_listed_exceptions() {
    let foreground = entry("window foreground");
    let popup = "libs/gpui/src/popup_window/platform/";
    let excepted: BTreeSet<String> = foreground["allow"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["path"].as_str().unwrap().starts_with(popup))
        .map(|item| item["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        excepted,
        BTreeSet::from(
            [
                "hand_front_back",
                "post_activation_request",
                "raise_to_foreground"
            ]
            .map(str::to_string)
        )
    );
}

#[test]
fn page_failure_rules_follow_what_the_settings_panel_declares() {
    let prefixes = strings(&entry("failure words")["prefixes"]);
    for text in [
        qol_gpui::settings_panel::failure::LOAD_FAILED,
        qol_gpui::settings_panel::failure::ACTION_FAILED,
    ] {
        assert!(
            prefixes.iter().any(|prefix| text.starts_with(prefix)),
            "{text}"
        );
    }
    let notice = std::any::type_name::<qol_gpui::settings_panel::components::SettingsFeedback>();
    assert_eq!(
        strings(&entry("page notices")["paths"]),
        [notice.rsplit("::").next().unwrap()]
    );
}
