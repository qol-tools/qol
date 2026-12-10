mod activation;
mod hand_back;

use std::time::Duration;

pub use activation::{Activation, ActivationEnd, REASSERT_STEPS_MS};
pub use hand_back::{HandBack, HandBackEnd};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusTarget {
    Window(u32),
    PointerRoot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusCall {
    InputFocus,
    ActiveWindow,
    TakeFocusReturn,
    RequestActivation(u32),
    SetInputFocus(FocusTarget),
    Wait(Duration),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusReply {
    Started,
    Window(Option<u32>),
    Sent,
    Failed,
    Unsupported,
    Waited(Wait),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wait {
    Elapsed,
    Newer(u32),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step<End> {
    Call(FocusCall),
    End(End),
}

pub trait FocusMachine {
    type End;

    fn resume(&mut self, reply: FocusReply) -> Step<Self::End>;
}

pub trait FocusOps {
    fn perform(&mut self, call: FocusCall) -> FocusReply;
}

pub fn run<M: FocusMachine>(mut machine: M, ops: &mut impl FocusOps) -> M::End {
    let mut reply = FocusReply::Started;
    loop {
        match machine.resume(reply) {
            Step::Call(call) => reply = ops.perform(call),
            Step::End(end) => return end,
        }
    }
}

#[cfg(test)]
mod tests;
