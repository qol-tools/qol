use x11rb::connection::Connection;
use x11rb::properties::WmHints;
use x11rb::protocol::shape;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

use std::collections::BTreeMap;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use qol_sync::Mutex;
use qol_windowing::focus::{
    self, FocusCall, FocusOps, FocusReply, FocusTarget, HandBack, HandBackEnd,
};
use qol_windowing::platform::linux::active_window::ActiveWindow;

use super::{NativeOutline, PopupPresentation};

pub struct Platform;

impl PopupPresentation for Platform {
    fn prepare_monitor_outline() -> anyhow::Result<Option<Box<dyn NativeOutline>>> {
        outline::prepare()
    }

    fn present_topmost(title: &str) {
        force_composite_below(composite_owner(title));
        make_override_redirect(title);
    }

    fn restore_composite(title: &str) {
        restore_composite(composite_owner(title));
    }
}

pub struct InputWatch;

impl InputWatch {
    pub async fn next(&mut self) -> Option<crate::popup_window::InputEvent> {
        None
    }
}

pub fn watch_input(_title: &str) -> Option<InputWatch> {
    None
}

fn composite_owner(title: &str) -> &str {
    title.split('@').next().unwrap_or(title)
}

static GHOST_ALPHA: AtomicU32 = AtomicU32::new(0);

static OPACITY_CACHE: Mutex<BTreeMap<String, (u32, Option<u32>)>> = Mutex::new(BTreeMap::new());

fn cached_card(title: &str) -> Option<u32> {
    OPACITY_CACHE.lock().get(title).and_then(|entry| entry.1)
}

fn store_card(title: &str, wid: u32, card: Option<u32>) {
    OPACITY_CACHE.lock().insert(title.to_string(), (wid, card));
}

fn cached_valid_wid(
    conn: &impl Connection,
    name_atom: u32,
    utf8_atom: u32,
    title: &str,
) -> Option<u32> {
    let wid = OPACITY_CACHE.lock().get(title).map(|entry| entry.0)?;
    let matches = window_title_matches(conn, wid, name_atom, utf8_atom, title)
        || window_title_matches(
            conn,
            wid,
            AtomEnum::WM_NAME.into(),
            AtomEnum::ANY.into(),
            title,
        );
    matches.then_some(wid)
}

fn resolve_window(
    conn: &impl Connection,
    root: u32,
    list_atom: u32,
    name_atom: u32,
    utf8_atom: u32,
    title: &str,
) -> Option<u32> {
    if let Some(wid) = cached_valid_wid(conn, name_atom, utf8_atom, title) {
        return Some(wid);
    }
    let wid = find_window_by_title(conn, root, list_atom, name_atom, utf8_atom, title)?;
    store_card(title, wid, None);
    Some(wid)
}

fn connect_with_atoms() -> Option<(impl Connection, usize, u32, u32, u32, u32)> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    let list_atom = intern(&conn, b"_NET_CLIENT_LIST")?;
    let name_atom = intern(&conn, b"_NET_WM_NAME")?;
    let utf8_atom = intern(&conn, b"UTF8_STRING")?;
    Some((conn, screen_num, root, list_atom, name_atom, utf8_atom))
}

#[derive(Clone)]
pub struct WindowGeometrySession {
    conn: Arc<x11rb::rust_connection::RustConnection>,
    root: u32,
    wid: u32,
    target: u32,
    title: Arc<str>,
}

pub fn window_geometry_session(title: &str) -> Option<WindowGeometrySession> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    let list_atom = intern(&conn, b"_NET_CLIENT_LIST")?;
    let name_atom = intern(&conn, b"_NET_WM_NAME")?;
    let utf8_atom = intern(&conn, b"UTF8_STRING")?;
    let wid = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    let target = top_level_frame(&conn, root, wid).unwrap_or(wid);
    Some(WindowGeometrySession {
        conn: Arc::new(conn),
        root,
        wid,
        target,
        title: title.into(),
    })
}

impl WindowGeometrySession {
    pub fn set_bounds(&self, x: i32, y: i32, width: u32, height: u32) {
        let aux = ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(width.max(1))
            .height(height.max(1));
        let _ = self.conn.configure_window(self.wid, &aux);
        let _ = self.conn.flush();
    }

    pub fn set_position(&self, x: i32, y: i32) {
        let aux = ConfigureWindowAux::new().x(x).y(y);
        let _ = self.conn.configure_window(self.wid, &aux);
        let _ = self.conn.flush();
    }

    pub fn reposition(&self, x: i32, y: i32) -> bool {
        let (x, y) = frame_origin_for(&*self.conn, self.wid, self.target, x, y);
        let aux = ConfigureWindowAux::new().x(x).y(y);
        let moved = self.conn.configure_window(self.target, &aux).is_ok();
        let flushed = self.conn.flush().is_ok();
        qol_runtime::probe!(
            "X11_GEOMETRY_SESSION",
            "operation=reposition client={} target={} root={} x={x} y={y} moved={moved} flushed={flushed}",
            self.wid,
            self.target,
            self.root
        );
        moved && flushed
    }

    pub fn client_origin(&self) -> Option<(i32, i32)> {
        self.bounds().map(|(x, y, _, _)| (x, y))
    }

    pub fn pointer_root(&self) -> Option<(i32, i32)> {
        let reply = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((i32::from(reply.root_x), i32::from(reply.root_y)))
    }

    pub fn bounds(&self) -> Option<(i32, i32, u32, u32)> {
        let geometry = self.conn.get_geometry(self.wid).ok()?.reply().ok()?;
        let coords = self
            .conn
            .translate_coordinates(self.wid, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        Some((
            i32::from(coords.dst_x),
            i32::from(coords.dst_y),
            u32::from(geometry.width),
            u32::from(geometry.height),
        ))
    }

    pub fn pointer_on(&self) -> Option<crate::popup_window::PointerOnWindow> {
        pointer_on(&*self.conn, self.root, self.wid)
    }

    pub fn pressed(&self) -> Option<bool> {
        let pointer = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some(u16::from(pointer.mask) & u16::from(KeyButMask::BUTTON1) != 0)
    }

    pub fn set_input_region(&self, x: i16, y: i16, width: u16, height: u16) -> bool {
        let region = remember_input_region(&self.title, x, y, width, height);
        set_input_rectangles(&*self.conn, self.wid, &[region])
    }

    pub fn anchor_content(&self, right: bool, bottom: bool) {
        let gravity = match (right, bottom) {
            (false, false) => Gravity::NORTH_WEST,
            (true, false) => Gravity::NORTH_EAST,
            (false, true) => Gravity::SOUTH_WEST,
            (true, true) => Gravity::SOUTH_EAST,
        };
        let attributes = ChangeWindowAttributesAux::new().bit_gravity(gravity);
        let _ = self.conn.change_window_attributes(self.wid, &attributes);
        let _ = self.conn.flush();
    }
}

pub fn window_bounds_primary_anchored(window: &mut gpui::Window) -> gpui::Bounds<gpui::Pixels> {
    window.bounds()
}

const ESCAPE_KEYSYM: u32 = 0xff1b;

pub struct EscapeGrab {
    pressed: Arc<AtomicBool>,
    stop_write: i32,
    conn: Arc<x11rb::rust_connection::RustConnection>,
    root: Window,
    keycode: u8,
}

impl EscapeGrab {
    pub fn take_pressed(&self) -> bool {
        self.pressed.swap(false, Ordering::AcqRel)
    }
}

impl Drop for EscapeGrab {
    fn drop(&mut self) {
        signal_stop(self.stop_write);
        let _ = self.conn.ungrab_key(self.keycode, self.root, ModMask::ANY);
        let _ = self.conn.flush();
    }
}

pub fn grab_escape() -> Option<EscapeGrab> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    let first = conn.setup().min_keycode;
    let count = conn.setup().max_keycode - first + 1;
    let mapping = conn.get_keyboard_mapping(first, count).ok()?.reply().ok()?;
    let per = usize::from(mapping.keysyms_per_keycode.max(1));
    let index = mapping
        .keysyms
        .chunks(per)
        .position(|keysyms| keysyms.contains(&ESCAPE_KEYSYM))?;
    let keycode = first + u8::try_from(index).ok()?;
    for locks in [
        ModMask::from(0u16),
        ModMask::M2,
        ModMask::LOCK,
        ModMask::M2 | ModMask::LOCK,
    ] {
        conn.grab_key(
            false,
            root,
            locks,
            keycode,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .ok()?
        .check()
        .ok()?;
    }
    conn.flush().ok()?;
    let (stop_read, stop_write) = stop_pipe()?;
    let pressed = Arc::new(AtomicBool::new(false));
    let conn = Arc::new(conn);
    let fd = conn.stream().as_raw_fd();
    let (seen, events) = (pressed.clone(), conn.clone());
    let spawned = std::thread::Builder::new()
        .name("qol-escape-grab".to_string())
        .spawn(move || {
            while wait_for_x11(fd, stop_read) {
                while let Ok(Some(event)) = events.poll_for_event() {
                    if matches!(event, Event::KeyPress(_)) {
                        seen.store(true, Ordering::Release);
                    }
                }
            }
            unsafe {
                libc::close(stop_read);
            }
        })
        .is_ok();
    let grab = EscapeGrab {
        pressed,
        stop_write,
        conn,
        root,
        keycode,
    };
    if !spawned {
        unsafe {
            libc::close(stop_read);
        }
        return None;
    }
    Some(grab)
}

pub fn work_area_within(monitor: gpui::Bounds<gpui::Pixels>) -> Option<gpui::Bounds<gpui::Pixels>> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    let cardinals = |name: &[u8]| -> Option<Vec<i64>> {
        let atom = intern(&conn, name)?;
        let reply = conn
            .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1024)
            .ok()?
            .reply()
            .ok()?;
        let values: Vec<i64> = reply.value32()?.map(i64::from).collect();
        Some(values)
    };
    let desktop = cardinals(b"_NET_CURRENT_DESKTOP")
        .and_then(|values| values.first().copied())
        .unwrap_or(0);
    let areas = cardinals(format!("_GTK_WORKAREAS_D{desktop}").as_bytes())
        .filter(|values| values.len() >= 4)
        .or_else(|| {
            cardinals(b"_NET_WORKAREA").map(|values| {
                let start = (desktop as usize * 4).min(values.len().saturating_sub(4));
                values[start..].iter().take(4).copied().collect()
            })
        })?;
    let left = f64::from(monitor.origin.x) as i64;
    let top = f64::from(monitor.origin.y) as i64;
    let right = left + f64::from(monitor.size.width) as i64;
    let bottom = top + f64::from(monitor.size.height) as i64;
    areas
        .as_chunks::<4>()
        .0
        .iter()
        .map(|area| {
            (
                area[0].max(left),
                area[1].max(top),
                (area[0] + area[2]).min(right),
                (area[1] + area[3]).min(bottom),
            )
        })
        .filter(|(x0, y0, x1, y1)| x1 > x0 && y1 > y0)
        .max_by_key(|(x0, y0, x1, y1)| (x1 - x0) * (y1 - y0))
        .map(|(x0, y0, x1, y1)| {
            gpui::Bounds::new(
                gpui::point(gpui::px(x0 as f32), gpui::px(y0 as f32)),
                gpui::size(gpui::px((x1 - x0) as f32), gpui::px((y1 - y0) as f32)),
            )
        })
}

pub fn window_position_by_title(title: &str) -> Option<(i32, i32)> {
    let (conn, _screen_num, root, list_atom, name_atom, utf8_atom) = connect_with_atoms()?;
    let wid = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    let frame = top_level_frame(&conn, root, wid).unwrap_or(wid);
    let geometry = conn.get_geometry(frame).ok()?.reply().ok()?;
    Some((geometry.x as i32, geometry.y as i32))
}

pub fn pointer_over_window_by_title(title: &str) -> bool {
    pointer_on_window_by_title(title).is_some_and(|pointer| pointer.inside)
}

pub fn pointer_on_window_by_title(title: &str) -> Option<crate::popup_window::PointerOnWindow> {
    let (conn, _screen_num, root, list_atom, name_atom, utf8_atom) = connect_with_atoms()?;
    let wid = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    pointer_on(&conn, root, wid)
}

fn pointer_on(
    conn: &impl Connection,
    root: Window,
    wid: Window,
) -> Option<crate::popup_window::PointerOnWindow> {
    let pointer = conn.query_pointer(root).ok()?.reply().ok()?;
    let pressed = button_pressed(&pointer);
    let inside = pointer_inside(conn, root, wid, &pointer)?;
    Some(crate::popup_window::PointerOnWindow { inside, pressed })
}

fn button_pressed(pointer: &QueryPointerReply) -> bool {
    u16::from(pointer.mask)
        & u16::from(KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3)
        != 0
}

fn pointer_inside(
    conn: &impl Connection,
    root: Window,
    wid: Window,
    pointer: &QueryPointerReply,
) -> Option<bool> {
    let attributes = conn.get_window_attributes(wid).ok()?.reply().ok()?;
    if attributes.map_state != MapState::VIEWABLE {
        return Some(false);
    }
    let geometry = conn.get_geometry(wid).ok()?.reply().ok()?;
    let origin = conn
        .translate_coordinates(wid, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    let x = i32::from(pointer.root_x) - i32::from(origin.dst_x);
    let y = i32::from(pointer.root_y) - i32::from(origin.dst_y);
    if x < 0 || y < 0 || x >= i32::from(geometry.width) || y >= i32::from(geometry.height) {
        return Some(false);
    }
    let Some(input) = shape::get_rectangles(conn, wid, shape::SK::INPUT)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return Some(true);
    };
    Some(input.rectangles.iter().any(|rect| {
        x >= i32::from(rect.x)
            && y >= i32::from(rect.y)
            && x < i32::from(rect.x) + i32::from(rect.width)
            && y < i32::from(rect.y) + i32::from(rect.height)
    }))
}

static INPUT_REGIONS: Mutex<BTreeMap<String, Rectangle>> = Mutex::new(BTreeMap::new());

pub fn set_input_region_by_title(title: &str, x: i16, y: i16, width: u16, height: u16) -> bool {
    let region = remember_input_region(title, x, y, width, height);
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    set_input_rectangles(&conn, wid, &[region])
}

fn remember_input_region(title: &str, x: i16, y: i16, width: u16, height: u16) -> Rectangle {
    let region = Rectangle {
        x,
        y,
        width,
        height,
    };
    INPUT_REGIONS.lock().insert(title.to_string(), region);
    region
}

fn set_input_rectangles(conn: &impl Connection, wid: u32, rectangles: &[Rectangle]) -> bool {
    shape::rectangles(
        conn,
        shape::SO::SET,
        shape::SK::INPUT,
        ClipOrdering::UNSORTED,
        wid,
        0,
        0,
        rectangles,
    )
    .ok()
    .and_then(|cookie| cookie.check().ok())
    .is_some()
}

fn restore_input(conn: &impl Connection, wid: u32, title: &str) -> bool {
    let region = INPUT_REGIONS.lock().get(title).copied();
    match region {
        Some(region) => set_input_rectangles(conn, wid, &[region]),
        None => set_input_passthrough(conn, wid, false),
    }
}

pub fn reposition_window_by_title(title: &str, gpui_x: f64, gpui_y: f64) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };

    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    move_window(&conn, root, wid, gpui_x as i32, gpui_y as i32)
}

fn set_window_bounds_by_title(
    title: &str,
    gpui_x: f64,
    gpui_y: f64,
    gpui_width: f64,
    gpui_height: f64,
) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };

    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    set_window_bounds(
        &conn,
        root,
        wid,
        gpui_x.round() as i32,
        gpui_y.round() as i32,
        gpui_width.round().max(1.0) as u32,
        gpui_height.round().max(1.0) as u32,
    )
}

pub fn sync_window_layout(
    title: &str,
    window: &mut gpui::Window,
    origin: gpui::Point<gpui::Pixels>,
    size: gpui::Size<gpui::Pixels>,
    _scale: Option<f32>,
) -> bool {
    let backing = window_backing_scale(title);
    crate::window::resize_or_sync_scale(window, size, backing);
    sync_window_layout_by_title(title, origin, size)
}

pub fn sync_window_layout_by_title(
    title: &str,
    origin: gpui::Point<gpui::Pixels>,
    size: gpui::Size<gpui::Pixels>,
) -> bool {
    set_window_bounds_by_title(
        title,
        origin.x.to_f64(),
        origin.y.to_f64(),
        size.width.to_f64(),
        size.height.to_f64(),
    )
}

pub fn hide_window_by_title(title: &str) -> bool {
    hide_window_with_opacity(title, ghost_opacity())
}

pub fn hide_invisible(title: &str) -> bool {
    hide_window_with_opacity(title, 0.0)
}

pub fn hide_unmapped(title: &str) -> bool {
    hide_window(title, 0.0, true)
}

static UNMAP_HIDE: AtomicBool = AtomicBool::new(false);

pub fn set_unmap_hide(enabled: bool) {
    UNMAP_HIDE.store(enabled, Ordering::Relaxed);
}

fn unmap_hide_enabled() -> bool {
    UNMAP_HIDE.load(Ordering::Relaxed)
}

pub fn park_window_by_title(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    let parked = conn
        .unmap_window(wid)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    let flushed = conn.flush().is_ok();
    store_card(title, wid, None);
    qol_runtime::probe!(
        "PARK_WIN",
        "title={title} wid={wid} unmap={parked} flush={flushed}"
    );
    parked && flushed
}

pub fn prepare_window_reveal_by_title(title: &str) -> bool {
    #[cfg(debug_assertions)]
    let reason = crate::popup_window::change_reason();
    #[cfg(not(debug_assertions))]
    let reason = "";
    let Some((conn, screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        qol_runtime::probe!("PREPARE_WIN", "title={title} wid=NONE reason={reason}");
        #[cfg(debug_assertions)]
        probe_own_windows(&conn, root, list_atom, title);
        return false;
    };
    if !compositor_running(&conn, screen_num) {
        qol_runtime::probe!(
            "PREPARE_WIN",
            "title={title} wid={wid} compositor=false reason={reason}"
        );
        return false;
    }
    let input_ok = set_input_passthrough(&conn, wid, true);
    let opacity_ok = set_window_opacity(&conn, wid, 0.0);
    let map_ok = conn
        .map_window(wid)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    add_window_state(&conn, root, wid);
    let flush_ok = conn.flush().is_ok();
    let prepared = input_ok && opacity_ok && map_ok && flush_ok;
    if prepared {
        store_card(title, wid, Some(opacity_to_cardinal(0.0)));
    }
    qol_runtime::probe!(
        "PREPARE_WIN",
        "title={title} wid={wid} compositor=true input_shape_ok={input_ok} opacity=0 opacity_ok={opacity_ok} map={map_ok} flush={flush_ok} prepared={prepared} reason={reason}"
    );
    prepared
}

pub fn configure_keepalive_window(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };

    let input_hint = set_keepalive_input_hint(&conn, wid);
    let input_shape = set_input_passthrough(&conn, wid, true);
    let unmapped = conn
        .unmap_window(wid)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    let flushed = conn.flush().is_ok();
    store_card(title, wid, None);

    let configured = input_hint && input_shape && unmapped && flushed;
    qol_runtime::probe!(
        "KEEPALIVE",
        "title={title} wid={wid} input_hint=false input_hint_applied={input_hint} input_passthrough={input_shape} map=unmapped unmap={unmapped} flush={flushed}"
    );
    configured
}

pub fn hide_windows_by_title_prefix(prefix: &str) -> usize {
    cached_titles_by_prefix(prefix)
        .iter()
        .filter(|title| hide_invisible(title))
        .count()
}

pub fn visible_windows_by_title_prefix(prefix: &str) -> usize {
    let entries = cached_windows_by_prefix(prefix);
    let Ok((conn, _screen_num)) = x11rb::connect(None) else {
        return entries.len();
    };
    entries
        .into_iter()
        .filter(|wid| window_is_visible(&conn, *wid))
        .count()
}

fn cached_titles_by_prefix(prefix: &str) -> Vec<String> {
    OPACITY_CACHE
        .lock()
        .keys()
        .filter(|title| title.starts_with(prefix))
        .cloned()
        .collect()
}

fn cached_windows_by_prefix(prefix: &str) -> Vec<u32> {
    OPACITY_CACHE
        .lock()
        .iter()
        .filter(|(title, _)| title.starts_with(prefix))
        .map(|(_, (wid, _))| *wid)
        .collect()
}

pub fn hide_for_capture(title: &str, _window: &mut gpui::Window) -> bool {
    hide_invisible(title)
}

const HIDE_RESOLVE_ATTEMPTS: u32 = 6;
const HIDE_RESOLVE_RETRY_MS: u64 = 5;

fn hide_window_with_opacity(title: &str, opacity: f32) -> bool {
    hide_window(title, opacity, unmap_hide_enabled())
}

fn hide_window(title: &str, opacity: f32, unmap: bool) -> bool {
    #[cfg(debug_assertions)]
    let reason = crate::popup_window::change_reason();
    #[cfg(not(debug_assertions))]
    let reason = "";
    let target = opacity_to_cardinal(opacity);
    let Some((conn, screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let mut attempts = 0;
    let wid = loop {
        attempts += 1;
        if let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) {
            break wid;
        }
        if attempts >= HIDE_RESOLVE_ATTEMPTS {
            qol_runtime::probe!(
                "HIDE_WIN",
                "title={title} wid=NONE attempts={attempts} reason={reason}"
            );
            return false;
        }
        std::thread::sleep(Duration::from_millis(HIDE_RESOLVE_RETRY_MS));
    };
    release_input_focus(&conn, root, wid);
    if opacity > 0.0 || !unmap {
        if cached_card(title) == Some(target) {
            return true;
        }
        if compositor_running(&conn, screen_num) && set_input_passthrough(&conn, wid, true) {
            let applied = set_window_opacity(&conn, wid, opacity);
            let _ = conn.flush();
            if applied {
                store_card(title, wid, Some(target));
            }
            qol_runtime::probe!(
                "HIDE_WIN",
                "title={title} wid={wid} path=compositor opacity={opacity} applied={applied} reason={reason}",
            );
            return true;
        }
    }
    let compositor = compositor_running(&conn, screen_num);
    let passthrough_ok = set_input_passthrough(&conn, wid, true);
    let opacity_ok = compositor && set_window_opacity(&conn, wid, 0.0);
    let unmapped = conn
        .unmap_window(wid)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    let flushed = conn.flush().is_ok();
    store_card(title, wid, opacity_ok.then_some(0));
    qol_runtime::probe!(
        "HIDE_WIN",
        "title={title} wid={wid} path=unmap opacity=0 compositor={compositor} opacity_ok={opacity_ok} passthrough={passthrough_ok} unmapped={unmapped} attempts={attempts} flush={flushed} reason={reason}",
    );
    unmapped
}

pub fn show_window_by_title(title: &str) -> bool {
    show_window_by_title_with_focus(title, true, WindowPresentation::Overlay, false)
}

pub fn show_window_passive_by_title(title: &str) -> bool {
    show_window_by_title_with_focus(title, false, WindowPresentation::Overlay, true)
}

pub fn show_window_interactive_by_title(title: &str) -> bool {
    show_window_by_title_with_focus(title, false, WindowPresentation::Overlay, false)
}

pub fn show_toast_window_by_title(title: &str) -> bool {
    show_window_interactive_by_title(title)
}

pub fn show_normal_window_by_title(title: &str) -> bool {
    show_window_by_title_with_focus(title, true, WindowPresentation::Normal, false)
}

#[derive(Clone, Copy, Debug)]
enum WindowPresentation {
    Overlay,
    Normal,
}

fn show_window_by_title_with_focus(
    title: &str,
    focus: bool,
    presentation: WindowPresentation,
    input_passthrough: bool,
) -> bool {
    #[cfg(debug_assertions)]
    if show_force_failure() {
        return false;
    }
    #[cfg(debug_assertions)]
    let reason = crate::popup_window::change_reason();
    #[cfg(not(debug_assertions))]
    let reason = "";
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        qol_runtime::probe!("SHOW_WIN", "title={title} wid=NONE reason={reason}");
        return false;
    };
    let active_before = active_window(&conn, root);
    let before = show_window_state(&conn, root, wid, active_before);
    qol_runtime::probe!(
        "SHOW_WIN_STATE",
        "reason={reason} phase=before title={title} wid={wid} {before}"
    );
    let clear_ok = clear_window_opacity(&conn, wid);
    store_card(title, wid, None);
    let input_ok = if input_passthrough {
        set_input_passthrough(&conn, wid, true)
    } else {
        restore_input(&conn, wid, title)
    };
    #[cfg(debug_assertions)]
    let forced_map_failure = map_force_failure();
    #[cfg(not(debug_assertions))]
    let forced_map_failure = false;
    if forced_map_failure {
        let _ = conn
            .unmap_window(wid)
            .ok()
            .and_then(|cookie| cookie.check().ok());
    }
    let map_ok = !forced_map_failure
        && conn
            .map_window(wid)
            .ok()
            .and_then(|cookie| cookie.check().ok())
            .is_some();
    let state_ok = match presentation {
        WindowPresentation::Overlay => {
            add_window_state(&conn, root, wid);
            true
        }
        WindowPresentation::Normal => {
            restore_normal_presentation(&conn, root, list_atom, name_atom, utf8_atom, title, wid)
        }
    };
    let stack = raise_window(&conn, root, wid);
    let (activate_ok, timestamp, focus_ok) = if focus {
        let (activate_ok, timestamp) = activate_window(&conn, root, wid);
        let focus_ok = take_input_focus(&conn, root, wid, active_before);
        (activate_ok, timestamp, focus_ok)
    } else {
        (true, 0, true)
    };
    let flush_ok = conn.flush().is_ok();
    let active_after = active_window(&conn, root);
    let after = show_window_state(&conn, root, wid, active_after);
    #[cfg(not(debug_assertions))]
    let _ = (
        &before,
        &clear_ok,
        &input_ok,
        &map_ok,
        &state_ok,
        &stack.frame,
        &stack.client,
        &stack.frame_ok,
        &activate_ok,
        &timestamp,
        &focus_ok,
        &flush_ok,
        &after,
    );
    qol_runtime::probe!(
        "SHOW_WIN_STATE",
        "reason={reason} phase=after title={title} wid={wid} presentation={presentation:?} frame={} clear_opacity={clear_ok} input_shape_ok={input_ok} map={map_ok} map_forced={forced_map_failure} state={state_ok} stack_client={} stack_frame={} focus_requested={focus} activate={activate_ok} focus={focus_ok} timestamp={timestamp} flush={flush_ok} {after}",
        stack.frame,
        stack.client,
        stack.frame_ok,
    );
    qol_runtime::probe!(
        "SHOW_WIN",
        "title={title} wid={wid} cleared_opacity->{} presentation={presentation:?} state={state_ok} source=2 focus_requested={focus} timestamp={timestamp} requester_active=0 reason={reason}",
        u8::from(clear_ok),
    );
    map_ok && flush_ok
}

fn show_window_state(conn: &impl Connection, root: u32, wid: u32, active: Option<u32>) -> String {
    let opacity = window_opacity(conn, wid)
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "unset".to_string());
    let (x, y, width, height) = absolute_geometry(conn, root, wid)
        .map(|(x, y, width, height)| (x, y, width.to_string(), height.to_string()))
        .unwrap_or_else(|| (i32::MIN, i32::MIN, "?".to_string(), "?".to_string()));
    format!(
        "active={:?} target_active={} map={} opacity={} pos=({},{}) size={}x{} override_redirect={}",
        active,
        active == Some(wid),
        map_state(conn, wid),
        opacity,
        x,
        y,
        width,
        height,
        window_is_override_redirect(conn, wid)
    )
}

const NORMAL_RESTORE_MAX_ATTEMPTS: u32 = 2;
const NORMAL_RESTORE_SETTLE_MS: u64 = 10;

fn normal_restore_needs_retry(attempts: u32, verified: bool) -> bool {
    !verified && attempts < NORMAL_RESTORE_MAX_ATTEMPTS
}

fn restore_normal_presentation(
    conn: &impl Connection,
    root: u32,
    list_atom: u32,
    name_atom: u32,
    utf8_atom: u32,
    title: &str,
    wid: u32,
) -> bool {
    let mut wid = wid;
    let mut attempts = 0;
    loop {
        attempts += 1;
        clear_window_type(conn, wid);
        clear_panel_window_state(conn, root, wid);
        let _ = conn.flush();
        std::thread::sleep(Duration::from_millis(NORMAL_RESTORE_SETTLE_MS));
        let verified = window_presentation_is_normal(conn, wid);
        if !normal_restore_needs_retry(attempts, verified) {
            qol_runtime::probe!(
                "SHOW_WIN_STATE",
                "title={title} phase=state-restored attempts={attempts} normal={verified} wid={wid}"
            );
            return verified;
        }
        let Some(re_resolved) = resolve_window(conn, root, list_atom, name_atom, utf8_atom, title)
        else {
            qol_runtime::probe!(
                "SHOW_WIN_STATE",
                "title={title} phase=state-restored attempts={attempts} normal=false wid=NONE"
            );
            return false;
        };
        wid = re_resolved;
    }
}

pub fn window_refuses_activation_by_title(_title: &str) -> bool {
    false
}

pub fn configure_framed_key_panel(_title: &str) -> bool {
    false
}

pub fn window_presentation_is_normal_by_title(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    window_presentation_is_normal(&conn, wid)
}

fn property_atoms(conn: &impl Connection, wid: u32, name: &[u8]) -> Option<Vec<u32>> {
    let atom = intern(conn, name)?;
    let reply = conn
        .get_property(false, wid, atom, AtomEnum::ATOM, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    if reply.value.is_empty() {
        return Some(Vec::new());
    }
    reply.value32().map(|iter| iter.collect::<Vec<u32>>())
}

fn window_presentation_is_normal(conn: &impl Connection, wid: u32) -> bool {
    let Some(types) = property_atoms(conn, wid, b"_NET_WM_WINDOW_TYPE") else {
        return false;
    };
    let Some(normal_type) = intern(conn, b"_NET_WM_WINDOW_TYPE_NORMAL") else {
        return false;
    };
    if !types.is_empty() && !types.contains(&normal_type) {
        return false;
    }
    let Some(states) = property_atoms(conn, wid, b"_NET_WM_STATE") else {
        return false;
    };
    if states.is_empty() {
        return true;
    }
    let panel_states = [
        intern(conn, b"_NET_WM_STATE_ABOVE"),
        intern(conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern(conn, b"_NET_WM_STATE_SKIP_PAGER"),
    ];
    !panel_states
        .into_iter()
        .flatten()
        .any(|atom| states.contains(&atom))
}

pub fn configure_overlay_window(title: &str, resizable: bool, decorated: bool) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };

    if !decorated {
        set_window_manager_decorations(&conn, wid, false);
    }
    if !resizable {
        lock_window_size(&conn, wid);
    }
    add_window_state(&conn, root, wid);
    let _ = conn.flush();
    activate_window(&conn, root, wid);
    let _ = conn.flush();
    true
}

pub fn configure_pinned_window(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };

    set_window_manager_decorations(&conn, wid, false);
    keep_content_on_resize(&conn, wid);
    opt_out_of_sync_resize(&conn, wid);
    add_window_state(&conn, root, wid);
    let _ = conn.flush();
    true
}

pub fn pinned_window_kind() -> gpui::WindowKind {
    gpui::WindowKind::PopUp
}

fn keep_content_on_resize(conn: &impl Connection, wid: u32) {
    let attributes = ChangeWindowAttributesAux::new().bit_gravity(Gravity::NORTH_WEST);
    let _ = conn.change_window_attributes(wid, &attributes);
}

fn opt_out_of_sync_resize(conn: &impl Connection, wid: u32) {
    let Some(protocols_atom) = intern(conn, b"WM_PROTOCOLS") else {
        return;
    };
    let Some(sync_atom) = intern(conn, b"_NET_WM_SYNC_REQUEST") else {
        return;
    };
    let Some(property) = conn
        .get_property(false, wid, protocols_atom, AtomEnum::ATOM, 0, 32)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
    else {
        return;
    };
    let Some(atoms) = property.value32() else {
        return;
    };
    let kept: Vec<u32> = atoms.filter(|atom| *atom != sync_atom).collect();
    let _ = conn.change_property32(
        PropMode::REPLACE,
        wid,
        protocols_atom,
        AtomEnum::ATOM,
        &kept,
    );
}

fn lock_window_size(conn: &impl Connection, wid: u32) {
    let Ok(cookie) = conn.get_geometry(wid) else {
        return;
    };
    let Ok(geometry) = cookie.reply() else {
        return;
    };
    let size = (geometry.width as i32, geometry.height as i32);
    let _ = set_window_fixed_size(conn, wid, size);
}

fn set_window_fixed_size(conn: &impl Connection, wid: u32, size: (i32, i32)) -> bool {
    let hints = x11rb::properties::WmSizeHints {
        min_size: Some(size),
        max_size: Some(size),
        ..Default::default()
    };
    hints
        .set(conn, wid, AtomEnum::WM_NORMAL_HINTS)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn add_window_state(conn: &impl Connection, root: u32, wid: u32) {
    let Some(state_atom) = intern(conn, b"_NET_WM_STATE") else {
        return;
    };
    const ADD: u32 = 1;
    const SOURCE_APPLICATION: u32 = 1;
    let states = [
        intern(conn, b"_NET_WM_STATE_ABOVE"),
        intern(conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern(conn, b"_NET_WM_STATE_SKIP_PAGER"),
    ];
    let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
    for atom in states.into_iter().flatten() {
        let event =
            ClientMessageEvent::new(32, wid, state_atom, [ADD, atom, 0, SOURCE_APPLICATION, 0]);
        let _ = conn.send_event(false, root, mask, event);
    }
}

fn clear_panel_window_state(conn: &impl Connection, root: u32, wid: u32) -> bool {
    let Some(state_atom) = intern(conn, b"_NET_WM_STATE") else {
        return false;
    };
    const REMOVE: u32 = 0;
    const SOURCE_APPLICATION: u32 = 1;
    let states = [
        intern(conn, b"_NET_WM_STATE_ABOVE"),
        intern(conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern(conn, b"_NET_WM_STATE_SKIP_PAGER"),
        intern(conn, b"_NET_WM_STATE_DEMANDS_ATTENTION"),
    ];
    let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
    let mut cleared = true;
    for atom in states.into_iter().flatten() {
        let event = ClientMessageEvent::new(
            32,
            wid,
            state_atom,
            [REMOVE, atom, 0, SOURCE_APPLICATION, 0],
        );
        cleared &= conn
            .send_event(false, root, mask, event)
            .ok()
            .and_then(|cookie| cookie.check().ok())
            .is_some();
    }
    cleared
}

fn activate_window(conn: &impl Connection, root: u32, wid: u32) -> (bool, u32) {
    let Some(active) = ActiveWindow::on(conn) else {
        return (false, 0);
    };
    let timestamp = server_activation_time(conn, root);
    (
        active.post_activation_request(conn, root, wid, timestamp),
        timestamp,
    )
}

pub fn disable_window_shadow(_title: &str) -> bool {
    true
}

pub fn join_all_spaces(_title: &str) -> bool {
    true
}

pub fn configure_popup_window(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        qol_runtime::probe!(
            "DOCK_WIN",
            "{}",
            dock_probe_line(title, None, false, false, "connect", PATH_CONFIGURE_POPUP)
        );
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        qol_runtime::probe!(
            "DOCK_WIN",
            "{}",
            dock_probe_line(title, None, false, false, "resolve", PATH_CONFIGURE_POPUP)
        );
        return false;
    };

    let docked = apply_window_type_dock(&conn, wid, title, PATH_CONFIGURE_POPUP);
    set_qol_ghost(&conn, wid);
    set_window_manager_decorations(&conn, wid, false);
    set_window_manager_state(&conn, wid);
    let _ = conn.flush();
    docked
}

pub fn set_window_type_dock_by_title(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        qol_runtime::probe!(
            "DOCK_WIN",
            "{}",
            dock_probe_line(title, None, false, false, "connect", PATH_SET_DOCK_BY_TITLE)
        );
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        qol_runtime::probe!(
            "DOCK_WIN",
            "{}",
            dock_probe_line(title, None, false, false, "resolve", PATH_SET_DOCK_BY_TITLE)
        );
        return false;
    };
    apply_window_type_dock(&conn, wid, title, PATH_SET_DOCK_BY_TITLE)
}

pub fn make_override_redirect(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    let already = window_is_override_redirect(&conn, wid);
    if !already {
        let aux = ChangeWindowAttributesAux::new().override_redirect(1);
        let _ = conn.unmap_window(wid);
        let _ = conn.change_window_attributes(wid, &aux);
        let _ = conn.map_window(wid);
    }
    let stack = raise_window(&conn, root, wid);
    #[cfg(not(debug_assertions))]
    let _ = (&stack.frame, &stack.client, &stack.frame_ok);
    let _ = conn.flush();
    if !already {
        qol_runtime::probe!(
            "PICKER_OVERLAY",
            "title={title} wid={wid} override_redirect=1 frame={} stack_client={} stack_frame={}",
            stack.frame,
            stack.client,
            stack.frame_ok
        );
    }
    true
}

pub fn set_override_redirect_by_title(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    if window_is_override_redirect(&conn, wid) {
        return true;
    }
    let aux = ChangeWindowAttributesAux::new().override_redirect(1);
    let applied = conn
        .change_window_attributes(wid, &aux)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    let _ = conn.flush();
    qol_runtime::probe!(
        "OVERRIDE_REDIRECT",
        "title={title} wid={wid} applied={applied}"
    );
    applied
}

struct RaiseResult {
    frame: u32,
    client: bool,
    frame_ok: bool,
}

fn raise_window(conn: &impl Connection, root: u32, wid: u32) -> RaiseResult {
    let frame = top_level_frame(conn, root, wid).unwrap_or(wid);
    let client = configure_above(conn, wid);
    let frame_ok = if frame == wid {
        client
    } else {
        configure_above(conn, frame)
    };
    RaiseResult {
        frame,
        client,
        frame_ok,
    }
}

fn configure_above(conn: &impl Connection, wid: u32) -> bool {
    conn.configure_window(wid, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn window_is_override_redirect(conn: &impl Connection, wid: u32) -> bool {
    conn.get_window_attributes(wid)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|attrs| attrs.override_redirect)
        .unwrap_or(false)
}

static FOCUS_RETURN: Mutex<Option<u32>> = Mutex::new(None);

pub fn capture_focus_return() {
    let Some((conn, _screen_num, root, _list_atom, _name_atom, _utf8_atom)) = connect_with_atoms()
    else {
        return;
    };
    let target = active_window(&conn, root);
    *FOCUS_RETURN.lock() = target;
    qol_runtime::probe!("FOCUS_RETURN", "phase=captured target={target:?}");
}

pub fn set_focus_return(window_id: u32) {
    *FOCUS_RETURN.lock() = Some(window_id);
    qol_runtime::probe!("FOCUS_RETURN", "phase=chosen target={window_id}");
}

fn take_input_focus(
    conn: &impl Connection,
    root: u32,
    wid: u32,
    active_before: Option<u32>,
) -> bool {
    let previous = focus_return_target(wid, active_before, active_window(conn, root));
    if let Some(previous) = previous {
        *FOCUS_RETURN.lock() = Some(previous);
    }
    if !window_is_override_redirect(conn, wid) {
        return false;
    }
    conn.set_input_focus(InputFocus::PARENT, wid, x11rb::CURRENT_TIME)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

pub fn focus_window_by_title(title: &str) -> bool {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return false;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return false;
    };
    take_input_focus(&conn, root, wid, None)
}

pub fn window_holds_input_focus(title: &str) -> Option<bool> {
    let (conn, _screen_num, root, list_atom, name_atom, utf8_atom) = connect_with_atoms()?;
    let wid = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    let focus = conn.get_input_focus().ok()?.reply().ok()?.focus;
    Some(focus == wid)
}

pub fn wait_until_behind(title: &str) {
    let started = Instant::now();
    let behind = watch_root_properties(title)
        .is_some_and(|(conn, root, own)| another_window_comes_forward(&conn, root, own));
    qol_runtime::probe!(
        "FOCUS_RETURN",
        "phase=behind title={title} behind={behind} waited_ms={}",
        started.elapsed().as_millis()
    );
}

fn another_window_comes_forward(
    conn: &x11rb::rust_connection::RustConnection,
    root: u32,
    own: u32,
) -> bool {
    let deadline = Instant::now() + BEHIND_MAX_WAIT;
    loop {
        if left_behind(own, active_window(conn, root)) {
            return true;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match conn.poll_for_event() {
            Ok(Some(_)) if !left.is_zero() => continue,
            Ok(None) if readable_within(conn.stream().as_raw_fd(), left) => continue,
            Ok(_) | Err(_) => return false,
        }
    }
}

fn left_behind(own: u32, active: Option<u32>) -> bool {
    active.is_some_and(|active| active != own)
}

fn watch_root_properties(
    title: &str,
) -> Option<(x11rb::rust_connection::RustConnection, u32, u32)> {
    let (conn, screen_num) = x11rb::rust_connection::RustConnection::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let list_atom = intern(&conn, b"_NET_CLIENT_LIST")?;
    let name_atom = intern(&conn, b"_NET_WM_NAME")?;
    let utf8_atom = intern(&conn, b"UTF8_STRING")?;
    let own = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .ok()?
    .check()
    .ok()?;
    Some((conn, root, own))
}

fn readable_within(fd: i32, left: Duration) -> bool {
    let mut watched = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let left_ms = i32::try_from(left.as_millis()).unwrap_or(i32::MAX);
    unsafe { libc::poll(&mut watched, 1, left_ms) > 0 }
}

pub fn release_focus_by_title(title: &str) {
    let Some((conn, _screen_num, root, list_atom, name_atom, utf8_atom)) = connect_with_atoms()
    else {
        return;
    };
    let Some(wid) = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title) else {
        return;
    };
    release_input_focus(&conn, root, wid);
}

const BEHIND_MAX_WAIT: Duration = Duration::from_millis(400);
static INPUT_HELD: AtomicBool = AtomicBool::new(false);
static INPUT_HOLD: Mutex<Option<InputHold>> = Mutex::new(None);
const STOP_SIGNAL: &[u8] = b"q";

struct InputHold {
    stop_write: i32,
    alive: Arc<AtomicBool>,
}

pub fn reassert_focus_while_current(
    _title: String,
    _gen: &'static std::sync::atomic::AtomicU64,
    _commit_gen: u64,
) {
}

pub fn register_native_display(_window: &gpui::Window) {}

pub fn grab_keyboard(window: &gpui::Window) -> bool {
    let Some((conn, wid)) = gpui_connection(window) else {
        qol_runtime::probe!("KEYBOARD_GRAB", "held=false status=no_x11_connection");
        return false;
    };
    let status = conn
        .grab_keyboard(
            false,
            wid,
            x11rb::CURRENT_TIME,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.status);
    let held = status == Some(GrabStatus::SUCCESS);
    qol_runtime::probe!("KEYBOARD_GRAB", "wid={wid} held={held} status={status:?}");
    held
}

pub fn release_keyboard(window: &gpui::Window) {
    let Some((conn, wid)) = gpui_connection(window) else {
        return;
    };
    let released = conn
        .ungrab_keyboard(x11rb::CURRENT_TIME)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some();
    qol_runtime::probe!("KEYBOARD_RELEASE", "wid={wid} released={released}");
}

fn gpui_connection(window: &gpui::Window) -> Option<(x11rb::xcb_ffi::XCBConnection, Window)> {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    let RawWindowHandle::Xcb(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let RawDisplayHandle::Xcb(display) = HasDisplayHandle::display_handle(window).ok()?.as_raw()
    else {
        return None;
    };
    let connection = display.connection?;
    let conn = unsafe {
        x11rb::xcb_ffi::XCBConnection::from_raw_xcb_connection(connection.as_ptr(), false)
    }
    .ok()?;
    Some((conn, handle.window.get()))
}

pub fn hold_input(title: &str) -> bool {
    stop_input_hold_thread();
    INPUT_HELD.store(false, Ordering::Relaxed);
    let Some((conn, wid, fd)) = arm_input_hold(title) else {
        qol_runtime::probe!("INPUT_HOLD", "title={title} armed=false");
        return false;
    };
    let Some((stop_read, stop_write)) = stop_pipe() else {
        qol_runtime::probe!(
            "INPUT_HOLD",
            "title={title} wid={wid} armed=false pipe=false"
        );
        return false;
    };
    let alive = Arc::new(AtomicBool::new(true));
    *INPUT_HOLD.lock() = Some(InputHold {
        stop_write,
        alive: Arc::clone(&alive),
    });
    INPUT_HELD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("qol-input-hold".to_string())
        .spawn(move || input_hold_loop(conn, wid, fd, stop_read, alive))
        .is_ok();
    if !spawned {
        stop_input_hold_thread();
        INPUT_HELD.store(false, Ordering::Relaxed);
        return false;
    }
    qol_runtime::probe!("INPUT_HOLD", "title={title} wid={wid} armed=true");
    true
}

pub fn release_input(title: &str) {
    stop_input_hold_thread();
    INPUT_HELD.store(false, Ordering::Relaxed);
    qol_runtime::probe!("INPUT_RELEASE", "title={title}");
}

pub fn input_held() -> bool {
    INPUT_HELD.load(Ordering::Relaxed)
}

fn stop_input_hold_thread() {
    let hold = INPUT_HOLD.lock().take();
    if let Some(hold) = hold {
        hold.alive.store(false, Ordering::Relaxed);
        signal_stop(hold.stop_write);
    }
}

fn stop_pipe() -> Option<(i32, i32)> {
    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    Some((fds[0], fds[1]))
}

fn signal_stop(stop_write: i32) {
    unsafe {
        libc::write(stop_write, STOP_SIGNAL.as_ptr().cast(), 1);
        libc::close(stop_write);
    }
}

fn wait_for_x11(fd: i32, stop_read: i32) -> bool {
    loop {
        let mut fds = [
            libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stop_read,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if ready < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return false;
        }
        if ready == 0 {
            continue;
        }
        return fds[1].revents == 0 && fds[0].revents & libc::POLLIN != 0;
    }
}

fn arm_input_hold(title: &str) -> Option<(x11rb::rust_connection::RustConnection, u32, i32)> {
    let (conn, screen_num) = x11rb::rust_connection::RustConnection::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let list_atom = intern(&conn, b"_NET_CLIENT_LIST")?;
    let name_atom = intern(&conn, b"_NET_WM_NAME")?;
    let utf8_atom = intern(&conn, b"UTF8_STRING")?;
    let wid = resolve_window(&conn, root, list_atom, name_atom, utf8_atom, title)?;
    if !window_is_visible(&conn, wid) {
        return None;
    }
    let selected = conn
        .change_window_attributes(
            wid,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::FOCUS_CHANGE),
        )
        .ok()?
        .check()
        .is_ok();
    if !selected {
        return None;
    }
    conn.flush().ok()?;
    let fd = conn.stream().as_raw_fd();
    Some((conn, wid, fd))
}

fn input_hold_loop(
    conn: x11rb::rust_connection::RustConnection,
    wid: u32,
    fd: i32,
    stop_read: i32,
    alive: Arc<AtomicBool>,
) {
    let mut refocus_times: Vec<Instant> = Vec::new();
    'outer: while wait_for_x11(fd, stop_read) {
        while let Ok(Some(event)) = conn.poll_for_event() {
            let Event::FocusOut(focus) = event else {
                continue;
            };
            if focus.event != wid || focus.mode != NotifyMode::NORMAL {
                continue;
            }
            if !alive.load(Ordering::Relaxed) {
                break 'outer;
            }
            if !window_is_visible(&conn, wid) {
                break 'outer;
            }
            if crate::focus_priority::must_yield() {
                INPUT_HELD.store(false, Ordering::Relaxed);
                qol_runtime::probe!("INPUT_HOLD_YIELD", "wid={wid}");
                break 'outer;
            }
            let now = Instant::now();
            refocus_times.retain(|at| now.duration_since(*at) <= Duration::from_millis(500));
            refocus_times.push(now);
            if refocus_times.len() > 12 {
                INPUT_HELD.store(false, Ordering::Relaxed);
                qol_runtime::probe!(
                    "INPUT_HOLD_GIVEUP",
                    "wid={wid} refocuses={}",
                    refocus_times.len()
                );
                break 'outer;
            }
            let refocused = conn
                .set_input_focus(InputFocus::PARENT, wid, x11rb::CURRENT_TIME)
                .is_ok()
                && conn.flush().is_ok();
            qol_runtime::probe!("INPUT_HOLD_REFOCUS", "wid={wid} refocused={refocused}");
        }
    }
    unsafe {
        libc::close(stop_read);
    }
}

fn focus_return_target(
    wid: u32,
    active_before: Option<u32>,
    active_current: Option<u32>,
) -> Option<u32> {
    active_before
        .filter(|&active| active != wid)
        .or_else(|| active_current.filter(|&active| active != wid))
}

struct PopupFocus<'a, C> {
    conn: &'a C,
    root: u32,
}

fn x11_focus_target(target: FocusTarget) -> u32 {
    match target {
        FocusTarget::Window(window) => window,
        FocusTarget::PointerRoot => u32::from(InputFocus::POINTER_ROOT),
    }
}

fn sent(ok: bool) -> FocusReply {
    if ok {
        FocusReply::Sent
    } else {
        FocusReply::Failed
    }
}

impl<C: Connection> FocusOps for PopupFocus<'_, C> {
    fn perform(&mut self, call: FocusCall) -> FocusReply {
        match call {
            FocusCall::InputFocus => self
                .conn
                .get_input_focus()
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .map_or(FocusReply::Failed, |reply| {
                    FocusReply::Window(Some(reply.focus))
                }),
            FocusCall::TakeFocusReturn => FocusReply::Window(FOCUS_RETURN.lock().take()),
            FocusCall::RequestActivation(window) => {
                sent(activate_window(self.conn, self.root, window).0)
            }
            FocusCall::SetInputFocus(target) => sent(
                self.conn
                    .set_input_focus(
                        InputFocus::PARENT,
                        x11_focus_target(target),
                        x11rb::CURRENT_TIME,
                    )
                    .ok()
                    .and_then(|cookie| cookie.check().ok())
                    .is_some(),
            ),
            FocusCall::ActiveWindow
            | FocusCall::Wait(_)
            | FocusCall::Assert(_)
            | FocusCall::Look => FocusReply::Unsupported,
        }
    }
}

fn release_input_focus(conn: &impl Connection, root: u32, wid: u32) {
    let end = focus::run(HandBack::new(wid), &mut PopupFocus { conn, root });
    let HandBackEnd::Returned {
        target,
        activated,
        focused,
    } = end
    else {
        return;
    };
    let target = x11_focus_target(target);
    let flushed = conn.flush().is_ok();
    #[cfg(not(debug_assertions))]
    let _ = (&activated, &focused, &flushed);
    qol_runtime::probe!(
        "FOCUS_RETURN",
        "from={wid} to={target} activated={activated} focused={focused} flushed={flushed}"
    );
}

struct CompositeLease {
    holders: Vec<String>,
    forced: Vec<(u32, Option<u32>)>,
}

impl CompositeLease {
    fn needs_force(&self, wid: u32) -> bool {
        !self.forced.iter().any(|(forced_wid, _)| *forced_wid == wid)
    }

    fn hold(&mut self, owner: &str, forced: Option<(u32, Option<u32>)>) {
        if let Some(entry) = forced {
            self.forced.push(entry);
        }
        if !self.holders.iter().any(|holder| holder == owner) {
            self.holders.push(owner.to_string());
        }
        debug_assert!(self.forced.is_empty() || !self.holders.is_empty());
    }

    fn release(&mut self, owner: &str) -> Vec<(u32, Option<u32>)> {
        self.holders.retain(|holder| holder != owner);
        let released = if self.holders.is_empty() {
            std::mem::take(&mut self.forced)
        } else {
            Vec::new()
        };
        debug_assert!(self.forced.is_empty() || !self.holders.is_empty());
        released
    }
}

static COMPOSITE_LEASE: Mutex<CompositeLease> = Mutex::new(CompositeLease {
    holders: Vec::new(),
    forced: Vec::new(),
});

const BYPASS_OFF: u32 = 2;

pub fn force_composite_below(owner: &str) {
    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        return;
    };
    let root = conn.setup().roots[screen_num].root;
    let Some(active) = active_window(&conn, root) else {
        return;
    };
    if !window_is_fullscreen(&conn, active) {
        return;
    }
    let mut lease = COMPOSITE_LEASE.lock();
    let mut forced = None;
    if lease.needs_force(active) {
        let original = read_bypass_compositor(&conn, active);
        if original != Some(BYPASS_OFF) {
            set_bypass_compositor(&conn, active, BYPASS_OFF);
            let _ = conn.flush();
            forced = Some((active, original));
        }
    }
    lease.hold(owner, forced);
    qol_runtime::probe!(
        "FORCE_COMPOSITE",
        "owner={owner} wid={active} forced={forced:?}"
    );
}

pub fn restore_composite(owner: &str) {
    let forced = COMPOSITE_LEASE.lock().release(owner);
    if forced.is_empty() {
        return;
    }
    let Ok((conn, _screen_num)) = x11rb::connect(None) else {
        return;
    };
    for (wid, original) in forced {
        match original {
            Some(value) => set_bypass_compositor(&conn, wid, value),
            None => clear_bypass_compositor(&conn, wid),
        }
        qol_runtime::probe!(
            "RESTORE_COMPOSITE",
            "owner={owner} wid={wid} to={original:?}"
        );
    }
    let _ = conn.flush();
}

fn active_window(conn: &impl Connection, root: u32) -> Option<u32> {
    ActiveWindow::on(conn)?.read(conn, root)
}

fn window_is_fullscreen(conn: &impl Connection, wid: u32) -> bool {
    let (Some(state_atom), Some(fullscreen_atom)) = (
        intern(conn, b"_NET_WM_STATE"),
        intern(conn, b"_NET_WM_STATE_FULLSCREEN"),
    ) else {
        return false;
    };
    let Ok(reply) = conn.get_property(false, wid, state_atom, AtomEnum::ATOM, 0, 64) else {
        return false;
    };
    let Ok(prop) = reply.reply() else {
        return false;
    };
    prop.value32()
        .map(|mut atoms| atoms.any(|atom| atom == fullscreen_atom))
        .unwrap_or(false)
}

fn read_bypass_compositor(conn: &impl Connection, wid: u32) -> Option<u32> {
    let atom = intern(conn, b"_NET_WM_BYPASS_COMPOSITOR")?;
    let reply = conn
        .get_property(false, wid, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    reply.value32().and_then(|mut values| values.next())
}

fn set_bypass_compositor(conn: &impl Connection, wid: u32, value: u32) {
    if let Some(atom) = intern(conn, b"_NET_WM_BYPASS_COMPOSITOR") {
        let _ = conn.change_property32(PropMode::REPLACE, wid, atom, AtomEnum::CARDINAL, &[value]);
    }
}

fn clear_bypass_compositor(conn: &impl Connection, wid: u32) {
    if let Some(atom) = intern(conn, b"_NET_WM_BYPASS_COMPOSITOR") {
        let _ = conn.delete_property(wid, atom);
    }
}

const SERVER_TIME_PROBE_BUDGET: Duration = Duration::from_millis(50);
const SERVER_TIME_PROBE_COOLDOWN: Duration = Duration::from_secs(5);

struct ServerTime {
    anchor: Option<(u32, Instant)>,
    cooldown_until: Option<Instant>,
}

static SERVER_TIME: Mutex<ServerTime> = Mutex::new(ServerTime {
    anchor: None,
    cooldown_until: None,
});

fn server_activation_time(conn: &impl Connection, root: u32) -> u32 {
    let now = Instant::now();
    let mut state = SERVER_TIME.lock();
    if let Some((server_ms, at)) = state.anchor {
        return server_ms.wrapping_add(now.saturating_duration_since(at).as_millis() as u32);
    }
    if state.cooldown_until.is_some_and(|until| now < until) {
        return 0;
    }
    match probe_server_time(conn, root) {
        Some(server_ms) => {
            state.anchor = Some((server_ms, now));
            server_ms
        }
        None => {
            state.cooldown_until = Some(now + SERVER_TIME_PROBE_COOLDOWN);
            0
        }
    }
}

fn probe_server_time(conn: &impl Connection, root: u32) -> Option<u32> {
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
    let probe = intern(conn, b"_QOL_POPUP_TIME")?;
    let empty: &[u8] = &[];
    conn.change_property8(PropMode::APPEND, window, probe, AtomEnum::STRING, empty)
        .ok()?;
    conn.flush().ok()?;

    let deadline = Instant::now() + SERVER_TIME_PROBE_BUDGET;
    let time = loop {
        if let Some(event) = conn.poll_for_event().ok()? {
            if let Event::PropertyNotify(notify) = event {
                if notify.window == window {
                    break Some(notify.time);
                }
            }
            continue;
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
    time
}

pub fn set_ghost_debug(opacity: Option<f32>, _color_hex: Option<&str>) {
    GHOST_ALPHA.store(normalize_opacity(opacity).to_bits(), Ordering::Relaxed);
}

pub fn window_backing_scale(_title: &str) -> Option<f32> {
    None
}

pub fn dump_ghost_windows(context: &str) {
    #[cfg(debug_assertions)]
    {
        let context = context.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            let Ok((conn, screen_num)) = x11rb::connect(None) else {
                crate::probe::probe("GHOSTDUMP", &format!("ctx={context} x11=unavailable"));
                return;
            };
            let root = conn.setup().roots[screen_num].root;
            let (Some(name_atom), Some(utf8_atom), Some(list_atom)) = (
                intern(&conn, b"_NET_WM_NAME"),
                intern(&conn, b"UTF8_STRING"),
                intern(&conn, b"_NET_CLIENT_LIST"),
            ) else {
                return;
            };
            let mut ids = root_window_ids(&conn, root, list_atom);
            append_tree_window_ids(&conn, root, &mut ids);
            crate::probe::probe("GHOSTDUMP", &format!("ctx={context} begin"));
            let mut count = 0u32;
            for wid in ids {
                if !is_qol_ghost(&conn, wid) {
                    continue;
                }
                let Some(title) = read_window_name(&conn, wid, name_atom, utf8_atom) else {
                    continue;
                };
                crate::probe::probe("GHOSTWIN", &inspect_ghost_window(&conn, root, wid, &title));
                count += 1;
            }
            crate::probe::probe("GHOSTDUMP", &format!("ctx={context} end n={count}"));
        });
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = context;
    }
}

fn find_window_by_title(
    conn: &impl Connection,
    root: u32,
    list_atom: u32,
    name_atom: u32,
    utf8_atom: u32,
    title: &str,
) -> Option<u32> {
    let clients = root_window_ids(conn, root, list_atom);
    let mut ids = clients.clone();
    append_tree_window_ids(conn, root, &mut ids);

    let pid_atom = intern(conn, b"_NET_WM_PID");
    let current_pid = std::process::id();
    let own_window = |candidates: &[u32]| {
        pid_atom.and_then(|atom| {
            candidates
                .iter()
                .copied()
                .find(|&wid| window_pid_matches(conn, wid, atom, current_pid))
        })
    };

    let mut titled = titled_windows(conn, &ids, name_atom, utf8_atom, title);
    let mut pid_match = own_window(&titled);
    if pid_match.is_none() {
        let mut framed = Vec::new();
        for &frame in ids.iter().filter(|wid| !clients.contains(wid)) {
            append_tree_window_ids(conn, frame, &mut framed);
        }
        framed.retain(|wid| !ids.contains(wid));
        let framed_titled = titled_windows(conn, &framed, name_atom, utf8_atom, title);
        pid_match = own_window(&framed_titled);
        titled.extend(framed_titled);
    }
    #[cfg(debug_assertions)]
    if titled.len() > 1 {
        log::debug!(
            "title={title:?} candidates={:?} pid_match={pid_match:?}",
            titled
        );
    }
    pid_match.or_else(|| titled.into_iter().next())
}

fn titled_windows(
    conn: &impl Connection,
    ids: &[u32],
    name_atom: u32,
    utf8_atom: u32,
    title: &str,
) -> Vec<u32> {
    ids.iter()
        .copied()
        .filter(|&wid| {
            window_title_matches(conn, wid, name_atom, utf8_atom, title)
                || window_title_matches(
                    conn,
                    wid,
                    AtomEnum::WM_NAME.into(),
                    AtomEnum::ANY.into(),
                    title,
                )
        })
        .collect()
}

#[cfg(debug_assertions)]
fn probe_own_windows(conn: &impl Connection, root: u32, list_atom: u32, title: &str) {
    let Some(pid_atom) = intern(conn, b"_NET_WM_PID") else {
        return;
    };
    let mut ids = root_window_ids(conn, root, list_atom);
    append_tree_window_ids(conn, root, &mut ids);
    let own = ids
        .into_iter()
        .filter(|&wid| window_pid_matches(conn, wid, pid_atom, std::process::id()));
    for wid in own {
        let name = conn
            .get_property(false, wid, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 256)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| String::from_utf8_lossy(&reply.value).into_owned());
        qol_runtime::probe!(
            "PREPARE_WIN",
            "title={title} miss_candidate={wid} name={name:?}"
        );
    }
}

fn window_title_matches(
    conn: &impl Connection,
    wid: u32,
    name_atom: u32,
    ty: u32,
    title: &str,
) -> bool {
    let Ok(name_reply) = conn.get_property(false, wid, name_atom, ty, 0, 256) else {
        return false;
    };
    let Ok(name_prop) = name_reply.reply() else {
        return false;
    };
    String::from_utf8_lossy(&name_prop.value).trim_end_matches('\0') == title
}

fn window_pid_matches(conn: &impl Connection, wid: u32, pid_atom: u32, pid: u32) -> bool {
    let Ok(reply) = conn.get_property(false, wid, pid_atom, AtomEnum::CARDINAL, 0, 1) else {
        return false;
    };
    let Ok(prop) = reply.reply() else {
        return false;
    };
    prop.value32()
        .and_then(|mut values| values.next())
        .map(|value| value == pid)
        .unwrap_or(false)
}

fn move_window(conn: &impl Connection, root: u32, wid: u32, x: i32, y: i32) -> bool {
    let target = top_level_frame(conn, root, wid).unwrap_or(wid);
    let (x, y) = frame_origin_for(conn, wid, target, x, y);
    let aux = ConfigureWindowAux::new().x(x).y(y);
    let moved = configure_window_synced(conn, target, &aux);
    #[cfg(debug_assertions)]
    log::debug!("move client={wid} target={target} root={root} to=({x},{y}) ok={moved}");
    moved
}

fn frame_origin_for(conn: &impl Connection, wid: u32, target: u32, x: i32, y: i32) -> (i32, i32) {
    if target == wid {
        return (x, y);
    }
    conn.translate_coordinates(wid, target, 0, 0)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map_or((x, y), |inset| {
            (x - i32::from(inset.dst_x), y - i32::from(inset.dst_y))
        })
}

fn set_window_bounds(
    conn: &impl Connection,
    root: u32,
    wid: u32,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> bool {
    let target = top_level_frame(conn, root, wid).unwrap_or(wid);
    let aux = ConfigureWindowAux::new()
        .x(x)
        .y(y)
        .width(width)
        .height(height);
    let configured = configure_window_synced(conn, target, &aux);
    #[cfg(debug_assertions)]
    log::debug!(
        "bounds client={wid} target={target} root={root} to=({x},{y}) size={}x{} ok={configured}",
        width,
        height
    );
    configured
}

fn configure_window_synced(conn: &impl Connection, target: u32, aux: &ConfigureWindowAux) -> bool {
    conn.configure_window(target, aux)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn top_level_frame(conn: &impl Connection, root: u32, wid: u32) -> Option<u32> {
    let mut child = wid;
    loop {
        let tree = conn.query_tree(child).ok()?.reply().ok()?;
        if tree.parent == root {
            return Some(child);
        }
        if tree.parent == 0 || tree.parent == child {
            return None;
        }
        child = tree.parent;
    }
}

fn set_window_manager_decorations(conn: &impl Connection, wid: u32, enabled: bool) {
    const MWM_HINTS_DECORATIONS: u32 = 1 << 1;
    let Some(atom) = intern(conn, b"_MOTIF_WM_HINTS") else {
        return;
    };
    let decorations = u32::from(enabled);
    let hints = [MWM_HINTS_DECORATIONS, 0, decorations, 0, 0];
    let _ = conn.change_property32(PropMode::REPLACE, wid, atom, atom, &hints);
}

const PATH_CONFIGURE_POPUP: &str = "configure_popup_window";
const PATH_SET_DOCK_BY_TITLE: &str = "set_window_type_dock_by_title";
#[cfg(debug_assertions)]
const ENV_DOCK_FORCE_FAIL: &str = "QOL_DOCK_FORCE_FAIL";
#[cfg(debug_assertions)]
const ENV_SHOW_FORCE_FAIL: &str = "QOL_SHOW_FORCE_FAIL";
#[cfg(debug_assertions)]
const ENV_MAP_FORCE_FAIL: &str = "QOL_MAP_FORCE_FAIL";

fn dock_probe_line(
    title: &str,
    wid: Option<u32>,
    docked: bool,
    forced: bool,
    reason: &str,
    path: &str,
) -> String {
    let wid = wid.map_or_else(|| "NONE".to_string(), |wid| wid.to_string());
    format!("title={title} wid={wid} docked={docked} forced={forced} reason={reason} path={path}")
}

fn set_window_type_dock(conn: &impl Connection, wid: u32) -> bool {
    let Some(type_atom) = intern(conn, b"_NET_WM_WINDOW_TYPE") else {
        return false;
    };
    let Some(dock_atom) = intern(conn, b"_NET_WM_WINDOW_TYPE_DOCK") else {
        return false;
    };
    conn.change_property32(
        PropMode::REPLACE,
        wid,
        type_atom,
        AtomEnum::ATOM,
        &[dock_atom],
    )
    .ok()
    .and_then(|cookie| cookie.check().ok())
    .is_some()
}

fn apply_window_type_dock(conn: &impl Connection, wid: u32, title: &str, path: &str) -> bool {
    let write_confirmed = set_window_type_dock(conn, wid);
    #[cfg(debug_assertions)]
    let forced = dock_force_failure();
    #[cfg(not(debug_assertions))]
    let forced = false;
    let docked = write_confirmed && !forced;
    qol_runtime::probe!(
        "DOCK_WIN",
        "{}",
        dock_probe_line(title, Some(wid), docked, forced, "write", path)
    );
    docked
}

#[cfg(debug_assertions)]
fn dock_force_failure() -> bool {
    matches!(std::env::var(ENV_DOCK_FORCE_FAIL), Ok(value) if value == "1")
}

#[cfg(debug_assertions)]
fn show_force_failure() -> bool {
    matches!(std::env::var(ENV_SHOW_FORCE_FAIL), Ok(value) if value == "1")
}

#[cfg(debug_assertions)]
fn map_force_failure() -> bool {
    matches!(std::env::var(ENV_MAP_FORCE_FAIL), Ok(value) if value == "1")
}

fn set_qol_ghost(conn: &impl Connection, wid: u32) {
    let Some(atom) = intern(conn, b"_QOL_GHOST") else {
        return;
    };
    let _ = conn.change_property32(PropMode::REPLACE, wid, atom, AtomEnum::CARDINAL, &[1]);
}

fn set_window_manager_state(conn: &impl Connection, wid: u32) {
    let Some(state_atom) = intern(conn, b"_NET_WM_STATE") else {
        return;
    };
    let atoms = [
        intern(conn, b"_NET_WM_STATE_ABOVE"),
        intern(conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern(conn, b"_NET_WM_STATE_SKIP_PAGER"),
    ];
    let values: Vec<u32> = atoms.into_iter().flatten().collect();
    if values.is_empty() {
        return;
    }
    let _ = conn.change_property32(PropMode::REPLACE, wid, state_atom, AtomEnum::ATOM, &values);
}

fn ghost_opacity() -> f32 {
    f32::from_bits(GHOST_ALPHA.load(Ordering::Relaxed))
}

fn normalize_opacity(opacity: Option<f32>) -> f32 {
    let value = opacity.unwrap_or(0.0);
    if !value.is_finite() {
        return 0.0;
    }
    value.clamp(0.0, 1.0)
}

fn opacity_to_cardinal(opacity: f32) -> u32 {
    (normalize_opacity(Some(opacity)) * u32::MAX as f32).round() as u32
}

fn set_window_opacity(conn: &impl Connection, wid: u32, opacity: f32) -> bool {
    let Some(atom) = intern(conn, b"_NET_WM_WINDOW_OPACITY") else {
        return false;
    };
    let value = opacity_to_cardinal(opacity);
    conn.change_property32(PropMode::REPLACE, wid, atom, AtomEnum::CARDINAL, &[value])
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn clear_window_opacity(conn: &impl Connection, wid: u32) -> bool {
    let Some(atom) = intern(conn, b"_NET_WM_WINDOW_OPACITY") else {
        return false;
    };
    conn.delete_property(wid, atom)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn clear_window_type(conn: &impl Connection, wid: u32) -> bool {
    let Some(type_atom) = intern(conn, b"_NET_WM_WINDOW_TYPE") else {
        return false;
    };
    let Some(normal_atom) = intern(conn, b"_NET_WM_WINDOW_TYPE_NORMAL") else {
        return false;
    };
    conn.change_property32(
        PropMode::REPLACE,
        wid,
        type_atom,
        AtomEnum::ATOM,
        &[normal_atom],
    )
    .ok()
    .and_then(|cookie| cookie.check().ok())
    .is_some()
}

#[cfg(debug_assertions)]
fn read_window_name(
    conn: &impl Connection,
    wid: u32,
    name_atom: u32,
    utf8_atom: u32,
) -> Option<String> {
    let reply = conn
        .get_property(false, wid, name_atom, utf8_atom, 0, 256)
        .ok()?
        .reply()
        .ok()?;
    if reply.value.is_empty() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&reply.value)
            .trim_end_matches('\0')
            .to_string(),
    )
}

#[cfg(debug_assertions)]
fn inspect_ghost_window(conn: &impl Connection, root: u32, wid: u32, title: &str) -> String {
    let owner = window_pid(conn, wid)
        .map(|pid| pid.to_string())
        .unwrap_or_else(|| "?".to_string());
    let (x, y, w, h) = absolute_geometry(conn, root, wid).unwrap_or((i32::MIN, i32::MIN, 0, 0));
    let opacity = window_opacity(conn, wid);
    let opacity_str = opacity
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "unset".to_string());
    let map = map_state(conn, wid);
    let role = ghost_role(map, opacity);
    format!(
        "title={title} owner_pid={owner} wid={wid} pos=({x},{y}) size={w}x{h} opacity={opacity_str} map={map} role={role}"
    )
}

#[cfg(debug_assertions)]
fn ghost_role(map: &str, opacity: Option<f32>) -> &'static str {
    if map != "viewable" {
        return "hidden";
    }
    match opacity {
        Some(value) if value <= 0.01 => "invisible",
        Some(value) if value < 0.99 => "ghost",
        _ => "live",
    }
}

#[cfg(debug_assertions)]
fn window_pid(conn: &impl Connection, wid: u32) -> Option<u32> {
    let atom = intern(conn, b"_NET_WM_PID")?;
    let reply = conn
        .get_property(false, wid, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    reply.value32().and_then(|mut values| values.next())
}

#[cfg(debug_assertions)]
fn is_qol_ghost(conn: &impl Connection, wid: u32) -> bool {
    let Some(atom) = intern(conn, b"_QOL_GHOST") else {
        return false;
    };
    conn.get_property(false, wid, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32()?.next())
        == Some(1)
}

fn window_opacity(conn: &impl Connection, wid: u32) -> Option<f32> {
    let atom = intern(conn, b"_NET_WM_WINDOW_OPACITY")?;
    let reply = conn
        .get_property(false, wid, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let raw = reply.value32()?.next()?;
    Some(raw as f32 / u32::MAX as f32)
}

fn window_is_visible(conn: &impl Connection, wid: u32) -> bool {
    let viewable = conn
        .get_window_attributes(wid)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|attributes| attributes.map_state == MapState::VIEWABLE);
    viewable && window_opacity(conn, wid).unwrap_or(1.0) > 0.01
}

fn map_state(conn: &impl Connection, wid: u32) -> &'static str {
    let Ok(cookie) = conn.get_window_attributes(wid) else {
        return "err";
    };
    let Ok(attrs) = cookie.reply() else {
        return "err";
    };
    if attrs.map_state == MapState::VIEWABLE {
        "viewable"
    } else if attrs.map_state == MapState::UNMAPPED {
        "unmapped"
    } else if attrs.map_state == MapState::UNVIEWABLE {
        "unviewable"
    } else {
        "unknown"
    }
}

fn absolute_geometry(conn: &impl Connection, root: u32, wid: u32) -> Option<(i32, i32, u16, u16)> {
    let geometry = conn.get_geometry(wid).ok()?.reply().ok()?;
    let translated = conn
        .translate_coordinates(wid, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some((
        translated.dst_x as i32,
        translated.dst_y as i32,
        geometry.width,
        geometry.height,
    ))
}

pub fn compositor_active() -> bool {
    x11rb::connect(None)
        .ok()
        .is_some_and(|(conn, screen_num)| compositor_running(&conn, screen_num))
}

fn compositor_running(conn: &impl Connection, screen_num: usize) -> bool {
    let selection = format!("_NET_WM_CM_S{screen_num}");
    let Some(atom) = intern(conn, selection.as_bytes()) else {
        return false;
    };
    let Ok(cookie) = conn.get_selection_owner(atom) else {
        return false;
    };
    cookie
        .reply()
        .map(|reply| reply.owner != 0)
        .unwrap_or(false)
}

fn set_input_passthrough(conn: &impl Connection, wid: u32, passthrough: bool) -> bool {
    if !passthrough {
        return shape::mask(
            conn,
            shape::SO::SET,
            shape::SK::INPUT,
            wid,
            0,
            0,
            x11rb::NONE,
        )
        .is_ok();
    }
    shape::rectangles(
        conn,
        shape::SO::SET,
        shape::SK::INPUT,
        ClipOrdering::UNSORTED,
        wid,
        0,
        0,
        &[],
    )
    .is_ok()
}

fn set_keepalive_input_hint(conn: &impl Connection, wid: u32) -> bool {
    let existing = WmHints::get(conn, wid)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .flatten()
        .unwrap_or_default();
    let hints = keepalive_wm_hints(existing);
    hints
        .set(conn, wid)
        .ok()
        .and_then(|cookie| cookie.check().ok())
        .is_some()
}

fn keepalive_wm_hints(mut hints: WmHints) -> WmHints {
    hints.input = Some(false);
    hints
}

fn root_window_ids(conn: &impl Connection, root: u32, list_atom: u32) -> Vec<u32> {
    let Ok(reply) = conn.get_property(false, root, list_atom, AtomEnum::WINDOW, 0, 1024) else {
        return Vec::new();
    };
    let Ok(prop) = reply.reply() else {
        return Vec::new();
    };
    prop.value32().map(|ids| ids.collect()).unwrap_or_default()
}

fn append_tree_window_ids(conn: &impl Connection, root: u32, ids: &mut Vec<u32>) {
    let Ok(reply) = conn.query_tree(root) else {
        return;
    };
    let Ok(tree) = reply.reply() else {
        return;
    };
    for child in tree.children {
        if !ids.contains(&child) {
            ids.push(child);
        }
    }
}

fn intern(conn: &impl Connection, name: &[u8]) -> Option<u32> {
    conn.intern_atom(false, name)
        .ok()?
        .reply()
        .ok()
        .map(|r| r.atom)
}

mod outline {
    use anyhow::{ensure, Result};
    use qol_platform::{linux_display_backend, LinuxDisplayBackend};
    use x11rb::connection::Connection;
    use x11rb::protocol::shape;
    use x11rb::protocol::xproto::{
        ChangeWindowAttributesAux, ClipOrdering, ConfigureWindowAux, ConnectionExt,
        CreateWindowAux, Rectangle, StackMode, Window, WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use crate::popup_window::NativeOutline;
    use crate::MonitorBounds;

    const SIDES: usize = 4;
    const EDGES: usize = SIDES * 2;

    pub(super) fn prepare() -> Result<Option<Box<dyn NativeOutline>>> {
        if linux_display_backend() != LinuxDisplayBackend::X11 {
            return Ok(None);
        }
        let (conn, screen) = x11rb::connect(None)?;
        let root = &conn.setup().roots[screen];
        ensure!(
            root.root_depth == 24,
            "unsupported monitor outline color depth"
        );
        let mut windows = [0; EDGES];
        let colors = colors();
        let mut pending = Vec::with_capacity(EDGES * 2);
        for (index, window) in windows.iter_mut().enumerate() {
            *window = conn.generate_id()?;
            let attributes = configure_overlay_window(colors[index / SIDES]);
            pending.push(conn.create_window(
                0,
                *window,
                root.root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                x11rb::COPY_FROM_PARENT,
                &attributes,
            )?);
            pending.push(shape::rectangles(
                &conn,
                shape::SO::SET,
                shape::SK::INPUT,
                ClipOrdering::UNSORTED,
                *window,
                0,
                0,
                &[],
            )?);
        }
        conn.sync()?;
        for request in pending {
            request.check()?;
        }
        Ok(Some(Box::new(Outline {
            conn,
            windows,
            colors,
            visible: false,
        })))
    }

    fn configure_overlay_window(color: u32) -> CreateWindowAux {
        CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(color)
    }

    fn colors() -> [u32; 2] {
        let palette = qol_theme::runtime_theme().system;
        [palette.accent, palette.surface_raised]
    }

    struct Outline {
        conn: RustConnection,
        windows: [Window; EDGES],
        colors: [u32; 2],
        visible: bool,
    }

    impl NativeOutline for Outline {
        fn show(&mut self, bounds: MonitorBounds) -> Result<()> {
            let edges = rectangles(bounds)?;
            let colors = colors();
            let mut pending = Vec::with_capacity(EDGES * 2);
            for (index, (&window, edge)) in self.windows.iter().zip(edges).enumerate() {
                if colors != self.colors {
                    let attributes =
                        ChangeWindowAttributesAux::new().background_pixel(colors[index / SIDES]);
                    pending.push(self.conn.change_window_attributes(window, &attributes)?);
                    if self.visible {
                        pending.push(self.conn.clear_area(false, window, 0, 0, 0, 0)?);
                    }
                }
                let placement = ConfigureWindowAux::new()
                    .x(i32::from(edge.x))
                    .y(i32::from(edge.y))
                    .width(u32::from(edge.width))
                    .height(u32::from(edge.height))
                    .stack_mode(StackMode::ABOVE);
                pending.push(self.conn.configure_window(window, &placement)?);
                if !self.visible {
                    pending.push(self.conn.map_window(window)?);
                }
            }
            self.conn.sync()?;
            for request in pending {
                request.check()?;
            }
            self.visible = true;
            self.colors = colors;
            Ok(())
        }

        fn hide(&mut self) -> Result<()> {
            if self.visible {
                let mut pending = Vec::with_capacity(EDGES);
                for window in self.windows {
                    pending.push(self.conn.unmap_window(window)?);
                }
                self.conn.sync()?;
                for request in pending {
                    request.check()?;
                }
                self.visible = false;
            }
            Ok(())
        }
    }

    fn rectangles(bounds: MonitorBounds) -> Result<[Rectangle; EDGES]> {
        let x = bounds.x.round();
        let y = bounds.y.round();
        let width = bounds.width.round();
        let height = bounds.height.round();
        ensure!(
            width > 4.0
                && height > 4.0
                && x >= f32::from(i16::MIN)
                && y >= f32::from(i16::MIN)
                && x + width - 1.0 <= f32::from(i16::MAX)
                && y + height - 1.0 <= f32::from(i16::MAX),
            "monitor bounds outside X11 coordinates"
        );
        let mut edges = [Rectangle::default(); EDGES];
        for (inset, sides) in edges.as_chunks_mut::<SIDES>().0.iter_mut().enumerate() {
            let left = x as i32 + inset as i32;
            let top = y as i32 + inset as i32;
            let w = width as i32 - 2 * inset as i32;
            let h = height as i32 - 2 * inset as i32;
            let rectangle = |x: i32, y: i32, width: i32, height: i32| Rectangle {
                x: x as i16,
                y: y as i16,
                width: width as u16,
                height: height as u16,
            };
            sides[0] = rectangle(left, top, w, 1);
            sides[1] = rectangle(left, top + h - 1, w, 1);
            sides[2] = rectangle(left, top + 1, 1, h - 2);
            sides[3] = rectangle(left + w - 1, top + 1, 1, h - 2);
        }
        Ok(edges)
    }

    #[cfg(test)]
    mod tests {
        use super::{rectangles, MonitorBounds};

        #[test]
        fn both_rings_cover_only_the_two_outer_pixels() {
            for (x, y, width, height) in [
                (-1920, 0, 1920, 1080),
                (2560, -240, 2560, 1440),
                (0, 0, 5, 5),
            ] {
                let edges = rectangles(MonitorBounds {
                    x: x as f32,
                    y: y as f32,
                    width: width as f32,
                    height: height as f32,
                })
                .unwrap();
                let mut pixels = std::collections::HashSet::new();
                for edge in edges {
                    for dx in 0..edge.width {
                        for dy in 0..edge.height {
                            let col = i32::from(edge.x) + i32::from(dx) - x;
                            let row = i32::from(edge.y) + i32::from(dy) - y;
                            assert!((0..width).contains(&col) && (0..height).contains(&row));
                            assert!(col < 2 || row < 2 || col >= width - 2 || row >= height - 2);
                            assert!(pixels.insert((col, row)));
                        }
                    }
                }
                assert_eq!(
                    pixels.len() as i32,
                    width * height - (width - 4) * (height - 4)
                );
            }
        }

        #[test]
        fn invalid_geometry_never_wraps_onto_another_display() {
            for (x, width) in [(0.0, 4.0), (32760.0, 1920.0), (f32::NAN, 1920.0)] {
                assert!(rectangles(MonitorBounds {
                    x,
                    y: 0.0,
                    width,
                    height: 1080.0
                })
                .is_err());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        composite_owner, dock_probe_line, focus_return_target, keepalive_wm_hints, left_behind,
        normal_restore_needs_retry, normalize_opacity, opacity_to_cardinal, pinned_window_kind,
        CompositeLease,
    };
    use gpui::WindowKind;
    use x11rb::properties::{WmHints, WmHintsState};

    #[test]
    fn pinned_windows_are_popups_before_their_first_map() {
        assert_eq!(pinned_window_kind(), WindowKind::PopUp);
    }

    #[test]
    fn composite_owner_strips_ghost_geometry_suffix() {
        let cases = [
            ("foo@0,0,1920x1080", "foo"),
            ("foo-pin-123-0", "foo-pin-123-0"),
            ("foo@1,2,3x4@extra", "foo"),
        ];
        for (title, expected) in cases {
            assert_eq!(composite_owner(title), expected, "title: {title}");
        }
    }

    #[test]
    fn keepalive_hints_refuse_focus_without_clobbering_other_hints() {
        let original = WmHints {
            input: Some(true),
            initial_state: Some(WmHintsState::Iconic),
            icon_pixmap: Some(1),
            icon_window: Some(2),
            icon_position: Some((3, 4)),
            icon_mask: Some(5),
            window_group: Some(6),
            urgent: true,
        };

        let configured = keepalive_wm_hints(original);

        assert_eq!(configured.input, Some(false));
        assert!(matches!(
            configured.initial_state,
            Some(WmHintsState::Iconic)
        ));
        assert_eq!(configured.icon_pixmap, Some(1));
        assert_eq!(configured.icon_window, Some(2));
        assert_eq!(configured.icon_position, Some((3, 4)));
        assert_eq!(configured.icon_mask, Some(5));
        assert_eq!(configured.window_group, Some(6));
        assert!(configured.urgent);
    }

    #[test]
    fn focus_return_prefers_the_window_active_before_the_panel() {
        let cases = [
            (7, Some(3), Some(7), Some(3)),
            (7, None, Some(3), Some(3)),
            (7, Some(7), Some(3), Some(3)),
            (7, None, Some(7), None),
            (7, None, None, None),
        ];
        for (wid, before, current, expected) in cases {
            assert_eq!(
                focus_return_target(wid, before, current),
                expected,
                "wid={wid} before={before:?} current={current:?}"
            );
        }
    }

    #[test]
    fn a_window_is_behind_only_once_another_one_is_active() {
        for (own, active, behind) in [(7, Some(7), false), (7, None, false), (7, Some(3), true)] {
            assert_eq!(left_behind(own, active), behind, "active: {active:?}");
        }
    }

    #[test]
    fn composite_lease_restores_only_after_last_holder_releases() {
        let mut lease = CompositeLease {
            holders: Vec::new(),
            forced: Vec::new(),
        };
        lease.hold("pin-1", Some((7, None)));
        assert!(!lease.needs_force(7), "wid 7 already forced");
        lease.hold("preview", None);
        lease.hold("preview", None);
        assert_eq!(
            lease.release("preview"),
            Vec::new(),
            "pin-1 still holds the lease"
        );
        assert_eq!(
            lease.release("pin-1"),
            vec![(7, None)],
            "last holder triggers restore"
        );
        assert!(lease.needs_force(7), "forced list drained after restore");
    }

    #[test]
    fn composite_lease_release_of_unknown_owner_keeps_forced_windows() {
        let mut lease = CompositeLease {
            holders: Vec::new(),
            forced: Vec::new(),
        };
        lease.hold("pin-1", Some((7, Some(1))));
        lease.hold("pin-2", Some((9, None)));
        assert_eq!(lease.release("stranger"), Vec::new(), "holders remain");
        assert_eq!(
            lease.release("pin-1"),
            Vec::new(),
            "pin-2 still holds the lease"
        );
        assert_eq!(
            lease.release("pin-2"),
            vec![(7, Some(1)), (9, None)],
            "all forced windows restored together"
        );
    }

    #[test]
    fn composite_lease_release_drains_forced_when_no_holder_remains() {
        let mut lease = CompositeLease {
            holders: Vec::new(),
            forced: vec![(7, Some(1))],
        };
        assert_eq!(lease.release("stranger"), vec![(7, Some(1))]);
        assert!(
            lease.forced.is_empty(),
            "recovery drain leaves no forced entry"
        );
    }

    #[test]
    fn dock_probe_line_keeps_one_shape_for_every_outcome() {
        let cases = [
            (
                Some(42),
                true,
                false,
                "write",
                "title=t wid=42 docked=true forced=false reason=write path=p",
            ),
            (
                None,
                false,
                false,
                "resolve",
                "title=t wid=NONE docked=false forced=false reason=resolve path=p",
            ),
            (
                None,
                false,
                false,
                "connect",
                "title=t wid=NONE docked=false forced=false reason=connect path=p",
            ),
            (
                Some(7),
                false,
                true,
                "write",
                "title=t wid=7 docked=false forced=true reason=write path=p",
            ),
        ];
        for (wid, docked, forced, reason, expected) in cases {
            assert_eq!(
                dock_probe_line("t", wid, docked, forced, reason, "p"),
                expected
            );
        }
    }

    #[test]
    fn normalize_opacity_clamps_and_discards_invalid_values() {
        let cases = [
            (None, 0.0),
            (Some(-0.25), 0.0),
            (Some(0.7), 0.7),
            (Some(1.25), 1.0),
            (Some(f32::NAN), 0.0),
            (Some(f32::INFINITY), 0.0),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize_opacity(input), expected);
        }
    }

    #[test]
    fn opacity_to_cardinal_maps_endpoints() {
        assert_eq!(opacity_to_cardinal(0.0), 0);
        assert_eq!(opacity_to_cardinal(1.0), u32::MAX);
    }

    #[test]
    fn normal_restore_retries_an_unverified_clear_at_most_once() {
        assert!(normal_restore_needs_retry(1, false));
        assert!(!normal_restore_needs_retry(2, false));
        assert!(!normal_restore_needs_retry(1, true));
        assert!(!normal_restore_needs_retry(2, true));
        assert!(!normal_restore_needs_retry(0, true));
    }
}
