use std::fmt;
use std::path::{Path, PathBuf};

use crate::apps::{self, AppRow, CensusError, CopyId, Launch};

mod digest;
mod platform;
mod restart;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeId {
    pub app: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeState {
    Off,
    On,
    Drifted(String),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub id: ChangeId,
    pub steps: Vec<String>,
    pub restarts: Vec<CopyId>,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    Done,
    DoneAppsStillOld(Vec<CopyId>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undone {
    Restored,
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
    pub(crate) steps: Vec<String>,
    pub(crate) wrapper: String,
    pub(crate) launcher: PathBuf,
}

pub fn state(app: &AppRow) -> ChangeState {
    platform::state(app)
}

pub fn plan(app: &AppRow, plugin_binary: &Path) -> Result<Plan, ChangeError> {
    let (prepared, restarts) = derive(app, plugin_binary)?;
    Ok(Plan {
        id: ChangeId { app: app.id },
        digest: digest::of(&prepared),
        steps: prepared.steps,
        restarts,
    })
}

pub fn apply(app: &AppRow, plugin_binary: &Path, digest: &str) -> Result<Applied, ChangeError> {
    let (prepared, restarts) = derive(app, plugin_binary)?;
    check_digest(app, &prepared, digest)?;
    platform::install(&prepared)?;
    restart::restart(app, &prepared.launcher, &restarts)
}

pub fn undo(app: &AppRow) -> Result<Undone, ChangeError> {
    platform::remove(app)
}

fn check_digest(app: &AppRow, prepared: &Prepared, digest: &str) -> Result<(), ChangeError> {
    if digest::of(prepared) == digest {
        return Ok(());
    }
    Err(ChangeError::Refused(format!(
        "Something about {} changed since you were asked, so nothing was touched. Try again.",
        app.name
    )))
}

fn derive(app: &AppRow, plugin_binary: &Path) -> Result<(Prepared, Vec<CopyId>), ChangeError> {
    let prepared = platform::prepare(app, plugin_binary)?;
    let restarts = stale_copies(app)?;
    Ok((prepared, restarts))
}

fn stale_copies(app: &AppRow) -> Result<Vec<CopyId>, ChangeError> {
    let copies = apps::running(app).map_err(|error| match error {
        CensusError::Unsupported(reason) => ChangeError::Unavailable(reason.to_string()),
        CensusError::Io(reason) => ChangeError::Failed(format!(
            "Could not check whether {} is running: {reason}",
            app.name
        )),
    })?;
    Ok(copies
        .into_iter()
        .filter(|copy| !on_paths(app, &copy.launch))
        .map(|copy| copy.id)
        .collect())
}

fn on_paths(app: &AppRow, launch: &Launch) -> bool {
    match launch {
        Launch::Paths(found) => app.paths.iter().all(|path| found.contains(path.0)),
        Launch::Unreadable(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn discord() -> &'static AppRow {
        apps::by_command("discord").expect("the app table lists Discord")
    }

    fn found(ids: &[&str]) -> Launch {
        Launch::Paths(ids.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>())
    }

    #[test]
    fn a_copy_counts_as_on_the_path_only_when_it_lists_every_path_of_its_app() {
        let app = discord();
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
        for (label, launch, expected) in cases {
            assert_eq!(on_paths(app, &launch), expected, "case: {label}");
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

    #[test]
    fn a_digest_that_does_not_match_is_refused_and_one_that_matches_passes() {
        let app = discord();
        let prepared = Prepared {
            steps: vec!["step".to_string()],
            wrapper: "wrapper".to_string(),
            launcher: PathBuf::from("/usr/bin/discord"),
        };
        let right = digest::of(&prepared);
        assert_eq!(check_digest(app, &prepared, &right), Ok(()));
        assert!(matches!(
            check_digest(app, &prepared, "not-the-digest"),
            Err(ChangeError::Refused(_))
        ));
    }
}
