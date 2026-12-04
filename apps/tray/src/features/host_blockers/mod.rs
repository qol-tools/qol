use qol_host_fixes::heal::{self, Blocker, HealRecord, Ledger, Outcome, Reporter};
use qol_runtime::protocol::{NotificationLevel, NotificationMeta};
use qol_sync::Mutex;
use std::sync::Arc;
use std::time::Duration;

const SURFACE_READY_TIMEOUT: Duration = Duration::from_secs(30);

static LEDGER: Mutex<Ledger> = Mutex::new(Ledger::new());

struct TrayReporter;

impl Reporter for TrayReporter {
    fn recorded(&self, record: &HealRecord, detail: &str) {
        if let Some(line) = kept_line(record, detail) {
            crate::logging::file_logger::log_host_fix(&line);
        }
    }

    fn blocked(&self, blocker: Blocker) {
        raise(blocker);
    }

    fn cleared(&self, id: &'static str) {
        clear(id);
    }
}

pub fn install() {
    if !heal::report_to(Arc::new(TrayReporter)) {
        log::warn!("host blockers: a reporter was already installed");
    }
}

pub fn raise(blocker: Blocker) {
    if !LEDGER.lock().raise(blocker.clone()) {
        return;
    }
    log::error!(
        "host blocker {}: {}: {}",
        blocker.id,
        blocker.title,
        blocker.body
    );
    std::thread::spawn(move || {
        let _ = crate::settings_surface::wait_until_ready(SURFACE_READY_TIMEOUT);
        crate::surfaces::show_plugin_notification(
            None,
            &blocker.title,
            &blocker.body,
            NotificationLevel::Warn,
            None,
            None,
            None,
            None,
            NotificationMeta::default(),
        );
    });
}

pub fn clear(id: &str) {
    if LEDGER.lock().clear(id) {
        crate::logging::file_logger::log_host_fix(&format!("host blocker {id} is gone"));
    }
}

pub fn open() -> Vec<Blocker> {
    LEDGER.lock().open()
}

fn kept_line(record: &HealRecord, detail: &str) -> Option<String> {
    match record.outcome {
        Outcome::Skipped(_) => None,
        Outcome::Healed | Outcome::Failed | Outcome::NeedsUser => Some(format!(
            "heal {} {}: {detail}",
            record.id,
            record.outcome.name()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_host_fixes::heal::{Context, RepairDecision, SkipReason, Tier};

    fn record(outcome: Outcome) -> HealRecord {
        HealRecord {
            id: "display.compositor_sync",
            context: Context::Display,
            tier: Tier::Reversible,
            outcome,
            mutation: None,
        }
    }

    #[test]
    fn the_kept_log_holds_every_outcome_that_changed_or_blocked_the_host() {
        let cases = [
            (
                Outcome::Healed,
                Some("heal display.compositor_sync healed: repaired 1 subject(s): cinnamon"),
            ),
            (
                Outcome::Failed,
                Some("heal display.compositor_sync failed: repaired 1 subject(s): cinnamon"),
            ),
            (
                Outcome::NeedsUser,
                Some("heal display.compositor_sync needs_user: repaired 1 subject(s): cinnamon"),
            ),
            (
                Outcome::Skipped(SkipReason::Budget(RepairDecision::Exhausted)),
                None,
            ),
        ];
        for (outcome, expected) in cases {
            assert_eq!(
                kept_line(&record(outcome), "repaired 1 subject(s): cinnamon").as_deref(),
                expected,
                "{outcome:?}"
            );
        }
    }
}
