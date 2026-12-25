use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{bail, Context, Result};
use qol_host_session::{Residency, SessionStore};

use super::{reconcile, state, AnimationHost, Silence, State, Switch, OWNER};

const MOTION: &str = "desk@motion";
const STARTUP: &str = "desk@startup";

const SWITCHES: &[Switch] = &[
    Switch {
        group: "desk",
        name: "motion",
        off: "false",
    },
    Switch {
        group: "desk",
        name: "startup",
        off: "false",
    },
];

#[derive(Default)]
struct Desktop {
    values: BTreeMap<String, String>,
    writes: Vec<String>,
    reads: usize,
    refused: Option<&'static str>,
}

thread_local! {
    static DESKTOP: RefCell<Desktop> = RefCell::new(Desktop::default());
}

struct Fake;

impl AnimationHost for Fake {
    fn switches() -> Result<&'static [Switch]> {
        Ok(SWITCHES)
    }

    fn read(group: &str, name: &str) -> Result<String> {
        DESKTOP.with_borrow_mut(|desktop| {
            desktop.reads += 1;
            desktop
                .values
                .get(&format!("{group}@{name}"))
                .cloned()
                .context("no such key")
        })
    }

    fn write(group: &str, name: &str, value: &str) -> Result<()> {
        let id = format!("{group}@{name}");
        DESKTOP.with_borrow_mut(|desktop| {
            if desktop.refused == Some(id.as_str()) {
                bail!("write refused");
            }
            desktop.writes.push(format!("{id}={value}"));
            desktop.values.insert(id, value.to_string());
            Ok(())
        })
    }
}

fn desktop(motion: &str, startup: &str) {
    DESKTOP.set(Desktop {
        values: values(motion, startup),
        ..Desktop::default()
    });
}

fn values(motion: &str, startup: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (MOTION.to_string(), motion.to_string()),
        (STARTUP.to_string(), startup.to_string()),
    ])
}

fn current() -> BTreeMap<String, String> {
    DESKTOP.with_borrow(|desktop| desktop.values.clone())
}

fn writes() -> Vec<String> {
    DESKTOP.with_borrow_mut(|desktop| std::mem::take(&mut desktop.writes))
}

fn user_sets(id: &str, value: &str) {
    DESKTOP.with_borrow_mut(|desktop| {
        desktop.values.insert(id.to_string(), value.to_string());
    });
}

fn empty_dir() -> std::path::PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "os-themes-animations-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn a_setting_that_was_never_on_leaves_the_host_alone() {
    desktop("true", "true");
    let dir = empty_dir();
    let store = SessionStore::new(dir.clone());

    reconcile::<Fake>(&store, false).unwrap();

    assert_eq!(DESKTOP.with_borrow(|desktop| desktop.reads), 0);
    assert!(writes().is_empty());
    assert!(!dir.exists(), "the default must not record anything");
}

#[test]
fn turning_the_setting_off_returns_exactly_what_the_user_had() {
    let cases = [
        (
            "true",
            "true",
            vec!["desk@motion=false", "desk@startup=false"],
        ),
        ("true", "false", vec!["desk@motion=false"]),
        ("false", "true", vec!["desk@startup=false"]),
        ("false", "false", vec![]),
    ];
    for (motion, startup, silenced) in cases {
        desktop(motion, startup);
        let store = SessionStore::new(empty_dir());

        reconcile::<Fake>(&store, true).unwrap();

        assert_eq!(current(), values("false", "false"), "{motion}/{startup}");
        assert_eq!(writes(), silenced, "{motion}/{startup}");

        reconcile::<Fake>(&store, false).unwrap();

        assert_eq!(current(), values(motion, startup), "{motion}/{startup}");
        assert_eq!(writes().len(), silenced.len(), "{motion}/{startup}");
    }
}

#[test]
fn the_first_baseline_survives_a_crash_and_the_next_start() {
    for still_on in [true, false] {
        desktop("true", "true");
        let dir = empty_dir();
        reconcile::<Fake>(&SessionStore::new(dir.clone()), true).unwrap();

        let next_start = SessionStore::new(dir);
        reconcile::<Fake>(&next_start, still_on).unwrap();
        reconcile::<Fake>(&next_start, false).unwrap();

        assert_eq!(current(), values("true", "true"), "still_on={still_on}");
    }
}

#[test]
fn a_change_made_behind_the_setting_is_turned_off_again() {
    desktop("true", "true");
    let store = SessionStore::new(empty_dir());
    reconcile::<Fake>(&store, true).unwrap();
    writes();
    user_sets(MOTION, "true");

    reconcile::<Fake>(&store, true).unwrap();

    assert_eq!(writes(), ["desk@motion=false"]);
    reconcile::<Fake>(&store, false).unwrap();
    assert_eq!(current(), values("true", "true"));
}

#[test]
fn one_refused_key_does_not_keep_the_others_animating() {
    desktop("true", "true");
    DESKTOP.with_borrow_mut(|desktop| desktop.refused = Some(MOTION));
    let store = SessionStore::new(empty_dir());

    let error = reconcile::<Fake>(&store, true).unwrap_err();

    assert!(error.to_string().contains(MOTION), "{error}");
    assert_eq!(current(), values("true", "false"));
}

#[test]
fn an_exit_restores_the_recorded_values() {
    desktop("true", "false");
    let store = SessionStore::new(empty_dir());
    reconcile::<Fake>(&store, true).unwrap();

    let report = store.release_session::<Silence<Fake>>(OWNER, Residency::Portable);

    assert_eq!(report.restored, 1);
    assert_eq!(current(), values("true", "false"));
}

#[test]
fn the_reported_state_names_what_drifted() {
    let ids =
        |names: &[&str]| -> Vec<String> { names.iter().map(|name| name.to_string()).collect() };
    let cases = [
        (false, false, "true", State::Untouched),
        (
            true,
            false,
            "false",
            State::Unrestored(ids(&[MOTION, STARTUP])),
        ),
        (true, true, "false", State::Off),
        (true, true, "true", State::Animating(ids(&[MOTION]))),
    ];
    for (applied, turn_off, motion, expected) in cases {
        desktop("true", "true");
        let store = SessionStore::new(empty_dir());
        reconcile::<Fake>(&store, applied).unwrap();
        if applied {
            user_sets(MOTION, motion);
        }

        let actual = state::<Fake>(Some(&store), turn_off).unwrap();

        assert_eq!(actual, expected, "applied={applied} turn_off={turn_off}");
    }
}
