use std::path::Path;

use crate::apps::AppRow;
use crate::host_change::{ChangeError, ChangeState, Prepared, Undone};

use self::inspect::{inspect, Drift, Inspection, Standing};
use self::script::real_path;

mod dpkg;
mod inspect;
mod mount;
mod script;
mod wrapper;

fn privileged(label: &str, script: &str, args: &[String]) -> anyhow::Result<()> {
    qol_host_fixes::elevation::run_privileged(label, script, args)
}

pub(crate) fn state(app: &AppRow) -> ChangeState {
    match inspect(app) {
        Inspection::Off(_) => ChangeState::Off,
        Inspection::Ours(_, Standing::Intact(_)) => ChangeState::On,
        Inspection::Ours(launcher, Standing::Drifted(drift)) => {
            ChangeState::Drifted(drift.text(app, &launcher))
        }
        Inspection::Unavailable(why) => ChangeState::Unavailable(why),
    }
}

pub(crate) fn prepare(app: &AppRow, plugin_binary: &Path) -> Result<Prepared, ChangeError> {
    match inspect(app) {
        Inspection::Off(launcher) => {
            let real = real_path(&launcher);
            let wrapper = wrapper::render(plugin_binary, app.command, &real)?;
            Ok(Prepared {
                steps: steps(app, &launcher, &real),
                wrapper,
                launcher,
            })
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

pub(crate) fn remove(app: &AppRow) -> Result<Undone, ChangeError> {
    match inspect(app) {
        Inspection::Off(_) | Inspection::Unavailable(_) => Ok(Undone::AlreadyGone),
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

fn steps(app: &AppRow, launcher: &Path, real: &Path) -> Vec<String> {
    vec![
        format!(
            "Move the real {} launcher from {} to {}, using the package manager's own move-aside tool so updates keep working.",
            app.name,
            launcher.display(),
            real.display()
        ),
        format!(
            "Put a small starter at {} that starts {} on the faster path, and starts the real {} as usual if qol is ever removed.",
            launcher.display(),
            app.name,
            app.name
        ),
        "Turn it off here at any time to put everything back.".to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_consent_steps_name_the_app_and_both_paths_in_plain_words() {
        let app = crate::apps::by_command("discord").expect("the app table lists Discord");
        let steps = steps(
            app,
            Path::new("/usr/bin/discord"),
            Path::new("/usr/bin/discord.qol-real"),
        );
        assert_eq!(steps.len(), 3);
        assert!(steps[0].contains("/usr/bin/discord to /usr/bin/discord.qol-real"));
        assert!(steps[1].contains(app.name));
        assert!(steps.iter().all(|step| !step.contains('\u{2014}')));
    }
}
