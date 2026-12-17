use std::time::Duration;

use qol_windowing::focus::{FocusCall, FocusReply, FocusTarget, Wait};

use super::DesktopRules;
use crate::world::{FocusModel, ManagerEvent, RequestStamps, World};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LinuxX11;

const CURRENT_TIME: u32 = 0;

fn millis(wait: Duration) -> u32 {
    u32::try_from(wait.as_millis()).unwrap_or(u32::MAX)
}

fn change_focus(world: &mut World, target: FocusTarget, stamp: u32) -> bool {
    let stamp = if stamp == CURRENT_TIME {
        world.now
    } else {
        stamp
    };
    if stamp < world.last_focus_change || stamp > world.now {
        return false;
    }
    world.focus = target;
    world.last_focus_change = stamp;
    if let FocusTarget::Window(window) = target {
        let managed = world
            .model_of(window)
            .is_some_and(|model| model != FocusModel::UnmanagedPopup);
        if managed && world.active != Some(window) {
            world
                .manager_inbox
                .push_back(ManagerEvent::FocusMovedTo(window));
        }
    }
    true
}

fn request_activation(world: &mut World, window: u32) -> FocusReply {
    if world.request_stamps == RequestStamps::DistinctMillisecond {
        world.now += 1;
    }
    let stamp = world.now;
    world
        .manager_inbox
        .push_back(ManagerEvent::Activate { window, stamp });
    FocusReply::Sent
}

fn manager_activates(world: &mut World, window: u32, asked_stamp: u32) {
    let Some(model) = world.model_of(window) else {
        return;
    };
    if model == FocusModel::UnmanagedPopup {
        return;
    }
    let stamp = if asked_stamp == CURRENT_TIME {
        world.now
    } else {
        asked_stamp.max(world.manager_last_focus_stamp)
    };
    world.manager_last_focus_stamp = stamp;
    world.active = Some(window);
    match model {
        FocusModel::TakesFocusFromManager => {
            change_focus(world, FocusTarget::Window(window), stamp);
        }
        FocusModel::TakesFocusItselfLate => {
            if let Some((_, inbox)) = world
                .take_focus_inboxes
                .iter_mut()
                .find(|(app, _)| *app == window)
            {
                inbox.push_back(stamp);
            }
        }
        FocusModel::UnmanagedPopup => {}
    }
}

impl DesktopRules for LinuxX11 {
    fn perform(world: &mut World, call: FocusCall) -> FocusReply {
        match call {
            FocusCall::InputFocus => FocusReply::Window(world.focused_window()),
            FocusCall::ActiveWindow => FocusReply::Window(world.active),
            FocusCall::TakeFocusReturn => FocusReply::Window(world.focus_return.take()),
            FocusCall::RequestActivation(window) => request_activation(world, window),
            FocusCall::SetInputFocus(target) => {
                change_focus(world, target, CURRENT_TIME);
                FocusReply::Sent
            }
            FocusCall::Wait(wait) => {
                world.now = world.now.saturating_add(millis(wait));
                FocusReply::Waited(Wait::Elapsed)
            }
            FocusCall::Assert(_) | FocusCall::Look => FocusReply::Unsupported,
        }
    }

    fn manager_step(world: &mut World) -> bool {
        let Some(event) = world.manager_inbox.pop_front() else {
            return false;
        };
        match event {
            ManagerEvent::Activate { window, stamp } => manager_activates(world, window, stamp),
            ManagerEvent::FocusMovedTo(window) => {
                if world.focused_window() == Some(window) {
                    world.active = Some(window);
                }
            }
        }
        true
    }

    fn app_step(world: &mut World, app: usize) -> bool {
        let Some((window, inbox)) = world.take_focus_inboxes.get_mut(app) else {
            return false;
        };
        let window = *window;
        let Some(stamp) = inbox.pop_front() else {
            return false;
        };
        change_focus(world, FocusTarget::Window(window), stamp);
        true
    }
}

#[cfg(test)]
mod tests;
