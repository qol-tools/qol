use qol_sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::OnceLock;
use std::time::Instant;

use qol_windowing::focus::{
    self, Activation, ActivationEnd, FocusCall, FocusOps, FocusReply, Wait,
};
use qol_windowing::{WindowId, WindowOps, WindowRect};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

mod trace;

static ACTIVATOR: Mutex<Option<Sender<u32>>> = Mutex::new(None);

pub struct Platform;

impl WindowOps for Platform {
    fn enumerate_windows(&self) -> Result<Vec<WindowId>, String> {
        Ok(crate::discovery::native::get_open_windows()
            .into_iter()
            .map(|window| WindowId::from_u32(window.id))
            .collect())
    }

    fn window_geometry(&self, _window_id: &WindowId) -> Result<Option<WindowRect>, String> {
        Err("alt-tab: window geometry is not implemented on Linux".to_string())
    }

    fn move_resize(&self, _window_id: &WindowId, _rect: WindowRect) -> Result<(), String> {
        Err("alt-tab: window move/resize is not implemented on Linux".to_string())
    }

    fn focus_window(&self, window_id: &WindowId) -> Result<bool, String> {
        let id = x11_window_id(window_id)?;
        Ok(activate_window(id))
    }

    fn minimize_window(&self, window_id: &WindowId) -> Result<bool, String> {
        let id = x11_window_id(window_id)?;
        Ok(minimize_window_by_id(id))
    }

    fn restore_window(&self, window_id: &WindowId) -> Result<bool, String> {
        let id = x11_window_id(window_id)?;
        let Some((conn, root)) = connect() else {
            return Ok(false);
        };
        let Some(atom) = intern(&conn, b"WM_CHANGE_STATE") else {
            return Ok(false);
        };
        Ok(send_to_root(&conn, root, id, atom, [1, 0, 0, 0, 0]))
    }
}

fn x11_window_id(window_id: &WindowId) -> Result<u32, String> {
    window_id
        .as_u32()
        .ok_or_else(|| format!("alt-tab: not an X11 window id: {}", window_id.as_str()))
}

pub fn activate_window(window_id: u32) -> bool {
    if window_id == 0 {
        return false;
    }
    activate_window_with(window_id, start_activator)
}

fn activate_window_with(window_id: u32, starter: impl Fn() -> Sender<u32>) -> bool {
    let mut slot = ACTIVATOR.lock();
    if slot.is_none() {
        *slot = Some(starter());
    }
    let sent = slot
        .as_ref()
        .expect("activator slot was just filled")
        .send(window_id)
        .is_ok();
    if !sent {
        *slot = None;
    }
    sent
}

pub fn cancel_pending_activation() {}

fn start_activator() -> Sender<u32> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || run_activator(rx));
    tx
}

fn run_activator(rx: Receiver<u32>) {
    let Some(activator) = Activator::new() else {
        return;
    };
    let Ok(mut target) = rx.recv() else {
        return;
    };
    loop {
        while let Ok(newer) = rx.try_recv() {
            target = newer;
        }
        match activator.drive(target, &rx) {
            DriveOutcome::Newer(newer) => target = newer,
            DriveOutcome::Park => {
                let Ok(next) = rx.recv() else {
                    return;
                };
                target = next;
            }
            DriveOutcome::Dead => return,
        }
    }
}

enum DriveOutcome {
    Newer(u32),
    Park,
    Dead,
}

struct Activator {
    conn: RustConnection,
    root: u32,
    active_atom: u32,
}

impl Activator {
    fn new() -> Option<Self> {
        let (conn, screen_num) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen_num].root;
        let active_atom = intern(&conn, b"_NET_ACTIVE_WINDOW")?;
        ensure_server_baseline(&conn, root)?;
        Some(Self {
            conn,
            root,
            active_atom,
        })
    }

    fn drive(&self, target: u32, rx: &Receiver<u32>) -> DriveOutcome {
        let mut ops = ActivatorFocus {
            activator: self,
            rx,
        };
        match focus::run(Activation::new(target), &mut ops) {
            ActivationEnd::Parked => DriveOutcome::Park,
            ActivationEnd::Newer(newer) => DriveOutcome::Newer(newer),
            ActivationEnd::Dead => DriveOutcome::Dead,
        }
    }

    fn send_activate(&self, window_id: u32) -> Option<u32> {
        let time = server_now().unwrap_or(0);
        let event = ClientMessageEvent::new(32, window_id, self.active_atom, [2, time, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        self.conn.send_event(false, self.root, mask, event).ok()?;
        self.conn.flush().ok()?;
        Some(time)
    }

    fn active_window(&self) -> Result<Option<u32>, ()> {
        let reply = self
            .conn
            .get_property(false, self.root, self.active_atom, AtomEnum::WINDOW, 0, 1)
            .map_err(|_| ())?
            .reply()
            .map_err(|_| ())?;
        Ok(reply.value32().and_then(|mut values| values.next()))
    }
}

struct ActivatorFocus<'a> {
    activator: &'a Activator,
    rx: &'a Receiver<u32>,
}

impl FocusOps for ActivatorFocus<'_> {
    fn perform(&mut self, call: FocusCall) -> FocusReply {
        match call {
            FocusCall::RequestActivation(window) => match self.activator.send_activate(window) {
                Some(time) => {
                    trace::activating(&self.activator.conn, window, time);
                    FocusReply::Sent
                }
                None => FocusReply::Failed,
            },
            FocusCall::ActiveWindow => match self.activator.active_window() {
                Ok(active) => FocusReply::Window(active),
                Err(()) => FocusReply::Failed,
            },
            FocusCall::Wait(step) => FocusReply::Waited(match self.rx.recv_timeout(step) {
                Ok(newer) => Wait::Newer(newer),
                Err(RecvTimeoutError::Disconnected) => Wait::Closed,
                Err(RecvTimeoutError::Timeout) => Wait::Elapsed,
            }),
            FocusCall::InputFocus | FocusCall::TakeFocusReturn | FocusCall::SetInputFocus(_) => {
                FocusReply::Unsupported
            }
        }
    }
}

static SERVER_TIME_BASELINE: OnceLock<(u32, Instant)> = OnceLock::new();

fn ensure_server_baseline(conn: &impl Connection, root: u32) -> Option<()> {
    if SERVER_TIME_BASELINE.get().is_some() {
        return Some(());
    }
    let baseline = probe_server_time(conn, root)?;
    let _ = SERVER_TIME_BASELINE.set(baseline);
    Some(())
}

fn server_now() -> Option<u32> {
    let (server_ms, at) = *SERVER_TIME_BASELINE.get()?;
    Some(server_ms.wrapping_add(at.elapsed().as_millis() as u32))
}

fn probe_server_time(conn: &impl Connection, root: u32) -> Option<(u32, Instant)> {
    let window = conn.generate_id().ok()?;
    conn.create_window(
        0,
        window,
        root,
        -100,
        -100,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .ok()?;
    let probe = intern(conn, b"_QOL_ALT_TAB_TIME")?;
    let empty: &[u8] = &[];
    conn.change_property8(PropMode::APPEND, window, probe, AtomEnum::STRING, empty)
        .ok()?;
    conn.flush().ok()?;

    let time = loop {
        match conn.wait_for_event().ok()? {
            Event::PropertyNotify(notify) if notify.window == window => break notify.time,
            _ => continue,
        }
    };
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
    Some((time, Instant::now()))
}

pub fn close_window(window_id: u32) -> super::CloseOutcome {
    let Some((conn, root)) = connect() else {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_connection");
        return super::CloseOutcome::Unsupported;
    };
    let Some(atom) = intern(&conn, b"_NET_CLOSE_WINDOW") else {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_atom");
        return super::CloseOutcome::Unsupported;
    };
    if ensure_server_baseline(&conn, root).is_none() {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_timestamp");
        return super::CloseOutcome::Unsupported;
    }
    let Some(time) = server_now() else {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_timestamp");
        return super::CloseOutcome::Unsupported;
    };
    let payload = close_window_payload(time);
    if !send_to_root(&conn, root, window_id, atom, payload) {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=send_failed");
        return super::CloseOutcome::Unsupported;
    }
    qol_runtime::probe!(
        "CLOSE_WIN",
        "wid={window_id} outcome=sent timestamp={time} payload={payload:?}"
    );
    super::CloseOutcome::Closed {
        quit_app: false,
        awaits_destroy_event: false,
    }
}

fn close_window_payload(timestamp: u32) -> [u32; 5] {
    [timestamp, 2, 0, 0, 0]
}

pub fn quit_app(window_id: u32) {
    let Some((conn, _)) = connect() else {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=no_connection");
        return;
    };
    let Some(pid_atom) = intern(&conn, b"_NET_WM_PID") else {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=no_pid_atom");
        return;
    };
    let Ok(reply) = conn.get_property(false, window_id, pid_atom, AtomEnum::CARDINAL, 0, 1) else {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=no_property");
        return;
    };
    let Ok(prop) = reply.reply() else {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=no_reply");
        return;
    };
    let Some(pid) = prop.value32().and_then(|mut v| v.next()) else {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=no_pid");
        return;
    };
    let result = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    if result == 0 {
        qol_runtime::probe!("QUIT_APP", "wid={window_id} outcome=sigterm_sent pid={pid}");
        return;
    }
    let error = std::io::Error::last_os_error();
    qol_runtime::probe!(
        "QUIT_APP",
        "wid={window_id} outcome=sigterm_failed pid={pid} error={error}"
    );
}

pub fn minimize_window_by_id(window_id: u32) -> bool {
    let Some((conn, root)) = connect() else {
        return false;
    };
    let Some(atom) = intern(&conn, b"WM_CHANGE_STATE") else {
        return false;
    };
    send_to_root(&conn, root, window_id, atom, [3, 0, 0, 0, 0])
}

fn connect() -> Option<(RustConnection, u32)> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    Some((conn, root))
}

fn intern(conn: &impl Connection, name: &[u8]) -> Option<u32> {
    conn.intern_atom(false, name)
        .ok()?
        .reply()
        .ok()
        .map(|r| r.atom)
}

fn send_to_root(
    conn: &impl Connection,
    root: u32,
    window: u32,
    message_type: u32,
    data: [u32; 5],
) -> bool {
    let event = ClientMessageEvent::new(32, window, message_type, data);
    let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
    let Ok(cookie) = conn.send_event(false, root, mask, event) else {
        return false;
    };
    cookie.check().is_ok() && conn.flush().is_ok()
}

pub fn destroyed_windows() -> Option<futures::channel::mpsc::UnboundedReceiver<u32>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn reset_activator_slot() {
        *ACTIVATOR.lock() = None;
    }

    #[test]
    fn dead_activator_is_rearmed_on_next_call() {
        let _serial = crate::actions::ACTIVATOR_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reset_activator_slot();
        let calls = AtomicUsize::new(0);
        let (live_tx, live_rx) = mpsc::channel();
        let starter = || {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                let (tx, rx) = mpsc::channel();
                drop(rx);
                tx
            } else {
                live_tx.clone()
            }
        };
        assert!(
            !activate_window_with(11, starter),
            "first call uses the dead activator and must fail"
        );
        assert!(
            activate_window_with(22, starter),
            "second call must spawn a fresh activator"
        );
        assert_eq!(
            live_rx.recv_timeout(Duration::from_secs(5)),
            Ok(22),
            "the re-armed activator must deliver the window id"
        );
        reset_activator_slot();
    }

    #[test]
    fn healthy_activator_passes_window_id() {
        let _serial = crate::actions::ACTIVATOR_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reset_activator_slot();
        let (tx, rx) = mpsc::channel();
        let starter = move || tx.clone();
        assert!(
            activate_window_with(77, starter),
            "healthy activator accepts the message"
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(77),
            "the window id must arrive unchanged"
        );
        reset_activator_slot();
    }

    #[test]
    fn close_window_payload_uses_ewmh_field_order() {
        assert_eq!(close_window_payload(42), [42, 2, 0, 0, 0]);
    }
}
