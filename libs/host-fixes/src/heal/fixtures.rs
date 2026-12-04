use super::{
    Blocker, Context, Detection, Evidence, Heal, Placement, Repaired, Reversible, Tier, Trigger,
};
use anyhow::Result;
use qol_host_session::{HostMutation, Lifetime, MutationId, SessionSnapshot};
use qol_runtime::protocol::RuntimeEventKind;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

pub(super) const REGISTERED_ID: &str = "input.stuck_keys";
pub(super) const OWNER: &str = "heal-tests";
pub(super) const MUTATION_ID: &str = "fake-mutation";

pub(super) const STARTUP_AND_HOTKEYS: &[Trigger] = &[
    Trigger::Startup,
    Trigger::Event(RuntimeEventKind::HotkeysChanged),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct FakeSnapshot {
    pub schema_version: u32,
    pub id: String,
}

impl SessionSnapshot for FakeSnapshot {
    const SCHEMA_VERSION: u32 = 1;
    const SUBDIR: &'static str = "heal-tests";

    fn id(&self) -> &str {
        &self.id
    }

    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

pub(super) struct FakeMutation {
    pub capture_fails: bool,
}

impl HostMutation for FakeMutation {
    type Snapshot = FakeSnapshot;

    fn owner(&self) -> &str {
        OWNER
    }

    fn id(&self) -> MutationId {
        MUTATION_ID.to_string()
    }

    fn lifetime(&self) -> Lifetime {
        Lifetime::PortableSession
    }

    fn capture(&self) -> Result<Self::Snapshot> {
        if self.capture_fails {
            anyhow::bail!("capture refused");
        }
        Ok(FakeSnapshot {
            schema_version: 1,
            id: MUTATION_ID.to_string(),
        })
    }

    fn restore(_snapshot: Self::Snapshot) -> Result<()> {
        Ok(())
    }
}

pub(super) struct Scripted {
    pub id: &'static str,
    pub tier: Tier,
    pub placement: Placement,
    pub triggers: &'static [Trigger],
    pub detection: Detection,
    pub repair_fails: bool,
    pub mutation: Option<FakeMutation>,
    pub repairs: Cell<usize>,
    pub blocker_title: &'static str,
}

impl Scripted {
    pub fn new(tier: Tier, detection: Detection) -> Self {
        Self {
            id: REGISTERED_ID,
            tier,
            placement: Placement::Anywhere,
            triggers: STARTUP_AND_HOTKEYS,
            detection,
            repair_fails: false,
            mutation: None,
            repairs: Cell::new(0),
            blocker_title: "A key is stuck",
        }
    }

    pub fn with_mutation(mut self, capture_fails: bool) -> Self {
        self.mutation = Some(FakeMutation { capture_fails });
        self
    }
}

impl Heal for Scripted {
    fn id(&self) -> &'static str {
        self.id
    }

    fn context(&self) -> Context {
        Context::Input
    }

    fn triggers(&self) -> &'static [Trigger] {
        self.triggers
    }

    fn tier(&self) -> Tier {
        self.tier
    }

    fn residency(&self) -> Placement {
        self.placement
    }

    fn detect(&self, _why: &Trigger) -> Detection {
        self.detection.clone()
    }

    fn repair(&self, evidence: &Evidence) -> Result<Repaired> {
        self.repairs.set(self.repairs.get() + 1);
        if self.repair_fails {
            anyhow::bail!("repair refused");
        }
        Ok(Repaired {
            subjects: evidence.repairable.len(),
        })
    }

    fn blocker(&self, evidence: &Evidence) -> Blocker {
        Blocker::new(
            self.id,
            self.blocker_title,
            format!("Press and release it once ({}).", evidence.reason),
        )
    }

    fn reversible(&self) -> Option<&dyn Reversible> {
        self.mutation
            .as_ref()
            .map(|mutation| mutation as &dyn Reversible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::heal::conformance;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn broken() -> Detection {
        Detection::Broken(Evidence::default())
    }

    #[test]
    fn conformance_accepts_every_valid_shape() {
        let cases = [
            ("automatic", Scripted::new(Tier::Automatic, broken())),
            ("needs user", Scripted::new(Tier::NeedsUser, broken())),
            (
                "reversible",
                Scripted::new(Tier::Reversible, broken()).with_mutation(false),
            ),
        ];
        for (label, heal) in cases {
            crate::heal::conformance(&heal);
            assert_eq!(heal.repairs.get(), 0, "case: {label}");
        }
    }

    #[test]
    fn conformance_rejects_every_broken_shape() {
        let mut unregistered = Scripted::new(Tier::Automatic, broken());
        unregistered.id = "input.not_registered";
        let mut empty_id = Scripted::new(Tier::Automatic, broken());
        empty_id.id = "";
        let mut no_triggers = Scripted::new(Tier::Automatic, broken());
        no_triggers.triggers = &[];
        let reversible_without_mutation = Scripted::new(Tier::Reversible, broken());
        let mut says_nothing = Scripted::new(Tier::Automatic, broken());
        says_nothing.blocker_title = " ";
        let cases = [
            ("no blocker text", says_nothing),
            ("unregistered id", unregistered),
            ("empty id", empty_id),
            ("no triggers", no_triggers),
            ("reversible without a mutation", reversible_without_mutation),
        ];
        for (label, heal) in cases {
            let outcome = catch_unwind(AssertUnwindSafe(|| conformance(&heal)));
            assert!(outcome.is_err(), "case: {label}");
        }
    }
}
