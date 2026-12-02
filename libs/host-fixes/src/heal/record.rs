use super::{Context, RepairDecision, Tier};
use qol_host_session::MutationId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Budget(RepairDecision),
    Tier,
    Residency,
    Capture,
    Trigger,
}

impl SkipReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Budget(RepairDecision::Repair) => "budget_open",
            Self::Budget(RepairDecision::Cooldown) => "budget_cooldown",
            Self::Budget(RepairDecision::Exhausted) => "budget_exhausted",
            Self::Tier => "tier",
            Self::Residency => "residency",
            Self::Capture => "capture",
            Self::Trigger => "trigger",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Healed,
    Failed,
    Skipped(SkipReason),
    NeedsUser,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Self::Healed => "healed",
            Self::Failed => "failed",
            Self::Skipped(_) => "skipped",
            Self::NeedsUser => "needs_user",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealRecord {
    pub id: &'static str,
    pub context: Context,
    pub tier: Tier,
    pub outcome: Outcome,
    pub mutation: Option<MutationId>,
}

impl HealRecord {
    pub fn log(&self, detail: &str) {
        let mutation = self.mutation.as_deref().unwrap_or("none");
        let skip = match self.outcome {
            Outcome::Skipped(reason) => reason.name(),
            Outcome::Healed | Outcome::Failed | Outcome::NeedsUser => "none",
        };
        let line = format!(
            "heal {} context={} tier={} outcome={} skip={skip} mutation={mutation}{}",
            self.id,
            self.context.name(),
            self.tier.name(),
            self.outcome.name(),
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        );
        match self.outcome {
            Outcome::Skipped(_) => log::debug!("{line}"),
            Outcome::Healed | Outcome::Failed | Outcome::NeedsUser => log::warn!("{line}"),
        }
    }
}
