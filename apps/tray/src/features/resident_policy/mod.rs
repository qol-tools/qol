use anyhow::{bail, Result};
use qol_host_fixes::policy::cli::ResidentCommand;
use qol_host_fixes::residency::HostResidency;

mod cli;
pub mod driver_hold;
mod helper;
mod restore;
pub use cli::{run_cli, run_hidden};
pub use restore::{RestoreEntry, RestoreReport};

pub use qol_host_fixes::policy::nvidia::{fragment_path, NVIDIA_POLICY_ID};

pub fn apply_residency(target: HostResidency) -> Result<()> {
    apply_residency_with(
        target,
        HostResidency::current(),
        HostResidency::set,
        restore::restore_unprompted,
    )
}

fn apply_residency_with(
    target: HostResidency,
    previous: HostResidency,
    set: impl FnOnce(HostResidency) -> Result<()>,
    restore: impl FnOnce() -> RestoreReport,
) -> Result<()> {
    set(target)?;
    if !previous.is_resident() || target.is_resident() {
        return Ok(());
    }
    let report = restore();
    let failures: Vec<String> = report
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            RestoreEntry::Failed { policy, error } => Some(format!("{policy}: {error}")),
            RestoreEntry::Restored { .. } => None,
        })
        .collect();
    if failures.is_empty() {
        return Ok(());
    }
    bail!(
        "residency is off but the host was left changed: {}",
        failures.join("; ")
    )
}

trait PhaseRecorder {
    fn on_request(&mut self);
    fn on_result(&mut self);
}

struct NoopPhaseRecorder;

impl PhaseRecorder for NoopPhaseRecorder {
    fn on_request(&mut self) {}
    fn on_result(&mut self) {}
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CountedPhaseRecorder {
    requests: usize,
    results: usize,
}

#[cfg(test)]
impl PhaseRecorder for CountedPhaseRecorder {
    fn on_request(&mut self) {
        self.requests += 1;
    }

    fn on_result(&mut self) {
        self.results += 1;
    }
}

fn emit_request<R: PhaseRecorder>(
    args: &[String],
    recorder: &mut R,
) -> qol_host_fixes::policy::trace::CarrierObservation {
    let carrier = qol_host_fixes::policy::trace::cli_request(args);
    recorder.on_request();
    carrier
}

fn emit_result<R: PhaseRecorder>(
    args: &[String],
    carrier: &qol_host_fixes::policy::trace::CarrierObservation,
    outcome: &str,
    reason: &str,
    recorder: &mut R,
) {
    qol_host_fixes::policy::trace::cli_result(args, carrier, outcome, reason);
    recorder.on_result();
}

fn escalate(command: &ResidentCommand) -> Result<()> {
    helper::run(command)?;
    match command {
        ResidentCommand::Enable => crate::features::profile::driver_hold::set(true),
        ResidentCommand::Disable { owner: None } => {
            crate::features::profile::driver_hold::set(false)
        }
        ResidentCommand::Disable { owner: Some(_) }
        | ResidentCommand::Join { .. }
        | ResidentCommand::Transfer { .. }
        | ResidentCommand::Residency { .. }
        | ResidentCommand::Status
        | ResidentCommand::Check
        | ResidentCommand::Help => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::cli::{run_cli_with, run_hidden_with};
    use super::*;
    use qol_host_fixes::policy::cli::parse_args;
    use std::sync::{Mutex, OnceLock};

    fn serialized() -> std::sync::MutexGuard<'static, ()> {
        static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
        GUARD
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn no_follow() -> Result<()> {
        panic!("only the residency switch moves the driver hold")
    }

    fn mutation_args() -> Vec<String> {
        vec![
            "disable".to_string(),
            "--policy".to_string(),
            "nvidia-driver-version-pin".to_string(),
        ]
    }

    #[test]
    fn escalation_success_emits_exactly_one_request_and_one_result() {
        let _serial = serialized();
        let mut recorder = CountedPhaseRecorder::default();
        let args = mutation_args();
        let code = run_cli_with(&args, false, |_| Ok(()), no_follow, &mut recorder);
        assert_eq!(code, 0);
        assert_eq!(
            recorder.requests, 1,
            "a successful escalation must emit exactly one request"
        );
        assert_eq!(
            recorder.results, 1,
            "a successful escalation must emit exactly one result"
        );
    }

    #[test]
    fn escalation_failure_emits_exactly_one_request_and_one_result() {
        let _serial = serialized();
        let mut recorder = CountedPhaseRecorder::default();
        let args = mutation_args();
        let code = run_cli_with(
            &args,
            false,
            |_| Err(anyhow::anyhow!("pkexec refused")),
            no_follow,
            &mut recorder,
        );
        assert_eq!(code, 1);
        assert_eq!(recorder.requests, 1);
        assert_eq!(recorder.results, 1);
    }

    #[test]
    fn malformed_input_emits_exactly_one_request_and_one_result() {
        let _serial = serialized();
        let mut recorder = CountedPhaseRecorder::default();
        let args = vec!["disable".to_string(), "--bogus".to_string()];
        let code = run_cli_with(
            &args,
            false,
            |_| unreachable!("must not reach escalation"),
            no_follow,
            &mut recorder,
        );
        assert_eq!(code, 2);
        assert_eq!(recorder.requests, 1);
        assert_eq!(recorder.results, 1);
    }

    #[test]
    fn escalation_uses_only_the_parsed_command() {
        let args = vec![
            "disable".to_string(),
            "--owner".to_string(),
            "qol-resident-abc".to_string(),
        ];
        let command = parse_args(&args).unwrap();
        assert_eq!(command.operation(), "disable");
        let owner = command.owner().unwrap();
        assert_eq!(owner.as_str(), "qol-resident-abc");
    }

    #[test]
    fn only_known_operations_can_reach_elevation() {
        for values in [
            vec!["bogus"],
            vec!["status", "--owner", "owner-a"],
            vec!["enable", "--owner", "owner-a"],
            vec!["join"],
            vec!["transfer"],
        ] {
            let args = values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>();
            assert!(
                parse_args(&args).is_err(),
                "malformed command must fail before elevation: {values:?}"
            );
        }
    }

    #[test]
    fn join_requires_an_explicit_owner() {
        let args = vec!["join".to_string()];
        assert!(parse_args(&args).is_err());
    }

    #[test]
    fn hidden_routing_validates_before_dispatch() {
        let args = vec![
            "__resident-policy-disable".to_string(),
            "--policy".to_string(),
            NVIDIA_POLICY_ID.to_string(),
        ];
        let command = parse_args(&args).unwrap();
        assert!(command.hidden);
        assert_eq!(command.command, ResidentCommand::Disable { owner: None });
        let args = vec![
            "__resident-policy-disable".to_string(),
            "--policy".to_string(),
            "other-policy".to_string(),
        ];
        assert!(parse_args(&args).is_err());
    }

    #[test]
    fn malformed_hidden_commands_are_rejected_before_the_root_check() {
        let _serial = serialized();
        let malformed: Vec<Vec<&str>> = vec![
            vec!["__resident-policy-disable", "--bogus"],
            vec!["__resident-policy-disable", "--policy"],
            vec![
                "__resident-policy-disable",
                "--policy",
                "nvidia-driver-version-pin",
                "--policy",
                "nvidia-driver-version-pin",
            ],
            vec!["__resident-policy-enable", "--owner", "owner-a"],
            vec![
                "__resident-policy-disable",
                "--policy",
                "nvidia-driver-version-pin",
                "trailing",
            ],
            vec![
                "__resident-policy-bogus",
                "--policy",
                "nvidia-driver-version-pin",
            ],
            vec!["__resident-policy-disable", "--policy", "other-policy"],
            vec!["__resident-policy-disable", "--owner", "owner-a"],
            vec!["__resident-policy-disable"],
            vec!["__resident-policy-join"],
            vec![
                "__resident-policy-disable",
                "--policy",
                "nvidia-driver-version-pin",
                "--owner",
                "bad owner!",
            ],
        ];
        for values in malformed {
            let mut recorder = CountedPhaseRecorder::default();
            let args = values
                .iter()
                .map(|value| value.to_string())
                .collect::<Vec<_>>();
            let code = run_hidden_with(&args, false, &mut recorder);
            assert_eq!(
                code, 2,
                "malformed hidden command must fail before any privilege check: {values:?}"
            );
            assert_eq!(recorder.requests, 1, "{values:?}");
            assert_eq!(recorder.results, 1, "{values:?}");
        }
        let valid = vec![
            "__resident-policy-disable".to_string(),
            "--policy".to_string(),
            NVIDIA_POLICY_ID.to_string(),
        ];
        let mut recorder = CountedPhaseRecorder::default();
        assert_eq!(
            run_hidden_with(&valid, false, &mut recorder),
            2,
            "a valid hidden command as an unprivileged process must hit the root check"
        );
        assert_eq!(recorder.requests, 1);
        assert_eq!(recorder.results, 1);
    }

    #[test]
    fn parsed_owners_are_validated_identities() {
        let args = vec![
            "join".to_string(),
            "--owner".to_string(),
            "bad owner!".to_string(),
        ];
        assert!(parse_args(&args).is_err());
        let args = vec![
            "join".to_string(),
            "--owner".to_string(),
            "qol-resident-abc".to_string(),
        ];
        let command = parse_args(&args).unwrap();
        assert!(matches!(command.command, ResidentCommand::Join { .. }));
    }

    #[test]
    fn leaving_residency_restores_the_policies_it_owned() {
        let mut restored = false;
        let outcome = apply_residency_with(
            HostResidency::Portable,
            HostResidency::Resident,
            |_| Ok(()),
            || {
                restored = true;
                RestoreReport::from_entries(Vec::new())
            },
        );
        assert!(outcome.is_ok());
        assert!(restored, "disabling residency must restore the host");
    }

    #[test]
    fn staying_portable_restores_nothing() {
        let mut restored = false;
        let outcome = apply_residency_with(
            HostResidency::Portable,
            HostResidency::Portable,
            |_| Ok(()),
            || {
                restored = true;
                RestoreReport::from_entries(Vec::new())
            },
        );
        assert!(outcome.is_ok());
        assert!(!restored, "a portable host has nothing to restore");
    }

    #[test]
    fn a_failed_restore_is_reported_to_the_caller() {
        let outcome = apply_residency_with(
            HostResidency::Portable,
            HostResidency::Resident,
            |_| Ok(()),
            || {
                RestoreReport::from_entries(vec![RestoreEntry::Failed {
                    policy: "nvidia",
                    error: "permission denied".to_string(),
                }])
            },
        );
        let error = outcome.expect_err("a failed restore must not report success");
        assert!(format!("{error:#}").contains("nvidia: permission denied"));
    }

    #[test]
    fn residency_runs_without_elevation() {
        let _serial = serialized();
        std::env::set_var("QOL_RESIDENCY_DEVICE_ID", "test-device");
        let root = tempfile::tempdir().unwrap();
        std::env::set_var("QOL_RESIDENCY_CONFIG_DIR", root.path());
        let mut recorder = CountedPhaseRecorder::default();
        let mut followed = 0;
        let resident = vec!["residency".to_string(), "--resident".to_string()];
        let code = run_cli_with(
            &resident,
            false,
            |_| panic!("residency must not reach elevation"),
            || {
                followed += 1;
                Ok(())
            },
            &mut recorder,
        );
        assert_eq!(code, 0, "the residency toggle succeeds without elevation");
        let portable = vec!["residency".to_string(), "--portable".to_string()];
        let code = run_cli_with(
            &portable,
            false,
            |_| panic!("residency must not reach elevation"),
            || {
                followed += 1;
                Ok(())
            },
            &mut recorder,
        );
        assert_eq!(code, 0);
        assert_eq!(followed, 2, "the driver hold follows both directions");
        std::env::remove_var("QOL_RESIDENCY_DEVICE_ID");
        std::env::remove_var("QOL_RESIDENCY_CONFIG_DIR");
    }
}
