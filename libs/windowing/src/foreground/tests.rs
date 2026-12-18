use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use qol_platform::InputMark;
use qol_sync::Mutex;

use super::platform::{Asserted, Looked, Strategy};
use super::worker::Worker;
use super::{AppTarget, Event, Handed, Hazard, Observer, Request, Target, Ticket};
use crate::focus::{Cadence, End, Front, Lacks, Lead, Refusal, Rival, Seen};
use crate::WindowId;

const LIMIT: Duration = Duration::from_secs(10);
const INSTANT_LOOKS: [Duration; 4] = [Duration::ZERO; 4];
const INSTANT: Cadence = Cadence {
    looks: &INSTANT_LOOKS,
    undo_window: Duration::ZERO,
};

struct Script {
    fronts: Mutex<VecDeque<Front>>,
    gates: Mutex<VecDeque<(Sender<()>, Receiver<()>)>>,
    asserted: Mutex<Vec<(Option<u32>, u8)>>,
    handed: Mutex<Vec<u32>>,
    connect_fails: AtomicBool,
}

struct Scripted {
    script: Arc<Script>,
}

struct ScriptedAim {
    pid: Option<u32>,
}

impl Strategy for Scripted {
    type Aim = ScriptedAim;

    const SETTLE: Duration = Duration::ZERO;
    const HAND_BACK_FRESH_FOR: Duration = Duration::MAX;

    fn connect() -> Result<Self, Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn front_self() -> Result<(), Refusal> {
        Err(Refusal::Unsupported(Lacks::Platform))
    }

    fn cadence(&self, _lead: Lead, _hazard: Hazard) -> Cadence {
        INSTANT
    }

    fn aim(&mut self, target: &Target, _lead: Lead) -> Result<ScriptedAim, Refusal> {
        match target {
            Target::App(AppTarget::Pid(pid)) => Ok(ScriptedAim { pid: Some(*pid) }),
            Target::App(AppTarget::Id(_)) => Err(Refusal::NoSuchTarget),
            Target::Window(_) => Ok(ScriptedAim { pid: None }),
        }
    }

    fn pid(&self, aim: &ScriptedAim) -> Option<u32> {
        aim.pid
    }

    fn assert(
        &mut self,
        aim: &mut ScriptedAim,
        attempt: u8,
        _detail: bool,
    ) -> Result<Asserted, Refusal> {
        let gate = self.script.gates.lock().pop_front();
        if let Some((entered, open)) = gate {
            let _ = entered.send(());
            let _ = open.recv_timeout(LIMIT);
        }
        self.script.asserted.lock().push((aim.pid, attempt));
        Ok(Asserted::default())
    }

    fn look(&mut self, _aim: &mut ScriptedAim, mark: &InputMark, _detail: bool) -> Looked {
        let front = self
            .script
            .fronts
            .lock()
            .pop_front()
            .unwrap_or(Front::Target);
        Looked {
            seen: Seen {
                at: mark.elapsed(),
                front,
                presses: None,
                pointer_on_target: false,
            },
            facts: Vec::new(),
        }
    }

    fn hand_back(&mut self, pid: u32) -> Result<(), Refusal> {
        self.script.handed.lock().push(pid);
        Ok(())
    }

    fn lacks_trust(&self) -> bool {
        false
    }
}

struct Gate {
    entered: Receiver<()>,
    open: Sender<()>,
}

impl Gate {
    fn wait_until_entered(&self) {
        self.entered
            .recv_timeout(LIMIT)
            .expect("the gated assert was never reached");
    }

    fn open(self) {
        let _ = self.open.send(());
    }
}

struct Bench {
    worker: Worker<Scripted>,
    script: Arc<Script>,
    events: Receiver<Event>,
    sink: Sender<Event>,
}

fn bench() -> Bench {
    let script = Arc::new(Script {
        fronts: Mutex::new(VecDeque::new()),
        gates: Mutex::new(VecDeque::new()),
        asserted: Mutex::new(Vec::new()),
        handed: Mutex::new(Vec::new()),
        connect_fails: AtomicBool::new(false),
    });
    let (sink, events) = mpsc::channel();
    let connecting = Arc::clone(&script);
    let worker = Worker::new(move || {
        if connecting.connect_fails.swap(false, Ordering::SeqCst) {
            return Err(Refusal::Unsupported(Lacks::DisplayServer));
        }
        Ok(Scripted {
            script: Arc::clone(&connecting),
        })
    });
    Bench {
        worker,
        script,
        events,
        sink,
    }
}

fn window(id: u32) -> Target {
    Target::Window(WindowId::from_u32(id))
}

fn app(pid: u32) -> Target {
    Target::App(AppTarget::Pid(pid))
}

fn end_of(events: &[Event], ticket: Ticket) -> Option<(End, u8)> {
    events.iter().find_map(|event| {
        if let Event::Ended {
            ticket: ended,
            end,
            asserts,
            ..
        } = event
        {
            (*ended == ticket).then_some((*end, *asserts))
        } else {
            None
        }
    })
}

fn handed(events: &[Event]) -> Vec<(u32, Handed)> {
    events
        .iter()
        .filter_map(|event| {
            if let Event::Handed { pid, outcome } = event {
                Some((*pid, *outcome))
            } else {
                None
            }
        })
        .collect()
}

impl Bench {
    fn observer(&self) -> Box<dyn Observer> {
        let sink = self.sink.clone();
        Box::new(move |event: &Event| {
            let _ = sink.send(event.clone());
        })
    }

    fn request_as(&self, target: Target, lead: Lead) -> Ticket {
        let request = Request {
            target,
            lead,
            hazard: Hazard::None,
            patience: Duration::MAX,
        };
        self.worker.request(request, self.observer())
    }

    fn request(&self, target: Target) -> Ticket {
        self.request_as(target, Lead::Assert)
    }

    fn gate(&self) -> Gate {
        let (entered_by_worker, entered) = mpsc::channel();
        let (open, opened_for_worker) = mpsc::channel();
        self.script
            .gates
            .lock()
            .push_back((entered_by_worker, opened_for_worker));
        Gate { entered, open }
    }

    fn until_ended(&self, ticket: Ticket) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            let event = self
                .events
                .recv_timeout(LIMIT)
                .unwrap_or_else(|_| panic!("request {} never ended", ticket.number()));
            let done = matches!(&event, Event::Ended { ticket: ended, .. } if *ended == ticket);
            events.push(event);
            if done {
                return events;
            }
        }
    }

    fn asserted(&self) -> Vec<(Option<u32>, u8)> {
        self.script.asserted.lock().clone()
    }
}

#[test]
fn a_request_asserts_once_and_settles_when_the_target_takes_the_front() {
    let bench = bench();
    let ticket = bench.request(window(1));
    let events = bench.until_ended(ticket);
    assert_eq!(end_of(&events, ticket), Some((End::Settled, 1)));
    assert_eq!(bench.worker.wait(ticket, LIMIT), Some(End::Settled));
    assert_eq!(bench.worker.wait(Ticket(999), Duration::ZERO), None);
}

#[test]
fn a_target_seen_behind_is_asserted_again_until_it_is_front() {
    let bench = bench();
    bench
        .script
        .fronts
        .lock()
        .extend([Front::Other(Rival::Unknown), Front::Target]);
    let ticket = bench.request(app(7));
    let events = bench.until_ended(ticket);
    assert_eq!(end_of(&events, ticket), Some((End::Settled, 2)));
    assert_eq!(bench.asserted(), vec![(Some(7), 0), (Some(7), 1)]);
}

#[test]
fn a_followed_target_is_asserted_only_when_it_shows_up_behind() {
    let cases: [(&str, &[Front], u8); 2] = [
        ("front on its own", &[Front::Target], 0),
        (
            "behind first",
            &[Front::Other(Rival::Unknown), Front::Target],
            1,
        ),
    ];
    for (case, fronts, asserts) in cases {
        let bench = bench();
        bench.script.fronts.lock().extend(fronts.iter().copied());
        let ticket = bench.request_as(window(1), Lead::Follow);
        let events = bench.until_ended(ticket);
        assert_eq!(
            end_of(&events, ticket),
            Some((End::Settled, asserts)),
            "case: {case}"
        );
    }
}

#[test]
fn a_newer_request_ends_the_one_being_watched_without_another_assert() {
    let bench = bench();
    let gate = bench.gate();
    let first = bench.request(window(1));
    gate.wait_until_entered();
    let second = bench.request(app(2));
    gate.open();
    let events = bench.until_ended(second);
    assert_eq!(end_of(&events, first), Some((End::Superseded, 1)));
    assert_eq!(end_of(&events, second), Some((End::Settled, 1)));
    assert_eq!(bench.asserted(), vec![(None, 0), (Some(2), 0)]);
}

#[test]
fn a_request_queued_behind_a_newer_one_is_never_asserted() {
    let bench = bench();
    let gate = bench.gate();
    let watched = bench.request(window(1));
    gate.wait_until_entered();
    let skipped = bench.request(app(2));
    let last = bench.request(app(3));
    gate.open();
    let events = bench.until_ended(last);
    assert_eq!(end_of(&events, watched), Some((End::Superseded, 1)));
    assert_eq!(end_of(&events, skipped), Some((End::Superseded, 0)));
    assert_eq!(end_of(&events, last), Some((End::Settled, 1)));
    assert_eq!(bench.asserted(), vec![(None, 0), (Some(3), 0)]);
}

#[test]
fn a_cancel_drained_together_with_its_request_still_lets_the_first_assert_run() {
    let bench = bench();
    let gate = bench.gate();
    let watched = bench.request(window(1));
    gate.wait_until_entered();
    let cancelled = bench.request(app(7));
    bench.worker.cancel_pending();
    gate.open();
    let events = bench.until_ended(cancelled);
    assert_eq!(end_of(&events, watched), Some((End::Superseded, 1)));
    assert_eq!(end_of(&events, cancelled), Some((End::Superseded, 1)));
    assert_eq!(bench.asserted(), vec![(None, 0), (Some(7), 0)]);
}

#[test]
fn a_cancel_ends_only_the_request_whose_ticket_it_names() {
    let bench = bench();
    let done = bench.request(window(1));
    bench.until_ended(done);

    let gate = bench.gate();
    let kept = bench.request(window(2));
    gate.wait_until_entered();
    bench.worker.cancel(done);
    gate.open();
    assert_eq!(
        end_of(&bench.until_ended(kept), kept),
        Some((End::Settled, 1))
    );

    let gate = bench.gate();
    let cancelled = bench.request(window(3));
    gate.wait_until_entered();
    bench.worker.cancel(cancelled);
    gate.open();
    assert_eq!(
        end_of(&bench.until_ended(cancelled), cancelled),
        Some((End::Superseded, 1))
    );
}

#[test]
fn a_hand_back_never_ends_the_watched_request_and_loses_to_another_target() {
    let bench = bench();
    let gate = bench.gate();
    let watched = bench.request(app(7));
    gate.wait_until_entered();
    bench.worker.hand_back(9, bench.observer());
    bench.worker.hand_back(7, bench.observer());
    gate.open();
    let events = bench.until_ended(watched);
    assert_eq!(end_of(&events, watched), Some((End::Settled, 1)));
    assert_eq!(
        handed(&events),
        vec![(9, Handed::Outranked), (7, Handed::Front)]
    );
    assert_eq!(*bench.script.handed.lock(), vec![7]);
}

#[test]
fn a_hand_back_with_nothing_watched_reaches_the_strategy() {
    let bench = bench();
    bench.worker.hand_back(5, bench.observer());
    assert_eq!(
        bench.events.recv_timeout(LIMIT),
        Ok(Event::Handed {
            pid: 5,
            outcome: Handed::Front
        })
    );
    assert_eq!(*bench.script.handed.lock(), vec![5]);
}

#[test]
fn a_strategy_that_cannot_connect_refuses_the_request_and_is_tried_again() {
    let bench = bench();
    bench.script.connect_fails.store(true, Ordering::SeqCst);
    let refused = bench.request(window(1));
    assert_eq!(
        end_of(&bench.until_ended(refused), refused),
        Some((End::Refused(Refusal::Unsupported(Lacks::DisplayServer)), 0))
    );
    let next = bench.request(window(1));
    assert_eq!(
        end_of(&bench.until_ended(next), next),
        Some((End::Settled, 1))
    );
}

#[test]
fn a_target_the_strategy_cannot_aim_at_is_refused_without_an_assert() {
    let bench = bench();
    let ticket = bench.request(Target::App(AppTarget::Id("missing".to_string())));
    assert_eq!(
        end_of(&bench.until_ended(ticket), ticket),
        Some((End::Refused(Refusal::NoSuchTarget), 0))
    );
    assert!(bench.asserted().is_empty());
}

#[test]
fn an_observer_that_panics_costs_only_its_own_request() {
    let bench = bench();
    let request = Request {
        target: window(1),
        lead: Lead::Assert,
        hazard: Hazard::None,
        patience: Duration::MAX,
    };
    let broken = bench.worker.request(
        request,
        Box::new(|_: &Event| {
            panic!("an observer that always fails");
        }),
    );
    assert_eq!(
        bench.worker.wait(broken, LIMIT),
        Some(End::Refused(Refusal::AssertFailed))
    );
    let next = bench.request(window(2));
    assert_eq!(
        end_of(&bench.until_ended(next), next),
        Some((End::Settled, 1))
    );
}
