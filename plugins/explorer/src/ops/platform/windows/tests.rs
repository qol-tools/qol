use std::fs;

use super::*;
use crate::ops::bin::{BinError, Held};
use crate::ops::print::Print;

fn forbidden(name: &str) -> String {
    match name_problem(name) {
        Some(NameProblem::Forbidden(reason)) => reason,
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn name_rules_explain_each_forbidden_character() {
    assert_eq!(forbidden("a:b"), "Windows does not allow : in names");
    assert_eq!(forbidden("a?b"), "Windows does not allow ? in names");
    assert_eq!(forbidden("a\\b"), "Windows does not allow \\ in names");
}

#[test]
fn name_rules_reserve_device_names_with_or_without_an_extension() {
    assert_eq!(forbidden("CON"), "CON is reserved on Windows");
    assert_eq!(forbidden("nul.txt"), "NUL is reserved on Windows");
    assert_eq!(forbidden("com3"), "COM3 is reserved on Windows");
    assert_eq!(name_problem("COM10"), None);
    assert_eq!(name_problem("console"), None);
}

#[test]
fn name_rules_refuse_a_trailing_space_or_dot() {
    forbidden("a.");
    forbidden("a ");
    assert_eq!(name_problem(""), Some(NameProblem::Empty));
}

#[test]
fn name_rules_count_utf16_units() {
    assert_eq!(name_problem(&"x".repeat(255)), None);
    assert_eq!(name_problem(&"x".repeat(256)), Some(NameProblem::TooLong));
}

#[test]
fn free_bytes_and_volume_work_on_a_real_folder() {
    let dir = tempfile::tempdir().unwrap();
    assert!(free_bytes(dir.path()).unwrap() > 0);
    assert_eq!(
        volume_of(dir.path()).unwrap(),
        volume_of(&dir.path().join("not-yet")).unwrap()
    );
}

#[test]
fn the_top_of_a_drive_mounts_one_and_plain_entries_do_not() {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().ancestors().last().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, "").unwrap();
    let missing = dir.path().join("missing");

    assert!(mounts_a_drive(top), "{}", top.display());
    for plain in [dir.path(), file.as_path(), missing.as_path()] {
        assert!(!mounts_a_drive(plain), "{}", plain.display());
    }
}

#[test]
fn restore_says_plainly_that_it_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let item = dir.path().join("a");
    fs::write(&item, "").unwrap();
    let held = Held {
        before: Print::read(&item).unwrap(),
        item,
        sidecar: None,
    };
    let result = system_bin().restore(&held, &dir.path().join("b"));
    assert_eq!(result, Err(BinError::Failed(NO_RESTORE.into())));
}
