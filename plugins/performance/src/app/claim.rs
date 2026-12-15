use std::time::Duration;

use crate::capture_path::{PathError, Refusal};

pub(super) const OWNER_WAIT: Duration = Duration::from_secs(2);
const OWNER_TRIES: u32 = 15;

pub(super) fn lock_error(error: crate::start::StartError) -> PathError {
    if error == crate::start::StartError::Held {
        return PathError::Refused(Refusal::Owned);
    }
    error.into()
}

pub(super) fn once_owner_lets_go(
    mut claim: impl FnMut() -> Result<bool, PathError>,
    mut wait: impl FnMut() -> bool,
) -> Result<bool, PathError> {
    for attempt in 0..=OWNER_TRIES {
        if attempt > 0 && !wait() {
            return Ok(false);
        }
        match claim() {
            Err(PathError::Refused(Refusal::Owned)) => {}
            outcome => return outcome,
        }
    }
    Err(PathError::Refused(Refusal::Owned))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn owned() -> Result<bool, PathError> {
        Err(PathError::Refused(Refusal::Owned))
    }

    #[test]
    fn the_handoff_retries_bus_daemon_and_route_contention() {
        let answers = [
            owned(),
            Err(lock_error(crate::start::StartError::Held)),
            owned(),
            Ok(true),
        ];
        let calls = Cell::new(0);
        let waits = Cell::new(0);
        let outcome = once_owner_lets_go(
            || {
                let answer = answers[calls.get()].clone();
                calls.set(calls.get() + 1);
                answer
            },
            || {
                waits.set(waits.get() + 1);
                true
            },
        );
        assert_eq!(outcome, Ok(true));
        assert_eq!(calls.get(), 4);
        assert_eq!(waits.get(), 3);
    }

    #[test]
    fn a_daemon_that_never_lets_go_leaves_the_claim_refused() {
        let calls = Cell::new(0u32);
        let outcome = once_owner_lets_go(
            || {
                calls.set(calls.get() + 1);
                owned()
            },
            || true,
        );
        assert_eq!(outcome, owned());
        assert_eq!(calls.get(), OWNER_TRIES + 1);
    }

    #[test]
    fn shutdown_interrupts_the_wait_before_another_claim() {
        let calls = Cell::new(0);
        let result = once_owner_lets_go(
            || {
                calls.set(calls.get() + 1);
                owned()
            },
            || false,
        );
        assert_eq!(result, Ok(false));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn any_other_failure_ends_the_wait_at_once() {
        let calls = Cell::new(0);
        let failure = PathError::Route("the portal frontend does not offer ScreenCast".into());
        let outcome = once_owner_lets_go(
            || {
                calls.set(calls.get() + 1);
                Err(failure.clone())
            },
            || true,
        );
        assert_eq!(outcome, Err(failure));
        assert_eq!(calls.get(), 1);
    }
}
