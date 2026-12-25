use std::collections::{BTreeMap, BTreeSet};

use super::*;

const SELECTION: Atom = 1;
const TARGETS: Atom = 2;
const ATOM_LIST: Atom = 3;
const INCR: Atom = 4;
const SHORT: Atom = 10;
const LONG: Atom = 11;
const KIND: Atom = 20;
const PROPERTY: Atom = 30;
const FIRST: Window = 100;
const SECOND: Window = 200;
const CHUNK: usize = 4;
const DEPTH: u32 = 5;

#[derive(Clone, Copy, Debug)]
enum Move {
    Ask(Window, Atom),
    Delete(Window),
    Gone(Window),
    Lose,
    StaleClear,
    CopyAgain,
}

const MOVES: [Move; 11] = [
    Move::Ask(FIRST, TARGETS),
    Move::Ask(FIRST, SHORT),
    Move::Ask(FIRST, LONG),
    Move::Ask(SECOND, LONG),
    Move::Delete(FIRST),
    Move::Delete(SECOND),
    Move::Gone(FIRST),
    Move::Lose,
    Move::StaleClear,
    Move::CopyAgain,
    Move::Ask(SECOND, ATOM_LIST),
];

fn serving() -> Serving {
    Serving::new(
        Names {
            selection: SELECTION,
            targets: TARGETS,
            atom_list: ATOM_LIST,
            incr: INCR,
        },
        CHUNK,
    )
}

fn forms(generation: u8) -> Vec<Form> {
    [(SHORT, 3_usize), (LONG, 10)]
        .into_iter()
        .map(|(target, length)| Form {
            target,
            kind: KIND,
            data: (0..length)
                .map(|index| generation * 20 + index as u8)
                .collect(),
        })
        .collect()
}

fn request(window: Window, target: Atom) -> Request {
    Request {
        requestor: window,
        selection: SELECTION,
        target,
        property: PROPERTY,
        time: 0,
    }
}

#[derive(Default)]
struct Requestors {
    owned: Option<u8>,
    generation: u8,
    reading: BTreeMap<Window, (Vec<u8>, Vec<u8>)>,
    watched: BTreeSet<Window>,
}

impl Requestors {
    fn play(&mut self, serving: &mut Serving, next: Move, now: Instant) {
        match next {
            Move::Ask(window, target) => self.ask(serving, window, target, now),
            Move::Delete(window) => self.delete(serving, window, now),
            Move::Gone(window) => {
                assert!(serving.step(Event::WindowGone(window), now).is_empty());
                self.reading.remove(&window);
                self.watched.remove(&window);
            }
            Move::Lose => {
                let cleared = Event::Cleared { still_owner: false };
                assert!(serving.step(cleared, now).is_empty());
                self.owned = None;
            }
            Move::StaleClear => {
                let cleared = Event::Cleared { still_owner: true };
                assert!(serving.step(cleared, now).is_empty());
            }
            Move::CopyAgain => {
                self.generation += 1;
                self.owned = Some(self.generation);
                serving.offer(forms(self.generation), None);
            }
        }
    }

    fn ask(&mut self, serving: &mut Serving, window: Window, target: Atom, now: Instant) {
        self.reading.remove(&window);
        let actions = serving.step(Event::Requested(request(window, target)), now);
        let answers: Vec<Option<Atom>> = actions
            .iter()
            .filter_map(|action| match action {
                Action::Answer { property, .. } => Some(*property),
                Action::Watch(_)
                | Action::Unwatch(_)
                | Action::WriteBytes { .. }
                | Action::WriteWords { .. } => None,
            })
            .collect();
        let offered = self
            .owned
            .filter(|_| [TARGETS, SHORT, LONG].contains(&target));
        assert_eq!(
            answers,
            [offered.map(|_| PROPERTY)],
            "one answer per request"
        );
        for action in actions {
            match action {
                Action::Watch(watched) => {
                    self.watched.insert(watched);
                }
                Action::Unwatch(watched) => {
                    self.watched.remove(&watched);
                }
                Action::WriteBytes { data, span, .. } => {
                    assert_eq!(target, SHORT);
                    assert_eq!(&data[span], &forms(self.generation)[0].data[..]);
                }
                Action::WriteWords { kind, words, .. } if target == TARGETS => {
                    assert_eq!(kind, ATOM_LIST);
                    assert_eq!(words, [TARGETS, SHORT, LONG]);
                }
                Action::WriteWords { kind, words, .. } => {
                    assert_eq!((target, kind), (LONG, INCR));
                    assert!(self.watched.contains(&window), "watch before INCR");
                    let whole = forms(self.generation)[1].data.to_vec();
                    assert_eq!(words, [whole.len() as u32]);
                    self.reading.insert(window, (whole, Vec::new()));
                }
                Action::Answer { .. } => {}
            }
        }
    }

    fn delete(&mut self, serving: &mut Serving, window: Window, now: Instant) {
        let deleted = Event::PropertyDeleted {
            window,
            property: PROPERTY,
        };
        let actions = serving.step(deleted, now);
        let Some((whole, mut read)) = self.reading.remove(&window) else {
            assert!(actions.is_empty(), "no transfer, nothing to do");
            return;
        };
        let mut finished = false;
        for action in actions {
            match action {
                Action::WriteBytes { data, span, .. } => {
                    assert!(span.len() <= CHUNK);
                    finished = span.is_empty();
                    read.extend_from_slice(&data[span]);
                }
                Action::Unwatch(watched) => {
                    assert!(finished, "unwatched only after the last chunk");
                    self.watched.remove(&watched);
                }
                Action::Watch(_) | Action::WriteWords { .. } | Action::Answer { .. } => {
                    panic!("a delete only writes chunks")
                }
            }
        }
        assert!(whole.starts_with(&read), "chunks arrive in order");
        if finished {
            assert_eq!(read, whole, "the empty chunk comes after every byte");
            return;
        }
        self.reading.insert(window, (whole, read));
    }

    fn check(&self, serving: &Serving) {
        let reading: BTreeSet<Window> = self.reading.keys().copied().collect();
        assert_eq!(self.watched, reading, "watched exactly while reading");
        assert_eq!(serving.deadline().is_some(), !reading.is_empty());
        assert_eq!(
            serving.finished(),
            self.owned.is_none() && reading.is_empty()
        );
    }
}

#[test]
fn every_order_of_events_delivers_whole_copies_and_cleans_up() {
    let now = Instant::now();
    for order in 0..MOVES.len().pow(DEPTH) {
        let mut serving = serving();
        let mut requestors = Requestors::default();
        requestors.play(&mut serving, Move::CopyAgain, now);
        let mut rest = order;
        let mut played = Vec::new();
        for _ in 0..DEPTH {
            let next = MOVES[rest % MOVES.len()];
            rest /= MOVES.len();
            played.push(next);
            requestors.play(&mut serving, next, now);
            requestors.check(&serving);
        }
        let unfinished: Vec<Window> = requestors.reading.keys().copied().collect();
        for window in unfinished {
            while requestors.reading.contains_key(&window) {
                requestors.delete(&mut serving, window, now);
            }
        }
        requestors.play(&mut serving, Move::Lose, now);
        assert!(serving.finished(), "left work behind after {played:?}");
    }
}

#[test]
fn a_second_copy_does_not_change_a_transfer_that_is_running() {
    let now = Instant::now();
    let mut serving = serving();
    let mut requestors = Requestors::default();
    let moves = [
        Move::CopyAgain,
        Move::Ask(FIRST, LONG),
        Move::Delete(FIRST),
        Move::CopyAgain,
        Move::Ask(SECOND, LONG),
        Move::Delete(FIRST),
        Move::Delete(SECOND),
    ];
    for next in moves {
        requestors.play(&mut serving, next, now);
    }
    assert_eq!(requestors.reading[&FIRST].0, forms(1)[1].data.to_vec());
    assert_eq!(requestors.reading[&SECOND].0, forms(2)[1].data.to_vec());
}

#[test]
fn a_requestor_that_stops_reading_is_dropped() {
    let start = Instant::now();
    let mut serving = serving();
    serving.offer(forms(1), None);
    serving.step(Event::Requested(request(FIRST, LONG)), start);
    serving.step(Event::Cleared { still_owner: false }, start);

    let early = start + STALL_LIMIT - Duration::from_millis(1);
    assert!(serving.drop_stalled(early).is_empty());
    assert!(!serving.finished());
    assert_eq!(serving.deadline(), Some(start + STALL_LIMIT));

    assert_eq!(
        serving.drop_stalled(start + STALL_LIMIT),
        [Action::Unwatch(FIRST)]
    );
    assert!(serving.finished());
    assert_eq!(serving.deadline(), None);
}

#[test]
fn an_offer_with_a_time_limit_is_refused_after_it() {
    let start = Instant::now();
    let until = start + Duration::from_secs(5);
    let cases = [
        (start, false, Some(PROPERTY)),
        (until - Duration::from_millis(1), false, Some(PROPERTY)),
        (until, true, None),
        (until + Duration::from_secs(1), true, None),
    ];
    for (now, expired, property) in cases {
        let mut serving = serving();
        serving.offer(forms(1), Some(until));
        let asked = request(FIRST, SHORT);
        let actions = serving.step(Event::Requested(asked), now);
        assert_eq!(serving.expired(now), expired);
        assert_eq!(
            actions.last(),
            Some(&Action::Answer {
                request: asked,
                property
            })
        );
    }
}

#[test]
fn a_request_without_a_property_or_for_another_selection_is_handled() {
    let now = Instant::now();
    let unnamed = Request {
        property: 0,
        ..request(FIRST, SHORT)
    };
    let primary = Request {
        selection: SELECTION + 100,
        ..request(FIRST, SHORT)
    };
    let cases = [(unnamed, Some(SHORT)), (primary, None)];
    for (asked, property) in cases {
        let mut serving = serving();
        serving.offer(forms(1), None);
        let actions = serving.step(Event::Requested(asked), now);
        assert_eq!(
            actions.last(),
            Some(&Action::Answer {
                request: asked,
                property
            })
        );
    }
}
