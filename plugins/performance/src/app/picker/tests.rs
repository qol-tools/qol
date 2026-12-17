use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qol_sync::Mutex;

use super::{Helper, HelperPicker, Launch};
use crate::capture_path::{PathError, Pick, PickTrace, Picker, PickerWindow, Source, SourceTypes};
use crate::picker_link::{decode_command, encode, Command, Reply};

const WAIT: Duration = Duration::from_secs(5);

struct LineSink(Sender<String>);

impl Write for LineSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.0.send(String::from_utf8_lossy(buf).into_owned());
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Wire {
    sent: Receiver<String>,
    replies: Option<Sender<String>>,
    stopped: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    wires: Mutex<Vec<Wire>>,
    launches: AtomicUsize,
    broken: AtomicBool,
}

#[derive(Clone, Default)]
struct FakeLaunch(Arc<Shared>);

impl Launch for FakeLaunch {
    fn launch(&self) -> io::Result<Helper> {
        if self.0.broken.load(Ordering::SeqCst) {
            return Err(io::Error::other("no helper binary"));
        }
        let (sent_tx, sent) = channel();
        let (reply_tx, reply_rx) = channel::<String>();
        let stopped = Arc::new(AtomicBool::new(false));
        self.0.wires.lock().push(Wire {
            sent,
            replies: Some(reply_tx),
            stopped: stopped.clone(),
        });
        self.0.launches.fetch_add(1, Ordering::SeqCst);
        Ok(Helper {
            lines: Box::new(reply_rx.into_iter()),
            input: Box::new(LineSink(sent_tx)),
            stop: Box::new(move || stopped.store(true, Ordering::SeqCst)),
        })
    }
}

impl FakeLaunch {
    fn launches(&self) -> usize {
        self.0.launches.load(Ordering::SeqCst)
    }

    fn next_sent(&self, helper: usize) -> Command {
        let line = {
            let wires = self.0.wires.lock();
            wires[helper]
                .sent
                .recv_timeout(WAIT)
                .expect("the helper was sent a line")
        };
        decode_command(&line).expect("the daemon sends only commands")
    }

    fn next_open_id(&self, helper: usize) -> u64 {
        match self.next_sent(helper) {
            Command::Open { id, .. } => id,
            other => panic!("expected an open, got {other:?}"),
        }
    }

    fn reply(&self, helper: usize, reply: &Reply) {
        let wires = self.0.wires.lock();
        let replies = wires[helper].replies.as_ref().expect("the helper lives");
        replies.send(encode(reply)).expect("the daemon listens");
    }

    fn kill(&self, helper: usize) {
        self.0.wires.lock()[helper].replies.take();
    }

    fn stopped(&self, helper: usize) -> bool {
        self.0.wires.lock()[helper].stopped.load(Ordering::SeqCst)
    }
}

fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(5));
    }
}

fn picker() -> (HelperPicker<FakeLaunch>, FakeLaunch) {
    let launch = FakeLaunch::default();
    (HelperPicker::new(launch.clone()), launch)
}

fn open(picker: &HelperPicker<FakeLaunch>) -> Result<Box<dyn PickerWindow>, PathError> {
    picker.open(SourceTypes::Both, Some("DP-2"), PickTrace::begin(1))
}

fn chosen(id: u64, connector: &str) -> Reply {
    Reply::from_pick(id, &Pick::Chosen(Source::Monitor(connector.into())))
}

fn monitor(connector: &str) -> Result<Pick, PathError> {
    Ok(Pick::Chosen(Source::Monitor(connector.into())))
}

#[test]
fn an_open_is_one_request_scoped_message_and_its_reply_answers_it() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();

    let Command::Open {
        id,
        types,
        preselect,
        trace,
    } = launch.next_sent(0)
    else {
        panic!("the first line is an open");
    };
    assert_eq!(types, 3);
    assert_eq!(preselect.as_deref(), Some("DP-2"));
    assert!(trace.is_some());

    launch.reply(0, &chosen(id, "DP-2"));
    assert_eq!(window.wait(), monitor("DP-2"));
    assert_eq!(launch.launches(), 1);
}

#[test]
fn every_open_gets_its_own_id_and_reuses_the_one_helper() {
    let (picker, launch) = picker();
    let first = open(&picker).unwrap();
    let first_id = launch.next_open_id(0);
    launch.reply(0, &Reply::from_pick(first_id, &Pick::Cancelled));
    assert_eq!(first.wait(), Ok(Pick::Cancelled));

    let second = open(&picker).unwrap();
    let second_id = launch.next_open_id(0);
    launch.reply(0, &chosen(second_id, "DP-0"));

    assert_ne!(first_id, second_id);
    assert_eq!(second.wait(), monitor("DP-0"));
    assert_eq!(launch.launches(), 1);
}

#[test]
fn a_reply_for_another_request_is_dropped_and_the_right_one_still_answers() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);

    launch.reply(0, &chosen(id + 100, "DP-0"));
    launch.reply(0, &chosen(id, "DP-2"));

    assert_eq!(window.wait(), monitor("DP-2"));
}

#[test]
fn a_request_is_answered_once_even_when_the_helper_repeats_itself() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);

    launch.reply(0, &chosen(id, "DP-2"));
    launch.reply(0, &chosen(id, "DP-0"));
    launch.reply(0, &Reply::Cancelled { id });
    assert_eq!(window.wait(), monitor("DP-2"));
    assert_eq!(window.wait(), Ok(Pick::Cancelled));

    let next = open(&picker).unwrap();
    let next_id = launch.next_open_id(0);
    launch.reply(0, &chosen(next_id, "HDMI-0"));
    assert_eq!(next.wait(), monitor("HDMI-0"));
}

#[test]
fn a_cancel_answers_cancelled_tells_the_helper_and_makes_its_late_reply_stale() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);

    window.cancel();
    assert_eq!(window.wait(), Ok(Pick::Cancelled));
    assert_eq!(launch.next_sent(0), Command::Cancel { id });

    launch.reply(0, &chosen(id, "DP-0"));
    let next = open(&picker).unwrap();
    let next_id = launch.next_open_id(0);
    launch.reply(0, &chosen(next_id, "DP-2"));
    assert_eq!(next.wait(), monitor("DP-2"));
}

#[test]
fn a_cancel_after_the_answer_sends_nothing() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);
    launch.reply(0, &chosen(id, "DP-2"));
    assert_eq!(window.wait(), monitor("DP-2"));

    window.cancel();
    let next = open(&picker).unwrap();

    assert!(matches!(launch.next_sent(0), Command::Open { .. }));
    drop(next);
}

#[test]
fn a_failed_reply_is_a_fault_not_a_cancel() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);

    launch.reply(0, &Reply::failed(id, "no screen is connected"));

    assert_eq!(
        window.wait(),
        Err(PathError::Fault("no screen is connected".into()))
    );
}

#[test]
fn a_helper_that_dies_cancels_the_pending_request_and_the_next_open_recovers() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    launch.next_open_id(0);

    launch.kill(0);
    assert_eq!(window.wait(), Ok(Pick::Cancelled));
    eventually("the dead helper is reaped", || launch.stopped(0));

    let again = open(&picker).unwrap();
    let id = launch.next_open_id(1);
    launch.reply(1, &chosen(id, "DP-0"));

    assert_eq!(again.wait(), monitor("DP-0"));
    assert_eq!(launch.launches(), 2);
}

#[test]
fn a_reply_from_a_dead_helper_never_answers_a_request_of_its_successor() {
    let (picker, launch) = picker();
    let old = open(&picker).unwrap();
    let old_id = launch.next_open_id(0);
    launch.kill(0);
    assert_eq!(old.wait(), Ok(Pick::Cancelled));

    let fresh = open(&picker).unwrap();
    let fresh_id = launch.next_open_id(1);
    assert_ne!(old_id, fresh_id);
    launch.reply(1, &chosen(old_id, "DP-0"));
    launch.reply(1, &chosen(fresh_id, "DP-2"));

    assert_eq!(fresh.wait(), monitor("DP-2"));
}

#[test]
fn a_helper_that_cannot_start_fails_the_open_and_the_next_open_tries_again() {
    let (picker, launch) = picker();
    launch.0.broken.store(true, Ordering::SeqCst);
    assert!(matches!(open(&picker), Err(PathError::Fault(_))));
    assert_eq!(launch.launches(), 0);

    launch.0.broken.store(false, Ordering::SeqCst);
    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);
    launch.reply(0, &chosen(id, "DP-2"));

    assert_eq!(window.wait(), monitor("DP-2"));
}

#[test]
fn warming_starts_the_helper_once_and_an_open_then_reuses_it() {
    let (picker, launch) = picker();
    picker.warm();
    picker.warm();
    assert_eq!(launch.launches(), 1);

    let window = open(&picker).unwrap();
    let id = launch.next_open_id(0);
    launch.reply(0, &chosen(id, "DP-2"));

    assert_eq!(window.wait(), monitor("DP-2"));
    assert_eq!(launch.launches(), 1);
}

#[test]
fn the_look_reaches_a_live_helper_and_a_fresh_one_before_its_first_open() {
    let (picker, launch) = picker();
    picker.follow_look((Some("slate".into()), Some("amber".into())));
    assert_eq!(launch.launches(), 0);

    picker.warm();
    let theme = Command::Theme {
        native: Some("slate".into()),
        accent: Some("amber".into()),
    };
    assert_eq!(launch.next_sent(0), theme);

    picker.follow_look((Some("bone".into()), None));
    assert_eq!(
        launch.next_sent(0),
        Command::Theme {
            native: Some("bone".into()),
            accent: None
        }
    );

    launch.kill(0);
    eventually("the dead helper is reaped", || launch.stopped(0));
    let window = open(&picker).unwrap();
    assert_eq!(
        launch.next_sent(1),
        Command::Theme {
            native: Some("bone".into()),
            accent: None
        }
    );
    assert!(matches!(launch.next_sent(1), Command::Open { .. }));
    drop(window);
}

#[test]
fn shutting_down_cancels_what_is_open_and_stops_the_helper() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    launch.next_open_id(0);

    picker.shutdown();

    assert_eq!(window.wait(), Ok(Pick::Cancelled));
    assert!(launch.stopped(0));
}

#[test]
fn dropping_the_picker_stops_the_helper() {
    let (picker, launch) = picker();
    picker.warm();

    drop(picker);

    assert!(launch.stopped(0));
}

#[test]
fn an_unreadable_reply_cancels_the_waiter_and_retires_the_helper() {
    let (picker, launch) = picker();
    let window = open(&picker).unwrap();
    launch.next_open_id(0);
    launch.0.wires.lock()[0]
        .replies
        .as_ref()
        .unwrap()
        .send("bad reply".into())
        .unwrap();
    assert_eq!(window.wait(), Ok(Pick::Cancelled));
    eventually("the broken helper is reaped", || launch.stopped(0));
    let next = open(&picker).unwrap();
    let id = launch.next_open_id(1);
    launch.reply(1, &chosen(id, "DP-2"));
    assert_eq!(next.wait(), monitor("DP-2"));
}
