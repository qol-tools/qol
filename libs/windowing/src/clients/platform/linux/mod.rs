mod wm_data;

use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::clients::Client;
use wm_data::{
    class_from, is_minimized, is_skipped, pid_from, title_from, top_first, words, Atoms,
};

const MAX_WORDS: u32 = 16_384;

struct Names {
    stacking: u32,
    list: u32,
    pid: u32,
    name: u32,
    state: u32,
    window_type: u32,
    atoms: Atoms,
}

pub(crate) fn list() -> Vec<Client> {
    read().unwrap_or_default()
}

fn read() -> Option<Vec<Client>> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let names = Names::intern(&conn)?;
    let mut windows = property_words(&conn, root, names.stacking)?;
    if windows.is_empty() {
        windows = property_words(&conn, root, names.list)?;
    }
    let mut clients = Vec::new();
    for window in top_first(windows) {
        if let Some(client) = read_client(&conn, root, window, &names) {
            clients.push(client);
        }
    }
    Some(clients)
}

fn read_client(conn: &RustConnection, root: u32, window: u32, names: &Names) -> Option<Client> {
    let window_type = property_words(conn, window, names.window_type)?;
    let state = property_words(conn, window, names.state)?;
    if is_skipped(&window_type, &state, &names.atoms) {
        return None;
    }
    let pid = pid_from(&property_words(conn, window, names.pid)?);
    let title = title_from(
        &property_bytes(conn, window, names.name)?,
        &property_bytes(conn, window, AtomEnum::WM_NAME.into())?,
    );
    let class = class_from(&property_bytes(conn, window, AtomEnum::WM_CLASS.into())?);
    let geometry = conn.get_geometry(window).ok()?.reply().ok()?;
    let origin = conn
        .translate_coordinates(window, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some(Client {
        window,
        pid,
        title,
        class,
        x: i32::from(origin.dst_x),
        y: i32::from(origin.dst_y),
        width: u32::from(geometry.width),
        height: u32::from(geometry.height),
        minimized: is_minimized(&state, &names.atoms),
    })
}

fn property_words(conn: &RustConnection, window: u32, property: u32) -> Option<Vec<u32>> {
    let reply = property_reply(conn, window, property)?;
    Some(words(reply.format, &reply.value))
}

fn property_bytes(conn: &RustConnection, window: u32, property: u32) -> Option<Vec<u8>> {
    Some(property_reply(conn, window, property)?.value)
}

fn property_reply(
    conn: &RustConnection,
    window: u32,
    property: u32,
) -> Option<x11rb::protocol::xproto::GetPropertyReply> {
    conn.get_property(false, window, property, AtomEnum::ANY, 0, MAX_WORDS)
        .ok()?
        .reply()
        .ok()
}

fn intern(conn: &RustConnection, name: &[u8]) -> Option<u32> {
    Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

impl Names {
    fn intern(conn: &RustConnection) -> Option<Self> {
        Some(Self {
            stacking: intern(conn, b"_NET_CLIENT_LIST_STACKING")?,
            list: intern(conn, b"_NET_CLIENT_LIST")?,
            pid: intern(conn, b"_NET_WM_PID")?,
            name: intern(conn, b"_NET_WM_NAME")?,
            state: intern(conn, b"_NET_WM_STATE")?,
            window_type: intern(conn, b"_NET_WM_WINDOW_TYPE")?,
            atoms: Atoms {
                normal: intern(conn, b"_NET_WM_WINDOW_TYPE_NORMAL")?,
                dialog: intern(conn, b"_NET_WM_WINDOW_TYPE_DIALOG")?,
                skip_taskbar: intern(conn, b"_NET_WM_STATE_SKIP_TASKBAR")?,
                hidden: intern(conn, b"_NET_WM_STATE_HIDDEN")?,
            },
        })
    }
}
