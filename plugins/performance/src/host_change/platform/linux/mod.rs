use std::path::{Path, PathBuf};

use crate::apps::AppRow;
use crate::host_change::{ChangeError, ChangeState, Prepared, Undone};

use self::inspect::{inspect, Drift, Inspection, Standing};
use self::script::real_path;

mod digest;
mod dpkg;
mod inspect;
mod mount;
mod script;
mod wrapper;
pub(crate) use wrapper::is_wrapper;

fn privileged(label: &str, script: &str, args: &[String]) -> anyhow::Result<()> {
    qol_host_fixes::elevation::run_privileged(label, script, args)
}

fn check_current_plugin() -> Result<(), String> {
    let binary =
        std::env::current_exe().map_err(|error| format!("Cannot locate Performance: {error}"))?;
    wrapper::check_plugin(&binary)
}

pub(crate) fn state(app: &AppRow) -> ChangeState {
    match inspect(app) {
        Inspection::Off(_) => match check_current_plugin() {
            Ok(()) => ChangeState::Off,
            Err(reason) => ChangeState::Unavailable(reason),
        },
        Inspection::Ours(_, Standing::Intact(_)) => match check_current_plugin() {
            Ok(()) => ChangeState::On,
            Err(reason) => ChangeState::Drifted(reason),
        },
        Inspection::Ours(launcher, Standing::Drifted(drift)) => {
            ChangeState::Drifted(drift.text(app, &launcher))
        }
        Inspection::Unavailable(why) => ChangeState::Unavailable(why),
    }
}

pub(crate) fn prepare(app: &AppRow, plugin_binary: &Path) -> Result<Prepared, ChangeError> {
    match inspect(app) {
        Inspection::Off(launcher) => {
            wrapper::check_plugin(plugin_binary).map_err(ChangeError::Unavailable)?;
            let real = real_path(&launcher);
            let wrapper = wrapper::render(plugin_binary, app.command_name(), &real)?;
            Ok(Prepared { wrapper, launcher })
        }
        Inspection::Ours(_, Standing::Intact(_)) => Err(ChangeError::Refused(format!(
            "{} already starts on the faster path.",
            app.name
        ))),
        Inspection::Ours(launcher, Standing::Drifted(drift)) => Err(ChangeError::Refused(format!(
            "{} Turn it off first.",
            drift.text(app, &launcher)
        ))),
        Inspection::Unavailable(why) => Err(ChangeError::Unavailable(why)),
    }
}

pub(crate) fn install(prepared: &Prepared) -> Result<(), ChangeError> {
    script::install(&privileged, &prepared.launcher, &prepared.wrapper)
}

pub(crate) fn remove(app: &AppRow) -> Result<Undone<PathBuf>, ChangeError> {
    remove_inspected(app, inspect(app))
}

fn remove_inspected(app: &AppRow, inspection: Inspection) -> Result<Undone<PathBuf>, ChangeError> {
    match inspection {
        Inspection::Off(_) => Ok(Undone::AlreadyGone),
        Inspection::Unavailable(reason) => Err(ChangeError::Unavailable(reason)),
        Inspection::Ours(launcher, Standing::Intact(sum)) => {
            script::remove(&privileged, &launcher, &sum)
        }
        Inspection::Ours(launcher, Standing::Drifted(Drift::WrapperMissing)) => {
            script::remove(&privileged, &launcher, "")
        }
        Inspection::Ours(launcher, Standing::Drifted(Drift::WrapperEdited)) => {
            Ok(Undone::LeftUserChange(format!(
                "{} It was left as it is, with the real launcher still moved aside.",
                Drift::WrapperEdited.text(app, &launcher)
            )))
        }
        Inspection::Ours(launcher, Standing::Drifted(Drift::RealMissing)) => Err(
            ChangeError::Refused(Drift::RealMissing.text(app, &launcher)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_verified_off_launcher_is_already_gone() {
        let app = AppRow::discord();
        assert_eq!(
            remove_inspected(&app, Inspection::Unavailable("probe failed".into())),
            Err(ChangeError::Unavailable("probe failed".into()))
        );
        assert_eq!(
            remove_inspected(&app, Inspection::Off("/usr/bin/discord".into())),
            Ok(Undone::AlreadyGone)
        );
    }
}
