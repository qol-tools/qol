use super::{pick_steps, PickStep};
use qol_desktop_sim::{
    explore, LinuxX11, Machine, OurAction, RequestStamps, Sim, SimWindow, World,
};
use qol_windowing::focus::{Activation, HandBack};

const PICKER: u32 = 1;
const GAME: u32 = 2;
const PICKED: u32 = 7;
const CLOCK_TICKS: u8 = 2;
const MAX_STATES: usize = 200_000;

fn picker_open_over_the_game(stamps: RequestStamps) -> World {
    World::new(
        &[
            SimWindow::popup(PICKER),
            SimWindow::late_focus_grabber(GAME),
            SimWindow::managed(PICKED),
        ],
        PICKER,
    )
    .with_active(GAME)
    .with_focus_return(GAME)
    .with_clock_ticks(CLOCK_TICKS)
    .with_request_stamps(stamps)
}

fn our_actions(steps: &[PickStep]) -> Vec<OurAction> {
    steps
        .iter()
        .map(|step| match step {
            PickStep::HandFocusTo(window) => OurAction::SetFocusReturn(*window),
            PickStep::Dismiss => OurAction::Run(Machine::HandBack(HandBack::new(PICKER))),
            PickStep::Activate => OurAction::Run(Machine::Activation(Activation::new(PICKED))),
        })
        .collect()
}

struct Outcome {
    orders: usize,
    lost: Vec<Vec<String>>,
}

fn final_focus_in_every_order(steps: &[PickStep], stamps: RequestStamps) -> Outcome {
    let start = Sim::<LinuxX11>::new(picker_open_over_the_game(stamps), our_actions(steps));
    let exploration = explore(start, MAX_STATES);
    let lost = exploration
        .ends
        .iter()
        .filter(|end| end.world.focused_window() != Some(PICKED))
        .map(|end| exploration.order_to(end))
        .collect();
    Outcome {
        orders: exploration.ends.len(),
        lost,
    }
}

#[test]
fn a_pick_ends_on_the_picked_window_in_every_order() {
    let outcome = final_focus_in_every_order(
        &pick_steps(true, Some(PICKED)),
        RequestStamps::MayShareMillisecond,
    );
    assert!(outcome.orders > 0, "no order ran to the end");
    assert!(
        outcome.lost.is_empty(),
        "{} of {} end states are off the picked window, first by: {:?}",
        outcome.lost.len(),
        outcome.orders,
        outcome.lost.first()
    );
}

#[test]
fn the_old_pick_order_lost_focus_to_the_game_when_two_requests_shared_a_millisecond() {
    let old_order = [PickStep::Dismiss, PickStep::Activate];
    let shared = final_focus_in_every_order(&old_order, RequestStamps::MayShareMillisecond);
    assert!(
        !shared.lost.is_empty(),
        "the model must reproduce the focus loss the guest run showed"
    );
    let distinct = final_focus_in_every_order(&old_order, RequestStamps::DistinctMillisecond);
    assert!(
        distinct.lost.is_empty(),
        "with a millisecond between requests the guest never lost focus, first loss by: {:?}",
        distinct.lost.first()
    );
}
