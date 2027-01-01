use std::collections::BTreeMap;

use qol_gpui::{HintLabel, Word};

const LIST: &str = include_str!("../src/word.rs");

fn entries() -> Vec<(&'static str, &'static str)> {
    LIST.lines()
        .filter_map(|line| line.trim().strip_prefix("pub const "))
        .filter_map(|line| line.split_once(": Self = Self(\""))
        .map(|(name, text)| (name, text.trim_end_matches("\");")))
        .collect()
}

#[test]
fn one_word_has_one_name() {
    let mut names: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (name, text) in entries() {
        names.entry(text).or_default().push(name);
    }
    names.retain(|_, names| names.len() > 1);
    assert!(names.is_empty(), "the same word under two names: {names:?}");
    assert!(entries().contains(&("BACK", Word::BACK.text())));
}

#[test]
fn every_word_reads_as_plain_lowercase() {
    for (name, text) in entries() {
        assert!(
            !text.is_empty() && !text.contains(char::is_uppercase),
            "{name} reads {text:?}"
        );
        assert_eq!(text, text.trim().trim_end_matches(['.', '…']), "{name}");
    }
}

#[test]
fn a_plugin_label_reads_like_the_list() {
    let cases = [
        ("Open", "open"),
        ("Copy link…", "copy link"),
        ("Open in GitHub", "open in GitHub"),
        ("pin", "pin"),
        ("  ", ""),
        ("", ""),
    ];
    for (declared, read) in cases {
        assert_eq!(
            HintLabel::from_plugin(declared).text(),
            read,
            "{declared:?}"
        );
    }
}

#[test]
fn a_tool_or_a_place_joins_the_word() {
    assert_eq!(
        Word::UNINSTALL.with("Homebrew").text(),
        "uninstall with Homebrew"
    );
    assert_eq!(Word::OPEN.within("Files").text(), "open in Files");
    assert_eq!(
        HintLabel::from_plugin("Open").within("Files").text(),
        "open in Files"
    );
}
