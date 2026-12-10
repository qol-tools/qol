use super::{FocusCall, FocusMachine, FocusReply, FocusTarget, Step};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HandBack {
    holder: u32,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Start,
    AskedFocus,
    AskedReturn,
    Activating(u32),
    Focusing {
        target: FocusTarget,
        activated: bool,
    },
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HandBackEnd {
    NotHolding,
    Returned {
        target: FocusTarget,
        activated: bool,
        focused: bool,
    },
}

impl HandBack {
    pub fn new(holder: u32) -> Self {
        Self {
            holder,
            state: State::Start,
        }
    }
}

impl FocusMachine for HandBack {
    type End = HandBackEnd;

    fn resume(&mut self, reply: FocusReply) -> Step<HandBackEnd> {
        let (state, step) = match (self.state, reply) {
            (State::Start, _) => (State::AskedFocus, Step::Call(FocusCall::InputFocus)),
            (State::AskedFocus, FocusReply::Window(Some(focus))) if focus == self.holder => {
                (State::AskedReturn, Step::Call(FocusCall::TakeFocusReturn))
            }
            (State::AskedFocus, _) => (State::Ended, Step::End(HandBackEnd::NotHolding)),
            (State::AskedReturn, FocusReply::Window(Some(window))) => (
                State::Activating(window),
                Step::Call(FocusCall::RequestActivation(window)),
            ),
            (State::AskedReturn, _) => (
                State::Focusing {
                    target: FocusTarget::PointerRoot,
                    activated: false,
                },
                Step::Call(FocusCall::SetInputFocus(FocusTarget::PointerRoot)),
            ),
            (State::Activating(window), reply) => {
                let target = FocusTarget::Window(window);
                (
                    State::Focusing {
                        target,
                        activated: reply == FocusReply::Sent,
                    },
                    Step::Call(FocusCall::SetInputFocus(target)),
                )
            }
            (State::Focusing { target, activated }, reply) => (
                State::Ended,
                Step::End(HandBackEnd::Returned {
                    target,
                    activated,
                    focused: reply == FocusReply::Sent,
                }),
            ),
            (State::Ended, _) => (State::Ended, Step::End(HandBackEnd::NotHolding)),
        };
        self.state = state;
        step
    }
}
