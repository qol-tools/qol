use std::cell::Cell;
use std::sync::mpsc::Sender;

use crate::capture_path::Pick;
use crate::picker_link::Reply;

pub(super) struct Requests {
    current: Cell<Option<u64>>,
    replies: Sender<Reply>,
}

impl Requests {
    pub(super) fn new(replies: Sender<Reply>) -> Self {
        Self {
            current: Cell::new(None),
            replies,
        }
    }

    pub(super) fn begin(&self, id: u64) -> bool {
        if let Some(superseded) = self.current.replace(Some(id)) {
            self.send(Reply::from_pick(superseded, &Pick::Cancelled));
            return true;
        }
        false
    }

    pub(super) fn answer(&self, id: u64, pick: &Pick) -> bool {
        if !self.release(id) {
            return false;
        }
        self.send(Reply::from_pick(id, pick));
        true
    }

    pub(super) fn fail(&self, id: u64, reason: impl Into<String>) {
        if self.current.get() == Some(id) {
            self.current.set(None);
        }
        self.send(Reply::failed(id, reason));
    }

    pub(super) fn release(&self, id: u64) -> bool {
        if self.current.get() != Some(id) {
            return false;
        }
        self.current.set(None);
        true
    }

    fn send(&self, reply: Reply) {
        if self.replies.send(reply).is_err() {
            log::warn!("the picker host has no one to answer");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{channel, Receiver};

    use super::Requests;
    use crate::capture_path::{Pick, Source};
    use crate::picker_link::Reply;

    fn requests() -> (Requests, Receiver<Reply>) {
        let (replies, sent) = channel();
        (Requests::new(replies), sent)
    }

    fn monitor(connector: &str) -> Pick {
        Pick::Chosen(Source::Monitor(connector.into()))
    }

    fn drained(sent: &Receiver<Reply>) -> Vec<Reply> {
        sent.try_iter().collect()
    }

    #[test]
    fn the_answer_names_the_request_it_settles() {
        let (requests, sent) = requests();
        requests.begin(7);

        assert!(requests.answer(7, &monitor("DP-2")));

        assert_eq!(
            drained(&sent),
            vec![Reply::Chosen {
                id: 7,
                source: "monitor:DP-2".into()
            }]
        );
    }

    #[test]
    fn a_request_is_answered_exactly_once() {
        let (requests, sent) = requests();
        requests.begin(7);

        assert!(requests.answer(7, &Pick::Cancelled));
        assert!(!requests.answer(7, &monitor("DP-2")));
        assert!(!requests.answer(7, &Pick::Cancelled));

        assert_eq!(drained(&sent), vec![Reply::Cancelled { id: 7 }]);
    }

    #[test]
    fn nothing_is_answered_when_no_request_is_open() {
        let (requests, sent) = requests();

        assert!(!requests.answer(9, &Pick::Cancelled));

        assert!(drained(&sent).is_empty());
    }

    #[test]
    fn a_new_request_cancels_the_one_it_replaces_and_owns_the_next_answer() {
        let (requests, sent) = requests();
        requests.begin(1);
        requests.begin(2);
        assert!(!requests.answer(1, &monitor("DP-2")));

        assert!(requests.answer(2, &monitor("DP-0")));

        assert_eq!(
            drained(&sent),
            vec![
                Reply::Cancelled { id: 1 },
                Reply::Chosen {
                    id: 2,
                    source: "monitor:DP-0".into()
                }
            ]
        );
    }

    #[test]
    fn a_failed_open_answers_failed_once_and_leaves_nothing_to_answer() {
        let (requests, sent) = requests();
        requests.begin(3);

        requests.fail(3, "no screen is connected");

        assert!(!requests.answer(3, &Pick::Cancelled));
        assert_eq!(
            drained(&sent),
            vec![Reply::failed(3, "no screen is connected")]
        );
    }

    #[test]
    fn a_refused_open_does_not_disturb_the_request_in_flight() {
        let (requests, sent) = requests();
        requests.begin(3);

        requests.fail(4, "bad types");

        assert!(requests.answer(3, &monitor("DP-2")));
        assert_eq!(
            drained(&sent),
            vec![
                Reply::failed(4, "bad types"),
                Reply::Chosen {
                    id: 3,
                    source: "monitor:DP-2".into()
                }
            ]
        );
    }

    #[test]
    fn a_cancel_releases_only_the_request_in_flight() {
        let (requests, sent) = requests();
        requests.begin(5);

        assert!(!requests.release(4));
        assert!(requests.release(5));
        assert!(!requests.release(5));
        assert!(!requests.answer(5, &Pick::Cancelled));

        assert!(drained(&sent).is_empty());
    }
}
