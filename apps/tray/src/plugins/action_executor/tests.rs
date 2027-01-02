use super::resolution::resolve_action;
use super::*;
use crate::plugins::manifest::{
    ActionDeclaration, ActionType, BuildInfo, Capabilities, DaemonConfig, MenuConfig, MenuItem,
    PluginInfo, PluginManifest, RuntimeConfig, CURRENT_MANIFEST_VERSION,
};
use crate::plugins::{Plugin, PluginId, PluginManager};
use std::collections::HashMap;
use std::fs;
use tempfile::TempDir;

fn make_plugin(
    dir: &TempDir,
    action_id: &str,
    runtime: Option<RuntimeConfig>,
    daemon: Option<DaemonConfig>,
) -> Plugin {
    let manifest = PluginManifest {
        manifest_version: CURRENT_MANIFEST_VERSION,
        default_for: Vec::new(),
        plugin: PluginInfo {
            id: Some("test-plugin".into()),
            uid: None,
            name: "Test".to_string(),
            description: "Test".to_string(),
            version: "1.0.0".to_string(),
            author: None,
            platforms: None,
            icon: None,
        },
        menu: MenuConfig {
            label: "Test".to_string(),
            items: vec![MenuItem::Action {
                id: action_id.to_string(),
                label: "Action".to_string(),
                action: ActionType::Run,
                config_key: None,
            }],
        },
        daemon,
        dependencies: None,
        runtime,
        actions: Default::default(),
        capabilities: Capabilities::default(),
        build: BuildInfo::default(),
        traits: None,
        shortcuts: Vec::new(),
        config: Default::default(),
        launcher: None,
    };

    Plugin::new(
        PluginId::new("plugin-test"),
        manifest,
        dir.path().to_path_buf(),
    )
}

fn make_catalog_plugin(
    dir: &TempDir,
    action_id: &str,
    args: Vec<String>,
    runtime: Option<RuntimeConfig>,
) -> Plugin {
    let mut plugin = make_plugin(dir, action_id, runtime, None);
    plugin.manifest.actions.insert(
        action_id.to_string(),
        ActionDeclaration {
            label: "Action".to_string(),
            verb: None,
            thing: None,
            result: None,
            kind: ActionType::Run,
            continuous: false,
            while_held: false,
            args: Some(args),
            config_key: None,
            checked: false,
            picture: None,
            hotkey: true,
            switch: None,
            peer: None,
            platforms: None,
        },
    );
    plugin
}

#[test]
fn catalog_action_eligibility_matches_resolution_for_configured_targets() {
    for runtime_binary in [None, Some(false), Some(true)] {
        for daemon_enabled in [false, true] {
            for kind in [ActionType::Run, ActionType::Settings] {
                let dir = TempDir::new().unwrap();
                let runtime = runtime_binary.map(|present| {
                    if present {
                        fs::write(dir.path().join("plugin-bin"), "fixture").unwrap();
                    }
                    RuntimeConfig {
                        command: "plugin-bin".into(),
                        actions: None,
                    }
                });
                let mut plugin = make_catalog_plugin(
                    &dir,
                    "activate",
                    vec!["--action".into(), "fixed value".into()],
                    runtime,
                );
                plugin.manifest.actions["activate"].kind = kind;
                plugin.manifest.capabilities.gpui = true;
                fs::write(dir.path().join("qol-config.toml"), "").unwrap();
                plugin.manifest.daemon = Some(DaemonConfig {
                    enabled: daemon_enabled,
                    command: "absent-daemon".into(),
                    socket: Some(
                        dir.path()
                            .join("fixture.sock")
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    port: None,
                    extra_ports: Vec::new(),
                    inherit_listener: false,
                });
                fs::write(
                    dir.path().join("qol-runtime.toml"),
                    "schema_version = 1\n[action.activate]\ndescription = \"Activate\"\n",
                )
                .unwrap();
                let expected = resolve_action(&plugin, "activate").is_ok();
                let mut manager = PluginManager::new();
                manager.insert_plugin_for_test(plugin);
                let catalog = crate::plugins::operation_catalog::installed_catalog(&manager);
                assert_eq!(
                    catalog
                        .iter()
                        .any(|operation| operation.key.name == "activate"),
                    expected,
                    "runtime_binary={runtime_binary:?}, daemon={daemon_enabled}, kind={kind:?}"
                );
            }
        }
    }
}

#[test]
fn typed_catalog_and_resolver_preserve_action_id_with_arbitrary_cli_argv() {
    for args in [
        vec![],
        vec!["connect"],
        vec!["session", "start"],
        vec!["--action", "settings"],
    ] {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("plugin-bin"), "fixture").unwrap();
        let args: Vec<String> = args.into_iter().map(str::to_string).collect();
        let plugin = make_catalog_plugin(
            &dir,
            "activate",
            args.clone(),
            Some(RuntimeConfig {
                command: "plugin-bin".into(),
                actions: None,
            }),
        );
        let runtime = qol_config::contract::parse_runtime_spec_str(
            "schema_version = 1\n[action.activate]\ndescription = \"Activate\"\n",
        )
        .unwrap();
        let catalog = qol_plugin_api::operations::OperationCatalog::derive(
            &plugin.id,
            &plugin.manifest,
            Some(&runtime),
        )
        .unwrap();
        let resolved = resolve_action(&plugin, "activate").unwrap();
        let operation = catalog.iter().next().unwrap();
        assert_eq!(resolved.action_id, "activate", "{args:?}");
        assert_eq!(resolved.args, args, "{args:?}");
        assert_eq!(operation.key.name, resolved.action_id, "{args:?}");
        assert_eq!(
            operation.runtime_args.as_ref(),
            Some(&resolved.args),
            "{args:?}"
        );
    }
}

#[test]
fn resolve_action_rejects_invalid_action_id() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(&dir, "open", None, None);

    let err = resolve_action(&plugin, "--bad").err().unwrap();
    assert!(matches!(err, ActionExecutionError::InvalidActionId(_)));
}

#[test]
fn resolve_action_rejects_runtime_command_escape() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "../outside".to_string(),
            actions: None,
        }),
        None,
    );

    let err = resolve_action(&plugin, "open").err().unwrap();
    assert!(matches!(
        err,
        ActionExecutionError::RuntimeCommandEscapesPluginDir { .. }
    ));
}

#[test]
fn resolve_action_rejects_missing_runtime_command_binary() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
        None,
    );

    let err = resolve_action(&plugin, "open").err().unwrap();
    assert!(matches!(
        err,
        ActionExecutionError::RuntimeCommandNotFound { .. }
    ));
}

#[test]
fn resolve_action_routes_to_daemon_when_runtime_binary_is_missing() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
        Some(DaemonConfig {
            enabled: true,
            command: "qol-launcher".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert!(
        resolved.command_path.is_none(),
        "missing binary must not block daemon-served actions"
    );
    assert_eq!(
        resolved.daemon_socket,
        Some(crate::dev_generation::daemon_socket_path(
            "/tmp/qol-test.sock"
        ))
    );
    assert!(!resolved.runtime_fallback_allowed);
}

#[test]
fn resolve_action_uses_passthrough_args_without_runtime_map() {
    let dir = TempDir::new().unwrap();
    let binary = dir.path().join("qol-launcher");
    fs::write(&binary, "").unwrap();

    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
        None,
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert_eq!(resolved.command_path, Some(binary));
    assert_eq!(resolved.args, vec!["open".to_string()]);
}

#[test]
fn resolve_action_uses_catalog_args_without_runtime_action_map() {
    let dir = TempDir::new().unwrap();
    let binary = dir.path().join("qol-launcher");
    fs::write(&binary, "").unwrap();

    let plugin = make_catalog_plugin(
        &dir,
        "open",
        vec!["show".to_string(), "--foreground".to_string()],
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();

    assert_eq!(resolved.command_path, Some(binary));
    assert_eq!(resolved.args, vec!["show", "--foreground"]);
}

#[test]
fn resolve_action_hosts_every_contract_driven_settings_action() {
    let cases = [
        (true, ActionType::Settings, true, true),
        (false, ActionType::Settings, true, true),
        (true, ActionType::Run, true, false),
        (true, ActionType::Settings, false, false),
    ];
    for (gpui, kind, has_contract, expected) in cases {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("qol-launcher"), "").unwrap();
        if has_contract {
            fs::write(dir.path().join("qol-config.toml"), "schema_version = 1").unwrap();
        }
        let mut plugin = make_catalog_plugin(
            &dir,
            "settings",
            vec!["settings".to_string()],
            Some(RuntimeConfig {
                command: "qol-launcher".to_string(),
                actions: None,
            }),
        );
        plugin.manifest.capabilities.gpui = gpui;
        plugin.manifest.actions.get_mut("settings").unwrap().kind = kind;

        let resolved = resolve_action(&plugin, "settings").unwrap();
        assert_eq!(
            resolved.hosted_settings, expected,
            "gpui={gpui} kind={kind:?} has_contract={has_contract}"
        );
    }
}

#[test]
fn hosted_settings_contract_is_a_complete_execution_target() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-config.toml"), "schema_version = 1").unwrap();
    let mut plugin = make_catalog_plugin(&dir, "settings", vec![], None);
    plugin.manifest.capabilities.gpui = true;
    plugin.manifest.actions.get_mut("settings").unwrap().kind = ActionType::Settings;

    let resolved = resolve_action(&plugin, "settings").unwrap();
    assert!(resolved.hosted_settings);
    assert!(resolved.command_path.is_none());
    assert!(resolved.daemon_socket.is_none());
}

#[test]
fn resolve_action_rejects_non_catalog_runtime_action_when_catalog_exists() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-launcher"), "").unwrap();

    let mut actions = HashMap::new();
    actions.insert("hidden".to_string(), vec!["hidden".to_string()]);

    let plugin = make_catalog_plugin(
        &dir,
        "open",
        vec!["open".to_string()],
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: Some(actions),
        }),
    );

    let err = resolve_action(&plugin, "hidden").err().unwrap();
    assert!(matches!(
        err,
        ActionExecutionError::MissingActionMapping { .. }
    ));
}

#[test]
fn resolve_action_rejects_missing_runtime_action_mapping() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-launcher"), "").unwrap();

    let mut actions = HashMap::new();
    actions.insert("other".to_string(), vec!["show".to_string()]);

    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: Some(actions),
        }),
        None,
    );

    let err = resolve_action(&plugin, "open").err().unwrap();
    assert!(matches!(
        err,
        ActionExecutionError::MissingActionMapping { .. }
    ));
}

#[test]
fn resolve_action_accepts_daemon_only_target() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(
        &dir,
        "open",
        None,
        Some(DaemonConfig {
            enabled: true,
            command: "daemon".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert!(resolved.command_path.is_none());
    assert_eq!(
        resolved.daemon_socket,
        Some(crate::dev_generation::daemon_socket_path(
            "/tmp/qol-test.sock"
        ))
    );
    assert!(resolved.args.is_empty());
}

#[test]
fn resolve_action_disables_runtime_fallback_when_daemon_and_runtime_share_binary_even_if_socket_unreachable(
) {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-launcher"), "").unwrap();

    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
        Some(DaemonConfig {
            enabled: true,
            command: "qol-launcher".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert!(!resolved.runtime_fallback_allowed);
}

#[cfg(unix)]
#[test]
fn resolve_action_disables_runtime_fallback_when_daemon_and_runtime_share_binary_and_socket_reachable(
) {
    use std::os::unix::net::UnixListener;

    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-launcher"), "").unwrap();
    let socket_path = dir.path().join("daemon.sock");
    let _listener = UnixListener::bind(&socket_path).unwrap();

    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "qol-launcher".to_string(),
            actions: None,
        }),
        Some(DaemonConfig {
            enabled: true,
            command: "qol-launcher".to_string(),
            socket: Some(socket_path.to_string_lossy().to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert!(!resolved.runtime_fallback_allowed);
}

#[test]
fn resolve_action_keeps_runtime_fallback_when_daemon_and_runtime_differ() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("qol-launcher"), "").unwrap();
    fs::write(dir.path().join("launcher-cli"), "").unwrap();

    let plugin = make_plugin(
        &dir,
        "open",
        Some(RuntimeConfig {
            command: "launcher-cli".to_string(),
            actions: None,
        }),
        Some(DaemonConfig {
            enabled: true,
            command: "qol-launcher".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );

    let resolved = resolve_action(&plugin, "open").unwrap();
    assert!(resolved.runtime_fallback_allowed);
}

#[test]
fn try_execute_action_returns_plugin_not_found() {
    let manager = PluginManager::new().into_shared();
    let err = try_execute_action(&manager, "missing", "open")
        .err()
        .unwrap();

    assert!(matches!(err, ActionExecutionError::PluginNotFound(_)));
}

#[test]
fn process_tracking_adds_and_removes_entries() {
    let tracker = ProcessTracker::default();
    tracker.track_action_process("plugin-a", "open", 101);
    tracker.track_action_process("plugin-a", "close", 102);
    tracker.track_action_process("plugin-b", "open", 201);

    let tracked = tracker.action_processes_snapshot();
    assert_eq!(tracked.get("plugin-a"), Some(&vec![101, 102]));
    assert_eq!(tracked.get("plugin-b"), Some(&vec![201]));
    let tracked_running = tracker.running_actions_snapshot();
    assert_eq!(tracked_running.get("plugin-a::open"), Some(&101));
    assert_eq!(tracked_running.get("plugin-a::close"), Some(&102));

    tracker.untrack_action_process("plugin-a", "open", 101);
    let tracked = tracker.action_processes_snapshot();
    assert_eq!(tracked.get("plugin-a"), Some(&vec![102]));
    let tracked_running = tracker.running_actions_snapshot();
    assert!(!tracked_running.contains_key("plugin-a::open"));

    tracker.untrack_action_process("plugin-a", "close", 102);
    let tracked = tracker.action_processes_snapshot();
    assert!(!tracked.contains_key("plugin-a"));
    assert_eq!(tracked.get("plugin-b"), Some(&vec![201]));
}

#[test]
fn a_second_manager_shutdown_leaves_this_managers_tracking_intact() {
    let root = TempDir::new().unwrap();
    let _guard = crate::paths::push_test_path_root(root.path());
    let tracker = PluginManager::new().process_tracker();
    tracker.track_action_process("plugin-a", "open", 101);

    PluginManager::new().shutdown();

    let tracked = tracker.action_processes_snapshot();
    assert_eq!(
        tracked.get("plugin-a"),
        Some(&vec![101]),
        "one manager's shutdown must not drain another manager's action processes",
    );
}

#[test]
fn kill_all_plugin_processes_clears_tracking_map() {
    let tracker = ProcessTracker::default();
    tracker.track_action_process("plugin-a", "open", 999_001);
    tracker.track_action_process("plugin-b", "open", 999_002);
    tracker.kill_all_plugin_processes();

    let tracked = tracker.action_processes_snapshot();
    assert!(tracked.is_empty());
    let tracked_running = tracker.running_actions_snapshot();
    assert!(tracked_running.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn plugin_cleanup_does_not_reap_an_untracked_child() {
    let tracker = ProcessTracker::default();
    let mut child = std::process::Command::new("sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !qol_process::is_pid_zombie(child.id()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(qol_process::is_pid_zombie(child.id()));

    tracker.kill_all_plugin_processes();

    assert!(child.wait().unwrap().success());
}

#[test]
fn kill_plugin_processes_preserves_other_plugins_tracking() {
    let tracker = ProcessTracker::default();
    tracker.track_action_process("plugin-a", "open", 999_001);
    tracker.track_action_process("plugin-a", "close", 999_002);
    tracker.track_action_process("plugin-b", "open", 999_003);

    tracker.kill_plugin_processes("plugin-a");

    let tracked = tracker.action_processes_snapshot();
    assert!(!tracked.contains_key("plugin-a"));
    assert_eq!(tracked.get("plugin-b"), Some(&vec![999_003]));
    let tracked_running = tracker.running_actions_snapshot();
    assert!(!tracked_running.contains_key("plugin-a::open"));
    assert!(!tracked_running.contains_key("plugin-a::close"));
    assert_eq!(tracked_running.get("plugin-b::open"), Some(&999_003));
}

#[test]
fn on_demand_readiness_cannot_bypass_shutdown_reconciliation() {
    let plugin_manager = PluginManager::new().into_shared();
    plugin_manager.lock().shutdown();

    let error = ensure_daemon_ready(
        &plugin_manager,
        "plugin-shutdown",
        "action",
        std::path::Path::new("/tmp/qol-test-daemon.sock"),
        |_| DaemonReadiness::Unknown,
    )
    .expect_err("readiness must not bypass the lifecycle cancellation gate");
    assert!(error.to_string().contains("shutting down"));
}

#[test]
fn not_ready_daemon_defers_promptly_with_its_phase_instead_of_waiting() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(&dir, "open", None, None);
    let mut manager = PluginManager::new();
    manager.insert_plugin_for_test(plugin);
    let plugin_manager = manager.into_shared();
    let started = Instant::now();

    let error = ensure_daemon_ready(
        &plugin_manager,
        "plugin-test",
        "query",
        std::path::Path::new("/tmp/qol-test-warming.sock"),
        |_| DaemonReadiness::NotReady {
            phase: ReadinessPhase::Warming,
            detail: Some("ingesting transcripts 320/900".to_string()),
        },
    )
    .expect_err("a NotReady answer must defer instead of waiting out the timeout");

    assert!(
        started.elapsed() < DAEMON_READY_TIMEOUT,
        "the defer must be prompt instead of eating the readiness timeout"
    );
    assert_eq!(
        error.to_string(),
        "daemon is not ready (warming: ingesting transcripts 320/900)"
    );
}

#[cfg(unix)]
#[test]
fn wait_for_daemon_socket_defers_promptly_when_the_daemon_answers_not_ready() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let dir = TempDir::new().unwrap();
    let socket = dir.path().join("warming.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        let _ = stream
            .write_all(br#"{"status":"not_ready","phase":"warming","detail":"building index"}"#);
    });
    let started = Instant::now();

    let error = wait_for_daemon_socket(&socket, daemon_socket_ready, "plugin-test", "open")
        .expect_err("a NotReady answer during the wait must defer");

    assert!(
        started.elapsed() < DAEMON_READY_TIMEOUT,
        "the defer must surface the phase instead of eating DAEMON_READY_TIMEOUT"
    );
    assert!(matches!(error, ActionExecutionError::DaemonNotReady { .. }));
    assert_eq!(
        error.to_string(),
        "daemon is not ready (warming: building index)"
    );
}

#[test]
fn repeated_daemon_action_resolution_does_not_read_profile_state() {
    let dir = TempDir::new().unwrap();
    let plugin = make_plugin(
        &dir,
        "open",
        None,
        Some(DaemonConfig {
            enabled: true,
            command: "daemon".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );
    let mut manager = PluginManager::new();
    manager.insert_plugin_for_test(plugin);
    let plugin_manager = manager.into_shared();

    crate::plugins::config::reset_profile_config_read_count();
    for _ in 0..5 {
        let resolved = resolve_plugin_action(&plugin_manager, "plugin-test", "open").unwrap();
        assert!(resolved.daemon_socket.is_some());
    }
    assert_eq!(crate::plugins::config::profile_config_read_count(), 0);
}

#[cfg(unix)]
#[test]
fn repeated_daemon_action_readiness_does_not_read_profile_state() {
    use std::os::unix::fs::PermissionsExt;

    let path_root = TempDir::new().unwrap();
    let _path = crate::paths::push_test_path_root(path_root.path());
    let plugin_dir = TempDir::new().unwrap();
    let daemon = plugin_dir.path().join("daemon");
    fs::write(&daemon, "#!/bin/sh\nexec sleep 30\n").unwrap();
    fs::set_permissions(&daemon, fs::Permissions::from_mode(0o755)).unwrap();
    let mut plugin = make_plugin(
        &plugin_dir,
        "open",
        None,
        Some(DaemonConfig {
            enabled: true,
            command: "daemon".to_string(),
            socket: Some("/tmp/qol-test.sock".to_string()),
            port: None,
            extra_ports: Vec::new(),
            inherit_listener: false,
        }),
    );
    plugin.start_daemon().unwrap();

    let mut manager = PluginManager::new();
    manager.insert_plugin_for_test(plugin);
    let plugin_manager = manager.into_shared();
    crate::plugins::config::reset_profile_config_read_count();

    for _ in 0..5 {
        let resolved = resolve_plugin_action(&plugin_manager, "plugin-test", "open").unwrap();
        ensure_daemon_ready(
            &plugin_manager,
            "plugin-test",
            "open",
            resolved.daemon_socket.as_deref().unwrap(),
            |_| DaemonReadiness::Serving,
        )
        .unwrap();
    }

    assert_eq!(crate::plugins::config::profile_config_read_count(), 0);
    plugin_manager.lock().shutdown();
}

/// Queries feed settings rows, so they must fail fast rather than inherit the
/// action transport's ceiling. Without this bound, one wedged plugin daemon
/// stalls the settings rail for seconds per query.
#[test]
fn query_dispatch_uses_an_interactive_budget_not_the_action_ceiling() {
    let action_ceiling = crate::plugins::action_transport::default_io_timeout();
    assert!(
        super::QUERY_DISPATCH_TIMEOUT < action_ceiling,
        "query budget {:?} must be tighter than the action ceiling {action_ceiling:?}",
        super::QUERY_DISPATCH_TIMEOUT
    );
    assert!(
        super::QUERY_DISPATCH_TIMEOUT <= std::time::Duration::from_millis(1000),
        "a settings row read must stay interactive, got {:?}",
        super::QUERY_DISPATCH_TIMEOUT
    );
}

#[cfg(unix)]
#[test]
fn daemon_reply_loss_cannot_spawn_the_runtime_fallback() {
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;
    let dir = TempDir::new().unwrap();
    let _paths = crate::paths::push_test_path_root(dir.path());
    let socket = crate::dev_generation::daemon_socket_path("loss.sock");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let mut plugin = make_catalog_plugin(
        &dir,
        "count",
        vec![
            "--exact".into(),
            "plugins::action_executor::tests::operation_fallback_counter_fixture".into(),
        ],
        Some(RuntimeConfig {
            command: "runtime-fixture".into(),
            actions: None,
        }),
    );
    let current_exe = std::env::current_exe().unwrap();
    let executable = dir.path().join("runtime-fixture");
    std::fs::hard_link(&current_exe, &executable)
        .or_else(|_| std::fs::copy(&current_exe, &executable).map(|_| ()))
        .unwrap();
    std::fs::write(dir.path().join("operation-fallback-count"), "0").unwrap();
    plugin.manifest.daemon = Some(DaemonConfig {
        enabled: true,
        command: "other-daemon".into(),
        socket: Some("loss.sock".into()),
        port: None,
        extra_ports: vec![],
        inherit_listener: false,
    });
    let resolved = resolve_action(&plugin, "count").unwrap();
    assert!(resolved.runtime_fallback_allowed);
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let request = qol_runtime::local_ipc::read_line(&mut BufReader::new(&stream))
            .unwrap()
            .unwrap();
        let request: qol_runtime::protocol::DaemonRequest = serde_json::from_str(&request).unwrap();
        assert_eq!(request.action, "count");
        drop(stream);
        listener
    });
    let tracker = Arc::new(ProcessTracker::default());
    let result = execution::execute_resolved_action(&tracker, &resolved, &serde_json::Value::Null);
    assert!(
        matches!(result, Err(ActionExecutionError::ActionRejected(message)) if message.contains("outcome unknown"))
    );
    let listener = server.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(tracker.action_processes_snapshot().is_empty());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("operation-fallback-count")).unwrap(),
        "0"
    );
}

#[cfg(unix)]
#[test]
fn operation_fallback_counter_fixture() {
    let path = std::path::Path::new("operation-fallback-count");
    if path.is_file() {
        std::fs::write(path, "1").unwrap();
    }
}

#[cfg(unix)]
#[test]
fn query_reply_loss_never_performs_readiness_recovery_or_query_retry() {
    use std::io::BufReader;
    use std::os::unix::net::UnixListener;
    let dir = TempDir::new_in("/tmp").unwrap();
    let _paths = crate::paths::push_test_path_root(dir.path());
    let socket = crate::dev_generation::daemon_socket_path("query-loss.sock");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let plugin = make_plugin(
        &dir,
        "query",
        None,
        Some(DaemonConfig {
            enabled: true,
            command: "absent".into(),
            socket: Some("query-loss.sock".into()),
            port: None,
            extra_ports: vec![],
            inherit_listener: false,
        }),
    );
    let id = plugin.id.to_string();
    let mut manager = PluginManager::new();
    manager.insert_plugin_for_test(plugin);
    let manager = manager.into_shared();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let request = qol_runtime::local_ipc::read_line(&mut BufReader::new(&stream))
            .unwrap()
            .unwrap();
        let request: qol_runtime::protocol::DaemonRequest = serde_json::from_str(&request).unwrap();
        assert_eq!(request.action, "query");
        drop(stream);
        listener
    });
    let result = dispatch_query_with_input(
        &manager,
        &id,
        "query",
        serde_json::Value::Null,
        Duration::from_millis(100),
    );
    assert!(
        matches!(result, Err(ActionExecutionError::ActionRejected(message)) if message.contains("outcome unknown"))
    );
    let listener = server.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().err().unwrap().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[cfg(unix)]
#[test]
fn a_switch_reads_the_state_and_picks_the_other_side() {
    for (lit, side) in [(true, "lamp_off"), (false, "lamp_on")] {
        let (result, asked) = press_lamp_switch(serde_json::json!({ "lamp": { "lit": lit } }));

        assert_eq!(result.unwrap().as_deref(), Some(side), "lit={lit}");
        assert_eq!(asked, ["status"]);
    }
}

#[cfg(unix)]
#[test]
fn a_switch_runs_nothing_when_the_state_is_unreadable() {
    let (result, asked) = press_lamp_switch(serde_json::json!({ "lamp": { "lit": null } }));

    assert!(
        matches!(&result, Err(ActionExecutionError::SwitchStateUnknown { action_id, .. }) if action_id == "toggle_lamp"),
        "{result:?}"
    );
    assert_eq!(asked, ["status"]);
}

#[cfg(unix)]
fn press_lamp_switch(
    answer: serde_json::Value,
) -> (Result<Option<String>, ActionExecutionError>, Vec<String>) {
    use std::io::{BufReader, Write};
    use std::os::unix::net::UnixListener;
    let dir = TempDir::new_in("/tmp").unwrap();
    let _paths = crate::paths::push_test_path_root(dir.path());
    let socket = crate::dev_generation::daemon_socket_path("switch.sock");
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let mut plugin = make_plugin(
        &dir,
        "unused",
        None,
        Some(DaemonConfig {
            enabled: true,
            command: "absent".into(),
            socket: Some("switch.sock".into()),
            port: None,
            extra_ports: vec![],
            inherit_listener: false,
        }),
    );
    plugin.manifest.actions = toml::from_str(
        r#"
        lamp_on = { label = "Turn lamp on" }
        lamp_off = { label = "Turn lamp off" }

        [toggle_lamp]
        label = "Toggle lamp"
        switch = { on = "lamp_on", off = "lamp_off", query = "status", value = "lamp.lit" }
        "#,
    )
    .unwrap();
    let id = plugin.id.to_string();
    let mut manager = PluginManager::new();
    manager.insert_plugin_for_test(plugin);
    let manager = manager.into_shared();
    let server = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let line = qol_runtime::local_ipc::read_line(&mut BufReader::new(&stream))
                .unwrap()
                .unwrap();
            let request: qol_runtime::protocol::DaemonRequest =
                serde_json::from_str(&line).unwrap();
            if request.action == "stop" {
                break;
            }
            let data = (request.action == "status").then(|| answer.clone());
            asked.push(request.action);
            let reply = qol_runtime::protocol::DaemonResponse::handled(data);
            writeln!(stream, "{}", serde_json::to_string(&reply).unwrap()).unwrap();
        }
        asked
    });
    let result = switched_action(&manager, &id, "toggle_lamp");
    let _ = dispatch_query(&manager, &id, "stop");
    (result, server.join().unwrap())
}
