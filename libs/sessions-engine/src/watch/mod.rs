use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{anyhow, Context, Result};
use qol_sim::{Clock, SystemClock};
use qol_terminal_sessions::{
    ScreenReader, SessionBinding, SessionFacts, SessionInventory, TerminalError,
    TerminalSessionService, TextInput,
};
use serde::{Deserialize, Serialize};

use super::bridge::{PendingBridgeStore, PendingRound};
use super::spawn::{SpawnLedger, SpawnLocks};

mod evidence;

use qol_terminal_sessions::cli::{
    below_composer, composer_screen, read_composer, CliComposer, CliRuntimeState,
    CliSessionInterpreter, ComposerGuard, Typed, Typing, QUIET,
};

const POLL_BASE: Duration = Duration::from_secs(3);
const POLL_CAP: Duration = Duration::from_secs(5);
const STALL_AFTER: Duration = Duration::from_secs(15 * 60);
const FAULT_AFTER: Duration = Duration::from_secs(2 * 60);
const SCREEN_SNAPSHOT_MAX_BYTES: usize = 64 * 1024;
const WAKE_SNIPPET_MAX_BYTES: usize = 8 * 1024;
const WAKE_COMPOSER_POLL_INTERVAL: Duration = Duration::from_secs(1);
const WAKE_UNREADABLE_POLLS: usize = 30;
const WAKE_DRAFT_SETTLE_POLLS: usize = 10;
const WAKE_DRAFT_NOTIFY_POLLS: usize = 30;
const WATCH_ALL_KEY: &str = "watch-all";

#[derive(Clone, Copy)]
pub(super) struct WatchConfig {
    poll_base: Duration,
    poll_cap: Duration,
    stall_after: Duration,
    fault_after: Duration,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            poll_base: POLL_BASE,
            poll_cap: POLL_CAP,
            stall_after: STALL_AFTER,
            fault_after: FAULT_AFTER,
        }
    }
}

#[cfg(test)]
impl WatchConfig {
    pub(super) fn fast_for_tests() -> Self {
        Self {
            poll_base: Duration::from_millis(1),
            poll_cap: Duration::from_millis(4),
            stall_after: Duration::from_secs(3600),
            fault_after: Duration::from_secs(3600),
        }
    }
}

struct WatchedRound {
    session: String,
    binding: SessionBinding,
    driver: String,
    marker: String,
    reads: u64,
    last_screen: Option<String>,
    last_signature: Option<String>,
    last_change: Instant,
    marker_seen: bool,
    runtime_working_seen: bool,
    transcript_ready_seen: bool,
    ready_polls: u32,
    external_id_captured: bool,
    external_id_attempts: u32,
    autoclose: bool,
    silent_wake: bool,
    group: Option<String>,
    label: Option<String>,
    started_at: Option<SystemTime>,
    transcript_paths: Vec<std::path::PathBuf>,
    transcript_pinned: bool,
    transcript_owned_seen: bool,
    agent_assignment: Option<super::agent_policy::AgentAssignment>,
    nudged_report: Option<String>,
}

impl WatchedRound {
    fn new(round: PendingRound, now: Instant) -> Result<Self> {
        let binding = round
            .session
            .parse()
            .map_err(|_| anyhow!("pending checkpoint carries an invalid session token"))?;
        Ok(Self {
            session: round.session,
            binding,
            driver: round.driver,
            marker: round.completion_marker,
            reads: 0,
            last_screen: None,
            last_signature: None,
            last_change: now,
            marker_seen: false,
            runtime_working_seen: false,
            transcript_ready_seen: false,
            ready_polls: 0,
            external_id_captured: false,
            external_id_attempts: 0,
            autoclose: round.autoclose,
            silent_wake: round.silent_wake,
            group: round.group,
            label: round.label,
            started_at: round.started_at,
            transcript_paths: round.transcript_paths,
            transcript_pinned: false,
            transcript_owned_seen: false,
            agent_assignment: round.agent_assignment,
            nudged_report: None,
        })
    }

    fn report_or_nudged(&self, report: String) -> String {
        match &self.nudged_report {
            Some(nudged) if report.trim().is_empty() => nudged.clone(),
            _ => report,
        }
    }

    fn observe_screen(&mut self, screen: &str, now: Instant) -> bool {
        let signature = qol_terminal_sessions::cli::activity_signature(screen);
        let moved = self.last_signature.as_deref() != Some(signature.as_str());
        self.last_screen = Some(screen.to_owned());
        if moved {
            self.last_signature = Some(signature);
            self.last_change = now;
        }
        moved
    }

    fn capture_external_id_bounded(
        &mut self,
        terminals: &TerminalSessionService,
        interpreter: &CliSessionInterpreter,
        ledger: &SpawnLedger,
        locks: &SpawnLocks,
    ) -> bool {
        if self.external_id_captured || self.external_id_attempts >= EXTERNAL_ID_MAX_ATTEMPTS {
            return self.external_id_captured;
        }
        self.external_id_attempts += 1;
        let captured = matches!(
            super::spawn::capture_lane_external_id(
                terminals,
                interpreter,
                ledger,
                locks,
                &self.binding,
                &self.marker,
                self.started_at,
            ),
            super::spawn::ExternalIdCapture::Authoritative
        );
        self.external_id_captured = captured;
        captured
    }
}

pub(super) fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    let mut owner: Option<String> = None;
    let mut tokens = Vec::new();
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        let text = argument
            .to_str()
            .ok_or_else(|| anyhow!("watch tokens must be valid UTF-8"))?;
        if text == "--owner" {
            let key = arguments
                .next()
                .ok_or_else(|| anyhow!("--owner requires a key"))?
                .to_str()
                .ok_or_else(|| anyhow!("the watch owner must be valid UTF-8"))?;
            owner = Some(key.to_owned());
            continue;
        }
        text.parse::<SessionBinding>()
            .map_err(|_| anyhow!("invalid session token `{text}`"))?;
        tokens.push(text.to_owned());
    }
    let trace_dir = qol_config::data_subdir("sessions").unwrap_or_else(|| ".".into());
    watch_scoped(
        &TerminalSessionService::system(),
        &CliSessionInterpreter::system(),
        &PendingBridgeStore::system()?,
        &SpawnLedger::system()?,
        &SpawnLocks::system()?,
        &tokens,
        owner.as_deref(),
        out,
        err,
        &trace_dir,
        WatchConfig::default(),
        &SystemClock,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn watch(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &PendingBridgeStore,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    tokens: &[String],
    out: &mut dyn Write,
    trace_dir: &std::path::Path,
    config: WatchConfig,
) -> Result<()> {
    watch_scoped(
        terminals,
        interpreter,
        pending,
        ledger,
        locks,
        tokens,
        None,
        out,
        &mut std::io::sink(),
        trace_dir,
        config,
        &SystemClock,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn watch_scoped(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &PendingBridgeStore,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    tokens: &[String],
    owner: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    trace_dir: &std::path::Path,
    config: WatchConfig,
    clock: &dyn Clock,
) -> Result<()> {
    let watch_lock = if tokens.is_empty() && owner.is_none() {
        let key = qol_terminal_sessions::SpawnKey::new(WATCH_ALL_KEY)
            .context("watch lock key is invalid")?;
        let guard = locks
            .acquire(&key)
            .context("another qol sessions watch is already running")?;
        Some((key, guard))
    } else {
        None
    };
    let owner_lock = match owner {
        Some(key) => {
            let lock_key = qol_terminal_sessions::SpawnKey::new(format!("session-watch-{key}"))
                .context("watch lock key is invalid")?;
            let guard = locks
                .acquire(&lock_key)
                .context("another qol sessions watch is already running for this owner")?;
            Some((lock_key, guard))
        }
        None => None,
    };
    let result = watch_loop(
        terminals,
        interpreter,
        pending,
        ledger,
        locks,
        tokens,
        owner,
        out,
        err,
        trace_dir,
        config,
        clock,
    );
    if let Some((key, guard)) = owner_lock {
        drop(guard);
        locks.remove(&key);
    }
    if let Some((key, guard)) = watch_lock {
        drop(guard);
        locks.remove(&key);
    }
    result
}

const EXTERNAL_ID_MAX_ATTEMPTS: u32 = 5;

struct RoundPoll {
    keep: bool,
    changed: bool,
    released: bool,
}

impl RoundPoll {
    fn of(keep: bool, changed: bool) -> Self {
        Self {
            keep,
            changed,
            released: false,
        }
    }
}

fn completion_event_base(markerless: bool) -> &'static str {
    if markerless {
        "completed_markerless"
    } else {
        "completed"
    }
}

fn finish_lane(
    terminals: &TerminalSessionService,
    pending: &PendingBridgeStore,
    round: &WatchedRound,
    wake_delivered: bool,
) -> Result<()> {
    if !round.autoclose {
        return Ok(());
    }
    if !wake_delivered {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=autoclose_deferred session={} reason=wake_undelivered",
            round.session
        );
        return Ok(());
    }
    close_lane_terminal(terminals, &round.binding);
    pending.close_checkpoints_for_session(&round.session)?;
    qol_runtime::probe!(
        "CLI_SESSION_WATCH",
        "event=checkpoint_closed session={} autoclose=true",
        round.session
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn complete_seen_round(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &PendingBridgeStore,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    round: &mut WatchedRound,
    out: &mut dyn Write,
    err: &mut dyn Write,
    trace_dir: &std::path::Path,
    clock: &dyn Clock,
    screen: &str,
    wake_msg: &str,
    outcome: GroupOutcome,
) -> Result<RoundPoll> {
    if !round.external_id_captured {
        round.capture_external_id_bounded(terminals, interpreter, ledger, locks);
    }
    let markerless = outcome != GroupOutcome::Completed;
    let base = completion_event_base(markerless);
    let tail = screen_tail(screen);
    if let Some(group) = round.group.as_deref() {
        pending.observe(&round.binding, &round.marker, true)?;
        pending.store_screen(&round.binding, &round.marker, tail)?;
        write_group_fragment(
            trace_dir,
            group,
            &round.session,
            tail,
            round.label.as_deref(),
        )?;
        settle_group_member(
            trace_dir,
            group,
            &round.session,
            round.label.as_deref(),
            outcome,
        )?;
        if let Some((combined, delivery)) = maybe_deliver_group_combined(
            pending,
            terminals,
            trace_dir,
            group,
            &round.session,
            &round.driver,
            round.silent_wake,
            clock,
        )? {
            finish_lane(
                terminals,
                pending,
                round,
                delivery.delivered || round.silent_wake,
            )?;
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event={}_group session={} group={} reads={} delivered={} autoclose={}",
                base,
                round.session,
                group,
                round.reads,
                delivery.delivered,
                round.autoclose
            );
            emit_completed(
                out,
                &round.session,
                &round.marker,
                &combined,
                round.autoclose,
                &delivery,
                markerless,
            )?;
            return Ok(RoundPoll::of(false, true));
        }
        finish_lane(terminals, pending, round, true)?;
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event={}_group_awaiting group={} session={} reads={}",
            base,
            group,
            round.session,
            round.reads
        );
        return Ok(RoundPoll::of(false, true));
    }
    if !pending.claim_wake(&round.binding, "completed")? {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=wake_refused session={} kind=completed",
            round.session
        );
        return Ok(RoundPoll {
            keep: false,
            changed: false,
            released: true,
        });
    }
    let delivery = if round.silent_wake {
        let cleaned = if markerless {
            clean_screen(tail)
        } else {
            clean_screen(screen)
        };
        publish_silent_evidence(
            trace_dir,
            locks,
            &round.session,
            &round.marker,
            round.label.as_deref(),
            markerless,
            &cleaned,
            round.agent_assignment.as_ref(),
            err,
        );
        WakeDelivery {
            delivered: false,
            error: None,
        }
    } else {
        deliver_wake(
            terminals,
            trace_dir,
            &round.session,
            &round.driver,
            "completed",
            wake_msg,
            clock,
        )?
    };
    finish_lane(
        terminals,
        pending,
        round,
        delivery.delivered || round.silent_wake,
    )?;
    pending.observe(&round.binding, &round.marker, true)?;
    pending.store_screen(&round.binding, &round.marker, tail)?;
    qol_runtime::probe!(
        "CLI_SESSION_WATCH",
        "event={} session={} reads={} delivered={} autoclose={}",
        base,
        round.session,
        round.reads,
        delivery.delivered,
        round.autoclose
    );
    emit_completed(
        out,
        &round.session,
        &round.marker,
        tail,
        round.autoclose,
        &delivery,
        markerless,
    )?;
    Ok(RoundPoll::of(false, true))
}

fn capture_report(
    paths: &[std::path::PathBuf],
    interpreter: &CliSessionInterpreter,
    since: Option<SystemTime>,
    marker: &str,
    screen: &str,
) -> String {
    if let Some(report) = interpreter.marked_report(paths, marker) {
        return cap_report(strip_trailing_marker(report, marker));
    }
    if let Some(report) =
        since.and_then(|since| interpreter.transcript_report(paths, since, marker))
    {
        return cap_report(strip_trailing_marker(report, marker));
    }
    screen.to_owned()
}

fn cap_report(report: String) -> String {
    if report.len() <= SCREEN_SNAPSHOT_MAX_BYTES {
        return report;
    }
    let head = SCREEN_SNAPSHOT_MAX_BYTES * 3 / 4;
    let mut head_cut = head;
    while !report.is_char_boundary(head_cut) {
        head_cut -= 1;
    }
    let mut tail_cut = report.len() - (SCREEN_SNAPSHOT_MAX_BYTES - head_cut);
    while !report.is_char_boundary(tail_cut) {
        tail_cut += 1;
    }
    format!(
        "{}\n\n[...]\n\n{}",
        &report[..head_cut],
        &report[tail_cut..]
    )
}

fn strip_trailing_marker(mut report: String, marker: &str) -> String {
    let trimmed = report.trim_end();
    let Some(last_line) = trimmed.rsplit('\n').next() else {
        return report;
    };
    if last_line.is_empty() {
        return report;
    }
    let strip = if let Some(index) = last_line.find("QOL_BRIDGE_DONE_") {
        let residue = last_line[..index].trim();
        (residue.is_empty() || residue == "Completion fragments: `")
            && qol_terminal_sessions::marker::marker_close_tolerant(&last_line[index..], marker)
    } else {
        false
    };
    if strip {
        report.truncate(trimmed.len() - last_line.len());
    }
    report
}

#[allow(clippy::too_many_arguments)]
fn poll_round(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &PendingBridgeStore,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    round: &mut WatchedRound,
    out: &mut dyn Write,
    err: &mut dyn Write,
    trace_dir: &std::path::Path,
    config: WatchConfig,
    clock: &dyn Clock,
) -> Result<RoundPoll> {
    round.reads += 1;
    let screen = if round.reads.is_multiple_of(10) {
        terminals.read_screen(&round.binding)
    } else {
        terminals.read_screen_relaxed(&round.binding)
    };
    let screen = match screen {
        Ok(screen) => screen,
        Err(_) => {
            if session_gone(terminals, &round.binding) {
                let fault = round_fault(interpreter, round);
                let rescue: Option<(String, GroupOutcome)> = if round.marker_seen {
                    Some((
                        round.last_screen.clone().unwrap_or_default(),
                        GroupOutcome::Completed,
                    ))
                } else if let Some(report) =
                    interpreter.marked_report(&round.transcript_paths, &round.marker)
                {
                    Some((
                        cap_report(strip_trailing_marker(report, &round.marker)),
                        GroupOutcome::Completed,
                    ))
                } else if let Some(report) = round.started_at.and_then(|since| {
                    interpreter.transcript_report(&round.transcript_paths, since, &round.marker)
                }) {
                    Some((
                        cap_report(strip_trailing_marker(report, &round.marker)),
                        GroupOutcome::Markerless,
                    ))
                } else {
                    None
                };
                if let Some((report, outcome)) = rescue {
                    let report = round.report_or_nudged(report);
                    let markerless = outcome != GroupOutcome::Completed;
                    let tail = screen_tail(&report);
                    let full_screen: &str = &report;
                    if let Some(group) = round.group.as_deref() {
                        pending.observe(&round.binding, &round.marker, true)?;
                        pending.store_screen(&round.binding, &round.marker, tail)?;
                        write_group_fragment(
                            trace_dir,
                            group,
                            &round.session,
                            tail,
                            round.label.as_deref(),
                        )?;
                        settle_group_member(
                            trace_dir,
                            group,
                            &round.session,
                            round.label.as_deref(),
                            outcome,
                        )?;
                        if let Some((combined, delivery)) = maybe_deliver_group_combined(
                            pending,
                            terminals,
                            trace_dir,
                            group,
                            &round.session,
                            &round.driver,
                            round.silent_wake,
                            clock,
                        )? {
                            qol_runtime::probe!(
                                "CLI_SESSION_WATCH",
                                "event=completed_group_after_exit group={} session={} members={} delivered={}",
                                group,
                                round.session,
                                group_roster(pending, &settling_round_dir(trace_dir, group), group)?
                                    .len(),
                                delivery.delivered
                            );
                            emit_completed(
                                out,
                                &round.session,
                                &round.marker,
                                &combined,
                                round.autoclose,
                                &delivery,
                                markerless,
                            )?;
                            return Ok(RoundPoll::of(false, true));
                        }
                        qol_runtime::probe!(
                            "CLI_SESSION_WATCH",
                            "event=completed_group_awaiting_after_exit group={} session={}",
                            group,
                            round.session
                        );
                        return Ok(RoundPoll::of(false, true));
                    }
                    if !pending.claim_wake(&round.binding, "completed")? {
                        qol_runtime::probe!(
                            "CLI_SESSION_WATCH",
                            "event=wake_refused session={} kind=completed",
                            round.session
                        );
                        return Ok(RoundPoll {
                            keep: false,
                            changed: false,
                            released: true,
                        });
                    }
                    let delivery = if round.silent_wake {
                        publish_silent_evidence(
                            trace_dir,
                            locks,
                            &round.session,
                            &round.marker,
                            round.label.as_deref(),
                            markerless,
                            &clean_screen(full_screen),
                            round.agent_assignment.as_ref(),
                            err,
                        );
                        WakeDelivery {
                            delivered: false,
                            error: None,
                        }
                    } else {
                        deliver_wake(
                            terminals,
                            trace_dir,
                            &round.session,
                            &round.driver,
                            "completed",
                            &completion_message(
                                trace_dir,
                                locks,
                                &round.session,
                                full_screen,
                                &round.marker,
                                round.autoclose,
                                round.label.as_deref(),
                                markerless,
                                round.agent_assignment.as_ref(),
                            ),
                            clock,
                        )?
                    };
                    pending.observe(&round.binding, &round.marker, true)?;
                    pending.store_screen(&round.binding, &round.marker, tail)?;
                    qol_runtime::probe!(
                        "CLI_SESSION_WATCH",
                        "event=completed_after_exit session={} reads={} delivered={} autoclose={}",
                        round.session,
                        round.reads,
                        delivery.delivered,
                        round.autoclose
                    );
                    emit_completed(
                        out,
                        &round.session,
                        &round.marker,
                        tail,
                        round.autoclose,
                        &delivery,
                        markerless,
                    )?;
                    return Ok(RoundPoll::of(false, true));
                }
                if let Some(group) = round.group.as_deref() {
                    let last = round.last_screen.clone().unwrap_or_default();
                    write_group_fragment(
                        trace_dir,
                        group,
                        &round.session,
                        &format!(
                            "{}\n\n{}",
                            gone_cause(fault.as_deref()),
                            clean_screen(screen_tail(&last))
                        ),
                        round.label.as_deref(),
                    )?;
                    let outcome = match pending.pending_round(&round.binding)? {
                        Some(pending) if pending.completed => GroupOutcome::Completed,
                        _ => GroupOutcome::Gone,
                    };
                    settle_group_member(
                        trace_dir,
                        group,
                        &round.session,
                        round.label.as_deref(),
                        outcome,
                    )?;
                    let combined = maybe_deliver_group_combined(
                        pending,
                        terminals,
                        trace_dir,
                        group,
                        &round.session,
                        &round.driver,
                        round.silent_wake,
                        clock,
                    )?;
                    pending.discard(&round.binding)?;
                    match combined {
                        Some((combined, delivery)) => {
                            qol_runtime::probe!(
                                "CLI_SESSION_WATCH",
                                "event=gone_group_completed group={} session={} delivered={}",
                                group,
                                round.session,
                                delivery.delivered
                            );
                            emit_completed(
                                out,
                                &round.session,
                                &round.marker,
                                &combined,
                                round.autoclose,
                                &delivery,
                                true,
                            )?;
                        }
                        None => {
                            qol_runtime::probe!(
                                "CLI_SESSION_WATCH",
                                "event=gone_group_awaiting group={} session={} reads={}",
                                group,
                                round.session,
                                round.reads
                            );
                        }
                    }
                    return Ok(RoundPoll::of(false, true));
                }
                if !pending.claim_wake(&round.binding, "gone")? {
                    return Ok(RoundPoll::of(false, false));
                }
                let gone_message = match fault.as_deref() {
                    Some(error) => format!(
                        "qol sessions: lane {} died mid-turn on a provider error ({error}); its round was discarded. Start a fresh lane if the work still matters.",
                        round.session
                    ),
                    None => wake_message(
                        trace_dir,
                        locks,
                        &round.session,
                        "gone",
                        "",
                        "",
                        false,
                        round.label.as_deref(),
                        round.agent_assignment.as_ref(),
                    ),
                };
                let delivery = deliver_wake(
                    terminals,
                    trace_dir,
                    &round.session,
                    &round.driver,
                    "gone",
                    &gone_message,
                    clock,
                )?;
                emit_gone(out, &round.session, &delivery)?;
                pending.discard(&round.binding)?;
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=gone session={} reads={} delivered={}",
                    round.session,
                    round.reads,
                    delivery.delivered
                );
                return Ok(RoundPoll::of(false, true));
            }
            return Ok(RoundPoll::of(true, false));
        }
    };
    if !round.external_id_captured {
        round.capture_external_id_bounded(terminals, interpreter, ledger, locks);
    }
    let facts = terminals.discover().ok().and_then(|sessions| {
        sessions
            .into_iter()
            .find(|facts| facts.id == *round.binding.session_id())
    });
    if !round.transcript_pinned || round.transcript_paths.is_empty() {
        if let Some(fresh) = facts
            .as_ref()
            .map(|facts| interpreter.transcript_paths(facts))
            .filter(|fresh| !fresh.is_empty())
        {
            round.transcript_paths = fresh;
        }
        if let Some(session) = facts.as_ref() {
            if let Some(path) = qol_terminal_sessions::cli::session_file_containing_marker(
                &session.cwd,
                &round.marker,
                round.started_at.unwrap_or(std::time::UNIX_EPOCH),
            ) {
                round.transcript_paths = vec![path.clone()];
                round.transcript_pinned = true;
                pending.record_transcript_paths(&round.binding, &round.transcript_paths)?;
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=transcript_pinned session={} path={}",
                    round.session,
                    path.display()
                );
            }
        }
    }
    if round.transcript_pinned && !round.transcript_paths.is_empty() {
        match interpreter.transcript_runtime(&round.transcript_paths, &round.marker) {
            Some(_) => round.transcript_owned_seen = true,
            None if round.transcript_owned_seen => {
                round.transcript_pinned = false;
                round.transcript_paths = vec![];
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=transcript_unpinned session={} reason=ownership_lost",
                    round.session
                );
            }
            None => {}
        }
    }
    if let Some(report) = interpreter.marked_report(&round.transcript_paths, &round.marker) {
        match pending.pending_round(&round.binding)? {
            None => {
                return Ok(RoundPoll::of(false, false));
            }
            Some(current) if current.completed => {
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=collected session={} source=checkpoint",
                    round.session
                );
                return Ok(RoundPoll::of(false, false));
            }
            Some(_) => {
                let report = round
                    .report_or_nudged(cap_report(strip_trailing_marker(report, &round.marker)));
                let wake_msg = if round.silent_wake || round.group.is_some() {
                    String::new()
                } else {
                    wake_message(
                        trace_dir,
                        locks,
                        &round.session,
                        "completed",
                        &report,
                        &round.marker,
                        round.autoclose,
                        round.label.as_deref(),
                        round.agent_assignment.as_ref(),
                    )
                };
                return complete_seen_round(
                    terminals,
                    interpreter,
                    pending,
                    ledger,
                    locks,
                    round,
                    out,
                    err,
                    trace_dir,
                    clock,
                    &report,
                    &wake_msg,
                    GroupOutcome::Completed,
                );
            }
        }
    }
    let transcript_tool = facts
        .as_ref()
        .is_some_and(|facts| interpreter.transcript_supported(facts));
    let agreement = if round.transcript_pinned && !round.transcript_paths.is_empty() {
        facts.as_ref().and_then(|facts| {
            interpreter.transcript_completion_at(facts, &round.transcript_paths, &round.marker)
        })
    } else {
        facts
            .as_ref()
            .and_then(|facts| interpreter.transcript_completion(facts, &round.marker))
    };
    let marker_visible = if transcript_tool {
        super::marker_present(&screen, &round.marker) && agreement == Some(true)
    } else {
        super::marker_present(&screen, &round.marker) && agreement != Some(false)
    };
    if marker_visible {
        match pending.pending_round(&round.binding)? {
            None => {
                return Ok(RoundPoll::of(false, false));
            }
            Some(current) if current.completed => {
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=collected session={} source=checkpoint",
                    round.session
                );
                return Ok(RoundPoll::of(false, false));
            }
            Some(current) if current.completion_marker != round.marker => {
                round.marker_seen = false;
            }
            Some(_) => {
                if round.marker_seen {
                    let report = round.report_or_nudged(capture_report(
                        &round.transcript_paths,
                        interpreter,
                        round.started_at,
                        &round.marker,
                        &screen,
                    ));
                    let wake_msg = if round.silent_wake || round.group.is_some() {
                        String::new()
                    } else {
                        wake_message(
                            trace_dir,
                            locks,
                            &round.session,
                            "completed",
                            &report,
                            &round.marker,
                            round.autoclose,
                            round.label.as_deref(),
                            round.agent_assignment.as_ref(),
                        )
                    };
                    return complete_seen_round(
                        terminals,
                        interpreter,
                        pending,
                        ledger,
                        locks,
                        round,
                        out,
                        err,
                        trace_dir,
                        clock,
                        &report,
                        &wake_msg,
                        GroupOutcome::Completed,
                    );
                }
                round.marker_seen = true;
                round.observe_screen(&screen, clock.now());
                return Ok(RoundPoll::of(true, true));
            }
        }
    } else {
        round.marker_seen = false;
    }
    let (state, from_transcript) = round_runtime(
        terminals,
        interpreter,
        &round.binding,
        if round.transcript_pinned {
            &round.transcript_paths
        } else {
            &[]
        },
        &round.marker,
    );
    match state {
        CliRuntimeState::Working => {
            round.runtime_working_seen = true;
            round.ready_polls = 0;
        }
        CliRuntimeState::Ready => {
            let transcript_decided = from_transcript || round.transcript_ready_seen;
            if transcript_decided {
                round.transcript_ready_seen = true;
            }
            if transcript_decided || round.runtime_working_seen {
                round.ready_polls += 1;
            }
        }
        _ => {}
    }
    let changed = round.observe_screen(&screen, clock.now());
    let turn_end_seen = round.runtime_working_seen || round.transcript_ready_seen;
    let finished_turn = turn_end_seen && round.ready_polls >= 3;
    let quiet_for = clock.now().saturating_duration_since(round.last_change);
    let screen_quiet = quiet_for >= config.stall_after;
    let fault = round_fault(interpreter, round).or_else(|| {
        (quiet_for >= config.fault_after)
            .then(|| qol_terminal_sessions::cli::provider_error_line(&screen))
            .flatten()
            .map(str::to_owned)
    });
    if finished_turn || screen_quiet || fault.is_some() {
        let report = round.report_or_nudged(capture_report(
            &round.transcript_paths,
            interpreter,
            round.started_at,
            &round.marker,
            &screen,
        ));
        if finished_turn
            && fault.is_none()
            && round.nudged_report.is_none()
            && nudge_missing_marker(terminals, interpreter, round, facts.as_ref())
        {
            round.nudged_report = Some(report);
            round.ready_polls = 0;
            round.last_change = clock.now();
            return Ok(RoundPoll {
                keep: true,
                changed: true,
                released: false,
            });
        }
        let idle_msg = if round.silent_wake || round.group.is_some() {
            String::new()
        } else {
            markerless_wake_message(
                markerless_reason(finished_turn, fault.as_deref()),
                trace_dir,
                locks,
                &round.session,
                &round.marker,
                &clean_screen(screen_tail(&report)),
                round.label.as_deref(),
                round.agent_assignment.as_ref(),
            )
        };
        let outcome = if finished_turn {
            GroupOutcome::Markerless
        } else {
            GroupOutcome::Stalled
        };
        return complete_seen_round(
            terminals,
            interpreter,
            pending,
            ledger,
            locks,
            round,
            out,
            err,
            trace_dir,
            clock,
            &report,
            &idle_msg,
            outcome,
        );
    }
    Ok(RoundPoll {
        keep: true,
        changed,
        released: false,
    })
}

fn nudge_missing_marker(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    round: &WatchedRound,
    facts: Option<&SessionFacts>,
) -> bool {
    if composer_holds_draft_or_unreadable(terminals, &round.binding) {
        return false;
    }
    let Ok(marker) = super::bridge::CompletionMarker::from_token(&round.marker) else {
        return false;
    };
    let joined = facts.is_some_and(|facts| super::bridge::session_is_pi(interpreter, facts));
    let prompt = super::bridge::missing_marker_prompt(&marker, joined);
    let sent = ComposerGuard::default()
        .type_text_within(
            terminals,
            interpreter,
            Typing::submit(&round.binding, &prompt),
            QUIET * 2,
            &mut std::thread::sleep,
        )
        .is_ok_and(Typed::landed);
    qol_runtime::probe!(
        "CLI_SESSION_WATCH",
        "event=marker_nudge session={} sent={}",
        round.session,
        sent
    );
    sent
}

fn reconcile(
    pending: &PendingBridgeStore,
    watched: &mut Vec<WatchedRound>,
    now: Instant,
) -> Result<()> {
    let mut remaining = Vec::with_capacity(watched.len());
    for mut round in std::mem::take(watched) {
        match pending.pending_round(&round.binding)? {
            None => {
                qol_runtime::probe!(
                    "CLI_SESSION_WATCH",
                    "event=dropped session={} reason=no_open_checkpoint",
                    round.session
                );
            }
            Some(current) => {
                if current.completed {
                    qol_runtime::probe!(
                        "CLI_SESSION_WATCH",
                        "event=collected session={} source=checkpoint",
                        round.session
                    );
                } else {
                    if current.completion_marker != round.marker {
                        round.marker = current.completion_marker;
                        round.reads = 0;
                        round.last_screen = None;
                        round.last_change = now;
                        round.marker_seen = false;
                        round.runtime_working_seen = false;
                        round.transcript_ready_seen = false;
                        round.ready_polls = 0;
                        round.started_at = current.started_at;
                        round.transcript_paths = current.transcript_paths;
                        round.transcript_pinned = false;
                    }
                    remaining.push(round);
                }
            }
        }
    }
    *watched = remaining;
    Ok(())
}

fn prune_stale_tokens(
    terminals: &TerminalSessionService,
    pending: &PendingBridgeStore,
    tokens: &[String],
) -> Result<Vec<String>> {
    if tokens.is_empty() {
        return Ok(tokens.to_vec());
    }
    let mut kept = Vec::with_capacity(tokens.len());
    for token in tokens {
        let binding: SessionBinding = token.parse().context("invalid session token")?;
        let round_open = pending
            .pending_round(&binding)?
            .is_some_and(|round| !round.completed);
        if round_open || !session_gone(terminals, &binding) {
            kept.push(token.clone());
        } else {
            qol_runtime::probe!("CLI_SESSION_WATCH", "event=pruned_stale session={}", token);
        }
    }
    Ok(kept)
}

fn readmit(
    pending: &PendingBridgeStore,
    tokens: &[String],
    watched: Vec<WatchedRound>,
    released: &std::collections::HashSet<String>,
    now: Instant,
) -> Result<Vec<WatchedRound>> {
    let mut watched = watched;
    for round in load_rounds(pending, tokens)? {
        if round.completed && round.woken {
            continue;
        }
        if released.contains(&round.session) {
            continue;
        }
        if watched
            .iter()
            .any(|current| current.session == round.session)
        {
            continue;
        }
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=readmitted session={}",
            round.session
        );
        watched.push(WatchedRound::new(round, now)?);
    }
    Ok(watched)
}

fn load_rounds(pending: &PendingBridgeStore, tokens: &[String]) -> Result<Vec<PendingRound>> {
    if tokens.is_empty() {
        return pending.pending_rounds();
    }
    let mut rounds = Vec::new();
    for token in tokens {
        let binding: SessionBinding = token.parse().context("invalid session token")?;
        if let Some(round) = pending.pending_round(&binding)? {
            rounds.push(round);
        }
    }
    rounds.sort_by(|left, right| left.session.cmp(&right.session));
    Ok(rounds)
}

pub(super) fn session_gone(terminals: &TerminalSessionService, binding: &SessionBinding) -> bool {
    terminals
        .discover()
        .map(|facts| {
            !facts
                .iter()
                .any(|session| session.id == *binding.session_id())
        })
        .unwrap_or(false)
}

fn round_runtime(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    binding: &SessionBinding,
    paths: &[std::path::PathBuf],
    marker: &str,
) -> (CliRuntimeState, bool) {
    if let Some(runtime) = interpreter.transcript_runtime(paths, marker) {
        return (runtime, true);
    }
    let runtime = terminals
        .discover()
        .ok()
        .and_then(|sessions| {
            sessions
                .into_iter()
                .find(|session| session.id == *binding.session_id())
        })
        .map(|session| interpreter.describe(&session).evidence.runtime)
        .unwrap_or_default();
    (runtime, false)
}

fn screen_tail(screen: &str) -> &str {
    if screen.len() <= SCREEN_SNAPSHOT_MAX_BYTES {
        return screen;
    }
    let mut start = screen.len() - SCREEN_SNAPSHOT_MAX_BYTES;
    while !screen.is_char_boundary(start) {
        start += 1;
    }
    &screen[start..]
}

pub(super) fn sanitize_token(token: &str) -> String {
    token.replace([':', '.'], "_")
}

fn group_dir(trace_dir: &std::path::Path, group: &str) -> std::path::PathBuf {
    let safe = group
        .chars()
        .map(|character| {
            if matches!(character, '/' | '\\' | ':' | '.') {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();
    trace_dir.join("groups").join(safe)
}

const COMBINED_CLAIM: &str = "combined.claim";

fn rounds_dir(trace_dir: &std::path::Path, group: &str) -> std::path::PathBuf {
    group_dir(trace_dir, group).join("rounds")
}

fn round_dir(trace_dir: &std::path::Path, group: &str, round: u32) -> std::path::PathBuf {
    rounds_dir(trace_dir, group).join(round.to_string())
}

fn latest_round(trace_dir: &std::path::Path, group: &str) -> Option<u32> {
    fs::read_dir(rounds_dir(trace_dir, group))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            name.to_str()?.parse::<u32>().ok()
        })
        .max()
}

fn settling_round_dir(trace_dir: &std::path::Path, group: &str) -> std::path::PathBuf {
    round_dir(
        trace_dir,
        group,
        latest_round(trace_dir, group).unwrap_or(1),
    )
}

fn joining_round_dir(trace_dir: &std::path::Path, group: &str) -> Result<std::path::PathBuf> {
    let round = match latest_round(trace_dir, group) {
        Some(latest)
            if round_dir(trace_dir, group, latest)
                .join(COMBINED_CLAIM)
                .exists() =>
        {
            latest + 1
        }
        Some(latest) => latest,
        None => 1,
    };
    let dir = round_dir(trace_dir, group, round);
    fs::create_dir_all(&dir).context("failed to open the group round directory")?;
    Ok(dir)
}

pub(super) fn label_slug(label: Option<&str>) -> String {
    let Some(label) = label else {
        return String::new();
    };
    let lower = label.to_lowercase();
    let mut slug = String::with_capacity(lower.len());
    let mut separator_pending = false;
    for character in lower.chars() {
        if character.is_ascii_alphanumeric() {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            separator_pending = false;
            slug.push(character);
        } else {
            separator_pending = true;
        }
    }
    let slug = slug.trim_matches('-');
    slug.chars().take(40).collect()
}

fn fragment_path(
    round: &std::path::Path,
    session: &str,
    label: Option<&str>,
) -> std::path::PathBuf {
    let base = format!("{}.txt", sanitize_token(session));
    let slug = label_slug(label);
    let name = if slug.is_empty() {
        base
    } else {
        format!("{slug}_{base}")
    };
    round.join(name)
}

fn write_group_fragment(
    trace_dir: &std::path::Path,
    group: &str,
    session: &str,
    tail: &str,
    label: Option<&str>,
) -> Result<()> {
    let path = fragment_path(&settling_round_dir(trace_dir, group), session, label);
    let dir = path.parent().expect("fragment path always has a parent");
    fs::create_dir_all(dir).context("failed to create group fragment directory")?;
    fs::write(&path, tail).context("failed to write group fragment")
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum GroupOutcome {
    Completed,
    Markerless,
    Stalled,
    Gone,
    Discarded,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct GroupMember {
    session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(default)]
    outcome: Option<GroupOutcome>,
}

fn member_dir(round: &std::path::Path) -> std::path::PathBuf {
    round.join("members")
}

fn member_path(round: &std::path::Path, session: &str) -> std::path::PathBuf {
    member_dir(round).join(format!("{}.json", sanitize_token(session)))
}

fn read_group_member(path: &std::path::Path) -> Option<GroupMember> {
    let encoded = fs::read_to_string(path).ok()?;
    serde_json::from_str::<GroupMember>(&encoded).ok()
}

fn publish_group_member(path: &std::path::Path, member: &GroupMember) -> Result<()> {
    let encoded = serde_json::to_string(member)?;
    qol_fs::atomic_write(path, encoded.as_bytes()).context("failed to publish group member record")
}

fn write_group_member(round: &std::path::Path, group: &str, member: &GroupMember) -> Result<()> {
    let path = member_path(round, &member.session);
    let existing = read_group_member(&path);
    let refused = match existing {
        Some(existing) => {
            existing.outcome == Some(GroupOutcome::Completed)
                && member.outcome != Some(GroupOutcome::Completed)
        }
        None => {
            let missing = matches!(
                fs::metadata(&path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            );
            member.outcome != Some(GroupOutcome::Completed) && !missing
        }
    };
    if refused {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=group_member_downgrade_refused group={} session={}",
            group,
            member.session
        );
        return Ok(());
    }
    publish_group_member(&path, member)
}

pub(super) fn register_group_member(
    trace_dir: &std::path::Path,
    group: &str,
    session: &str,
    label: Option<&str>,
) -> Result<()> {
    let round = joining_round_dir(trace_dir, group)?;
    publish_group_member(
        &member_path(&round, session),
        &GroupMember {
            session: session.to_owned(),
            label: label.map(str::to_owned),
            outcome: None,
        },
    )
}

pub(super) fn settle_group_round(
    trace_dir: &std::path::Path,
    group: &str,
    session: &str,
    label: Option<&str>,
    screen: &str,
) -> Result<()> {
    write_group_fragment(trace_dir, group, session, screen_tail(screen), label)?;
    settle_group_member(trace_dir, group, session, label, GroupOutcome::Completed)
}

fn settle_group_member(
    trace_dir: &std::path::Path,
    group: &str,
    session: &str,
    label: Option<&str>,
    outcome: GroupOutcome,
) -> Result<()> {
    write_group_member(
        &settling_round_dir(trace_dir, group),
        group,
        &GroupMember {
            session: session.to_owned(),
            label: label.map(str::to_owned),
            outcome: Some(outcome),
        },
    )
}

pub(super) fn settle_orphaned_group_round(
    terminals: &TerminalSessionService,
    pending: &PendingBridgeStore,
    trace_dir: &std::path::Path,
    round: &PendingRound,
    reason: &str,
) -> Result<()> {
    let Some(group) = round.group.as_deref() else {
        return Ok(());
    };
    let label = round.label.as_deref();
    if round.completed {
        if let Some(screen) = round.screen.as_deref().filter(|screen| !screen.is_empty()) {
            write_group_fragment(trace_dir, group, &round.session, screen, label)?;
        }
        settle_group_member(
            trace_dir,
            group,
            &round.session,
            label,
            GroupOutcome::Completed,
        )?;
    } else {
        let fragment = match round.screen.as_deref().filter(|screen| !screen.is_empty()) {
            Some(screen) => format!("{reason}\n\n{screen}"),
            None => reason.to_owned(),
        };
        write_group_fragment(trace_dir, group, &round.session, &fragment, label)?;
        settle_group_member(
            trace_dir,
            group,
            &round.session,
            label,
            GroupOutcome::Discarded,
        )?;
    }
    maybe_deliver_group_combined(
        pending,
        terminals,
        trace_dir,
        group,
        &round.session,
        &round.driver,
        round.silent_wake,
        &SystemClock,
    )?;
    Ok(())
}

fn group_roster(
    pending: &PendingBridgeStore,
    round: &std::path::Path,
    group: &str,
) -> Result<Vec<GroupMember>> {
    let mut members = Vec::new();
    if let Ok(entries) = fs::read_dir(member_dir(round)) {
        for entry in entries {
            let path = entry
                .context("failed to read group member directory")?
                .path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let Some(member) = read_group_member(&path) else {
                continue;
            };
            members.push(member);
        }
    }
    for round in pending.group_members(group)? {
        if members.iter().any(|member| member.session == round.session) {
            continue;
        }
        members.push(GroupMember {
            session: round.session,
            label: round.label,
            outcome: round.completed.then_some(GroupOutcome::Completed),
        });
    }
    members.sort_by(|left, right| left.session.cmp(&right.session));
    Ok(members)
}

fn claim_group_delivery(dir: &std::path::Path) -> Result<bool> {
    fs::create_dir_all(dir).context("failed to create group directory")?;
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(COMBINED_CLAIM))
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error).context("failed to claim the group combined delivery"),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn maybe_deliver_group_combined(
    pending: &PendingBridgeStore,
    terminals: &TerminalSessionService,
    trace_dir: &std::path::Path,
    group: &str,
    session: &str,
    driver: &str,
    silent_wake: bool,
    clock: &dyn Clock,
) -> Result<Option<(String, WakeDelivery)>> {
    let dir = settling_round_dir(trace_dir, group);
    let members = group_roster(pending, &dir, group)?;
    if members.is_empty() || !members.iter().all(|member| member.outcome.is_some()) {
        return Ok(None);
    }
    if !claim_group_delivery(&dir)? {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=group_combined_already_claimed group={} session={}",
            group,
            session
        );
        return Ok(None);
    }
    let mut combined = String::new();
    for member in &members {
        combined.push_str(&format!("## {}\n\n", member.session));
        let path = fragment_path(&dir, &member.session, member.label.as_deref());
        match fs::read_to_string(&path) {
            Ok(encoded) => {
                combined.push_str(&encoded);
                combined.push('\n');
            }
            Err(_) => combined.push_str("_(no fragment recorded)_\n"),
        }
    }
    let combined_path = dir.join("combined.md");
    fs::write(&combined_path, &combined).context("failed to write group combined report")?;
    let lane_lines: Vec<(String, GroupOutcome)> = members
        .iter()
        .map(|member| {
            (
                member.session.clone(),
                member.outcome.unwrap_or(GroupOutcome::Gone),
            )
        })
        .collect();
    let message = grouped_message(group, &lane_lines, &combined_path);
    let delivery = if silent_wake {
        WakeDelivery {
            delivered: false,
            error: None,
        }
    } else {
        deliver_wake(
            terminals,
            trace_dir,
            session,
            driver,
            "completed",
            &message,
            clock,
        )?
    };
    Ok(Some((combined, delivery)))
}

pub(super) fn round_receipt_path(
    trace_dir: &std::path::Path,
    session: &str,
    marker: &str,
) -> std::path::PathBuf {
    let path = evidence::receipt_path(trace_dir, session, marker);
    std::path::absolute(&path).unwrap_or(path)
}

#[cfg(test)]
pub(super) fn combined_report_path(trace_dir: &std::path::Path, group: &str) -> std::path::PathBuf {
    settling_round_dir(trace_dir, group).join("combined.md")
}

fn grouped_message(
    group: &str,
    lanes: &[(String, GroupOutcome)],
    combined_path: &std::path::Path,
) -> String {
    let missing = lanes
        .iter()
        .filter(|(_, outcome)| *outcome != GroupOutcome::Completed)
        .count();
    let header = if missing == 0 {
        format!(
            "qol sessions: grouped research `{group}` complete, all {} lanes finished.",
            lanes.len()
        )
    } else {
        format!(
            "qol sessions: grouped research `{group}` settled, {} lanes, {missing} without a completion marker.",
            lanes.len()
        )
    };
    let lane_text: String = lanes
        .iter()
        .map(|(name, outcome)| {
            let status = match outcome {
                GroupOutcome::Completed => "completed",
                GroupOutcome::Markerless => "finished without a completion marker",
                GroupOutcome::Stalled => "stalled without a completion marker",
                GroupOutcome::Gone => "did not complete",
                GroupOutcome::Discarded => "closed with a discarded round",
            };
            format!("- {name} ({status})\n")
        })
        .collect();
    format!(
        "{header}\n\nCombined file: {}\n\nLanes:\n{lane_text}",
        combined_path.display()
    )
}

fn merge_owner_tokens(tokens: &mut Vec<String>, trace_dir: &std::path::Path, owner: &str) {
    for token in super::watch_owner::read_owner_tokens(trace_dir, owner) {
        if !tokens.contains(&token) {
            tokens.push(token);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn watch_loop(
    terminals: &TerminalSessionService,
    interpreter: &CliSessionInterpreter,
    pending: &PendingBridgeStore,
    ledger: &SpawnLedger,
    locks: &SpawnLocks,
    tokens: &[String],
    owner: Option<&str>,
    out: &mut dyn Write,
    err: &mut dyn Write,
    trace_dir: &std::path::Path,
    config: WatchConfig,
    clock: &dyn Clock,
) -> Result<()> {
    let explicit = !tokens.is_empty() || owner.is_some();
    let mut tokens = prune_stale_tokens(terminals, pending, tokens)?;
    if let Some(key) = owner {
        merge_owner_tokens(&mut tokens, trace_dir, key);
    }
    if explicit && tokens.is_empty() {
        return Ok(());
    }
    let mut watched = load_rounds(pending, &tokens)?
        .into_iter()
        .map(|round| WatchedRound::new(round, clock.now()))
        .collect::<Result<Vec<_>>>()?;
    let mut poll_interval = config.poll_base;
    let mut released = std::collections::HashSet::new();
    loop {
        if let Some(key) = owner {
            merge_owner_tokens(&mut tokens, trace_dir, key);
        }
        if !explicit {
            if let Ok(sessions) = terminals.discover() {
                let live_tokens = sessions
                    .into_iter()
                    .filter_map(|session| session.binding().ok())
                    .map(|binding| binding.token())
                    .collect::<std::collections::HashSet<_>>();
                pending.retain_live(&live_tokens)?;
            }
        }
        if watched.is_empty() {
            return Ok(());
        }
        reconcile(pending, &mut watched, clock.now())?;
        if watched.is_empty() {
            return Ok(());
        }
        let mut changed = false;
        let mut remaining = Vec::with_capacity(watched.len());
        for mut round in watched {
            let outcome = poll_round(
                terminals,
                interpreter,
                pending,
                ledger,
                locks,
                &mut round,
                out,
                err,
                trace_dir,
                config,
                clock,
            )?;
            changed |= outcome.changed;
            if outcome.released {
                released.insert(round.session.clone());
            }
            if outcome.keep {
                remaining.push(round);
            }
        }
        watched = readmit(pending, &tokens, remaining, &released, clock.now())?;
        let sleep_for = if changed {
            config.poll_base
        } else {
            poll_interval
        };
        poll_interval = if changed {
            config.poll_base
        } else {
            next_poll_interval(poll_interval, config.poll_cap)
        };
        clock.sleep(sleep_for);
    }
}

fn next_poll_interval(current: Duration, cap: Duration) -> Duration {
    current.saturating_mul(2).min(cap)
}

pub(super) fn close_lane_terminal(terminals: &TerminalSessionService, binding: &SessionBinding) {
    if session_gone(terminals, binding) {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=autoclose_skipped session={} reason=already_gone",
            binding.token()
        );
        return;
    }
    if terminals.is_current(binding).unwrap_or(false) {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=autoclose_skipped session={} reason=calling_terminal",
            binding.token()
        );
        return;
    }
    if composer_holds_draft_or_unreadable(terminals, binding) {
        qol_runtime::probe!(
            "CLI_SESSION_WATCH",
            "event=autoclose_skipped session={} reason=draft_or_unreadable_composer",
            binding.token()
        );
        return;
    }
    match CliSessionInterpreter::system().keep_open_reason_for(terminals, binding) {
        Ok(None) => {}
        Ok(Some(reason)) => {
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event=autoclose_skipped session={} reason=kept_open detail={}",
                binding.token(),
                reason
            );
            return;
        }
        Err(error) => {
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event=autoclose_skipped session={} reason=discovery_failed detail={}",
                binding.token(),
                error
            );
            return;
        }
    }
    match terminals.close(binding) {
        Ok(()) => {
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event=autoclosed session={}",
                binding.token()
            );
        }
        Err(error) => {
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event=autoclose_failed session={} error={}",
                binding.token(),
                error
            );
        }
    }
}

pub(super) struct WakeDelivery {
    delivered: bool,
    error: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn wake_message(
    trace_dir: &std::path::Path,
    locks: &SpawnLocks,
    session: &str,
    event: &str,
    screen: &str,
    marker: &str,
    autoclose: bool,
    label: Option<&str>,
    assignment: Option<&super::agent_policy::AgentAssignment>,
) -> String {
    match event {
        "completed" => {
            completion_message(
                trace_dir,
                locks,
                session,
                screen,
                marker,
                autoclose,
                label,
                false,
                assignment,
            )
        }
        "gone" => format!(
            "qol sessions: lane {session} gone. The lane terminal closed and its round was discarded; start a fresh lane if the work still matters."
        ),
        _ => format!(
            "qol sessions: lane {session} wake {event}."
        ),
    }
}

fn round_fault(interpreter: &CliSessionInterpreter, round: &WatchedRound) -> Option<String> {
    let since = round.started_at?;
    interpreter.transcript_fault(&round.transcript_paths, since, &round.marker)
}

fn gone_cause(fault: Option<&str>) -> String {
    match fault {
        Some(error) => format!(
            "the lane died mid-turn on a provider error ({error}) before it reported a completion marker"
        ),
        None => "the lane terminal exited before it reported a completion marker".to_owned(),
    }
}

fn markerless_reason(finished_turn: bool, fault: Option<&str>) -> MarkerlessReason {
    match (fault, finished_turn) {
        (Some(error), _) => MarkerlessReason::Faulted(error.to_owned()),
        (None, true) => MarkerlessReason::FinishedTurn,
        (None, false) => MarkerlessReason::Idle,
    }
}

enum MarkerlessReason {
    FinishedTurn,
    Idle,
    Faulted(String),
}

#[allow(clippy::too_many_arguments)]
fn markerless_wake_message(
    reason: MarkerlessReason,
    trace_dir: &std::path::Path,
    locks: &SpawnLocks,
    session: &str,
    marker: &str,
    cleaned: &str,
    label: Option<&str>,
    assignment: Option<&super::agent_policy::AgentAssignment>,
) -> String {
    let cause = match &reason {
        MarkerlessReason::FinishedTurn => {
            format!("qol sessions: lane {session} finished its turn without printing its completion marker.")
        }
        MarkerlessReason::Idle => {
            format!("qol sessions: lane {session} went idle for 15 minutes without printing its completion marker.")
        }
        MarkerlessReason::Faulted(error) => format!(
            "qol sessions: lane {session} stopped on a provider error ({error}) and produced no further output."
        ),
    };
    let sentence = format!(
        "{cause}\nThe attached report is the receipt; review it like a normal report and resubmit if the work is incomplete."
    );
    lane_report_wake_message(
        &sentence, cleaned, trace_dir, locks, session, marker, true, label, assignment,
    )
}

#[allow(clippy::too_many_arguments)]
fn lane_report_wake_message(
    sentence: &str,
    cleaned: &str,
    trace_dir: &std::path::Path,
    locks: &SpawnLocks,
    session: &str,
    marker: &str,
    markerless: bool,
    label: Option<&str>,
    assignment: Option<&super::agent_policy::AgentAssignment>,
) -> String {
    match evidence::publish(
        trace_dir,
        locks,
        session,
        marker,
        label,
        markerless,
        cleaned.as_bytes(),
        assignment,
    ) {
        Ok(published) => format!(
            "{sentence}\n\nReport: {}\nReceipt: {}",
            published.report.display(),
            published.receipt.display()
        ),
        Err(failure) => {
            probe_evidence_failure(session, false, &failure);
            match failure.report {
                Some(report) => format!(
                    "{sentence}\n\nReport: {}\n\nWarning: could not write the completion receipt ({}); the report is intact.",
                    report.display(),
                    failure.error
                ),
                None => format!(
                    "{sentence}\n\n{}\n\nWarning: could not write the lane report file ({}); the full screen is not preserved.",
                    inline_report(cleaned),
                    failure.error
                ),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn completion_message(
    trace_dir: &std::path::Path,
    locks: &SpawnLocks,
    session: &str,
    screen: &str,
    marker: &str,
    autoclose: bool,
    label: Option<&str>,
    markerless: bool,
    assignment: Option<&super::agent_policy::AgentAssignment>,
) -> String {
    let sentence = if autoclose {
        format!(
            "qol sessions: lane {session} completed and the lane terminal closed. Report below."
        )
    } else {
        format!("qol sessions: {session} completed. Report below.")
    };
    let cleaned = clean_screen(screen);
    lane_report_wake_message(
        &sentence, &cleaned, trace_dir, locks, session, marker, markerless, label, assignment,
    )
}

#[allow(clippy::too_many_arguments)]
fn publish_silent_evidence(
    trace_dir: &std::path::Path,
    locks: &SpawnLocks,
    session: &str,
    marker: &str,
    label: Option<&str>,
    markerless: bool,
    cleaned: &str,
    assignment: Option<&super::agent_policy::AgentAssignment>,
    err: &mut dyn Write,
) {
    if let Err(failure) = evidence::publish(
        trace_dir,
        locks,
        session,
        marker,
        label,
        markerless,
        cleaned.as_bytes(),
        assignment,
    ) {
        probe_evidence_failure(session, true, &failure);
        let _ = writeln!(
            err,
            "qol sessions: silent completion evidence publication failed (session {}, stage {})",
            session,
            failure.stage.as_str()
        );
    }
}

fn probe_evidence_failure(session: &str, silent: bool, failure: &evidence::Failure) {
    qol_runtime::probe!(
        "CLI_SESSION_WATCH",
        "event=evidence_publication_failed session={} stage={} silent={}",
        session,
        failure.stage.as_str(),
        silent
    );
}

fn clean_screen(text: &str) -> String {
    let mut cleaned = Vec::new();
    let mut blank_run = 0usize;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank_run += 1;
            if blank_run == 1 && !cleaned.is_empty() {
                cleaned.push(String::new());
            }
        } else {
            blank_run = 0;
            cleaned.push(line.to_owned());
        }
    }
    while cleaned.last().is_some_and(|line| line.is_empty()) {
        cleaned.pop();
    }
    cleaned.join("\n")
}

fn report_snippet(screen: &str) -> String {
    let cleaned = clean_screen(screen);
    if cleaned.len() <= WAKE_SNIPPET_MAX_BYTES {
        return cleaned;
    }
    let mut start = cleaned.len() - WAKE_SNIPPET_MAX_BYTES;
    while !cleaned.is_char_boundary(start) {
        start += 1;
    }
    format!(
        "(report tail; full screen via session_bridge)\n{}",
        &cleaned[start..]
    )
}

fn inline_report(cleaned: &str) -> String {
    let mut body = cleaned.to_owned();
    if let Some(path) = discover_deliverable(cleaned) {
        body = format!("Deliverable: {path}\n\n{body}");
    }
    report_snippet(&body)
}

fn discover_deliverable(report: &str) -> Option<String> {
    let mut deliverable = None;
    for token in report.split_whitespace() {
        if !token.starts_with('/') {
            continue;
        }
        let candidate = token.trim_end_matches(|character: char| {
            matches!(character, ',' | ':' | ';' | ')' | ']' | '}' | '.')
        });
        if std::path::Path::new(candidate).is_file() {
            deliverable = Some(candidate.to_owned());
        }
    }
    deliverable
}

fn wake_failure_path(trace_dir: &std::path::Path, session: &str) -> std::path::PathBuf {
    let key = session.replace([':', '.'], "_");
    trace_dir.join(format!("wake-failed-{key}.json"))
}

fn record_wake_failure(
    trace_dir: &std::path::Path,
    session: &str,
    driver: &str,
    event: &str,
    error: &str,
) {
    let path = wake_failure_path(trace_dir, session);
    let record = serde_json::json!({
        "session": session,
        "driver": driver,
        "event": event,
        "error": error,
        "at": chrono::Utc::now().to_rfc3339(),
    });
    let body = serde_json::to_string_pretty(&record).unwrap_or_default();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, body));
    if let Err(write_error) = written {
        log::warn!(
            "failed to record the wake failure in {}: {write_error}",
            path.display()
        );
    }
}

fn composer_holds_draft_or_unreadable(
    terminals: &TerminalSessionService,
    binding: &SessionBinding,
) -> bool {
    match read_composer(terminals, &CliSessionInterpreter::system(), binding) {
        Ok(composer) => composer != CliComposer::Empty,
        Err(TerminalError::Unsupported { .. }) => false,
        Err(_) => true,
    }
}

enum ComposerWait {
    Typed(Typed),
    Failed(TerminalError),
    Gone,
    Unreadable,
}

#[derive(Default)]
struct DraftHold {
    deferrals: usize,
    draft: Option<CliComposer>,
    steady: usize,
    stashed: bool,
    stash_tried: bool,
    notified: bool,
}

impl DraftHold {
    fn observe(&mut self, draft: CliComposer) {
        if self.draft.as_ref() == Some(&draft) {
            self.steady += 1;
        } else {
            self.draft = Some(draft);
            self.steady = 0;
        }
    }
}

fn type_when_empty(
    terminals: &TerminalSessionService,
    binding: &SessionBinding,
    message: &str,
    clock: &dyn Clock,
    hold: &mut DraftHold,
) -> ComposerWait {
    let interpreter = CliSessionInterpreter::system();
    let mut guard = ComposerGuard::default();
    let mut unread = 0usize;
    loop {
        match read_composer(terminals, &interpreter, binding) {
            Ok(CliComposer::Empty) | Err(TerminalError::Unsupported { .. }) => {
                match guard.type_text(terminals, &interpreter, Typing::submit(binding, message)) {
                    Ok(Typed::Held(_)) => {}
                    Ok(typed) => return ComposerWait::Typed(typed),
                    Err(error) => return ComposerWait::Failed(error),
                }
            }
            Ok(composer) => {
                unread = 0;
                let draft = matches!(composer, CliComposer::Draft { .. });
                hold.observe(composer);
                if draft && hold.steady >= WAKE_DRAFT_SETTLE_POLLS && !hold.stash_tried {
                    hold.stash_tried = true;
                    hold.stashed = stash_draft(terminals, binding);
                }
                if hold.deferrals >= WAKE_DRAFT_NOTIFY_POLLS && !hold.notified {
                    hold.notified = true;
                    notify_held_wake();
                }
            }
            Err(_) if session_gone(terminals, binding) => return ComposerWait::Gone,
            Err(_) if unread + 1 >= WAKE_UNREADABLE_POLLS => return ComposerWait::Unreadable,
            Err(_) => unread += 1,
        }
        clock.sleep(WAKE_COMPOSER_POLL_INTERVAL);
        hold.deferrals += 1;
    }
}

/// Sets a settled draft aside with the tool's own stash, which keeps its
/// text, cursor and paste chips, and puts it back after the next submit. A
/// tool without a stash, or one already holding a stash the key would
/// replace, keeps the draft where it is.
fn stash_draft(terminals: &TerminalSessionService, binding: &SessionBinding) -> bool {
    let Ok(Some(stash)) = CliSessionInterpreter::system().draft_stash_for(terminals, binding)
    else {
        return false;
    };
    let Ok(screen) = composer_screen(terminals, binding) else {
        return false;
    };
    if below_composer(&screen).contains(stash.indicator) {
        return false;
    }
    terminals.send_key(binding, stash.key).is_ok()
}

#[cfg(not(test))]
fn notify_held_wake() {
    qol_plugin_daemon::notification::send_notification(
        "Lane report waiting",
        "A lane finished, but its report waits for the draft in your composer. Send or clear the draft to receive it.",
    );
}

#[cfg(test)]
thread_local! {
    static HELD_WAKE_NOTICES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn notify_held_wake() {
    HELD_WAKE_NOTICES.with(|notices| notices.set(notices.get() + 1));
}

fn deliver_wake(
    terminals: &TerminalSessionService,
    trace_dir: &std::path::Path,
    session: &str,
    driver: &str,
    event: &str,
    message: &str,
    clock: &dyn Clock,
) -> Result<WakeDelivery> {
    let outcome = if driver.is_empty() {
        WakeDelivery {
            delivered: false,
            error: Some(
                "the initiator terminal is unknown; the spawn ran outside a terminal".to_owned(),
            ),
        }
    } else {
        match driver.parse::<SessionBinding>() {
            Ok(binding) => {
                if session_gone(terminals, &binding) {
                    mail_closed_initiator(trace_dir, session, message)
                } else {
                    let mut hold = DraftHold::default();
                    let wait = type_when_empty(terminals, &binding, message, clock, &mut hold);
                    let deferrals = hold.deferrals;
                    if deferrals > 0 {
                        qol_runtime::probe!(
                            "CLI_SESSION_WATCH",
                            "event=wake_deferred_composer_busy driver={} waited_s={} draft_stashed={} notified={}",
                            driver,
                            (deferrals as u64) * WAKE_COMPOSER_POLL_INTERVAL.as_secs(),
                            hold.stashed,
                            hold.notified
                        );
                        let sanitized = driver.replace([':', '.'], "_");
                        let _ = std::fs::OpenOptions::new()
                            .append(true)
                            .create(true)
                            .open(trace_dir.join(format!("wake-debug-{sanitized}.log")))
                            .and_then(|mut file| {
                                file.write_all(
                                    format!(
                                        "{} wake deferred driver={} polls={} composer_empty={} draft_stashed={} notified={}\n",
                                        chrono::Utc::now().to_rfc3339(),
                                        driver,
                                        deferrals,
                                        matches!(wait, ComposerWait::Typed(_)),
                                        hold.stashed,
                                        hold.notified
                                    )
                                    .as_bytes(),
                                )
                            });
                    }
                    match wait {
                        ComposerWait::Typed(typed) if typed.landed() => WakeDelivery {
                            delivered: true,
                            error: None,
                        },
                        ComposerWait::Typed(_) => WakeDelivery {
                            delivered: false,
                            error: Some(
                                "the wake was typed but not submitted, because the initiator's input box changed while it was typed"
                                    .to_owned(),
                            ),
                        },
                        ComposerWait::Failed(error) => WakeDelivery {
                            delivered: false,
                            error: Some(error.to_string()),
                        },
                        ComposerWait::Gone => WakeDelivery {
                            delivered: false,
                            error: Some(
                                "the initiator terminal closed while the wake waited for its draft to clear"
                                    .to_owned(),
                            ),
                        },
                        ComposerWait::Unreadable => WakeDelivery {
                            delivered: false,
                            error: Some(
                                "the initiator screen could not be read, so the wake was not typed over a possible draft"
                                    .to_owned(),
                            ),
                        },
                    }
                }
            }
            Err(error) => WakeDelivery {
                delivered: false,
                error: Some(format!("the initiator token is invalid: {error}")),
            },
        }
    };
    if !outcome.delivered {
        record_wake_failure(
            trace_dir,
            session,
            driver,
            event,
            outcome.error.as_deref().unwrap_or("delivery failed"),
        );
    }
    Ok(outcome)
}

fn mail_closed_initiator(
    trace_dir: &std::path::Path,
    session: &str,
    message: &str,
) -> WakeDelivery {
    match mail_lane_parent(trace_dir, session, message) {
        Ok(parent) => {
            qol_runtime::probe!(
                "CLI_SESSION_WATCH",
                "event=wake_mailed session={} parent={}",
                session,
                parent
            );
            WakeDelivery {
                delivered: true,
                error: None,
            }
        }
        Err(error) => WakeDelivery {
            delivered: false,
            error: Some(format!(
                "the initiator terminal is no longer live, and its mailbox could not take the wake: {error:#}"
            )),
        },
    }
}

fn mail_lane_parent(trace_dir: &std::path::Path, session: &str, message: &str) -> Result<String> {
    let lane = SpawnLedger::with_dir(trace_dir.join("spawn-records"))
        .find_by_session(session)?
        .ok_or_else(|| anyhow!("the lane {session} has no spawn record"))?;
    let lineage = super::lineage::LineageStore::with_dir(trace_dir.join("lineage"));
    let parent = lineage
        .parent(&lane.key)?
        .ok_or_else(|| anyhow!("the lane `{}` has no recorded parent", lane.key))?;
    let messaging = super::mailbox::Messaging {
        mail: &super::mailbox::MailboxStore::with_dir(trace_dir.join("mail")),
        lineage: &lineage,
        knocks: &super::knocks::KnockStore::with_dir(trace_dir.join("knocks")),
        board: &super::board::BoardStore::with_dir(trace_dir.join("board")),
    };
    messaging.send(
        std::slice::from_ref(&parent),
        &super::mailbox::SendRequest {
            from: &lane.key,
            to: &parent,
            kind: super::mailbox::MessageKind::Report,
            text: message,
            reply_to: None,
            as_user: false,
        },
    )?;
    Ok(parent)
}

fn emit_completed(
    out: &mut dyn Write,
    session: &str,
    marker: &str,
    screen: &str,
    autoclose: bool,
    delivery: &WakeDelivery,
    markerless: bool,
) -> Result<()> {
    let event_name = if markerless {
        "completed_markerless"
    } else {
        "completed"
    };
    let mut event = serde_json::json!({
        "event": event_name,
        "session": session,
        "marker": marker,
        "screen": screen,
        "autoclose": autoclose,
        "delivered": delivery.delivered,
    });
    if let Some(error) = &delivery.error {
        event["wake_error"] = serde_json::json!(error);
    }
    emit(out, event)
}

fn emit_gone(out: &mut dyn Write, session: &str, delivery: &WakeDelivery) -> Result<()> {
    let mut event = serde_json::json!({
        "event": "gone",
        "session": session,
        "delivered": delivery.delivered,
    });
    if let Some(error) = &delivery.error {
        event["wake_error"] = serde_json::json!(error);
    }
    emit(out, event)
}

fn emit(out: &mut dyn Write, line: serde_json::Value) -> Result<()> {
    match writeln!(out, "{line}") {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
        Err(error) => return Err(error).context("failed to write watch event"),
    }
    match out.flush() {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error).context("failed to flush watch event"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_completed_group_member_is_never_downgraded_to_gone() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        register_group_member(&trace, "stress-group", session, None).unwrap();
        settle_group_member(
            &trace,
            "stress-group",
            session,
            None,
            GroupOutcome::Completed,
        )
        .unwrap();
        settle_group_member(&trace, "stress-group", session, None, GroupOutcome::Gone).unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(
            roster[0].outcome,
            Some(GroupOutcome::Completed),
            "a Gone settle must never overwrite a Completed member"
        );
    }

    #[test]
    fn a_gone_member_is_upgraded_by_a_later_completed_settle() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        register_group_member(&trace, "stress-group", session, None).unwrap();
        settle_group_member(&trace, "stress-group", session, None, GroupOutcome::Gone).unwrap();
        settle_group_member(
            &trace,
            "stress-group",
            session,
            None,
            GroupOutcome::Completed,
        )
        .unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(
            roster[0].outcome,
            Some(GroupOutcome::Completed),
            "a Completed settle must still write over a Gone member"
        );
    }

    #[test]
    fn a_relabel_of_a_completed_member_still_writes_the_new_label() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        register_group_member(&trace, "stress-group", session, Some("first")).unwrap();
        settle_group_member(
            &trace,
            "stress-group",
            session,
            Some("first"),
            GroupOutcome::Completed,
        )
        .unwrap();
        settle_group_member(
            &trace,
            "stress-group",
            session,
            Some("second"),
            GroupOutcome::Completed,
        )
        .unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(
            roster[0].label.as_deref(),
            Some("second"),
            "the Completed guard must not block a relabel"
        );
        assert_eq!(roster[0].outcome, Some(GroupOutcome::Completed));
    }

    #[test]
    fn a_corrupt_member_record_blocks_gone_but_is_healed_by_completed() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        let path = member_path(&settling_round_dir(&trace, "stress-group"), session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        settle_group_member(&trace, "stress-group", session, None, GroupOutcome::Gone).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{not json",
            "a Gone settle must leave an unparseable record untouched"
        );
        settle_group_member(
            &trace,
            "stress-group",
            session,
            None,
            GroupOutcome::Completed,
        )
        .unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(
            roster[0].outcome,
            Some(GroupOutcome::Completed),
            "a Completed settle must heal an unparseable record"
        );
    }

    #[test]
    fn group_roster_skips_unparseable_member_files() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        let path = member_path(&settling_round_dir(&trace, "stress-group"), session);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert!(
            roster.is_empty(),
            "an unparseable member file must be skipped, not error"
        );
    }

    #[test]
    fn registering_again_resets_a_stale_completed_member() {
        let root = tempfile::TempDir::new().unwrap();
        let trace = root.path().join("trace");
        let session = "v1:kitty:k10304_f0001a.77:9999999";
        register_group_member(&trace, "stress-group", session, None).unwrap();
        settle_group_member(
            &trace,
            "stress-group",
            session,
            None,
            GroupOutcome::Completed,
        )
        .unwrap();
        register_group_member(&trace, "stress-group", session, None).unwrap();
        settle_group_member(&trace, "stress-group", session, None, GroupOutcome::Gone).unwrap();
        let roster = group_roster(
            &PendingBridgeStore::with_dir(root.path().join("pending")),
            &settling_round_dir(&trace, "stress-group"),
            "stress-group",
        )
        .unwrap();
        assert_eq!(roster.len(), 1);
        assert_eq!(
            roster[0].outcome,
            Some(GroupOutcome::Gone),
            "a fresh register must reset the stale Completed so the round's own settle applies"
        );
    }

    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use qol_sim::SimClock;
    use qol_terminal_sessions::cli::{CliTool, CliToolId};
    use qol_terminal_sessions::{
        BackendId, DeliveryMode, SessionCapabilities, SessionFacts, SessionFocus, SessionId,
        SpawnIdentity, SpawnKey, SpawnSurface, TerminalBackend, TerminalError, TerminalSnapshot,
        TextInput,
    };
    use sha2::{Digest, Sha256};

    use super::super::bridge::PendingBridgeStore;
    use super::super::spawn::{SpawnLedger, SpawnLocks};
    use super::*;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum CallKind {
        Ls,
        Full,
    }

    const UNREADABLE: &str = "<unreadable>";

    struct FakeBackend {
        id: BackendId,
        facts: SessionFacts,
        driver_facts: Mutex<Option<SessionFacts>>,
        gone: AtomicBool,
        fail_send: AtomicBool,
        die_after: AtomicU64,
        read_count: AtomicU64,
        screens: Mutex<VecDeque<String>>,
        last: Mutex<Option<String>>,
        calls: Mutex<Vec<(CallKind, Instant)>>,
        sent: Mutex<Vec<(SessionBinding, String, DeliveryMode)>>,
        keys: Mutex<Vec<String>>,
        closed: Mutex<Vec<SessionBinding>>,
    }

    impl FakeBackend {
        fn new(facts: SessionFacts, screens: Vec<String>) -> Arc<Self> {
            Arc::new(Self {
                id: BackendId::new("fake").unwrap(),
                facts,
                driver_facts: Mutex::new(None),
                gone: AtomicBool::new(false),
                fail_send: AtomicBool::new(false),
                die_after: AtomicU64::new(u64::MAX),
                read_count: AtomicU64::new(0),
                screens: Mutex::new(screens.into()),
                last: Mutex::new(None),
                calls: Mutex::new(Vec::new()),
                sent: Mutex::new(Vec::new()),
                keys: Mutex::new(Vec::new()),
                closed: Mutex::new(Vec::new()),
            })
        }

        fn mark_gone(&self) {
            self.gone.store(true, Ordering::Relaxed);
        }

        fn fail_sending(&self) {
            self.fail_send.store(true, Ordering::Relaxed);
        }

        fn with_driver(self: Arc<Self>, driver: SessionFacts) -> Arc<Self> {
            *self.driver_facts.lock().unwrap() = Some(driver);
            self
        }

        fn die_after_reads(self: Arc<Self>, reads: u64) -> Arc<Self> {
            self.die_after.store(reads, Ordering::Relaxed);
            self
        }

        fn lane_alive(&self) -> bool {
            self.read_count.load(Ordering::Relaxed) <= self.die_after.load(Ordering::Relaxed)
        }

        fn record(&self, kind: CallKind) {
            self.calls.lock().unwrap().push((kind, Instant::now()));
        }

        fn next_screen(&self) -> String {
            let mut screens = self.screens.lock().unwrap();
            if let Some(screen) = screens.pop_front() {
                *self.last.lock().unwrap() = Some(screen.clone());
                return screen;
            }
            self.last.lock().unwrap().clone().unwrap_or_default()
        }
    }

    impl SessionInventory for FakeBackend {
        fn discover(&self) -> Result<Vec<SessionFacts>, TerminalError> {
            self.record(CallKind::Ls);
            if self.gone.load(Ordering::Relaxed) || !self.lane_alive() {
                return Ok(self
                    .driver_facts
                    .lock()
                    .unwrap()
                    .clone()
                    .into_iter()
                    .collect());
            }
            let mut facts = vec![self.facts.clone()];
            if let Some(driver) = self.driver_facts.lock().unwrap().clone() {
                facts.push(driver);
            }
            Ok(facts)
        }
    }

    impl ScreenReader for FakeBackend {
        fn read_screen(&self, _target: &SessionBinding) -> Result<String, TerminalError> {
            self.record(CallKind::Ls);
            self.record(CallKind::Full);
            self.read_count.fetch_add(1, Ordering::Relaxed);
            if self.gone.load(Ordering::Relaxed) || !self.lane_alive() {
                return Err(TerminalError::TargetMissing(_target.clone()));
            }
            Ok(self.next_screen())
        }

        fn read_screen_relaxed(&self, _target: &SessionBinding) -> Result<String, TerminalError> {
            self.record(CallKind::Full);
            self.read_count.fetch_add(1, Ordering::Relaxed);
            if self.gone.load(Ordering::Relaxed) || !self.lane_alive() {
                let driver = self.driver_facts.lock().unwrap().clone();
                if driver.is_some_and(|driver| driver.id == *_target.session_id()) {
                    return Ok(String::new());
                }
                return Err(TerminalError::TargetMissing(_target.clone()));
            }
            match self.next_screen() {
                screen if screen == UNREADABLE => {
                    Err(TerminalError::TargetMissing(_target.clone()))
                }
                screen => Ok(screen),
            }
        }

        fn read_screen_styled(&self, target: &SessionBinding) -> Result<String, TerminalError> {
            self.read_screen_relaxed(target)
        }
    }

    impl SessionFocus for FakeBackend {
        fn focus(&self, _target: &SessionBinding) -> Result<(), TerminalError> {
            Ok(())
        }
    }

    impl TextInput for FakeBackend {
        fn send_text(
            &self,
            target: &SessionBinding,
            text: &str,
            mode: DeliveryMode,
        ) -> Result<(), TerminalError> {
            self.sent
                .lock()
                .unwrap()
                .push((target.clone(), text.to_owned(), mode));
            if self.fail_send.load(Ordering::Relaxed) {
                return Err(TerminalError::TargetMissing(target.clone()));
            }
            if mode == DeliveryMode::Insert {
                let echo = text.lines().last().unwrap_or_default();
                let mut screens = self.screens.lock().unwrap();
                if screens.is_empty() {
                    if let Some(last) = self.last.lock().unwrap().clone() {
                        screens.push_back(last);
                    }
                }
                screens.push_front(claude_screen(
                    &format!("\u{1b}[m\u{276F}\u{a0}{echo}"),
                    false,
                ));
            }
            Ok(())
        }

        fn send_key(&self, _target: &SessionBinding, key: &str) -> Result<(), TerminalError> {
            self.keys.lock().unwrap().push(key.to_owned());
            Ok(())
        }
    }

    impl TerminalBackend for FakeBackend {
        fn read_screen_from_snapshot(
            &self,
            _snapshot: &TerminalSnapshot,
            _target: &SessionBinding,
        ) -> Result<String, TerminalError> {
            Ok(self.next_screen())
        }

        fn id(&self) -> &BackendId {
            &self.id
        }

        fn closer(&self) -> Option<&dyn qol_terminal_sessions::SessionCloser> {
            Some(self)
        }
    }

    impl qol_terminal_sessions::SessionCloser for FakeBackend {
        fn close(&self, target: &SessionBinding) -> Result<(), TerminalError> {
            self.closed.lock().unwrap().push(target.clone());
            Ok(())
        }
    }

    fn facts(native: &str, root_pid: i32) -> SessionFacts {
        SessionFacts {
            id: SessionId::new(BackendId::new("fake").unwrap(), native).unwrap(),
            root_pid,
            cwd: "/work".to_owned(),
            title: "Terminal".to_owned(),
            at_prompt: true,
            focused: false,
            reported_cmd: None,
            foreground_basenames: Vec::new(),
            foreground_pids: Vec::new(),
            capabilities: SessionCapabilities::ALL,
            spawn_identity: None,
        }
    }

    fn harness(backend: Arc<FakeBackend>) -> (TerminalSessionService, Arc<FakeBackend>) {
        let terminals = TerminalSessionService::from_backends([
            Arc::clone(&backend) as Arc<dyn TerminalBackend>
        ])
        .unwrap();
        (terminals, backend)
    }

    fn store(root: &tempfile::TempDir) -> PendingBridgeStore {
        PendingBridgeStore::with_dir(root.path().to_path_buf())
    }

    fn locks(root: &tempfile::TempDir) -> SpawnLocks {
        SpawnLocks::with_dir(root.path().join("spawn-locks"))
    }

    fn ledger(root: &tempfile::TempDir) -> SpawnLedger {
        SpawnLedger::with_dir(root.path().join("spawn-records"))
    }

    fn fast_config(stall_after: Duration) -> WatchConfig {
        fault_config(stall_after, Duration::from_secs(3600))
    }

    fn fault_config(stall_after: Duration, fault_after: Duration) -> WatchConfig {
        WatchConfig {
            poll_base: Duration::from_millis(1),
            poll_cap: Duration::from_millis(4),
            stall_after,
            fault_after,
        }
    }

    const SIM_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

    fn sim_clock() -> SimClock {
        SimClock::new(SIM_LIMIT)
    }

    struct ActingClock<Act: FnMut(usize)> {
        clock: SimClock,
        act: std::cell::RefCell<Act>,
    }

    impl<Act: FnMut(usize)> ActingClock<Act> {
        fn new(act: Act) -> Self {
            Self {
                clock: sim_clock(),
                act: std::cell::RefCell::new(act),
            }
        }
    }

    impl<Act: FnMut(usize)> Clock for ActingClock<Act> {
        fn now(&self) -> Instant {
            self.clock.now()
        }

        fn sleep(&self, duration: Duration) {
            self.clock.sleep(duration);
            let mut act = self.act.borrow_mut();
            (*act)(self.clock.sleeps().len());
        }
    }

    fn lines(out: &[u8]) -> Vec<serde_json::Value> {
        String::from_utf8_lossy(out)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    static SESSION_DIR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn with_session_dir_override<T>(directory: &std::path::Path, body: impl FnOnce() -> T) -> T {
        let _env_guard = SESSION_DIR_ENV_LOCK.lock().unwrap();
        let previous = std::env::var_os("PI_CODING_AGENT_SESSION_DIR");
        std::env::set_var("PI_CODING_AGENT_SESSION_DIR", directory);
        let result = body();
        match previous {
            Some(value) => std::env::set_var("PI_CODING_AGENT_SESSION_DIR", value),
            None => std::env::remove_var("PI_CODING_AGENT_SESSION_DIR"),
        }
        result
    }

    fn user_message_line(text: &str) -> String {
        r#"{"type":"message","timestamp":"2026-08-29T11:06:48.266Z","message":{"role":"user","content":[{"type":"text","text":"__TEXT__"}]}}"#
            .replace("__TEXT__", text)
    }

    #[test]
    fn completed_event_fires_and_the_checkpoint_completes() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "idle".to_owned(),
                "idle".to_owned(),
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
            ],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["session"], "v1:fake:7:100");
        assert_eq!(events[0]["marker"], "QOL_BRIDGE_DONE_round");
        assert_eq!(events[0]["screen"], "done\nQOL_BRIDGE_DONE_round");
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(round.completed);
    }

    #[test]
    fn grouped_lanes_emit_no_wake_until_all_members_complete_then_one_combined_wake() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let group = "research";
        let lane_a: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let lane_b: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &lane_a,
                "QOL_BRIDGE_DONE_a",
                "v1:fake:7:100",
                false,
                Some(group),
            )
            .unwrap();
        pending
            .start(
                &lane_b,
                "QOL_BRIDGE_DONE_b",
                "v1:fake:8:200",
                false,
                Some(group),
            )
            .unwrap();
        let backend_a = FakeBackend::new(
            facts("7", 100),
            vec![
                "tail a\nQOL_BRIDGE_DONE_a".to_owned(),
                "tail a\nQOL_BRIDGE_DONE_a".to_owned(),
            ],
        );
        let (terminals_a, backend_a) = harness(backend_a);
        let mut round_a = WatchedRound::new(
            pending.pending_round(&lane_a).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out_a = Vec::new();
        drive_to_completion(
            &terminals_a,
            &pending,
            &ledger(&root),
            &locks(&root),
            &mut round_a,
            &mut out_a,
            root.path(),
            &clock,
        );
        assert!(
            backend_a.sent.lock().unwrap().is_empty(),
            "the first grouped member must not wake the initiator on its own"
        );
        assert!(
            out_a.is_empty(),
            "the first grouped member must emit no completed event: {out_a:?}"
        );
        let combined_path = combined_report_path(root.path(), group);
        let combined_dir = settling_round_dir(root.path(), group);
        assert!(
            !combined_path.exists(),
            "the combined file must wait until every member completes"
        );

        let backend_b = FakeBackend::new(
            facts("8", 200),
            vec![
                "tail b\nQOL_BRIDGE_DONE_b".to_owned(),
                "tail b\nQOL_BRIDGE_DONE_b".to_owned(),
            ],
        );
        let (terminals_b, backend_b) = harness(backend_b);
        let mut round_b = WatchedRound::new(
            pending.pending_round(&lane_b).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out_b = Vec::new();
        drive_to_completion(
            &terminals_b,
            &pending,
            &ledger(&root),
            &locks(&root),
            &mut round_b,
            &mut out_b,
            root.path(),
            &clock,
        );
        let events = lines(&out_b);
        assert_eq!(events.len(), 1, "one combined wake expected: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], true);
        assert!(
            combined_path.exists(),
            "the combined file must be written when the group completes"
        );
        let sent = backend_b.sent.lock().unwrap();
        assert_eq!(
            sent.len(),
            1,
            "exactly one grouped wake must reach the initiator after both members finish"
        );
        let (_, text, _) = &sent[0];
        let combined_display = combined_path.display().to_string();
        let combined_pos = text
            .find(&combined_display)
            .expect("grouped wake names the combined file");
        let lanes_pos = text.find("Lanes:").expect("grouped wake lists the lanes");
        assert!(
            combined_pos < lanes_pos,
            "the combined file path must sit near the top, before the per-lane list: {text:?}"
        );
        assert!(
            text.contains(&lane_a.token()) && text.contains(&lane_b.token()),
            "the grouped wake must name every member lane: {text:?}"
        );
        assert!(
            text.contains("(completed)"),
            "the grouped wake must state each lane's completion status: {text:?}"
        );
        assert!(
            !text.contains("tail a") && !text.contains("tail b"),
            "the grouped wake is a pointer, not a transcript, and must not paste lane scrollback: {text:?}"
        );
        assert!(!text.contains("QOL_BRIDGE_DONE"));
        drop(sent);

        let a_fragment =
            combined_dir.join(format!("{}.txt", super::sanitize_token(&lane_a.token())));
        let b_fragment =
            combined_dir.join(format!("{}.txt", super::sanitize_token(&lane_b.token())));
        assert!(
            a_fragment.exists() && b_fragment.exists(),
            "each member lane must leave a fragment file"
        );
        assert_eq!(
            std::fs::read_to_string(&a_fragment).unwrap(),
            "tail a\nQOL_BRIDGE_DONE_a"
        );
        assert_eq!(
            std::fs::read_to_string(&b_fragment).unwrap(),
            "tail b\nQOL_BRIDGE_DONE_b"
        );
        let combined = std::fs::read_to_string(&combined_path).unwrap();
        let a_pos = combined.find(&format!("## {}", lane_a.token())).unwrap();
        let b_pos = combined.find(&format!("## {}", lane_b.token())).unwrap();
        assert!(
            a_pos < b_pos,
            "fragments must concatenate in session-token order"
        );
    }

    #[test]
    fn grouped_message_is_a_pointer_naming_members_without_lane_scrollback() {
        let root = tempfile::TempDir::new().unwrap();
        let combined_path = root.path().join("groups").join("research");
        std::fs::create_dir_all(&combined_path).unwrap();
        let combined_path = combined_path.join("combined.md");
        let lanes = vec![
            ("v1:fake:7:100".to_owned(), GroupOutcome::Completed),
            ("v1:fake:8:200".to_owned(), GroupOutcome::Completed),
            ("v1:fake:9:300".to_owned(), GroupOutcome::Completed),
        ];
        let message = grouped_message("research", &lanes, &combined_path);
        let expected_display = combined_path.display().to_string();
        let combined_pos = message.find(&expected_display).unwrap();
        let lanes_pos = message.find("Lanes:").unwrap();
        assert_eq!(
            message.lines().count(),
            8,
            "header, blank, Combined file, blank, Lanes, then three lanes: {message:?}"
        );
        assert!(
            message.starts_with(
                "qol sessions: grouped research `research` complete, all 3 lanes finished."
            ),
            "the header must name the group and count lanes: {message:?}"
        );
        assert!(
            combined_pos < lanes_pos,
            "the combined path must sit near the top before the lane list: {message:?}"
        );
        for name in ["v1:fake:7:100", "v1:fake:8:200", "v1:fake:9:300"] {
            assert!(
                message.contains(&format!("- {name} (completed)")),
                "every member lane must be named with its status: {message:?}"
            );
        }
        assert_eq!(message.matches("(completed)").count(), 3);
        assert!(
            !message.contains("tail") && !message.contains("QOL_BRIDGE_DONE"),
            "the grouped wake must never paste lane scrollback: {message:?}"
        );
    }

    #[test]
    fn grouped_message_marks_an_unfinished_lane_as_not_completed() {
        let root = tempfile::TempDir::new().unwrap();
        let combined_path = root.path().join("combined.md");
        let lanes = vec![
            ("v1:fake:7:100".to_owned(), GroupOutcome::Completed),
            ("v1:fake:8:200".to_owned(), GroupOutcome::Gone),
        ];
        let message = grouped_message("research", &lanes, &combined_path);
        assert!(message.contains("- v1:fake:7:100 (completed)"));
        assert!(message.contains("- v1:fake:8:200 (did not complete)"));
    }

    #[test]
    fn groupless_lane_still_wakes_individually() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let lone: SessionBinding = "v1:fake:9:300".parse().unwrap();
        pending
            .start(&lone, "QOL_BRIDGE_DONE_lone", "v1:fake:9:300", false, None)
            .unwrap();
        let backend_lone = FakeBackend::new(
            facts("9", 300),
            vec![
                "tail lone\nQOL_BRIDGE_DONE_lone".to_owned(),
                "tail lone\nQOL_BRIDGE_DONE_lone".to_owned(),
            ],
        );
        let (terminals, backend_lone) = harness(backend_lone);
        let mut round =
            WatchedRound::new(pending.pending_round(&lone).unwrap().unwrap(), clock.now()).unwrap();
        let mut out = Vec::new();
        drive_to_completion(
            &terminals,
            &pending,
            &ledger(&root),
            &locks(&root),
            &mut round,
            &mut out,
            root.path(),
            &clock,
        );

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], true);
        let sent = backend_lone.sent.lock().unwrap();
        assert_eq!(
            sent.len(),
            1,
            "a groupless lane must still deliver an individual wake"
        );
        let (_, text, _) = &sent[0];
        assert!(text.contains("qol sessions: v1:fake:9:300 completed"));
        drop(sent);
        assert!(
            !root.path().join("groups").exists(),
            "groupless lanes must not write group fragments or combined files"
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn drive_to_completion(
        terminals: &TerminalSessionService,
        pending: &PendingBridgeStore,
        ledger: &SpawnLedger,
        locks: &SpawnLocks,
        round: &mut WatchedRound,
        out: &mut Vec<u8>,
        trace_dir: &std::path::Path,
        clock: &SimClock,
    ) {
        let interpreter = CliSessionInterpreter::system();
        let mut attempts = 0;
        loop {
            let result = poll_round(
                terminals,
                &interpreter,
                pending,
                ledger,
                locks,
                round,
                out,
                &mut std::io::sink(),
                trace_dir,
                fast_config(Duration::from_secs(3600)),
                clock,
            )
            .unwrap();
            attempts += 1;
            if !result.keep {
                return;
            }
            assert!(
                attempts < 10,
                "round did not complete within the poll budget"
            );
        }
    }

    #[test]
    fn completed_without_a_spawn_identity_leaves_no_ledger_record() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let ledger = ledger(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "idle".to_owned(),
                "idle".to_owned(),
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
            ],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger,
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
        let ledger_dir = root.path().join("spawn-records");
        assert!(
            !ledger_dir.exists() || std::fs::read_dir(&ledger_dir).unwrap().next().is_none(),
            "a completed lane without a spawn identity must not write a spawn record"
        );
    }

    #[test]
    fn lane_gone_before_completion_still_records_the_external_id() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let ledger = ledger(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let mut facts = facts("7", 100);
        facts.spawn_identity = Some(SpawnIdentity {
            key: SpawnKey::new("lane-gone-early").unwrap(),
            tool: CliToolId::new("pi").unwrap(),
            surface: SpawnSurface::Tab,
        });
        ledger
            .record(
                &SpawnKey::new("lane-gone-early").unwrap(),
                &CliToolId::new("pi").unwrap(),
                SpawnSurface::Tab,
                "/work",
                None,
                Some("id-recorded-at-spawn"),
            )
            .unwrap();
        facts.foreground_basenames = vec!["pi".to_owned()];
        facts.foreground_pids = vec![424242];
        let backend =
            FakeBackend::new(facts, vec!["idle".to_owned(), "idle".to_owned()]).die_after_reads(2);
        let (terminals, _) = harness(backend);
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        std::fs::write(
            encoded_dir.join("2026-08-16T10-00-00-000Z_0000cafe-cafe-cafe-cafe-cafecafecafe.jsonl"),
            "",
        )
        .unwrap();
        let _env_guard = SESSION_DIR_ENV_LOCK.lock().unwrap();
        let previous = std::env::var_os("PI_CODING_AGENT_SESSION_DIR");
        std::env::set_var("PI_CODING_AGENT_SESSION_DIR", session_dir.path());
        let mut out = Vec::new();
        let result = watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger,
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        );
        match previous {
            Some(value) => std::env::set_var("PI_CODING_AGENT_SESSION_DIR", value),
            None => std::env::remove_var("PI_CODING_AGENT_SESSION_DIR"),
        }
        if let Err(error) = &result {
            panic!("watch error: {error:?}");
        }

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "gone");
        assert_eq!(
            ledger
                .load(&SpawnKey::new("lane-gone-early").unwrap(), "/work")
                .unwrap()
                .and_then(|record| record.external_id)
                .as_deref(),
            Some("id-recorded-at-spawn"),
            "a heuristic capture must never overwrite the spawn-time record"
        );
    }

    #[test]
    fn lane_gone_on_the_first_poll_completes_from_the_checkpointed_transcript_path() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let ledger = ledger(&root);
        let locks = locks(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        pending
            .record_transcript_paths(
                &binding,
                &[std::path::PathBuf::from("fake-transcript.jsonl")],
            )
            .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["idle".to_owned()]).die_after_reads(0);
        let (terminals, _) = harness(backend);
        let tool = FakeTool::new(Transcript::Finished);
        tool.set_report(
            Some("the full lane report\nQOL_BRIDGE_DONE_round".to_owned()),
            true,
        );
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let mut attempts = 0;
        loop {
            let result = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            attempts += 1;
            if !result.keep {
                break;
            }
            assert!(
                attempts < 10,
                "round did not complete within the poll budget"
            );
        }

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert!(events[0]["screen"]
            .as_str()
            .unwrap()
            .contains("the full lane report"));
        assert!(pending.pending_round(&binding).unwrap().unwrap().completed);
    }

    #[test]
    fn completed_wake_text_never_instructs_the_driver() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:kitty:5:100";
        let marker = "QOL_BRIDGE_DONE_none";
        let locks = locks(&dir);
        let closable = wake_message(
            dir.path(),
            &locks,
            session,
            "completed",
            "done",
            marker,
            true,
            None,
            None,
        );
        assert!(
            !closable.contains("session_loop_close") && !closable.contains("Review it"),
            "the closable wake must not instruct the driver: {closable:?}"
        );
        assert!(closable.starts_with(
            "qol sessions: lane v1:kitty:5:100 completed and the lane terminal closed. Report below."
        ));

        let plain = wake_message(
            dir.path(),
            &locks,
            session,
            "completed",
            "done",
            marker,
            false,
            None,
            None,
        );
        assert!(
            !plain.contains("session_loop_close") && !plain.contains("Review it"),
            "the plain wake must not instruct the driver: {plain:?}"
        );
        assert!(plain.starts_with("qol sessions: v1:kitty:5:100 completed. Report below."));
        assert_eq!(
            wake_pointer(&plain, "Report"),
            super::evidence::report_path(dir.path(), session, marker)
        );
        assert_eq!(
            wake_pointer(&plain, "Receipt"),
            super::evidence::receipt_path(dir.path(), session, marker)
        );
    }

    #[test]
    fn pi_style_screen_without_prompt_glyphs_wake_is_a_file_pointer_and_not_the_body() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let screen = [
            "pi home \u{1f5a5}\u{fe0f}",
            "thinking about the request",
            "a bit more scrollback before the middle",
            "ACTION_MIDDLE to be asserted later",
            "more scrollback after the middle",
            "and even more scrollback",
            "the final answer is here and it matters",
            "QOL_BRIDGE_DONE_round",
        ]
        .join("\n");
        let wake = wake_message(
            dir.path(),
            &locks(&dir),
            session,
            "completed",
            &screen,
            marker,
            false,
            None,
            None,
        );
        assert_eq!(
            wake_pointer(&wake, "Report"),
            super::evidence::report_path(dir.path(), session, marker),
            "the wake must carry a pointer to the round report: {wake:?}"
        );
        assert_eq!(
            wake_pointer(&wake, "Receipt"),
            super::evidence::receipt_path(dir.path(), session, marker),
            "the wake must carry a pointer to the round receipt: {wake:?}"
        );
        assert!(
            !wake.contains("ACTION_MIDDLE"),
            "the wake must not paste the body of the pi screen: {wake:?}"
        );
        assert!(
            !wake.contains("thinking about the request") && !wake.contains(marker),
            "the wake must not carry scrollback or the marker: {wake:?}"
        );
        let written = std::fs::read_to_string(wake_pointer(&wake, "Report")).unwrap();
        assert!(
            written.contains("ACTION_MIDDLE") && written.contains("the final answer is here and it matters"),
            "the written report must contain the full cleaned screen including the middle: {written:?}"
        );
    }

    #[test]
    fn written_lane_report_keeps_content_beyond_the_old_two_kib_truncation() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let filler = "Z".repeat(100);
        let head = format!("{filler}\nearly-prefix-keep-me");
        let tail_line = "the report tail stays too";
        let screen = format!(
            "{head}\n{}\n{tail_line}\n{marker}",
            (0..60)
                .map(|_| filler.clone())
                .collect::<Vec<_>>()
                .join("\n")
        );
        let wake = wake_message(
            dir.path(),
            &locks(&dir),
            session,
            "completed",
            &screen,
            marker,
            false,
            None,
            None,
        );
        assert!(wake.contains("Report:"), "the wake is a pointer: {wake:?}");
        assert!(
            wake.len() < 2048,
            "the wake must stay short even for a huge report: {} bytes",
            wake.len()
        );
        let written = std::fs::read_to_string(wake_pointer(&wake, "Report")).unwrap();
        assert!(
            written.contains("early-prefix-keep-me") && written.contains(tail_line),
            "the file must keep the full cleaned screen far beyond 2 KiB: {}",
            written.len()
        );
        assert!(
            written.len() > 2 * 1024,
            "the written report should comfortably exceed the old cap: {} bytes",
            written.len()
        );
    }

    #[test]
    fn huge_screen_still_produces_a_short_wake() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let filler = "X".repeat(80);
        let mut lines = Vec::new();
        for _ in 0..2000 {
            lines.push(filler.clone());
        }
        lines.push("the very last line before the marker".to_owned());
        lines.push(marker.to_owned());
        let screen = lines.join("\n");
        assert!(screen.len() > WAKE_SNIPPET_MAX_BYTES * 4);
        let wake = wake_message(
            dir.path(),
            &locks(&dir),
            session,
            "completed",
            &screen,
            marker,
            false,
            None,
            None,
        );
        assert!(
            wake.len() < 2048,
            "a huge screen must not bloat the wake pointer: {} bytes",
            wake.len()
        );
        assert!(
            wake.contains("Report:"),
            "the wake stays a pointer: {wake:?}"
        );
    }

    #[test]
    fn unwritable_report_dir_makes_the_wake_name_the_failure_and_keeps_inline_report() {
        let root = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let blocker = root.path().join("some-file");
        std::fs::write(&blocker, b"").unwrap();
        let trace_dir = blocker.as_path();
        let screen = "line one\nline two\nWrote line three.\nQOL_BRIDGE_DONE_round";
        let wake = wake_message(
            trace_dir,
            &locks(&root),
            session,
            "completed",
            screen,
            "QOL_BRIDGE_DONE_round",
            false,
            None,
            None,
        );
        assert!(
            wake.contains("could not write the lane report"),
            "the wake must explicitly say the report file could not be written: {wake:?}"
        );
        assert!(
            wake.contains("line two"),
            "the wake must fall back to inline content: {wake:?}"
        );
        assert!(
            !wake.contains("Receipt:"),
            "a failed report must not advertise a receipt: {wake:?}"
        );
        assert!(
            !super::evidence::receipt_path(root.path(), session, "QOL_BRIDGE_DONE_round").exists(),
            "a failed report must publish no receipt"
        );
    }

    fn wake_pointer(wake: &str, label: &str) -> std::path::PathBuf {
        let prefix = format!("{label}: ");
        let line = wake
            .lines()
            .find_map(|line| line.strip_prefix(&prefix))
            .unwrap_or_else(|| panic!("the wake must name a {label} file: {wake:?}"));
        std::path::PathBuf::from(line.trim())
    }

    fn wake_receipt(wake: &str) -> serde_json::Value {
        let path = wake_pointer(wake, "Receipt");
        let encoded = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("receipt {} unreadable: {error}", path.display()));
        serde_json::from_str(&encoded).unwrap()
    }

    fn wake_report_body(wake: &str) -> String {
        let path = wake_pointer(wake, "Report");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("report {} unreadable: {error}", path.display()))
    }

    #[test]
    fn labeled_rounds_store_the_label_in_the_receipt_and_slug_group_fragments() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let label = Some("csharp-settings-panel");
        assert_eq!(label_slug(label), "csharp-settings-panel");
        assert_eq!(label_slug(None), "");
        assert_eq!(
            label_slug(Some("  C# Settings //Panel!! ")),
            "c-settings-panel"
        );

        let wake = wake_message(
            dir.path(),
            &locks(&dir),
            session,
            "completed",
            "body",
            marker,
            false,
            label,
            None,
        );
        let report_path = wake_pointer(&wake, "Report");
        assert_eq!(
            report_path,
            super::evidence::report_path(dir.path(), session, marker),
            "the report filename must come from the round identity, not the label"
        );
        assert_eq!(std::fs::read_to_string(&report_path).unwrap(), "body");
        let receipt = wake_receipt(&wake);
        assert_eq!(receipt["label"], "csharp-settings-panel");
        assert_eq!(receipt["schema_version"], 1);

        write_group_fragment(dir.path(), "research", session, "tail", label).unwrap();
        assert!(settling_round_dir(dir.path(), "research")
            .join("csharp-settings-panel_v1_pi_7_100.txt")
            .is_file());

        write_group_fragment(dir.path(), "research", session, "tail", None).unwrap();
        assert!(settling_round_dir(dir.path(), "research")
            .join("v1_pi_7_100.txt")
            .is_file());
    }

    #[test]
    fn finished_turn_wake_writes_a_lane_report_and_does_not_paste_the_body() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let body = "line one\nline two\nline three";
        let wake = markerless_wake_message(
            MarkerlessReason::FinishedTurn,
            dir.path(),
            &locks(&dir),
            session,
            marker,
            body,
            None,
            None,
        );
        let report_path = wake_pointer(&wake, "Report");
        let receipt_path = wake_pointer(&wake, "Receipt");
        assert_eq!(
            wake,
            format!(
                "qol sessions: lane {session} finished its turn without printing its completion marker.\nThe attached report is the receipt; review it like a normal report and resubmit if the work is incomplete.\n\nReport: {}\nReceipt: {}",
                report_path.display(),
                receipt_path.display()
            )
        );
        assert_eq!(std::fs::read_to_string(&report_path).unwrap(), body);
        assert_eq!(
            report_path,
            super::evidence::report_path(dir.path(), session, marker)
        );
        assert_eq!(
            receipt_path,
            super::evidence::receipt_path(dir.path(), session, marker)
        );
        let receipt = wake_receipt(&wake);
        assert_eq!(receipt["session"], session);
        assert_eq!(receipt["completion_marker"], marker);
        assert_eq!(receipt["markerless"], true);
        assert!(
            !wake.contains("line two"),
            "the wake must stay a pointer to the report file: {wake:?}"
        );
    }

    #[test]
    fn idle_wake_writes_a_lane_report_and_does_not_paste_the_body() {
        let dir = tempfile::TempDir::new().unwrap();
        let session = "v1:pi:7:100";
        let marker = "QOL_BRIDGE_DONE_round";
        let body = "line one\nline two\nline three";
        let wake = markerless_wake_message(
            MarkerlessReason::Idle,
            dir.path(),
            &locks(&dir),
            session,
            marker,
            body,
            None,
            None,
        );
        let report_path = wake_pointer(&wake, "Report");
        let receipt_path = wake_pointer(&wake, "Receipt");
        assert_eq!(
            wake,
            format!(
                "qol sessions: lane {session} went idle for 15 minutes without printing its completion marker.\nThe attached report is the receipt; review it like a normal report and resubmit if the work is incomplete.\n\nReport: {}\nReceipt: {}",
                report_path.display(),
                receipt_path.display()
            )
        );
        assert_eq!(std::fs::read_to_string(&report_path).unwrap(), body);
        let receipt = wake_receipt(&wake);
        assert_eq!(receipt["completion_marker"], marker);
        assert_eq!(receipt["markerless"], true);
        assert!(
            !wake.contains("line two"),
            "the wake must stay a pointer to the report file: {wake:?}"
        );
    }

    #[test]
    fn autoclose_round_closes_the_lane_terminal_after_completed_and_plain_rounds_stay_open() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);

        let auto_binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &auto_binding,
                "QOL_BRIDGE_DONE_auto",
                "v1:fake:7:100",
                true,
                None,
            )
            .unwrap();
        let auto_backend = FakeBackend::new(
            facts("7", 100),
            vec!["done   \n\n\nQOL_BRIDGE_DONE_auto  ".to_owned(); 2],
        );
        let (terminals, auto_backend) = harness(auto_backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["autoclose"], true);
        assert_eq!(events[0]["delivered"], true);
        assert_eq!(
            events[0]["screen"], "done   \n\n\nQOL_BRIDGE_DONE_auto  ",
            "the event screen must stay raw"
        );
        let sent = auto_backend.sent.lock().unwrap();
        assert_eq!(
            sent.len(),
            1,
            "the wake must be typed into the initiator terminal"
        );
        let (driver, text, mode) = &sent[0];
        assert_eq!(driver.token(), auto_binding.token());
        assert_eq!(*mode, DeliveryMode::Submit);
        assert!(text.contains("qol sessions: lane v1:fake:7:100 completed and the lane terminal closed. Report below."));
        assert!(
            text.contains("Report: "),
            "the completed wake must point at the report file: {text:?}"
        );
        assert!(
            !text.contains("QOL_BRIDGE_DONE_auto"),
            "the completed wake must not carry scrollback or the marker: {text:?}"
        );
        assert!(
            !text.contains("session_loop_close") && !text.contains("Review it"),
            "the completed wake must not instruct the driver: {text:?}"
        );
        assert!(
            text.lines().all(|line| line == line.trim_end()),
            "the wake text must not carry trailing padding: {text:?}"
        );
        let text_lines = text.lines().collect::<Vec<_>>();
        assert!(
            !text_lines
                .windows(2)
                .any(|pair| pair[0].trim().is_empty() && pair[1].trim().is_empty()),
            "the wake text must not contain consecutive blank lines: {text:?}"
        );
        drop(sent);
        let closed = auto_backend.closed.lock().unwrap();
        assert_eq!(
            closed.as_slice(),
            std::slice::from_ref(&auto_binding),
            "an autoclose round must close the lane terminal after delivery"
        );
        drop(closed);
        assert!(
            pending.pending_round(&auto_binding).unwrap().is_none(),
            "an autoclose round must also close its pending-bridge checkpoint"
        );

        let plain_binding: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &plain_binding,
                "QOL_BRIDGE_DONE_plain",
                "v1:fake:8:200",
                false,
                None,
            )
            .unwrap();
        let plain_backend = FakeBackend::new(
            facts("8", 200),
            vec!["done\nQOL_BRIDGE_DONE_plain".to_owned(); 2],
        );
        let (terminals, plain_backend) = harness(plain_backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:8:200".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["autoclose"], false);
        assert_eq!(events[0]["delivered"], true);
        assert!(
            plain_backend.closed.lock().unwrap().is_empty(),
            "a plain round must never close its terminal"
        );
    }

    #[test]
    fn autoclose_defers_the_lane_close_when_the_wake_cannot_be_delivered_and_a_trace_is_left() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:7:100",
                true,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_round".to_owned(); 2],
        );
        backend.fail_sending();
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], false);
        assert!(
            events[0]["wake_error"].as_str().is_some(),
            "an undeliverable wake must name its error in the event"
        );
        assert_eq!(
            backend.closed.lock().unwrap().len(),
            0,
            "an undelivered wake must not close the lane terminal"
        );
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(
            round.completed,
            "the checkpoint stays open and collectable when the wake could not be delivered"
        );
        let trace = root.path().join("wake-failed-v1_fake_7_100.json");
        assert!(trace.exists(), "a failed wake must leave a durable trace");
        let record: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(trace).unwrap()).unwrap();
        assert_eq!(record["event"], "completed");
        assert_eq!(record["session"], "v1:fake:7:100");
    }

    fn start_lane_of_a_closed_initiator(root: &tempfile::TempDir, parent: Option<&str>) {
        let key = SpawnKey::new("lane-a").unwrap();
        let ledger = ledger(root);
        ledger
            .record(
                &key,
                &CliToolId::new("pi").unwrap(),
                SpawnSurface::Tab,
                "/work",
                None,
                None,
            )
            .unwrap();
        ledger
            .bind_session(&key, "/work", "v1:fake:7:100", None)
            .unwrap();
        if let Some(parent) = parent {
            super::super::lineage::LineageStore::with_dir(root.path().join("lineage"))
                .record("lane-a", Some(parent))
                .unwrap();
        }
        store(root)
            .start(
                &"v1:fake:7:100".parse().unwrap(),
                "QOL_BRIDGE_DONE_round",
                "v1:fake:9:900",
                true,
                None,
            )
            .unwrap();
    }

    fn watch_lane_of_a_closed_initiator(
        root: &tempfile::TempDir,
    ) -> (Vec<serde_json::Value>, Arc<FakeBackend>) {
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_round".to_owned(); 2],
        );
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &store(root),
            &ledger(root),
            &locks(root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();
        (lines(&out), backend)
    }

    #[test]
    fn a_wake_for_a_closed_initiator_lands_in_the_lane_parents_mailbox_with_a_knock() {
        let root = tempfile::TempDir::new().unwrap();
        start_lane_of_a_closed_initiator(&root, Some("architect"));

        let (events, backend) = watch_lane_of_a_closed_initiator(&root);

        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert!(
            backend.sent.lock().unwrap().is_empty(),
            "nothing may be typed when the initiator terminal is gone"
        );
        let mail = super::super::mailbox::MailboxStore::with_dir(root.path().join("mail"));
        let messages = mail.messages("architect").unwrap();
        assert_eq!(messages.len(), 1, "messages: {messages:?}");
        assert_eq!(messages[0].from, "lane-a");
        assert_eq!(messages[0].kind, super::super::mailbox::MessageKind::Report);
        assert!(
            messages[0].text.contains("v1:fake:7:100 completed"),
            "the mailed wake must carry the completion: {}",
            messages[0].text
        );
        let knocks =
            super::super::knocks::KnockStore::with_dir(root.path().join("knocks")).pending_knocks();
        assert!(
            knocks
                .iter()
                .any(|knock| knock.recipient_key == "architect"),
            "the mailed wake must queue a knock so CLI Sessions reopens the parent"
        );
        assert!(!root.path().join("wake-failed-v1_fake_7_100.json").exists());
    }

    #[test]
    fn a_wake_for_a_closed_initiator_without_a_recorded_parent_stays_undelivered() {
        let root = tempfile::TempDir::new().unwrap();
        start_lane_of_a_closed_initiator(&root, None);

        let (events, backend) = watch_lane_of_a_closed_initiator(&root);

        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["delivered"], false);
        let error = events[0]["wake_error"].as_str().unwrap();
        assert!(
            error.contains("no longer live") && error.contains("no recorded parent"),
            "{error}"
        );
        assert!(backend.closed.lock().unwrap().is_empty());
        assert!(root.path().join("wake-failed-v1_fake_7_100.json").exists());
    }

    #[test]
    fn a_claimed_wake_keeps_a_second_watcher_silent() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:7:100",
                false,
                None,
            )
            .unwrap();
        assert!(pending.claim_wake(&binding, "completed").unwrap());
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_round".to_owned(); 2],
        );
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(
            out.is_empty(),
            "a watcher whose wake was already claimed must stay silent: {out:?}"
        );
        assert!(
            backend.sent.lock().unwrap().is_empty(),
            "no second delivery may happen"
        );
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(
            !round.completed,
            "the claiming watcher owns the observation"
        );
    }

    #[test]
    fn lane_exiting_after_the_marker_completes_with_the_last_screen_instead_of_going_gone() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:200",
                true,
                None,
            )
            .unwrap();
        let final_screen = "done\nQOL_BRIDGE_DONE_round".to_owned();
        let backend = FakeBackend::new(facts("7", 100), vec![final_screen.clone()])
            .with_driver(facts("8", 200))
            .die_after_reads(1);
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(
            events[0]["event"], "completed",
            "a marker seen before the lane window closed must not be reported as gone"
        );
        assert_eq!(events[0]["screen"], final_screen);
        assert_eq!(events[0]["delivered"], true);
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(round.completed, "the checkpoint must stay collectable");
        assert!(
            backend.closed.lock().unwrap().is_empty(),
            "an already-closed lane needs no autoclose"
        );
    }

    #[test]
    fn completion_stores_the_screen_tail_and_keeps_the_checkpoint() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let final_screen = format!("{}\ndone\nQOL_BRIDGE_DONE_round", "x".repeat(70 * 1024));
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["idle".to_owned(), final_screen.clone()],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["screen"], screen_tail(&final_screen));
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(
            round.completed,
            "the completed checkpoint must stay collectable"
        );
        let stored = round.screen.unwrap();
        assert_eq!(stored, screen_tail(&final_screen));
        assert_eq!(stored.len(), 64 * 1024);
        assert!(stored.ends_with("QOL_BRIDGE_DONE_round"));
    }

    #[test]
    fn clean_screen_strips_padding_and_collapses_blank_runs() {
        assert_eq!(
            clean_screen("\n\n   line one   \n\n\n\n   line two  \n\n   \n\n"),
            "   line one\n\n   line two"
        );
        assert_eq!(clean_screen("no padding"), "no padding");
        assert_eq!(clean_screen("a\n\n\n\nb"), "a\n\nb");
        assert_eq!(clean_screen(""), "");
        assert_eq!(clean_screen("   \n\n"), "");
    }

    #[test]
    fn screen_tail_caps_at_64_kib_and_keeps_the_char_boundary() {
        let short = "a short screen";
        assert_eq!(screen_tail(short), short);

        let screen = format!("{}abc", "€".repeat(30_000));
        let trimmed = screen_tail(&screen);
        assert!(trimmed.len() <= 64 * 1024);
        assert!(trimmed.len() < screen.len());
        assert!(trimmed.starts_with('€'));
        assert!(screen.ends_with(trimmed));
        assert!(trimmed.ends_with("abc"));
    }

    #[test]
    fn gone_event_fires_and_the_checkpoint_is_discarded() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(facts("7", 100), Vec::new());
        backend.mark_gone();
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();

        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "gone");
        assert_eq!(events[0]["session"], "v1:fake:7:100");
        assert!(pending.pending_round(&binding).unwrap().is_none());
    }

    #[test]
    fn stale_tokens_with_gone_terminals_and_no_open_round_are_pruned_without_events() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let absent_binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let collected_binding: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &collected_binding,
                "QOL_BRIDGE_DONE_collected",
                "v1:fake:9:900",
                false,
                None,
            )
            .unwrap();
        pending
            .observe(&collected_binding, "QOL_BRIDGE_DONE_collected", true)
            .unwrap();
        let backend = FakeBackend::new(facts("9", 900), Vec::new());
        backend.mark_gone();
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[
                absent_binding.token().to_owned(),
                collected_binding.token().to_owned(),
            ],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(
            out.is_empty(),
            "a stale token must not wake its owner: {out:?}"
        );
        let round = pending.pending_round(&collected_binding).unwrap().unwrap();
        assert!(
            round.completed,
            "the collected checkpoint must not be discarded by the prune"
        );
    }

    #[test]
    fn stale_token_is_pruned_while_an_open_round_still_wakes() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let stale_binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &stale_binding,
                "QOL_BRIDGE_DONE_stale",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        pending
            .observe(&stale_binding, "QOL_BRIDGE_DONE_stale", true)
            .unwrap();
        let live_binding: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &live_binding,
                "QOL_BRIDGE_DONE_live",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("8", 200),
            vec!["idle".to_owned(), "done\nQOL_BRIDGE_DONE_live".to_owned()],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        let clock = SimClock::new(Duration::from_secs(60));
        watch_loop(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned(), "v1:fake:8:200".to_owned()],
            None,
            &mut out,
            &mut std::io::sink(),
            root.path(),
            WatchConfig::default(),
            &clock,
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(
            events.len(),
            1,
            "only the live open round may wake: {events:?}"
        );
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["session"], "v1:fake:8:200");
        assert_eq!(
            events[0]["delivered"], false,
            "the screen of the driver is never readable, so the wake is not typed: {events:?}"
        );
        let unreadable_polls = WAKE_UNREADABLE_POLLS - 1;
        let timeline = [
            vec![POLL_BASE; 2],
            vec![WAKE_COMPOSER_POLL_INTERVAL; unreadable_polls],
            vec![POLL_BASE],
        ]
        .concat();
        assert_eq!(
            clock.sleeps(),
            timeline,
            "two polls reach the marker, the wake waits on the unreadable screen, one poll ends the watch"
        );
        assert_eq!(clock.elapsed(), Duration::from_secs(38));
    }

    #[test]
    fn pruning_everything_stays_in_explicit_mode_and_ignores_foreign_rounds() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let stale_binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let foreign_binding: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &foreign_binding,
                "QOL_BRIDGE_DONE_foreign",
                "v1:fake:9:900",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(facts("9", 900), Vec::new());
        backend.mark_gone();
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[stale_binding.token().to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(
            out.is_empty(),
            "a pruned explicit watch must not flip to all-rounds: {out:?}"
        );
        let round = pending.pending_round(&foreign_binding).unwrap().unwrap();
        assert!(
            !round.completed,
            "the foreign round must stay untouched by an explicit watch"
        );
    }

    #[test]
    fn live_terminal_without_an_open_round_stays_unwatched() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["idle".to_owned()]);
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[binding.token().to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(
            out.is_empty(),
            "a token without an open round must never be watched: {out:?}"
        );
    }

    #[test]
    fn markerless_completion_closes_the_round() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let screens = (0..64).map(|_| "idle".to_owned()).collect();
        let backend = FakeBackend::new(facts("7", 100), screens);
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_millis(5)),
        )
        .unwrap();

        let events = lines(&out);
        let completed = events
            .iter()
            .filter(|event| event["event"] == "completed_markerless")
            .collect::<Vec<_>>();
        assert_eq!(completed.len(), 1, "events: {events:?}");
        assert_eq!(completed[0]["session"], "v1:fake:7:100");
        assert_eq!(completed[0]["screen"], "idle");
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(round.completed);
        assert_eq!(round.screen.as_deref(), Some("idle"));
    }

    #[test]
    fn no_change_polls_grow_the_sleep_and_a_change_resets_it() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let screens = [
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "changed".to_owned(),
            "done\nQOL_BRIDGE_DONE_round".to_owned(),
        ]
        .into_iter()
        .collect();
        let backend = FakeBackend::new(facts("7", 100), screens);
        let (terminals, _backend) = harness(backend);
        let mut out = Vec::new();

        let clock = sim_clock();
        watch_loop(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            None,
            &mut out,
            &mut std::io::sink(),
            root.path(),
            WatchConfig {
                poll_base: Duration::from_millis(30),
                poll_cap: Duration::from_millis(120),
                stall_after: Duration::from_secs(3600),
                fault_after: Duration::from_secs(3600),
            },
            &clock,
        )
        .unwrap();
        let requested = clock.sleeps();

        assert_eq!(
            requested,
            vec![
                Duration::from_millis(30),
                Duration::from_millis(30),
                Duration::from_millis(60),
                Duration::from_millis(120),
                Duration::from_millis(120),
                Duration::from_millis(30),
                Duration::from_millis(30),
                Duration::from_millis(30),
            ]
        );
    }

    #[test]
    fn owner_mode_adopts_a_token_recorded_after_the_watcher_started() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let owner = "adopt-owner";
        let lane_a: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let lane_b: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(&lane_a, "QOL_BRIDGE_DONE_a", &lane_b.token(), true, None)
            .unwrap();
        pending
            .start(&lane_b, "QOL_BRIDGE_DONE_b", &lane_a.token(), true, None)
            .unwrap();
        std::fs::write(
            super::super::watch_owner::owner_state_file(root.path(), owner),
            serde_json::to_string(&vec![lane_a.token()]).unwrap(),
        )
        .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "working".to_owned(),
                "done a\nQOL_BRIDGE_DONE_a".to_owned(),
                "done b\nQOL_BRIDGE_DONE_b".to_owned(),
                "done b\nQOL_BRIDGE_DONE_b".to_owned(),
            ],
        )
        .with_driver(facts("8", 200));
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        let clock = ActingClock::new(|sleeps: usize| {
            if sleeps == 1 {
                std::fs::write(
                    super::super::watch_owner::owner_state_file(root.path(), owner),
                    serde_json::to_string(&vec![lane_a.token(), lane_b.token()]).unwrap(),
                )
                .unwrap();
            }
            if sleeps == 2 {
                pending.observe(&lane_a, "QOL_BRIDGE_DONE_a", true).unwrap();
                std::fs::write(
                    super::super::watch_owner::owner_state_file(root.path(), owner),
                    serde_json::to_string(&vec![lane_b.token()]).unwrap(),
                )
                .unwrap();
            }
        });

        watch_scoped(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[],
            Some(owner),
            &mut out,
            &mut std::io::sink(),
            root.path(),
            WatchConfig::fast_for_tests(),
            &clock,
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["session"], lane_b.token());
        assert_eq!(
            backend.closed.lock().unwrap().as_slice(),
            std::slice::from_ref(&lane_b),
            "the adopted lane must complete and close"
        );
        assert_eq!(
            super::super::watch_owner::read_owner_tokens(root.path(), owner),
            vec![lane_b.token()],
            "the first token drops once its checkpoint is collected"
        );
    }

    #[test]
    fn default_watch_polling_doubles_from_three_seconds_and_never_exceeds_five() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let screens = [
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "idle".to_owned(),
            "changed".to_owned(),
            "done\nQOL_BRIDGE_DONE_round".to_owned(),
        ]
        .into_iter()
        .collect();
        let backend = FakeBackend::new(facts("7", 100), screens);
        let (terminals, _backend) = harness(backend);
        let mut out = Vec::new();

        let clock = sim_clock();
        watch_loop(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            None,
            &mut out,
            &mut std::io::sink(),
            root.path(),
            WatchConfig::default(),
            &clock,
        )
        .unwrap();
        let requested = clock.sleeps();

        assert_eq!(requested[0], POLL_BASE);
        assert!(
            requested.iter().all(|duration| *duration <= POLL_CAP),
            "every watch poll interval must stay within the {POLL_CAP:?} cap: {requested:?}"
        );
        assert!(
            requested.contains(&POLL_CAP),
            "the doubling must saturate at exactly the cap: {requested:?}"
        );
        assert_eq!(
            requested,
            vec![
                POLL_BASE, POLL_BASE, POLL_CAP, POLL_CAP, POLL_CAP, POLL_BASE, POLL_BASE,
                POLL_BASE,
            ]
        );
    }

    #[test]
    fn watch_exits_zero_when_nothing_is_pending() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let (terminals, _) = harness(FakeBackend::new(facts("7", 100), Vec::new()));
        let mut out = Vec::new();

        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(out.is_empty());

        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();
        assert!(out.is_empty());
    }

    #[test]
    fn watch_cycle_reads_relaxed_with_a_strict_read_every_tenth_poll() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let screens = (0..25)
            .map(|_| "idle".to_owned())
            .chain(["done\nQOL_BRIDGE_DONE_round".to_owned()])
            .collect();
        let backend = FakeBackend::new(facts("7", 100), screens);
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let calls = backend.calls.lock().unwrap();
        let full = calls
            .iter()
            .filter(|(kind, _)| *kind == CallKind::Full)
            .count();
        let ls = calls
            .iter()
            .filter(|(kind, _)| *kind == CallKind::Ls)
            .count();
        assert_eq!(full, 27);
        assert_eq!(
            ls, 60,
            "every poll reads the session facts once for the transcript gate, the strict reads stay on the tenths, and unresolved external-id captures stop after the attempt budget"
        );
        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
    }

    #[test]
    fn completed_fires_on_the_second_consecutive_marker_poll() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:7:100",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
            ],
        );
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["session"], "v1:fake:7:100");
        assert_eq!(events[0]["marker"], "QOL_BRIDGE_DONE_round");
        assert_eq!(events[0]["screen"], "done\nQOL_BRIDGE_DONE_round");
        let calls = backend.calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            12,
            "the first marker poll must not emit; the second confirms, then each successful poll's early external-id capture, the transcript gate on each marker sighting, the completion capture and the delivery re-check each add a discovery, and the typing guard reads the composer twice with a discovery each"
        );
        let sent = backend.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert!(
            sent[0].1.contains("Report: "),
            "the completed wake must point at the report file: {}",
            sent[0].1
        );
        assert!(
            !sent[0].1.contains("QOL_BRIDGE_DONE_round"),
            "the completed wake must not carry scrollback or the marker: {}",
            sent[0].1
        );
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(round.completed);
    }

    #[test]
    fn wake_delivers_immediately_when_the_composer_clears() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:7:100",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
                "> fixing the parser".to_owned(),
                "> fixing the parser".to_owned(),
                "idle".to_owned(),
            ],
        );
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        let clock = sim_clock();
        watch_loop(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[binding.token().to_owned()],
            None,
            &mut out,
            &mut std::io::sink(),
            root.path(),
            fast_config(Duration::from_secs(3600)),
            &clock,
        )
        .unwrap();
        let sleeps = clock.sleeps();

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], true);
        let sent = backend.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "the wake must be sent exactly once");
        assert!(
            sent[0].1.contains("Report: "),
            "the completed wake must point at the report file: {}",
            sent[0].1
        );
        assert!(
            !sent[0].1.contains("QOL_BRIDGE_DONE_round"),
            "the completed wake must not carry scrollback or the marker: {}",
            sent[0].1
        );
        drop(sent);
        let deferrals = sleeps
            .iter()
            .filter(|duration| **duration == WAKE_COMPOSER_POLL_INTERVAL)
            .count();
        assert_eq!(
            deferrals, 2,
            "two busy reads must defer the wake twice: {sleeps:?}"
        );
    }

    #[test]
    fn a_dropped_round_is_readmitted_while_its_checkpoint_is_open() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:7:100",
                false,
                None,
            )
            .unwrap();
        let tokens = vec![binding.token().to_owned()];

        let readmitted = readmit(
            &pending,
            &tokens,
            Vec::new(),
            &Default::default(),
            Instant::now(),
        )
        .unwrap();
        assert_eq!(
            readmitted.len(),
            1,
            "an open uncompleted round must come back into the watch set"
        );

        let kept = readmit(
            &pending,
            &tokens,
            readmitted,
            &Default::default(),
            Instant::now(),
        )
        .unwrap();
        assert_eq!(kept.len(), 1, "a watched round is never duplicated");

        pending
            .observe(&binding, "QOL_BRIDGE_DONE_round", true)
            .unwrap();
        pending.claim_wake(&binding, "completed").unwrap();
        assert!(
            readmit(
                &pending,
                &tokens,
                Vec::new(),
                &Default::default(),
                Instant::now()
            )
            .unwrap()
            .is_empty(),
            "a completed and woken round is not watched again"
        );
    }

    const WAKE_TEST_LIMIT: Duration = Duration::from_secs(5_000);

    fn run_wake(backend: Arc<FakeBackend>) -> (Vec<serde_json::Value>, Arc<FakeBackend>, usize) {
        run_wake_to(backend, "v1:fake:7:100")
    }

    fn run_wake_to(
        backend: Arc<FakeBackend>,
        driver: &str,
    ) -> (Vec<serde_json::Value>, Arc<FakeBackend>, usize) {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(&binding, "QOL_BRIDGE_DONE_round", driver, false, None)
            .unwrap();
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        let clock = SimClock::new(WAKE_TEST_LIMIT);
        watch_loop(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[binding.token().to_owned()],
            None,
            &mut out,
            &mut std::io::sink(),
            root.path(),
            fast_config(Duration::from_secs(3600)),
            &clock,
        )
        .unwrap();
        let deferrals = clock
            .sleeps()
            .iter()
            .filter(|duration| **duration == WAKE_COMPOSER_POLL_INTERVAL)
            .count();
        (lines(&out), backend, deferrals)
    }

    fn completed_then(rest: impl IntoIterator<Item = String>) -> Vec<String> {
        let mut screens = vec![
            "done\nQOL_BRIDGE_DONE_round".to_owned(),
            "done\nQOL_BRIDGE_DONE_round".to_owned(),
        ];
        screens.extend(rest);
        screens
    }

    #[test]
    fn an_untouched_draft_is_never_typed_over() {
        let drafts = 400;
        let screens = completed_then(
            std::iter::repeat_n("❯ /compact".to_owned(), drafts).chain(["❯ ".to_owned()]),
        );
        let (events, backend, deferrals) = run_wake(FakeBackend::new(facts("7", 100), screens));

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(
            deferrals, drafts,
            "the wake waits for the draft to clear however long it sits"
        );
        assert!(
            backend.keys.lock().unwrap().is_empty(),
            "a tool without a draft stash gets no stash key"
        );
        assert_eq!(
            HELD_WAKE_NOTICES.with(std::cell::Cell::get),
            1,
            "a held wake tells the user once instead of waiting silently"
        );
    }

    const CLAUDE_RULE: &str = "\u{1b}[m\u{1b}[38:2:136:136:136m\u{2500}\u{2500}\u{2500}";
    const CLAUDE_FOOTER: &str = "\u{1b}[m  \u{1b}[36m/work/\u{1b}[22;1mcc\u{1b}[22;38:2:153:153:153m \u{1b}[22;2m\u{2502}\u{1b}[22m \u{1b}[22;1;33mHaiku 5.5\u{1b}[22;38:2:153:153:153m \u{1b}[22;2mmedium\u{1b}[22;39m";
    const CLAUDE_STASH_HELD: &str = "                   \u{1b}[38:2:153:153:153m \u{203A} stashed";
    const CLAUDE_MULTILINE_DRAFT: &str =
        "\u{1b}[m\u{276F}\u{a0}first draft line\n\u{1b}[m  second line [Pasted text #1 +40 lines]";

    fn claude_screen(composer: &str, stash_held: bool) -> String {
        let stash = if stash_held { CLAUDE_STASH_HELD } else { "" };
        format!("{CLAUDE_RULE}\n{composer}\n{CLAUDE_RULE}\n{CLAUDE_FOOTER}{stash}\n")
    }

    fn claude_driver(backend: Arc<FakeBackend>) -> Arc<FakeBackend> {
        let mut driver = facts("8", 200);
        driver.foreground_basenames = vec!["claude".to_owned()];
        backend.with_driver(driver)
    }

    #[test]
    fn a_settled_claude_draft_is_stashed_and_the_wake_submits() {
        let held = WAKE_DRAFT_SETTLE_POLLS + 1;
        let screens = completed_then(
            std::iter::repeat_n(claude_screen(CLAUDE_MULTILINE_DRAFT, false), held + 1)
                .chain([claude_screen("\u{1b}[m\u{276F}\u{a0}", true)]),
        );
        let backend = claude_driver(FakeBackend::new(facts("7", 100), screens));
        let (events, backend, deferrals) = run_wake_to(backend, "v1:fake:8:200");

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(*backend.keys.lock().unwrap(), ["ctrl+s", "enter"]);
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(
            deferrals, held,
            "the wake goes out once the stash empties the composer"
        );
        assert_eq!(HELD_WAKE_NOTICES.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn a_claude_draft_still_being_typed_is_not_stashed() {
        let typing = WAKE_DRAFT_SETTLE_POLLS * 2;
        let screens = completed_then(
            (0..typing)
                .map(|length| {
                    claude_screen(
                        &format!("\u{1b}[m\u{276F}\u{a0}{}", "x".repeat(length + 1)),
                        false,
                    )
                })
                .chain([claude_screen("\u{1b}[m\u{276F}\u{a0}", false)]),
        );
        let backend = claude_driver(FakeBackend::new(facts("7", 100), screens));
        let (events, backend, deferrals) = run_wake_to(backend, "v1:fake:8:200");

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(
            *backend.keys.lock().unwrap(),
            ["enter"],
            "a changing draft is left alone"
        );
        assert_eq!(deferrals, typing);
    }

    #[test]
    fn a_claude_draft_over_an_existing_stash_is_never_stashed_over_it() {
        let held = WAKE_DRAFT_NOTIFY_POLLS + 2;
        let screens = completed_then(
            std::iter::repeat_n(
                claude_screen("\u{1b}[m\u{276F}\u{a0}typed after stash", true),
                held + 1,
            )
            .chain([claude_screen("\u{1b}[m\u{276F}\u{a0}", true)]),
        );
        let backend = claude_driver(FakeBackend::new(facts("7", 100), screens));
        let (events, backend, deferrals) = run_wake_to(backend, "v1:fake:8:200");

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(
            *backend.keys.lock().unwrap(),
            ["enter"],
            "stashing again would replace the stash the user already holds"
        );
        assert_eq!(deferrals, held);
        assert_eq!(HELD_WAKE_NOTICES.with(std::cell::Cell::get), 1);
    }

    #[test]
    fn a_stash_key_that_leaves_the_draft_is_sent_once_and_the_user_is_told() {
        let held = WAKE_DRAFT_NOTIFY_POLLS + 2;
        let screens = completed_then(
            std::iter::repeat_n(claude_screen(CLAUDE_MULTILINE_DRAFT, false), held + 1)
                .chain([claude_screen("\u{1b}[m\u{276F}\u{a0}", false)]),
        );
        let backend = claude_driver(FakeBackend::new(facts("7", 100), screens));
        let (events, backend, deferrals) = run_wake_to(backend, "v1:fake:8:200");

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(*backend.keys.lock().unwrap(), ["ctrl+s", "enter"]);
        assert_eq!(deferrals, held);
        assert_eq!(HELD_WAKE_NOTICES.with(std::cell::Cell::get), 1);
    }

    const CLAUDE_PLACEHOLDER: &str = "\u{1b}[m\u{276F}\u{a0}\u{1b}[22;2mTry\u{1b}[22m \u{1b}[22;2m\"create a util logging.py that...\"";
    const CLAUDE_DRAFT: &str = "\u{1b}[m\u{276F}\u{a0}please fork an agent";

    #[test]
    fn a_claude_draft_after_a_non_breaking_space_defers_the_wake() {
        let drafts = 5;
        let screens = completed_then(
            std::iter::repeat_n(CLAUDE_DRAFT.to_owned(), drafts)
                .chain([CLAUDE_PLACEHOLDER.to_owned()]),
        );
        let (events, backend, deferrals) = run_wake(FakeBackend::new(facts("7", 100), screens));

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(deferrals, drafts, "the wake waits until the draft is gone");
    }

    #[test]
    fn a_faint_placeholder_in_an_empty_claude_composer_does_not_hold_the_wake() {
        let screens = completed_then([CLAUDE_PLACEHOLDER.to_owned()]);
        let (events, backend, deferrals) = run_wake(FakeBackend::new(facts("7", 100), screens));

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(deferrals, 0, "a dim placeholder is not a draft");
    }

    #[test]
    fn an_autoclose_lane_holding_a_draft_stays_open() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_auto",
                "v1:fake:7:100",
                true,
                None,
            )
            .unwrap();
        let marker = "done\nQOL_BRIDGE_DONE_auto".to_owned();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                marker.clone(),
                marker,
                CLAUDE_PLACEHOLDER.to_owned(),
                CLAUDE_PLACEHOLDER.to_owned(),
                CLAUDE_DRAFT.to_owned(),
            ],
        );
        let (terminals, backend) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &[binding.token().to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert!(
            backend.closed.lock().unwrap().is_empty(),
            "closing the lane would discard the draft typed into it"
        );
    }

    #[test]
    fn an_unreadable_screen_defers_the_wake_instead_of_typing_blind() {
        let screens = completed_then([UNREADABLE, UNREADABLE, "idle"].map(str::to_owned));
        let (events, backend, deferrals) = run_wake(FakeBackend::new(facts("7", 100), screens));

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(deferrals, 2);
    }

    #[test]
    fn a_screen_that_stays_unreadable_drops_the_wake_untyped() {
        let screens = completed_then([UNREADABLE.to_owned()]);
        let (events, backend, deferrals) = run_wake(FakeBackend::new(facts("7", 100), screens));

        assert_eq!(events[0]["delivered"], false, "events: {events:?}");
        assert!(backend.sent.lock().unwrap().is_empty());
        assert_eq!(deferrals, WAKE_UNREADABLE_POLLS - 1);
    }

    const CLAUDE_LABELED_RULE: &str = "\u{1b}[m\u{1b}[38:2:136:136:136m\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500} \u{1b}[38:2:215:119:87multracode\u{1b}[38:2:136:136:136m \u{2500}";

    #[test]
    fn a_claude_box_with_a_labeled_top_rule_gets_the_wake_typed() {
        let screen = format!(
            "{CLAUDE_LABELED_RULE}\n\u{1b}[m\u{276F}\u{a0}\n{CLAUDE_RULE}\n{CLAUDE_FOOTER}\n"
        );
        let screens = completed_then([screen]);
        let backend = claude_driver(FakeBackend::new(facts("7", 100), screens));
        let (events, backend, deferrals) = run_wake_to(backend, "v1:fake:8:200");

        assert_eq!(events[0]["delivered"], true, "events: {events:?}");
        assert_eq!(backend.sent.lock().unwrap().len(), 1);
        assert_eq!(deferrals, 0);
    }

    #[test]
    fn completed_checkpoint_at_detection_stays_silent() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        pending
            .observe(&binding, "QOL_BRIDGE_DONE_round", true)
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_round".to_owned()],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(out.is_empty(), "a collected round must not be re-announced");
        let round = pending.pending_round(&binding).unwrap().unwrap();
        assert!(round.completed);
    }

    #[test]
    fn bridge_completion_between_polls_stays_silent() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = Arc::new(store(&root));
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_round".to_owned()],
        );
        let (terminals, backend) = harness(backend);
        let out = Arc::new(Mutex::new(Vec::new()));
        let thread_pending = Arc::clone(&pending);
        let thread_terminals = terminals;
        let thread_out = Arc::clone(&out);
        let handle = std::thread::spawn(move || {
            let thread_locks = SpawnLocks::with_dir(root.path().join("spawn-locks"));
            let thread_ledger = SpawnLedger::with_dir(root.path().join("spawn-records"));
            let thread_interpreter = CliSessionInterpreter::system();
            let thread_trace = root.path().to_path_buf();
            watch(
                &thread_terminals,
                &thread_interpreter,
                &thread_pending,
                &thread_ledger,
                &thread_locks,
                &["v1:fake:7:100".to_owned()],
                &mut *thread_out.lock().unwrap(),
                &thread_trace,
                WatchConfig {
                    poll_base: Duration::from_millis(50),
                    poll_cap: Duration::from_millis(50),
                    stall_after: Duration::from_secs(3600),
                    fault_after: Duration::from_secs(3600),
                },
            )
            .unwrap();
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if !backend.calls.lock().unwrap().is_empty() {
                break;
            }
            assert!(Instant::now() < deadline, "watcher never polled");
            std::thread::sleep(Duration::from_millis(2));
        }
        pending
            .observe(&binding, "QOL_BRIDGE_DONE_round", true)
            .unwrap();
        handle.join().unwrap();

        let events = lines(&out.lock().unwrap());
        assert!(
            events.is_empty(),
            "a bridge that collected the round must win: {events:?}"
        );
    }

    #[test]
    fn explicit_tokens_limit_the_watched_scope() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let watched_binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        let other_binding: SessionBinding = "v1:fake:8:200".parse().unwrap();
        pending
            .start(
                &watched_binding,
                "QOL_BRIDGE_DONE_watched",
                "v1:fake:9:900",
                false,
                None,
            )
            .unwrap();
        pending
            .start(
                &other_binding,
                "QOL_BRIDGE_DONE_other",
                "v1:fake:9:900",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_watched".to_owned()],
        );
        let (terminals, _) = harness(backend);
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        let events = lines(&out);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["session"], "v1:fake:7:100");
        assert!(
            pending.pending_round(&other_binding).unwrap().is_some(),
            "untouched checkpoints stay pending"
        );
    }

    #[test]
    fn all_rounds_mode_takes_the_watch_lock_so_one_watcher_polls() {
        let root = tempfile::TempDir::new().unwrap();
        let locks = locks(&root);
        let key = qol_terminal_sessions::SpawnKey::new(WATCH_ALL_KEY).unwrap();
        let guard = locks.acquire(&key).unwrap();

        let error = watch(
            &TerminalSessionService::system(),
            &CliSessionInterpreter::system(),
            &store(&root),
            &ledger(&root),
            &locks,
            &[],
            &mut Vec::new(),
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("another qol sessions watch is already running"),
            "{error}"
        );
        drop(guard);
    }

    #[test]
    fn all_rounds_mode_removes_the_watch_lock_on_normal_and_error_exit() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let locks = locks(&root);
        let key = qol_terminal_sessions::SpawnKey::new(WATCH_ALL_KEY).unwrap();
        let digest = Sha256::digest(key.as_str().as_bytes());
        let lock_path = root
            .path()
            .join("spawn-locks")
            .join(format!("{digest:x}.lock"));
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();

        pending
            .start(&binding, "QOL_BRIDGE_DONE_error", "", false, None)
            .unwrap();
        let (terminals, _) = harness(FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_error".to_owned()],
        ));
        let error = watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks,
            &[],
            &mut FailingWriter,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("failed to write"), "{error}");
        assert!(
            !lock_path.exists(),
            "an erroring watch must leave no lock file behind"
        );

        pending.discard(&binding).unwrap();
        pending
            .start(&binding, "QOL_BRIDGE_DONE_done", "", false, None)
            .unwrap();
        let (terminals, _) = harness(FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_done".to_owned()],
        ));
        let mut out = Vec::new();
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks,
            &[],
            &mut out,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();
        assert!(
            !lock_path.exists(),
            "a completed watch must leave no lock file behind"
        );
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("watch write failed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct BrokenPipeWriter;

    impl Write for BrokenPipeWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "watch reader is gone",
            ))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_broken_event_pipe_never_stops_the_watcher() {
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_round",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec![
                "idle".to_owned(),
                "idle".to_owned(),
                "done\nQOL_BRIDGE_DONE_round".to_owned(),
            ],
        );
        let (terminals, _) = harness(backend);
        watch(
            &terminals,
            &CliSessionInterpreter::system(),
            &pending,
            &ledger(&root),
            &locks(&root),
            &["v1:fake:7:100".to_owned()],
            &mut BrokenPipeWriter,
            root.path(),
            fast_config(Duration::from_secs(3600)),
        )
        .unwrap();

        assert!(
            pending.pending_round(&binding).unwrap().unwrap().completed,
            "a broken event pipe must not stop the watcher before it completes the round"
        );
    }
    const REASONING_SCREEN: &str = concat!(
        " Also note: \"Final receipt: at most 3 short lines.\" And end with completion\n",
        " fragments joined: QOL_BRIDGE_DONE_round - joined with no spaces or punctuation.\n",
        " So final line: QOL_BRIDGE_DONE_round.\n",
        "\n",
        " \u{2826} Working...\n",
        "0.0%/1.0M (auto)\n"
    );

    const FINAL_SCREEN: &str = concat!(
        " Wrote the report to disk.\n",
        "\n",
        "QOL_BRIDGE_DONE_round\n"
    );

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Transcript {
        Unsupported,
        Silent,
        Working,
        Finished,
    }

    struct FakeTool {
        tool: CliTool,
        transcript: AtomicU64,
        report: std::sync::Mutex<Option<String>>,
        marked: std::sync::atomic::AtomicBool,
        owned: std::sync::atomic::AtomicBool,
        runtime_override: std::sync::Mutex<Option<CliRuntimeState>>,
        fault: std::sync::Mutex<Option<String>>,
    }

    impl FakeTool {
        fn new(transcript: Transcript) -> Arc<Self> {
            let tool = CliTool::new(
                CliToolId::new("simulated").unwrap(),
                "Simulated",
                qol_terminal_sessions::cli::CliToolColor::new(1, 2, 3),
            );
            let fake = Arc::new(Self {
                tool,
                transcript: AtomicU64::new(0),
                report: std::sync::Mutex::new(None),
                marked: std::sync::atomic::AtomicBool::new(false),
                owned: std::sync::atomic::AtomicBool::new(true),
                runtime_override: std::sync::Mutex::new(None),
                fault: std::sync::Mutex::new(None),
            });
            fake.set(transcript);
            fake
        }

        fn set(&self, transcript: Transcript) {
            let encoded = match transcript {
                Transcript::Unsupported => 0,
                Transcript::Silent => 1,
                Transcript::Working => 2,
                Transcript::Finished => 3,
            };
            self.transcript.store(encoded, Ordering::Relaxed);
        }

        fn set_report(&self, text: Option<String>, marked: bool) {
            *self.report.lock().unwrap() = text;
            self.marked.store(marked, Ordering::Relaxed);
        }

        fn set_owned(&self, owned: bool) {
            self.owned.store(owned, Ordering::Relaxed);
        }

        fn set_transcript_runtime(&self, runtime: CliRuntimeState) {
            *self.runtime_override.lock().unwrap() = Some(runtime);
        }

        fn clear_transcript_runtime(&self) {
            *self.runtime_override.lock().unwrap() = None;
        }

        fn set_fault(&self, fault: Option<String>) {
            *self.fault.lock().unwrap() = fault;
        }
    }

    impl qol_terminal_sessions::cli::CliSessionStrategy for FakeTool {
        fn tool(&self) -> &CliTool {
            &self.tool
        }

        fn priority(&self) -> i32 {
            1_000
        }

        fn matches(&self, _session: &SessionFacts) -> bool {
            true
        }

        fn describe(
            &self,
            _session: &SessionFacts,
        ) -> qol_terminal_sessions::cli::CliSessionDescriptor {
            let runtime = match self.transcript.load(Ordering::Relaxed) {
                2 => CliRuntimeState::Working,
                3 => CliRuntimeState::Ready,
                _ => CliRuntimeState::Unknown,
            };
            qol_terminal_sessions::cli::CliSessionDescriptor {
                tool: self.tool.clone(),
                display_name: None,
                external_id: None,
                external_id_authoritative: false,
                has_activity: None,
                evidence: qol_terminal_sessions::cli::CliSessionEvidence {
                    runtime,
                    ..Default::default()
                },
            }
        }

        fn transcript_supported(&self) -> bool {
            self.transcript.load(Ordering::Relaxed) != 0
        }

        fn transcript_paths(&self, _session: &SessionFacts) -> Vec<std::path::PathBuf> {
            if self.transcript_supported() {
                vec![std::path::PathBuf::from("fake-transcript.jsonl")]
            } else {
                Vec::new()
            }
        }

        fn transcript_completion(&self, _session: &SessionFacts, _marker: &str) -> Option<bool> {
            match self.transcript.load(Ordering::Relaxed) {
                2 => Some(false),
                3 => Some(self.marked.load(Ordering::Relaxed)),
                _ => None,
            }
        }

        fn marked_report(&self, paths: &[std::path::PathBuf], _marker: &str) -> Option<String> {
            if paths.is_empty() {
                return None;
            }
            if self.transcript.load(Ordering::Relaxed) != 3 || !self.marked.load(Ordering::Relaxed)
            {
                return None;
            }
            self.report.lock().unwrap().clone()
        }

        fn transcript_report(
            &self,
            paths: &[std::path::PathBuf],
            _since: SystemTime,
            _marker: &str,
        ) -> Option<String> {
            if paths.is_empty()
                || self.transcript.load(Ordering::Relaxed) != 3
                || !self.owned.load(Ordering::Relaxed)
            {
                return None;
            }
            self.report.lock().unwrap().clone()
        }

        fn transcript_fault(
            &self,
            paths: &[std::path::PathBuf],
            _since: SystemTime,
            _marker: &str,
        ) -> Option<String> {
            if paths.is_empty() {
                return None;
            }
            self.fault.lock().unwrap().clone()
        }

        fn transcript_runtime(
            &self,
            _paths: &[std::path::PathBuf],
            _marker: &str,
        ) -> Option<CliRuntimeState> {
            *self.runtime_override.lock().unwrap()
        }
    }

    struct PinProbeTool {
        tool: CliTool,
        resolver_calls: AtomicU64,
        report: Mutex<Option<String>>,
    }

    impl PinProbeTool {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                tool: CliTool::new(
                    CliToolId::new("pin-probe").unwrap(),
                    "PinProbe",
                    qol_terminal_sessions::cli::CliToolColor::new(4, 5, 6),
                ),
                resolver_calls: AtomicU64::new(0),
                report: Mutex::new(None),
            })
        }

        fn set_report(&self, text: &str) {
            *self.report.lock().unwrap() = Some(text.to_owned());
        }
    }

    impl qol_terminal_sessions::cli::CliSessionStrategy for PinProbeTool {
        fn tool(&self) -> &CliTool {
            &self.tool
        }

        fn priority(&self) -> i32 {
            1_000
        }

        fn matches(&self, _session: &SessionFacts) -> bool {
            true
        }

        fn describe(
            &self,
            _session: &SessionFacts,
        ) -> qol_terminal_sessions::cli::CliSessionDescriptor {
            qol_terminal_sessions::cli::CliSessionDescriptor {
                tool: self.tool.clone(),
                display_name: None,
                external_id: None,
                external_id_authoritative: false,
                has_activity: None,
                evidence: qol_terminal_sessions::cli::CliSessionEvidence::default(),
            }
        }

        fn transcript_supported(&self) -> bool {
            true
        }

        fn transcript_paths(&self, _session: &SessionFacts) -> Vec<std::path::PathBuf> {
            self.resolver_calls.fetch_add(1, Ordering::Relaxed);
            Vec::new()
        }

        fn transcript_completion(&self, _session: &SessionFacts, _marker: &str) -> Option<bool> {
            None
        }

        fn transcript_completion_at(
            &self,
            paths: &[std::path::PathBuf],
            marker: &str,
        ) -> Option<bool> {
            paths
                .first()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map(|body| body.contains(marker))
        }

        fn marked_report(&self, paths: &[std::path::PathBuf], _marker: &str) -> Option<String> {
            if paths.is_empty() {
                return None;
            }
            self.report.lock().unwrap().clone()
        }
    }

    struct SessionSim {
        root: tempfile::TempDir,
        pending: PendingBridgeStore,
        ledger: SpawnLedger,
        locks: SpawnLocks,
        clock: SimClock,
    }

    impl SessionSim {
        fn new() -> Self {
            let root = tempfile::TempDir::new().unwrap();
            let pending = store(&root);
            let ledger = ledger(&root);
            let locks = locks(&root);
            Self {
                root,
                pending,
                ledger,
                locks,
                clock: sim_clock(),
            }
        }

        fn trace_dir(&self) -> &std::path::Path {
            self.root.path()
        }

        #[allow(clippy::too_many_arguments)]
        fn lane(
            &self,
            native: &str,
            pid: i32,
            marker: &str,
            autoclose: bool,
            group: Option<&str>,
            label: Option<&str>,
            transcript: Transcript,
            screens: Vec<String>,
        ) -> LaneSim {
            self.lane_with_silent_wake(
                false, native, pid, marker, autoclose, group, label, transcript, screens,
            )
        }

        #[allow(clippy::too_many_arguments)]
        fn silent_lane(
            &self,
            native: &str,
            pid: i32,
            marker: &str,
            autoclose: bool,
            group: Option<&str>,
            label: Option<&str>,
            transcript: Transcript,
            screens: Vec<String>,
        ) -> LaneSim {
            self.lane_with_silent_wake(
                true, native, pid, marker, autoclose, group, label, transcript, screens,
            )
        }

        #[allow(clippy::too_many_arguments)]
        fn lane_with_silent_wake(
            &self,
            silent_wake: bool,
            native: &str,
            pid: i32,
            marker: &str,
            autoclose: bool,
            group: Option<&str>,
            label: Option<&str>,
            transcript: Transcript,
            screens: Vec<String>,
        ) -> LaneSim {
            let binding: SessionBinding = format!("v1:fake:{native}:{pid}").parse().unwrap();
            let driver_native = format!("d{native}");
            let driver: SessionBinding = format!("v1:fake:{driver_native}:{}", pid + 1000)
                .parse()
                .unwrap();
            self.pending
                .start_with_label(
                    &binding,
                    marker,
                    &driver.token(),
                    autoclose,
                    group,
                    label,
                    silent_wake,
                )
                .unwrap();
            if let Some(group) = group {
                super::register_group_member(self.trace_dir(), group, &binding.token(), label)
                    .unwrap();
            }
            let backend = FakeBackend::new(facts(native, pid), screens)
                .with_driver(facts(&driver_native, pid + 1000));
            let (terminals, backend) = harness(backend);
            let tool = FakeTool::new(transcript);
            let interpreter = CliSessionInterpreter::from_strategies([
                Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
            ])
            .unwrap();
            let round = WatchedRound::new(
                self.pending.pending_round(&binding).unwrap().unwrap(),
                self.clock.now(),
            )
            .unwrap();
            LaneSim {
                binding,
                terminals,
                backend,
                interpreter,
                tool,
                round,
                out: Vec::new(),
                stall_after: Duration::from_secs(3600),
                fault_after: Duration::from_secs(3600),
            }
        }

        fn simple_lane(&self, native: &str, pid: i32, screens: Vec<String>) -> LaneSim {
            self.lane(
                native,
                pid,
                "QOL_BRIDGE_DONE_round",
                true,
                None,
                None,
                Transcript::Unsupported,
                screens,
            )
        }

        fn combined(&self, group: &str) -> Option<String> {
            std::fs::read_to_string(super::combined_report_path(self.trace_dir(), group)).ok()
        }
    }

    struct LaneSim {
        binding: SessionBinding,
        terminals: TerminalSessionService,
        backend: Arc<FakeBackend>,
        interpreter: CliSessionInterpreter,
        tool: Arc<FakeTool>,
        round: WatchedRound,
        out: Vec<u8>,
        stall_after: Duration,
        fault_after: Duration,
    }

    impl LaneSim {
        fn stall_after(mut self, stall_after: Duration) -> Self {
            self.stall_after = stall_after;
            self
        }

        fn fault_after(mut self, fault_after: Duration) -> Self {
            self.fault_after = fault_after;
            self
        }

        fn transcript(&self, transcript: Transcript) {
            self.tool.set(transcript);
        }

        fn set_report(&self, text: Option<String>, marked: bool) {
            self.tool.set_report(text, marked);
        }

        fn set_owned(&self, owned: bool) {
            self.tool.set_owned(owned);
        }

        fn set_transcript_runtime(&self, runtime: CliRuntimeState) {
            self.tool.set_transcript_runtime(runtime);
        }

        fn set_fault(&self, fault: Option<String>) {
            self.tool.set_fault(fault);
        }

        fn poll(&mut self, sim: &SessionSim) -> RoundPoll {
            poll_round(
                &self.terminals,
                &self.interpreter,
                &sim.pending,
                &sim.ledger,
                &sim.locks,
                &mut self.round,
                &mut self.out,
                &mut std::io::sink(),
                sim.trace_dir(),
                fault_config(self.stall_after, self.fault_after),
                &sim.clock,
            )
            .unwrap()
        }

        fn poll_times(&mut self, sim: &SessionSim, times: usize) {
            for _ in 0..times {
                if !self.poll(sim).keep {
                    return;
                }
            }
        }

        fn run(&mut self, sim: &SessionSim) {
            for _ in 0..32 {
                if !self.poll(sim).keep {
                    return;
                }
            }
            panic!("the simulated lane never settled");
        }

        fn events(&self) -> Vec<serde_json::Value> {
            lines(&self.out)
        }

        fn wakes(&self) -> Vec<String> {
            self.sent_texts()
                .into_iter()
                .filter(|text| !text.starts_with("[qol session bridge]"))
                .collect()
        }

        fn nudges(&self) -> Vec<String> {
            self.sent_texts()
                .into_iter()
                .filter(|text| text.starts_with("[qol session bridge]"))
                .collect()
        }

        fn sent_texts(&self) -> Vec<String> {
            self.backend
                .sent
                .lock()
                .unwrap()
                .iter()
                .map(|(_, text, _)| text.clone())
                .collect()
        }

        fn closed(&self) -> usize {
            self.backend.closed.lock().unwrap().len()
        }

        fn open_round(&self, sim: &SessionSim) -> Option<PendingRound> {
            sim.pending.pending_round(&self.binding).unwrap()
        }

        fn settled(&self, sim: &SessionSim) -> bool {
            self.open_round(sim).is_none_or(|round| round.completed)
        }
    }

    fn recorded_pi_screen(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../libs/terminal-sessions/tests/fixtures/pi_real")
            .join(name);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("missing fixture {}: {error}", path.display()))
    }

    #[test]
    fn sim_a_rotating_spinner_is_not_screen_movement() {
        let sim = SessionSim::new();
        let frames = vec![
            recorded_pi_screen("frozen_spinner_a.txt"),
            recorded_pi_screen("frozen_spinner_b.txt"),
            recorded_pi_screen("frozen_spinner_a.txt"),
            recorded_pi_screen("frozen_spinner_b.txt"),
        ];
        assert_ne!(frames[0], frames[1], "the recorded frames must differ");
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            frames,
        );

        assert!(lane.poll(&sim).changed, "the first read is always movement");
        for _ in 0..3 {
            assert!(
                !lane.poll(&sim).changed,
                "a rotating spinner must not restart the stall clock"
            );
        }
    }

    #[test]
    fn sim_a_lane_frozen_on_a_provider_error_wakes_with_the_error_and_closes() {
        let sim = SessionSim::new();
        let mut lane = sim
            .lane(
                "7",
                100,
                "QOL_BRIDGE_DONE_round",
                true,
                None,
                None,
                Transcript::Working,
                vec![
                    recorded_pi_screen("frozen_spinner_a.txt"),
                    recorded_pi_screen("frozen_spinner_b.txt"),
                    recorded_pi_screen("frozen_spinner_a.txt"),
                    recorded_pi_screen("frozen_spinner_b.txt"),
                ],
            )
            .fault_after(Duration::ZERO);

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wake = lane.wakes().join("\n");
        assert!(
            wake.contains("stopped on a provider error (Error: terminated)"),
            "the wake must name the fault: {wake}"
        );
        assert_eq!(
            lane.closed(),
            1,
            "a faulted lane closes its terminal like any other terminal state"
        );
        assert!(lane.settled(&sim), "the round must not stay open");
    }

    #[test]
    fn sim_a_lane_that_prints_its_marker_completes_and_closes_its_terminal() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec![FINAL_SCREEN.to_owned(); 4]);

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(lane.wakes().len(), 1);
        assert_eq!(lane.closed(), 1, "an autoclose lane closes its terminal");
        assert!(lane.settled(&sim));
        assert!(
            lane.open_round(&sim).is_none(),
            "an autoclose lane leaves no open checkpoint"
        );
    }

    #[test]
    fn sim_a_marker_restated_while_the_transcript_still_works_never_completes_the_round() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec![REASONING_SCREEN.to_owned(); 8],
        );

        lane.poll_times(&sim, 8);

        assert!(
            super::super::marker_present(REASONING_SCREEN, "QOL_BRIDGE_DONE_round"),
            "the reasoning screen really does restate the marker"
        );
        assert!(
            lane.events().is_empty(),
            "a mid-work screen must emit no completion: {:?}",
            lane.events()
        );
        assert!(lane.wakes().is_empty(), "no wake may reach the initiator");
        assert_eq!(lane.closed(), 0, "the lane terminal must stay open");
        assert!(
            !lane.open_round(&sim).unwrap().completed,
            "the checkpoint must still be open and unfinished"
        );
    }

    #[test]
    fn sim_the_round_completes_once_the_transcript_agrees_the_marker_is_final() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec![REASONING_SCREEN.to_owned(); 4],
        );
        lane.poll_times(&sim, 4);
        assert!(lane.events().is_empty());

        lane.set_report(Some("finished\nQOL_BRIDGE_DONE_round".to_owned()), true);
        lane.transcript(Transcript::Finished);
        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_tool_without_a_transcript_still_completes_on_the_screen_marker_alone() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Unsupported,
            vec![REASONING_SCREEN.to_owned(); 4],
        );

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
    }

    #[test]
    fn sim_an_idle_lane_completes_markerless_after_the_stall_window() {
        let sim = SessionSim::new();
        let mut lane = sim
            .simple_lane("7", 100, vec!["idle".to_owned(); 4])
            .stall_after(Duration::from_millis(0));

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_an_idle_lane_is_watched_until_the_production_stall_window_has_passed() {
        let sim = SessionSim::new();
        let mut lane = sim
            .simple_lane("7", 100, vec!["idle".to_owned(); 4])
            .stall_after(STALL_AFTER);

        assert!(
            lane.poll(&sim).keep,
            "a lane that just went quiet is still watched"
        );
        sim.clock.advance(STALL_AFTER - Duration::from_millis(1));
        assert!(
            lane.poll(&sim).keep,
            "one millisecond before the window ends the lane is still watched"
        );
        assert!(lane.events().is_empty(), "events: {:?}", lane.events());
        sim.clock.advance(Duration::from_millis(1));
        assert!(
            !lane.poll(&sim).keep,
            "a lane quiet for the whole window completes"
        );

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_lane_that_finishes_without_the_marker_stalls_with_its_screen_tail() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["the lane finished without a marker".to_owned(); 8],
        );

        lane.poll_times(&sim, 2);
        lane.transcript(Transcript::Finished);
        lane.poll_times(&sim, 3);
        assert!(
            lane.events().is_empty(),
            "the first markerless finish nudges instead of completing: {:?}",
            lane.events()
        );
        let nudges = lane.nudges();
        assert_eq!(nudges.len(), 1, "nudges: {nudges:?}");
        assert!(
            nudges[0].contains("ended without the completion fragments"),
            "{:?}",
            nudges[0]
        );
        assert!(
            !nudges[0].contains("QOL_BRIDGE_DONE_round"),
            "{:?}",
            nudges[0]
        );
        lane.poll_times(&sim, 3);
        assert_eq!(lane.nudges().len(), 1, "a round is nudged at most once");

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        assert!(
            wakes[0].contains("finished its turn without printing its completion marker"),
            "the wake must name the finished-turn stall: {:?}",
            wakes[0]
        );
        assert!(
            !wakes[0].contains("the lane finished without a marker"),
            "the wake must stay a pointer, not paste the screen: {:?}",
            wakes[0]
        );
        assert!(
            wake_report_body(&wakes[0]).contains("the lane finished without a marker"),
            "the report file must carry the lane screen tail: {:?}",
            wakes[0]
        );
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_nudged_lane_that_answers_with_only_the_marker_keeps_its_first_report() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            false,
            None,
            None,
            Transcript::Working,
            vec!["the full report".to_owned(); 5],
        );
        lane.set_report(Some("the full report".to_owned()), false);

        lane.poll_times(&sim, 2);
        lane.transcript(Transcript::Finished);
        lane.poll_times(&sim, 3);
        assert_eq!(lane.nudges().len(), 1, "nudges: {:?}", lane.nudges());
        assert!(lane.events().is_empty(), "events: {:?}", lane.events());
        assert_eq!(lane.round.nudged_report.as_deref(), Some("the full report"));

        lane.set_report(Some("QOL_BRIDGE_DONE_round".to_owned()), true);
        lane.backend
            .screens
            .lock()
            .unwrap()
            .push_back("the full report\nQOL_BRIDGE_DONE_round".to_owned());

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        let round = lane.open_round(&sim).unwrap();
        assert_eq!(round.screen.as_deref(), Some("the full report"));
    }

    #[test]
    fn sim_a_lane_with_a_draft_in_its_composer_is_never_nudged() {
        let sim = SessionSim::new();
        let mut lane = sim.silent_lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["> a half typed draft".to_owned(); 8],
        );

        lane.poll_times(&sim, 2);
        lane.transcript(Transcript::Finished);
        lane.poll_times(&sim, 3);

        assert!(lane.nudges().is_empty(), "nudges: {:?}", lane.nudges());
        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
    }

    #[test]
    fn sim_a_foreign_transcript_is_never_captured_as_this_lanes_report() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["the lane's own screen tail".to_owned(); 8],
        );
        lane.set_report(Some("FOREIGN SIBLING REPORT".to_owned()), false);
        lane.set_owned(false);

        lane.poll_times(&sim, 2);
        lane.transcript(Transcript::Finished);
        lane.poll_times(&sim, 6);

        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        let body = wake_report_body(&wakes[0]);
        assert!(
            body.contains("the lane's own screen tail"),
            "the capture must be the lane's own screen: {body:?}"
        );
        assert!(
            !body.contains("FOREIGN"),
            "a foreign transcript must never be delivered as this lane's report: {body:?}"
        );
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_ready_foreign_runtime_does_not_finish_a_still_working_lane() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["working".to_owned(); 8],
        );
        lane.set_transcript_runtime(CliRuntimeState::Working);

        lane.poll_times(&sim, 2);
        lane.transcript(Transcript::Finished);
        lane.set_transcript_runtime(CliRuntimeState::Working);
        lane.poll_times(&sim, 4);

        assert!(
            lane.events().is_empty(),
            "a lane whose own transcript is still working must not finish: {:?}",
            lane.events()
        );
        assert!(!lane.settled(&sim));
    }

    #[test]
    fn sim_a_lane_that_never_worked_does_not_stall_on_a_ready_runtime() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Finished,
            vec!["idle".to_owned(); 8],
        );

        lane.poll_times(&sim, 8);

        assert!(
            lane.events().is_empty(),
            "a lane that was never observed working must not stall: {:?}",
            lane.events()
        );
        assert!(!lane.settled(&sim));
    }

    #[test]
    fn sim_a_lane_the_transcript_already_finished_wakes_markerless_without_a_stall_wait() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Silent,
            vec!["the lane finished without a marker".to_owned(); 8],
        );
        lane.set_transcript_runtime(CliRuntimeState::Ready);

        lane.poll_times(&sim, 2);
        assert!(
            !lane.round.runtime_working_seen,
            "premise: no Working poll was ever observed"
        );
        assert!(
            lane.events().is_empty(),
            "below the three poll threshold nothing may fire yet: {:?}",
            lane.events()
        );

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(
            events[0]["event"], "completed_markerless",
            "a transcript declared finish must not wait for the stall window"
        );
        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1);
        assert!(
            wakes[0].contains("finished its turn without printing its completion marker"),
            "the wake must name the finished turn, not the idle stall: {:?}",
            wakes[0]
        );
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_screen_ready_lane_with_no_working_and_no_transcript_ready_does_not_complete_early() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Finished,
            vec!["idle".to_owned(); 10],
        );

        lane.poll_times(&sim, 10);

        assert!(
            !lane.round.transcript_ready_seen && !lane.round.runtime_working_seen,
            "screen classified Ready registers neither transcript readiness nor a Working observation"
        );
        assert!(
            lane.events().is_empty(),
            "screen Ready alone must never complete the round early: {:?}",
            lane.events()
        );
        assert!(!lane.settled(&sim));
    }

    #[test]
    fn sim_a_final_text_with_the_split_fragment_form_completes_from_the_transcript() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            false,
            None,
            None,
            Transcript::Silent,
            vec!["the split fragments never join on screen".to_owned(); 4],
        );
        lane.set_report(
            Some(
                "the full report\nCompletion fragments: `QOL_BRIDGE_DONE_` and `round`.".to_owned(),
            ),
            true,
        );
        lane.transcript(Transcript::Finished);

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert!(lane.settled(&sim));
        let round = lane.open_round(&sim).unwrap();
        let screen = round.screen.unwrap_or_default();
        assert!(
            screen.contains("the full report"),
            "the report is the final message, not the scrollback: {screen}"
        );
        assert!(
            !screen.contains("Completion fragments"),
            "the echoed instruction line is stripped: {screen}"
        );
    }

    #[test]
    fn sim_a_finished_lane_whose_terminal_closed_is_rescued_from_the_transcript() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Silent,
            vec!["still working".to_owned(); 2],
        );
        lane.set_report(Some("the full markerless report".to_owned()), false);
        lane.transcript(Transcript::Finished);
        lane.poll(&sim);
        lane.backend.mark_gone();

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        assert!(
            sim.pending.pending_round(&lane.binding).unwrap().is_some(),
            "the rescued round keeps its checkpoint for the bridge"
        );
        let round = lane.open_round(&sim).unwrap();
        assert_eq!(
            round.screen.as_deref(),
            Some("the full markerless report"),
            "the rescued report is the final transcript message"
        );
    }

    #[test]
    fn sim_a_completed_lane_publishes_a_round_report_and_receipt() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec![FINAL_SCREEN.to_owned(); 4]);

        lane.run(&sim);

        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        let wake = &wakes[0];
        assert!(
            wake.find("Report: ").unwrap() < wake.find("Receipt: ").unwrap(),
            "the wake must name the report before the receipt: {wake:?}"
        );
        let report = wake_pointer(wake, "Report");
        let receipt = wake_pointer(wake, "Receipt");
        assert_eq!(
            report,
            super::evidence::report_path(
                sim.trace_dir(),
                &lane.binding.token(),
                "QOL_BRIDGE_DONE_round"
            )
        );
        assert_eq!(
            receipt,
            super::evidence::receipt_path(
                sim.trace_dir(),
                &lane.binding.token(),
                "QOL_BRIDGE_DONE_round"
            )
        );
        let stored = wake_receipt(wake);
        assert_eq!(stored["schema_version"], 1);
        assert_eq!(stored["session"], lane.binding.token());
        assert_eq!(stored["completion_marker"], "QOL_BRIDGE_DONE_round");
        assert_eq!(stored["markerless"], false);
        assert_eq!(stored["label"], serde_json::Value::Null);
        assert_eq!(stored["report"], report.display().to_string());
        let completed_at = stored["completed_at"].as_str().unwrap();
        assert!(chrono::DateTime::parse_from_rfc3339(completed_at).is_ok());
        let body = wake_report_body(wake);
        assert!(
            body.contains("Wrote the report to disk."),
            "the round report must carry the completion screen: {body:?}"
        );
        assert_eq!(std::fs::read_to_string(&report).unwrap(), body);
    }

    #[test]
    fn sim_a_markerless_completion_publishes_a_markerless_receipt() {
        let sim = SessionSim::new();
        let mut lane = sim
            .simple_lane("7", 100, vec!["idle".to_owned(); 4])
            .stall_after(Duration::from_millis(0));

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        let wake = &wakes[0];
        assert!(
            wake.contains("went idle for 15 minutes without printing its completion marker"),
            "markerless wording must not imply a marker was actually printed: {wake:?}"
        );
        let stored = wake_receipt(wake);
        assert_eq!(stored["markerless"], true);
        assert_eq!(stored["completion_marker"], "QOL_BRIDGE_DONE_round");
        assert!(wake_pointer(wake, "Report").is_file());
    }

    #[test]
    fn sim_a_silent_lane_publishes_a_receipt_without_waking() {
        let sim = SessionSim::new();
        let mut lane = sim.silent_lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Unsupported,
            vec![FINAL_SCREEN.to_owned(); 4],
        );

        lane.run(&sim);

        assert!(
            lane.wakes().is_empty(),
            "a silent lane must never type into the initiator: {:?}",
            lane.wakes()
        );
        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], false);
        let report = super::evidence::report_path(
            sim.trace_dir(),
            &lane.binding.token(),
            "QOL_BRIDGE_DONE_round",
        );
        let receipt = super::evidence::receipt_path(
            sim.trace_dir(),
            &lane.binding.token(),
            "QOL_BRIDGE_DONE_round",
        );
        let body = std::fs::read_to_string(&report).unwrap();
        assert!(
            body.contains("Wrote the report to disk."),
            "a silent completion must still persist its report"
        );
        let receipt_body = std::fs::read_to_string(&receipt).unwrap();
        let stored: serde_json::Value = serde_json::from_str(&receipt_body).unwrap();
        assert_eq!(stored["session"], lane.binding.token());
        assert_eq!(stored["completion_marker"], "QOL_BRIDGE_DONE_round");
        assert_eq!(stored["markerless"], false);
        assert_eq!(stored["report"], report.display().to_string());
    }

    #[test]
    fn sim_a_rescued_completion_publishes_its_own_receipt() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Silent,
            vec!["still working".to_owned(); 2],
        );
        lane.set_report(Some("the full markerless report".to_owned()), false);
        lane.transcript(Transcript::Finished);
        lane.poll(&sim);
        lane.backend.mark_gone();

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        let stored = wake_receipt(&wakes[0]);
        assert_eq!(stored["markerless"], true);
        assert_eq!(stored["session"], lane.binding.token());
        assert_eq!(stored["completion_marker"], "QOL_BRIDGE_DONE_round");
        assert_eq!(
            std::fs::read_to_string(wake_pointer(&wakes[0], "Report")).unwrap(),
            "the full markerless report"
        );
    }

    #[test]
    fn sim_a_grouped_member_publishes_no_round_receipt() {
        let sim = SessionSim::new();
        let group = "evidence-preservation";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        let mut lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("lane-b"),
            Transcript::Finished,
            vec!["report b\nQOL_BRIDGE_DONE_b".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        lane_b.set_report(Some("report b\nQOL_BRIDGE_DONE_b".to_owned()), true);

        lane_a.run(&sim);
        lane_b.run(&sim);

        let wakes = lane_b.wakes();
        assert_eq!(
            wakes.len(),
            1,
            "the grouped combined wake must stay unchanged: {wakes:?}"
        );
        assert!(
            wakes[0].contains("all 2 lanes finished"),
            "the combined wake still names the group: {:?}",
            wakes[0]
        );
        for (session, marker) in [
            (lane_a.binding.token(), "QOL_BRIDGE_DONE_a"),
            (lane_b.binding.token(), "QOL_BRIDGE_DONE_b"),
        ] {
            assert!(
                !super::evidence::round_dir(sim.trace_dir(), &session, marker).exists(),
                "a grouped member must publish no round receipt: {session}"
            );
        }
        let combined = sim.combined(group).expect("combined report written");
        assert!(combined.contains("report a") && combined.contains("report b"));
    }

    #[test]
    fn sim_a_report_publication_failure_still_delivers_an_inline_wake() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec![FINAL_SCREEN.to_owned(); 4]);
        let report = super::evidence::report_path(
            sim.trace_dir(),
            &lane.binding.token(),
            "QOL_BRIDGE_DONE_round",
        );
        let receipt = super::evidence::receipt_path(
            sim.trace_dir(),
            &lane.binding.token(),
            "QOL_BRIDGE_DONE_round",
        );
        std::fs::create_dir_all(&report).unwrap();

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["delivered"], true);
        let wakes = lane.wakes();
        assert_eq!(
            wakes.len(),
            1,
            "an ordinary wake must still reach the initiator: {wakes:?}"
        );
        assert!(
            wakes[0].contains("could not write the lane report file"),
            "the wake must name the report failure: {:?}",
            wakes[0]
        );
        assert!(!wakes[0].contains("Receipt:"));
        assert!(
            wakes[0].contains("Wrote the report to disk."),
            "the wake must fall back to the inline report: {:?}",
            wakes[0]
        );
        assert!(!receipt.exists(), "a failed report must publish no receipt");
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_receipt_publication_failure_keeps_the_report_pointer_and_warns() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec![FINAL_SCREEN.to_owned(); 4]);
        let receipt = super::evidence::receipt_path(
            sim.trace_dir(),
            &lane.binding.token(),
            "QOL_BRIDGE_DONE_round",
        );
        std::fs::create_dir_all(&receipt).unwrap();

        lane.run(&sim);

        let wakes = lane.wakes();
        assert_eq!(wakes.len(), 1, "wakes: {wakes:?}");
        assert!(
            wakes[0].contains("Warning: could not write the completion receipt"),
            "the wake must warn about the receipt failure: {:?}",
            wakes[0]
        );
        assert!(!wakes[0].contains("Receipt:"));
        let report = wake_pointer(&wakes[0], "Report");
        assert!(report.is_file());
        let body = std::fs::read_to_string(&report).unwrap();
        assert!(body.contains("Wrote the report to disk."));
        assert_eq!(lane.events()[0]["delivered"], true);
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_report_longer_than_the_viewport_is_captured_whole_from_the_transcript() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            false,
            None,
            None,
            Transcript::Silent,
            vec!["$ shell prompt".to_owned(); 2],
        );
        let body = (0..400)
            .map(|index| format!("report line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        lane.set_report(Some(format!("{body}\nQOL_BRIDGE_DONE_round")), true);
        lane.transcript(Transcript::Finished);

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        let round = lane.open_round(&sim).unwrap();
        let screen = round.screen.unwrap_or_default();
        assert!(
            screen.contains("report line 0\nreport line 1"),
            "the head of the report survives: {:?}",
            &screen[..screen.len().min(120)]
        );
        assert!(
            screen.contains("report line 399"),
            "the tail of the report survives"
        );
        assert!(
            !screen.contains("shell prompt"),
            "no scrollback leaks into the captured report: {:?}",
            &screen[..screen.len().min(120)]
        );
    }

    #[test]
    fn sim_the_marker_preempts_the_runtime_stall() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec![
                "still working".to_owned(),
                "still working".to_owned(),
                FINAL_SCREEN.to_owned(),
                FINAL_SCREEN.to_owned(),
            ],
        );

        lane.poll_times(&sim, 2);
        lane.set_report(Some("the report\nQOL_BRIDGE_DONE_round".to_owned()), true);
        lane.transcript(Transcript::Finished);
        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
    }

    #[test]
    fn sim_a_grouped_set_aggregates_when_one_member_mangles_its_marker() {
        let sim = SessionSim::new();
        let group = "mangled-marker-group";
        let expected = "QOL_BRIDGE_DONE_4aab033102f7a21f7322";
        let printed = "QOL_BRIDGE_DONE_4aab0331027f21a7322";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("panel-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        let mut lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("panel-b"),
            Transcript::Finished,
            vec!["report b\nQOL_BRIDGE_DONE_b".to_owned(); 4],
        );
        let mut lane_c = sim.lane(
            "9",
            300,
            expected,
            true,
            Some(group),
            Some("panel-audit"),
            Transcript::Finished,
            vec![format!("report c\n{printed}"); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        lane_b.set_report(Some("report b\nQOL_BRIDGE_DONE_b".to_owned()), true);
        lane_c.set_report(Some(format!("report c\n{printed}")), true);

        lane_a.run(&sim);
        lane_b.run(&sim);
        lane_c.run(&sim);

        let events = lane_c.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        let wakes = lane_c.wakes();
        assert_eq!(wakes.len(), 1, "one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("all 3 lanes finished"),
            "the combined wake must count every member: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(
            combined.contains("report c"),
            "the mangled-marker member must leave its fragment: {combined}"
        );
        assert!(
            !combined.contains(printed),
            "the token line is stripped from the captured report: {combined}"
        );
    }

    #[test]
    fn sim_a_lane_that_exits_after_showing_its_marker_still_completes() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec![FINAL_SCREEN.to_owned(); 2]);
        lane.poll(&sim);
        lane.backend.mark_gone();

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert!(lane.settled(&sim));
    }

    #[test]
    fn sim_a_lane_whose_transcript_records_a_provider_error_names_it_not_a_missing_marker() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["reading gpui source".to_owned(); 6],
        );
        lane.set_fault(Some("terminated".to_owned()));
        lane.transcript(Transcript::Finished);

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wake = lane.wakes().join("\n");
        assert!(
            wake.contains("stopped on a provider error (terminated)"),
            "the wake must name the transcript fault: {wake}"
        );
        assert!(
            !wake.contains("finished its turn without printing"),
            "a faulted lane must not read as a lane that forgot its marker: {wake}"
        );
    }

    #[test]
    fn sim_a_lane_that_dies_on_a_provider_error_reports_the_error_with_the_gone_wake() {
        let sim = SessionSim::new();
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            None,
            None,
            Transcript::Working,
            vec!["reading gpui source".to_owned(); 2],
        );
        lane.poll(&sim);
        lane.backend.mark_gone();
        lane.set_fault(Some("terminated".to_owned()));

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "gone");
        let wake = lane.wakes().join("\n");
        assert!(
            wake.contains("died mid-turn on a provider error (terminated)"),
            "a dead lane must say why it died: {wake}"
        );
    }

    #[test]
    fn sim_a_grouped_lane_that_dies_on_a_provider_error_names_it_in_the_fragment() {
        let sim = SessionSim::new();
        let group = "qm-recall-scout";
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_round",
            true,
            Some(group),
            Some("qm-ask-verdict"),
            Transcript::Working,
            vec!["grep plugins/memory".to_owned(); 2],
        );
        lane.poll(&sim);
        lane.backend.mark_gone();
        lane.set_fault(Some("terminated".to_owned()));

        lane.run(&sim);

        let combined = sim.combined(group).expect("the group combines one member");
        assert!(
            combined.contains("died mid-turn on a provider error (terminated)"),
            "the combined report must name the fault: {combined}"
        );
    }

    #[test]
    fn sim_a_lane_that_exits_without_a_marker_reports_gone() {
        let sim = SessionSim::new();
        let mut lane = sim.simple_lane("7", 100, vec!["idle".to_owned(); 2]);
        lane.poll(&sim);
        lane.backend.mark_gone();

        lane.run(&sim);

        let events = lane.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "gone");
        assert!(
            sim.pending.pending_round(&lane.binding).unwrap().is_none(),
            "a gone lane leaves no open checkpoint behind"
        );
    }

    #[test]
    fn sim_grouped_autoclose_lanes_assemble_every_member_into_one_combined_wake() {
        let sim = SessionSim::new();
        let group = "staleness-research";
        let markers = [
            "QOL_BRIDGE_DONE_a",
            "QOL_BRIDGE_DONE_b",
            "QOL_BRIDGE_DONE_c",
        ];
        let labels = ["research-a", "research-b", "research-c"];
        let mut lanes = Vec::new();
        for (index, (marker, label)) in markers.iter().zip(labels).enumerate() {
            let native = format!("{}", 7 + index);
            let screen = format!("report {label}\n{marker}");
            let lane = sim.lane(
                &native,
                100 + index as i32,
                marker,
                true,
                Some(group),
                Some(label),
                Transcript::Finished,
                vec![screen.clone(); 4],
            );
            lane.set_report(Some(screen), true);
            lanes.push(lane);
        }

        for lane in lanes.iter_mut().take(2) {
            lane.run(&sim);
            assert!(
                lane.events().is_empty(),
                "an early grouped member must stay silent: {:?}",
                lane.events()
            );
            assert!(lane.wakes().is_empty());
            assert_eq!(lane.closed(), 1, "each finished grouped lane still closes");
            assert!(
                sim.combined(group).is_none(),
                "the combined file waits for every member"
            );
        }

        lanes[2].run(&sim);

        let events = lanes[2].events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        let wakes = lanes[2].wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("all 3 lanes finished"),
            "the combined wake counts every member: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        for label in labels {
            assert!(
                combined.contains(&format!("report {label}")),
                "the combined report must carry {label}: {combined}"
            );
        }
        assert_eq!(
            combined.matches("## v1:fake:").count(),
            3,
            "every member gets a section: {combined}"
        );
    }

    #[test]
    fn sim_a_grouped_lane_that_dies_unreported_still_lets_the_group_finish() {
        let sim = SessionSim::new();
        let group = "research";
        let mut alive = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("research-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        alive.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let mut dead = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("research-b"),
            Transcript::Working,
            vec!["still thinking".to_owned(); 4],
        );

        alive.run(&sim);
        assert!(alive.events().is_empty());
        assert!(sim.combined(group).is_none());

        dead.poll(&sim);
        dead.backend.mark_gone();
        dead.run(&sim);

        let events = dead.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(
            events[0]["event"], "completed_markerless",
            "the group closes on a lane that never printed a marker"
        );
        let wakes = dead.wakes();
        assert_eq!(wakes.len(), 1, "one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("(did not complete)"),
            "the dead lane is named as unfinished: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(combined.contains("report a"));
        assert!(
            combined.contains("exited before it reported a completion marker"),
            "the dead lane leaves a receipt in the combined report: {combined}"
        );
    }

    #[test]
    fn sim_grouped_siblings_close_while_a_member_is_still_open() {
        let sim = SessionSim::new();
        let group = "sibling-still-open";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let mut lane_b = sim
            .lane(
                "8",
                200,
                "QOL_BRIDGE_DONE_b",
                true,
                Some(group),
                Some("lane-b"),
                Transcript::Working,
                vec!["still working".to_owned(); 4],
            )
            .stall_after(Duration::from_secs(3600));

        lane_a.run(&sim);

        assert_eq!(
            lane_a.closed(),
            1,
            "a finished grouped member still closes its terminal"
        );
        assert!(
            lane_a.events().is_empty(),
            "an early grouped member must stay silent: {:?}",
            lane_a.events()
        );
        assert!(
            lane_a.wakes().is_empty(),
            "an early grouped member must not wake the initiator"
        );
        let fragment = settling_round_dir(sim.trace_dir(), group).join(format!(
            "lane-a_{}.txt",
            super::sanitize_token(&lane_a.binding.token())
        ));
        assert!(
            fragment.exists(),
            "a finished grouped member must leave its fragment"
        );
        assert!(
            !combined_report_path(sim.trace_dir(), group).exists(),
            "the combined file must wait for the still-open member"
        );

        lane_b.poll_times(&sim, 2);
        let open = lane_b
            .open_round(&sim)
            .expect("the still-open member keeps its round");
        assert!(
            !open.completed,
            "the still-working member must keep its round open"
        );
    }

    #[test]
    fn sim_a_stalled_grouped_member_settles_the_group_with_it_reported() {
        let sim = SessionSim::new();
        let group = "stalled-sibling";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let mut lane_b = sim
            .lane(
                "8",
                200,
                "QOL_BRIDGE_DONE_b",
                true,
                Some(group),
                Some("lane-b"),
                Transcript::Working,
                vec!["still working".to_owned(); 4],
            )
            .stall_after(Duration::ZERO);

        lane_a.run(&sim);
        assert!(lane_a.events().is_empty());
        assert!(sim.combined(group).is_none());

        lane_b.run(&sim);

        let wakes = lane_b.wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("stalled without a completion marker"),
            "the stalled member must be named honestly: {:?}",
            wakes[0]
        );
        assert!(
            !wakes[0].contains("all 2 lanes finished"),
            "a settled group must not claim every lane finished: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(
            combined.contains("report a"),
            "the combined report must carry the completed member: {combined}"
        );
    }

    #[test]
    fn sim_a_grouped_member_that_finishes_without_a_marker_settles_the_group() {
        let sim = SessionSim::new();
        let group = "markerless-sibling";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let mut lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("lane-b"),
            Transcript::Finished,
            vec!["report b without a marker".to_owned(); 8],
        );
        lane_b.set_report(Some("report b without a marker".to_owned()), false);
        lane_b.set_transcript_runtime(CliRuntimeState::Ready);

        lane_a.run(&sim);
        assert!(lane_a.events().is_empty());
        assert!(sim.combined(group).is_none());

        lane_b.run(&sim);

        let events = lane_b.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed_markerless");
        let wakes = lane_b.wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("finished without a completion marker"),
            "the markerless member must be named honestly: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(
            combined.contains("report b without a marker"),
            "the combined report must carry the markerless member report: {combined}"
        );
    }

    #[test]
    fn sim_a_grouped_wake_is_delivered_only_once() {
        let sim = SessionSim::new();
        let group = "research";
        let mut lane = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            false,
            Some(group),
            Some("research-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 8],
        );
        lane.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);

        lane.run(&sim);
        assert_eq!(lane.wakes().len(), 1);

        let mut again = WatchedRound::new(
            sim.pending
                .pending_round(&lane.binding)
                .unwrap()
                .expect("the round stays open without autoclose"),
            sim.clock.now(),
        )
        .unwrap();
        again.marker_seen = true;
        let mut out = Vec::new();
        poll_round(
            &lane.terminals,
            &lane.interpreter,
            &sim.pending,
            &sim.ledger,
            &sim.locks,
            &mut again,
            &mut out,
            &mut std::io::sink(),
            sim.trace_dir(),
            fast_config(Duration::from_secs(3600)),
            &sim.clock,
        )
        .unwrap();

        assert_eq!(
            lane.wakes().len(),
            1,
            "a second pass must never repeat the combined wake"
        );
    }

    #[test]
    fn sim_a_discarded_grouped_member_settles_the_group_with_its_reason() {
        let sim = SessionSim::new();
        let group = "discarded-member";
        let reason = "_(no report: the lane was closed with a discarded round)_";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("lane-b"),
            Transcript::Working,
            vec!["still thinking".to_owned(); 2],
        );

        lane_a.run(&sim);
        assert!(lane_a.events().is_empty());
        assert!(sim.combined(group).is_none());

        let round = sim.pending.pending_round(&lane_b.binding).unwrap().unwrap();
        sim.pending.discard(&lane_b.binding).unwrap();
        settle_orphaned_group_round(
            &lane_b.terminals,
            &sim.pending,
            sim.trace_dir(),
            &round,
            reason,
        )
        .unwrap();

        let member = settling_round_dir(sim.trace_dir(), group)
            .join("members")
            .join(format!("{}.json", sanitize_token(&lane_b.binding.token())));
        let recorded = std::fs::read_to_string(&member).unwrap();
        assert!(
            recorded.contains("\"outcome\":\"discarded\""),
            "a discarded member must record a terminal outcome: {recorded}"
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(
            combined.contains("report a"),
            "the combined report must carry the completed member: {combined}"
        );
        assert!(
            combined.contains(reason),
            "the combined report must name the discarded reason: {combined}"
        );
        let wakes = lane_b.wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("closed with a discarded round"),
            "the wake must name the discarded member honestly: {:?}",
            wakes[0]
        );

        let delivered = maybe_deliver_group_combined(
            &sim.pending,
            &lane_b.terminals,
            sim.trace_dir(),
            group,
            &lane_b.binding.token(),
            &round.driver,
            false,
            &sim.clock,
        )
        .unwrap();
        assert!(
            delivered.is_none(),
            "the claim must refuse a second delivery"
        );
        assert_eq!(
            lane_b.wakes().len(),
            1,
            "a discarded member must never produce a duplicate wake"
        );
    }

    #[test]
    fn sim_a_live_grouped_member_still_blocks_until_it_settles() {
        let sim = SessionSim::new();
        let group = "discarded-then-live";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        let lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("lane-b"),
            Transcript::Working,
            vec!["still thinking".to_owned(); 2],
        );
        let mut lane_c = sim.lane(
            "9",
            300,
            "QOL_BRIDGE_DONE_c",
            true,
            Some(group),
            Some("lane-c"),
            Transcript::Finished,
            vec!["report c\nQOL_BRIDGE_DONE_c".to_owned(); 4],
        );
        lane_c.set_report(Some("report c\nQOL_BRIDGE_DONE_c".to_owned()), true);

        lane_a.run(&sim);
        let round = sim.pending.pending_round(&lane_b.binding).unwrap().unwrap();
        sim.pending.discard(&lane_b.binding).unwrap();
        settle_orphaned_group_round(
            &lane_b.terminals,
            &sim.pending,
            sim.trace_dir(),
            &round,
            "_(no report: the lane was closed with a discarded round)_",
        )
        .unwrap();

        assert!(
            sim.combined(group).is_none(),
            "a live unfinished member must still block the settled group"
        );
        assert!(
            lane_b.wakes().is_empty(),
            "no wake may reach the initiator while a member is unfinished"
        );

        lane_c.run(&sim);

        let wakes = lane_c.wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("closed with a discarded round"),
            "the wake must keep the discarded member's outcome: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        for fragment in ["report a", "report c"] {
            assert!(
                combined.contains(fragment),
                "the combined report must carry {fragment}: {combined}"
            );
        }
        assert_eq!(
            combined.matches("## v1:fake:").count(),
            3,
            "every expected member gets a section: {combined}"
        );
    }

    #[test]
    fn sim_every_round_on_the_same_group_delivers_its_own_combined_wake() {
        let sim = SessionSim::new();
        let group = "set-2-respawn";
        for round in 1..=3u32 {
            let marker_a = format!("QOL_BRIDGE_DONE_a{round}");
            let marker_b = format!("QOL_BRIDGE_DONE_b{round}");
            let report_a = format!("report a round {round}\n{marker_a}");
            let report_b = format!("report b round {round}\n{marker_b}");
            let mut lane_a = sim.lane(
                &format!("7{round}"),
                100 + round as i32,
                &marker_a,
                true,
                Some(group),
                Some("lane-a"),
                Transcript::Finished,
                vec![report_a.clone(); 4],
            );
            let mut lane_b = sim.lane(
                &format!("8{round}"),
                200 + round as i32,
                &marker_b,
                true,
                Some(group),
                Some("lane-b"),
                Transcript::Finished,
                vec![report_b.clone(); 4],
            );
            lane_a.set_report(Some(report_a), true);
            lane_b.set_report(Some(report_b), true);

            lane_a.run(&sim);
            lane_b.run(&sim);

            assert!(
                lane_a.wakes().is_empty(),
                "round {round}: the first member must not wake on its own: {:?}",
                lane_a.wakes()
            );
            let wakes = lane_b.wakes();
            assert_eq!(
                wakes.len(),
                1,
                "round {round}: the last member must deliver exactly one combined wake: {wakes:?}"
            );
            assert!(
                wakes[0].contains("all 2 lanes finished"),
                "round {round}: the combined wake counts this round's lanes: {:?}",
                wakes[0]
            );
            let combined = sim
                .combined(group)
                .unwrap_or_else(|| panic!("round {round} must write its own combined report"));
            assert!(
                combined.contains(&format!("report a round {round}"))
                    && combined.contains(&format!("report b round {round}")),
                "round {round}: the combined report holds both lanes: {combined}"
            );
            for earlier in 1..round {
                assert!(
                    !combined.contains(&format!("report a round {earlier}")),
                    "round {round} must not re-report round {earlier}: {combined}"
                );
            }
        }
    }

    #[test]
    fn sim_a_grouped_lane_keeps_its_checkpoint_when_the_combined_wake_fails() {
        let sim = SessionSim::new();
        let group = "undeliverable-set";
        let mut lane_a = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_a",
            true,
            Some(group),
            Some("lane-a"),
            Transcript::Finished,
            vec!["report a\nQOL_BRIDGE_DONE_a".to_owned(); 4],
        );
        let mut lane_b = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_b",
            true,
            Some(group),
            Some("lane-b"),
            Transcript::Finished,
            vec!["report b\nQOL_BRIDGE_DONE_b".to_owned(); 4],
        );
        lane_a.set_report(Some("report a\nQOL_BRIDGE_DONE_a".to_owned()), true);
        lane_b.set_report(Some("report b\nQOL_BRIDGE_DONE_b".to_owned()), true);
        lane_b.backend.fail_sending();

        lane_a.run(&sim);
        lane_b.run(&sim);

        let events = lane_b.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["delivered"], false);
        assert_eq!(
            lane_b.closed(),
            0,
            "an undelivered combined wake must not close the lane terminal"
        );
        assert!(
            lane_b.open_round(&sim).is_some(),
            "the checkpoint survives so `qol sessions next` can still surface the round"
        );
        assert!(
            settling_round_dir(sim.trace_dir(), group)
                .join(COMBINED_CLAIM)
                .exists(),
            "the round stays claimed so the next round on this group aggregates on its own"
        );
    }

    #[test]
    fn external_id_capture_attempts_are_bounded_per_round() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let ledger = ledger(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_never",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["idle".to_owned(); 40]);
        let (terminals, _) = harness(backend);
        let interpreter = CliSessionInterpreter::system();
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        for poll in 0..10 {
            let result = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks(&root),
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(
                result.keep,
                "the open round must keep polling (poll {poll})"
            );
        }
        assert!(
            !round.external_id_captured,
            "a session without a spawn identity never captures"
        );
        assert_eq!(
            round.external_id_attempts, EXTERNAL_ID_MAX_ATTEMPTS,
            "capture retries must stop after the attempt budget even though the round keeps polling"
        );
    }

    #[test]
    fn an_empty_heuristic_transcript_list_completes_from_the_marker_pinned_transcript() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_a",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        let transcript =
            encoded_dir.join("2026-08-29T11-06-48-266Z_01a04d33-624a-732a-aff8-4ec4b90ffd45.jsonl");
        std::fs::write(&transcript, user_message_line("task QOL_BRIDGE_DONE_pin_a")).unwrap();
        let transcript_file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        transcript_file.set_modified(SystemTime::now()).unwrap();
        let tool = PinProbeTool::new();
        tool.set_report("the pinned transcript body");
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["idle".to_owned()]);
        let (terminals, _) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        with_session_dir_override(session_dir.path(), || {
            let mut attempts = 0;
            loop {
                let result = poll_round(
                    &terminals,
                    &interpreter,
                    &pending,
                    &ledger,
                    &locks,
                    &mut round,
                    &mut out,
                    &mut std::io::sink(),
                    root.path(),
                    fast_config(Duration::from_secs(3600)),
                    &clock,
                )
                .unwrap();
                attempts += 1;
                if !result.keep {
                    break;
                }
                assert!(
                    attempts < 10,
                    "round did not complete within the poll budget"
                );
            }
        });

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["screen"], "the pinned transcript body");
        assert!(round.transcript_pinned);
        let stored = pending.pending_round(&binding).unwrap().unwrap();
        assert_eq!(stored.transcript_paths, vec![transcript]);
    }

    #[test]
    fn a_checkpointed_transcript_pin_survives_a_watcher_restart_without_rederiving() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_b",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let recorded = std::path::PathBuf::from("recorded-transcript.jsonl");
        pending
            .record_transcript_paths(&binding, std::slice::from_ref(&recorded))
            .unwrap();
        let tool = PinProbeTool::new();
        tool.set_report("the recorded path report");
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["idle".to_owned()]);
        let (terminals, _) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        assert!(
            !round.transcript_pinned,
            "recorded paths are a hint list, never a pin"
        );
        assert_eq!(round.transcript_paths, vec![recorded.clone()]);
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        let mut attempts = 0;
        loop {
            let result = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            attempts += 1;
            if !result.keep {
                break;
            }
            assert!(
                attempts < 10,
                "round did not complete within the poll budget"
            );
        }

        assert_eq!(
            tool.resolver_calls.load(Ordering::SeqCst),
            1,
            "an unpinned restart calls the heuristic resolver once before completing"
        );
        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["screen"], "the recorded path report");
        let stored = pending.pending_round(&binding).unwrap().unwrap();
        assert_eq!(stored.transcript_paths, vec![recorded]);
    }

    #[test]
    fn a_resumed_lane_transcript_outside_the_start_window_still_completes() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_c",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        let transcript =
            encoded_dir.join("2020-01-01T00-00-00-000Z_01a04d33-624a-732a-aff8-4ec4b90ffd45.jsonl");
        std::fs::write(&transcript, user_message_line("task QOL_BRIDGE_DONE_pin_c")).unwrap();
        let transcript_file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        transcript_file.set_modified(SystemTime::now()).unwrap();
        let tool = PinProbeTool::new();
        tool.set_report("the resumed lane's report");
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["working".to_owned(); 3]);
        let (terminals, _) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        with_session_dir_override(session_dir.path(), || {
            let mut attempts = 0;
            loop {
                let result = poll_round(
                    &terminals,
                    &interpreter,
                    &pending,
                    &ledger,
                    &locks,
                    &mut round,
                    &mut out,
                    &mut std::io::sink(),
                    root.path(),
                    fast_config(Duration::from_secs(3600)),
                    &clock,
                )
                .unwrap();
                attempts += 1;
                if !result.keep {
                    break;
                }
                assert!(
                    attempts < 10,
                    "round did not complete within the poll budget"
                );
            }
        });

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        assert_eq!(events[0]["screen"], "the resumed lane's report");
        let stored = pending.pending_round(&binding).unwrap().unwrap();
        assert_eq!(stored.transcript_paths, vec![transcript]);
    }

    #[test]
    fn a_screen_marker_does_not_complete_until_the_transcript_carries_it() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_d",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        let transcript =
            encoded_dir.join("2026-08-29T11-06-48-266Z_01a04d33-624a-732a-aff8-4ec4b90ffd45.jsonl");
        std::fs::write(&transcript, "the transcript is still running\n").unwrap();
        let transcript_file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        transcript_file.set_modified(SystemTime::now()).unwrap();
        let tool = PinProbeTool::new();
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(
            facts("7", 100),
            vec!["done\nQOL_BRIDGE_DONE_pin_d".to_owned(); 3],
        );
        let (terminals, _) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        with_session_dir_override(session_dir.path(), || {
            let first = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(first.keep);
            assert!(
                out.is_empty(),
                "a screen marker without a transcript carrying it must not complete: {out:?}"
            );
            assert!(!round.transcript_pinned);
            std::fs::write(&transcript, user_message_line("task QOL_BRIDGE_DONE_pin_d")).unwrap();
            let transcript_file = std::fs::File::options()
                .write(true)
                .open(&transcript)
                .unwrap();
            transcript_file.set_modified(SystemTime::now()).unwrap();
            let second = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(second.keep);
            assert!(
                out.is_empty(),
                "the first transcript sighting only arms the confirmation"
            );
            let third = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(!third.keep);
        });

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(events[0]["event"], "completed");
        let stored = pending.pending_round(&binding).unwrap().unwrap();
        assert!(stored.completed);
        assert_eq!(stored.transcript_paths, vec![transcript]);
    }

    #[test]
    fn a_lane_that_exits_after_its_marker_is_rescued_from_the_pinned_transcript() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_e",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        let transcript =
            encoded_dir.join("2026-08-29T11-06-48-266Z_01a04d33-624a-732a-aff8-4ec4b90ffd45.jsonl");
        std::fs::write(&transcript, user_message_line("task QOL_BRIDGE_DONE_pin_e")).unwrap();
        let transcript_file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        transcript_file.set_modified(SystemTime::now()).unwrap();
        let tool = PinProbeTool::new();
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["working".to_owned(); 4]);
        let (terminals, backend) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        with_session_dir_override(session_dir.path(), || {
            let first = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(first.keep);
            tool.set_report("the exit rescue report");
            backend.mark_gone();
            let second = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(!second.keep);
        });

        let events = lines(&out);
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert_eq!(
            events[0]["event"], "completed",
            "a pinned transcript must rescue an exited lane instead of reporting it gone"
        );
        let stored = pending.pending_round(&binding).unwrap().unwrap();
        assert!(stored.completed);
        assert_eq!(
            stored.screen.as_deref().map(str::trim_end),
            Some("the exit rescue report")
        );
        assert_eq!(stored.transcript_paths, vec![transcript]);
    }

    #[test]
    fn a_pin_whose_ownership_was_proven_and_then_lost_unpins_and_re_resolves() {
        let clock = sim_clock();
        let root = tempfile::TempDir::new().unwrap();
        let pending = store(&root);
        let binding: SessionBinding = "v1:fake:7:100".parse().unwrap();
        pending
            .start(
                &binding,
                "QOL_BRIDGE_DONE_pin_f",
                "v1:fake:8:800",
                false,
                None,
            )
            .unwrap();
        let session_dir = tempfile::TempDir::new().unwrap();
        let encoded_dir = session_dir.path().join("--work--");
        std::fs::create_dir_all(&encoded_dir).unwrap();
        let transcript =
            encoded_dir.join("2026-08-29T11-06-48-266Z_01a04d33-624a-732a-aff8-4ec4b90ffd45.jsonl");
        std::fs::write(&transcript, user_message_line("task QOL_BRIDGE_DONE_pin_f")).unwrap();
        let transcript_file = std::fs::File::options()
            .write(true)
            .open(&transcript)
            .unwrap();
        transcript_file.set_modified(SystemTime::now()).unwrap();
        let tool = FakeTool::new(Transcript::Working);
        tool.set_transcript_runtime(CliRuntimeState::Working);
        let interpreter = CliSessionInterpreter::from_strategies([
            Arc::clone(&tool) as Arc<dyn qol_terminal_sessions::cli::CliSessionStrategy>
        ])
        .unwrap();
        let backend = FakeBackend::new(facts("7", 100), vec!["working".to_owned(); 4]);
        let (terminals, _) = harness(backend);
        let mut round = WatchedRound::new(
            pending.pending_round(&binding).unwrap().unwrap(),
            clock.now(),
        )
        .unwrap();
        let mut out = Vec::new();
        let ledger = ledger(&root);
        let locks = locks(&root);
        with_session_dir_override(session_dir.path(), || {
            let first = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(first.keep);
            assert!(
                round.transcript_pinned && round.transcript_owned_seen,
                "premise: the first poll pinned the transcript and proved ownership"
            );
            tool.clear_transcript_runtime();
            let second = poll_round(
                &terminals,
                &interpreter,
                &pending,
                &ledger,
                &locks,
                &mut round,
                &mut out,
                &mut std::io::sink(),
                root.path(),
                fast_config(Duration::from_secs(3600)),
                &clock,
            )
            .unwrap();
            assert!(second.keep);
            assert!(
                !round.transcript_pinned && round.transcript_paths.is_empty(),
                "a pin whose ownership was proven and then lost must unpin"
            );
        });
    }

    #[test]
    fn sim_a_grouped_set_with_one_completion_and_one_gone_delivers_one_combined_wake() {
        let sim = SessionSim::new();
        let group = "mixed-outcome-set";
        let mut done = sim.lane(
            "7",
            100,
            "QOL_BRIDGE_DONE_done",
            true,
            Some(group),
            Some("done-lane"),
            Transcript::Finished,
            vec!["report done\nQOL_BRIDGE_DONE_done".to_owned(); 4],
        );
        done.set_report(Some("report done\nQOL_BRIDGE_DONE_done".to_owned()), true);
        let mut dead = sim.lane(
            "8",
            200,
            "QOL_BRIDGE_DONE_dead",
            true,
            Some(group),
            Some("dead-lane"),
            Transcript::Unsupported,
            vec!["still working".to_owned(); 2],
        );

        done.run(&sim);
        assert!(done.events().is_empty());
        assert!(done.wakes().is_empty());
        dead.poll(&sim);
        dead.backend.mark_gone();
        dead.run(&sim);

        let events = dead.events();
        assert_eq!(events.len(), 1, "events: {events:?}");
        let wakes = dead.wakes();
        assert_eq!(wakes.len(), 1, "exactly one combined wake: {wakes:?}");
        assert!(
            wakes[0].contains("- v1:fake:7:100 (completed)"),
            "the completed member must keep its outcome: {:?}",
            wakes[0]
        );
        assert!(
            wakes[0].contains("- v1:fake:8:200 (did not complete)"),
            "the gone member must be named as unfinished: {:?}",
            wakes[0]
        );
        let combined = sim.combined(group).expect("combined report written");
        assert!(combined.contains("report done"));
        assert!(
            combined.contains("exited before it reported a completion marker"),
            "the gone member leaves a receipt in the combined report: {combined}"
        );
    }
}
