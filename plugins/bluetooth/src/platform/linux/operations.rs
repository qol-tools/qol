use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::Result;
use bluer::{Adapter, Address};
use futures::future::{pending, LocalBoxFuture};
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use qol_plugin_daemon::answer::Answer;
use qol_runtime::could_not;

use super::{
    apply_report, complete_device_action_within, connect_with, ensure_powered,
    finish_device_action, reconnect_with, redacted, remove_with, report_failed_reconnect,
    report_reconnect, schedule_failed, trace_remove_action, Budget, ConnectionMode,
    ConnectionSource, DaemonHooks, ReconnectConfig, ReconnectReport, ReconnectSelection,
    RetryState, EXPLICIT_DEVICE_ACTION_TIMEOUT, RECONNECT_ATTEMPT,
};

const HOLD_RECHECK: Duration = Duration::from_secs(5);

pub(super) enum Completion {
    Retry(Address, u32, Result<()>),
    Reconnect(ReconnectSelection, Answer, Result<ReconnectReport>),
    Remove(Address, Result<()>),
}

#[derive(Default)]
pub(super) struct DaemonOperations {
    pending: FuturesUnordered<LocalBoxFuture<'static, Completion>>,
    retrying: HashSet<Address>,
}

impl DaemonOperations {
    pub(super) fn retry_deadline(
        &self,
        retries: &HashMap<Address, RetryState>,
        powered: bool,
    ) -> Option<Instant> {
        if !powered {
            return None;
        }
        retries
            .iter()
            .filter(|(address, _)| !self.retrying.contains(address))
            .filter_map(|(address, state)| {
                let due = state.due()?;
                if crate::handoff::held(&address.to_string()) {
                    return Some(due.max(Instant::now() + HOLD_RECHECK));
                }
                Some(due)
            })
            .min()
    }

    pub(super) fn start_due(&mut self, adapter: &Adapter, retries: &HashMap<Address, RetryState>) {
        let now = Instant::now();
        for (&address, state) in retries {
            if !state.is_due(now)
                || self.retrying.contains(&address)
                || crate::handoff::held(&address.to_string())
            {
                continue;
            }
            self.retrying.insert(address);
            let attempt = state.failures() + 1;
            let adapter = adapter.clone();
            self.pending.push(
                async move {
                    qol_runtime::probe!(
                        "BLUETOOTH_ATTEMPT",
                        "device={} source=auto_retry attempt={attempt}",
                        redacted(address)
                    );
                    let result = complete_device_action_within(
                        "Reconnect",
                        EXPLICIT_DEVICE_ACTION_TIMEOUT,
                        connect_with(
                            &adapter,
                            address,
                            ConnectionMode::Reconnect,
                            ConnectionSource::AutoRetry,
                            None,
                        ),
                    )
                    .await
                    .map(|_| ());
                    Completion::Retry(address, attempt, result)
                }
                .boxed_local(),
            );
        }
    }

    pub(super) fn reconnect(
        &mut self,
        adapter: Adapter,
        config: ReconnectConfig,
        selection: ReconnectSelection,
        answer: Answer,
    ) {
        self.pending.push(
            async move {
                let result = async {
                    ensure_powered(&adapter, config.power_on_adapter).await?;
                    reconnect_with(&adapter, &config, selection).await
                }
                .await;
                Completion::Reconnect(selection, answer, result)
            }
            .boxed_local(),
        );
    }

    pub(super) fn remove(&mut self, adapter: Adapter, address: Address) {
        self.pending.push(
            async move {
                let result = complete_device_action_within(
                    "Remove",
                    EXPLICIT_DEVICE_ACTION_TIMEOUT,
                    remove_with(&adapter, address),
                )
                .await;
                Completion::Remove(address, result)
            }
            .boxed_local(),
        );
    }

    pub(super) async fn next(&mut self) -> Completion {
        if self.pending.is_empty() {
            return pending().await;
        }
        let completion = self
            .pending
            .next()
            .await
            .expect("the operation queue is not empty");
        if let Completion::Retry(address, _, _) = &completion {
            self.retrying.remove(address);
        }
        completion
    }
}

pub(super) fn complete(
    completion: Completion,
    retries: &mut HashMap<Address, RetryState>,
    config: &ReconnectConfig,
    hooks: DaemonHooks,
    subscribed: &mut HashSet<Address>,
    watch_states: &mut HashMap<Address, Budget>,
) {
    match completion {
        Completion::Retry(address, attempt, Ok(())) => {
            if let Some(state) = retries.get_mut(&address) {
                state.connected();
            }
            qol_runtime::probe!(
                "BLUETOOTH_RESULT",
                "device={} source=auto_retry outcome=connected attempt={attempt}",
                redacted(address)
            );
        }
        Completion::Retry(address, _, Err(error)) => {
            log::warn!(
                "Bluetooth reconnect failed for {}: {error:#}",
                redacted(address)
            );
            schedule_failed(retries, &[address], config, Instant::now());
        }
        Completion::Reconnect(selection, answer, Ok(report)) => {
            apply_report(retries, &report, config);
            answer.end(report.ended());
            report_reconnect(&report, selection);
        }
        Completion::Reconnect(selection, answer, Err(error)) => {
            answer.failed(&could_not(RECONNECT_ATTEMPT).caused_by(&error));
            report_failed_reconnect(selection, "reconnect")
        }
        Completion::Remove(address, result) => {
            finish_device_action("Remove", &result);
            if result.is_ok() {
                retries.remove(&address);
                subscribed.remove(&address);
                watch_states.remove(&address);
                (hooks.forget_managed)(config, &address.to_string());
            }
            trace_remove_action(address, result);
        }
    }
}
