use std::cell::RefCell;
use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qol_sync::Mutex;
use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::{Message, Type as MessageType};
use zbus::zvariant::{DynamicType, ObjectPath, OwnedValue, Value};
use zbus::Guid;

use super::callers::Callers;
use super::interface::ScreenCast;
use super::session::{Capture, Displays, End, Launcher, Monitor, Pane, Screen, Supervisor};
use super::OBJECT_PATH;
use crate::capture_path::{
    Cursor, PathError, Pick, PickTrace, Picker, PickerWindow, Share, Source, SourceTypes,
};
use crate::start::ShareOutcome;

mod shutdown;

type SelectionCase = (&'static str, Vec<(&'static str, Value<'static>)>, u32);

const FRONTEND: &str = ":1.10";
const STRANGER: &str = ":1.99";
const SCREEN_CAST: &str = "org.freedesktop.impl.portal.ScreenCast";
const SESSION: &str = "org.freedesktop.impl.portal.Session";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";
const FIRST: &str = "/org/freedesktop/portal/desktop/session/1_1/first";
const SECOND: &str = "/org/freedesktop/portal/desktop/session/1_1/second";
const ASK: &str = "/org/freedesktop/portal/desktop/request/1_1/ask";
const ASK_AGAIN: &str = "/org/freedesktop/portal/desktop/request/1_1/again";
const MAKE: &str = "/org/freedesktop/portal/desktop/request/1_1/make";
const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(300);
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const OTHER: u32 = 2;

struct FakeWindow {
    outcome: Mutex<Receiver<Pick>>,
    chooser: Sender<Pick>,
    cancelled: AtomicBool,
}

impl FakeWindow {
    fn choose(&self, pick: Pick) {
        self.chooser.send(pick).unwrap();
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

struct SharedWindow(Arc<FakeWindow>);

impl PickerWindow for SharedWindow {
    fn wait(&self) -> Result<Pick, PathError> {
        Ok(self.0.outcome.lock().recv().unwrap_or(Pick::Cancelled))
    }

    fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        let _ = self.0.chooser.send(Pick::Cancelled);
    }
}

#[derive(Default)]
struct FakePicker {
    windows: Mutex<Vec<Arc<FakeWindow>>>,
    preselects: Mutex<Vec<Option<String>>>,
    types: Mutex<Vec<SourceTypes>>,
    traces: Mutex<Vec<PickTrace>>,
    broken: AtomicBool,
}

impl Picker for FakePicker {
    fn open(
        &self,
        types: SourceTypes,
        preselect: Option<&str>,
        trace: PickTrace,
    ) -> Result<Box<dyn PickerWindow>, PathError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(PathError::Fault("no display".into()));
        }
        let (chooser, outcome) = mpsc::channel();
        let window = Arc::new(FakeWindow {
            outcome: Mutex::new(outcome),
            chooser,
            cancelled: AtomicBool::new(false),
        });
        self.preselects.lock().push(preselect.map(str::to_owned));
        self.types.lock().push(types);
        self.traces.lock().push(trace);
        self.windows.lock().push(window.clone());
        Ok(Box::new(SharedWindow(window)))
    }
}

impl FakePicker {
    fn opened(&self) -> usize {
        self.windows.lock().len()
    }

    fn window(&self, index: usize) -> Arc<FakeWindow> {
        eventually("the picker opens", || self.opened() > index);
        self.windows.lock()[index].clone()
    }
}

enum Life {
    Node(u32),
    Exit,
    Finish,
}

struct FakeCapture {
    share: Share,
    life: Mutex<Receiver<Life>>,
    sender: Sender<Life>,
    ended: AtomicBool,
    finished: AtomicBool,
    stopped: AtomicBool,
}

impl FakeCapture {
    fn node(&self, node: u32) {
        let _ = self.sender.send(Life::Node(node));
    }

    fn exit(&self) {
        let _ = self.sender.send(Life::Exit);
    }

    fn finish(&self) {
        let _ = self.sender.send(Life::Finish);
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn next(&self) -> Life {
        if self.ended.load(Ordering::SeqCst) {
            return Life::Exit;
        }
        match self.life.lock().recv() {
            Ok(Life::Node(node)) => Life::Node(node),
            Ok(Life::Finish) => {
                self.finished.store(true, Ordering::SeqCst);
                self.ended.store(true, Ordering::SeqCst);
                Life::Exit
            }
            Ok(Life::Exit) | Err(_) => {
                self.ended.store(true, Ordering::SeqCst);
                Life::Exit
            }
        }
    }
}

struct SharedCapture(Arc<FakeCapture>);

impl Capture for SharedCapture {
    fn next_node(&self) -> Option<u32> {
        match self.0.next() {
            Life::Node(node) => Some(node),
            Life::Exit | Life::Finish => None,
        }
    }

    fn wait_end(&self) -> End {
        while let Life::Node(_) = self.0.next() {}
        if self.0.finished.load(Ordering::SeqCst) {
            End::Finished
        } else {
            End::Died
        }
    }

    fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        self.0.exit();
    }
}

#[derive(Default)]
struct FakeLauncher {
    captures: Mutex<Vec<Arc<FakeCapture>>>,
    traces: Mutex<Vec<PickTrace>>,
}

impl Launcher for FakeLauncher {
    fn launch(&self, share: &Share, trace: PickTrace) -> Result<Box<dyn Capture>, PathError> {
        let (sender, life) = mpsc::channel();
        let capture = Arc::new(FakeCapture {
            share: share.clone(),
            life: Mutex::new(life),
            sender,
            ended: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        });
        self.traces.lock().push(trace);
        self.captures.lock().push(capture.clone());
        Ok(Box::new(SharedCapture(capture)))
    }
}

impl FakeLauncher {
    fn launched(&self) -> usize {
        self.captures.lock().len()
    }

    fn capture(&self, index: usize) -> Arc<FakeCapture> {
        eventually("the capture starts", || self.launched() > index);
        self.captures.lock()[index].clone()
    }
}

struct FakeDisplays {
    screens: Mutex<Vec<Screen>>,
    panes: Mutex<Vec<Pane>>,
}

impl Displays for FakeDisplays {
    fn screens(&self) -> Option<Vec<Screen>> {
        Some(self.screens.lock().clone())
    }

    fn pane(&self, xid: u32) -> Option<Pane> {
        self.panes
            .lock()
            .iter()
            .find(|pane| pane.xid == xid)
            .copied()
    }
}

fn pane(xid: u32) -> Pane {
    Pane {
        xid,
        area: Monitor {
            x: 120,
            y: 80,
            width: 1280,
            height: 720,
        },
    }
}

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

fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(5));
    }
}

fn path(raw: &'static str) -> ObjectPath<'static> {
    ObjectPath::try_from(raw).unwrap()
}

fn options(entries: &[(&'static str, Value<'static>)]) -> HashMap<&'static str, Value<'static>> {
    entries
        .iter()
        .map(|(key, value)| (*key, value.try_clone().unwrap()))
        .collect()
}

struct Frontend {
    connection: Connection,
    incoming: Receiver<Message>,
    held: RefCell<Vec<Message>>,
}

impl Frontend {
    fn new(connection: Connection) -> Self {
        let messages = MessageIterator::from(&connection);
        let (sender, incoming) = mpsc::channel();
        thread::spawn(move || {
            for message in messages {
                let Ok(message) = message else {
                    return;
                };
                if sender.send(message).is_err() {
                    return;
                }
            }
        });
        Self {
            connection,
            incoming,
            held: RefCell::new(Vec::new()),
        }
    }

    fn call<B>(&self, sender: &str, path: &str, interface: &str, member: &str, body: &B) -> u32
    where
        B: serde::Serialize + DynamicType,
    {
        let message = Message::method_call(path, member)
            .unwrap()
            .interface(interface)
            .unwrap()
            .sender(sender)
            .unwrap()
            .build(body)
            .unwrap();
        let serial = message.primary_header().serial_num().get();
        self.connection.send(&message).unwrap();
        serial
    }

    fn take(&self, wait: Duration, wanted: impl Fn(&Message) -> bool) -> Option<Message> {
        let held = self.held.borrow().iter().position(&wanted);
        if let Some(index) = held {
            return Some(self.held.borrow_mut().remove(index));
        }
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self.incoming.recv_timeout(left).ok()?;
            if wanted(&message) {
                return Some(message);
            }
            self.held.borrow_mut().push(message);
        }
    }

    fn reply(&self, serial: u32) -> Message {
        self.take(WAIT, |message| replies_to(message, serial))
            .unwrap_or_else(|| panic!("call {serial} was not answered"))
    }

    fn no_reply(&self, serial: u32) {
        let early = self.take(QUIET, |message| replies_to(message, serial));
        assert!(early.is_none(), "call {serial} was answered too early");
    }

    fn response(&self, serial: u32) -> (u32, HashMap<String, OwnedValue>) {
        let reply = self.reply(serial);
        assert_eq!(
            reply.message_type(),
            MessageType::MethodReturn,
            "call {serial}: {reply:?}"
        );
        reply.body().deserialize().unwrap()
    }

    fn refused(&self, serial: u32) {
        let reply = self.reply(serial);
        assert_eq!(reply.message_type(), MessageType::Error, "call {serial}");
        assert_eq!(
            reply
                .header()
                .error_name()
                .map(|name| name.as_str().to_owned()),
            Some(ACCESS_DENIED.to_owned()),
            "call {serial}"
        );
    }

    fn closed(&self, session: &str, wait: Duration) -> bool {
        self.take(wait, |message| {
            let header = message.header();
            message.message_type() == MessageType::Signal
                && header.path().map(|path| path.as_str()) == Some(session)
                && header.interface().map(|name| name.as_str()) == Some(SESSION)
                && header.member().map(|member| member.as_str()) == Some("Closed")
        })
        .is_some()
    }

    fn create(&self, sender: &str, session: &'static str, app: &str) -> u32 {
        let body = (path(MAKE), path(session), app, options(&[]));
        self.call(sender, OBJECT_PATH, SCREEN_CAST, "CreateSession", &body)
    }

    fn select(
        &self,
        sender: &str,
        session: &'static str,
        chosen: &[(&'static str, Value<'static>)],
    ) -> u32 {
        let body = (path(MAKE), path(session), "app", options(chosen));
        self.call(sender, OBJECT_PATH, SCREEN_CAST, "SelectSources", &body)
    }

    fn start(&self, sender: &str, session: &'static str, request: &'static str) -> u32 {
        let body = (path(request), path(session), "app", "x11:1", options(&[]));
        self.call(sender, OBJECT_PATH, SCREEN_CAST, "Start", &body)
    }

    fn close_request(&self, sender: &str, request: &str) -> u32 {
        self.call(sender, request, REQUEST, "Close", &())
    }

    fn close_session(&self, sender: &str, session: &str) -> u32 {
        self.call(sender, session, SESSION, "Close", &())
    }

    fn property(&self, name: &str) -> u32 {
        let serial = self.call(
            STRANGER,
            OBJECT_PATH,
            PROPERTIES,
            "Get",
            &(SCREEN_CAST, name),
        );
        let reply = self.reply(serial);
        assert_eq!(
            reply.message_type(),
            MessageType::MethodReturn,
            "property {name}"
        );
        let value: OwnedValue = reply.body().deserialize().unwrap();
        u32::try_from(value).unwrap()
    }

    fn ready(&self, session: &'static str, app: &str, cursor_mode: u32) {
        self.ready_for(session, app, 1, cursor_mode);
    }

    fn ready_for(&self, session: &'static str, app: &str, types: u32, cursor_mode: u32) {
        let created = self.create(FRONTEND, session, app);
        assert_eq!(self.response(created).0, SUCCESS, "CreateSession {session}");
        let chosen = [
            ("types", Value::from(types)),
            ("cursor_mode", Value::from(cursor_mode)),
        ];
        let selected = self.select(FRONTEND, session, &chosen);
        assert_eq!(
            self.response(selected).0,
            SUCCESS,
            "SelectSources {session}"
        );
    }
}

fn replies_to(message: &Message, serial: u32) -> bool {
    message.header().reply_serial().map(|reply| reply.get()) == Some(serial)
}

struct Portal {
    supervisor: Arc<Supervisor>,
    picker: Arc<FakePicker>,
    launcher: Arc<FakeLauncher>,
    displays: Arc<FakeDisplays>,
    outcomes: Arc<Mutex<Vec<ShareOutcome>>>,
    frontend: Frontend,
    _server: Connection,
}

fn portal() -> Portal {
    let picker = Arc::new(FakePicker::default());
    let launcher = Arc::new(FakeLauncher::default());
    let displays = Arc::new(FakeDisplays {
        screens: Mutex::new(vec![screen("DP-2", 0), screen("HDMI-0", 2560)]),
        panes: Mutex::new(vec![pane(77)]),
    });
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    let recorded = outcomes.clone();
    let supervisor = Supervisor::new(
        picker.clone(),
        launcher.clone(),
        displays.clone(),
        Arc::new(move |outcome: &ShareOutcome| recorded.lock().push(outcome.clone())),
    );
    let screen_cast = ScreenCast::new(supervisor.clone(), Callers::Only(FRONTEND.to_owned()));
    let (server_end, client_end) = UnixStream::pair().unwrap();
    let guid = Guid::generate();
    let server = thread::spawn(move || {
        Builder::async_io_unix_stream(server_end)
            .server(guid)
            .unwrap()
            .p2p()
            .serve_at(OBJECT_PATH, screen_cast)
            .unwrap()
            .build()
            .unwrap()
    });
    let client = Builder::async_io_unix_stream(client_end)
        .p2p()
        .build()
        .unwrap();
    let server = server.join().unwrap();
    supervisor.attach(server.clone());
    Portal {
        supervisor,
        picker,
        launcher,
        displays,
        outcomes,
        frontend: Frontend::new(client),
        _server: server,
    }
}

impl Portal {
    fn counted(&self, expected: &[&str]) {
        eventually("the share outcomes are counted", || {
            self.outcomes.lock().len() >= expected.len()
        });
        let counted: Vec<String> = self
            .outcomes
            .lock()
            .iter()
            .map(|outcome| match outcome {
                ShareOutcome::Shared => "shared".to_owned(),
                ShareOutcome::Failed(_) => "failed".to_owned(),
            })
            .collect();
        assert_eq!(counted, expected);
    }

    fn streaming(
        &self,
        session: &'static str,
        request: &'static str,
        node: u32,
    ) -> Arc<FakeCapture> {
        let index = self.picker.opened();
        let launched = self.launcher.launched();
        let started = self.frontend.start(FRONTEND, session, request);
        self.picker
            .window(index)
            .choose(Pick::Chosen(Source::Monitor("DP-2".into())));
        let capture = self.launcher.capture(launched);
        capture.node(node);
        assert_eq!(
            self.frontend.response(started).0,
            SUCCESS,
            "Start {session}"
        );
        capture
    }
}

#[test]
fn the_backend_offers_monitors_windows_and_both_cursor_modes_to_anyone_who_asks() {
    let portal = portal();
    assert_eq!(portal.frontend.property("AvailableSourceTypes"), 3);
    assert_eq!(portal.frontend.property("AvailableCursorModes"), 3);
    assert_eq!(portal.frontend.property("version"), 4);
}

#[test]
fn a_share_runs_from_the_pick_to_the_stream_and_closes_when_its_capture_dies() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 2);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    let window = portal.picker.window(0);
    portal.frontend.no_reply(started);
    assert_eq!(portal.launcher.launched(), 0);
    window.choose(Pick::Chosen(Source::Monitor("DP-2".into())));
    let capture = portal.launcher.capture(0);
    assert_eq!(
        capture.share,
        Share {
            source: Source::Monitor("DP-2".into()),
            cursor: Cursor::Embedded,
        }
    );
    portal.frontend.no_reply(started);
    capture.node(42);
    let (response, results) = portal.frontend.response(started);
    assert_eq!(response, SUCCESS);
    let streams = <Vec<(u32, HashMap<String, OwnedValue>)>>::try_from(
        results["streams"].try_clone().unwrap(),
    )
    .unwrap();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].0, 42);
    assert_eq!(
        <(i32, i32)>::try_from(streams[0].1["size"].try_clone().unwrap()).unwrap(),
        (2560, 1440)
    );
    assert!(!portal.frontend.closed(FIRST, QUIET));
    capture.exit();
    assert!(portal.frontend.closed(FIRST, WAIT));
    assert!(!capture.stopped());
    portal.counted(&["shared", "failed"]);
}

#[test]
fn one_request_number_follows_a_start_to_the_picker_and_the_capture() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 2);
    let first = portal.streaming(FIRST, ASK, 42);
    first.exit();
    assert!(portal.frontend.closed(FIRST, WAIT));
    portal.frontend.ready(SECOND, "app", 2);
    portal.streaming(SECOND, ASK_AGAIN, 43);
    let picked: Vec<PickTrace> = portal.picker.traces.lock().clone();
    let launched: Vec<PickTrace> = portal.launcher.traces.lock().clone();
    assert_eq!(picked, launched);
    assert_eq!(picked.len(), 2);
    assert_ne!(picked[0].request, picked[1].request);
    assert!(picked.iter().all(|trace| trace.started_ms > 0));
}

#[test]
fn the_picker_opens_for_the_source_types_the_app_selected() {
    let cases = [
        (1_u32, SourceTypes::Monitors),
        (2, SourceTypes::Windows),
        (3, SourceTypes::Both),
        (7, SourceTypes::Both),
    ];
    for (bits, expected) in cases {
        let portal = portal();
        portal.frontend.ready_for(FIRST, "app", bits, 1);
        portal.frontend.start(FRONTEND, FIRST, ASK);
        portal.picker.window(0);
        assert_eq!(*portal.picker.types.lock(), vec![expected], "types {bits}");
    }
}

#[test]
fn a_window_share_runs_from_the_pick_to_a_stream_sized_as_the_window() {
    let portal = portal();
    portal.frontend.ready_for(FIRST, "app", 2, 2);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Window(77)));
    let capture = portal.launcher.capture(0);
    assert_eq!(
        capture.share,
        Share {
            source: Source::Window(77),
            cursor: Cursor::Embedded,
        }
    );
    capture.node(21);
    let (response, results) = portal.frontend.response(started);
    assert_eq!(response, SUCCESS);
    let streams = <Vec<(u32, HashMap<String, OwnedValue>)>>::try_from(
        results["streams"].try_clone().unwrap(),
    )
    .unwrap();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].0, 21);
    assert_eq!(
        <(i32, i32)>::try_from(streams[0].1["size"].try_clone().unwrap()).unwrap(),
        (1280, 720)
    );
    assert_eq!(u32::try_from(&streams[0].1["source_type"]).unwrap(), 2);
    assert!(!streams[0].1.contains_key("position"));
    capture.exit();
    assert!(portal.frontend.closed(FIRST, WAIT));
    portal.counted(&["shared", "failed"]);
}

#[test]
fn a_window_stream_that_finishes_closes_its_session_without_counting_a_failure() {
    let portal = portal();
    portal.frontend.ready_for(FIRST, "app", 2, 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Window(77)));
    let capture = portal.launcher.capture(0);
    capture.node(5);
    assert_eq!(portal.frontend.response(started).0, SUCCESS);
    capture.finish();
    assert!(portal.frontend.closed(FIRST, WAIT));
    thread::sleep(QUIET);
    portal.counted(&["shared"]);
}

#[test]
fn a_window_that_is_gone_when_chosen_fails_the_start() {
    let portal = portal();
    portal.frontend.ready_for(FIRST, "app", 2, 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Window(404)));
    assert_eq!(portal.frontend.response(started).0, OTHER);
    assert_eq!(portal.launcher.launched(), 0);
}

#[test]
fn a_window_share_outlives_a_display_change() {
    let portal = portal();
    portal.frontend.ready_for(FIRST, "app", 2, 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Window(77)));
    let capture = portal.launcher.capture(0);
    capture.node(8);
    assert_eq!(portal.frontend.response(started).0, SUCCESS);
    *portal.displays.screens.lock() = vec![screen("DP-2", 1920)];
    portal.supervisor.displays_changed();
    assert!(!portal.frontend.closed(FIRST, QUIET));
    assert!(!capture.stopped());
}

#[test]
fn a_pick_cancelled_in_the_picker_answers_cancelled_and_starts_nothing() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal.picker.window(0).choose(Pick::Cancelled);
    assert_eq!(portal.frontend.response(started).0, CANCELLED);
    thread::sleep(QUIET);
    assert_eq!(portal.launcher.launched(), 0);
    portal.counted(&[]);
}

#[test]
fn a_picker_that_cannot_open_fails_the_start() {
    let portal = portal();
    portal.picker.broken.store(true, Ordering::SeqCst);
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    assert_eq!(portal.frontend.response(started).0, OTHER);
    assert_eq!(portal.launcher.launched(), 0);
    portal.counted(&["failed"]);
}

#[test]
fn a_monitor_that_is_gone_when_chosen_fails_the_start() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Monitor("DP-9".into())));
    assert_eq!(portal.frontend.response(started).0, OTHER);
    assert_eq!(portal.launcher.launched(), 0);
}

#[test]
fn closing_the_request_before_the_pick_closes_the_picker_and_starts_nothing() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    let window = portal.picker.window(0);
    let closed = portal.frontend.close_request(FRONTEND, ASK);
    assert_eq!(
        portal.frontend.reply(closed).message_type(),
        MessageType::MethodReturn
    );
    assert_eq!(portal.frontend.response(started).0, CANCELLED);
    eventually("the picker closes", || window.cancelled());
    window.choose(Pick::Chosen(Source::Monitor("DP-2".into())));
    thread::sleep(QUIET);
    assert_eq!(portal.launcher.launched(), 0);
}

#[test]
fn closing_the_request_after_the_pick_stops_the_capture_it_started() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Monitor("DP-2".into())));
    let capture = portal.launcher.capture(0);
    let closed = portal.frontend.close_request(FRONTEND, ASK);
    assert_eq!(
        portal.frontend.reply(closed).message_type(),
        MessageType::MethodReturn
    );
    assert_eq!(portal.frontend.response(started).0, CANCELLED);
    eventually("the capture stops", || capture.stopped());
    assert!(!portal.frontend.closed(FIRST, QUIET));
}

#[test]
fn closing_the_session_during_the_pick_closes_the_picker_and_the_session() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    let window = portal.picker.window(0);
    let closed = portal.frontend.close_session(FRONTEND, FIRST);
    assert_eq!(
        portal.frontend.reply(closed).message_type(),
        MessageType::MethodReturn
    );
    assert_eq!(portal.frontend.response(started).0, CANCELLED);
    eventually("the picker closes", || window.cancelled());
    let again = portal.frontend.close_session(FRONTEND, FIRST);
    assert_eq!(
        portal.frontend.reply(again).message_type(),
        MessageType::Error
    );
    thread::sleep(QUIET);
    assert_eq!(portal.launcher.launched(), 0);
    assert!(!portal.frontend.closed(FIRST, QUIET));
}

#[test]
fn closing_a_streaming_session_stops_its_capture_without_announcing_it() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let capture = portal.streaming(FIRST, ASK, 7);
    let closed = portal.frontend.close_session(FRONTEND, FIRST);
    assert_eq!(
        portal.frontend.reply(closed).message_type(),
        MessageType::MethodReturn
    );
    eventually("the capture stops", || capture.stopped());
    assert!(!portal.frontend.closed(FIRST, QUIET));
}

#[test]
fn a_capture_that_dies_before_its_node_fails_the_start() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    portal
        .picker
        .window(0)
        .choose(Pick::Chosen(Source::Monitor("DP-2".into())));
    portal.launcher.capture(0).exit();
    assert_eq!(portal.frontend.response(started).0, OTHER);
    assert!(!portal.frontend.closed(FIRST, QUIET));
    portal.counted(&["failed"]);
}

#[test]
fn a_second_start_while_a_picker_is_open_fails_at_once_and_opens_no_second_picker() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    portal.frontend.ready(SECOND, "other", 1);
    let first = portal.frontend.start(FRONTEND, FIRST, ASK);
    let window = portal.picker.window(0);
    let second = portal.frontend.start(FRONTEND, SECOND, ASK_AGAIN);
    assert_eq!(portal.frontend.response(second).0, OTHER);
    assert_eq!(portal.picker.opened(), 1);
    window.choose(Pick::Chosen(Source::Monitor("HDMI-0".into())));
    portal.launcher.capture(0).node(3);
    assert_eq!(portal.frontend.response(first).0, SUCCESS);
    let third = portal.frontend.start(FRONTEND, SECOND, ASK_AGAIN);
    portal.picker.window(1).choose(Pick::Cancelled);
    assert_eq!(portal.frontend.response(third).0, CANCELLED);
}

#[test]
fn calls_from_anyone_but_the_frontend_are_refused_and_change_nothing() {
    let portal = portal();
    let created = portal.frontend.create(STRANGER, FIRST, "app");
    portal.frontend.refused(created);
    let selected = portal.frontend.select(STRANGER, FIRST, &[]);
    portal.frontend.refused(selected);
    let started = portal.frontend.start(STRANGER, FIRST, ASK);
    portal.frontend.refused(started);
    portal.frontend.ready(FIRST, "app", 1);
    let started = portal.frontend.start(STRANGER, FIRST, ASK);
    portal.frontend.refused(started);
    let closed = portal.frontend.close_session(STRANGER, FIRST);
    portal.frontend.refused(closed);
    assert_eq!(portal.picker.opened(), 0);
    let started = portal.frontend.start(FRONTEND, FIRST, ASK);
    let window = portal.picker.window(0);
    let closed = portal.frontend.close_request(STRANGER, ASK);
    portal.frontend.refused(closed);
    assert!(!window.cancelled());
    portal.frontend.no_reply(started);
    window.choose(Pick::Cancelled);
    assert_eq!(portal.frontend.response(started).0, CANCELLED);
}

#[test]
fn unknown_options_are_ignored_and_unserved_sources_are_refused() {
    let portal = portal();
    let created = portal.frontend.create(FRONTEND, FIRST, "app");
    assert_eq!(portal.frontend.response(created).0, SUCCESS);
    let cases: [SelectionCase; 9] = [
        ("nothing asked", vec![], SUCCESS),
        (
            "unknown options",
            vec![
                ("types", Value::from(1_u32)),
                ("restore_data", Value::from("opaque")),
                ("x-unknown", Value::from(9_u32)),
            ],
            SUCCESS,
        ),
        (
            "monitors and windows",
            vec![("types", Value::from(3_u32))],
            SUCCESS,
        ),
        ("windows only", vec![("types", Value::from(2_u32))], SUCCESS),
        ("virtual only", vec![("types", Value::from(4_u32))], OTHER),
        ("no type bit", vec![("types", Value::from(0_u32))], OTHER),
        (
            "monitors and virtual",
            vec![("types", Value::from(5_u32))],
            SUCCESS,
        ),
        (
            "metadata cursor",
            vec![("cursor_mode", Value::from(4_u32))],
            OTHER,
        ),
        (
            "malformed types",
            vec![("types", Value::from("monitor"))],
            OTHER,
        ),
    ];
    for (name, chosen, response) in cases {
        let selected = portal.frontend.select(FRONTEND, FIRST, &chosen);
        assert_eq!(
            portal.frontend.response(selected).0,
            response,
            "case: {name}"
        );
    }
    let unknown = portal.frontend.select(FRONTEND, SECOND, &[]);
    assert_eq!(portal.frontend.response(unknown).0, OTHER);
    let unknown = portal.frontend.start(FRONTEND, SECOND, ASK);
    assert_eq!(portal.frontend.response(unknown).0, OTHER);
    let twice = portal.frontend.create(FRONTEND, FIRST, "app");
    assert_eq!(portal.frontend.response(twice).0, OTHER);
}

#[test]
fn a_share_ends_and_is_announced_when_its_monitor_changes() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    let capture = portal.streaming(FIRST, ASK, 11);
    portal.supervisor.displays_changed();
    assert!(!portal.frontend.closed(FIRST, QUIET));
    *portal.displays.screens.lock() = vec![screen("DP-2", 1920), screen("HDMI-0", 4480)];
    portal.supervisor.displays_changed();
    assert!(portal.frontend.closed(FIRST, WAIT));
    eventually("the capture stops", || capture.stopped());
    thread::sleep(QUIET);
    portal.counted(&["shared"]);
}

#[test]
fn the_picker_offers_the_monitor_the_app_chose_last() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    portal.streaming(FIRST, ASK, 5);
    let closed = portal.frontend.close_session(FRONTEND, FIRST);
    portal.frontend.reply(closed);
    portal.frontend.ready(SECOND, "app", 1);
    portal.frontend.start(FRONTEND, SECOND, ASK_AGAIN);
    portal.picker.window(1);
    assert_eq!(
        *portal.picker.preselects.lock(),
        vec![None, Some("DP-2".to_owned())]
    );
}

#[test]
fn closing_everything_ends_every_share_and_answers_every_open_start() {
    let portal = portal();
    portal.frontend.ready(FIRST, "app", 1);
    portal.frontend.ready(SECOND, "other", 1);
    let capture = portal.streaming(FIRST, ASK, 2);
    let started = portal.frontend.start(FRONTEND, SECOND, ASK_AGAIN);
    let window = portal.picker.window(1);
    drop(portal.supervisor.shutdown());
    assert!(capture.stopped());
    assert!(window.cancelled());
    assert_eq!(portal.frontend.response(started).0, OTHER);
    assert!(portal.frontend.closed(FIRST, WAIT));
    assert!(portal.frontend.closed(SECOND, WAIT));
}
