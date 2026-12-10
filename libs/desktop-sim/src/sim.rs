use std::collections::VecDeque;
use std::marker::PhantomData;

use qol_windowing::focus::{Activation, FocusCall, FocusMachine, FocusReply, HandBack, Step};

use crate::explore::Explorable;
use crate::platform::DesktopRules;
use crate::world::World;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Machine {
    HandBack(HandBack),
    Activation(Activation),
}

impl Machine {
    fn resume(&mut self, reply: FocusReply) -> Option<FocusCall> {
        match self {
            Self::HandBack(machine) => next_call(machine.resume(reply)),
            Self::Activation(machine) => next_call(machine.resume(reply)),
        }
    }
}

fn next_call<End>(step: Step<End>) -> Option<FocusCall> {
    match step {
        Step::Call(call) => Some(call),
        Step::End(_) => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum OurAction {
    SetFocusReturn(u32),
    Run(Machine),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sim<R> {
    pub world: World,
    actions: VecDeque<OurAction>,
    running: Option<(Machine, FocusCall)>,
    rules: PhantomData<R>,
}

const US: usize = 0;
const WINDOW_MANAGER: usize = 1;
const FIRST_APP: usize = 2;

impl<R: DesktopRules> Sim<R> {
    pub fn new(world: World, actions: impl IntoIterator<Item = OurAction>) -> Self {
        Self {
            world,
            actions: actions.into_iter().collect(),
            running: None,
            rules: PhantomData,
        }
    }

    fn our_work_left(&self) -> bool {
        self.running.is_some() || !self.actions.is_empty()
    }

    fn clock(&self) -> usize {
        FIRST_APP + self.world.take_focus_inboxes.len()
    }

    fn our_step(&mut self) -> bool {
        if let Some((mut machine, call)) = self.running.take() {
            let reply = R::perform(&mut self.world, call);
            self.running = machine.resume(reply).map(|next| (machine, next));
            return true;
        }
        match self.actions.pop_front() {
            Some(OurAction::SetFocusReturn(window)) => {
                self.world.focus_return = Some(window);
                true
            }
            Some(OurAction::Run(mut machine)) => {
                self.running = machine
                    .resume(FocusReply::Started)
                    .map(|first| (machine, first));
                true
            }
            None => false,
        }
    }

    fn clock_step(&mut self) -> bool {
        (self.our_work_left() || self.world.has_pending_events()) && self.world.tick()
    }
}

impl<R: DesktopRules> Explorable for Sim<R> {
    fn actor_count(&self) -> usize {
        self.clock() + 1
    }

    fn actor_name(&self, actor: usize) -> String {
        match actor {
            US => "us".to_string(),
            WINDOW_MANAGER => "window manager".to_string(),
            actor if actor == self.clock() => "clock".to_string(),
            app => self
                .world
                .take_focus_inboxes
                .get(app - FIRST_APP)
                .map_or_else(
                    || format!("actor {app}"),
                    |(window, _)| format!("app {window}"),
                ),
        }
    }

    fn stepped(&self, actor: usize) -> Option<Self> {
        let mut next = self.clone();
        let acted = match actor {
            US => next.our_step(),
            WINDOW_MANAGER => R::manager_step(&mut next.world),
            actor if actor == self.clock() => next.clock_step(),
            app => R::app_step(&mut next.world, app - FIRST_APP),
        };
        acted.then_some(next)
    }
}
