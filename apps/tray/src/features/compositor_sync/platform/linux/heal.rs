use super::model::{classify, Finding, Probe, Verdict};
use anyhow::{bail, Result};
use qol_host_fixes::heal::{
    Context, Detection, Evidence, Heal, Outcome, Placement, Policy, Repaired, Runner, Subject,
    Tier, Trigger,
};

pub(super) const ID: &str = "display.compositor_sync";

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
        Verdict::Capped(finding) => Detection::Broken(
            Evidence::new(
                Vec::new(),
                vec![Subject::new(finding.pid, finding.compositor.clone())],
            )
            .because(format!("{}; {}", finding.summary(), finding.remedy_text())),
        ),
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
        Tier::NeedsUser
    }

    fn residency(&self) -> Placement {
        Placement::Anywhere
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        detection(classify(&self.probe))
    }

    fn repair(&self, _evidence: &Evidence) -> Result<Repaired> {
        bail!("the compositor reads its GL environment once at login; only the user can restart the session")
    }
}

pub(super) fn run_at_startup(probe: Probe) -> Option<Finding> {
    let heal = CompositorSyncHeal::new(probe);
    let records = Runner::new(Policy::once()).run(&heal, &Trigger::Startup);
    records
        .iter()
        .any(|record| record.outcome == Outcome::NeedsUser)
        .then(|| heal.finding())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::model::{Compositor, Output};
    use super::*;

    fn capped_probe() -> Probe {
        Probe {
            compositor: Some(Compositor {
                name: "cinnamon".into(),
                pid: 1785,
                nvidia_gl: true,
                sync_to_vblank: true,
                sync_display: None,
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
            session_file: None,
        }
    }

    #[test]
    fn the_heal_meets_the_contract() {
        qol_host_fixes::heal::conformance(&CompositorSyncHeal::new(Probe::default()));
    }

    #[test]
    fn a_capped_compositor_needs_the_user_and_carries_the_remedy() {
        let Detection::Broken(evidence) =
            CompositorSyncHeal::new(capped_probe()).detect(&Trigger::Startup)
        else {
            panic!("a capped compositor must be broken");
        };
        assert!(evidence.repairable.is_empty());
        assert_eq!(evidence.unrepairable, vec![Subject::new(1785, "cinnamon")]);
        assert!(
            evidence
                .reason
                .contains("export __GL_SYNC_DISPLAY_DEVICE=DP-2"),
            "{}",
            evidence.reason
        );
        assert!(run_at_startup(capped_probe()).is_some());
    }

    #[test]
    fn a_healthy_or_foreign_desktop_reports_nothing() {
        assert_eq!(
            CompositorSyncHeal::new(Probe::default()).detect(&Trigger::Startup),
            Detection::NotApplicable
        );
        assert!(run_at_startup(Probe::default()).is_none());
    }
}
