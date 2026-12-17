use qol_windowing::platform::linux::server_time;
use qol_windowing::{WindowId, WindowOps, WindowRect};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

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
        crate::actions::front::bring_to_front(id, "");
        Ok(true)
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

pub fn close_window(window_id: u32) -> super::CloseOutcome {
    let Some((conn, root)) = connect() else {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_connection");
        return super::CloseOutcome::Unsupported;
    };
    let Some(atom) = intern(&conn, b"_NET_CLOSE_WINDOW") else {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_atom");
        return super::CloseOutcome::Unsupported;
    };
    if server_time::ensure_baseline(&conn, root).is_none() {
        qol_runtime::probe!("CLOSE_WIN", "wid={window_id} outcome=no_timestamp");
        return super::CloseOutcome::Unsupported;
    }
    let Some(time) = server_time::now() else {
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

    #[test]
    fn close_window_payload_uses_ewmh_field_order() {
        assert_eq!(close_window_payload(42), [42, 2, 0, 0, 0]);
    }
}
