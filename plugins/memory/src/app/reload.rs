use anyhow::Result;
use serde::Serialize;

use crate::config::Config;
use crate::verification::ollama::Ollama;
use crate::verification::service::Verifier;
use crate::warm::WarmState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifierChange {
    Unchanged,
    Enabled,
    Moved,
    Disabled,
    Unavailable,
}

pub fn apply_config(warm: &mut WarmState, config: &Config) -> VerifierChange {
    let root = warm.store().root().join("verification");
    apply_verifier(
        warm,
        config.verify_answers,
        &config.verifier_endpoint,
        |endpoint| Ollama::new(root, endpoint),
    )
}

pub fn apply_verifier<V: Verifier>(
    warm: &mut WarmState,
    enabled: bool,
    endpoint: &str,
    build: impl FnOnce(&str) -> Result<V>,
) -> VerifierChange {
    if !enabled {
        return if warm.disable_verification() {
            VerifierChange::Disabled
        } else {
            VerifierChange::Unchanged
        };
    }
    let endpoint = endpoint.trim();
    let previous = warm.verification_endpoint().map(str::to_owned);
    if previous.as_deref() == Some(endpoint) {
        return VerifierChange::Unchanged;
    }
    let started =
        build(endpoint).and_then(|verifier| warm.retarget_verification(endpoint, verifier));
    match started {
        Ok(()) if previous.is_some() => VerifierChange::Moved,
        Ok(()) => VerifierChange::Enabled,
        Err(error) => {
            log::warn!("answer verification unavailable: {error:#}");
            warm.disable_verification();
            VerifierChange::Unavailable
        }
    }
}
