use std::path::{Path, PathBuf};

use super::ops::Held;
use super::Browser;
use crate::activity::{Act, Done, Mode, Outcome};
use crate::ops::history::{self, Action, Direction, Reason, StepId};
use crate::ops::{Failure, Verb};

impl Browser {
    pub(super) fn folder_of(&self, step: StepId) -> PathBuf {
        self.ops.history.step(step).map_or_else(
            || self.folder().to_path_buf(),
            |found| step_folder(&found.action, self.folder()),
        )
    }
}

pub(super) fn held_act(held: Held) -> Act {
    match held {
        Held::Copied => Act::Copy,
        Held::Cut => Act::Cut,
    }
}

pub(super) fn direction_act(direction: Direction) -> Act {
    match direction {
        Direction::Undo => Act::Undo,
        Direction::Redo => Act::Redo,
    }
}

pub(super) fn step_act(action: &Action) -> Act {
    match action {
        Action::Transfer {
            verb: Verb::Duplicate,
            ..
        } => Act::Duplicate,
        Action::Transfer { .. } => Act::Paste,
        Action::Rename { .. } => Act::Rename,
        Action::NewFile(_) => Act::NewFile,
        Action::NewFolder(_) => Act::NewFolder,
        Action::Trash(_) => Act::Trash,
        Action::Erase(_) => Act::Delete,
    }
}

pub(super) fn step_folder(action: &Action, here: &Path) -> PathBuf {
    match action {
        Action::Transfer { into, .. } => into.clone(),
        Action::Rename { from, .. } => parent_of(std::slice::from_ref(from), here),
        Action::NewFile(path) | Action::NewFolder(path) => {
            parent_of(std::slice::from_ref(path), here)
        }
        Action::Trash(paths) | Action::Erase(paths) => parent_of(paths, here),
    }
}

fn mode_of(verb: Verb) -> Option<Mode> {
    match verb {
        Verb::Copy => Some(Mode::Copy),
        Verb::Move => Some(Mode::Move),
        Verb::Duplicate => None,
    }
}

pub(super) fn parent_of(paths: &[PathBuf], here: &Path) -> PathBuf {
    paths
        .first()
        .and_then(|path| path.parent())
        .unwrap_or(here)
        .to_path_buf()
}

pub(super) fn transfer_done(verb: Verb, placed: usize, failed: usize, stopped: bool) -> Done {
    let done = Done::counted(placed, failed).in_mode(mode_of(verb));
    if stopped {
        return Done {
            outcome: Outcome::Stopped,
            ..done
        };
    }
    done
}

pub(super) fn undo_done(
    action: &Action,
    outcomes: &[(usize, history::Outcome)],
    vanished: bool,
) -> Done {
    let did = outcomes
        .iter()
        .filter(|(_, outcome)| {
            matches!(
                outcome,
                history::Outcome::Undone(_) | history::Outcome::Redone(_)
            )
        })
        .count();
    let done = Done::counted(did, outcomes.len() - did).undoing(Some(step_act(action)));
    if vanished {
        return Done {
            outcome: Outcome::Stopped,
            ..done
        };
    }
    done
}

pub(super) fn undo_errors(outcomes: &[(usize, history::Outcome)]) -> Vec<(&Path, &str)> {
    outcomes
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            history::Outcome::Stays(Reason::Failed(path, reason))
            | history::Outcome::Leaves(Reason::Failed(path, reason))
            | history::Outcome::Stays(Reason::NoTrash(path, reason))
            | history::Outcome::Leaves(Reason::NoTrash(path, reason)) => {
                Some((path.as_path(), reason.as_str()))
            }
            history::Outcome::Undone(_)
            | history::Outcome::Redone(_)
            | history::Outcome::Stays(_)
            | history::Outcome::Leaves(_) => None,
        })
        .collect()
}

pub(super) fn log_failures(what: &str, failures: &[Failure], total: usize) {
    let Some(first) = failures.first() else {
        return;
    };
    log::error!(
        "could not {what} {} of {total} items; the first was {}: {}",
        failures.len(),
        first.path.display(),
        first.reason
    );
    for failure in &failures[1..] {
        log::debug!(
            "could not {what} {}: {}",
            failure.path.display(),
            failure.reason
        );
    }
}
