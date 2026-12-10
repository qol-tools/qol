use std::collections::VecDeque;

use qol_windowing::focus::FocusTarget;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusModel {
    TakesFocusFromManager,
    TakesFocusItselfLate,
    UnmanagedPopup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimWindow {
    pub id: u32,
    pub model: FocusModel,
}

impl SimWindow {
    pub fn managed(id: u32) -> Self {
        Self {
            id,
            model: FocusModel::TakesFocusFromManager,
        }
    }

    pub fn late_focus_grabber(id: u32) -> Self {
        Self {
            id,
            model: FocusModel::TakesFocusItselfLate,
        }
    }

    pub fn popup(id: u32) -> Self {
        Self {
            id,
            model: FocusModel::UnmanagedPopup,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ManagerEvent {
    Activate { window: u32, stamp: u32 },
    FocusMovedTo(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestStamps {
    MayShareMillisecond,
    DistinctMillisecond,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct World {
    pub now: u32,
    pub clock_ticks_left: u8,
    pub request_stamps: RequestStamps,
    pub focus: FocusTarget,
    pub last_focus_change: u32,
    pub active: Option<u32>,
    pub focus_return: Option<u32>,
    pub windows: Vec<SimWindow>,
    pub manager_inbox: VecDeque<ManagerEvent>,
    pub manager_last_focus_stamp: u32,
    pub take_focus_inboxes: Vec<(u32, VecDeque<u32>)>,
}

impl World {
    pub fn new(windows: &[SimWindow], focus: u32) -> Self {
        let take_focus_inboxes = windows
            .iter()
            .filter(|window| window.model == FocusModel::TakesFocusItselfLate)
            .map(|window| (window.id, VecDeque::new()))
            .collect();
        Self {
            now: 1,
            clock_ticks_left: 0,
            request_stamps: RequestStamps::MayShareMillisecond,
            focus: FocusTarget::Window(focus),
            last_focus_change: 0,
            active: None,
            focus_return: None,
            windows: windows.to_vec(),
            manager_inbox: VecDeque::new(),
            manager_last_focus_stamp: 0,
            take_focus_inboxes,
        }
    }

    pub fn with_active(mut self, window: u32) -> Self {
        self.active = Some(window);
        self
    }

    pub fn with_focus_return(mut self, window: u32) -> Self {
        self.focus_return = Some(window);
        self
    }

    pub fn with_clock_ticks(mut self, ticks: u8) -> Self {
        self.clock_ticks_left = ticks;
        self
    }

    pub fn with_request_stamps(mut self, stamps: RequestStamps) -> Self {
        self.request_stamps = stamps;
        self
    }

    pub fn model_of(&self, window: u32) -> Option<FocusModel> {
        self.windows
            .iter()
            .find(|candidate| candidate.id == window)
            .map(|candidate| candidate.model)
    }

    pub fn focused_window(&self) -> Option<u32> {
        match self.focus {
            FocusTarget::Window(window) => Some(window),
            FocusTarget::PointerRoot => None,
        }
    }

    pub fn tick(&mut self) -> bool {
        if self.clock_ticks_left == 0 {
            return false;
        }
        self.clock_ticks_left -= 1;
        self.now += 1;
        true
    }

    pub fn has_pending_events(&self) -> bool {
        !self.manager_inbox.is_empty()
            || self
                .take_focus_inboxes
                .iter()
                .any(|(_, inbox)| !inbox.is_empty())
    }
}
