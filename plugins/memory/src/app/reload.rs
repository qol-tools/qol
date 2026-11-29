use std::time::Duration;

use anyhow::Result;
use qol_sync::Mutex;
use serde::Serialize;

use crate::config::Config;
use crate::verification::ollama::Ollama;
use crate::verification::service::Verifier;
use crate::warm::WarmState;

const RETIRE_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifierChange {
    Unchanged,
    Enabled,
    Moved,
    Disabled,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ConfigChange {
    pub verification: VerifierChange,
    pub notes_runs_kept: usize,
    pub notes_runs_kept_changed: bool,
}

pub fn apply_config(state: &Mutex<WarmState>, config: &Config) -> ConfigChange {
    let kept = config.notes_runs_kept as usize;
    let notes_runs_kept_changed = state.lock().set_notes_runs_kept(kept);
    let root = state.lock().store().root().join("verification");
    let verification = apply_verifier(
        state,
        config.verify_answers,
        &config.verifier_endpoint,
        |endpoint| Ollama::new(root, endpoint),
    );
    ConfigChange {
        verification,
        notes_runs_kept: kept,
        notes_runs_kept_changed,
    }
}

pub fn apply_verifier<V: Verifier>(
    state: &Mutex<WarmState>,
    enabled: bool,
    endpoint: &str,
    build: impl FnOnce(&str) -> Result<V>,
) -> VerifierChange {
    let endpoint = endpoint.trim();
    let (previous, retired) = {
        let mut warm = state.lock();
        let previous = warm.verification_endpoint().map(str::to_owned);
        if enabled && previous.as_deref() == Some(endpoint) {
            return VerifierChange::Unchanged;
        }
        (previous, warm.retire_verification())
    };
    let had_service = retired.is_some();
    if let Some(retired) = retired {
        if !retired.wait(RETIRE_WAIT) {
            log::warn!("the previous answer verifier is still finishing its last job");
        }
    }
    if !enabled {
        return if had_service {
            VerifierChange::Disabled
        } else {
            VerifierChange::Unchanged
        };
    }
    let started = build(endpoint).and_then(|verifier| {
        let mut warm = state.lock();
        warm.retarget_verification(endpoint, verifier)
    });
    match started {
        Ok(()) if previous.is_some() => VerifierChange::Moved,
        Ok(()) => VerifierChange::Enabled,
        Err(error) => {
            log::warn!("answer verification unavailable: {error:#}");
            drop(state.lock().retire_verification());
            VerifierChange::Unavailable
        }
    }
}
