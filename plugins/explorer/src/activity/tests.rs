use std::fs;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

use chrono::Utc;
use tempfile::TempDir;

use super::store::newest_within;
use super::writer::{Saved, Saver};
use super::*;

fn entered(at_ms: u64, folder: &str, via: Via) -> Entry {
    Entry {
        at_ms,
        pid: 42,
        window: None,
        event: Event::entered(Path::new(folder), via),
    }
}

fn acted(at_ms: u64, act: Act, folder: &str, done: Done) -> Entry {
    Entry {
        at_ms,
        pid: 42,
        window: None,
        event: Event::acted(act, Path::new(folder), done),
    }
}

fn opened(at_ms: u64, phases: Phases) -> Entry {
    Entry {
        at_ms,
        pid: 42,
        window: None,
        event: Event::Opened(phases),
    }
}

fn in_window(entry: Entry, window: u32) -> Entry {
    Entry {
        window: Some(window),
        ..entry
    }
}

fn numbered(count: u64) -> Vec<Entry> {
    (0..count)
        .map(|at| entered(at, &format!("/a/{at}"), Via::Key))
        .collect()
}

#[test]
fn one_entry_is_one_json_line_with_only_the_fields_it_needs() {
    let cases = [
        (
            entered(1, "/a/b", Via::Pin),
            r#"{"at_ms":1,"pid":42,"kind":"entered","folder":"/a/b","via":"pin"}"#,
        ),
        (
            entered(2, "/a b/ü", Via::PathField),
            r#"{"at_ms":2,"pid":42,"kind":"entered","folder":"/a b/ü","via":"path_field"}"#,
        ),
        (
            acted(3, Act::Copy, "/a", Done::ended(Outcome::Done, 2)),
            r#"{"at_ms":3,"pid":42,"kind":"acted","act":"copy","outcome":"done","items":2,"folder":"/a"}"#,
        ),
        (
            acted(
                4,
                Act::Paste,
                "/a",
                Done::counted(1, 2).in_mode(Some(Mode::Move)),
            ),
            r#"{"at_ms":4,"pid":42,"kind":"acted","act":"paste","mode":"move","outcome":"partial","items":1,"failed":2,"folder":"/a"}"#,
        ),
        (
            acted(
                5,
                Act::Undo,
                "/a",
                Done::counted(0, 1).undoing(Some(Act::NewFolder)),
            ),
            r#"{"at_ms":5,"pid":42,"kind":"acted","act":"undo","of":"new_folder","outcome":"failed","items":0,"failed":1,"folder":"/a"}"#,
        ),
        (
            opened(
                6,
                Phases {
                    app_ready_ms: Some(210),
                    window_ms: Some(380),
                    listed_ms: None,
                    drawn_ms: Some(470),
                    shown_ms: 540,
                    kept_ready: false,
                },
            ),
            r#"{"at_ms":6,"pid":42,"kind":"opened","app_ready_ms":210,"window_ms":380,"drawn_ms":470,"shown_ms":540}"#,
        ),
        (
            opened(
                7,
                Phases {
                    shown_ms: 9,
                    ..Phases::default()
                },
            ),
            r#"{"at_ms":7,"pid":42,"kind":"opened","shown_ms":9}"#,
        ),
        (
            in_window(entered(8, "/a", Via::Key), 3),
            r#"{"at_ms":8,"pid":42,"window":3,"kind":"entered","folder":"/a","via":"key"}"#,
        ),
        (
            in_window(
                opened(
                    9,
                    Phases {
                        window_ms: Some(20),
                        listed_ms: Some(22),
                        drawn_ms: Some(40),
                        shown_ms: 62,
                        kept_ready: true,
                        ..Phases::default()
                    },
                ),
                2,
            ),
            r#"{"at_ms":9,"pid":42,"window":2,"kind":"opened","window_ms":20,"listed_ms":22,"drawn_ms":40,"shown_ms":62,"kept_ready":true}"#,
        ),
    ];
    for (entry, line) in cases {
        let written = serde_json::to_string(&entry).unwrap();
        assert_eq!(written, line, "entry: {entry:?}");
        let parsed: Entry = serde_json::from_str(line).unwrap();
        assert_eq!(parsed, entry, "line: {line}");
    }
}

#[test]
fn counted_outcome_follows_what_was_done_and_what_failed() {
    let cases = [
        (0, 0, Outcome::Done),
        (3, 0, Outcome::Done),
        (2, 1, Outcome::Partial),
        (0, 4, Outcome::Failed),
    ];
    for (items, failed, outcome) in cases {
        assert_eq!(
            Done::counted(items, failed).outcome,
            outcome,
            "items: {items} failed: {failed}"
        );
    }
}

#[test]
fn the_newest_lines_within_both_bounds_are_kept() {
    let lines: Vec<&[u8]> = vec![b"aaaa", b"bb", b"cccccc", b"d"];
    let cases = [
        (10, 100, 4),
        (2, 100, 2),
        (10, 2, 1),
        (10, 9, 2),
        (10, 12, 3),
        (10, 1, 0),
        (0, 100, 0),
    ];
    for (entries, bytes, kept) in cases {
        let bounds = Bounds { entries, bytes };
        let newest = newest_within(&lines, bounds);
        assert_eq!(newest.len(), kept, "bounds: {bounds:?}");
        assert_eq!(newest, &lines[lines.len() - kept..], "bounds: {bounds:?}");
    }
}

#[test]
fn appending_past_the_bound_drops_the_oldest_entries() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("explorer");
    let bounds = Bounds {
        entries: 5,
        bytes: 1 << 20,
    };
    let all = numbered(12);
    for chunk in all.chunks(4) {
        append(&folder, chunk, bounds).unwrap();
    }
    let read = read(&folder.join(FILE_NAME)).unwrap();
    assert_eq!(read.entries, all[7..].to_vec());
    assert_eq!(read.unreadable, 0);
}

#[test]
fn the_file_never_grows_past_its_byte_bound() {
    let dir = TempDir::new().unwrap();
    let bounds = Bounds {
        entries: 1000,
        bytes: 400,
    };
    for entry in numbered(40) {
        append(dir.path(), &[entry], bounds).unwrap();
        let size = fs::metadata(dir.path().join(FILE_NAME)).unwrap().len();
        assert!(size <= 400, "size: {size}");
    }
    let read = read(&dir.path().join(FILE_NAME)).unwrap();
    assert_eq!(read.entries.last().unwrap().at_ms, 39);
    assert!(read.entries.len() > 1, "{read:?}");
}

#[test]
fn reading_skips_and_counts_lines_it_cannot_parse() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(FILE_NAME);
    let good = serde_json::to_string(&entered(7, "/a", Via::Back)).unwrap();
    fs::write(&path, format!("not json\n{good}\n\n{{\"at_ms\":1}}\n")).unwrap();
    let read = read(&path).unwrap();
    assert_eq!(read.entries, vec![entered(7, "/a", Via::Back)]);
    assert_eq!(read.unreadable, 2);
}

#[test]
fn a_missing_file_reads_as_no_activity() {
    let dir = TempDir::new().unwrap();
    let read = read(&dir.path().join(FILE_NAME)).unwrap();
    assert_eq!(read, Read::default());
}

#[test]
fn a_failing_save_warns_once_until_it_works_again() {
    let dir = TempDir::new().unwrap();
    let blocked = dir.path().join("explorer");
    fs::write(&blocked, b"a file where the folder should be").unwrap();
    let mut saver = Saver::new(blocked.clone(), BOUNDS);
    let batch = numbered(1);
    assert_eq!(saver.save(&batch), Saved::Warned);
    assert_eq!(saver.save(&batch), Saved::Quiet);
    fs::remove_file(&blocked).unwrap();
    assert_eq!(saver.save(&batch), Saved::Written);
    fs::remove_dir_all(&blocked).unwrap();
    fs::write(&blocked, b"blocked again").unwrap();
    assert_eq!(saver.save(&batch), Saved::Warned);
}

#[test]
fn the_writer_saves_everything_sent_before_it_closes() {
    let dir = TempDir::new().unwrap();
    let (sender, entries) = channel();
    let all = numbered(7);
    for entry in &all {
        sender.send(entry.clone()).unwrap();
    }
    drop(sender);
    Saver::new(dir.path().to_path_buf(), BOUNDS).run(&entries, Duration::ZERO);
    let read = read(&dir.path().join(FILE_NAME)).unwrap();
    assert_eq!(read.entries, all);
}

#[cfg(unix)]
#[test]
fn the_file_and_its_folder_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("explorer");
    append(&folder, &numbered(1), BOUNDS).unwrap();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&folder), 0o700);
    assert_eq!(mode(&folder.join(FILE_NAME)), 0o600);
}

#[test]
fn the_trace_names_a_folder_without_its_path() {
    let place = super::trace::place(Path::new("/home/someone/Secret Plans"));
    assert!(!place.contains("Secret"), "{place}");
    assert!(!place.contains("someone"), "{place}");
    assert!(place.ends_with("depth=4"), "{place}");
    assert_eq!(
        place,
        super::trace::place(Path::new("/home/someone/Secret Plans"))
    );
    assert_ne!(
        place,
        super::trace::place(Path::new("/home/someone/Secret Plan"))
    );
}

#[test]
fn lines_show_local_time_window_and_what_happened() {
    let home = Path::new("/home/u");
    let entries = vec![
        entered(0, "/home/u", Via::Start),
        entered(1_000, "/home/u/Documents", Via::Pin),
        acted(
            61_000,
            Act::Paste,
            "/srv/data",
            Done::counted(3, 0).in_mode(Some(Mode::Move)),
        ),
        acted(62_000, Act::Trash, "/home/u/x", Done::counted(1, 1)),
        acted(
            63_000,
            Act::Undo,
            "/home/u/x",
            Done::ended(Outcome::Done, 1).undoing(Some(Act::NewFolder)),
        ),
        opened(
            64_000,
            Phases {
                app_ready_ms: Some(210),
                window_ms: Some(380),
                listed_ms: Some(395),
                drawn_ms: Some(470),
                shown_ms: 540,
                kept_ready: false,
            },
        ),
        opened(
            65_000,
            Phases {
                shown_ms: 9,
                ..Phases::default()
            },
        ),
        in_window(entered(66_000, "/home/u/Music", Via::Pin), 1),
        in_window(
            opened(
                67_000,
                Phases {
                    window_ms: Some(20),
                    listed_ms: Some(22),
                    drawn_ms: Some(40),
                    shown_ms: 62,
                    kept_ready: true,
                    ..Phases::default()
                },
            ),
            2,
        ),
    ];
    let expected = [
        "1970-01-01 00:00:00       42  entered ~ by start",
        "1970-01-01 00:00:01       42  entered ~/Documents by pin",
        "1970-01-01 00:01:01       42  paste (move), 3 items in /srv/data, done",
        "1970-01-01 00:01:02       42  trash, 1 item in ~/x, partial (1 failed)",
        "1970-01-01 00:01:03       42  undo new folder, 1 item in ~/x, done",
        "1970-01-01 00:01:04       42  window shown after 540 ms (app ready 210, window 380, listed 395, drawn 470)",
        "1970-01-01 00:01:05       42  window shown after 9 ms",
        "1970-01-01 00:01:06     42:1  entered ~/Music by pin",
        "1970-01-01 00:01:07     42:2  window shown after 62 ms, kept ready (window 20, listed 22, drawn 40)",
    ]
    .map(|line| format!("{line}\n"))
    .concat();
    assert_eq!(lines(&entries, Some(home), &Utc), expected);
    assert_eq!(lines(&[], Some(home), &Utc), NOTHING_YET);
}

#[test]
fn newest_takes_the_last_entries_in_order() {
    let all = numbered(5);
    let cases = [(0, 0..0), (2, 3..5), (5, 0..5), (99, 0..5)];
    for (count, range) in cases {
        assert_eq!(newest(&all, count), &all[range.clone()], "count: {count}");
    }
}
