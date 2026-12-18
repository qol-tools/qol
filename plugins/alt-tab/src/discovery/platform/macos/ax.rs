use super::ffi;
use super::ffi::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef, CFRelease};
use super::CgWindow;
use qol_sync::Mutex;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const AX_MESSAGING_TIMEOUT_SECONDS: f32 = 0.05;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> *const c_void;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementCopyAttributeValue(
        el: *const c_void,
        attr: *const c_void,
        val: *mut *const c_void,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(el: *const c_void, timeout: f32) -> i32;
    fn _AXUIElementGetWindow(el: *const c_void, window_id: *mut u32) -> i32;
}

pub(crate) fn init_messaging_timeout() {
    unsafe {
        let system = AXUIElementCreateSystemWide();
        if system.is_null() {
            return;
        }
        AXUIElementSetMessagingTimeout(system, AX_MESSAGING_TIMEOUT_SECONDS);
        CFRelease(system);
    }
}

unsafe fn cap_messaging_timeout(el: *const c_void) {
    if el.is_null() {
        return;
    }
    AXUIElementSetMessagingTimeout(el, AX_MESSAGING_TIMEOUT_SECONDS);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: *const c_void;
}

#[derive(Clone)]
pub(super) struct AxWindowMeta {
    pub title: String,
    pub is_minimized: bool,
}

unsafe fn ax_open_window_list(pid: i32) -> *const c_void {
    let app = AXUIElementCreateApplication(pid);
    if app.is_null() {
        return std::ptr::null();
    }
    cap_messaging_timeout(app);
    let attr = ffi::cfstr(b"AXWindows");
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(app, attr, &mut val);
    CFRelease(attr);
    CFRelease(app);
    if err != 0 || val.is_null() {
        return std::ptr::null();
    }
    val
}

unsafe fn ax_copy_attr(el: *const c_void, attr: *const c_void) -> *const c_void {
    cap_messaging_timeout(el);
    let mut val: *const c_void = std::ptr::null();
    let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
    if err != 0 || val.is_null() {
        if !val.is_null() {
            CFRelease(val);
        }
        return std::ptr::null();
    }
    val
}

unsafe fn ax_check_subrole(win: *const c_void, attr: *const c_void) -> bool {
    let val = ax_copy_attr(win, attr);
    if val.is_null() {
        return true;
    } // include when AX unavailable — safe default
    let subrole = ffi::cfstring_to_string(val);
    CFRelease(val);
    qol_windowing::platform::macos::ax::is_normal_window_subrole(subrole.as_deref())
}

unsafe fn ax_read_window_id(win: *const c_void, attr: *const c_void) -> Option<u32> {
    let mut id = 0;
    if _AXUIElementGetWindow(win, &mut id) == 0 && id > 0 {
        return Some(id);
    }
    let val = ax_copy_attr(win, attr);
    if val.is_null() {
        return None;
    }
    let id = ffi::cfnumber_to_u32(val);
    CFRelease(val);
    id
}

unsafe fn ax_read_title(win: *const c_void, attr: *const c_void) -> String {
    let val = ax_copy_attr(win, attr);
    if val.is_null() {
        return String::new();
    }
    let title = ffi::cfstring_to_string(val).unwrap_or_default();
    CFRelease(val);
    title
}

unsafe fn ax_read_bool(win: *const c_void, attr: *const c_void) -> bool {
    let val = ax_copy_attr(win, attr);
    if val.is_null() {
        return false;
    }
    let result = val == kCFBooleanTrue;
    CFRelease(val);
    result
}

struct AxAttrs {
    subrole: *const c_void,
    id: *const c_void,
    title: *const c_void,
    minimized: *const c_void,
}

impl AxAttrs {
    fn new() -> Self {
        Self {
            subrole: ffi::cfstr(b"AXSubrole"),
            id: ffi::cfstr(b"_AXWindowID"),
            title: ffi::cfstr(b"AXTitle"),
            minimized: ffi::cfstr(b"AXMinimized"),
        }
    }
}

impl Drop for AxAttrs {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.subrole);
            CFRelease(self.id);
            CFRelease(self.title);
            CFRelease(self.minimized);
        }
    }
}

pub(super) type AxWindowsResult = Option<(HashMap<u32, AxWindowMeta>, Vec<AxWindowMeta>, usize)>;

/// Skip re-querying the same PID within this window. Activity Monitor and other
/// background helpers can stall for 400ms+ on AXWindows lookups; caching empty/slow
/// results means repeated Alt+Tab presses don't pay that cost every time.
const AX_CACHE_TTL: Duration = Duration::from_millis(2000);

struct CachedAxEntry {
    captured_at: Instant,
    value: AxWindowsResult,
}

static AX_WINDOWS_CACHE: OnceLock<Mutex<HashMap<i32, CachedAxEntry>>> = OnceLock::new();

fn ax_windows_cache() -> &'static Mutex<HashMap<i32, CachedAxEntry>> {
    AX_WINDOWS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_ax_windows(pid: i32) -> Option<AxWindowsResult> {
    let cache = ax_windows_cache().lock();
    let entry = cache.get(&pid)?;
    if entry.captured_at.elapsed() >= AX_CACHE_TTL {
        return None;
    }
    Some(entry.value.clone())
}

fn remember_ax_windows(pid: i32, value: &AxWindowsResult) {
    let mut cache = ax_windows_cache().lock();
    cache.insert(
        pid,
        CachedAxEntry {
            captured_at: Instant::now(),
            value: value.clone(),
        },
    );
}

pub(super) fn ax_windows(pid: i32) -> AxWindowsResult {
    if let Some(cached) = cached_ax_windows(pid) {
        #[cfg(debug_assertions)]
        log::debug!("cache hit pid={}", pid);
        return cached;
    }
    let computed = ax_windows_compute(pid);
    remember_ax_windows(pid, &computed);
    computed
}

/// Run `ax_windows` for every PID concurrently. One hung process no longer serializes
/// with the rest — total wall time collapses from `sum(per-pid)` to `max(per-pid)`.
pub(super) fn prefetch_ax_parallel(pids: HashSet<i32>) -> HashMap<i32, AxWindowsResult> {
    #[cfg(debug_assertions)]
    let t = Instant::now();
    #[cfg(debug_assertions)]
    let pid_count = pids.len();
    let result: HashMap<i32, AxWindowsResult> = std::thread::scope(|s| {
        let handles: Vec<_> = pids
            .into_iter()
            .map(|pid| s.spawn(move || (pid, ax_windows(pid))))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    #[cfg(debug_assertions)]
    log::debug!(
        "prefetch_ax_parallel pids={} {}ms",
        pid_count,
        t.elapsed().as_millis()
    );
    result
}

fn ax_windows_compute(pid: i32) -> AxWindowsResult {
    let t_open = std::time::Instant::now();
    let wins_val = unsafe { ax_open_window_list(pid) };
    if wins_val.is_null() {
        qol_runtime::probe!(
            "AX_WINDOWS",
            "pid={pid} result=unanswered open_ms={} timeout_ms={}",
            t_open.elapsed().as_millis(),
            (AX_MESSAGING_TIMEOUT_SECONDS * 1000.0) as u32
        );
        #[cfg(debug_assertions)]
        {
            let open_ms = t_open.elapsed().as_millis();
            if open_ms >= 50 {
                log::debug!(
                    "SLOW ax_open_window_list pid={} {}ms (null result)",
                    pid,
                    open_ms
                );
            }
        }
        return None;
    }
    let attrs = AxAttrs::new();
    let count = unsafe { CFArrayGetCount(wins_val as CFArrayRef) };
    #[cfg(debug_assertions)]
    log::debug!("ax_windows pid={} AXWindows count={}", pid, count);

    #[cfg(debug_assertions)]
    let t_collect = std::time::Instant::now();
    let (id_map, all_meta, accepted) = collect_ax_window_meta(wins_val, count, &attrs);
    unsafe { CFRelease(wins_val) };
    drop(attrs);
    #[cfg(debug_assertions)]
    {
        let open_ms = t_open.elapsed().as_millis();
        let collect_ms = t_collect.elapsed().as_millis();
        if open_ms >= 100 {
            log::debug!(
                "SLOW ax_windows pid={} total={}ms collect={}ms count={}",
                pid,
                open_ms,
                collect_ms,
                count
            );
        }
    }
    qol_runtime::probe!(
        "AX_WINDOWS",
        "pid={pid} result=answered open_ms={} ax_count={count} id_map={} accepted={accepted}",
        t_open.elapsed().as_millis(),
        id_map.len()
    );
    #[cfg(debug_assertions)]
    log::debug!(
        "ax_windows pid={} id_map={} all_meta={} accepted={}",
        pid,
        id_map.len(),
        all_meta.len(),
        accepted
    );
    Some((id_map, all_meta, accepted))
}

fn collect_ax_window_meta(
    wins_val: *const c_void,
    count: isize,
    attrs: &AxAttrs,
) -> (HashMap<u32, AxWindowMeta>, Vec<AxWindowMeta>, usize) {
    let mut id_map = HashMap::new();
    let mut all_meta = Vec::new();
    let mut accepted: usize = 0;

    for i in 0..count {
        let win = unsafe { CFArrayGetValueAtIndex(wins_val as CFArrayRef, i) };
        if win.is_null() {
            continue;
        }
        if !unsafe { ax_check_subrole(win, attrs.subrole) } {
            continue;
        }
        accepted += 1;
        let meta = AxWindowMeta {
            title: unsafe { ax_read_title(win, attrs.title) }
                .trim()
                .to_string(),
            is_minimized: unsafe { ax_read_bool(win, attrs.minimized) },
        };
        all_meta.push(meta.clone());
        if let Some(id) = unsafe { ax_read_window_id(win, attrs.id) } {
            id_map.insert(id, meta);
        }
    }
    (id_map, all_meta, accepted)
}

pub(super) type AxCache =
    HashMap<i32, Option<(HashMap<u32, AxWindowMeta>, Vec<AxWindowMeta>, usize)>>;

pub(super) fn dedup_by_ax(windows: Vec<CgWindow>, ax_cache: &mut AxCache) -> Vec<CgWindow> {
    let dedup_info = build_dedup_info(&windows, ax_cache);
    emit_deduped(windows, &dedup_info)
}

struct PidDedup {
    ax_ids: HashSet<u32>,
    ax_meta: HashMap<u32, AxWindowMeta>,
    budget: usize,
}

fn build_dedup_info(windows: &[CgWindow], ax_cache: &mut AxCache) -> HashMap<i32, PidDedup> {
    let mut cg_count: HashMap<i32, usize> = HashMap::new();
    for w in windows {
        *cg_count.entry(w.pid).or_insert(0) += 1;
    }
    let mut info = HashMap::new();
    for (pid, count) in cg_count {
        if count <= 1 {
            continue;
        }
        let ax_result = ax_cache.entry(pid).or_insert_with(|| ax_windows(pid));
        info.insert(pid, pid_dedup_from_ax(ax_result));
    }
    info
}

fn pid_dedup_from_ax(
    ax: &Option<(HashMap<u32, AxWindowMeta>, Vec<AxWindowMeta>, usize)>,
) -> PidDedup {
    match ax {
        Some((id_map, _, accepted)) if !id_map.is_empty() => PidDedup {
            budget: (*accepted).max(id_map.len()),
            ax_ids: id_map.keys().copied().collect(),
            ax_meta: id_map.clone(),
        },
        Some((_, _, accepted)) => PidDedup {
            ax_ids: HashSet::new(),
            ax_meta: HashMap::new(),
            budget: (*accepted).max(1),
        },
        // AX unavailable: keep 1 window per PID (safe default —
        // avoids leaking system-injected overlays when AX times out).
        None => PidDedup {
            ax_ids: HashSet::new(),
            ax_meta: HashMap::new(),
            budget: 1,
        },
    }
}

fn emit_deduped(windows: Vec<CgWindow>, dedup_info: &HashMap<i32, PidDedup>) -> Vec<CgWindow> {
    let mut emitted: HashMap<i32, usize> = HashMap::new();
    let mut result = Vec::with_capacity(windows.len());
    for mut win in windows {
        let Some(dedup) = dedup_info.get(&win.pid) else {
            result.push(win);
            continue;
        };
        let count = emitted.entry(win.pid).or_insert(0);
        if !should_keep(&win, dedup, *count) {
            continue;
        }
        if let Some(meta) = dedup.ax_meta.get(&win.id).filter(|m| !m.title.is_empty()) {
            win.title = meta.title.clone();
        }
        *count += 1;
        result.push(win);
    }
    result
}

fn should_keep(win: &CgWindow, dedup: &PidDedup, emitted: usize) -> bool {
    if emitted >= dedup.budget {
        qol_runtime::probe!(
            "FILTERED",
            "reason=ax-budget wid={} pid={} app={:?} budget={} ax_ids={}",
            win.id,
            win.pid,
            win.app_name,
            dedup.budget,
            dedup.ax_ids.len()
        );
        return false;
    }
    if !dedup.ax_ids.is_empty() && !dedup.ax_ids.contains(&win.id) {
        #[cfg(debug_assertions)]
        log::debug!("DEDUP not in AX ids: wid={} app={:?}", win.id, win.app_name);
        return false;
    }
    true
}

#[cfg(test)]
mod dedup_tests {
    use super::*;
    use std::collections::HashMap;

    fn window(id: u32) -> CgWindow {
        CgWindow {
            id,
            pid: 100,
            layer: 0,
            is_switchable_panel: false,
            app_name: "foo".to_string(),
            title: "bar".to_string(),
            has_title: true,
            is_onscreen: true,
            is_cross_space: false,
            w: 800.0,
            h: 600.0,
        }
    }

    #[test]
    fn an_unanswered_ax_query_discards_every_window_of_that_pid_but_one() {
        let dedup = pid_dedup_from_ax(&None);
        assert_eq!(dedup.budget, 1);

        let mut info = HashMap::new();
        info.insert(100, dedup);
        let out = emit_deduped(vec![window(10), window(11)], &info);

        let ids: Vec<u32> = out.iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![10]);
    }

    #[test]
    fn budget_slack_never_readmits_windows_missing_from_ax_ids() {
        let mut ax_meta = HashMap::new();
        ax_meta.insert(
            10u32,
            AxWindowMeta {
                title: "bar".to_string(),
                is_minimized: false,
            },
        );
        let dedup = PidDedup {
            ax_ids: ax_meta.keys().copied().collect(),
            ax_meta,
            budget: 2,
        };
        let mut info = HashMap::new();
        info.insert(100, dedup);
        let out = emit_deduped(vec![window(10), window(11)], &info);
        let ids: Vec<u32> = out.iter().map(|w| w.id).collect();
        assert_eq!(
            ids,
            vec![10],
            "AX listed exactly one window; the second CG entry is an overlay and must be dropped"
        );
    }
}
