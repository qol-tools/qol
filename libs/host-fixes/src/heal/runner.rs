use super::{
    blocker, Budget, Detection, Evidence, Heal, HealRecord, Outcome, Placement, RepairDecision,
    Reporter, Reversible, SkipReason, Subject, Tier, Trigger,
};
use crate::residency::HostResidency;
use qol_host_session::{RestoreReport, SessionStore};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    pub cooldown: Duration,
    pub max_attempts: u32,
}

impl Policy {
    pub const fn once() -> Self {
        Self {
            cooldown: Duration::ZERO,
            max_attempts: 1,
        }
    }
}

pub struct Runner {
    policy: Policy,
    store: Option<SessionStore>,
    budgets: HashMap<&'static str, Budget>,
    reporter: Option<Arc<dyn Reporter>>,
}

struct LiveResidency<'a> {
    read: &'a dyn Fn() -> HostResidency,
    value: Option<HostResidency>,
}

impl LiveResidency<'_> {
    fn get(&mut self) -> HostResidency {
        *self.value.get_or_insert_with(|| (self.read)())
    }
}

impl Runner {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            store: None,
            budgets: HashMap::new(),
            reporter: blocker::reporter(),
        }
    }

    #[cfg(test)]
    pub(super) fn reporting_to(mut self, reporter: Arc<dyn Reporter>) -> Self {
        self.reporter = Some(reporter);
        self
    }

    pub fn with_store(mut self, store: SessionStore) -> Self {
        self.store = Some(store);
        self
    }

    pub fn run(&mut self, heal: &dyn Heal, why: &Trigger) -> Vec<HealRecord> {
        self.run_with(heal, why, Instant::now(), &HostResidency::current)
    }

    pub fn run_detailed(&mut self, heal: &dyn Heal, why: &Trigger) -> Vec<(HealRecord, String)> {
        let entries = self.entries_with(heal, why, Instant::now(), &HostResidency::current);
        log_entries(&entries);
        entries
    }

    pub fn recover(&self, heals: &[&dyn Heal]) -> RestoreReport {
        self.recover_as(heals, HostResidency::current())
    }

    pub fn release(&self, heals: &[&dyn Heal]) -> RestoreReport {
        self.release_as(heals, HostResidency::current())
    }

    pub(super) fn recover_as(
        &self,
        heals: &[&dyn Heal],
        residency: HostResidency,
    ) -> RestoreReport {
        self.drain(heals, residency, |mutation, store, residency| {
            mutation.recover(store, residency)
        })
    }

    pub(super) fn release_as(
        &self,
        heals: &[&dyn Heal],
        residency: HostResidency,
    ) -> RestoreReport {
        self.drain(heals, residency, |mutation, store, residency| {
            mutation.release_session(store, residency)
        })
    }

    fn drain(
        &self,
        heals: &[&dyn Heal],
        residency: HostResidency,
        restore: impl Fn(&dyn Reversible, &SessionStore, HostResidency) -> RestoreReport,
    ) -> RestoreReport {
        let mut total = RestoreReport::default();
        let Some(store) = self.store.as_ref() else {
            return total;
        };
        for heal in heals {
            let Some(mutation) = heal.reversible() else {
                continue;
            };
            let report = restore(mutation, store, residency);
            total.restored += report.restored;
            total.nothing_to_restore += report.nothing_to_restore;
            total.failed += report.failed;
            total.unreadable += report.unreadable;
        }
        total
    }

    pub(super) fn run_with(
        &mut self,
        heal: &dyn Heal,
        why: &Trigger,
        now: Instant,
        read_residency: &dyn Fn() -> HostResidency,
    ) -> Vec<HealRecord> {
        emit(self.entries_with(heal, why, now, read_residency))
    }

    fn entries_with(
        &mut self,
        heal: &dyn Heal,
        why: &Trigger,
        now: Instant,
        read_residency: &dyn Fn() -> HostResidency,
    ) -> Vec<Entry> {
        if !heal.triggers().contains(why) {
            return vec![entry(
                heal,
                Outcome::Skipped(SkipReason::Trigger),
                String::new(),
            )];
        }
        let evidence = match heal.detect(why) {
            Detection::Broken(evidence) => evidence,
            Detection::Healthy | Detection::NotApplicable => {
                if let Some(reporter) = self.reporter.as_ref() {
                    reporter.cleared(heal.id());
                }
                return Vec::new();
            }
        };
        let mut residency = LiveResidency {
            read: read_residency,
            value: None,
        };
        let mut records = Vec::new();
        records.extend(self.attempt(heal, &evidence, now, &mut residency));
        records.extend(escalation(heal, &evidence));
        self.report(heal, &evidence, &records);
        records
    }

    fn report(&self, heal: &dyn Heal, evidence: &Evidence, entries: &[Entry]) {
        let Some(reporter) = self.reporter.as_ref() else {
            return;
        };
        for (record, detail) in entries {
            reporter.recorded(record, detail);
        }
        if entries.is_empty() {
            return;
        }
        if entries
            .iter()
            .all(|(record, _)| record.outcome == Outcome::Healed)
        {
            reporter.cleared(heal.id());
        } else {
            reporter.blocked(heal.blocker(evidence));
        }
    }

    fn attempt(
        &mut self,
        heal: &dyn Heal,
        evidence: &Evidence,
        now: Instant,
        residency: &mut LiveResidency<'_>,
    ) -> Option<Entry> {
        if heal.tier() == Tier::NeedsUser || evidence.repairable.is_empty() {
            return None;
        }
        let skipped = |reason| Some(entry(heal, Outcome::Skipped(reason), String::new()));
        let placement = heal.residency();
        if placement != Placement::Anywhere && !placement.permits(residency.get()) {
            return skipped(SkipReason::Residency);
        }
        let budget = self.budgets.entry(heal.id()).or_default();
        let decision = budget.decide(now, self.policy.cooldown, self.policy.max_attempts);
        if decision != RepairDecision::Repair {
            return skipped(SkipReason::Budget(decision));
        }
        if let Err(reason) = self.claim(heal, residency) {
            return skipped(reason);
        }
        self.budgets.entry(heal.id()).or_default().attempted(now);
        match heal.repair(evidence) {
            Ok(repaired) => Some(entry(
                heal,
                Outcome::Healed,
                format!(
                    "repaired {} subject(s): {}",
                    repaired.subjects,
                    labels(&evidence.repairable)
                ),
            )),
            Err(error) => Some(entry(heal, Outcome::Failed, format!("{error:#}"))),
        }
    }

    fn claim(&self, heal: &dyn Heal, residency: &mut LiveResidency<'_>) -> Result<(), SkipReason> {
        if heal.tier() != Tier::Reversible {
            return Ok(());
        }
        let Some(mutation) = heal.reversible() else {
            return Err(SkipReason::Tier);
        };
        let captured = match self.store.as_ref() {
            Some(store) => mutation.claim(store),
            None => Err(anyhow::anyhow!("no session store to capture into")),
        };
        let Err(error) = captured else {
            return Ok(());
        };
        if !residency.get().is_resident() {
            log::warn!(
                "heal {} refused on a portable host: capture failed: {error:#}",
                heal.id()
            );
            return Err(SkipReason::Capture);
        }
        log::warn!(
            "heal {} continues on a resident host without a capture: {error:#}",
            heal.id()
        );
        Ok(())
    }
}

type Entry = (HealRecord, String);

fn entry(heal: &dyn Heal, outcome: Outcome, detail: String) -> Entry {
    let record = HealRecord {
        id: heal.id(),
        context: heal.context(),
        tier: heal.tier(),
        outcome,
        mutation: heal.reversible().map(|mutation| mutation.mutation_id()),
    };
    (record, detail)
}

fn labels<'a>(subjects: impl IntoIterator<Item = &'a Subject>) -> String {
    subjects
        .into_iter()
        .map(|subject| subject.label.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn escalation(heal: &dyn Heal, evidence: &Evidence) -> Option<Entry> {
    let subjects: Vec<&Subject> = match heal.tier() {
        Tier::NeedsUser => evidence
            .repairable
            .iter()
            .chain(&evidence.unrepairable)
            .collect(),
        Tier::Automatic | Tier::Reversible => evidence.unrepairable.iter().collect(),
    };
    if subjects.is_empty() {
        return None;
    }
    let labels = labels(subjects.iter().copied());
    let detail = if evidence.reason.is_empty() {
        format!("{} need the user: {labels}", subjects.len())
    } else {
        format!(
            "{} need the user: {labels} ({})",
            subjects.len(),
            evidence.reason
        )
    };
    Some(entry(heal, Outcome::NeedsUser, detail))
}

fn log_entries(entries: &[Entry]) {
    for (record, detail) in entries {
        record.log(detail);
    }
}

fn emit(entries: Vec<Entry>) -> Vec<HealRecord> {
    log_entries(&entries);
    entries.into_iter().map(|(record, _)| record).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heal::fixtures::{Scripted, MUTATION_ID, OWNER, STARTUP_AND_HOTKEYS};
    use qol_runtime::protocol::RuntimeEventKind;
    use std::sync::Mutex;

    const COOLDOWN: Duration = Duration::from_secs(60);

    const POLICY: Policy = Policy {
        cooldown: COOLDOWN,
        max_attempts: 3,
    };

    fn portable() -> HostResidency {
        HostResidency::Portable
    }

    fn resident() -> HostResidency {
        HostResidency::Resident
    }

    fn host(is_resident: bool) -> HostResidency {
        if is_resident {
            resident()
        } else {
            portable()
        }
    }

    fn subject(id: u32) -> Subject {
        Subject::new(id, format!("key{id}"))
    }

    fn broken(repairable: &[u32], unrepairable: &[u32]) -> Detection {
        Detection::Broken(
            Evidence::new(
                repairable.iter().copied().map(subject).collect(),
                unrepairable.iter().copied().map(subject).collect(),
            )
            .because("no such device"),
        )
    }

    fn outcomes(records: &[HealRecord]) -> Vec<Outcome> {
        records.iter().map(|record| record.outcome).collect()
    }

    fn run_once(heal: &Scripted, is_resident: bool) -> Vec<HealRecord> {
        Runner::new(POLICY).run_with(heal, &Trigger::Startup, Instant::now(), &|| {
            host(is_resident)
        })
    }

    #[test]
    fn a_run_reports_the_outcome_each_detection_leads_to() {
        let skipped = |reason| vec![Outcome::Skipped(reason)];
        let reversible_portable =
            Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(true);
        let mut resident_only = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        resident_only.placement = Placement::ResidentOnly;
        let mut failing = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        failing.repair_fails = true;
        let mut unlisted = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        unlisted.triggers = &[Trigger::Marked];
        let cases = vec![
            (
                "healthy",
                Scripted::new(Tier::Automatic, Detection::Healthy),
                false,
                vec![],
                0,
            ),
            (
                "not applicable",
                Scripted::new(Tier::Automatic, Detection::NotApplicable),
                false,
                vec![],
                0,
            ),
            (
                "trigger not listed",
                unlisted,
                false,
                skipped(SkipReason::Trigger),
                0,
            ),
            (
                "repairable subjects heal",
                Scripted::new(Tier::Automatic, broken(&[1, 2], &[])),
                false,
                vec![Outcome::Healed],
                1,
            ),
            (
                "repair error fails",
                failing,
                false,
                vec![Outcome::Failed],
                1,
            ),
            (
                "unrepairable only needs the user",
                Scripted::new(Tier::Automatic, broken(&[], &[3])),
                false,
                vec![Outcome::NeedsUser],
                0,
            ),
            (
                "mixed heals then needs the user",
                Scripted::new(Tier::Automatic, broken(&[1], &[3])),
                false,
                vec![Outcome::Healed, Outcome::NeedsUser],
                1,
            ),
            (
                "needs-user tier never repairs",
                Scripted::new(Tier::NeedsUser, broken(&[1], &[3])),
                false,
                vec![Outcome::NeedsUser],
                0,
            ),
            (
                "resident-only heal skips a portable host",
                resident_only,
                false,
                skipped(SkipReason::Residency),
                0,
            ),
            (
                "reversible heal refuses when capture fails on a portable host",
                reversible_portable,
                false,
                skipped(SkipReason::Capture),
                0,
            ),
        ];
        for (label, heal, is_resident, expected, repairs) in cases {
            let records = run_once(&heal, is_resident);
            assert_eq!(outcomes(&records), expected, "case: {label}");
            assert_eq!(heal.repairs.get(), repairs, "case: {label}");
        }
    }

    #[test]
    fn a_detailed_run_returns_the_detail_of_each_record() {
        let mut failing = Scripted::new(Tier::Automatic, broken(&[1], &[3]));
        failing.repair_fails = true;
        let entries = Runner::new(POLICY).run_detailed(&failing, &Trigger::Startup);
        let seen: Vec<(Outcome, String)> = entries
            .into_iter()
            .map(|(record, detail)| (record.outcome, detail))
            .collect();
        assert_eq!(
            seen,
            vec![
                (Outcome::Failed, "repair refused".to_string()),
                (
                    Outcome::NeedsUser,
                    "1 need the user: key3 (no such device)".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_resident_host_runs_a_resident_only_heal() {
        let mut heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        heal.placement = Placement::ResidentOnly;
        let records = run_once(&heal, true);
        assert_eq!(outcomes(&records), vec![Outcome::Healed]);
        assert_eq!(heal.repairs.get(), 1);
    }

    #[derive(Default)]
    struct Told {
        calls: Mutex<Vec<String>>,
    }

    impl Told {
        fn tell(&self, call: String) {
            self.calls.lock().unwrap().push(call);
        }
    }

    impl Reporter for Told {
        fn recorded(&self, record: &HealRecord, _detail: &str) {
            self.tell(format!("recorded {}", record.outcome.name()));
        }

        fn blocked(&self, blocker: crate::heal::Blocker) {
            self.tell(format!("blocked {}", blocker.id));
        }

        fn cleared(&self, id: &'static str) {
            self.tell(format!("cleared {id}"));
        }
    }

    #[test]
    fn every_detection_reaches_the_reporter_as_blocked_or_cleared() {
        let mut failing = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        failing.repair_fails = true;
        let mut off_trigger = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        off_trigger.triggers = &[Trigger::Promoted];
        let cases = vec![
            (
                "healthy",
                Scripted::new(Tier::Automatic, Detection::Healthy),
                vec!["cleared input.stuck_keys"],
            ),
            (
                "not applicable",
                Scripted::new(Tier::Automatic, Detection::NotApplicable),
                vec!["cleared input.stuck_keys"],
            ),
            (
                "healed",
                Scripted::new(Tier::Automatic, broken(&[1], &[])),
                vec!["recorded healed", "cleared input.stuck_keys"],
            ),
            (
                "healed, and one needs the user",
                Scripted::new(Tier::Automatic, broken(&[1], &[2])),
                vec![
                    "recorded healed",
                    "recorded needs_user",
                    "blocked input.stuck_keys",
                ],
            ),
            (
                "failed",
                failing,
                vec!["recorded failed", "blocked input.stuck_keys"],
            ),
            (
                "needs the user",
                Scripted::new(Tier::NeedsUser, broken(&[1], &[])),
                vec!["recorded needs_user", "blocked input.stuck_keys"],
            ),
            ("not its trigger", off_trigger, Vec::new()),
        ];
        for (name, heal, expected) in cases {
            let told = Arc::new(Told::default());
            Runner::new(POLICY).reporting_to(told.clone()).run_with(
                &heal,
                &Trigger::Startup,
                Instant::now(),
                &portable,
            );
            assert_eq!(*told.calls.lock().unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn a_fix_the_host_undid_is_a_blocker_once_the_budget_is_spent() {
        let heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        let told = Arc::new(Told::default());
        let mut runner = Runner::new(Policy::once()).reporting_to(told.clone());
        runner.run_with(&heal, &Trigger::Startup, Instant::now(), &portable);
        runner.run_with(&heal, &Trigger::Startup, Instant::now(), &portable);
        assert_eq!(
            *told.calls.lock().unwrap(),
            vec![
                "recorded healed",
                "cleared input.stuck_keys",
                "recorded skipped",
                "blocked input.stuck_keys",
            ]
        );
    }

    #[test]
    fn a_resident_host_repairs_even_when_capture_fails() {
        let heal = Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(true);
        let records = run_once(&heal, true);
        assert_eq!(outcomes(&records), vec![Outcome::Healed]);
        assert_eq!(heal.repairs.get(), 1);
        assert_eq!(records[0].mutation.as_deref(), Some(MUTATION_ID));
    }

    #[test]
    fn a_reversible_repair_claims_before_it_repairs_and_records_the_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().to_path_buf());
        let heal = Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(false);
        let mut runner = Runner::new(POLICY).with_store(store.clone());
        let records = runner.run_with(&heal, &Trigger::Startup, Instant::now(), &portable);
        assert_eq!(outcomes(&records), vec![Outcome::Healed]);
        assert_eq!(records[0].mutation.as_deref(), Some(MUTATION_ID));
        assert_eq!(records[0].tier, Tier::Reversible);
        let claimed = store.owner_store(OWNER);
        assert_eq!(
            claimed
                .ids::<crate::heal::fixtures::FakeSnapshot>()
                .unwrap(),
            vec![MUTATION_ID.to_string()]
        );
    }

    #[test]
    fn a_reversible_heal_without_a_store_refuses_on_a_portable_host_only() {
        let heal = Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(false);
        let refused = run_once(&heal, false);
        assert_eq!(
            outcomes(&refused),
            vec![Outcome::Skipped(SkipReason::Capture)]
        );
        let allowed = run_once(&heal, true);
        assert_eq!(outcomes(&allowed), vec![Outcome::Healed]);
    }

    #[test]
    fn the_budget_caps_attempts_and_spaces_them_by_the_cooldown() {
        let heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        let mut runner = Runner::new(POLICY);
        let start = Instant::now();
        let steps = [
            (Duration::ZERO, Outcome::Healed),
            (
                Duration::from_secs(1),
                Outcome::Skipped(SkipReason::Budget(RepairDecision::Cooldown)),
            ),
            (COOLDOWN, Outcome::Healed),
            (COOLDOWN * 2, Outcome::Healed),
            (
                COOLDOWN * 9,
                Outcome::Skipped(SkipReason::Budget(RepairDecision::Exhausted)),
            ),
        ];
        for (elapsed, expected) in steps {
            let records = runner.run_with(&heal, &Trigger::Startup, start + elapsed, &portable);
            assert_eq!(outcomes(&records), vec![expected], "elapsed: {elapsed:?}");
        }
        assert_eq!(heal.repairs.get(), 3);
    }

    #[test]
    fn a_failed_repair_still_spends_the_budget() {
        let mut heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        heal.repair_fails = true;
        let policy = Policy {
            cooldown: Duration::ZERO,
            max_attempts: 1,
        };
        let mut runner = Runner::new(policy);
        let now = Instant::now();
        let first = runner.run_with(&heal, &Trigger::Startup, now, &portable);
        let second = runner.run_with(&heal, &Trigger::Startup, now, &portable);
        assert_eq!(outcomes(&first), vec![Outcome::Failed]);
        assert_eq!(
            outcomes(&second),
            vec![Outcome::Skipped(SkipReason::Budget(
                RepairDecision::Exhausted
            ))]
        );
    }

    #[test]
    fn an_event_trigger_the_heal_lists_runs_it() {
        let heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        let why = Trigger::Event(RuntimeEventKind::HotkeysChanged);
        assert!(STARTUP_AND_HOTKEYS.contains(&why));
        let records = Runner::new(POLICY).run_with(&heal, &why, Instant::now(), &portable);
        assert_eq!(outcomes(&records), vec![Outcome::Healed]);
        let other = Trigger::Event(RuntimeEventKind::FocusChanged);
        let records = Runner::new(POLICY).run_with(&heal, &other, Instant::now(), &portable);
        assert_eq!(
            outcomes(&records),
            vec![Outcome::Skipped(SkipReason::Trigger)]
        );
    }

    #[test]
    fn residency_is_read_only_when_a_gate_needs_it() {
        let heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        let read = std::cell::Cell::new(0);
        let counting = || {
            read.set(read.get() + 1);
            HostResidency::Portable
        };
        Runner::new(POLICY).run_with(&heal, &Trigger::Startup, Instant::now(), &counting);
        assert_eq!(read.get(), 0);
        let mut guarded = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        guarded.placement = Placement::ResidentOnly;
        Runner::new(POLICY).run_with(&guarded, &Trigger::Startup, Instant::now(), &counting);
        assert_eq!(read.get(), 1);
    }

    #[test]
    fn recover_and_release_restore_a_claimed_mutation_on_a_portable_host() {
        let heal = Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(false);
        let cases = [
            ("recover", true, false, 1),
            ("release", false, false, 1),
            ("recover on resident", true, true, 0),
            ("release on resident", false, true, 0),
        ];
        for (label, recovering, is_resident, restored) in cases {
            let residency = host(is_resident);
            let dir = tempfile::tempdir().unwrap();
            let store = SessionStore::new(dir.path().to_path_buf());
            let mut runner = Runner::new(POLICY).with_store(store);
            runner.run_with(&heal, &Trigger::Startup, Instant::now(), &portable);
            let heals: [&dyn Heal; 1] = [&heal];
            let report = if recovering {
                runner.recover_as(&heals, residency)
            } else {
                runner.release_as(&heals, residency)
            };
            assert_eq!(report.restored, restored, "case: {label}");
        }
    }

    #[test]
    fn a_runner_without_a_store_restores_nothing() {
        let heal = Scripted::new(Tier::Reversible, broken(&[1], &[])).with_mutation(false);
        let heals: [&dyn Heal; 1] = [&heal];
        let runner = Runner::new(POLICY);
        assert_eq!(runner.recover_as(&heals, portable()).restored, 0);
        assert_eq!(runner.release_as(&heals, portable()).failed, 0);
    }

    #[test]
    fn heals_without_a_mutation_are_skipped_when_restoring() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path().to_path_buf());
        let heal = Scripted::new(Tier::Automatic, broken(&[1], &[]));
        let heals: [&dyn Heal; 1] = [&heal];
        let report = Runner::new(POLICY)
            .with_store(store)
            .release_as(&heals, portable());
        assert_eq!(report.restored + report.nothing_to_restore, 0);
    }
}
