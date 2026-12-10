use super::{pick_steps, PickStep};
use std::collections::VecDeque;

const PICKED_ID: u32 = 7;
const ACTIVATOR_CLOCK_LAGS: [u32; 4] = [0, 1, 2, 3];
const ACTIVATOR_RECHECKS: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Win {
    Picker,
    Game,
    Picked,
}

#[derive(Clone, Copy, Debug)]
enum OurCall {
    AskWindowManagerToFocus(Win),
    FocusNow(Win),
    ActivatePicked,
}

#[derive(Clone, Copy)]
enum Actor {
    Us,
    WindowManager,
    Game,
}

#[derive(Clone, Debug)]
struct Desktop {
    now: u32,
    focus: Win,
    last_focus_change: u32,
    manager_believes_active: Win,
    manager_last_focus_stamp: u32,
    manager_inbox: VecDeque<(Win, u32)>,
    game_inbox: VecDeque<u32>,
    our_calls: VecDeque<OurCall>,
    activator_rechecks_left: u8,
    activator_clock_lag: u32,
}

impl Desktop {
    fn new(calls: &[OurCall], activator_clock_lag: u32) -> Self {
        Self {
            now: 0,
            focus: Win::Picker,
            last_focus_change: 0,
            manager_believes_active: Win::Picker,
            manager_last_focus_stamp: 0,
            manager_inbox: VecDeque::new(),
            game_inbox: VecDeque::new(),
            our_calls: calls.iter().copied().collect(),
            activator_rechecks_left: 0,
            activator_clock_lag,
        }
    }

    fn set_focus(&mut self, win: Win, stamp: u32) {
        if stamp < self.last_focus_change {
            return;
        }
        self.focus = win;
        self.last_focus_change = stamp;
        self.manager_believes_active = win;
    }

    fn activator_stamp(&self) -> u32 {
        self.now.saturating_sub(self.activator_clock_lag)
    }

    fn stepped(&self, actor: Actor) -> Option<Self> {
        let mut next = self.clone();
        next.now += 1;
        let acted = match actor {
            Actor::Us => next.our_step(),
            Actor::WindowManager => next.manager_step(),
            Actor::Game => next.game_step(),
        };
        acted.then_some(next)
    }

    fn our_step(&mut self) -> bool {
        if let Some(call) = self.our_calls.pop_front() {
            match call {
                OurCall::AskWindowManagerToFocus(win) => {
                    let stamp = self.now;
                    self.manager_inbox.push_back((win, stamp));
                }
                OurCall::FocusNow(win) => {
                    let stamp = self.now;
                    self.set_focus(win, stamp);
                }
                OurCall::ActivatePicked => {
                    let stamp = self.activator_stamp();
                    self.manager_inbox.push_back((Win::Picked, stamp));
                    self.activator_rechecks_left = ACTIVATOR_RECHECKS;
                }
            }
            return true;
        }
        if self.activator_rechecks_left == 0 {
            return false;
        }
        if self.manager_believes_active == Win::Picked {
            self.activator_rechecks_left = 0;
            return true;
        }
        self.activator_rechecks_left -= 1;
        let stamp = self.activator_stamp();
        self.manager_inbox.push_back((Win::Picked, stamp));
        true
    }

    fn manager_step(&mut self) -> bool {
        let Some((win, asked_stamp)) = self.manager_inbox.pop_front() else {
            return false;
        };
        let stamp = asked_stamp.max(self.manager_last_focus_stamp);
        self.manager_last_focus_stamp = stamp;
        self.manager_believes_active = win;
        if win == Win::Game {
            self.game_inbox.push_back(stamp);
        } else {
            self.set_focus(win, stamp);
        }
        true
    }

    fn game_step(&mut self) -> bool {
        let Some(stamp) = self.game_inbox.pop_front() else {
            return false;
        };
        self.set_focus(Win::Game, stamp);
        true
    }
}

fn window_named(id: u32) -> Win {
    if id == PICKED_ID {
        Win::Picked
    } else {
        Win::Game
    }
}

fn our_calls(steps: &[PickStep]) -> Vec<OurCall> {
    let mut focus_return = Win::Game;
    let mut calls = Vec::new();
    for step in steps {
        match step {
            PickStep::HandFocusTo(id) => focus_return = window_named(*id),
            PickStep::Dismiss => {
                calls.push(OurCall::AskWindowManagerToFocus(focus_return));
                calls.push(OurCall::FocusNow(focus_return));
            }
            PickStep::Activate => calls.push(OurCall::ActivatePicked),
        }
    }
    calls
}

fn final_focus_in_every_order(calls: &[OurCall], activator_clock_lag: u32) -> Vec<Win> {
    let mut ends = Vec::new();
    let mut pending = vec![Desktop::new(calls, activator_clock_lag)];
    while let Some(state) = pending.pop() {
        let next: Vec<Desktop> = [Actor::Us, Actor::WindowManager, Actor::Game]
            .into_iter()
            .filter_map(|actor| state.stepped(actor))
            .collect();
        if next.is_empty() {
            ends.push(state.focus);
        }
        pending.extend(next);
    }
    ends
}

#[test]
fn the_fix_leaves_focus_on_the_picked_window_in_every_order() {
    let calls = our_calls(&pick_steps(true, Some(PICKED_ID)));
    for lag in ACTIVATOR_CLOCK_LAGS {
        let ends = final_focus_in_every_order(&calls, lag);
        let lost = ends.iter().filter(|focus| **focus != Win::Picked).count();
        assert!(!ends.is_empty(), "lag {lag}: no order ran to the end");
        assert_eq!(
            lost,
            0,
            "activator clock {lag} behind: {lost} of {} orders end off the picked window",
            ends.len()
        );
    }
}

#[test]
fn the_old_order_lost_focus_to_the_game_only_when_the_clocks_disagreed() {
    let old_calls = our_calls(&[PickStep::Dismiss, PickStep::Activate]);
    let game_wins_some_order =
        |lag: u32| final_focus_in_every_order(&old_calls, lag).contains(&Win::Game);
    assert!(
        !game_wins_some_order(0),
        "with agreeing clocks the old order always reached the picked window"
    );
    assert!(
        ACTIVATOR_CLOCK_LAGS.into_iter().any(game_wins_some_order),
        "the model must reproduce the focus loss the live trace showed"
    );
}
