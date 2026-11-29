use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use qol_plugin_daemon::daemon::ReadResult;
use qol_runtime::protocol::DaemonRequest;
use qol_sync::Mutex;
use serde_json::{json, Value};

use super::reload::{apply_verifier, VerifierChange};
use super::request;
use crate::config::Config;
use crate::store::Store;
use crate::verification::service::Verifier;
use crate::verification::{Fact, Prediction};
use crate::warm::WarmState;

const LOCAL: &str = "http://127.0.0.1:11434";
const OTHER: &str = "http://127.0.0.1:11435";

struct Silent;

impl Verifier for Silent {
    fn identity(&self) -> &str {
        "silent-fixture"
    }
    fn verify(&mut self, _: &str, _: &[Fact]) -> Result<Prediction> {
        Err(anyhow!("the fixture never verifies"))
    }
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "memory-reload-{}-{}-{}",
            std::process::id(),
            crate::text::now_iso().replace(':', "-"),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        Self { root }
    }

    fn state(&self) -> Arc<Mutex<WarmState>> {
        let store = Store::resolve(Some(&self.root)).unwrap();
        Arc::new(Mutex::new(
            WarmState::open(store, crate::aliases::embedded()).unwrap(),
        ))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Step {
    enabled: bool,
    endpoint: &'static str,
    builds: bool,
    change: VerifierChange,
    running_at: Option<&'static str>,
    built: usize,
}

fn step(
    enabled: bool,
    endpoint: &'static str,
    builds: bool,
    change: VerifierChange,
    running_at: Option<&'static str>,
    built: usize,
) -> Step {
    Step {
        enabled,
        endpoint,
        builds,
        change,
        running_at,
        built,
    }
}

#[test]
fn a_saved_setting_turns_verification_on_off_or_onto_a_new_endpoint() {
    use VerifierChange::{Disabled, Enabled, Moved, Unavailable, Unchanged};
    let cases = [
        (
            "off and never on stays off",
            vec![step(false, "", true, Unchanged, None, 0)],
        ),
        (
            "on with the default endpoint starts it",
            vec![step(true, "", true, Enabled, Some(""), 1)],
        ),
        (
            "on with a model server address starts it there",
            vec![step(true, LOCAL, true, Enabled, Some(LOCAL), 1)],
        ),
        (
            "saving the same setting again keeps the running verifier",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(true, LOCAL, true, Unchanged, Some(LOCAL), 1),
                step(true, LOCAL, true, Unchanged, Some(LOCAL), 1),
            ],
        ),
        (
            "padding around the address is not a new address",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(
                    true,
                    "  http://127.0.0.1:11434 ",
                    true,
                    Unchanged,
                    Some(LOCAL),
                    1,
                ),
            ],
        ),
        (
            "a new address moves the running verifier",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(true, OTHER, true, Moved, Some(OTHER), 2),
            ],
        ),
        (
            "clearing the address moves it back to the owned server",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(true, "", true, Moved, Some(""), 2),
            ],
        ),
        (
            "turning it off stops it and a second off changes nothing",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(false, LOCAL, true, Disabled, None, 1),
                step(false, LOCAL, true, Unchanged, None, 1),
            ],
        ),
        (
            "turning it back on starts a fresh verifier",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(false, LOCAL, true, Disabled, None, 1),
                step(true, LOCAL, true, Enabled, Some(LOCAL), 2),
            ],
        ),
        (
            "a verifier that cannot start leaves it off",
            vec![step(true, LOCAL, false, Unavailable, None, 1)],
        ),
        (
            "a bad new address stops the running verifier",
            vec![
                step(true, LOCAL, true, Enabled, Some(LOCAL), 1),
                step(true, OTHER, false, Unavailable, None, 2),
            ],
        ),
        (
            "the next save retries after a failed start",
            vec![
                step(true, LOCAL, false, Unavailable, None, 1),
                step(true, LOCAL, true, Enabled, Some(LOCAL), 2),
            ],
        ),
    ];
    for (name, steps) in cases {
        let fixture = Fixture::new();
        let state = fixture.state();
        let built = AtomicUsize::new(0);
        for (index, step) in steps.iter().enumerate() {
            let change = apply_verifier(&state, step.enabled, step.endpoint, |_| {
                built.fetch_add(1, Ordering::Relaxed);
                if step.builds {
                    Ok(Silent)
                } else {
                    Err(anyhow!("model server unreachable"))
                }
            });
            assert_eq!(change, step.change, "{name}: step {index}");
            assert_eq!(
                state.lock().verification_endpoint(),
                step.running_at,
                "{name}: step {index}"
            );
            assert_eq!(
                built.load(Ordering::Relaxed),
                step.built,
                "{name}: step {index}"
            );
        }
    }
}

fn reload(
    state: &mut Arc<Mutex<WarmState>>,
    enabled: bool,
    endpoint: &str,
    notes_runs_kept: u16,
) -> ReadResult<()> {
    let config = Config {
        verify_answers: enabled,
        verifier_endpoint: endpoint.to_owned(),
        notes_runs_kept,
    };
    request::handle_with(
        state,
        &DaemonRequest {
            action: "reload".into(),
            input: Value::Null,
        },
        || config,
    )
}

fn reply(state: &mut Arc<Mutex<WarmState>>, enabled: bool, endpoint: &str, kept: u16) -> Value {
    match reload(state, enabled, endpoint, kept) {
        ReadResult::HandledWithData(payload) => payload,
        _ => panic!("reload must be handled, not left to the host to restart the daemon"),
    }
}

#[test]
fn the_reload_action_reads_the_saved_setting_and_reports_what_changed() {
    let fixture = Fixture::new();
    let mut state = fixture.state();
    let cases = [
        (false, "", 0, "unchanged", false, None),
        (true, LOCAL, 0, "enabled", false, Some(LOCAL)),
        (true, LOCAL, 0, "unchanged", false, Some(LOCAL)),
        (true, OTHER, 0, "moved", false, Some(OTHER)),
        (
            true,
            "http://example.com:11434",
            0,
            "unavailable",
            false,
            None,
        ),
        (true, "", 0, "enabled", false, Some("")),
        (false, "", 0, "disabled", false, None),
        (false, "", 12, "unchanged", true, None),
        (false, "", 12, "unchanged", false, None),
        (true, LOCAL, 3, "enabled", true, Some(LOCAL)),
    ];
    for (enabled, endpoint, kept, change, kept_changed, running_at) in cases {
        let payload = reply(&mut state, enabled, endpoint, kept);
        assert_eq!(
            payload,
            json!({
                "verification": change,
                "notes_runs_kept": kept,
                "notes_runs_kept_changed": kept_changed,
            }),
            "{enabled} {endpoint} {kept}"
        );
        assert_eq!(
            state.lock().verification_endpoint(),
            running_at,
            "{enabled} {endpoint} {kept}"
        );
    }
}

fn seed_runs(store: &Store, count: usize) {
    for day in 1..=count {
        let run = store
            .notes_root()
            .join(crate::platform::run_dir_name(&format!(
                "2026-08-{day:02}T09:00:00.000Z"
            )));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("notes.jsonl"), "{\"key\":\"n\"}\n").unwrap();
    }
}

fn run_count(store: &Store) -> usize {
    std::fs::read_dir(store.notes_root())
        .map(|entries| {
            entries
                .filter_map(std::result::Result::ok)
                .filter(|entry| entry.path().is_dir())
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn a_saved_note_history_count_is_what_the_next_prune_uses() {
    let fixture = Fixture::new();
    let mut state = fixture.state();
    let store = state.lock().store().clone();
    seed_runs(&store, 6);
    for (kept, changed, remaining) in [
        (0, false, 6),
        (5, true, 5),
        (5, false, 5),
        (2, true, 2),
        (0, true, 2),
        (1, true, 1),
    ] {
        let payload = reply(&mut state, false, "", kept);
        assert_eq!(payload["notes_runs_kept"], kept);
        assert_eq!(payload["notes_runs_kept_changed"], changed, "kept {kept}");
        let current = state.lock().notes_runs_kept();
        assert_eq!(current, kept as usize);
        super::prune_notes_runs_at_warm(&store, current);
        assert_eq!(run_count(&store), remaining, "kept {kept}");
    }
}

struct Tracked {
    dropped: Arc<AtomicUsize>,
}

impl Verifier for Tracked {
    fn identity(&self) -> &str {
        "tracked-fixture"
    }
    fn verify(&mut self, _: &str, _: &[Fact]) -> Result<Prediction> {
        Err(anyhow!("the fixture never verifies"))
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn the_old_verifier_is_released_before_a_replacement_is_built() {
    let fixture = Fixture::new();
    let state = fixture.state();
    let dropped = Arc::new(AtomicUsize::new(0));
    let tracked = || Tracked {
        dropped: Arc::clone(&dropped),
    };
    let seen_at_build = AtomicUsize::new(usize::MAX);
    assert_eq!(
        apply_verifier(&state, true, LOCAL, |_| Ok(tracked())),
        VerifierChange::Enabled
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    assert_eq!(
        apply_verifier(&state, true, OTHER, |_| {
            seen_at_build.store(dropped.load(Ordering::SeqCst), Ordering::SeqCst);
            Ok(tracked())
        }),
        VerifierChange::Moved
    );
    assert_eq!(seen_at_build.load(Ordering::SeqCst), 1);
    assert_eq!(
        apply_verifier(&state, false, OTHER, |_| Ok(tracked())),
        VerifierChange::Disabled
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
}
