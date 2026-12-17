mod platform;
mod worker;

use std::sync::OnceLock;
use std::time::Duration;

pub use crate::focus::{End, Front, Lacks, Lead, Refusal, Rival, Seen};
pub use qol_platform::{InputMark, Press, Presses};

use crate::WindowId;
use platform::Strategy;
use worker::Worker;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Window(WindowId),
    App(AppTarget),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AppTarget {
    Pid(u32),
    Id(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hazard {
    None,
    RequesterClosing,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Request {
    pub target: Target,
    pub lead: Lead,
    pub hazard: Hazard,
    pub patience: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Ticket(u64);

impl Ticket {
    pub fn number(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fact {
    Stack(String),
    KeyWindow(Option<u32>),
    Lookup(Duration),
    BruteForce {
        hit: bool,
        scanned: u32,
        readable: u32,
        windowish: u32,
        took: Duration,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handed {
    Front,
    Stale,
    Yielded(Press),
    Outranked,
    Refused(Refusal),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Aimed {
        ticket: Ticket,
        request: Request,
        pid: Option<u32>,
    },
    Asserted {
        ticket: Ticket,
        attempt: u8,
        at: Duration,
        took: Duration,
        forced: bool,
        stamp: Option<u32>,
        rival: Option<Rival>,
        facts: Vec<Fact>,
    },
    Seen {
        ticket: Ticket,
        seen: Seen,
        facts: Vec<Fact>,
    },
    Ended {
        ticket: Ticket,
        end: End,
        at: Duration,
        asserts: u8,
        rival: Option<Rival>,
    },
    Handed {
        pid: u32,
        outcome: Handed,
    },
}

pub trait Observer: Send + 'static {
    fn event(&mut self, event: &Event);

    fn wants_detail(&self) -> bool {
        false
    }
}

impl<F: FnMut(&Event) + Send + 'static> Observer for F {
    fn event(&mut self, event: &Event) {
        self(event)
    }
}

fn worker() -> &'static Worker<platform::Platform> {
    static WORKER: OnceLock<Worker<platform::Platform>> = OnceLock::new();
    WORKER.get_or_init(|| Worker::new(platform::Platform::connect))
}

pub fn request(request: Request, observer: impl Observer) -> Ticket {
    worker().request(request, Box::new(observer))
}

pub fn cancel(ticket: Ticket) {
    worker().cancel(ticket)
}

pub fn cancel_pending() {
    worker().cancel_pending()
}

pub fn wait(ticket: Ticket, limit: Duration) -> Option<End> {
    worker().wait(ticket, limit)
}

pub fn hand_front_back(pid: u32, observer: impl Observer) {
    worker().hand_back(pid, Box::new(observer))
}

pub fn front_self() -> Result<(), Refusal> {
    platform::Platform::front_self()
}

#[cfg(test)]
mod tests;
