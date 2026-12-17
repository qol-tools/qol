use std::ffi::c_int;

use super::ffi::{STATE_ERROR, STATE_PAUSED, STATE_STREAMING, STATE_UNCONNECTED};
use super::StreamError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StateChange {
    pub(super) state: c_int,
    pub(super) error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    Announce,
    Continue,
    Fail(StreamError),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Flow {
    announced: bool,
    streaming: bool,
}

impl Flow {
    pub(super) fn streaming(&self) -> bool {
        self.streaming
    }

    pub(super) fn apply(&mut self, change: StateChange) -> Step {
        self.streaming = change.state == STATE_STREAMING;
        match change.state {
            STATE_ERROR => Step::Fail(StreamError::Failed(one_line(
                change.error.as_deref().unwrap_or("no reason given"),
            ))),
            STATE_UNCONNECTED if self.announced => Step::Fail(StreamError::Disconnected),
            STATE_PAUSED if !self.announced => {
                self.announced = true;
                Step::Announce
            }
            _ => Step::Continue,
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONNECTING: c_int = 1;

    fn change(state: c_int) -> StateChange {
        StateChange { state, error: None }
    }

    #[test]
    fn the_node_is_announced_once_when_the_stream_first_pauses() {
        let mut flow = Flow::default();
        let steps: Vec<(Step, bool)> = [
            CONNECTING,
            STATE_PAUSED,
            STATE_STREAMING,
            STATE_PAUSED,
            STATE_STREAMING,
        ]
        .into_iter()
        .map(|state| (flow.apply(change(state)), flow.streaming()))
        .collect();

        assert_eq!(
            steps,
            vec![
                (Step::Continue, false),
                (Step::Announce, false),
                (Step::Continue, true),
                (Step::Continue, false),
                (Step::Continue, true),
            ]
        );
    }

    #[test]
    fn losing_the_stream_after_the_announcement_is_a_fault() {
        let cases = [
            (vec![change(STATE_UNCONNECTED)], Step::Continue),
            (
                vec![change(CONNECTING), change(STATE_UNCONNECTED)],
                Step::Continue,
            ),
            (
                vec![change(STATE_PAUSED), change(STATE_UNCONNECTED)],
                Step::Fail(StreamError::Disconnected),
            ),
            (
                vec![
                    change(STATE_PAUSED),
                    change(STATE_STREAMING),
                    StateChange {
                        state: STATE_ERROR,
                        error: Some("no\nmore  buffers".into()),
                    },
                ],
                Step::Fail(StreamError::Failed("no more buffers".into())),
            ),
            (
                vec![change(STATE_ERROR)],
                Step::Fail(StreamError::Failed("no reason given".into())),
            ),
        ];
        for (changes, last) in cases {
            let mut flow = Flow::default();
            let steps: Vec<Step> = changes
                .clone()
                .into_iter()
                .map(|change| flow.apply(change))
                .collect();
            assert_eq!(steps.last(), Some(&last), "changes: {changes:?}");
            assert!(!flow.streaming(), "changes: {changes:?}");
        }
    }
}
