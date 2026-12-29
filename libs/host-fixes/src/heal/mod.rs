mod blocker;
mod budget;
mod conformance;
#[cfg(test)]
mod fixtures;
mod record;
mod registry;
mod reversible;
mod runner;

pub use blocker::{report_to, Blocker, Ledger, Reporter};
pub use budget::{Budget, RepairDecision};
pub use conformance::conformance;
pub use record::{HealRecord, Outcome, SkipReason};
pub use registry::REGISTERED_IDS;
pub use reversible::Reversible;
pub use runner::{Policy, Runner};

use crate::residency::HostResidency;
use anyhow::Result;
use qol_runtime::protocol::RuntimeEventKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Display,
    Input,
    Audio,
    Bluetooth,
    Autostart,
    Desktop,
    Updates,
}

impl Context {
    pub fn name(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Input => "input",
            Self::Audio => "audio",
            Self::Bluetooth => "bluetooth",
            Self::Autostart => "autostart",
            Self::Desktop => "desktop",
            Self::Updates => "updates",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Startup,
    Event(RuntimeEventKind),
    Promoted,
    SettingsChanged,
    Marked,
    UserRequested,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Automatic,
    Reversible,
    NeedsUser,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Reversible => "reversible",
            Self::NeedsUser => "needs_user",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Anywhere,
    ResidentOnly,
}

impl Placement {
    pub fn permits(self, residency: HostResidency) -> bool {
        match self {
            Self::Anywhere => true,
            Self::ResidentOnly => residency.is_resident(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub id: u32,
    pub label: String,
}

impl Subject {
    pub fn new(id: u32, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Evidence {
    pub repairable: Vec<Subject>,
    pub unrepairable: Vec<Subject>,
    pub reason: String,
}

impl Evidence {
    pub fn new(repairable: Vec<Subject>, unrepairable: Vec<Subject>) -> Self {
        Self {
            repairable,
            unrepairable,
            reason: String::new(),
        }
    }

    pub fn because(mut self, reason: impl Into<String>) -> Self {
        self.reason = reason.into();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.repairable.is_empty() && self.unrepairable.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    Healthy,
    Broken(Evidence),
    NotApplicable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repaired {
    pub subjects: usize,
}

pub trait Heal {
    fn id(&self) -> &'static str;
    fn context(&self) -> Context;
    fn triggers(&self) -> &'static [Trigger];
    fn tier(&self) -> Tier;
    fn residency(&self) -> Placement;
    fn detect(&self, why: &Trigger) -> Detection;
    fn repair(&self, evidence: &Evidence) -> Result<Repaired>;
    fn blocker(&self, evidence: &Evidence) -> Blocker;

    fn reversible(&self) -> Option<&dyn Reversible> {
        None
    }
}
