use crate::residency::HostResidency;
use anyhow::Result;
use qol_host_session::{HostMutation, MutationId, Residency, RestoreReport, SessionStore};

pub trait Reversible {
    fn mutation_id(&self) -> MutationId;
    fn claim(&self, store: &SessionStore) -> Result<()>;
    fn recover(&self, store: &SessionStore, residency: HostResidency) -> RestoreReport;
    fn release_session(&self, store: &SessionStore, residency: HostResidency) -> RestoreReport;
}

impl<M: HostMutation> Reversible for M {
    fn mutation_id(&self) -> MutationId {
        self.id()
    }

    fn claim(&self, store: &SessionStore) -> Result<()> {
        store.claim(self)
    }

    fn recover(&self, store: &SessionStore, residency: HostResidency) -> RestoreReport {
        store.recover::<M>(self.owner(), session_residency(residency))
    }

    fn release_session(&self, store: &SessionStore, residency: HostResidency) -> RestoreReport {
        store.release_session::<M>(self.owner(), session_residency(residency))
    }
}

fn session_residency(residency: HostResidency) -> Residency {
    match residency {
        HostResidency::Portable => Residency::Portable,
        HostResidency::Resident => Residency::Resident,
    }
}
