use std::cell::Cell;

use super::{platform, CommitFault, Storage};

thread_local! {
    static NEXT_CREATE: Cell<Option<CommitFault>> = const { Cell::new(None) };
}

pub(in crate::service::authority) fn fail_next_create(fault: CommitFault) {
    NEXT_CREATE.set(Some(fault));
}

pub(super) fn arm_created(store: &mut platform::Store) {
    if let Some(fault) = NEXT_CREATE.take() {
        store.fail_next(fault);
    }
}

impl Storage {
    pub(in crate::service::authority) fn fail_next(&mut self, fault: CommitFault) {
        if let Self::Persistent(store) = self {
            store.fail_next(fault);
        }
    }
}
