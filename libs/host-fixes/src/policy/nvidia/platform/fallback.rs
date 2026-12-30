use super::{NvidiaPolicyBackend, PolicyStatusView};
use crate::policy::cli::print_help;
use crate::policy::cli::{self, ResidentCommand};
use crate::policy::nvidia::NVIDIA_POLICY_ID;
use crate::policy::{PolicyError, ResidencyOwnerId, ResidentPolicy};
use anyhow::Result;

pub(crate) struct FallbackNvidia;

impl NvidiaPolicyBackend for FallbackNvidia {
    fn status(_policy: &ResidentPolicy) -> Result<PolicyStatusView> {
        Err(PolicyError::PlatformUnsupported {
            policy: NVIDIA_POLICY_ID.to_string(),
        }
        .into())
    }

    fn enable(_policy: &ResidentPolicy, _owner: &ResidencyOwnerId) -> Result<()> {
        Err(PolicyError::PlatformUnsupported {
            policy: NVIDIA_POLICY_ID.to_string(),
        }
        .into())
    }

    fn disable(_policy: &ResidentPolicy, _owner: &ResidencyOwnerId) -> Result<()> {
        Err(PolicyError::PlatformUnsupported {
            policy: NVIDIA_POLICY_ID.to_string(),
        }
        .into())
    }

    fn join(_policy: &ResidentPolicy, _owner: &ResidencyOwnerId) -> Result<()> {
        Err(PolicyError::PlatformUnsupported {
            policy: NVIDIA_POLICY_ID.to_string(),
        }
        .into())
    }

    fn transfer(_policy: &ResidentPolicy, _new_owner: &ResidencyOwnerId) -> Result<()> {
        Err(PolicyError::PlatformUnsupported {
            policy: NVIDIA_POLICY_ID.to_string(),
        }
        .into())
    }

    fn run_resident_policy_cli(args: &[String]) -> Result<i32> {
        let command = cli::parse_args(args)?.command;
        match command {
            ResidentCommand::Help => {
                print_help();
                Ok(0)
            }
            ResidentCommand::Status
            | ResidentCommand::Check
            | ResidentCommand::Enable
            | ResidentCommand::Disable { .. }
            | ResidentCommand::Join { .. }
            | ResidentCommand::Transfer { .. }
            | ResidentCommand::Residency { .. } => Err(PolicyError::PlatformUnsupported {
                policy: NVIDIA_POLICY_ID.to_string(),
            }
            .into()),
        }
    }

    fn has_driver_packages() -> Result<bool> {
        Ok(false)
    }

    fn crash_point(_point: &str) -> Result<()> {
        Ok(())
    }

    fn expected_fingerprint_owner() -> Option<(u32, u32)> {
        None
    }
}
