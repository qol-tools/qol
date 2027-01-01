use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const STALL_LIMIT: Duration = Duration::from_secs(30);

pub type Atom = u32;
pub type Window = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names {
    pub selection: Atom,
    pub targets: Atom,
    pub atom_list: Atom,
    pub incr: Atom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Form {
    pub target: Atom,
    pub kind: Atom,
    pub data: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub requestor: Window,
    pub selection: Atom,
    pub target: Atom,
    pub property: Atom,
    pub time: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Requested(Request),
    PropertyDeleted { window: Window, property: Atom },
    WindowGone(Window),
    Cleared { still_owner: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Watch(Window),
    Unwatch(Window),
    WriteBytes {
        window: Window,
        property: Atom,
        kind: Atom,
        data: Arc<[u8]>,
        span: Range<usize>,
    },
    WriteWords {
        window: Window,
        property: Atom,
        kind: Atom,
        words: Vec<u32>,
    },
    Answer {
        request: Request,
        property: Option<Atom>,
    },
}

struct Offer {
    forms: Vec<Form>,
    until: Option<Instant>,
}

struct Transfer {
    window: Window,
    property: Atom,
    kind: Atom,
    data: Arc<[u8]>,
    sent: usize,
    touched: Instant,
}

pub struct Serving {
    names: Names,
    chunk: usize,
    offer: Option<Offer>,
    transfers: Vec<Transfer>,
}

impl Serving {
    pub fn new(names: Names, chunk: usize) -> Self {
        Self {
            names,
            chunk: chunk.max(1),
            offer: None,
            transfers: Vec::new(),
        }
    }

    pub fn offer(&mut self, forms: Vec<Form>, until: Option<Instant>) {
        self.offer = Some(Offer { forms, until });
    }

    pub fn withdraw(&mut self) {
        self.offer = None;
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.offer
            .as_ref()
            .and_then(|offer| offer.until)
            .is_some_and(|until| until <= now)
    }

    pub fn finished(&self) -> bool {
        self.offer.is_none() && self.transfers.is_empty()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.transfers
            .iter()
            .map(|transfer| transfer.touched + STALL_LIMIT)
            .min()
    }

    pub fn step(&mut self, event: Event, now: Instant) -> Vec<Action> {
        let mut actions = self.drop_stalled(now);
        match event {
            Event::Requested(request) => self.requested(request, now, &mut actions),
            Event::PropertyDeleted { window, property } => {
                self.advance(window, property, now, &mut actions)
            }
            Event::WindowGone(window) => {
                self.transfers.retain(|transfer| transfer.window != window)
            }
            Event::Cleared { still_owner: false } => self.withdraw(),
            Event::Cleared { still_owner: true } => {}
        }
        actions
    }

    pub fn drop_stalled(&mut self, now: Instant) -> Vec<Action> {
        let stalled = |transfer: &Transfer| now >= transfer.touched + STALL_LIMIT;
        let mut windows: Vec<Window> = self
            .transfers
            .iter()
            .filter(|transfer| stalled(transfer))
            .map(|transfer| transfer.window)
            .collect();
        self.transfers.retain(|transfer| !stalled(transfer));
        windows.sort_unstable();
        windows.dedup();
        let mut actions = Vec::new();
        for window in windows {
            self.unwatch_if_idle(window, &mut actions);
        }
        actions
    }

    fn requested(&mut self, request: Request, now: Instant, actions: &mut Vec<Action>) {
        let property = match request.property {
            0 => request.target,
            named => named,
        };
        let before = self.transfers.len();
        self.transfers.retain(|transfer| {
            transfer.window != request.requestor || transfer.property != property
        });
        let replaced = self.transfers.len() < before;
        let converted = self.convert(request, property, now, actions);
        actions.push(Action::Answer {
            request,
            property: converted.then_some(property),
        });
        if replaced {
            self.unwatch_if_idle(request.requestor, actions);
        }
    }

    fn convert(
        &mut self,
        request: Request,
        property: Atom,
        now: Instant,
        actions: &mut Vec<Action>,
    ) -> bool {
        if request.selection != self.names.selection || self.expired(now) {
            return false;
        }
        let Some(offer) = &self.offer else {
            return false;
        };
        let window = request.requestor;
        if request.target == self.names.targets {
            let words = std::iter::once(self.names.targets)
                .chain(offer.forms.iter().map(|form| form.target))
                .collect();
            actions.push(Action::WriteWords {
                window,
                property,
                kind: self.names.atom_list,
                words,
            });
            return true;
        }
        let Some(form) = offer
            .forms
            .iter()
            .find(|form| form.target == request.target)
        else {
            return false;
        };
        let (kind, data) = (form.kind, form.data.clone());
        if data.len() <= self.chunk {
            let span = 0..data.len();
            actions.push(Action::WriteBytes {
                window,
                property,
                kind,
                data,
                span,
            });
            return true;
        }
        actions.push(Action::Watch(window));
        actions.push(Action::WriteWords {
            window,
            property,
            kind: self.names.incr,
            words: vec![u32::try_from(data.len()).unwrap_or(u32::MAX)],
        });
        self.transfers.push(Transfer {
            window,
            property,
            kind,
            data,
            sent: 0,
            touched: now,
        });
        true
    }

    fn advance(&mut self, window: Window, property: Atom, now: Instant, actions: &mut Vec<Action>) {
        let Some(index) = self
            .transfers
            .iter()
            .position(|transfer| transfer.window == window && transfer.property == property)
        else {
            return;
        };
        let transfer = &mut self.transfers[index];
        let start = transfer.sent;
        let end = transfer.data.len().min(start + self.chunk);
        actions.push(Action::WriteBytes {
            window,
            property,
            kind: transfer.kind,
            data: transfer.data.clone(),
            span: start..end,
        });
        transfer.sent = end;
        transfer.touched = now;
        if start == end {
            self.transfers.remove(index);
            self.unwatch_if_idle(window, actions);
        }
    }

    fn unwatch_if_idle(&self, window: Window, actions: &mut Vec<Action>) {
        if self
            .transfers
            .iter()
            .all(|transfer| transfer.window != window)
        {
            actions.push(Action::Unwatch(window));
        }
    }
}

#[cfg(test)]
mod tests;
