use super::model::{classify, Finding, Probe, Verdict};
use super::nvidia_settings;
use anyhow::{Context as _, Result};
use qol_host_fixes::heal::{
    Context, Detection, Evidence, Heal, HealRecord, Outcome, Placement, Policy, Repaired,
    Reversible, Runner, Subject, Tier, Trigger,
};
use qol_host_session::{
    HostMutation, Lifetime, MutationId, RestoreReport, SessionSnapshot, SessionStore,
};
use qol_sync::Mutex;
use serde::{Deserialize, Serialize};

pub(super) const ID: &str = "display.compositor_sync";
const OWNER: &str = "compositor-sync";
const LEDGER: &str = "host-session";
const MUTATION: &str = "allow_flipping";
const RECORD_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FlippingRecord {
    schema_version: u32,
    setting: String,
    allowed: bool,
}

impl SessionSnapshot for FlippingRecord {
    const SCHEMA_VERSION: u32 = RECORD_SCHEMA_VERSION;
    const SUBDIR: &'static str = OWNER;

    fn id(&self) -> &str {
        &self.setting
    }

    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

struct FlippingClaim;

impl HostMutation for FlippingClaim {
    type Snapshot = FlippingRecord;

    fn owner(&self) -> &str {
        OWNER
    }

    fn id(&self) -> MutationId {
        MUTATION.to_string()
    }

    fn lifetime(&self) -> Lifetime {
        Lifetime::PortableSession
    }

    fn capture(&self) -> Result<FlippingRecord> {
        Ok(FlippingRecord {
            schema_version: RECORD_SCHEMA_VERSION,
            setting: MUTATION.to_string(),
            allowed: nvidia_settings::allow_flipping()?,
        })
    }

    fn restore(record: FlippingRecord) -> Result<()> {
        nvidia_settings::set_allow_flipping(record.allowed)
    }
}

pub(super) struct CompositorSyncHeal {
    probe: Probe,
}

impl CompositorSyncHeal {
    pub(super) fn new(probe: Probe) -> Self {
        Self { probe }
    }

    fn finding(&self) -> Option<Finding> {
        match classify(&self.probe) {
            Verdict::Capped(finding) => Some(finding),
            Verdict::NotApplicable(_) | Verdict::Healthy(_) => None,
        }
    }
}

fn detection(verdict: Verdict) -> Detection {
    match verdict {
        Verdict::NotApplicable(_) => Detection::NotApplicable,
        Verdict::Healthy(_) => Detection::Healthy,
        Verdict::Capped(finding) => {
            let subject = vec![Subject::new(finding.pid, finding.compositor.clone())];
            let (repairable, unrepairable) = if finding.qol_can_repair() {
                (subject, Vec::new())
            } else {
                (Vec::new(), subject)
            };
            Detection::Broken(Evidence::new(repairable, unrepairable).because(format!(
                "{}; {}",
                finding.summary(),
                finding.remedy_text()
            )))
        }
    }
}

impl Heal for CompositorSyncHeal {
    fn id(&self) -> &'static str {
        ID
    }

    fn context(&self) -> Context {
        Context::Display
    }

    fn triggers(&self) -> &'static [Trigger] {
        &[Trigger::Startup]
    }

    fn tier(&self) -> Tier {
        Tier::Reversible
    }

    fn residency(&self) -> Placement {
        Placement::Anywhere
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        detection(classify(&self.probe))
    }

    fn repair(&self, _evidence: &Evidence) -> Result<Repaired> {
        nvidia_settings::set_allow_flipping(false)?;
        Ok(Repaired { subjects: 1 })
    }

    fn reversible(&self) -> Option<&dyn Reversible> {
        Some(&FlippingClaim)
    }
}

fn store() -> Result<SessionStore> {
    qol_config::data_subdir(LEDGER)
        .map(SessionStore::new)
        .context("there is no qol data directory to save the flipping setting in")
}

fn runner() -> Runner {
    let runner = Runner::new(Policy::once());
    match store() {
        Ok(store) => runner.with_store(store),
        Err(error) => {
            log::warn!("compositor sync: {error:#}");
            runner
        }
    }
}

static TRAY_EXITED: Mutex<bool> = Mutex::new(false);

pub(super) fn run_at_startup(probe: Probe) -> Option<Finding> {
    let exited = TRAY_EXITED.lock();
    if *exited {
        return None;
    }
    let heal = CompositorSyncHeal::new(probe);
    let records = runner().run(&heal, &Trigger::Startup);
    needs_user(&records).then(|| heal.finding()).flatten()
}

pub(super) fn recover_after_unclean_exit() {
    let exited = TRAY_EXITED.lock();
    if *exited {
        return;
    }
    let heal = CompositorSyncHeal::new(Probe::default());
    log_restore("after an unclean exit", &runner().recover(&[&heal]));
}

pub(super) fn release_on_exit() {
    let mut exited = TRAY_EXITED.lock();
    *exited = true;
    let heal = CompositorSyncHeal::new(Probe::default());
    log_restore("at exit", &runner().release(&[&heal]));
}

fn log_restore(moment: &str, report: &RestoreReport) {
    if report.restored + report.failed + report.unreadable > 0 {
        log::info!(
            "compositor sync: put NVIDIA flipping back {moment}; {} restored, {} failed, {} unreadable",
            report.restored,
            report.failed,
            report.unreadable
        );
    }
}

fn needs_user(records: &[HealRecord]) -> bool {
    records.iter().any(|record| {
        matches!(
            record.outcome,
            Outcome::NeedsUser | Outcome::Failed | Outcome::Skipped(_)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::model::{Compositor, Flipping, Output};
    use super::*;

    fn probe(flipping: Flipping, sync_display: Option<&str>) -> Probe {
        Probe {
            compositor: Some(Compositor {
                name: "cinnamon".into(),
                pid: 1785,
                nvidia_gl: true,
                sync_to_vblank: true,
                sync_display: sync_display.map(str::to_string),
            }),
            outputs: vec![
                Output {
                    name: "HDMI-0".into(),
                    refresh_hz: 60,
                    primary: false,
                },
                Output {
                    name: "DP-2".into(),
                    refresh_hz: 165,
                    primary: true,
                },
            ],
            flipping,
        }
    }

    fn evidence(probe: Probe) -> Evidence {
        let Detection::Broken(evidence) = CompositorSyncHeal::new(probe).detect(&Trigger::Startup)
        else {
            panic!("a capped compositor must be broken");
        };
        evidence
    }

    #[test]
    fn the_heal_meets_the_contract() {
        qol_host_fixes::heal::conformance(&CompositorSyncHeal::new(Probe::default()));
    }

    #[test]
    fn flipping_is_repaired_by_qol_and_a_slow_sync_display_needs_the_user() {
        let flipping = evidence(probe(Flipping::Allowed, None));
        assert_eq!(flipping.repairable, vec![Subject::new(1785, "cinnamon")]);
        assert!(flipping.unrepairable.is_empty());
        assert!(
            flipping.reason.contains("page flipping is on"),
            "{}",
            flipping.reason
        );

        let slow = evidence(probe(Flipping::Off, Some("HDMI-0")));
        assert!(slow.repairable.is_empty());
        assert_eq!(slow.unrepairable, vec![Subject::new(1785, "cinnamon")]);
        assert!(
            slow.reason.contains("__GL_SYNC_DISPLAY_DEVICE=HDMI-0"),
            "{}",
            slow.reason
        );

        let unreadable = evidence(probe(Flipping::Unreadable("no binary".into()), None));
        assert!(unreadable.repairable.is_empty());
        assert!(
            unreadable.reason.contains("install nvidia-settings"),
            "{}",
            unreadable.reason
        );
    }

    #[test]
    fn a_healthy_or_foreign_desktop_reports_nothing() {
        assert_eq!(
            CompositorSyncHeal::new(Probe::default()).detect(&Trigger::Startup),
            Detection::NotApplicable
        );
        assert_eq!(
            CompositorSyncHeal::new(probe(Flipping::Off, None)).detect(&Trigger::Startup),
            Detection::Healthy
        );
        assert!(run_at_startup(Probe::default()).is_none());
    }

    #[test]
    fn the_flipping_record_survives_a_round_trip_and_is_a_portable_claim() {
        let record = FlippingRecord {
            schema_version: RECORD_SCHEMA_VERSION,
            setting: MUTATION.to_string(),
            allowed: true,
        };
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(
            serde_json::from_str::<FlippingRecord>(&text).unwrap(),
            record
        );
        assert_eq!(FlippingClaim.lifetime(), Lifetime::PortableSession);
        assert_eq!(FlippingClaim.id(), MUTATION);
    }
}
