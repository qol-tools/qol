use qol_platform::Os;
use qol_plugin_api::manifest::PluginManifest;

#[test]
fn manifest_declares_on_demand_actions_and_one_binary() {
    let toml = include_str!("../plugin.toml");
    let m: PluginManifest = toml::from_str(toml).expect("parse plugin.toml");
    m.validate().expect("valid plugin.toml");

    assert_eq!(m.plugin.name, "CLI Sessions");
    assert_eq!(
        m.plugin.platforms.as_deref(),
        Some(Os::ALL.map(|os| os.name().to_string()).as_slice())
    );

    let runtime = m.runtime.as_ref().expect("runtime");
    assert!(runtime.actions.is_none());
    let actions = m.executable_action_ids();
    assert!(actions.contains("open"));
    assert!(
        actions.contains("next"),
        "the jump-to-next-attention hotkey resolves to a catalog action"
    );
    assert!(
        actions.contains("snapshot"),
        "the snapshot-all hotkey resolves to a catalog action"
    );
    assert_eq!(
        m.catalog_runtime_args("open"),
        Some(vec!["open".to_string()])
    );
    assert_eq!(
        m.catalog_runtime_args("next"),
        Some(vec!["next".to_string()])
    );
    assert_eq!(
        m.catalog_runtime_args("snapshot"),
        Some(vec!["snapshot".to_string()])
    );
    assert_eq!(
        m.catalog_runtime_args("switchboard"),
        Some(vec!["switchboard".to_string()])
    );

    let daemon = m.daemon.as_ref().expect("daemon");
    assert!(
        daemon.enabled,
        "CLI Sessions must be tray-owned and pid-tracked"
    );
    assert_eq!(daemon.socket.as_deref(), Some("/tmp/qol-cli-sessions.sock"));
    assert!(
        std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/.qol-tray-dev-autostart"
        ))
        .is_file(),
        "dev mode must autostart the daemon so doctor can track its pid"
    );

    let shortcut_actions: Vec<&str> = m.shortcuts.iter().map(|s| s.action.as_str()).collect();
    assert_eq!(shortcut_actions, ["open"]);
    let listed: Vec<(String, String)> = m
        .launcher_actions()
        .into_iter()
        .map(|action| (action.id, action.label))
        .collect();
    let listed: Vec<(&str, &str)> = listed
        .iter()
        .map(|(id, label)| (id.as_str(), label.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("next", "Jump to next alert"),
            ("snapshot", "Snapshot all sessions"),
            ("switchboard", "Open switchboard"),
        ],
        "the launcher lists every action a key can run beside the app itself"
    );

    let bins = m.dependencies.expect("deps").binaries;
    assert_eq!(
        bins.len(),
        1,
        "single binary keeps store release discovery working"
    );
    assert_eq!(bins[0].name, "qol-cli-sessions");

    assert!(m.capabilities.gpui);
}
