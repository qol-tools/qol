use std::fmt;
use std::path::{Path, PathBuf};

use crate::apps::{self, AppRow, CensusError, CopyId, Launch};

mod platform;
mod restart;
pub(crate) use platform::is_wrapper;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeState {
    Off,
    On,
    Drifted(String),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Done,
    DoneAppsStillOld(Vec<CopyId>),
    LeftInBackground(Vec<CopyId>),
    ReopenFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undone<T = Applied> {
    Restored(T),
    LeftUserChange(String),
    AlreadyGone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    Unavailable(String),
    Refused(String),
    Dismissed,
    Failed(String),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(text) | Self::Refused(text) | Self::Failed(text) => {
                formatter.write_str(text)
            }
            Self::Dismissed => {
                formatter.write_str("The password window was closed. Nothing changed.")
            }
        }
    }
}

impl std::error::Error for ChangeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prepared {
    pub(crate) wrapper: String,
    pub(crate) launcher: PathBuf,
}

pub fn state(app: &AppRow) -> ChangeState {
    platform::state(app)
}

pub fn apply(app: &AppRow, plugin_binary: &Path) -> Result<Applied, ChangeError> {
    let prepared = platform::prepare(app, plugin_binary)?;
    let copies = stale_copies(app, true)?;
    apps::save_launcher(app, Some(&prepared.launcher)).map_err(ChangeError::Failed)?;
    if let Err(error) = platform::install(&prepared) {
        if state(app) == ChangeState::Off {
            apps::save_launcher(app, None).map_err(ChangeError::Failed)?;
        }
        return Err(error);
    }
    crate::start::launcher_changed(app, true);
    Ok(restart::restart(&prepared.launcher, &copies))
}

pub fn undo(app: &AppRow) -> Result<Undone, ChangeError> {
    let copies = stale_copies(app, false)?;
    let removed = platform::remove(app)?;
    if !matches!(removed, Undone::LeftUserChange(_)) {
        crate::start::launcher_changed(app, false);
        apps::save_launcher(app, None).map_err(ChangeError::Failed)?;
    }
    match removed {
        Undone::Restored(launcher) => Ok(Undone::Restored(restart::restart(&launcher, &copies))),
        Undone::LeftUserChange(why) => Ok(Undone::LeftUserChange(why)),
        Undone::AlreadyGone => Ok(Undone::AlreadyGone),
    }
}

fn stale_copies(app: &AppRow, enable: bool) -> Result<Vec<CopyId>, ChangeError> {
    let copies = apps::running(app).map_err(|error| match error {
        CensusError::Unsupported(reason) => ChangeError::Unavailable(reason.to_string()),
        CensusError::Io(reason) => {
            log::warn!("cannot tell whether {} is running: {reason}", app.name);
            ChangeError::Failed(format!(
                "qol cannot tell whether {} is running. Try again.",
                app.name
            ))
        }
    })?;
    Ok(copies
        .into_iter()
        .filter(|copy| needs_restart(app, &copy.launch, enable))
        .map(|copy| copy.id)
        .collect())
}

fn needs_restart(app: &AppRow, launch: &Launch, enable: bool) -> bool {
    if enable {
        app.paths.iter().any(|path| !launch.includes(*path))
    } else {
        app.paths.iter().any(|path| launch.includes(*path))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn found(ids: &[&str]) -> Launch {
        Launch::Paths(ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>())
    }

    #[test]
    fn only_a_copy_on_the_old_path_needs_a_restart() {
        let app = AppRow::discord();
        let wanted = app.paths.first().expect("Discord has a path").0;
        let cases = [
            ("has the path", found(&[wanted]), true),
            ("has more than the path", found(&[wanted, "other"]), true),
            ("has none", found(&[]), false),
            ("has another path only", found(&["other"]), false),
            (
                "cannot be read",
                Launch::Unreadable("denied".to_string()),
                false,
            ),
        ];
        for (label, launch, on) in cases {
            assert_eq!(needs_restart(&app, &launch, true), !on, "enable: {label}");
            assert_eq!(needs_restart(&app, &launch, false), on, "disable: {label}");
        }
    }

    #[test]
    fn every_error_reads_as_a_plain_sentence() {
        let cases = [
            (ChangeError::Unavailable("not here".into()), "not here"),
            (ChangeError::Refused("no".into()), "no"),
            (ChangeError::Failed("broke".into()), "broke"),
            (
                ChangeError::Dismissed,
                "The password window was closed. Nothing changed.",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
        }
    }
}
