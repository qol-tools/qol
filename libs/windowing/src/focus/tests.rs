use std::collections::VecDeque;
use std::time::Duration;

use super::*;

struct Scripted {
    replies: VecDeque<FocusReply>,
    calls: Vec<FocusCall>,
}

impl FocusOps for Scripted {
    fn perform(&mut self, call: FocusCall) -> FocusReply {
        self.calls.push(call);
        self.replies.pop_front().unwrap_or(FocusReply::Unsupported)
    }
}

fn scripted<M: FocusMachine>(machine: M, replies: &[FocusReply]) -> (M::End, Vec<FocusCall>) {
    let mut ops = Scripted {
        replies: replies.iter().copied().collect(),
        calls: Vec::new(),
    };
    let end = run(machine, &mut ops);
    (end, ops.calls)
}

const POPUP: u32 = 10;
const GAME: u32 = 20;
const PICKED: u32 = 30;

fn wait(ms: u64) -> FocusCall {
    FocusCall::Wait(Duration::from_millis(ms))
}

#[test]
fn a_hand_back_calls_the_desktop_in_order_and_reports_its_end() {
    use FocusCall::*;
    use FocusReply::{Failed, Sent, Window};
    let to_game = FocusTarget::Window(GAME);
    let cases: [(&str, Vec<FocusReply>, HandBackEnd, Vec<FocusCall>); 5] = [
        (
            "focus moved on: nothing is handed and the return is kept",
            vec![Window(Some(GAME))],
            HandBackEnd::NotHolding,
            vec![InputFocus],
        ),
        (
            "focus query failed: treated as not holding",
            vec![Failed],
            HandBackEnd::NotHolding,
            vec![InputFocus],
        ),
        (
            "holding with a return: activate it, then focus it",
            vec![Window(Some(POPUP)), Window(Some(GAME)), Sent, Sent],
            HandBackEnd::Returned {
                target: to_game,
                activated: true,
                focused: true,
            },
            vec![
                InputFocus,
                TakeFocusReturn,
                RequestActivation(GAME),
                SetInputFocus(to_game),
            ],
        ),
        (
            "holding with no return: focus the pointer root, ask no window manager",
            vec![Window(Some(POPUP)), Window(None), Sent],
            HandBackEnd::Returned {
                target: FocusTarget::PointerRoot,
                activated: false,
                focused: true,
            },
            vec![
                InputFocus,
                TakeFocusReturn,
                SetInputFocus(FocusTarget::PointerRoot),
            ],
        ),
        (
            "a failed activation still sets focus directly",
            vec![Window(Some(POPUP)), Window(Some(GAME)), Failed, Failed],
            HandBackEnd::Returned {
                target: to_game,
                activated: false,
                focused: false,
            },
            vec![
                InputFocus,
                TakeFocusReturn,
                RequestActivation(GAME),
                SetInputFocus(to_game),
            ],
        ),
    ];
    for (case, replies, end, calls) in cases {
        assert_eq!(
            scripted(HandBack::new(POPUP), &replies),
            (end, calls),
            "case: {case}"
        );
    }
}

#[test]
fn an_activation_asks_until_the_window_is_active_then_parks() {
    use FocusCall::{ActiveWindow, RequestActivation};
    use FocusReply::{Failed, Sent, Waited, Window};
    let elapsed = Waited(Wait::Elapsed);
    let cases: [(&str, Vec<FocusReply>, ActivationEnd, Vec<FocusCall>); 5] = [
        (
            "active at the first check",
            vec![Sent, elapsed, Window(Some(PICKED))],
            ActivationEnd::Parked,
            vec![RequestActivation(PICKED), wait(16), ActiveWindow],
        ),
        (
            "another window active: ask again and wait the next step",
            vec![
                Sent,
                elapsed,
                Window(Some(GAME)),
                Sent,
                elapsed,
                Window(Some(PICKED)),
            ],
            ActivationEnd::Parked,
            vec![
                RequestActivation(PICKED),
                wait(16),
                ActiveWindow,
                RequestActivation(PICKED),
                wait(24),
                ActiveWindow,
            ],
        ),
        (
            "a newer request ends the wait",
            vec![Sent, Waited(Wait::Newer(GAME))],
            ActivationEnd::Newer(GAME),
            vec![RequestActivation(PICKED), wait(16)],
        ),
        (
            "a failed request ends the activator",
            vec![Failed],
            ActivationEnd::Dead,
            vec![RequestActivation(PICKED)],
        ),
        (
            "closed requests end the activator",
            vec![Sent, Waited(Wait::Closed)],
            ActivationEnd::Dead,
            vec![RequestActivation(PICKED), wait(16)],
        ),
    ];
    for (case, replies, end, calls) in cases {
        assert_eq!(
            scripted(Activation::new(PICKED), &replies),
            (end, calls),
            "case: {case}"
        );
    }
}

#[test]
fn an_activation_that_never_sees_its_window_parks_after_the_last_step() {
    let mut replies = vec![FocusReply::Sent];
    for _ in REASSERT_STEPS_MS {
        replies.extend([
            FocusReply::Waited(Wait::Elapsed),
            FocusReply::Window(Some(GAME)),
            FocusReply::Sent,
        ]);
    }
    let (end, calls) = scripted(Activation::new(PICKED), &replies);
    assert_eq!(end, ActivationEnd::Parked);
    let requests = calls
        .iter()
        .filter(|call| **call == FocusCall::RequestActivation(PICKED))
        .count();
    assert_eq!(requests, REASSERT_STEPS_MS.len() + 1);
    let waits: Vec<FocusCall> = REASSERT_STEPS_MS.into_iter().map(wait).collect();
    let made: Vec<FocusCall> = calls
        .into_iter()
        .filter(|call| matches!(call, FocusCall::Wait(_)))
        .collect();
    assert_eq!(made, waits);
}
