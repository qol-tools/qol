use super::super::{DiscoveryError, WindowDiscovery, WindowInfo, APP_ICON_SOURCE_PX};
use crate::config::SwitchablePanelOverride;
use qol_image_scale::BgraImage;
use qol_sync::Mutex;
use qol_windowing::WindowRect;
use std::collections::HashMap;
use std::sync::OnceLock;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

const ICON_PROPERTY_LONGS: u32 = (APP_ICON_SOURCE_PX * APP_ICON_SOURCE_PX * 8) as u32;

pub struct Platform;

impl WindowDiscovery for Platform {
    fn visible_windows(
        &self,
        include_minimized: bool,
        _switchable: &[SwitchablePanelOverride],
    ) -> Result<Vec<WindowInfo>, DiscoveryError> {
        let mut windows = get_open_windows();
        if !include_minimized {
            windows.retain(|w| !w.is_minimized);
        }
        Ok(windows)
    }
}

struct DiscoverySession {
    conn: RustConnection,
    root: u32,
    atoms: AtomMap,
}

#[derive(Default)]
struct IconCache {
    by_window: HashMap<u32, BgraImage>,
    by_app: HashMap<String, BgraImage>,
}

impl IconCache {
    fn get(&self, window_id: u32, app_name: &str) -> Option<BgraImage> {
        if !app_name.is_empty() {
            return self.by_app.get(app_name).cloned();
        }
        self.by_window.get(&window_id).cloned()
    }

    fn store(&mut self, window_id: u32, app_name: &str, icon: BgraImage) {
        if app_name.is_empty() {
            self.by_window.insert(window_id, icon);
        } else {
            self.by_app.entry(app_name.to_string()).or_insert(icon);
        }
    }
}

fn discovery_session() -> &'static Mutex<Option<DiscoverySession>> {
    static SESSION: OnceLock<Mutex<Option<DiscoverySession>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(connect_session()))
}

fn icon_cache() -> &'static Mutex<IconCache> {
    static CACHE: OnceLock<Mutex<IconCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(IconCache::default()))
}

fn connect_session() -> Option<DiscoverySession> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots[screen_num].root;
    let atoms = intern_atoms(&conn);
    Some(DiscoverySession { conn, root, atoms })
}

fn focused_window_id(ids: &[u32], focused: &[bool], active: Option<u32>) -> Option<u32> {
    focused
        .iter()
        .position(|&f| f)
        .map(|i| ids[i])
        .or_else(|| active.filter(|a| ids.contains(a)))
}

fn next_mru(prev: &[u32], live_ids: &[u32], focused: Option<u32>) -> Vec<u32> {
    let mut mru: Vec<u32> = prev.to_vec();
    if let Some(f) = focused {
        mru.retain(|&x| x != f);
        mru.insert(0, f);
    }
    mru.retain(|x| live_ids.contains(x));
    mru
}

fn mru_order(ids: &[u32], above: &[bool], mru: &[u32]) -> Vec<usize> {
    let n = ids.len();
    let mut used = vec![false; n];
    let mut order = Vec::with_capacity(n);
    for &mid in mru {
        if let Some(i) = (0..n).find(|&i| !used[i] && ids[i] == mid) {
            used[i] = true;
            order.push(i);
        }
    }
    for i in 0..n {
        if !used[i] && !above[i] {
            used[i] = true;
            order.push(i);
        }
    }
    for (i, &was_used) in used.iter().enumerate() {
        if !was_used {
            order.push(i);
        }
    }
    order
}

fn mru_state() -> &'static Mutex<Vec<u32>> {
    static MRU: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
    MRU.get_or_init(|| Mutex::new(Vec::new()))
}

fn order_picker(
    windows: &mut Vec<WindowInfo>,
    above: &[bool],
    focused: &[bool],
    active: Option<u32>,
) {
    if windows.len() <= 1 {
        return;
    }
    let ids: Vec<u32> = windows.iter().map(|w| w.id).collect();
    let focused_id = focused_window_id(&ids, focused, active);
    let mru = {
        let mut guard = mru_state().lock();
        *guard = next_mru(&guard, &ids, focused_id);
        guard.clone()
    };
    let order = mru_order(&ids, above, &mru);
    let mut slots: Vec<Option<WindowInfo>> = windows.drain(..).map(Some).collect();
    *windows = order.into_iter().filter_map(|i| slots[i].take()).collect();
}

fn read_active_window(conn: &impl Connection, root: u32, atoms: &AtomMap) -> Option<u32> {
    let atom = atoms.get("_NET_ACTIVE_WINDOW").copied()?;
    let reply = conn
        .get_property(false, root, atom, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    reply.value32().and_then(|mut iter| {
        let id = iter.next()?;
        if id == 0 {
            None
        } else {
            Some(id)
        }
    })
}

type AtomMap = std::collections::HashMap<&'static str, u32>;

const ATOM_NAMES: &[&str] = &[
    "_NET_CLIENT_LIST",
    "_NET_CLIENT_LIST_STACKING",
    "_NET_WM_NAME",
    "UTF8_STRING",
    "_NET_WM_WINDOW_TYPE",
    "_NET_WM_WINDOW_TYPE_NORMAL",
    "_NET_WM_STATE",
    "_NET_WM_STATE_HIDDEN",
    "_NET_WM_WINDOW_OPACITY",
    "_NET_WM_STATE_ABOVE",
    "_NET_WM_STATE_FOCUSED",
    "WM_CLASS",
    "_NET_WM_ICON",
    "_NET_ACTIVE_WINDOW",
];

pub fn get_open_windows() -> Vec<WindowInfo> {
    let mut guard = discovery_session().lock();
    let session = match &*guard {
        Some(s) => s,
        None => {
            *guard = connect_session();
            match &*guard {
                Some(s) => s,
                None => return Vec::new(),
            }
        }
    };
    let result = get_open_windows_with(session);
    if result.is_empty() {
        *guard = connect_session();
    }
    result
}

fn get_open_windows_with(session: &DiscoverySession) -> Vec<WindowInfo> {
    let ids = fetch_window_ids(&session.conn, session.root, &session.atoms);
    if ids.is_empty() {
        return Vec::new();
    }
    let filtered = filter_normal_windows(&session.conn, &ids, &session.atoms);
    let (mut windows, above, focused) =
        collect_window_info(&session.conn, &filtered, &session.atoms);
    let active = read_active_window(&session.conn, session.root, &session.atoms);
    order_picker(&mut windows, &above, &focused, active);

    #[cfg(debug_assertions)]
    log::debug!("get_open_windows total results: {}", windows.len());

    windows
}

fn intern_atoms(conn: &impl Connection) -> AtomMap {
    let cookies: Vec<_> = ATOM_NAMES
        .iter()
        .map(|name| conn.intern_atom(false, name.as_bytes()).ok())
        .collect();
    let mut map = AtomMap::new();
    for (i, cookie) in cookies.into_iter().enumerate() {
        let Some(reply) = cookie.and_then(|c| c.reply().ok()) else {
            continue;
        };
        map.insert(ATOM_NAMES[i], reply.atom);
    }
    map
}

fn fetch_window_ids(conn: &impl Connection, root: u32, atoms: &AtomMap) -> Vec<u32> {
    let list_atom = atoms
        .get("_NET_CLIENT_LIST_STACKING")
        .or_else(|| atoms.get("_NET_CLIENT_LIST"))
        .copied()
        .unwrap_or(0);
    if list_atom == 0 {
        return Vec::new();
    }
    let prop = conn
        .get_property(false, root, list_atom, AtomEnum::WINDOW, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok());
    let Some(prop) = prop else {
        return Vec::new();
    };
    let Some(value32) = prop.value32() else {
        return Vec::new();
    };
    value32.collect()
}

fn filter_normal_windows(conn: &impl Connection, ids: &[u32], atoms: &AtomMap) -> Vec<u32> {
    let type_atom = atoms.get("_NET_WM_WINDOW_TYPE").copied();
    let normal_atom = atoms
        .get("_NET_WM_WINDOW_TYPE_NORMAL")
        .copied()
        .unwrap_or(0);

    let type_cookies: Vec<_> = ids
        .iter()
        .map(|&id| {
            type_atom.and_then(|ta| conn.get_property(false, id, ta, AtomEnum::ATOM, 0, 10).ok())
        })
        .collect();

    let mut filtered = Vec::with_capacity(ids.len());
    for (i, cookie) in type_cookies.into_iter().enumerate() {
        let reply = cookie.and_then(|c| c.reply().ok());
        if is_normal_window_type(reply.as_ref(), normal_atom) {
            filtered.push(ids[i]);
        }
    }
    filtered
}

fn is_normal_window_type(reply: Option<&GetPropertyReply>, normal_atom: u32) -> bool {
    let Some(reply) = reply else {
        return true;
    };
    let Some(types) = reply.value32() else {
        return true;
    };
    let types: Vec<u32> = types.collect();
    if types.is_empty() {
        return true;
    }
    types.contains(&normal_atom)
}

struct ResolvedProps {
    net_name: Vec<Option<GetPropertyReply>>,
    wm_name: Vec<Option<GetPropertyReply>>,
    wm_class: Vec<Option<GetPropertyReply>>,
    state: Vec<Option<GetPropertyReply>>,
    opacity: Vec<Option<GetPropertyReply>>,
    geom: Vec<Option<WindowRect>>,
}

fn collect_window_info(
    conn: &impl Connection,
    ids: &[u32],
    atoms: &AtomMap,
) -> (Vec<WindowInfo>, Vec<bool>, Vec<bool>) {
    let hidden_atom = atoms.get("_NET_WM_STATE_HIDDEN").copied().unwrap_or(0);
    let above_atom = atoms.get("_NET_WM_STATE_ABOVE").copied().unwrap_or(0);
    let focused_atom = atoms.get("_NET_WM_STATE_FOCUSED").copied().unwrap_or(0);
    let mut props = pipeline_and_resolve(conn, ids, atoms);
    let mut windows = Vec::with_capacity(ids.len());
    let mut above = Vec::with_capacity(ids.len());
    let mut focused = Vec::with_capacity(ids.len());

    for (i, &id) in ids.iter().enumerate().rev() {
        let Some((info, is_above, is_focused)) =
            build_window_info(id, i, &mut props, hidden_atom, above_atom, focused_atom)
        else {
            continue;
        };
        windows.push(info);
        above.push(is_above);
        focused.push(is_focused);
    }
    hydrate_icons(conn, atoms, &mut windows);
    (windows, above, focused)
}

fn pipeline_and_resolve(conn: &impl Connection, ids: &[u32], atoms: &AtomMap) -> ResolvedProps {
    let state_atom = atoms.get("_NET_WM_STATE").copied();
    let net_name_atom = atoms.get("_NET_WM_NAME").copied();
    let wm_class_atom = atoms.get("WM_CLASS").copied().unwrap_or(0);

    ResolvedProps {
        opacity: batch_prop(conn, ids, |c, id| {
            atoms.get("_NET_WM_WINDOW_OPACITY").and_then(|&atom| {
                c.get_property(false, id, atom, AtomEnum::CARDINAL, 0, 1)
                    .ok()
            })
        }),
        state: batch_prop(conn, ids, |c, id| {
            state_atom.and_then(|a| c.get_property(false, id, a, AtomEnum::ATOM, 0, 64).ok())
        }),
        net_name: batch_prop(conn, ids, |c, id| {
            net_name_atom.and_then(|a| c.get_property(false, id, a, AtomEnum::ANY, 0, 1024).ok())
        }),
        wm_name: batch_prop(conn, ids, |c, id| {
            c.get_property(false, id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 1024)
                .ok()
        }),
        wm_class: batch_prop(conn, ids, |c, id| {
            c.get_property(false, id, wm_class_atom, AtomEnum::STRING, 0, 1024)
                .ok()
        }),
        geom: {
            let geometries: Vec<_> = ids.iter().map(|&id| conn.get_geometry(id).ok()).collect();
            geometries
                .into_iter()
                .map(|geom| {
                    let geom = geom.and_then(|c| c.reply().ok())?;
                    Some(WindowRect::from_size_f32(
                        f32::from(geom.width),
                        f32::from(geom.height),
                    ))
                })
                .collect()
        },
    }
}

fn batch_prop<C: Connection>(
    conn: &C,
    ids: &[u32],
    fire: impl Fn(&C, u32) -> Option<x11rb::cookie::Cookie<'_, C, GetPropertyReply>>,
) -> Vec<Option<GetPropertyReply>> {
    let cookies: Vec<_> = ids.iter().map(|&id| fire(conn, id)).collect();
    cookies
        .into_iter()
        .map(|c| c.and_then(|c| c.reply().ok()))
        .collect()
}

fn build_window_info(
    id: u32,
    idx: usize,
    props: &mut ResolvedProps,
    hidden_atom: u32,
    above_atom: u32,
    focused_atom: u32,
) -> Option<(WindowInfo, bool, bool)> {
    let opacity = props.opacity[idx]
        .as_ref()
        .and_then(|reply| reply.value32())
        .and_then(|mut values| values.next());
    if opacity == Some(0) {
        qol_runtime::probe!(
            "WINDOW_DISCOVERY",
            "wid={id} outcome=excluded reason=transparent"
        );
        return None;
    }
    let title = resolve_title(idx, props);
    if title.is_empty() || title == "Desktop" {
        return None;
    }
    let app_name = resolve_app_name(idx, props);
    let (is_minimized, is_above, is_focused) =
        resolve_states(idx, props, hidden_atom, above_atom, focused_atom);
    Some((
        WindowInfo {
            id,
            title,
            app_name,
            icon: None,
            width: props.geom[idx].as_ref().map_or(0.0, |r| r.width as f32),
            height: props.geom[idx].as_ref().map_or(0.0, |r| r.height as f32),
            is_minimized,
        },
        is_above,
        is_focused,
    ))
}

fn hydrate_icons(conn: &impl Connection, atoms: &AtomMap, windows: &mut [WindowInfo]) {
    let wm_icon_atom = atoms.get("_NET_WM_ICON").copied().unwrap_or(0);
    if wm_icon_atom == 0 || windows.is_empty() {
        return;
    }

    let missing = fill_cached_icons(windows);
    if missing.is_empty() {
        return;
    }

    let replies = batch_icon_props(conn, &missing, wm_icon_atom);
    remember_fetched_icons(windows, missing, replies);
}

fn fill_cached_icons(windows: &mut [WindowInfo]) -> Vec<(usize, u32)> {
    let cache = icon_cache().lock();
    let mut missing = Vec::new();
    for (idx, window) in windows.iter_mut().enumerate() {
        if let Some(icon) = cache.get(window.id, &window.app_name) {
            window.icon = Some(icon);
        } else {
            missing.push((idx, window.id));
        }
    }
    missing
}

fn batch_icon_props(
    conn: &impl Connection,
    missing: &[(usize, u32)],
    wm_icon_atom: u32,
) -> Vec<Option<GetPropertyReply>> {
    let cookies: Vec<_> = missing
        .iter()
        .map(|&(_, id)| {
            conn.get_property(
                false,
                id,
                wm_icon_atom,
                AtomEnum::CARDINAL,
                0,
                ICON_PROPERTY_LONGS,
            )
            .ok()
        })
        .collect();
    cookies
        .into_iter()
        .map(|cookie| cookie.and_then(|cookie| cookie.reply().ok()))
        .collect()
}

fn remember_fetched_icons(
    windows: &mut [WindowInfo],
    missing: Vec<(usize, u32)>,
    replies: Vec<Option<GetPropertyReply>>,
) {
    let mut cache = icon_cache().lock();
    for ((idx, window_id), reply) in missing.into_iter().zip(replies) {
        let Some(icon) = reply.and_then(|reply| extract_x11_icon(&reply)) else {
            continue;
        };
        cache.store(window_id, &windows[idx].app_name, icon.clone());
        windows[idx].icon = Some(icon);
    }
}

fn resolve_title(idx: usize, props: &mut ResolvedProps) -> String {
    if let Some(reply) = props.net_name[idx].take() {
        let title = String::from_utf8_lossy(&reply.value).into_owned();
        if !title.is_empty() {
            return title;
        }
    }
    props.wm_name[idx]
        .take()
        .map(|r| String::from_utf8_lossy(&r.value).into_owned())
        .unwrap_or_default()
}

fn resolve_app_name(idx: usize, props: &mut ResolvedProps) -> String {
    let Some(reply) = props.wm_class[idx].take() else {
        return String::new();
    };
    let parts: Vec<&str> = std::str::from_utf8(&reply.value)
        .unwrap_or("")
        .split('\0')
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() >= 2 {
        return parts[1].to_string();
    }
    parts.first().map(|s| s.to_string()).unwrap_or_default()
}

fn resolve_states(
    idx: usize,
    props: &mut ResolvedProps,
    hidden_atom: u32,
    above_atom: u32,
    focused_atom: u32,
) -> (bool, bool, bool) {
    let atoms: Vec<u32> = props.state[idx]
        .take()
        .and_then(|r| r.value32().map(|it| it.collect()))
        .unwrap_or_default();
    let is_minimized = atoms.contains(&hidden_atom);
    let is_above = above_atom != 0 && atoms.contains(&above_atom);
    let is_focused = focused_atom != 0 && atoms.contains(&focused_atom);
    (is_minimized, is_above, is_focused)
}

fn extract_x11_icon(reply: &GetPropertyReply) -> Option<BgraImage> {
    let values: Vec<u32> = reply.value32()?.collect();
    let icon = pick_icon(&values, APP_ICON_SOURCE_PX)?;
    let pixels = &values[icon.data_start..icon.data_start + icon.area()];
    Some(argb_to_bgra(pixels, icon.width, icon.height))
}

#[derive(Debug, Clone, Copy)]
struct WmIcon {
    data_start: usize,
    width: usize,
    height: usize,
}

impl WmIcon {
    fn covers(&self, side: usize) -> bool {
        self.width >= side && self.height >= side
    }

    fn area(&self) -> usize {
        self.width * self.height
    }
}

fn wm_icons(values: &[u32]) -> Vec<WmIcon> {
    let mut icons = Vec::new();
    let mut offset = 0;
    while offset + 2 <= values.len() {
        let width = values[offset] as usize;
        let height = values[offset + 1] as usize;
        let data_start = offset + 2;
        let Some(end) = width
            .checked_mul(height)
            .and_then(|count| data_start.checked_add(count))
        else {
            break;
        };
        if width == 0 || height == 0 || end > values.len() {
            break;
        }
        icons.push(WmIcon {
            data_start,
            width,
            height,
        });
        offset = end;
    }
    icons
}

fn pick_icon(values: &[u32], side: usize) -> Option<WmIcon> {
    wm_icons(values)
        .into_iter()
        .reduce(|best, next| better_icon(best, next, side))
}

fn better_icon(best: WmIcon, next: WmIcon, side: usize) -> WmIcon {
    let next_wins = match (best.covers(side), next.covers(side)) {
        (true, true) => next.area() < best.area(),
        (false, false) => next.area() > best.area(),
        (best_covers, _) => !best_covers,
    };
    if next_wins {
        next
    } else {
        best
    }
}

fn argb_to_bgra(pixels: &[u32], width: usize, height: usize) -> BgraImage {
    BgraImage {
        data: pixels.iter().flat_map(|argb| argb.to_le_bytes()).collect(),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_retained_windows_are_not_switchable() {
        for (opacity, minimized, expected) in [
            (Some(0), false, false),
            (Some(0), true, false),
            (None, false, true),
            (None, true, true),
            (Some(u32::MAX), false, true),
            (Some(1), false, true),
        ] {
            let mut props = ResolvedProps {
                net_name: vec![Some(GetPropertyReply {
                    format: 8,
                    value: b"cli-sessions-panel".to_vec(),
                    ..Default::default()
                })],
                wm_name: vec![None],
                wm_class: vec![None],
                state: vec![minimized.then(|| GetPropertyReply {
                    format: 32,
                    value: 7_u32.to_ne_bytes().to_vec(),
                    ..Default::default()
                })],
                opacity: vec![opacity.map(|value| GetPropertyReply {
                    format: 32,
                    value: value.to_ne_bytes().to_vec(),
                    ..Default::default()
                })],
                geom: vec![None],
            };
            let result = build_window_info(42, 0, &mut props, 7, 8, 9);
            assert_eq!(
                result.is_some(),
                expected,
                "opacity={opacity:?} minimized={minimized}"
            );
            if let Some((window, _, _)) = result {
                assert_eq!(window.is_minimized, minimized);
            }
        }
    }

    fn icon(byte: u8) -> BgraImage {
        BgraImage {
            data: vec![byte; 4],
            width: 1,
            height: 1,
        }
    }

    fn assert_icon(actual: Option<BgraImage>, expected_byte: u8) {
        let actual = actual.expect("expected cached icon");
        assert_eq!(actual.data, vec![expected_byte; 4]);
        assert_eq!((actual.width, actual.height), (1, 1));
    }

    #[test]
    fn icon_cache_reuses_app_icon_for_new_window() {
        let mut cache = IconCache::default();
        cache.store(1, "Terminal", icon(7));

        assert_icon(cache.get(2, "Terminal"), 7);
    }

    #[test]
    fn icon_cache_ignores_reused_window_id_for_different_app() {
        let mut cache = IconCache::default();
        cache.store(1, "Terminal", icon(7));

        assert!(cache.get(1, "Browser").is_none());
    }

    #[test]
    fn icon_cache_uses_window_id_when_app_name_is_empty() {
        let mut cache = IconCache::default();
        cache.store(1, "", icon(9));

        assert_icon(cache.get(1, ""), 9);
    }

    #[test]
    fn icon_cache_keeps_one_icon_per_named_app() {
        let mut cache = IconCache::default();
        for window_id in 1..=3 {
            cache.store(window_id, "Terminal", icon(7));
        }

        assert!(cache.by_window.is_empty());
        assert_eq!(cache.by_app.len(), 1);
    }

    fn wm_icon_property(sizes: &[(usize, usize)]) -> Vec<u32> {
        sizes
            .iter()
            .flat_map(|&(width, height)| {
                [width as u32, height as u32]
                    .into_iter()
                    .chain(std::iter::repeat_n(0, width * height))
            })
            .collect()
    }

    fn truncated_after(sizes: &[(usize, usize)], declared: (usize, usize)) -> Vec<u32> {
        let mut values = wm_icon_property(sizes);
        values.extend([declared.0 as u32, declared.1 as u32, 1, 2, 3]);
        values
    }

    type PickCase = (&'static str, Vec<u32>, Option<(usize, usize)>);

    #[test]
    fn pick_icon_table() {
        let side = APP_ICON_SOURCE_PX;
        let cases: Vec<PickCase> = vec![
            ("no property", Vec::new(), None),
            ("zero size ends the walk", vec![0, 0], None),
            (
                "only small icons, the largest wins",
                wm_icon_property(&[(16, 16), (48, 48), (32, 32)]),
                Some((48, 48)),
            ),
            (
                "an icon at the source size wins over smaller ones",
                wm_icon_property(&[(16, 16), (side, side), (48, 48)]),
                Some((side, side)),
            ),
            (
                "several larger, the smallest that covers wins",
                wm_icon_property(&[(1024, 1024), (512, 512), (side, side), (64, 64)]),
                Some((side, side)),
            ),
            (
                "only a larger icon is kept unresized",
                wm_icon_property(&[(512, 512)]),
                Some((512, 512)),
            ),
            (
                "non-square below the source size",
                wm_icon_property(&[(32, 32), (64, 48)]),
                Some((64, 48)),
            ),
            (
                "non-square that covers beats a bigger square",
                wm_icon_property(&[(512, 512), (300, side)]),
                Some((300, side)),
            ),
            (
                "wide but short does not cover",
                wm_icon_property(&[(1024, 128), (side, side)]),
                Some((side, side)),
            ),
            (
                "a truncated entry is skipped",
                truncated_after(&[(32, 32)], (side, side)),
                Some((32, 32)),
            ),
        ];
        for (label, values, expected) in cases {
            let picked =
                pick_icon(&values, APP_ICON_SOURCE_PX).map(|icon| (icon.width, icon.height));
            assert_eq!(picked, expected, "case: {label}");
        }
    }

    #[test]
    fn extract_x11_icon_hands_the_picked_pixels_over_unresized() {
        let mut values = wm_icon_property(&[(1, 1)]);
        values.extend([3, 2, 0x8011_2233, 0, 0, 0, 0, 0xff44_5566]);
        let reply = GetPropertyReply {
            format: 32,
            value: values
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect(),
            ..Default::default()
        };

        let image = extract_x11_icon(&reply).expect("an icon");

        assert_eq!((image.width, image.height), (3, 2));
        assert_eq!(image.data.len(), 3 * 2 * 4);
        assert_eq!(&image.data[..4], &[0x33, 0x22, 0x11, 0x80]);
        assert_eq!(&image.data[20..], &[0x66, 0x55, 0x44, 0xff]);
    }

    type NextMruCase = (
        &'static str,
        &'static [u32],
        &'static [u32],
        Option<u32>,
        &'static [u32],
    );

    #[test]
    fn next_mru_table() {
        let cases: &[NextMruCase] = &[
            (
                "focused promotes front, dedup keeps tail",
                &[10, 20],
                &[10, 20, 30],
                Some(30),
                &[30, 10, 20],
            ),
            ("no focus, dead ids pruned", &[10, 20], &[20], None, &[20]),
            (
                "focused moves from tail to front",
                &[20, 10],
                &[10, 20],
                Some(10),
                &[10, 20],
            ),
            (
                "empty prev, focused seeds front",
                &[],
                &[10, 20],
                Some(10),
                &[10],
            ),
            (
                "no focus, no death, unchanged",
                &[10, 20],
                &[10, 20],
                None,
                &[10, 20],
            ),
        ];
        for (label, prev, live, focused, expected) in cases {
            let got = next_mru(prev, live, *focused);
            assert_eq!(got.as_slice(), *expected, "case: {label}");
        }
    }

    type MruOrderCase = (
        &'static str,
        &'static [u32],
        &'static [bool],
        &'static [u32],
        &'static [usize],
    );

    #[test]
    fn mru_order_table() {
        const PANEL: u32 = 0x4c00004;
        const EDITOR: u32 = 0x660000b;
        const FIREFOX: u32 = 0x6c00004;
        let cases: &[MruOrderCase] = &[
            (
                "panel just-left, editor focused",
                &[PANEL, EDITOR, FIREFOX],
                &[true, false, false],
                &[EDITOR, PANEL],
                &[1, 0, 2],
            ),
            (
                "panel focused, panel slot 0",
                &[PANEL, EDITOR, FIREFOX],
                &[true, false, false],
                &[PANEL],
                &[0, 1, 2],
            ),
            (
                "empty mru, panel sinks last",
                &[PANEL, EDITOR, FIREFOX],
                &[true, false, false],
                &[],
                &[1, 2, 0],
            ),
            (
                "mru has dead id, live ones still order",
                &[10, 20],
                &[false, false],
                &[999, 20],
                &[1, 0],
            ),
            (
                "all normal, mru orders them",
                &[10, 20, 30],
                &[false, false, false],
                &[30, 10],
                &[2, 0, 1],
            ),
        ];
        for (label, ids, above, mru, expected) in cases {
            let got = mru_order(ids, above, mru);
            assert_eq!(got.as_slice(), *expected, "case: {label}");
        }
    }

    #[test]
    #[ignore = "connects to the live X server; run with --ignored --nocapture"]
    fn live_picker_order() {
        let windows = super::get_open_windows();
        eprintln!("[live] {} windows", windows.len());
        for (i, w) in windows.iter().enumerate() {
            eprintln!("[live] slot {i}: {:?} id={:#x}", w.title, w.id);
        }
        assert!(!windows.is_empty(), "expected at least one live window");
    }
}
