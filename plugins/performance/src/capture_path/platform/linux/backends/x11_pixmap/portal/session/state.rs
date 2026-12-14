use std::collections::HashMap;

use super::child::End;
use crate::capture_path::{Cursor, Share, Source, SourceTypes};
use crate::start::ShareOutcome;

pub(crate) const PICK_FAILED: &str = "the monitor picker gave no monitor to share";
pub(crate) const NO_NODE: &str = "the capture ended before it named a PipeWire node";
pub(crate) const CAPTURE_DIED: &str = "the capture ended during a share";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Monitor {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Screen {
    pub(crate) connector: String,
    pub(crate) monitor: Monitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pane {
    pub(crate) xid: u32,
    pub(crate) area: Monitor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    Screen(Screen),
    Pane(Pane),
}

impl Target {
    pub(crate) fn source(&self) -> Source {
        match self {
            Self::Screen(screen) => Source::Monitor(screen.connector.clone()),
            Self::Pane(pane) => Source::Window(pane.xid),
        }
    }

    fn screen(&self) -> Option<&Screen> {
        match self {
            Self::Screen(screen) => Some(screen),
            Self::Pane(_) => None,
        }
    }
}

impl From<Screen> for Target {
    fn from(screen: Screen) -> Self {
        Self::Screen(screen)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Chosen(Target),
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    Started { node: u32, target: Target },
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    OpenPicker {
        session: String,
        request: String,
        types: SourceTypes,
        preselect: Option<String>,
    },
    ClosePicker {
        session: String,
    },
    Launch {
        session: String,
        share: Share,
    },
    StopCapture {
        session: String,
    },
    Answer {
        request: String,
        answer: Answer,
    },
    Closed {
        session: String,
    },
    Counted(ShareOutcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    UnknownSession,
    SessionExists,
    Busy,
    PickerOpen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Created,
    Selected(Cursor),
    Picking {
        request: String,
        cursor: Cursor,
    },
    Starting {
        request: String,
        cursor: Cursor,
        target: Target,
    },
    Streaming {
        target: Target,
    },
}

impl Phase {
    fn request(&self) -> Option<&str> {
        match self {
            Self::Picking { request, .. } | Self::Starting { request, .. } => {
                Some(request.as_str())
            }
            Self::Created | Self::Selected(_) | Self::Streaming { .. } => None,
        }
    }

    fn screen(&self) -> Option<&Screen> {
        match self {
            Self::Starting { target, .. } | Self::Streaming { target } => target.screen(),
            Self::Created | Self::Selected(_) | Self::Picking { .. } => None,
        }
    }
}

struct Session {
    app_id: String,
    types: SourceTypes,
    phase: Phase,
}

#[derive(Default)]
pub(crate) struct Sessions {
    sessions: HashMap<String, Session>,
    chosen_by_app: HashMap<String, String>,
    chosen_last: Option<String>,
}

impl Sessions {
    pub(crate) fn create(&mut self, session: &str, app_id: &str) -> Result<(), Refusal> {
        if self.sessions.contains_key(session) {
            return Err(Refusal::SessionExists);
        }
        self.sessions.insert(
            session.to_owned(),
            Session {
                app_id: app_id.to_owned(),
                types: SourceTypes::Monitors,
                phase: Phase::Created,
            },
        );
        Ok(())
    }

    pub(crate) fn forget(&mut self, session: &str) {
        self.sessions.remove(session);
    }

    pub(crate) fn select(
        &mut self,
        session: &str,
        cursor: Cursor,
        types: SourceTypes,
    ) -> Result<(), Refusal> {
        let entry = self
            .sessions
            .get_mut(session)
            .ok_or(Refusal::UnknownSession)?;
        match entry.phase {
            Phase::Created | Phase::Selected(_) => {
                entry.types = types;
                entry.phase = Phase::Selected(cursor);
                Ok(())
            }
            Phase::Picking { .. } | Phase::Starting { .. } | Phase::Streaming { .. } => {
                Err(Refusal::Busy)
            }
        }
    }

    pub(crate) fn start(&mut self, session: &str, request: &str) -> Result<Vec<Effect>, Refusal> {
        if !self.sessions.contains_key(session) {
            return Err(Refusal::UnknownSession);
        }
        if self.picking() {
            return Err(Refusal::PickerOpen);
        }
        let preselect = self.preselect(session);
        let entry = self
            .sessions
            .get_mut(session)
            .ok_or(Refusal::UnknownSession)?;
        let cursor = match entry.phase {
            Phase::Created => Cursor::Hidden,
            Phase::Selected(cursor) => cursor,
            Phase::Picking { .. } | Phase::Starting { .. } | Phase::Streaming { .. } => {
                return Err(Refusal::Busy)
            }
        };
        let types = entry.types;
        entry.phase = Phase::Picking {
            request: request.to_owned(),
            cursor,
        };
        Ok(vec![Effect::OpenPicker {
            session: session.to_owned(),
            request: request.to_owned(),
            types,
            preselect,
        }])
    }

    pub(crate) fn is_picking(&self, session: &str, request: &str) -> bool {
        self.sessions.get(session).is_some_and(
            |entry| matches!(&entry.phase, Phase::Picking { request: open, .. } if open == request),
        )
    }

    pub(crate) fn is_starting(&self, session: &str) -> bool {
        self.sessions
            .get(session)
            .is_some_and(|entry| matches!(entry.phase, Phase::Starting { .. }))
    }

    pub(crate) fn has_screens(&self) -> bool {
        self.sessions
            .values()
            .any(|entry| entry.phase.screen().is_some())
    }

    pub(crate) fn picked(&mut self, session: &str, request: &str, outcome: Outcome) -> Vec<Effect> {
        if !self.is_picking(session, request) {
            return Vec::new();
        }
        let Some(entry) = self.sessions.get_mut(session) else {
            return Vec::new();
        };
        let cursor = match entry.phase {
            Phase::Picking { cursor, .. } => cursor,
            Phase::Created
            | Phase::Selected(_)
            | Phase::Starting { .. }
            | Phase::Streaming { .. } => return Vec::new(),
        };
        let answer = match outcome {
            Outcome::Chosen(target) => {
                if let Target::Screen(screen) = &target {
                    self.chosen_by_app
                        .insert(entry.app_id.clone(), screen.connector.clone());
                    self.chosen_last = Some(screen.connector.clone());
                }
                let share = Share {
                    source: target.source(),
                    cursor,
                };
                entry.phase = Phase::Starting {
                    request: request.to_owned(),
                    cursor,
                    target,
                };
                return vec![Effect::Launch {
                    session: session.to_owned(),
                    share,
                }];
            }
            Outcome::Cancelled => Answer::Cancelled,
            Outcome::Failed => Answer::Failed,
        };
        entry.phase = Phase::Selected(cursor);
        let mut effects = vec![Effect::Answer {
            request: request.to_owned(),
            answer: answer.clone(),
        }];
        if answer == Answer::Failed {
            effects.push(failed(PICK_FAILED));
        }
        effects
    }

    pub(crate) fn node(&mut self, session: &str, node: u32) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(session) else {
            return Vec::new();
        };
        let (request, target) = match &entry.phase {
            Phase::Starting {
                request, target, ..
            } => (request.clone(), target.clone()),
            Phase::Created
            | Phase::Selected(_)
            | Phase::Picking { .. }
            | Phase::Streaming { .. } => return Vec::new(),
        };
        entry.phase = Phase::Streaming {
            target: target.clone(),
        };
        vec![
            Effect::Answer {
                request,
                answer: Answer::Started { node, target },
            },
            Effect::Counted(ShareOutcome::Shared),
        ]
    }

    pub(crate) fn capture_ended(&mut self, session: &str, end: End) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(session) else {
            return Vec::new();
        };
        match &entry.phase {
            Phase::Starting {
                request, cursor, ..
            } => {
                let request = request.clone();
                entry.phase = Phase::Selected(*cursor);
                vec![
                    Effect::Answer {
                        request,
                        answer: Answer::Failed,
                    },
                    failed(NO_NODE),
                ]
            }
            Phase::Streaming { .. } => {
                self.sessions.remove(session);
                let mut effects = vec![Effect::Closed {
                    session: session.to_owned(),
                }];
                if end == End::Died {
                    effects.push(failed(CAPTURE_DIED));
                }
                effects
            }
            Phase::Created | Phase::Selected(_) | Phase::Picking { .. } => Vec::new(),
        }
    }

    pub(crate) fn request_closed(&mut self, request: &str) -> Vec<Effect> {
        let Some((session, entry)) = self
            .sessions
            .iter_mut()
            .find(|(_, entry)| entry.phase.request() == Some(request))
        else {
            return Vec::new();
        };
        let (cursor, release) = match &entry.phase {
            Phase::Picking { cursor, .. } => (
                *cursor,
                Effect::ClosePicker {
                    session: session.clone(),
                },
            ),
            Phase::Starting { cursor, .. } => (
                *cursor,
                Effect::StopCapture {
                    session: session.clone(),
                },
            ),
            Phase::Created | Phase::Selected(_) | Phase::Streaming { .. } => return Vec::new(),
        };
        entry.phase = Phase::Selected(cursor);
        vec![
            release,
            Effect::Answer {
                request: request.to_owned(),
                answer: Answer::Cancelled,
            },
        ]
    }

    pub(crate) fn session_closed(&mut self, session: &str) -> Vec<Effect> {
        match self.sessions.remove(session) {
            Some(entry) => ending(session, entry.phase, Answer::Cancelled),
            None => Vec::new(),
        }
    }

    pub(crate) fn displays_changed(&mut self, screens: &[Screen]) -> Vec<Effect> {
        let mut gone: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, entry)| {
                entry
                    .phase
                    .screen()
                    .is_some_and(|screen| !screens.contains(screen))
            })
            .map(|(session, _)| session.clone())
            .collect();
        gone.sort();
        gone.into_iter()
            .flat_map(|session| self.screen_gone(&session))
            .collect()
    }

    pub(crate) fn close_all(&mut self) -> Vec<Effect> {
        let mut sessions: Vec<(String, Session)> = self.sessions.drain().collect();
        sessions.sort_by(|left, right| left.0.cmp(&right.0));
        sessions
            .into_iter()
            .flat_map(|(session, entry)| {
                let mut effects = ending(&session, entry.phase, Answer::Failed);
                effects.push(Effect::Closed { session });
                effects
            })
            .collect()
    }

    fn screen_gone(&mut self, session: &str) -> Vec<Effect> {
        let Some(entry) = self.sessions.get_mut(session) else {
            return Vec::new();
        };
        let stop = Effect::StopCapture {
            session: session.to_owned(),
        };
        match &entry.phase {
            Phase::Starting {
                request, cursor, ..
            } => {
                let request = request.clone();
                entry.phase = Phase::Selected(*cursor);
                vec![
                    stop,
                    Effect::Answer {
                        request,
                        answer: Answer::Failed,
                    },
                ]
            }
            Phase::Streaming { .. } => {
                self.sessions.remove(session);
                vec![
                    stop,
                    Effect::Closed {
                        session: session.to_owned(),
                    },
                ]
            }
            Phase::Created | Phase::Selected(_) | Phase::Picking { .. } => Vec::new(),
        }
    }

    fn picking(&self) -> bool {
        self.sessions
            .values()
            .any(|entry| matches!(entry.phase, Phase::Picking { .. }))
    }

    fn preselect(&self, session: &str) -> Option<String> {
        self.sessions
            .get(session)
            .and_then(|entry| self.chosen_by_app.get(&entry.app_id))
            .or(self.chosen_last.as_ref())
            .cloned()
    }
}

fn failed(reason: &str) -> Effect {
    Effect::Counted(ShareOutcome::Failed(reason.to_owned()))
}

fn ending(session: &str, phase: Phase, answer: Answer) -> Vec<Effect> {
    let session = session.to_owned();
    match phase {
        Phase::Created | Phase::Selected(_) => Vec::new(),
        Phase::Picking { request, .. } => vec![
            Effect::ClosePicker { session },
            Effect::Answer { request, answer },
        ],
        Phase::Starting { request, .. } => vec![
            Effect::StopCapture { session },
            Effect::Answer { request, answer },
        ],
        Phase::Streaming { .. } => vec![Effect::StopCapture { session }],
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Answer, Effect, End, Monitor, Outcome, Pane, Refusal, Screen, Sessions, Target,
        CAPTURE_DIED, NO_NODE, PICK_FAILED,
    };
    use crate::capture_path::{Cursor, Share, Source, SourceTypes};
    use crate::start::ShareOutcome;

    type RefusedCall = Box<dyn Fn(&mut Sessions) -> Result<(), Refusal>>;
    type RefusalCase = (&'static str, Sessions, RefusedCall, Refusal);
    type EndingCall = Box<dyn Fn(&mut Sessions) -> Vec<Effect>>;
    type EndingCase = (&'static str, Sessions, EndingCall, Vec<Effect>);

    const FIRST: &str = "/s/first";
    const SECOND: &str = "/s/second";
    const ASK: &str = "/r/ask";
    const ASK_AGAIN: &str = "/r/ask-again";

    fn screen(connector: &str, x: i32) -> Screen {
        Screen {
            connector: connector.to_owned(),
            monitor: Monitor {
                x,
                y: 0,
                width: 2560,
                height: 1440,
            },
        }
    }

    fn counted_failure(reason: &str) -> Effect {
        Effect::Counted(ShareOutcome::Failed(reason.to_owned()))
    }

    fn opened(session: &str, request: &str, preselect: Option<&str>) -> Vec<Effect> {
        vec![Effect::OpenPicker {
            session: session.to_owned(),
            request: request.to_owned(),
            types: SourceTypes::Monitors,
            preselect: preselect.map(str::to_owned),
        }]
    }

    fn answered(request: &str, answer: Answer) -> Effect {
        Effect::Answer {
            request: request.to_owned(),
            answer,
        }
    }

    fn launched(session: &str, connector: &str, cursor: Cursor) -> Vec<Effect> {
        vec![Effect::Launch {
            session: session.to_owned(),
            share: Share {
                source: Source::Monitor(connector.to_owned()),
                cursor,
            },
        }]
    }

    fn picking(app: &str) -> Sessions {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, app).unwrap();
        sessions
            .select(FIRST, Cursor::Embedded, SourceTypes::Monitors)
            .unwrap();
        sessions.start(FIRST, ASK).unwrap();
        sessions
    }

    fn starting() -> Sessions {
        let mut sessions = picking("app");
        sessions.picked(FIRST, ASK, Outcome::Chosen(screen("DP-2", 0).into()));
        sessions
    }

    fn streaming() -> Sessions {
        let mut sessions = starting();
        sessions.node(FIRST, 7);
        sessions
    }

    #[test]
    fn a_share_goes_from_the_pick_to_a_stream_and_closes_when_its_capture_ends() {
        let mut sessions = Sessions::default();
        assert_eq!(sessions.create(FIRST, "app"), Ok(()));
        assert_eq!(
            sessions.select(FIRST, Cursor::Embedded, SourceTypes::Monitors),
            Ok(())
        );
        assert_eq!(sessions.start(FIRST, ASK), Ok(opened(FIRST, ASK, None)));
        assert!(sessions.is_picking(FIRST, ASK));
        assert_eq!(
            sessions.picked(FIRST, ASK, Outcome::Chosen(screen("DP-2", 0).into())),
            launched(FIRST, "DP-2", Cursor::Embedded)
        );
        assert!(sessions.is_starting(FIRST));
        assert_eq!(
            sessions.node(FIRST, 7),
            vec![
                answered(
                    ASK,
                    Answer::Started {
                        node: 7,
                        target: screen("DP-2", 0).into()
                    }
                ),
                Effect::Counted(ShareOutcome::Shared),
            ]
        );
        assert!(sessions.has_screens());
        assert_eq!(
            sessions.capture_ended(FIRST, End::Died),
            vec![
                Effect::Closed {
                    session: FIRST.to_owned()
                },
                counted_failure(CAPTURE_DIED),
            ]
        );
        assert!(!sessions.has_screens());
        assert_eq!(sessions.capture_ended(FIRST, End::Died), Vec::new());
    }

    #[test]
    fn a_start_without_a_selection_shares_without_the_cursor() {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, "app").unwrap();
        sessions.start(FIRST, ASK).unwrap();
        assert_eq!(
            sessions.picked(FIRST, ASK, Outcome::Chosen(screen("HDMI-0", 2560).into())),
            launched(FIRST, "HDMI-0", Cursor::Hidden)
        );
    }

    #[test]
    fn calls_out_of_order_are_refused_without_a_change() {
        let cases: [RefusalCase; 7] = [
            (
                "a session created twice",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.create(FIRST, "app")),
                Refusal::SessionExists,
            ),
            (
                "a selection for an unknown session",
                Sessions::default(),
                Box::new(|sessions: &mut Sessions| {
                    sessions.select(FIRST, Cursor::Hidden, SourceTypes::Monitors)
                }),
                Refusal::UnknownSession,
            ),
            (
                "a selection while the picker is open",
                picking("app"),
                Box::new(|sessions: &mut Sessions| {
                    sessions.select(FIRST, Cursor::Hidden, SourceTypes::Monitors)
                }),
                Refusal::Busy,
            ),
            (
                "a start for an unknown session",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.start(SECOND, ASK_AGAIN).map(|_| ())),
                Refusal::UnknownSession,
            ),
            (
                "a second start while the picker is open",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.start(FIRST, ASK_AGAIN).map(|_| ())),
                Refusal::PickerOpen,
            ),
            (
                "a start for another session while the picker is open",
                {
                    let mut sessions = picking("app");
                    sessions.create(SECOND, "other").unwrap();
                    sessions
                },
                Box::new(|sessions: &mut Sessions| sessions.start(SECOND, ASK_AGAIN).map(|_| ())),
                Refusal::PickerOpen,
            ),
            (
                "a second start on a streaming session",
                streaming(),
                Box::new(|sessions: &mut Sessions| sessions.start(FIRST, ASK_AGAIN).map(|_| ())),
                Refusal::Busy,
            ),
        ];
        for (name, mut sessions, call, refusal) in cases {
            let picking_before = sessions.is_picking(FIRST, ASK);
            let screens_before = sessions.has_screens();
            assert_eq!(call(&mut sessions), Err(refusal), "case: {name}");
            assert_eq!(
                sessions.is_picking(FIRST, ASK),
                picking_before,
                "case: {name}"
            );
            assert_eq!(sessions.has_screens(), screens_before, "case: {name}");
        }
    }

    #[test]
    fn an_unknown_request_closing_leaves_the_pick_open() {
        let mut sessions = picking("app");

        assert_eq!(sessions.request_closed(ASK_AGAIN), Vec::new());

        assert!(sessions.is_picking(FIRST, ASK));
        assert!(!sessions.has_screens());
    }

    #[test]
    fn every_way_a_start_ends_early_answers_once_and_releases_its_child() {
        let picker_closed = Effect::ClosePicker {
            session: FIRST.to_owned(),
        };
        let capture_stopped = Effect::StopCapture {
            session: FIRST.to_owned(),
        };
        let cases: [EndingCase; 8] = [
            (
                "the picker is cancelled",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.picked(FIRST, ASK, Outcome::Cancelled)),
                vec![answered(ASK, Answer::Cancelled)],
            ),
            (
                "the picker fails",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.picked(FIRST, ASK, Outcome::Failed)),
                vec![answered(ASK, Answer::Failed), counted_failure(PICK_FAILED)],
            ),
            (
                "the request closes before the pick",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.request_closed(ASK)),
                vec![picker_closed.clone(), answered(ASK, Answer::Cancelled)],
            ),
            (
                "the request closes after the pick",
                starting(),
                Box::new(|sessions: &mut Sessions| sessions.request_closed(ASK)),
                vec![capture_stopped.clone(), answered(ASK, Answer::Cancelled)],
            ),
            (
                "the session closes during the pick",
                picking("app"),
                Box::new(|sessions: &mut Sessions| sessions.session_closed(FIRST)),
                vec![picker_closed.clone(), answered(ASK, Answer::Cancelled)],
            ),
            (
                "the session closes after the pick",
                starting(),
                Box::new(|sessions: &mut Sessions| sessions.session_closed(FIRST)),
                vec![capture_stopped.clone(), answered(ASK, Answer::Cancelled)],
            ),
            (
                "the capture dies before its node",
                starting(),
                Box::new(|sessions: &mut Sessions| sessions.capture_ended(FIRST, End::Died)),
                vec![answered(ASK, Answer::Failed), counted_failure(NO_NODE)],
            ),
            (
                "the session closes while streaming",
                streaming(),
                Box::new(|sessions: &mut Sessions| sessions.session_closed(FIRST)),
                vec![capture_stopped.clone()],
            ),
        ];
        for (name, mut sessions, call, expected) in cases {
            assert_eq!(call(&mut sessions), expected, "case: {name}");
            assert_eq!(call(&mut sessions), Vec::new(), "repeated, case: {name}");
            assert_eq!(
                sessions.picked(FIRST, ASK, Outcome::Chosen(screen("DP-2", 0).into())),
                Vec::new(),
                "a late pick, case: {name}"
            );
            assert_eq!(
                sessions.node(FIRST, 9),
                Vec::new(),
                "a late node, case: {name}"
            );
            assert!(!sessions.has_screens(), "case: {name}");
        }
    }

    #[test]
    fn the_picker_offers_the_monitor_last_chosen_by_the_app_then_by_anyone() {
        let mut sessions = Sessions::default();
        let share = |sessions: &mut Sessions, session: &str, app: &str, connector: &str| {
            sessions.create(session, app).unwrap();
            let opened = sessions.start(session, session).unwrap();
            sessions.picked(
                session,
                session,
                Outcome::Chosen(screen(connector, 0).into()),
            );
            sessions.session_closed(session);
            opened
        };
        assert_eq!(
            share(&mut sessions, "/1", "a", "DP-2"),
            opened("/1", "/1", None)
        );
        assert_eq!(
            share(&mut sessions, "/2", "b", "HDMI-0"),
            opened("/2", "/2", Some("DP-2"))
        );
        assert_eq!(
            share(&mut sessions, "/3", "a", "DP-2"),
            opened("/3", "/3", Some("DP-2"))
        );
        assert_eq!(
            share(&mut sessions, "/4", "b", "DP-2"),
            opened("/4", "/4", Some("HDMI-0"))
        );
        assert_eq!(
            share(&mut sessions, "/5", "c", "DP-2"),
            opened("/5", "/5", Some("DP-2"))
        );
    }

    #[test]
    fn a_cancelled_pick_is_not_remembered() {
        let mut sessions = picking("a");
        sessions.picked(FIRST, ASK, Outcome::Cancelled);
        sessions.create(SECOND, "a").unwrap();
        assert_eq!(
            sessions.start(SECOND, ASK_AGAIN),
            Ok(opened(SECOND, ASK_AGAIN, None))
        );
    }

    #[test]
    fn a_share_ends_when_its_monitor_moves_or_goes() {
        let stop = Effect::StopCapture {
            session: FIRST.to_owned(),
        };
        let closed = Effect::Closed {
            session: FIRST.to_owned(),
        };
        let cases = [
            (
                "unchanged",
                streaming(),
                vec![screen("DP-2", 0), screen("HDMI-0", 2560)],
                Vec::new(),
            ),
            (
                "moved",
                streaming(),
                vec![screen("DP-2", 1920)],
                vec![stop.clone(), closed.clone()],
            ),
            (
                "unplugged",
                streaming(),
                vec![screen("HDMI-0", 2560)],
                vec![stop.clone(), closed.clone()],
            ),
            (
                "none left",
                streaming(),
                Vec::new(),
                vec![stop.clone(), closed.clone()],
            ),
            (
                "unplugged while starting",
                starting(),
                vec![screen("HDMI-0", 2560)],
                vec![stop.clone(), answered(ASK, Answer::Failed)],
            ),
            ("while picking", picking("app"), Vec::new(), Vec::new()),
        ];
        for (name, mut sessions, screens, expected) in cases {
            assert_eq!(
                sessions.displays_changed(&screens),
                expected,
                "case: {name}"
            );
            assert_eq!(
                sessions.displays_changed(&screens),
                Vec::new(),
                "repeated, case: {name}"
            );
        }
    }

    #[test]
    fn closing_everything_answers_every_open_start_and_closes_every_session() {
        let mut sessions = streaming();
        sessions.create(SECOND, "other").unwrap();
        sessions.start(SECOND, ASK_AGAIN).unwrap();
        sessions.create("/s/third", "idle").unwrap();
        assert_eq!(
            sessions.close_all(),
            vec![
                Effect::StopCapture {
                    session: FIRST.to_owned()
                },
                Effect::Closed {
                    session: FIRST.to_owned()
                },
                Effect::ClosePicker {
                    session: SECOND.to_owned()
                },
                answered(ASK_AGAIN, Answer::Failed),
                Effect::Closed {
                    session: SECOND.to_owned()
                },
                Effect::Closed {
                    session: "/s/third".to_owned()
                },
            ]
        );
        assert_eq!(sessions.close_all(), Vec::new());
        assert_eq!(sessions.create(FIRST, "app"), Ok(()));
    }

    fn pane(xid: u32) -> Target {
        Target::Pane(Pane {
            xid,
            area: Monitor {
                x: 120,
                y: 80,
                width: 1280,
                height: 720,
            },
        })
    }

    fn opened_for(types: SourceTypes) -> Vec<Effect> {
        vec![Effect::OpenPicker {
            session: FIRST.to_owned(),
            request: ASK.to_owned(),
            types,
            preselect: None,
        }]
    }

    #[test]
    fn the_picker_opens_for_the_source_types_the_session_selected() {
        let cases = [
            (Some(SourceTypes::Monitors), SourceTypes::Monitors),
            (Some(SourceTypes::Windows), SourceTypes::Windows),
            (Some(SourceTypes::Both), SourceTypes::Both),
            (None, SourceTypes::Monitors),
        ];
        for (selected, opened) in cases {
            let mut sessions = Sessions::default();
            sessions.create(FIRST, "app").unwrap();
            if let Some(types) = selected {
                sessions.select(FIRST, Cursor::Hidden, types).unwrap();
            }
            assert_eq!(
                sessions.start(FIRST, ASK),
                Ok(opened_for(opened)),
                "selected {selected:?}"
            );
        }
    }

    #[test]
    fn a_later_selection_replaces_the_source_types() {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, "app").unwrap();
        sessions
            .select(FIRST, Cursor::Hidden, SourceTypes::Both)
            .unwrap();
        sessions
            .select(FIRST, Cursor::Hidden, SourceTypes::Windows)
            .unwrap();
        assert_eq!(
            sessions.start(FIRST, ASK),
            Ok(opened_for(SourceTypes::Windows))
        );
    }

    #[test]
    fn a_window_pick_launches_a_window_share_and_is_not_remembered_as_a_monitor() {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, "app").unwrap();
        sessions
            .select(FIRST, Cursor::Embedded, SourceTypes::Windows)
            .unwrap();
        sessions.start(FIRST, ASK).unwrap();
        assert_eq!(
            sessions.picked(FIRST, ASK, Outcome::Chosen(pane(77))),
            vec![Effect::Launch {
                session: FIRST.to_owned(),
                share: Share {
                    source: Source::Window(77),
                    cursor: Cursor::Embedded,
                },
            }]
        );
        assert_eq!(
            sessions.node(FIRST, 9),
            vec![
                answered(
                    ASK,
                    Answer::Started {
                        node: 9,
                        target: pane(77)
                    }
                ),
                Effect::Counted(ShareOutcome::Shared),
            ]
        );
        assert_eq!(sessions.preselect(FIRST), None);
    }

    #[test]
    fn a_window_share_ignores_display_changes_but_ends_with_its_capture() {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, "app").unwrap();
        sessions
            .select(FIRST, Cursor::Hidden, SourceTypes::Windows)
            .unwrap();
        sessions.start(FIRST, ASK).unwrap();
        sessions.picked(FIRST, ASK, Outcome::Chosen(pane(77)));
        sessions.node(FIRST, 9);
        assert!(!sessions.has_screens());
        assert_eq!(sessions.displays_changed(&[]), Vec::new());
        assert_eq!(
            sessions.capture_ended(FIRST, End::Died),
            vec![
                Effect::Closed {
                    session: FIRST.to_owned()
                },
                counted_failure(CAPTURE_DIED),
            ]
        );
    }

    #[test]
    fn a_stream_that_finishes_on_its_own_closes_its_session_without_a_failure() {
        let mut sessions = Sessions::default();
        sessions.create(FIRST, "app").unwrap();
        sessions
            .select(FIRST, Cursor::Hidden, SourceTypes::Windows)
            .unwrap();
        sessions.start(FIRST, ASK).unwrap();
        sessions.picked(FIRST, ASK, Outcome::Chosen(pane(77)));
        sessions.node(FIRST, 9);
        assert_eq!(
            sessions.capture_ended(FIRST, End::Finished),
            vec![Effect::Closed {
                session: FIRST.to_owned()
            }]
        );
        assert_eq!(sessions.capture_ended(FIRST, End::Finished), Vec::new());
    }

    #[test]
    fn a_capture_that_finishes_before_its_node_still_fails_the_start() {
        let mut sessions = starting();
        assert_eq!(
            sessions.capture_ended(FIRST, End::Finished),
            vec![answered(ASK, Answer::Failed), counted_failure(NO_NODE)]
        );
    }

    #[test]
    fn targets_name_their_source() {
        assert_eq!(
            Target::from(screen("DP-2", 0)).source(),
            Source::Monitor("DP-2".into())
        );
        assert_eq!(pane(4_194_311).source(), Source::Window(4_194_311));
    }
}
