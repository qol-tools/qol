use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::capture_path::{PathError, Pick};

pub(super) type Answer = Result<Pick, PathError>;

struct Slot {
    generation: u64,
    answer: Sender<Answer>,
}

#[derive(Default)]
pub(super) struct Pending {
    slots: HashMap<u64, Slot>,
}

impl Pending {
    pub(super) fn register(&mut self, id: u64, generation: u64) -> Receiver<Answer> {
        let (answer, answered) = channel();
        self.slots.insert(id, Slot { generation, answer });
        answered
    }

    pub(super) fn deliver(&mut self, id: u64, answer: Answer) -> bool {
        match self.slots.remove(&id) {
            Some(slot) => {
                let _ = slot.answer.send(answer);
                true
            }
            None => false,
        }
    }

    pub(super) fn cancel(&mut self, id: u64) -> bool {
        self.deliver(id, Ok(Pick::Cancelled))
    }

    pub(super) fn forget(&mut self, id: u64) {
        self.slots.remove(&id);
    }

    pub(super) fn lose(&mut self, generation: u64) -> usize {
        self.cancel_where(|slot| slot.generation == generation)
    }

    pub(super) fn lose_all(&mut self) -> usize {
        self.cancel_where(|_| true)
    }

    fn cancel_where(&mut self, lost: impl Fn(&Slot) -> bool) -> usize {
        let ids: Vec<u64> = self
            .slots
            .iter()
            .filter(|(_, slot)| lost(slot))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            self.cancel(*id);
        }
        ids.len()
    }
}

#[cfg(test)]
mod tests {
    use super::Pending;
    use crate::capture_path::{PathError, Pick, Source};

    fn chosen(connector: &str) -> Result<Pick, PathError> {
        Ok(Pick::Chosen(Source::Monitor(connector.into())))
    }

    #[test]
    fn an_answer_reaches_only_the_request_it_names() {
        let mut pending = Pending::default();
        let first = pending.register(1, 1);
        let second = pending.register(2, 1);

        assert!(pending.deliver(2, chosen("DP-2")));

        assert_eq!(second.try_recv(), Ok(chosen("DP-2")));
        assert!(first.try_recv().is_err());
    }

    #[test]
    fn a_request_is_answered_once_and_a_second_answer_is_dropped() {
        let mut pending = Pending::default();
        let answered = pending.register(1, 1);

        assert!(pending.deliver(1, chosen("DP-0")));
        assert!(!pending.deliver(1, chosen("DP-2")));
        assert!(!pending.cancel(1));

        assert_eq!(answered.try_recv(), Ok(chosen("DP-0")));
        assert!(answered.try_recv().is_err());
    }

    #[test]
    fn an_answer_for_a_request_nobody_holds_is_dropped() {
        let mut pending = Pending::default();
        assert!(!pending.deliver(9, chosen("DP-0")));
        let answered = pending.register(1, 1);
        pending.forget(1);
        assert!(!pending.deliver(1, chosen("DP-0")));
        assert!(answered.try_recv().is_err());
    }

    #[test]
    fn a_cancel_answers_the_waiter_and_makes_a_late_reply_stale() {
        let mut pending = Pending::default();
        let answered = pending.register(4, 1);

        assert!(pending.cancel(4));
        assert!(!pending.deliver(4, chosen("DP-2")));

        assert_eq!(answered.try_recv(), Ok(Ok(Pick::Cancelled)));
    }

    #[test]
    fn losing_a_helper_cancels_only_the_requests_it_held() {
        let mut pending = Pending::default();
        let old_one = pending.register(1, 1);
        let old_two = pending.register(2, 1);
        let fresh = pending.register(3, 2);

        assert_eq!(pending.lose(1), 2);

        assert_eq!(old_one.try_recv(), Ok(Ok(Pick::Cancelled)));
        assert_eq!(old_two.try_recv(), Ok(Ok(Pick::Cancelled)));
        assert!(fresh.try_recv().is_err());
        assert!(pending.deliver(3, chosen("DP-0")));
        assert_eq!(pending.lose(1), 0);
    }

    #[test]
    fn shutting_down_cancels_every_request() {
        let mut pending = Pending::default();
        let first = pending.register(1, 1);
        let second = pending.register(2, 2);

        assert_eq!(pending.lose_all(), 2);

        assert_eq!(first.try_recv(), Ok(Ok(Pick::Cancelled)));
        assert_eq!(second.try_recv(), Ok(Ok(Pick::Cancelled)));
    }
}
