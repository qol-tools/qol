use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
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
    bus: OnceLock<zbus::blocking::Connection>,
}

#[derive(Default)]
struct Inner {
    sessions: Sessions,
    pickers: HashMap<String, Arc<dyn PickerWindow>>,
    captures: HashMap<String, Arc<dyn Capture>>,
    repliers: HashMap<String, Replier<Answer>>,
    traces: HashMap<String, PickTrace>,
}

enum Action {
    Open {
        session: String,
        request: String,
        types: SourceTypes,
        preselect: Option<String>,
        trace: Option<PickTrace>,
    },
    Cancel(Arc<dyn PickerWindow>),
    Launch {
        session: String,
        share: Share,
        trace: Option<PickTrace>,
    },
    Stop(Arc<dyn Capture>),
    Reply(Replier<Answer>, Answer),
    Closed(String),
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
            bus: OnceLock::new(),
        })
    }

    pub(crate) fn attach(&self, bus: zbus::blocking::Connection) {
        if self.bus.set(bus).is_err() {
            log::warn!("the ScreenCast portal was attached to a bus twice");
        }
    }

    pub(crate) fn create(&self, session: &str, app_id: &str) -> Result<(), Refusal> {
        self.inner.lock().sessions.create(session, app_id)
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

    pub(crate) fn close_all(self: &Arc<Self>) {
        let actions = {
            let mut inner = self.inner.lock();
            let effects = inner.sessions.close_all();
            inner.settle(effects)
        };
        for handle in self.act(actions) {
            if handle.join().is_err() {
                log::warn!("a share did not end cleanly");
            }
        }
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
                Action::Closed(session) => {
                    let supervisor = self.clone();
                    ending.extend(spawn("session-closed", move || {
                        supervisor.announce_closed(&session)
                    }));
                }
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
        trace: Option<PickTrace>,
    ) {
        let supervisor = self.clone();
        let (failed_session, failed_request) = (session.clone(), request.clone());
        let spawned = spawn("picker", move || {
            supervisor.pick(&session, &request, types, preselect.as_deref(), trace)
        });
        if spawned.is_none() {
            self.transition(|sessions| {
                sessions.picked(&failed_session, &failed_request, Outcome::Failed)
            });
        }
    }

    fn pick(
        self: &Arc<Self>,
        session: &str,
        request: &str,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: Option<PickTrace>,
    ) {
        let trace = trace.unwrap_or_else(begin_request);
        let window: Arc<dyn PickerWindow> = match self.picker.open(types, preselect, trace) {
            Ok(window) => Arc::from(window),
            Err(error) => {
                log::warn!("{error}");
                self.transition(|sessions| sessions.picked(session, request, Outcome::Failed));
                return;
            }
        };
        if !self.hold_picker(session, request, &window) {
            window.cancel();
            return;
        }
        let answered = window.wait();
        trace.mark("picker_answered");
        let outcome = self.outcome(answered);
        self.inner.lock().pickers.remove(session);
        self.transition(|sessions| sessions.picked(session, request, outcome));
    }

    fn hold_picker(&self, session: &str, request: &str, window: &Arc<dyn PickerWindow>) -> bool {
        let mut inner = self.inner.lock();
        if !inner.sessions.is_picking(session, request) {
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

    fn launch(self: &Arc<Self>, session: String, share: Share, trace: Option<PickTrace>) {
        let supervisor = self.clone();
        let failed = session.clone();
        let work = move || supervisor.capture(&session, &share, trace);
        if spawn("capture", work).is_none() {
            self.transition(|sessions| sessions.capture_ended(&failed, End::Died));
        }
    }

    fn capture(self: &Arc<Self>, session: &str, share: &Share, trace: Option<PickTrace>) {
        let trace = trace.unwrap_or_else(begin_request);
        let capture: Arc<dyn Capture> = match self.launcher.launch(share, trace) {
            Ok(capture) => {
                trace.mark("capture_launched");
                Arc::from(capture)
            }
            Err(error) => {
                log::warn!("{error}");
                self.transition(|sessions| sessions.capture_ended(session, End::Died));
                return;
            }
        };
        if !self.hold_capture(session, &capture) {
            capture.stop();
            return;
        }
        self.watch_node_deadline(session, &capture);
        if let Some(node) = capture.next_node() {
            trace.mark("node");
            self.transition(|sessions| sessions.node(session, node));
        }
        let end = capture.wait_end();
        self.release_capture(session, &capture);
        self.transition(|sessions| sessions.capture_ended(session, end));
    }

    fn hold_capture(&self, session: &str, capture: &Arc<dyn Capture>) -> bool {
        let mut inner = self.inner.lock();
        if !inner.sessions.is_starting(session) {
            return false;
        }
        inner.captures.insert(session.to_owned(), capture.clone());
        true
    }

    fn release_capture(&self, session: &str, capture: &Arc<dyn Capture>) -> bool {
        let mut inner = self.inner.lock();
        let held = inner
            .captures
            .get(session)
            .is_some_and(|current| Arc::ptr_eq(current, capture));
        if held {
            inner.captures.remove(session);
        }
        held
    }

    fn watch_node_deadline(self: &Arc<Self>, session: &str, capture: &Arc<dyn Capture>) {
        let supervisor = Arc::downgrade(self);
        let session = session.to_owned();
        let capture = capture.clone();
        spawn("capture-deadline", move || {
            thread::sleep(NODE_DEADLINE);
            let Some(supervisor) = supervisor.upgrade() else {
                return;
            };
            let late = supervisor.inner.lock().sessions.is_starting(&session);
            if late && supervisor.release_capture(&session, &capture) {
                log::warn!("the capture of {session} named no PipeWire node in time");
                capture.stop();
            }
        });
    }

    fn announce_closed(&self, session: &str) {
        let Some(bus) = self.bus.get() else {
            return;
        };
        if let Err(error) =
            bus.emit_signal(None::<&str>, session, SESSION_INTERFACE, CLOSED_SIGNAL, &())
        {
            log::warn!("the end of {session} was not announced: {error}");
        }
        if let Err(error) = bus
            .object_server()
            .remove::<super::interface::SessionObject, _>(session)
        {
            log::debug!("{session} was already gone: {error}");
        }
    }
}

impl Inner {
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
                let trace = self.traces.get(&session).copied();
                Some(Action::Open {
                    session,
                    request,
                    types,
                    preselect,
                    trace,
                })
            }
            Effect::ClosePicker { session } => self.pickers.remove(&session).map(Action::Cancel),
            Effect::Launch { session, share } => {
                let trace = self.traces.remove(&session);
                Some(Action::Launch {
                    session,
                    share,
                    trace,
                })
            }
            Effect::StopCapture { session } => self.captures.remove(&session).map(Action::Stop),
            Effect::Answer { request, answer } => self
                .repliers
                .remove(&request)
                .map(|replier| Action::Reply(replier, answer)),
            Effect::Closed { session } => {
                self.traces.remove(&session);
                Some(Action::Closed(session))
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
