use anyhow::{bail, Context, Result};
use qol_conventions::artifact::TRAY_RESIDENT_POLICY_BINARY_NAME;
use qol_host_fixes::elevation::{self, PrivilegedExit};
use qol_host_fixes::policy::cli::{ResidentCommand, READY, REFUSED};
use qol_host_fixes::policy::managed::DEB_ADAPTER_PATH;
use qol_host_fixes::policy::nvidia::NVIDIA_POLICY_ID;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Helper {
    Ready,
    Missing,
    TooOld,
    Refused(String),
}

impl Helper {
    pub(super) fn problem(&self) -> Option<String> {
        match self {
            Self::Ready => None,
            Self::Missing => Some(
                "This needs the qol-tray .deb package, which is not installed on this PC. Install it from the qol releases page."
                    .to_string(),
            ),
            Self::TooOld => Some(
                "The qol-tray .deb package on this PC is too old for this. Install the newest one from the qol releases page."
                    .to_string(),
            ),
            Self::Refused(reason) => Some(format!(
                "The installed qol-tray .deb package refused: {reason}."
            )),
        }
    }
}

fn installed() -> bool {
    Path::new(DEB_ADAPTER_PATH).is_file()
}

fn state() -> Helper {
    if !installed() {
        return Helper::Missing;
    }
    let mut check = Command::new(DEB_ADAPTER_PATH);
    check
        .args(arguments(&ResidentCommand::Check))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    match qol_process::hide_console_window(&mut check).output() {
        Ok(output) => from_answer(&String::from_utf8_lossy(&output.stdout)),
        Err(error) => Helper::Refused(format!("it could not be started ({error})")),
    }
}

pub(super) fn state_for(command: &ResidentCommand) -> Helper {
    if *command == ResidentCommand::Enable {
        return state();
    }
    if installed() {
        return Helper::Ready;
    }
    Helper::Missing
}

fn from_answer(answer: &str) -> Helper {
    for line in answer.lines() {
        if line == READY {
            return Helper::Ready;
        }
        if let Some(reason) = line.strip_prefix(REFUSED) {
            return Helper::Refused(reason.to_string());
        }
    }
    Helper::TooOld
}

pub(super) fn run(command: &ResidentCommand) -> Result<()> {
    if let Some(problem) = state_for(command).problem() {
        bail!(problem);
    }
    let mut child = elevation::spawn_privileged(
        TRAY_RESIDENT_POLICY_BINARY_NAME,
        Path::new(DEB_ADAPTER_PATH),
        &arguments(command),
    )
    .context("failed to ask for the password")?;
    let status = child
        .wait()
        .context("failed to wait for the resident policy helper")?;
    PrivilegedExit::check(status)
        .with_context(|| format!("resident policy {} did not finish", command.operation()))
}

fn arguments(command: &ResidentCommand) -> Vec<OsString> {
    let mut arguments = vec![
        OsString::from(command.operation()),
        OsString::from("--policy"),
        OsString::from(NVIDIA_POLICY_ID),
    ];
    if let Some(owner) = command.owner() {
        arguments.push(OsString::from("--owner"));
        arguments.push(OsString::from(owner.as_str()));
    }
    arguments
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_host_fixes::policy::cli::parse_args;

    #[test]
    fn the_answer_of_the_helper_decides_whether_it_can_be_asked() {
        let cases = [
            ("ready\n", Helper::Ready),
            (
                "refused: dpkg is missing\n",
                Helper::Refused("dpkg is missing".to_string()),
            ),
            ("", Helper::TooOld),
            ("already\n", Helper::TooOld),
        ];
        for (answer, expected) in cases {
            assert_eq!(from_answer(answer), expected, "{answer:?}");
            assert_eq!(expected.problem().is_none(), expected == Helper::Ready);
        }
    }

    #[test]
    fn the_helper_understands_the_arguments_it_is_given() {
        let owner = qol_host_fixes::policy::ResidencyOwnerId::parse("qol-resident-abc").unwrap();
        for command in [
            ResidentCommand::Enable,
            ResidentCommand::Disable { owner: None },
            ResidentCommand::Disable {
                owner: Some(owner.clone()),
            },
            ResidentCommand::Join {
                owner: owner.clone(),
            },
            ResidentCommand::Transfer { owner },
        ] {
            let arguments = arguments(&command)
                .into_iter()
                .map(|argument| argument.into_string().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(parse_args(&arguments).unwrap().command, command);
        }
    }
}
