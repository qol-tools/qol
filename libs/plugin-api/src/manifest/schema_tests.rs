use super::*;
use qol_platform::Os;
use serde::Deserialize;

fn make_plugin_info(platforms: Option<Vec<&str>>) -> PluginInfo {
    PluginInfo {
        id: Some("test-plugin".into()),
        uid: None,
        name: "Test".to_string(),
        description: "Test".to_string(),
        version: "1.0.0".to_string(),
        author: None,
        platforms: platforms.map(|items| items.into_iter().map(String::from).collect()),
        icon: None,
    }
}

#[test]
fn supports_current_platform_cases() {
    let current_os = std::env::consts::OS;
    let cases: &[(Option<Vec<&str>>, bool)] = &[
        (None, true),
        (Some(vec![]), false),
        (Some(vec![current_os]), true),
        (Some(vec!["not-a-real-os"]), false),
        (Some(vec!["linux", "windows", "macos"]), true),
        (Some(vec!["fake1", "fake2"]), false),
        (Some(vec!["LINUX", "WINDOWS"]), false),
        (Some(vec![" linux"]), false),
        (Some(vec!["linux "]), false),
    ];

    for (platforms, expected) in cases {
        let info = make_plugin_info(platforms.clone());
        assert_eq!(info.supports_current_platform(), *expected);
    }
}

#[test]
fn parse_action_menu_item() {
    let toml = r#"
        type = "action"
        id = "run"
        label = "Run Script"
        action = "run"
    "#;

    let item: MenuItem = toml::from_str(toml).unwrap();
    match item {
        MenuItem::Action {
            id,
            label,
            action,
            config_key,
        } => {
            assert_eq!(id, "run");
            assert_eq!(label, "Run Script");
            assert_eq!(action, ActionType::Run);
            assert!(config_key.is_none());
        }
        _ => panic!("Expected Action"),
    }
}

#[test]
fn parse_checkbox_menu_item() {
    let toml = r#"
        type = "checkbox"
        id = "enabled"
        label = "Enable Feature"
        checked = true
        action = "toggle-config"
        config_key = "feature.enabled"
    "#;

    let item: MenuItem = toml::from_str(toml).unwrap();
    match item {
        MenuItem::Checkbox {
            id,
            label,
            checked,
            action,
            config_key,
        } => {
            assert_eq!(id, "enabled");
            assert_eq!(label, "Enable Feature");
            assert!(checked);
            assert_eq!(action, ActionType::ToggleConfig);
            assert_eq!(config_key, Some("feature.enabled".to_string()));
        }
        _ => panic!("Expected Checkbox"),
    }
}

#[test]
fn parse_separator() {
    let item: MenuItem = toml::from_str(r#"type = "separator""#).unwrap();
    assert!(matches!(item, MenuItem::Separator));
}

#[test]
fn parse_submenu() {
    let toml = r#"
        type = "submenu"
        id = "more"
        label = "More Options"
        items = [
            { type = "action", id = "a", label = "A", action = "run" },
            { type = "separator" },
        ]
    "#;

    let item: MenuItem = toml::from_str(toml).unwrap();
    match item {
        MenuItem::Submenu { id, label, items } => {
            assert_eq!(id, "more");
            assert_eq!(label, "More Options");
            assert_eq!(items.len(), 2);
        }
        _ => panic!("Expected Submenu"),
    }
}

#[test]
fn parse_action_type_cases() {
    let cases = [
        ("run", ActionType::Run),
        ("settings", ActionType::Settings),
        ("toggle-config", ActionType::ToggleConfig),
    ];

    for (input, expected) in cases {
        let toml = format!(r#"action = "{}""#, input);
        #[derive(Deserialize)]
        struct Wrapper {
            action: ActionType,
        }
        let wrapper: Wrapper = toml::from_str(&toml).unwrap();
        assert_eq!(wrapper.action, expected);
    }
}

#[test]
fn parse_action_catalog_entries() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Catalog"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [runtime]
        command = "catalog"

        [action.record]
        label = "Record"
        args = ["record"]
        continuous = true

        [action.settings]
        label = "Settings"
        kind = "settings"
        args = ["settings"]

        [action.audio_enable]
        label = "Enable audio"
        kind = "toggle-config"
        config_key = "audio.enabled"
        checked = true
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(manifest.actions.len(), 3);
    assert_eq!(manifest.actions["record"].kind, ActionType::Run);
    assert!(manifest.actions["record"].continuous);
    assert_eq!(
        manifest.actions["record"].args,
        Some(vec!["record".to_string()])
    );
    assert_eq!(manifest.actions["settings"].kind, ActionType::Settings);
    assert!(!manifest.actions["settings"].continuous);
    assert_eq!(
        manifest.actions["audio_enable"].config_key.as_deref(),
        Some("audio.enabled")
    );
    assert!(manifest.actions["audio_enable"].checked);
}

#[test]
fn parse_action_catalog_peer_exposure() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        uid = "uid-test"
        name = "Catalog"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.reconnect]
        label = "Reconnect"
        peer = { replay = "idempotent" }

        [action.restart]
        label = "Restart"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(
        manifest.actions["reconnect"].peer,
        Some(qol_config::contract::PeerExposure {
            replay: qol_config::contract::PeerReplay::Idempotent,
        })
    );
    assert!(manifest.actions["restart"].peer.is_none());
    manifest
        .validate()
        .expect("peer on a run action with a uid validates");
}

#[test]
fn parse_action_picture_and_default() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Pictures"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.open]
        label = "Open"
        picture = "next-window"

        [action.settings]
        label = "Settings"
        kind = "settings"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(
        manifest.actions["open"].picture.as_deref(),
        Some("next-window")
    );
    assert!(manifest.actions["settings"].picture.is_none());

    let declared = manifest.executable_actions();
    assert_eq!(declared[0].id, "open");
    assert_eq!(declared[0].picture.as_deref(), Some("next-window"));
    assert_eq!(declared[1].id, "settings");
    assert!(declared[1].picture.is_none());
}

#[test]
fn an_on_or_off_side_shows_its_toggles_picture_unless_it_has_its_own() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Pictures"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.mute]
        label = "Mute output"

        [action.next]
        label = "Next output"

        [action.toggle]
        label = "Toggle output mute"
        picture = "speaker-mute"
        switch = { on = "mute", off = "unmute" }

        [action.unmute]
        label = "Unmute output"
        picture = "speaker"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    let pictures: Vec<(String, Option<String>)> = manifest
        .executable_actions()
        .into_iter()
        .map(|action| (action.id, action.picture))
        .collect();
    let expected = [
        ("mute", Some("speaker-mute")),
        ("next", None),
        ("toggle", Some("speaker-mute")),
        ("unmute", Some("speaker")),
    ]
    .map(|(id, picture)| (id.to_string(), picture.map(str::to_string)));
    assert_eq!(pictures, expected);
}

#[test]
fn action_hotkey_defaults_to_true() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Hotkeys"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.volume_up]
        label = "Volume Up"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(manifest.actions["volume_up"].hotkey);

    let declared = manifest.executable_actions();
    assert_eq!(declared.len(), 1);
    assert!(declared[0].hotkey);
    assert!(manifest.hotkey_action_ids().contains("volume_up"));
}

#[test]
fn parse_action_hotkey_false() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Hotkeys"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.outputs]
        label = "List Sound Outputs"
        args = ["outputs"]
        hotkey = false
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(!manifest.actions["outputs"].hotkey);
}

#[test]
fn hotkey_false_action_stays_executable_and_routable() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Hotkeys"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.outputs]
        label = "List Sound Outputs"
        args = ["outputs"]
        hotkey = false

        [action.volume_up]
        label = "Volume Up"
        args = ["up"]
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(manifest.executable_action_ids().contains("outputs"));
    assert_eq!(
        manifest.catalog_runtime_args("outputs"),
        Some(vec!["outputs".to_string()])
    );
    assert_eq!(
        manifest.catalog_runtime_args("volume_up"),
        Some(vec!["up".to_string()])
    );

    let hotkeys = manifest.hotkey_action_ids();
    assert!(!hotkeys.contains("outputs"));
    assert!(hotkeys.contains("volume_up"));
}

#[test]
fn executable_actions_prefer_action_catalog_over_menu_items() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Catalog"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = [
            { type = "action", id = "legacy", label = "Legacy", action = "run" },
            { type = "checkbox", id = "audio", label = "Audio", action = "toggle-config", config_key = "audio.enabled" }
        ]

        [action.open]
        label = "Open"

        [action.settings]
        label = "Settings"
        kind = "settings"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    let actions = manifest.executable_actions();

    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].id, "open");
    assert_eq!(actions[1].id, "settings");
}

#[test]
fn parse_full_manifest() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Test Plugin"
        description = "A test"
        version = "1.2.3"
        author = "Test Author"
        platforms = ["linux", "windows"]
        icon = "bluetooth"

        [menu]
        label = "Test Menu"
        items = [
            { type = "action", id = "run", label = "Run", action = "run" },
        ]

        [daemon]
        enabled = true
        command = "daemon"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(manifest.plugin.name, "Test Plugin");
    assert_eq!(manifest.plugin.version, "1.2.3");
    assert_eq!(manifest.plugin.author, Some("Test Author".to_string()));
    assert_eq!(
        manifest.plugin.platforms,
        Some(vec!["linux".to_string(), "windows".to_string()])
    );
    assert_eq!(manifest.menu.label, "Test Menu");
    assert_eq!(manifest.plugin.icon, Some("bluetooth".to_string()));
    assert_eq!(manifest.menu.items.len(), 1);
    assert!(manifest.daemon.is_some());
    let daemon = manifest.daemon.unwrap();
    assert!(daemon.enabled);
    assert_eq!(daemon.command, "daemon");
    assert!(daemon.socket.is_none());
}

#[test]
fn parse_minimal_manifest() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Minimal"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(manifest.plugin.name, "Minimal");
    assert!(manifest.plugin.author.is_none());
    assert!(manifest.plugin.platforms.is_none());
    assert!(manifest.daemon.is_none());
    assert!(!manifest.capabilities.serial);
    assert!(!manifest.capabilities.doctor);
    assert!(manifest.menu.items.is_empty());
    assert!(manifest.shortcuts.is_empty());
}

#[test]
fn parse_capabilities_section() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Serial Plugin"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [capabilities]
        serial = true
        doctor = true
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(manifest.capabilities.serial);
    assert!(manifest.capabilities.doctor);
}

#[test]
fn parse_headless_capability() {
    let with_headless = r#"
        [plugin]
        id = "test-plugin"
        name = "Headless Plugin"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [capabilities]
        headless = true
    "#;
    let without_headless = r#"
        [plugin]
        id = "test-plugin"
        name = "Desktop Plugin"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [capabilities]
        gpui = true
    "#;

    let manifest: PluginManifest = toml::from_str(with_headless).unwrap();
    assert!(manifest.capabilities.headless);
    assert!(!manifest.capabilities.extras.contains_key("headless"));

    let manifest: PluginManifest = toml::from_str(without_headless).unwrap();
    assert!(!manifest.capabilities.headless);
}

#[test]
fn parse_forward_compat_unknown_capability() {
    // A newer qol-plugin-api may add capabilities (e.g. restore-rule) that the
    // running qol-tray binary does not yet know. Unknown entries must parse
    // into `extras` rather than rejecting the whole manifest, so plugins keep
    // loading across schema gaps.
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "Forward"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [capabilities]
        serial = true

        [capabilities.restore-rule]
        templates = ["terminal-pane"]
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(manifest.capabilities.serial);
    assert!(manifest.capabilities.extras.contains_key("restore-rule"));
}

#[test]
fn parse_shortcut_declarations() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = [
            { type = "action", id = "open", label = "Open", action = "run" }
        ]

        [[shortcuts]]
        id = "open"
        name = "Open Test"
        app_window = true

        [[shortcuts]]
        id = "cleanup"
        name = "Cleanup Test"
        action = "open"
        enabled = false
        export_to_launcher = false
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(manifest.shortcuts.len(), 2);
    assert_eq!(manifest.shortcuts[0].id, "open");
    assert_eq!(manifest.shortcuts[0].name, "Open Test");
    assert_eq!(manifest.shortcuts[0].action, "open");
    assert!(manifest.shortcuts[0].enabled);
    assert!(manifest.shortcuts[0].export_to_launcher);
    assert!(manifest.shortcuts[0].app_window);
    assert_eq!(manifest.shortcuts[1].id, "cleanup");
    assert_eq!(manifest.shortcuts[1].action, "open");
    assert!(!manifest.shortcuts[1].enabled);
    assert!(!manifest.shortcuts[1].export_to_launcher);
    assert!(!manifest.shortcuts[1].app_window);
}

#[test]
fn parse_runtime_config() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [runtime]
        command = "launcher"
        actions = { run = ["show"], settings = ["config"] }
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    let runtime = manifest.runtime.unwrap();
    assert_eq!(runtime.command, "launcher");
    let actions = runtime.actions.unwrap();
    assert_eq!(actions["run"], vec!["show"]);
    assert_eq!(actions["settings"], vec!["config"]);
}

#[test]
fn parse_runtime_without_actions() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [runtime]
        command = "launcher"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    let runtime = manifest.runtime.unwrap();
    assert_eq!(runtime.command, "launcher");
    assert!(runtime.actions.is_none());
}

#[test]
fn parse_daemon_socket_config() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [daemon]
        enabled = true
        command = "daemon"
        socket = "/tmp/qol-p.sock"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    let daemon = manifest.daemon.unwrap();
    assert_eq!(daemon.socket, Some("/tmp/qol-p.sock".to_string()));
}

#[test]
fn manifest_without_runtime_is_none() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert!(manifest.runtime.is_none());
}

#[test]
fn manifest_version_defaults_to_current() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();
    assert_eq!(manifest.manifest_version, CURRENT_MANIFEST_VERSION);
}

#[test]
fn checkbox_defaults_to_unchecked() {
    let toml = r#"
        type = "checkbox"
        id = "x"
        label = "X"
        action = "toggle-config"
    "#;

    let item: MenuItem = toml::from_str(toml).unwrap();
    match item {
        MenuItem::Checkbox { checked, .. } => assert!(!checked),
        _ => panic!("Expected Checkbox"),
    }
}

const TRAITS_MANIFEST_HEAD: &str = r#"
[plugin]
id = "test-plugin"
name = "Traits Plugin"
description = ""
version = "0.0.0"

[menu]
label = "Traits"
items = []
"#;

#[test]
fn parse_manifest_without_traits_yields_none() {
    let manifest: PluginManifest = toml::from_str(TRAITS_MANIFEST_HEAD).unwrap();
    assert!(manifest.traits.is_none());
}

#[test]
fn manifest_without_config_block_has_empty_scope_map() {
    let manifest: PluginManifest = toml::from_str(TRAITS_MANIFEST_HEAD).unwrap();
    assert!(manifest.config.scope.is_empty());
}

#[test]
fn manifest_config_scope_parses_each_variant() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config.scope]
broker_url = "device"
hotkey     = "os"
presets    = "core"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    let cases = [
        ("broker_url", ConfigScope::Device),
        ("hotkey", ConfigScope::Os),
        ("presets", ConfigScope::Core),
    ];
    for (field, expected) in cases {
        assert_eq!(manifest.config.scope_for(field), expected, "field {field}");
    }
}

#[test]
fn config_scope_for_unlisted_field_returns_core_by_default() {
    let manifest: PluginManifest = toml::from_str(TRAITS_MANIFEST_HEAD).unwrap();
    assert_eq!(manifest.config.scope_for("anything"), ConfigScope::Core);
}

#[test]
fn the_title_bar_switch_stays_on_this_machine_unless_a_scope_names_it() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config]
default_scope = "device"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    assert_eq!(manifest.config.scope_for("title_bar"), ConfigScope::Os);
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config.scope]
title_bar = "core"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    assert_eq!(manifest.config.scope_for("title_bar"), ConfigScope::Core);
}

#[test]
fn manifest_rejects_unknown_config_scope_value() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config.scope]
broker_url = "global"
"#
    );
    assert!(toml::from_str::<PluginManifest>(&toml).is_err());
}

#[test]
fn manifest_accepts_legacy_any_string_as_alias_for_core() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config.scope]
presets = "any"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    assert_eq!(
        manifest.config.scope_for("presets"),
        ConfigScope::Core,
        "legacy `any` value must keep parsing as Core so old in-tree manifests do not regress"
    );
}

#[test]
fn manifest_default_scope_applies_to_fields_without_individual_declaration() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config]
default_scope = "os"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    assert_eq!(
        manifest.config.scope_for("any_unlisted_field"),
        ConfigScope::Os,
        "plugin-level default_scope is the fallback when a field is not in [config.scope]"
    );
}

#[test]
fn manifest_per_field_scope_overrides_default_scope() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[config]
default_scope = "os"

[config.scope]
broker_url = "device"
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    assert_eq!(
        manifest.config.scope_for("broker_url"),
        ConfigScope::Device,
        "explicit per-field scope must win over plugin-level default_scope"
    );
    assert_eq!(
        manifest.config.scope_for("other_field"),
        ConfigScope::Os,
        "other fields still fall through to the default_scope"
    );
}

#[test]
fn manifest_default_scope_parses_each_variant() {
    for (raw, expected) in [
        ("core", ConfigScope::Core),
        ("os", ConfigScope::Os),
        ("device", ConfigScope::Device),
        ("any", ConfigScope::Core),
    ] {
        let toml = format!(
            r#"{TRAITS_MANIFEST_HEAD}
[config]
default_scope = "{raw}"
"#
        );
        let manifest: PluginManifest = toml::from_str(&toml).unwrap();
        assert_eq!(
            manifest.config.scope_for("unspecified"),
            expected,
            "default_scope = {raw:?} must apply to unspecified fields"
        );
    }
}

#[test]
fn manifest_without_default_scope_falls_through_to_core() {
    let manifest: PluginManifest = toml::from_str(TRAITS_MANIFEST_HEAD).unwrap();
    assert!(
        manifest.config.default_scope.is_none(),
        "default_scope is None when not declared, not Some(Core); keeps the field optional in TOML"
    );
    assert_eq!(manifest.config.scope_for("x"), ConfigScope::Core);
}

#[test]
fn parse_manifest_traits_preserves_kebab_and_snake_keys() {
    let toml = format!(
        r#"{TRAITS_MANIFEST_HEAD}
[traits]
confined = {{}}

[traits.peripheral-preview]
neighbors = 2

[traits.atmosphere]
preset = "spacecraft"

[traits.future_trait]
value = 1
"#
    );
    let manifest: PluginManifest = toml::from_str(&toml).unwrap();
    let traits = manifest.traits.expect("traits should parse");
    assert_eq!(
        traits,
        serde_json::json!({
            "confined": {},
            "peripheral-preview": { "neighbors": 2 },
            "atmosphere": { "preset": "spacecraft" },
            "future_trait": { "value": 1 },
        })
    );
}

#[test]
fn parse_default_for_declarations() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [[default_for]]
        role = "slot.screenshot"
        action = "screenshot"

        [[default_for]]
        role = "folder.open"
        action = "open"
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();

    assert_eq!(
        manifest.default_for,
        vec![
            DefaultFor {
                role: "slot.screenshot".to_string(),
                action: "screenshot".to_string(),
            },
            DefaultFor {
                role: "folder.open".to_string(),
                action: "open".to_string(),
            },
        ]
    );
}

#[test]
fn default_for_defaults_to_empty() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []
    "#;

    let manifest: PluginManifest = toml::from_str(toml).unwrap();

    assert!(manifest.default_for.is_empty());
}

#[test]
fn the_launcher_lists_what_a_key_can_run_once() {
    let toml = r#"
        [plugin]
        id = "test-plugin"
        name = "P"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.open]
        label = "Open"

        [action.lock]
        label = "Lock screen"

        [action.volume-up]
        label = "Volume up"
        continuous = true

        [action.glide-left]
        label = "Glide left"
        continuous = true
        while_held = true

        [action.capture]
        label = "Capture"
        hotkey = false

        [action.settings]
        label = "Settings"
        kind = "settings"

        [action.audio]
        label = "Audio"
        kind = "toggle-config"
        config_key = "audio"
    "#;
    let flow = r#"
        [launcher]
        kind = "flow"
        title = "p"
        query = "rows"
    "#;
    let shortcut = |rest: &str| format!("[[shortcuts]]\nid = \"s\"\nname = \"S\"\n{rest}\n");
    let cases = [
        (String::new(), vec!["open", "lock", "volume-up"]),
        (shortcut(""), vec!["lock", "volume-up"]),
        (
            shortcut("export_to_launcher = false"),
            vec!["open", "lock", "volume-up"],
        ),
        (
            shortcut("enabled = false"),
            vec!["open", "lock", "volume-up"],
        ),
        (shortcut("action = \"lock\""), vec!["open", "volume-up"]),
        (flow.to_string(), vec!["lock", "volume-up"]),
    ];
    for (extra, expected) in cases {
        let manifest: PluginManifest = toml::from_str(&format!("{toml}\n{extra}")).unwrap();
        let listed: Vec<String> = manifest
            .launcher_actions()
            .into_iter()
            .map(|action| action.id)
            .collect();
        assert_eq!(listed, expected, "{extra}");
    }
}

fn lamp(on: &str, off: &str, flip: &str) -> PluginManifest {
    toml::from_str(&format!(
        r#"
        [plugin]
        id = "test-plugin"
        name = "Lamp"
        description = ""
        version = "0.0.1"

        [menu]
        label = "M"
        items = []

        [action.lit]
        label = "Turn lamp on"
        {on}

        [action.dark]
        label = "Turn lamp off"
        {off}

        [action.flip]
        label = "Toggle lamp"
        switch = {{ on = "lit", off = "dark" }}
        {flip}

        [action.next]
        label = "Next lamp"
    "#
    ))
    .unwrap()
}

fn running_where(wanted: impl Fn(Os) -> bool) -> String {
    let names: Vec<_> = Os::ALL
        .into_iter()
        .filter(|os| wanted(*os))
        .map(Os::name)
        .collect();
    format!("platforms = {names:?}")
}

#[test]
fn an_action_is_offered_only_where_it_runs() {
    let here = running_where(|os| Some(os) == Os::current());
    let elsewhere = running_where(|os| Some(os) != Os::current());
    for (platforms, offered, kept) in [
        (String::new(), vec!["dark", "flip", "lit", "next"], vec![]),
        (here, vec!["dark", "flip", "lit", "next"], vec![]),
        (elsewhere, vec!["next"], vec!["lit", "dark", "flip"]),
    ] {
        let manifest = lamp(&platforms, &platforms, &platforms);
        manifest.validate().unwrap();
        for ids in [
            manifest.executable_action_ids(),
            manifest.hotkey_action_ids(),
        ] {
            assert_eq!(ids.into_iter().collect::<Vec<_>>(), offered, "{platforms}");
        }
        let elsewhere: Vec<_> = manifest
            .elsewhere_actions()
            .into_iter()
            .map(|action| action.id)
            .collect();
        assert_eq!(elsewhere, kept, "{platforms}");
    }
}

#[test]
fn an_action_names_real_systems_and_a_switch_shares_them_with_its_sides() {
    let here = running_where(|os| Some(os) == Os::current());
    for (on, off, flip, fault) in [
        ("platforms = []", "", "", "must name at least one platform"),
        (
            "platforms = [\"lamp\"]",
            "",
            "",
            "names the unknown platform \"lamp\"",
        ),
        (&here, &here, "", "must run on the same systems"),
        (&here, "", &here, "must run on the same systems"),
    ] {
        let error = lamp(on, off, flip).validate().unwrap_err().to_string();
        assert!(error.contains(fault), "{error}");
    }
}
