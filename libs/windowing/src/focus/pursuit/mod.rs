use std::time::Duration;

use qol_platform::{Press, Presses};

use super::{FocusCall, FocusMachine, FocusReply, Step, Wait};

const MARK_SLACK: Duration = Duration::from_millis(25);
const SWITCH_LATENCY: Duration = Duration::from_millis(150);
const SAME_PRESS: Duration = Duration::from_millis(20);

pub const fn millis<const N: usize>(steps: [u64; N]) -> [Duration; N] {
    let mut durations = [Duration::ZERO; N];
    let mut index = 0;
    while index < N {
        durations[index] = Duration::from_millis(steps[index]);
        index += 1;
    }
    durations
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lead {
    Assert,
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rival {
    Requester,
    Displaced,
    Third,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Front {
    Target,
    Other(Rival),
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Seen {
    pub at: Duration,
    pub front: Front,
    pub presses: Option<Presses>,
    pub pointer_on_target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lacks {
    Platform,
    DisplayServer,
    AppTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    Unsupported(Lacks),
    NoSuchTarget,
    NotTrusted,
    AssertFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum End {
    Settled,
    Unwatched,
    Yielded(Press),
    Superseded,
    TargetGone,
    NeverAppeared,
    Lost(Rival),
    Refused(Refusal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cadence {
    pub looks: &'static [Duration],
    pub undo_window: Duration,
}

impl Cadence {
    pub const UNWATCHED: Cadence = Cadence {
        looks: &[],
        undo_window: Duration::ZERO,
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pursuit {
    lead: Lead,
    looks: &'static [Duration],
    undo_window: Duration,
    state: State,
    looked: usize,
    asserts: u8,
    front_at: Option<Duration>,
    present: bool,
    front_last: bool,
    losses: u8,
    pointer_press: Option<PointerPress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PointerPress {
    at: Duration,
    on_target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Start,
    Asserted(Then),
    Waiting,
    Looking,
    Ended(End),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Then {
    Watch,
    Stop,
}

type Move = (State, Step<End>);

fn end(outcome: End) -> Move {
    (State::Ended(outcome), Step::End(outcome))
}

fn looks_within(looks: &'static [Duration], patience: Duration) -> &'static [Duration] {
    let mut due = Duration::ZERO;
    let kept = looks
        .iter()
        .take_while(|gap| {
            due = due.saturating_add(**gap);
            due <= patience
        })
        .count();
    &looks[..kept]
}

impl Pursuit {
    pub fn new(lead: Lead, cadence: Cadence, patience: Duration) -> Self {
        Self {
            lead,
            looks: looks_within(cadence.looks, patience),
            undo_window: cadence.undo_window,
            state: State::Start,
            looked: 0,
            asserts: 0,
            front_at: None,
            present: false,
            front_last: false,
            losses: 0,
            pointer_press: None,
        }
    }

    pub fn asserts(&self) -> u8 {
        self.asserts
    }

    fn looks_left(&self) -> bool {
        self.looked < self.looks.len()
    }

    fn assert(&mut self, then: Then) -> Move {
        let attempt = self.asserts;
        self.asserts = self.asserts.saturating_add(1);
        (
            State::Asserted(then),
            Step::Call(FocusCall::Assert(attempt)),
        )
    }

    fn assert_and_keep_watching(&mut self) -> Move {
        let then = if self.looks_left() {
            Then::Watch
        } else {
            Then::Stop
        };
        self.assert(then)
    }

    fn watch(&mut self, without_looks: End) -> Move {
        match self.looks.get(self.looked) {
            Some(gap) => {
                self.looked += 1;
                (State::Waiting, Step::Call(FocusCall::Wait(*gap)))
            }
            None => end(without_looks),
        }
    }

    fn note_pointer_press(&mut self, seen: &Seen) {
        let Some(at) = seen.presses.and_then(|presses| presses.pointer) else {
            return;
        };
        let noted = self
            .pointer_press
            .is_some_and(|press| at <= press.at.saturating_add(SAME_PRESS));
        if !noted {
            self.pointer_press = Some(PointerPress {
                at,
                on_target: seen.pointer_on_target,
            });
        }
    }

    fn judge(&mut self, seen: Seen) -> Move {
        self.note_pointer_press(&seen);
        let was_front = std::mem::replace(&mut self.front_last, seen.front == Front::Target);
        match seen.front {
            Front::Target => {
                self.present = true;
                self.front_at = Some(seen.at);
                if seen.presses.is_none() || seen.at >= self.undo_window {
                    return end(End::Settled);
                }
                self.watch(End::Settled)
            }
            Front::Gone if self.present => end(End::TargetGone),
            Front::Gone => match (self.chose_elsewhere(&seen, None), self.lead) {
                (Some(press), _) => end(End::Yielded(press)),
                (None, Lead::Assert) if self.looks_left() => self.assert(Then::Watch),
                (None, _) => self.watch(End::NeverAppeared),
            },
            Front::Other(rival) => {
                self.present = true;
                if let Some(press) = self.chose_elsewhere(&seen, Some(rival)) {
                    return end(End::Yielded(press));
                }
                self.losses = self.losses.saturating_add(u8::from(was_front));
                let lost_twice = self.losses > 1 && !self.undoing(rival, seen.at);
                if lost_twice || self.lost_unheard(&seen, rival) {
                    return end(End::Lost(rival));
                }
                self.assert_and_keep_watching()
            }
        }
    }

    fn undoing(&self, rival: Rival, at: Duration) -> bool {
        matches!(rival, Rival::Requester | Rival::Displaced) && at < self.undo_window
    }

    fn chose_elsewhere(&self, seen: &Seen, rival: Option<Rival>) -> Option<Press> {
        let presses = seen.presses?;
        let floor = self.front_at.map_or(MARK_SLACK, |front| {
            front.saturating_sub(SWITCH_LATENCY).max(MARK_SLACK)
        });
        let later = |press: Option<Duration>| press.is_some_and(|at| at > floor);
        let third = rival == Some(Rival::Third);
        let pressed_on_target = self.pointer_press.is_some_and(|press| press.on_target);
        let aimed_at_target = self.front_at.is_some() && pressed_on_target && !third;
        if later(presses.pointer) && !aimed_at_target {
            return Some(Press::Pointer);
        }
        let key_missed_target = third || (self.lead == Lead::Follow && self.front_at.is_none());
        let key = presses.key.ok().flatten();
        (later(key) && key_missed_target).then_some(Press::Key)
    }

    fn lost_unheard(&self, seen: &Seen, rival: Rival) -> bool {
        let keys_unheard = seen.presses.is_some_and(|presses| presses.key.is_err());
        keys_unheard && rival == Rival::Third && self.front_at.is_some()
    }
}

impl FocusMachine for Pursuit {
    type End = End;

    fn resume(&mut self, reply: FocusReply) -> Step<End> {
        let (state, step) = match (self.state, reply) {
            (State::Ended(done), _) => end(done),
            (_, FocusReply::Refused(refusal)) => end(End::Refused(refusal)),
            (State::Start, _) => match self.lead {
                Lead::Assert => self.assert(Then::Watch),
                Lead::Follow => self.watch(End::Unwatched),
            },
            (State::Asserted(Then::Watch), FocusReply::Sent) => self.watch(End::Unwatched),
            (State::Asserted(Then::Stop), FocusReply::Sent) => end(End::Unwatched),
            (State::Asserted(_), FocusReply::Failed) => end(End::Refused(Refusal::AssertFailed)),
            (State::Waiting, FocusReply::Waited(Wait::Elapsed)) => {
                (State::Looking, Step::Call(FocusCall::Look))
            }
            (State::Waiting, FocusReply::Waited(_)) => end(End::Superseded),
            (State::Looking, FocusReply::Seen(seen)) => self.judge(seen),
            _ => end(End::Refused(Refusal::Unsupported(Lacks::Platform))),
        };
        self.state = state;
        step
    }
}

#[cfg(test)]
mod tests;
