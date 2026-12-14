use std::time::Duration;

use crate::capture_path::{PathError, Refusal};

pub(super) const OWNER_WAIT: Duration = Duration::from_secs(2);
const OWNER_TRIES: u32 = 15;

pub(super) fn once_owner_lets_go(
    mut claim: impl FnMut() -> Result<(), PathError>,
    mut wait: impl FnMut(),
) -> Result<(), PathError> {
    for _ in 0..OWNER_TRIES {
        wait();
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

    fn owned() -> Result<(), PathError> {
        Err(PathError::Refused(Refusal::Owned))
    }

    #[test]
    fn the_claim_lands_once_the_last_daemon_lets_go() {
        let answers = [owned(), owned(), Ok(())];
        let calls = Cell::new(0);
        let waits = Cell::new(0);
        let outcome = once_owner_lets_go(
            || {
                let answer = answers[calls.get()].clone();
                calls.set(calls.get() + 1);
                answer
            },
            || waits.set(waits.get() + 1),
        );
        assert_eq!(outcome, Ok(()));
        assert_eq!(calls.get(), 3);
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
            || {},
        );
        assert_eq!(outcome, owned());
        assert_eq!(calls.get(), OWNER_TRIES);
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
            || {},
        );
        assert_eq!(outcome, Err(failure));
        assert_eq!(calls.get(), 1);
    }
}
