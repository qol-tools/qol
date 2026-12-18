use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use qol_platform::{InputMark, Press};
use qol_sync::{Condvar, Mutex};

use super::platform::Strategy;
use super::{Event, Handed, Observer, Request, Ticket};
use crate::focus::{
    self, End, FocusCall, FocusOps, FocusReply, Front, Lead, Pursuit, Refusal, Rival, Seen, Wait,
};

const ENDS_KEPT: usize = 64;
const THREAD_NAME: &str = "qol-foreground";

type Connect<S> = Arc<dyn Fn() -> Result<S, Refusal> + Send + Sync>;

pub(super) struct Worker<S: Strategy + 'static> {
    connect: Connect<S>,
    shared: Arc<Shared>,
    jobs: Mutex<Option<Sender<Job>>>,
}

struct Shared {
    tickets: AtomicU64,
    ends: Mutex<VecDeque<(Ticket, End)>>,
    ended: Condvar,
}

enum Job {
    Request(Box<Pursued>),
    Cancel(Ticket),
    CancelPending,
    HandBack(Box<Returning>),
}

struct Pursued {
    ticket: Ticket,
    request: Request,
    mark: InputMark,
    observer: Box<dyn Observer>,
}

struct Returning {
    pid: u32,
    mark: InputMark,
    observer: Box<dyn Observer>,
}

struct Inbox {
    jobs: Receiver<Job>,
    backlog: VecDeque<Job>,
}

struct Serving<S: Strategy> {
    connect: Connect<S>,
    shared: Arc<Shared>,
    inbox: Inbox,
    strategy: Option<S>,
}

struct Session<'a, S: Strategy> {
    strategy: &'a mut S,
    aim: S::Aim,
    inbox: &'a mut Inbox,
    observer: &'a mut dyn Observer,
    ticket: Ticket,
    lead: Lead,
    pid: Option<u32>,
    mark: InputMark,
    detail: bool,
    due: Duration,
    asserted_at: Option<Duration>,
    rival: Option<Rival>,
    was_front: bool,
}

impl Shared {
    fn record(&self, ticket: Ticket, end: End) {
        let mut ends = self.ends.lock();
        if ends.len() == ENDS_KEPT {
            ends.pop_front();
        }
        ends.push_back((ticket, end));
        drop(ends);
        self.ended.notify_all();
    }
}

impl Inbox {
    fn next_job(&mut self) -> Option<Job> {
        self.backlog.pop_front().or_else(|| self.jobs.recv().ok())
    }

    fn drain(&mut self) {
        while let Ok(job) = self.jobs.try_recv() {
            self.backlog.push_back(job);
        }
    }

    fn holds_request(&self) -> bool {
        self.backlog
            .iter()
            .any(|job| matches!(job, Job::Request(_)))
    }
}

impl<S: Strategy + 'static> Worker<S> {
    pub(super) fn new(connect: impl Fn() -> Result<S, Refusal> + Send + Sync + 'static) -> Self {
        Self {
            connect: Arc::new(connect),
            shared: Arc::new(Shared {
                tickets: AtomicU64::new(0),
                ends: Mutex::new(VecDeque::new()),
                ended: Condvar::new(),
            }),
            jobs: Mutex::new(None),
        }
    }

    pub(super) fn request(&self, request: Request, observer: Box<dyn Observer>) -> Ticket {
        let mark = InputMark::now();
        let ticket = Ticket(self.shared.tickets.fetch_add(1, Ordering::Relaxed) + 1);
        self.send(Job::Request(Box::new(Pursued {
            ticket,
            request,
            mark,
            observer,
        })));
        ticket
    }

    pub(super) fn hand_back(&self, pid: u32, observer: Box<dyn Observer>) {
        let mark = InputMark::now();
        self.send(Job::HandBack(Box::new(Returning {
            pid,
            mark,
            observer,
        })));
    }

    pub(super) fn cancel(&self, ticket: Ticket) {
        self.send_if_serving(Job::Cancel(ticket));
    }

    pub(super) fn cancel_pending(&self) {
        self.send_if_serving(Job::CancelPending);
    }

    pub(super) fn wait(&self, ticket: Ticket, limit: Duration) -> Option<End> {
        let ends = self.shared.ends.lock();
        let (ends, _) = self.shared.ended.wait_timeout_while(ends, limit, |ends| {
            !ends.iter().any(|(ended, _)| *ended == ticket)
        });
        ends.iter()
            .find(|(ended, _)| *ended == ticket)
            .map(|(_, end)| *end)
    }

    fn send_if_serving(&self, job: Job) {
        if let Some(sender) = self.jobs.lock().as_ref() {
            let _ = sender.send(job);
        }
    }

    fn send(&self, job: Job) {
        let mut jobs = self.jobs.lock();
        let unsent = match jobs.as_ref() {
            Some(sender) => match sender.send(job) {
                Ok(()) => return,
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(unsent);
        self.serve(receiver);
        *jobs = Some(sender);
    }

    fn serve(&self, jobs: Receiver<Job>) {
        let connect = Arc::clone(&self.connect);
        let shared = Arc::clone(&self.shared);
        let _ = std::thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .spawn(move || {
                Serving::<S> {
                    connect,
                    shared,
                    inbox: Inbox {
                        jobs,
                        backlog: VecDeque::new(),
                    },
                    strategy: None,
                }
                .run()
            });
    }
}

fn connected<'a, S: Strategy>(
    strategy: &'a mut Option<S>,
    connect: &Connect<S>,
) -> Result<&'a mut S, Refusal> {
    if strategy.is_none() {
        *strategy = Some(connect()?);
    }
    strategy.as_mut().ok_or(Refusal::AssertFailed)
}

fn unstarted(mut pursued: Pursued, end: End) -> End {
    pursued.observer.event(&Event::Aimed {
        ticket: pursued.ticket,
        request: pursued.request.clone(),
        pid: None,
    });
    pursued.observer.event(&Event::Ended {
        ticket: pursued.ticket,
        end,
        at: pursued.mark.elapsed(),
        asserts: 0,
        rival: None,
    });
    end
}

fn hand_back<S: Strategy>(
    strategy: Result<&mut S, Refusal>,
    mut returning: Returning,
    outranked: bool,
) {
    let pressed = || {
        returning
            .mark
            .presses()
            .is_ok_and(|presses| presses.pointer.is_some())
    };
    let outcome = if outranked {
        Handed::Outranked
    } else if returning.mark.elapsed() > S::HAND_BACK_FRESH_FOR {
        Handed::Stale
    } else if pressed() {
        Handed::Yielded(Press::Pointer)
    } else {
        match strategy.and_then(|strategy| strategy.hand_back(returning.pid)) {
            Ok(()) => Handed::Front,
            Err(refusal) => Handed::Refused(refusal),
        }
    };
    returning.observer.event(&Event::Handed {
        pid: returning.pid,
        outcome,
    });
}

impl<S: Strategy> Serving<S> {
    fn run(mut self) {
        while let Some(job) = self.inbox.next_job() {
            match job {
                Job::Request(pursued) => self.pursue_guarded(*pursued),
                Job::HandBack(returning) => self.hand_back_guarded(*returning),
                Job::Cancel(_) | Job::CancelPending => {}
            }
        }
    }

    fn pursue_guarded(&mut self, pursued: Pursued) {
        let ticket = pursued.ticket;
        let end = catch_unwind(AssertUnwindSafe(|| self.pursue(pursued))).unwrap_or_else(|_| {
            self.strategy = None;
            End::Refused(Refusal::AssertFailed)
        });
        self.shared.record(ticket, end);
    }

    fn hand_back_guarded(&mut self, returning: Returning) {
        let handed = catch_unwind(AssertUnwindSafe(|| {
            hand_back(
                connected(&mut self.strategy, &self.connect),
                returning,
                false,
            )
        }));
        if handed.is_err() {
            self.strategy = None;
        }
    }

    fn pursue(&mut self, mut pursued: Pursued) -> End {
        self.inbox.drain();
        if self.inbox.holds_request() {
            return unstarted(pursued, End::Superseded);
        }
        let strategy = match connected(&mut self.strategy, &self.connect) {
            Ok(strategy) => strategy,
            Err(refusal) => return unstarted(pursued, End::Refused(refusal)),
        };
        let Request {
            ref target,
            lead,
            hazard,
            patience,
        } = pursued.request;
        let aim = match strategy.aim(target, lead) {
            Ok(aim) => aim,
            Err(refusal) => return unstarted(pursued, End::Refused(refusal)),
        };
        let pid = strategy.pid(&aim);
        let ticket = pursued.ticket;
        pursued.observer.event(&Event::Aimed {
            ticket,
            request: pursued.request.clone(),
            pid,
        });
        let mut machine = Pursuit::new(lead, strategy.cadence(lead, hazard), patience);
        let mut session = Session {
            strategy,
            aim,
            inbox: &mut self.inbox,
            detail: pursued.observer.wants_detail(),
            observer: &mut *pursued.observer,
            ticket,
            lead,
            pid,
            mark: pursued.mark,
            due: Duration::ZERO,
            asserted_at: None,
            rival: None,
            was_front: false,
        };
        let end = focus::drive(&mut machine, &mut session);
        let end = session.judged(end);
        let rival = session.rival;
        drop(session);
        pursued.observer.event(&Event::Ended {
            ticket,
            end,
            at: pursued.mark.elapsed(),
            asserts: machine.asserts(),
            rival,
        });
        end
    }
}

impl<S: Strategy> Session<'_, S> {
    fn judged(&self, end: End) -> End {
        let fruitless = matches!(end, End::Unwatched | End::NeverAppeared | End::Lost(_));
        if fruitless && !self.was_front && self.strategy.lacks_trust() {
            End::Refused(Refusal::NotTrusted)
        } else {
            end
        }
    }

    fn assert(&mut self, attempt: u8) -> FocusReply {
        let at = self.mark.elapsed();
        let outcome = self.strategy.assert(&mut self.aim, attempt, self.detail);
        let done = self.mark.elapsed();
        self.asserted_at = Some(done);
        match outcome {
            Ok(asserted) => {
                self.observer.event(&Event::Asserted {
                    ticket: self.ticket,
                    attempt,
                    at,
                    took: done.saturating_sub(at),
                    forced: asserted.forced,
                    stamp: asserted.stamp,
                    rival: self.rival,
                    facts: asserted.facts,
                });
                FocusReply::Sent
            }
            Err(refusal) => FocusReply::Refused(refusal),
        }
    }

    fn look(&mut self) -> Seen {
        let looked = self.strategy.look(&mut self.aim, &self.mark, self.detail);
        if let Front::Other(rival) = looked.seen.front {
            self.rival = Some(rival);
        }
        self.was_front |= looked.seen.front == Front::Target;
        self.observer.event(&Event::Seen {
            ticket: self.ticket,
            seen: looked.seen,
            facts: looked.facts,
        });
        looked.seen
    }

    fn wait(&mut self, gap: Duration) -> Wait {
        self.due = self.due.saturating_add(gap);
        let settled = self
            .asserted_at
            .map_or(Duration::ZERO, |at| at.saturating_add(S::SETTLE));
        let until = self.due.max(settled);
        loop {
            self.inbox.drain();
            if self.cut() {
                return Wait::Cut;
            }
            let left = until.saturating_sub(self.mark.elapsed());
            if left.is_zero() {
                return Wait::Elapsed;
            }
            match self.inbox.jobs.recv_timeout(left) {
                Ok(job) => self.inbox.backlog.push_back(job),
                Err(RecvTimeoutError::Timeout) => return Wait::Elapsed,
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(left);
                    return Wait::Elapsed;
                }
            }
        }
    }

    fn cut(&mut self) -> bool {
        while let Some(job) = self.inbox.backlog.pop_front() {
            match job {
                Job::Request(newer) => {
                    self.inbox.backlog.push_front(Job::Request(newer));
                    return true;
                }
                Job::Cancel(ticket) if ticket == self.ticket => return true,
                Job::Cancel(_) => {}
                Job::CancelPending => return true,
                Job::HandBack(returning) => {
                    let outranked = self.lead == Lead::Assert && self.pid != Some(returning.pid);
                    hand_back(Ok(&mut *self.strategy), *returning, outranked);
                }
            }
        }
        false
    }
}

impl<S: Strategy> FocusOps for Session<'_, S> {
    fn perform(&mut self, call: FocusCall) -> FocusReply {
        match call {
            FocusCall::Assert(attempt) => self.assert(attempt),
            FocusCall::Wait(gap) => FocusReply::Waited(self.wait(gap)),
            FocusCall::Look => FocusReply::Seen(self.look()),
            FocusCall::InputFocus
            | FocusCall::ActiveWindow
            | FocusCall::TakeFocusReturn
            | FocusCall::RequestActivation(_)
            | FocusCall::SetInputFocus(_) => FocusReply::Unsupported,
        }
    }
}
