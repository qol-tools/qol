use std::collections::HashMap;
use std::sync::LazyLock;

use qol_work_queue::{Entry, Run, State, WorkQueue};

use super::UPDATE_ALREADY_RUNNING;

pub(crate) const HOST_ID: &str = "qol-tray";
const ALREADY_QUEUED: &str = "Already queued or updating";

pub(crate) static QUEUE: LazyLock<WorkQueue<Operation>> = LazyLock::new(WorkQueue::new);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Operation {
    Install,
    Update,
    Remove,
    Host {
        confirm_after_restart: bool,
        update_plugins: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobState {
    Queued,
    Updating,
    Failed,
    Removing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateJob {
    pub(crate) state: JobState,
    pub(crate) operation: Operation,
    pub(crate) progress: Option<u8>,
    pub(crate) reason: Option<String>,
    pub(crate) order: u64,
}

pub(crate) fn push(id: &str, operation: Operation) -> Result<(), String> {
    let run = match operation {
        Operation::Host { .. } => Run::Alone,
        Operation::Install | Operation::Update | Operation::Remove => Run::InOrder,
    };
    QUEUE
        .push(id, operation, run)
        .map_err(|_| refusal(QUEUE.get(id).map(|entry| entry.state)).to_string())
}

pub(crate) fn update_after_failed_host(queue: &WorkQueue<Operation>, plugins: &[String]) {
    for id in plugins {
        if queue
            .push_behind(id, Operation::Update, Run::InOrder)
            .is_err()
        {
            log::warn!("{id} already has a job, so Update all left it alone");
        }
    }
}

fn refusal(own: Option<State>) -> &'static str {
    match own {
        Some(State::Queued | State::Running) => ALREADY_QUEUED,
        _ => UPDATE_ALREADY_RUNNING,
    }
}

pub(crate) fn snapshot() -> HashMap<String, UpdateJob> {
    QUEUE
        .snapshot()
        .into_iter()
        .map(|(id, entry)| (id, update_job(entry)))
        .collect()
}

pub(crate) fn get(id: &str) -> Option<UpdateJob> {
    QUEUE.get(id).map(update_job)
}

fn update_job(entry: Entry<Operation>) -> UpdateJob {
    let state = match (entry.state, &entry.task) {
        (State::Failed, _) => JobState::Failed,
        (_, Operation::Remove) => JobState::Removing,
        (State::Queued, _) => JobState::Queued,
        (State::Running, _) => JobState::Updating,
    };
    UpdateJob {
        state,
        operation: entry.task,
        progress: entry.progress,
        reason: entry.reason,
        order: entry.order,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    fn entry(state: State, task: Operation) -> Entry<Operation> {
        Entry {
            task,
            state,
            progress: Some(7),
            reason: None,
            order: 3,
        }
    }

    #[test]
    fn a_refused_push_names_its_own_job_before_the_one_blocking_everything() {
        assert_eq!(refusal(Some(State::Queued)), "Already queued or updating");
        assert_eq!(refusal(Some(State::Running)), "Already queued or updating");
        assert_eq!(refusal(Some(State::Failed)), "An update is already running");
        assert_eq!(refusal(None), "An update is already running");
    }

    #[tokio::test]
    async fn the_plugins_of_update_all_still_update_when_qol_tray_fails() {
        let plugins = vec!["qol-launcher".to_string(), "qol-lights".to_string()];
        let queue = Arc::new(WorkQueue::new());
        let host = Operation::Host {
            confirm_after_restart: true,
            update_plugins: plugins.clone(),
        };
        queue.push(HOST_ID, host, Run::Alone).unwrap();
        let (sender, mut updated) = tokio::sync::mpsc::unbounded_channel();
        let worker = Arc::clone(&queue);
        tokio::spawn(async move {
            worker
                .run(|id, operation| {
                    let (sender, queue) = (sender.clone(), Arc::clone(&worker));
                    async move {
                        let Operation::Host { update_plugins, .. } = operation else {
                            sender.send(id).unwrap();
                            return Ok(());
                        };
                        update_after_failed_host(&queue, &update_plugins);
                        Err("no password".to_string())
                    }
                })
                .await
        });
        for plugin in plugins {
            let id = tokio::time::timeout(Duration::from_secs(5), updated.recv()).await;
            assert_eq!(id.unwrap(), Some(plugin));
        }
        let host = queue.get(HOST_ID).unwrap();
        assert_eq!(host.state, State::Failed);
        assert_eq!(host.reason.as_deref(), Some("no password"));
    }

    #[test]
    fn a_removal_reads_as_removing_and_everything_else_by_its_state() {
        let host = Operation::Host {
            confirm_after_restart: true,
            update_plugins: vec!["qol-launcher".to_string()],
        };
        let cases = [
            (State::Queued, Operation::Remove, JobState::Removing),
            (State::Queued, Operation::Install, JobState::Queued),
            (State::Queued, host.clone(), JobState::Queued),
            (State::Running, Operation::Remove, JobState::Removing),
            (State::Running, Operation::Install, JobState::Updating),
            (State::Running, Operation::Update, JobState::Updating),
            (State::Running, host.clone(), JobState::Updating),
            (State::Failed, Operation::Remove, JobState::Failed),
        ];
        for (state, task, expected) in cases {
            let label = format!("{state:?} {task:?}");
            let job = update_job(entry(state, task.clone()));
            assert_eq!(job.state, expected, "{label}");
            assert_eq!(job.operation, task, "{label}");
            assert_eq!((job.progress, job.order), (Some(7), 3));
        }
    }
}
