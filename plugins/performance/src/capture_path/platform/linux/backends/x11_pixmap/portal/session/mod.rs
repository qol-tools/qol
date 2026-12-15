use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use qol_sync::Mutex;

use crate::capture_path::{
    Cursor, Pick, PickTrace, Picker, PickerWindow, Share, ShareEnded, Source, SourceTypes,
};
use crate::start::ShareOutcome;

pub(crate) use child::{Capture, ChildLauncher, End, Launcher};
pub(crate) use reply::Reply;
pub(crate) use state::{Answer, Monitor, Pane, Refusal, Screen, Target};

use reply::Replier;
use state::{Effect, Outcome, Sessions};

mod child;
mod reply;
mod state;

const NODE_DEADLINE: Duration = Duration::from_secs(20);
const SESSION_INTERFACE: &str = "org.freedesktop.impl.portal.Session";
const CLOSED_SIGNAL: &str = "Closed";

static REQUESTS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn begin_request() -> PickTrace {
    PickTrace::begin(REQUESTS.fetch_add(1, Ordering::Relaxed))
}

pub(crate) trait Displays: Send + Sync {
    fn screens(&self) -> Option<Vec<Screen>>;
    fn pane(&self, xid: u32) -> Option<Pane>;
}

pub(crate) struct Supervisor {
    inner: Mutex<Inner>,
    picker: Arc<dyn Picker>,
    launcher: Arc<dyn Launcher>,
    displays: Arc<dyn Displays>,
    ended: ShareEnded,
}

#[derive(Default)]
struct Inner {
    bus: Option<zbus::blocking::Connection>,
    announcements: Vec<JoinHandle<()>>,
    sessions: Sessions,
    pickers: HashMap<String, Arc<dyn PickerWindow>>,
    captures: HashMap<String, Arc<dyn Capture>>,
    repliers: HashMap<String, Replier<Answer>>,
    traces: HashMap<String, PickTrace>,
}

enum CaptureEvent {
    Node(u32),
    Ended(End),
    Deadline,
}

enum Action {
    Open {
        session: String,
        request: String,
        types: SourceTypes,
        preselect: Option<String>,
        trace: PickTrace,
    },
    Cancel(Arc<dyn PickerWindow>),
    Launch {
        session: String,
        share: Share,
        trace: PickTrace,
    },
    Stop(Arc<dyn Capture>),
    Reply(Replier<Answer>, Answer),
    Counted(ShareOutcome),
}

impl Supervisor {
    pub(crate) fn new(
        picker: Arc<dyn Picker>,
        launcher: Arc<dyn Launcher>,
        displays: Arc<dyn Displays>,
        ended: ShareEnded,
    ) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            picker,
            launcher,
            displays,
            ended,
        })
    }

    pub(crate) fn attach(&self, bus: zbus::blocking::Connection) {
        if self.inner.lock().bus.replace(bus).is_some() {
            log::warn!("the ScreenCast portal was attached to a bus twice");
        }
    }

    pub(crate) fn create(&self, session: &str, app_id: &str) -> Result<(), Refusal> {
        let mut inner = self.inner.lock();
        if inner.bus.is_none() {
            return Err(Refusal::Busy);
        }
        inner.sessions.create(session, app_id)
    }

    pub(crate) fn forget(&self, session: &str) {
        let mut inner = self.inner.lock();
        inner.sessions.forget(session);
        inner.traces.remove(session);
    }

    pub(crate) fn select(
        &self,
        session: &str,
        cursor: Cursor,
        types: SourceTypes,
    ) -> Result<(), Refusal> {
        self.inner.lock().sessions.select(session, cursor, types)
    }

    pub(crate) fn start(
        self: &Arc<Self>,
        session: &str,
        request: &str,
        trace: PickTrace,
    ) -> Result<Reply<Answer>, Refusal> {
        let (replier, reply) = reply::reply();
        let actions = {
            let mut inner = self.inner.lock();
            let effects = inner.sessions.start(session, request)?;
            inner.repliers.insert(request.to_owned(), replier);
            inner.traces.insert(session.to_owned(), trace);
            inner.settle(effects)
        };
        self.act(actions);
        Ok(reply)
    }

    pub(crate) fn close_request(self: &Arc<Self>, request: &str) {
        self.transition(|sessions| sessions.request_closed(request));
    }

    pub(crate) fn close_session(self: &Arc<Self>, session: &str) {
        self.transition(|sessions| sessions.session_closed(session));
    }

    pub(crate) fn displays_changed(self: &Arc<Self>) {
        if !self.inner.lock().sessions.has_screens() {
            return;
        }
        let Some(screens) = self.displays.screens() else {
            return;
        };
        self.transition(|sessions| sessions.displays_changed(&screens));
    }

    pub(crate) fn shutdown(self: &Arc<Self>) -> Option<zbus::blocking::Connection> {
        let (bus, announcements, actions) = {
            let mut inner = self.inner.lock();
            let effects = inner.sessions.close_all();
            let actions = inner.settle(effects);
            (
                inner.bus.take(),
                std::mem::take(&mut inner.announcements),
                actions,
            )
        };
        let ending = self.act(actions);
        for handle in announcements.into_iter().chain(ending) {
            if handle.join().is_err() {
                log::warn!("a share did not end cleanly");
            }
        }
        bus
    }

    fn transition(self: &Arc<Self>, step: impl FnOnce(&mut Sessions) -> Vec<Effect>) {
        let actions = {
            let mut inner = self.inner.lock();
            let effects = step(&mut inner.sessions);
            inner.settle(effects)
        };
        self.act(actions);
    }

    fn act(self: &Arc<Self>, actions: Vec<Action>) -> Vec<JoinHandle<()>> {
        let mut ending = Vec::new();
        for action in actions {
            match action {
                Action::Open {
                    session,
                    request,
                    types,
                    preselect,
                    trace,
                } => self.open(session, request, types, preselect, trace),
                Action::Launch {
                    session,
                    share,
                    trace,
                } => self.launch(session, share, trace),
                Action::Cancel(window) => {
                    ending.extend(spawn("picker-cancel", move || window.cancel()))
                }
                Action::Stop(capture) => {
                    ending.extend(spawn("capture-stop", move || capture.stop()))
                }
                Action::Reply(replier, answer) => replier.send(answer),
                Action::Counted(outcome) => {
                    let ended = self.ended.clone();
                    spawn("share-ended", move || ended(&outcome));
                }
            }
        }
        ending
    }

    fn open(
        self: &Arc<Self>,
        session: String,
        request: String,
        types: SourceTypes,
        preselect: Option<String>,
        trace: PickTrace,
    ) {
        let supervisor = self.clone();
        let (failed_session, failed_request) = (session.clone(), request.clone());
        let spawned = spawn("picker", move || {
            supervisor.pick(&session, &request, types, preselect.as_deref(), trace)
        });
        if spawned.is_none() {
            self.picked(&failed_session, &failed_request, trace, Outcome::Failed);
        }
    }

    fn pick(
        self: &Arc<Self>,
        session: &str,
        request: &str,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: PickTrace,
    ) {
        let window: Arc<dyn PickerWindow> = match self.picker.open(types, preselect, trace) {
            Ok(window) => Arc::from(window),
            Err(error) => {
                log::warn!("{error}");
                self.picked(session, request, trace, Outcome::Failed);
                return;
            }
        };
        if !self.hold_picker(session, request, trace, &window) {
            window.cancel();
            return;
        }
        let answered = window.wait();
        trace.mark("picker_answered");
        let outcome = self.outcome(answered);
        self.picked(session, request, trace, outcome);
    }

    fn picked(self: &Arc<Self>, session: &str, request: &str, trace: PickTrace, outcome: Outcome) {
        let actions = self.inner.lock().picked(session, request, trace, outcome);
        self.act(actions);
    }

    fn hold_picker(
        &self,
        session: &str,
        request: &str,
        trace: PickTrace,
        window: &Arc<dyn PickerWindow>,
    ) -> bool {
        let mut inner = self.inner.lock();
        if inner.traces.get(session) != Some(&trace) || !inner.sessions.is_picking(session, request)
        {
            return false;
        }
        inner.pickers.insert(session.to_owned(), window.clone());
        true
    }

    fn outcome(&self, picked: Result<Pick, crate::capture_path::PathError>) -> Outcome {
        match picked {
            Ok(Pick::Chosen(source)) => match self.target(&source) {
                Some(target) => Outcome::Chosen(target),
                None => {
                    log::warn!("the chosen {} is not available", source.describe());
                    Outcome::Failed
                }
            },
            Ok(Pick::Cancelled) => Outcome::Cancelled,
            Err(error) => {
                log::warn!("{error}");
                Outcome::Failed
            }
        }
    }

    fn target(&self, source: &Source) -> Option<Target> {
        match source {
            Source::Monitor(connector) => self.screen(connector).map(Target::Screen),
            Source::Window(xid) => self.displays.pane(*xid).map(Target::Pane),
        }
    }

    fn screen(&self, connector: &str) -> Option<Screen> {
        self.displays
            .screens()?
            .into_iter()
            .find(|screen| screen.connector == connector)
    }

    fn launch(self: &Arc<Self>, session: String, share: Share, trace: PickTrace) {
        let supervisor = self.clone();
        let failed = session.clone();
        let work = move || supervisor.capture(&session, &share, trace);
        if spawn("capture", work).is_none() {
            self.capture_event(&failed, trace, CaptureEvent::Ended(End::Died));
        }
    }

    fn capture(self: &Arc<Self>, session: &str, share: &Share, trace: PickTrace) {
        let capture: Arc<dyn Capture> = match self.launcher.launch(share, trace) {
            Ok(capture) => {
                trace.mark("capture_launched");
                Arc::from(capture)
            }
            Err(error) => {
                log::warn!("{error}");
                self.capture_event(session, trace, CaptureEvent::Ended(End::Died));
                return;
            }
        };
        if !self.hold_capture(session, trace, &capture) {
            capture.stop();
            return;
        }
        self.watch_node_deadline(session, trace);
        if let Some(node) = capture.next_node() {
            trace.mark("node");
            self.capture_event(session, trace, CaptureEvent::Node(node));
        }
        let end = capture.wait_end();
        self.capture_event(session, trace, CaptureEvent::Ended(end));
    }

    fn hold_capture(&self, session: &str, trace: PickTrace, capture: &Arc<dyn Capture>) -> bool {
        let mut inner = self.inner.lock();
        if inner.traces.get(session) != Some(&trace) || !inner.sessions.is_starting(session) {
            return false;
        }
        inner.captures.insert(session.to_owned(), capture.clone());
        true
    }

    fn capture_event(self: &Arc<Self>, session: &str, trace: PickTrace, event: CaptureEvent) {
        let actions = self.inner.lock().capture_event(session, trace, event);
        self.act(actions);
    }

    fn watch_node_deadline(self: &Arc<Self>, session: &str, trace: PickTrace) {
        let supervisor = Arc::downgrade(self);
        let session = session.to_owned();
        spawn("capture-deadline", move || {
            thread::sleep(NODE_DEADLINE);
            if let Some(supervisor) = supervisor.upgrade() {
                supervisor.capture_event(&session, trace, CaptureEvent::Deadline);
            }
        });
    }
}

fn announce_closed(bus: &zbus::blocking::Connection, session: &str) {
    if let Err(error) =
        bus.emit_signal(None::<&str>, session, SESSION_INTERFACE, CLOSED_SIGNAL, &())
    {
        log::warn!("the end of {session} was not announced: {error}");
    }
    let server = bus.object_server();
    if let Err(error) = server.remove::<super::interface::SessionObject, _>(session) {
        log::debug!("{session} was already gone: {error}");
    }
}

impl Inner {
    fn picked(
        &mut self,
        session: &str,
        request: &str,
        trace: PickTrace,
        outcome: Outcome,
    ) -> Vec<Action> {
        if self.traces.get(session) != Some(&trace) || !self.sessions.is_picking(session, request) {
            return Vec::new();
        }
        self.pickers.remove(session);
        let effects = self.sessions.picked(session, request, outcome);
        if !self.sessions.is_starting(session) {
            self.traces.remove(session);
        }
        self.settle(effects)
    }

    fn capture_event(
        &mut self,
        session: &str,
        trace: PickTrace,
        event: CaptureEvent,
    ) -> Vec<Action> {
        if self.traces.get(session) != Some(&trace) {
            return Vec::new();
        }
        let effects = match event {
            CaptureEvent::Node(node) => self.sessions.node(session, node),
            CaptureEvent::Ended(end) => {
                self.captures.remove(session);
                self.traces.remove(session);
                self.sessions.capture_ended(session, end)
            }
            CaptureEvent::Deadline => {
                if !self.sessions.is_starting(session) {
                    return Vec::new();
                }
                log::warn!("the capture of {session} named no PipeWire node in time");
                let mut effects = vec![Effect::StopCapture {
                    session: session.to_owned(),
                }];
                effects.extend(self.sessions.capture_ended(session, End::Died));
                effects
            }
        };
        self.settle(effects)
    }

    fn settle(&mut self, effects: Vec<Effect>) -> Vec<Action> {
        effects
            .into_iter()
            .filter_map(|effect| self.action(effect))
            .collect()
    }

    fn action(&mut self, effect: Effect) -> Option<Action> {
        match effect {
            Effect::OpenPicker {
                session,
                request,
                types,
                preselect,
            } => {
                let trace = *self.traces.get(&session)?;
                Some(Action::Open {
                    session,
                    request,
                    types,
                    preselect,
                    trace,
                })
            }
            Effect::ClosePicker { session } => {
                self.traces.remove(&session);
                self.pickers.remove(&session).map(Action::Cancel)
            }
            Effect::Launch { session, share } => {
                let trace = *self.traces.get(&session)?;
                Some(Action::Launch {
                    session,
                    share,
                    trace,
                })
            }
            Effect::StopCapture { session } => {
                self.traces.remove(&session);
                self.captures.remove(&session).map(Action::Stop)
            }
            Effect::Answer { request, answer } => self
                .repliers
                .remove(&request)
                .map(|replier| Action::Reply(replier, answer)),
            Effect::Closed { session } => {
                self.traces.remove(&session);
                let bus = self.bus.clone()?;
                self.announcements.retain(|handle| !handle.is_finished());
                self.announcements.extend(spawn("session-closed", move || {
                    announce_closed(&bus, &session)
                }));
                None
            }
            Effect::Counted(outcome) => Some(Action::Counted(outcome)),
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
    match thread::Builder::new()
        .name(format!("qol-performance-{name}"))
        .spawn(work)
    {
        Ok(handle) => Some(handle),
        Err(error) => {
            log::error!("cannot start the {name} thread: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture_path::PathError;

    struct Handle;

    impl Capture for Handle {
        fn next_node(&self) -> Option<u32> {
            None
        }
        fn wait_end(&self) -> End {
            End::Finished
        }
        fn stop(&self) {}
    }

    impl PickerWindow for Handle {
        fn wait(&self) -> Result<Pick, PathError> {
            Ok(Pick::Cancelled)
        }
        fn cancel(&self) {}
    }

    fn open(inner: &mut Inner) -> PickTrace {
        let trace = begin_request();
        inner.sessions.start("s", "r").unwrap();
        inner.traces.insert("s".into(), trace);
        inner.pickers.insert("s".into(), Arc::new(Handle));
        trace
    }

    fn launch(inner: &mut Inner, trace: PickTrace) {
        let pane = Pane {
            xid: 2,
            area: Monitor {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            },
        };
        let actions = inner.picked("s", "r", trace, Outcome::Chosen(Target::Pane(pane)));
        assert!(matches!(actions.as_slice(), [Action::Launch { .. }]));
        inner.captures.insert("s".into(), Arc::new(Handle));
    }

    #[test]
    fn only_the_first_of_node_and_timeout_wins() {
        for node_first in [true, false] {
            let mut inner = Inner::default();
            inner.sessions.create("s", "app").unwrap();
            let trace = open(&mut inner);
            launch(&mut inner, trace);
            if node_first {
                inner.capture_event("s", trace, CaptureEvent::Node(42));
            }
            let actions = inner.capture_event("s", trace, CaptureEvent::Deadline);
            assert_eq!(
                actions.iter().any(|a| matches!(a, Action::Stop(_))),
                !node_first
            );
            assert_eq!(inner.captures.contains_key("s"), node_first);
            assert!(inner
                .capture_event("s", trace, CaptureEvent::Node(43))
                .is_empty());
            assert!(inner
                .capture_event("s", trace, CaptureEvent::Deadline)
                .is_empty());
        }
    }

    #[test]
    fn a_reused_session_and_request_ignore_late_picker_and_capture_events() {
        let mut inner = Inner::default();
        inner.sessions.create("s", "app").unwrap();
        let first = open(&mut inner);
        let effects = inner.sessions.request_closed("r");
        inner.settle(effects);
        let second = open(&mut inner);
        assert!(inner.picked("s", "r", first, Outcome::Cancelled).is_empty());
        assert!(inner.pickers.contains_key("s"));
        launch(&mut inner, second);
        let effects = inner.sessions.request_closed("r");
        inner.settle(effects);
        let third = open(&mut inner);
        launch(&mut inner, third);
        for event in [
            CaptureEvent::Node(1),
            CaptureEvent::Deadline,
            CaptureEvent::Ended(End::Died),
        ] {
            assert!(inner.capture_event("s", second, event).is_empty());
        }
        assert!(inner.sessions.is_starting("s"));
        assert!(inner.captures.contains_key("s"));
        inner.capture_event("s", third, CaptureEvent::Node(2));
        assert!(inner
            .capture_event("s", second, CaptureEvent::Ended(End::Finished))
            .is_empty());
        assert!(inner.captures.contains_key("s"));
    }
}
