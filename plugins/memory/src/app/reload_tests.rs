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

    fn warm(&self) -> WarmState {
        let store = Store::resolve(Some(&self.root)).unwrap();
        WarmState::open(store, crate::aliases::embedded()).unwrap()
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
        let mut warm = fixture.warm();
        let built = AtomicUsize::new(0);
        for (index, step) in steps.iter().enumerate() {
            let change = apply_verifier(&mut warm, step.enabled, step.endpoint, |_| {
                built.fetch_add(1, Ordering::Relaxed);
                if step.builds {
                    Ok(Silent)
                } else {
                    Err(anyhow!("model server unreachable"))
                }
            });
            assert_eq!(change, step.change, "{name}: step {index}");
            assert_eq!(
                warm.verification_endpoint(),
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

fn reload(state: &mut Arc<Mutex<WarmState>>, enabled: bool, endpoint: &str) -> ReadResult<()> {
    let config = Config {
        verify_answers: enabled,
        verifier_endpoint: endpoint.to_owned(),
        notes_runs_kept: 0,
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

#[test]
fn the_reload_action_reads_the_saved_setting_and_reports_what_changed() {
    let fixture = Fixture::new();
    let mut state = Arc::new(Mutex::new(fixture.warm()));
    let cases = [
        (false, "", "unchanged", None),
        (true, LOCAL, "enabled", Some(LOCAL)),
        (true, LOCAL, "unchanged", Some(LOCAL)),
        (true, OTHER, "moved", Some(OTHER)),
        (true, "http://example.com:11434", "unavailable", None),
        (true, "", "enabled", Some("")),
        (false, "", "disabled", None),
    ];
    for (enabled, endpoint, change, running_at) in cases {
        match reload(&mut state, enabled, endpoint) {
            ReadResult::HandledWithData(payload) => {
                assert_eq!(
                    payload,
                    json!({"verification": change}),
                    "{enabled} {endpoint}"
                );
            }
            _ => panic!("reload must be handled, not left to the host to restart the daemon"),
        }
        assert_eq!(
            state.lock().verification_endpoint(),
            running_at,
            "{enabled} {endpoint}"
        );
    }
}
