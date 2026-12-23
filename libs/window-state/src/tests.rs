use super::*;

fn area(x: f32, y: f32, width: f32, height: f32) -> MonitorBounds {
    MonitorBounds {
        x,
        y,
        width,
        height,
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> WindowRect {
    WindowRect {
        x,
        y,
        width,
        height,
    }
}

fn monitor(id: &str, connector: &str, bounds: MonitorBounds, primary: bool) -> Monitor {
    Monitor {
        id: id.into(),
        connector: connector.into(),
        bounds,
        work_area: bounds,
        scale: 1.0,
        primary,
    }
}

fn layout() -> Vec<Monitor> {
    vec![
        monitor("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0), true),
        monitor("right", "HDMI-1", area(1920.0, 0.0, 2560.0, 1440.0), false),
    ]
}

fn saved(monitor: MonitorRef, bounds_on_monitor: WindowRect) -> WindowState {
    WindowState {
        version: SCHEMA_VERSION,
        key: "settings".into(),
        monitor,
        bounds_on_monitor,
        scale: 1.0,
        open: true,
        owner_pid: 42,
        default_placement: "center".into(),
        reopen: Some(Reopen::Settings {
            page: Some("__core-updates".into()),
        }),
        user_sized: false,
        mode: WindowMode::Windowed,
        view: None,
    }
}

fn reference(id: &str, connector: &str, bounds: MonitorBounds) -> MonitorRef {
    MonitorRef {
        id: id.into(),
        connector: connector.into(),
        bounds,
    }
}

#[test]
fn clamp_table() {
    let screen = area(0.0, 0.0, 1000.0, 800.0);
    let cases = [
        (
            rect(100.0, 100.0, 300.0, 200.0),
            rect(100.0, 100.0, 300.0, 200.0),
        ),
        (
            rect(-50.0, 100.0, 300.0, 200.0),
            rect(0.0, 100.0, 300.0, 200.0),
        ),
        (
            rect(900.0, 700.0, 300.0, 200.0),
            rect(700.0, 600.0, 300.0, 200.0),
        ),
        (
            rect(10.0, 10.0, 1200.0, 900.0),
            rect(0.0, 0.0, 1000.0, 800.0),
        ),
    ];
    for (window, expected) in cases {
        assert_eq!(clamp_into(window, screen), expected, "{window:?}");
    }
}

#[test]
fn clamp_respects_an_offset_work_area() {
    let panel_on_top = area(1920.0, 32.0, 2560.0, 1408.0);
    assert_eq!(
        clamp_into(rect(2000.0, 0.0, 400.0, 300.0), panel_on_top),
        rect(2000.0, 32.0, 400.0, 300.0)
    );
}

#[test]
fn locate_picks_the_monitor_holding_the_centre_and_stores_relative_bounds() {
    let (on, relative) = locate(rect(2000.0, 100.0, 400.0, 300.0), 1.0, &layout()).unwrap();
    assert_eq!(on.id, "right");
    assert_eq!(relative, rect(80.0, 100.0, 400.0, 300.0));
    assert!(locate(rect(0.0, 0.0, 1.0, 1.0), 1.0, &[]).is_none());
}

#[test]
fn locate_keeps_a_partly_visible_window_and_ignores_one_on_no_monitor() {
    let (on, relative) = locate(rect(-300.0, 100.0, 400.0, 300.0), 1.0, &layout()).unwrap();
    assert_eq!(on.id, "left");
    assert_eq!(relative, rect(-300.0, 100.0, 400.0, 300.0));
    let minimized_on_windows = rect(-31992.0, -31999.0, 1056.0, 704.0);
    assert!(locate(minimized_on_windows, 1.0, &layout()).is_none());
    assert!(locate(rect(4480.0, 0.0, 400.0, 300.0), 1.0, &layout()).is_none());
}

#[test]
fn locate_tells_overlapping_scaled_monitors_apart_by_the_window_scale() {
    let scaled = Monitor {
        scale: 1.5,
        ..monitor("scaled", "DP-2", area(853.3333, 0.0, 1280.0, 720.0), false)
    };
    let layout = vec![
        monitor("plain", "DP-1", area(0.0, 0.0, 1280.0, 800.0), true),
        scaled,
    ];
    let window = rect(900.0, 100.0, 200.0, 100.0);
    let (on, _) = locate(window, 1.5, &layout).unwrap();
    assert_eq!(on.id, "scaled");
    let (on, relative) = locate(window, 1.0, &layout).unwrap();
    assert_eq!(on.id, "plain");
    assert_eq!(relative, window);
}

#[test]
fn resolve_follows_the_monitor_by_identity_after_it_moved() {
    let state = saved(
        reference("right", "HDMI-1", area(1920.0, 0.0, 2560.0, 1440.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    let swapped = vec![
        monitor("right", "HDMI-1", area(0.0, 0.0, 2560.0, 1440.0), false),
        monitor("left", "DP-1", area(2560.0, 0.0, 1920.0, 1080.0), true),
    ];
    let (on, window) = resolve(&state, &swapped).unwrap();
    assert_eq!(on.id, "right");
    assert_eq!(window, rect(80.0, 100.0, 400.0, 300.0));
}

#[test]
fn resolve_falls_back_to_the_connector_when_the_identity_changed() {
    let state = saved(
        reference("old-edid", "HDMI-1", area(1920.0, 0.0, 2560.0, 1440.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    let monitors = layout();
    let (on, window) = resolve(&state, &monitors).unwrap();
    assert_eq!(on.id, "right");
    assert_eq!(window, rect(2000.0, 100.0, 400.0, 300.0));
}

#[test]
fn resolve_moves_to_the_nearest_monitor_when_the_saved_one_is_gone() {
    let state = saved(
        reference("gone", "DP-3", area(4480.0, 0.0, 1920.0, 1080.0)),
        rect(1700.0, 900.0, 400.0, 300.0),
    );
    let monitors = layout();
    let (on, window) = resolve(&state, &monitors).unwrap();
    assert_eq!(on.id, "right");
    assert_eq!(window, rect(3620.0, 900.0, 400.0, 300.0));
}

#[test]
fn resolve_prefers_the_primary_when_monitors_are_equally_near() {
    let state = saved(
        reference("gone", "DP-3", area(-200.0, 2000.0, 1920.0, 1080.0)),
        rect(0.0, 10.0, 400.0, 300.0),
    );
    let stacked = vec![
        monitor("a", "DP-1", area(-1000.0, 0.0, 1000.0, 1000.0), false),
        monitor("b", "DP-2", area(0.0, 0.0, 1000.0, 1000.0), true),
    ];
    let (on, resolved) = resolve(&state, &stacked).unwrap();
    assert_eq!(on.id, "b");
    assert_eq!(resolved, rect(0.0, 10.0, 400.0, 300.0));
    assert!(resolve(&state, &[]).is_none());
}

#[test]
fn place_on_keeps_the_saved_offset_on_any_monitor() {
    let state = saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    let right = area(1920.0, 0.0, 2560.0, 1440.0);
    assert_eq!(
        place_on(&state, right, right),
        rect(2000.0, 100.0, 400.0, 300.0)
    );
    let small = area(1920.0, 0.0, 300.0, 200.0);
    assert_eq!(
        place_on(&state, small, small),
        rect(1920.0, 0.0, 300.0, 200.0)
    );
}

#[test]
fn state_round_trips_through_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path().join("window-state"));
    let state = saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    store.save(&state).unwrap();
    assert_eq!(store.load("settings"), Some(state.clone()));

    let cli = WindowState {
        key: "qol-cli-sessions".into(),
        reopen: Some(Reopen::PluginAction {
            plugin: "qol-cli-sessions".into(),
            action: "open".into(),
        }),
        ..state.clone()
    };
    store.save(&cli).unwrap();
    assert_eq!(store.list(), vec![cli, state]);
    let names: Vec<_> = std::fs::read_dir(store.dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn store_rejects_unsafe_keys_and_foreign_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let mut state = saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(0.0, 0.0, 10.0, 10.0),
    );
    state.key = "../escape".into();
    assert!(store.save(&state).is_err());
    assert_eq!(store.load("../escape"), None);

    std::fs::write(dir.path().join("broken.json"), "{not json").unwrap();
    std::fs::write(
        dir.path().join("renamed.json"),
        serde_json::to_vec(&WindowState {
            key: "other".into(),
            ..state.clone()
        })
        .unwrap(),
    )
    .unwrap();
    assert_eq!(store.list(), Vec::new());
}

#[test]
fn key_validation_table() {
    for (key, valid) in [
        ("settings", true),
        ("qol-cli-sessions", true),
        ("a_b9", true),
        ("", false),
        ("Settings", false),
        ("a/b", false),
        ("a.json", false),
    ] {
        assert_eq!(is_valid_key(key), valid, "{key}");
    }
}

#[test]
fn reopen_serialises_with_a_kind_tag() {
    let json = serde_json::to_value(Reopen::PluginAction {
        plugin: "qol-cli-sessions".into(),
        action: "open".into(),
    })
    .unwrap();
    assert_eq!(
        json,
        serde_json::json!({"kind": "plugin_action", "plugin": "qol-cli-sessions", "action": "open"})
    );
}

#[test]
fn a_state_saved_before_user_sizing_existed_loads_as_not_user_sized() {
    let mut json = serde_json::to_value(saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    ))
    .unwrap();
    json.as_object_mut().unwrap().remove("user_sized");
    let state: WindowState = serde_json::from_value(json).unwrap();
    assert!(!state.user_sized);
}

#[test]
fn a_version_one_file_loads_as_windowed_without_view_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let mut json = serde_json::to_value(saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    ))
    .unwrap();
    let object = json.as_object_mut().unwrap();
    object.insert("version".into(), 1.into());
    object.remove("mode");
    object.remove("view");
    std::fs::write(dir.path().join("settings.json"), json.to_string()).unwrap();
    let loaded = store.load("settings").unwrap();
    assert_eq!(loaded.version, SCHEMA_VERSION);
    assert_eq!(loaded.mode, WindowMode::Windowed);
    assert_eq!(loaded.view, None);
    assert_eq!(loaded.bounds_on_monitor, rect(80.0, 100.0, 400.0, 300.0));
}

#[test]
fn other_versions_are_rejected_and_saving_writes_the_current_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let mut state = saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(0.0, 0.0, 10.0, 10.0),
    );
    for version in [0, 3] {
        state.version = version;
        std::fs::write(
            dir.path().join("settings.json"),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
        assert_eq!(store.load("settings"), None, "{version}");
    }
    state.version = 1;
    store.save(&state).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(written["version"], SCHEMA_VERSION);
}

#[test]
fn mode_and_view_round_trip_through_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let store = WindowStateStore::new(dir.path());
    let state = WindowState {
        mode: WindowMode::Maximized,
        view: Some(serde_json::json!({"tab": 3, "filter": "png"})),
        ..saved(
            reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
            rect(80.0, 100.0, 400.0, 300.0),
        )
    };
    store.save(&state).unwrap();
    assert_eq!(store.load("settings"), Some(state));
    let fullscreen = serde_json::to_value(WindowMode::Fullscreen).unwrap();
    assert_eq!(fullscreen, serde_json::json!("fullscreen"));
}

#[test]
fn an_unknown_future_field_is_ignored() {
    let mut json = serde_json::to_value(saved(
        reference("left", "DP-1", area(0.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    ))
    .unwrap();
    json.as_object_mut()
        .unwrap()
        .insert("from_the_future".into(), serde_json::json!({"a": 1}));
    let state: WindowState = serde_json::from_value(json).unwrap();
    assert_eq!(state.key, "settings");
}

#[test]
fn saved_monitor_finds_only_a_connected_monitor() {
    let monitors = layout();
    let connected = saved(
        reference("old-edid", "HDMI-1", area(1920.0, 0.0, 2560.0, 1440.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    assert_eq!(saved_monitor(&connected, &monitors).unwrap().id, "right");
    let gone = saved(
        reference("gone", "DP-3", area(4480.0, 0.0, 1920.0, 1080.0)),
        rect(80.0, 100.0, 400.0, 300.0),
    );
    assert!(saved_monitor(&gone, &monitors).is_none());
}
