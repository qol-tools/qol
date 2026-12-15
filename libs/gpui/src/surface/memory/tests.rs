use super::*;

fn bounds(x: f32, y: f32, width: f32, height: f32) -> MonitorBounds {
    MonitorBounds {
        x,
        y,
        width,
        height,
    }
}

fn state(key: &str, open: bool) -> WindowState {
    WindowState {
        version: SCHEMA_VERSION,
        key: key.into(),
        monitor: qol_window_state::MonitorRef {
            id: "id".into(),
            connector: "DP-1".into(),
            bounds: bounds(0.0, 0.0, 1920.0, 1080.0),
        },
        bounds_on_monitor: WindowRect {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        },
        scale: 1.0,
        open,
        owner_pid: std::process::id(),
        default_placement: MonitorPlacement::center().memory_label(),
        reopen: None,
        user_sized: false,
        mode: WindowMode::Windowed,
        view: None,
    }
}

#[test]
fn a_flush_writes_the_latest_queued_state_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let key = "memory-test-flush-key";
    for open in [true, false] {
        PENDING
            .lock()
            .insert(key.into(), (store.clone(), state(key, open)));
    }
    flush_key(key);
    assert_eq!(store.load(key), Some(state(key, false)));
    std::fs::remove_file(dir.path().join(format!("{key}.json"))).unwrap();
    flush_key(key);
    assert_eq!(store.load(key), None);
}

#[test]
fn flush_all_drains_every_pending_window() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let keys = ["memory-test-all-a", "memory-test-all-b"];
    for key in keys {
        PENDING
            .lock()
            .insert(key.into(), (store.clone(), state(key, true)));
    }
    flush_all();
    for key in keys {
        assert_eq!(store.load(key), Some(state(key, true)));
    }
}

#[gpui::test]
fn a_restore_lands_on_the_active_monitor_at_the_saved_offset(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let saved = state("memory-test-active-key", true);
    let remembered = Remembered {
        store: WindowStateStore::new(dir.path()),
        screen: ScreenStrategy::Summoned,
        key: saved.key.clone(),
        reopen: RefCell::new(None),
        default_placement: saved.default_placement.clone(),
        last: RefCell::new(Some(saved)),
        save_generation: Cell::new(0),
        user_sized: Cell::new(false),
        view: RefCell::new(None),
        mode_requested_at: Cell::new(None),
        burst_monitors: RefCell::new(None),
        held: Cell::new(false),
    };
    let active = ActiveMonitor::from_bounds(bounds(100_000.0, 0.0, 2560.0, 1440.0));
    let restored = cx
        .update(|cx| {
            remembered.restore(
                RestoreSize::AtLeast(size(px(300.0), px(200.0))),
                Some(&active),
                false,
                cx,
            )
        })
        .unwrap();
    assert_eq!(
        restored.bounds,
        to_bounds(WindowRect {
            x: 100_010.0,
            y: 20.0,
            width: 300.0,
            height: 200.0,
        })
    );
    assert_eq!(restored.monitor.bounds(), active.bounds());
}

#[test]
fn placement_labels_tell_defaults_apart() {
    use crate::placement::{Corner, CORNER_MARGIN};
    let labels = [
        MonitorPlacement::center().memory_label(),
        MonitorPlacement::corner(Corner::BottomRight, CORNER_MARGIN).memory_label(),
        MonitorPlacement::corner(Corner::TopLeft, CORNER_MARGIN).memory_label(),
        MonitorPlacement::corner(Corner::TopLeft, 8.0).memory_label(),
    ];
    let unique: std::collections::HashSet<_> = labels.iter().collect();
    assert_eq!(unique.len(), labels.len(), "{labels:?}");
}

#[test]
fn geometry_ids_stand_in_for_monitors_without_identity() {
    assert_eq!(
        geometry_id(bounds(-1920.0, 0.0, 1920.0, 1080.0)),
        "geometry--1920-0-1920x1080"
    );
}

#[test]
fn a_fixed_size_window_keeps_its_size_on_a_smaller_monitor() {
    let mut saved = state("memory-test-small-monitor", true);
    saved.bounds_on_monitor = WindowRect {
        x: 160.0,
        y: 60.0,
        width: 1040.0,
        height: 640.0,
    };
    let screen = bounds(0.0, 0.0, 900.0, 600.0);
    let placed = qol_window_state::place_on(&saved, screen, screen);
    assert_eq!(
        with_size_of(placed, saved.bounds_on_monitor),
        WindowRect {
            x: 0.0,
            y: 0.0,
            width: 1040.0,
            height: 640.0,
        }
    );
}

#[test]
fn a_restored_size_grows_to_the_minimum_and_stays_inside_the_work_area() {
    let screen = bounds(0.0, 0.0, 1920.0, 1040.0);
    let at = |x: f64, y: f64, width: f64, height: f64| WindowRect {
        x,
        y,
        width,
        height,
    };
    let cases = [
        (
            at(100.0, 100.0, 300.0, 200.0),
            size(px(400.0), px(250.0)),
            at(100.0, 100.0, 400.0, 250.0),
            "a saved size under the minimum grows to it",
        ),
        (
            at(100.0, 100.0, 800.0, 600.0),
            size(px(400.0), px(250.0)),
            at(100.0, 100.0, 800.0, 600.0),
            "a saved size over the minimum is kept",
        ),
        (
            at(1800.0, 900.0, 300.0, 200.0),
            size(px(400.0), px(250.0)),
            at(1520.0, 790.0, 400.0, 250.0),
            "growing near the edge moves the window back on screen",
        ),
        (
            at(0.0, 0.0, 2400.0, 1400.0),
            size(px(400.0), px(250.0)),
            at(0.0, 0.0, 1920.0, 1040.0),
            "a saved size larger than the work area is clamped to it",
        ),
        (
            at(0.0, 0.0, 300.0, 200.0),
            size(px(2400.0), px(1400.0)),
            at(0.0, 0.0, 1920.0, 1040.0),
            "a minimum larger than the work area yields to the screen",
        ),
    ];
    for (saved, min, expected, note) in cases {
        assert_eq!(at_least(saved, min, screen), expected, "{note}");
    }
}

#[test]
fn a_user_size_reads_back_only_when_the_user_sized_this_placement() {
    let centre = MonitorPlacement::center().memory_label();
    let min = size(px(100.0), px(100.0));
    let sized = WindowState {
        user_sized: true,
        ..state("memory-test-user-size", false)
    };
    let cases = [
        (
            Some(sized.clone()),
            centre.as_str(),
            Some(size(px(300.0), px(200.0))),
            "a dragged size",
        ),
        (
            Some(state("memory-test-user-size", false)),
            centre.as_str(),
            None,
            "a size nobody dragged",
        ),
        (
            Some(sized),
            "TopCenter:48",
            None,
            "a size from another placement",
        ),
        (None, centre.as_str(), None, "nothing saved"),
    ];
    for (saved, placement, expected, note) in cases {
        assert_eq!(
            fitted_user_size(saved, placement, min, None),
            expected,
            "{note}"
        );
    }
}

#[test]
fn a_user_size_grows_to_the_minimum_and_fits_the_work_area() {
    let centre = MonitorPlacement::center().memory_label();
    let saved = |width: f64, height: f64| {
        let mut state = state("memory-test-user-fit", false);
        state.user_sized = true;
        state.bounds_on_monitor.width = width;
        state.bounds_on_monitor.height = height;
        Some(state)
    };
    let min = size(px(400.0), px(250.0));
    let small = Bounds::new(point(px(1920.0), px(0.0)), size(px(1280.0), px(700.0)));
    let cases = [
        (saved(100.0, 50.0), None, min, "grows to the minimum"),
        (
            saved(1600.0, 1000.0),
            Some(small),
            size(px(1280.0), px(700.0)),
            "shrinks into a smaller work area",
        ),
        (
            saved(900.0, 600.0),
            Some(small),
            size(px(900.0), px(600.0)),
            "a size that fits is kept",
        ),
    ];
    for (saved, area, expected, note) in cases {
        assert_eq!(
            fitted_user_size(saved, &centre, min, area),
            Some(expected),
            "{note}"
        );
    }
}

#[test]
fn a_user_size_reads_a_queued_save_before_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let key = "memory-test-latest";
    store.save(&state(key, true)).unwrap();
    let queued = state(key, false);
    PENDING
        .lock()
        .insert(key.into(), (store.clone(), queued.clone()));
    assert_eq!(latest(&store, key), Some(queued));
    flush_key(key);
    assert_eq!(latest(&store, key), Some(state(key, false)));
}

#[gpui::test]
fn held_bounds_are_saved_at_once_and_survive_later_records(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let saved = state("memory-test-held-key", true);
    let remembered = Rc::new(Remembered {
        store: store.clone(),
        screen: ScreenStrategy::Summoned,
        key: saved.key.clone(),
        reopen: RefCell::new(None),
        default_placement: saved.default_placement.clone(),
        last: RefCell::new(Some(saved.clone())),
        save_generation: Cell::new(0),
        user_sized: Cell::new(false),
        view: RefCell::new(None),
        mode_requested_at: Cell::new(None),
        burst_monitors: RefCell::new(None),
        held: Cell::new(false),
    });
    let monitor = Monitor {
        id: "id".into(),
        connector: "DP-1".into(),
        work_area: bounds(0.0, 0.0, 1920.0, 1080.0),
        bounds: bounds(0.0, 0.0, 1920.0, 1080.0),
        scale: 1.0,
        primary: true,
    };
    let expanded = to_bounds(WindowRect {
        x: 400.0,
        y: 300.0,
        width: 640.0,
        height: 480.0,
    });
    remembered.hold_on(expanded, 1.0, &[monitor]);
    let held = remembered.last.borrow().clone().unwrap();
    assert_ne!(held.bounds_on_monitor, saved.bounds_on_monitor);
    assert_eq!(store.load(&saved.key), Some(held.clone()));

    let strip = to_bounds(WindowRect {
        x: 400.0,
        y: 300.0,
        width: 640.0,
        height: 40.0,
    });
    cx.update(|cx| remembered.record_bounds(strip, WindowMode::Windowed, 1.0, cx));
    assert_eq!(remembered.last.borrow().clone(), Some(held.clone()));

    remembered.record_closed();
    let closed = store.load(&saved.key).unwrap();
    assert_eq!(closed.bounds_on_monitor, held.bounds_on_monitor);
    assert!(!closed.open);
}

fn remembered_with(saved: WindowState, dir: &std::path::Path) -> Remembered {
    Remembered {
        store: WindowStateStore::new(dir),
        screen: ScreenStrategy::Summoned,
        key: saved.key.clone(),
        reopen: RefCell::new(None),
        default_placement: saved.default_placement.clone(),
        view: RefCell::new(saved.view.clone()),
        mode_requested_at: Cell::new(None),
        last: RefCell::new(Some(saved)),
        save_generation: Cell::new(0),
        user_sized: Cell::new(false),
        burst_monitors: RefCell::new(None),
        held: Cell::new(false),
    }
}

fn known_monitor(id: &str, area: MonitorBounds, primary: bool) -> (Monitor, ActiveMonitor) {
    let native = ActiveMonitor::from_bounds(Bounds::new(
        point(px(area.x), px(area.y)),
        size(px(area.width), px(area.height)),
    ));
    let monitor = Monitor {
        id: id.into(),
        connector: id.into(),
        work_area: area,
        bounds: area,
        scale: 1.0,
        primary,
    };
    (monitor, native)
}

#[test]
fn maximizing_records_the_mode_and_keeps_the_normal_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let key = "memory-test-maximize";
    let remembered = remembered_with(state(key, true), dir.path());
    let normal = remembered.last.borrow().clone().unwrap().bounds_on_monitor;
    let monitors = [known_monitor("id", bounds(0.0, 0.0, 1920.0, 1080.0), true).0];
    let screen = to_bounds(WindowRect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    });

    assert!(remembered.capture_on(screen, WindowMode::Maximized, 1.0, true, &monitors));
    let maximized = remembered.last.borrow().clone().unwrap();
    assert_eq!(maximized.mode, WindowMode::Maximized);
    assert_eq!(maximized.bounds_on_monitor, normal);

    assert!(remembered.capture_on(screen, WindowMode::Fullscreen, 1.0, true, &monitors));
    let fullscreen = remembered.last.borrow().clone().unwrap();
    assert_eq!(fullscreen.mode, WindowMode::Fullscreen);
    assert_eq!(fullscreen.bounds_on_monitor, normal);

    let live = to_bounds(WindowRect {
        x: 50.0,
        y: 60.0,
        width: 640.0,
        height: 480.0,
    });
    assert!(remembered.capture_on(live, WindowMode::Windowed, 1.0, true, &monitors));
    let restored = remembered.last.borrow().clone().unwrap();
    assert_eq!(restored.mode, WindowMode::Windowed);
    assert_eq!(
        restored.bounds_on_monitor,
        WindowRect {
            x: 50.0,
            y: 60.0,
            width: 640.0,
            height: 480.0,
        }
    );
    flush_key(key);
}

#[test]
fn a_maximized_window_follows_the_monitor_it_was_maximized_on() {
    let dir = tempfile::tempdir().unwrap();
    let key = "memory-test-maximize-moved";
    let remembered = remembered_with(state(key, true), dir.path());
    let monitors = [
        known_monitor("id", bounds(0.0, 0.0, 1920.0, 1080.0), true).0,
        known_monitor("right", bounds(1920.0, 0.0, 2560.0, 1440.0), false).0,
    ];
    let screen = to_bounds(WindowRect {
        x: 1920.0,
        y: 0.0,
        width: 2560.0,
        height: 1440.0,
    });
    assert!(remembered.capture_on(screen, WindowMode::Maximized, 1.0, true, &monitors));
    let saved = remembered.last.borrow().clone().unwrap();
    assert_eq!(saved.monitor.id, "right");
    assert_eq!(saved.mode, WindowMode::Maximized);
    flush_key(key);
}

#[test]
fn a_view_and_a_mode_travel_with_every_recorded_state() {
    let dir = tempfile::tempdir().unwrap();
    let key = "memory-test-view-carry";
    let mut saved = state(key, true);
    saved.mode = WindowMode::Maximized;
    saved.view = Some(serde_json::json!({"tab": 2}));
    let remembered = remembered_with(saved, dir.path());
    let monitors = [known_monitor("id", bounds(0.0, 0.0, 1920.0, 1080.0), true).0];
    let live = to_bounds(WindowRect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1080.0,
    });
    assert!(remembered.capture_on(live, remembered.mode(), 1.0, true, &monitors));
    let queued = remembered.last.borrow().clone().unwrap();
    assert_eq!(queued.mode, WindowMode::Maximized);
    assert_eq!(queued.view, Some(serde_json::json!({"tab": 2})));
    remembered.record_closed();
    let closed = WindowStateStore::new(dir.path()).load(key).unwrap();
    assert_eq!(closed.mode, WindowMode::Maximized);
    assert_eq!(closed.view, Some(serde_json::json!({"tab": 2})));
}

#[test]
fn a_workspace_window_reopens_on_its_saved_monitor_and_a_summoned_one_comes_to_the_active() {
    let saved = state("memory-test-pick", true);
    let left = known_monitor("id", bounds(0.0, 0.0, 1920.0, 1080.0), true);
    let right = known_monitor("right", bounds(1920.0, 0.0, 2560.0, 1440.0), false);
    let cursor = right.1.clone();
    let known = || vec![left.clone(), right.clone()];

    let (workspace, window) = pick_monitor(&saved, Some(&cursor), true, known()).unwrap();
    assert_eq!(workspace.bounds(), left.1.bounds());
    assert_eq!(window.x, 10.0);

    let (summoned, window) = pick_monitor(&saved, Some(&cursor), false, known()).unwrap();
    assert_eq!(summoned.bounds(), cursor.bounds());
    assert_eq!(window.x, 1930.0);
}

#[test]
fn a_workspace_window_whose_monitor_is_gone_takes_the_cursor_monitor_at_the_same_spot() {
    let saved = state("memory-test-pick-gone", true);
    let right = known_monitor("right", bounds(1920.0, 0.0, 2560.0, 1440.0), true);
    let cursor = right.1.clone();
    let (monitor, window) = pick_monitor(&saved, Some(&cursor), true, vec![right]).unwrap();
    assert_eq!(monitor.bounds(), cursor.bounds());
    assert_eq!(window.x, 1930.0);
}

#[test]
fn a_rect_on_no_monitor_falls_back_to_default_placement() {
    let mut saved = state("memory-test-pick-off-screen", true);
    saved.monitor.id = "gone".into();
    saved.monitor.connector = "DP-9".into();
    saved.monitor.bounds = bounds(9000.0, 0.0, 1920.0, 1080.0);
    let only = known_monitor("id-2", bounds(0.0, 0.0, 1920.0, 1080.0), true);
    assert!(pick_monitor(&saved, None, true, vec![only]).is_none());
}

#[test]
fn a_zero_or_too_small_saved_size_grows_to_the_minimum() {
    let screen = bounds(0.0, 0.0, 1920.0, 1040.0);
    let min = size(px(400.0), px(250.0));
    let zero = WindowRect {
        x: 10.0,
        y: 20.0,
        width: 0.0,
        height: 0.0,
    };
    let grown = at_least(zero, min, screen);
    assert_eq!((grown.width, grown.height), (400.0, 250.0));
}

#[test]
fn wayland_keeps_the_size_and_drops_the_position() {
    let window = WindowRect {
        x: 700.0,
        y: 500.0,
        width: 640.0,
        height: 480.0,
    };
    let placed = without_position(window, bounds(0.0, 0.0, 1920.0, 1080.0));
    assert_eq!((placed.x, placed.y), (0.0, 0.0));
    assert_eq!((placed.width, placed.height), (640.0, 480.0));
}

#[test]
fn a_saved_view_decodes_or_falls_back_to_the_default() {
    #[derive(Debug, Default, PartialEq, serde::Deserialize)]
    struct Tabs {
        tab: u32,
    }
    assert_eq!(
        decode_view::<Tabs>(Some(serde_json::json!({"tab": 4}))),
        Tabs { tab: 4 }
    );
    assert_eq!(
        decode_view::<Tabs>(Some(serde_json::json!("not a table"))),
        Tabs::default()
    );
    assert_eq!(decode_view::<Tabs>(None), Tabs::default());
}

#[test]
fn a_bounds_report_during_a_requested_maximize_does_not_overwrite_the_normal_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut saved = state("memory-test-settle", true);
    saved.mode = WindowMode::Maximized;
    let remembered = remembered_with(saved, dir.path());
    assert!(!remembered.mode_is_settling(WindowMode::Windowed));
    remembered.note_mode_request();
    assert!(remembered.mode_is_settling(WindowMode::Windowed));
    assert!(!remembered.mode_is_settling(WindowMode::Maximized));
}
