use super::*;
use proptest::prelude::*;
use qol_platform::Os;

fn manifest_from_toml(toml: &str) -> PluginManifest {
    toml::from_str(toml).unwrap()
}

fn validate_toml(toml: &str) -> anyhow::Result<()> {
    manifest_from_toml(toml).validate()
}

fn base_manifest() -> PluginManifest {
    PluginManifest {
        manifest_version: CURRENT_MANIFEST_VERSION,
        plugin: PluginInfo {
            id: Some("test-plugin".into()),
            uid: None,
            name: "P".to_string(),
            description: "".to_string(),
            version: "0.0.1".to_string(),
            author: None,
            platforms: None,
            icon: None,
        },
        menu: MenuConfig {
            label: "M".to_string(),
            items: Vec::new(),
        },
        daemon: None,
        dependencies: None,
        runtime: None,
        actions: Default::default(),
        capabilities: Capabilities::default(),
        build: BuildInfo::default(),
        traits: None,
        config: ConfigDeclarations::default(),
        shortcuts: Vec::new(),
        launcher: None,
        default_for: Vec::new(),
    }
}

fn valid_basename_strategy() -> impl Strategy<Value = String> {
    proptest::string::string_regex("[a-zA-Z0-9_][a-zA-Z0-9_-]{0,62}").unwrap()
}

mod manifest_rules {
    use super::*;

    #[test]
    fn validate_rejects_unsupported_manifest_version() {
        let toml = r#"
            manifest_version = 999

            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_checks_each_test_platform_name() {
        let cases = [
            ("[]", true),
            (r#"["macos", "windows"]"#, true),
            (r#"["linux"]"#, true),
            (r#"["mac"]"#, false),
            (r#"["macos", "Windows"]"#, false),
        ];
        for (platforms, valid) in cases {
            let toml = format!(
                r#"
                [plugin]
                id = "test-plugin"
                name = "P"
                description = ""
                version = "0.0.1"

                [build]
                test_platforms = {platforms}

                [menu]
                label = "M"
                items = []
            "#
            );
            assert_eq!(validate_toml(&toml).is_ok(), valid, "{platforms}");
        }
    }
}

mod continuous_action_rules {
    use super::*;

    #[test]
    fn validate_accepts_continuous_action_with_socket_daemon() {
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
            command = "runner"

            [daemon]
            enabled = true
            command = "runner"
            socket = "/tmp/test-plugin.sock"

            [action.glide]
            label = "Glide"
            continuous = true
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    #[test]
    fn validate_accepts_while_held_only_on_a_continuous_action() {
        for (flags, valid) in [
            ("continuous = true\nwhile_held = true", true),
            ("while_held = true", false),
        ] {
            let toml = format!(
                "[plugin]\nid = \"test-plugin\"\nname = \"P\"\ndescription = \"\"\nversion = \"0.0.1\"\n\
                 [menu]\nlabel = \"M\"\nitems = []\n[runtime]\ncommand = \"runner\"\n\
                 [daemon]\nenabled = true\ncommand = \"runner\"\nsocket = \"/tmp/test-plugin.sock\"\n\
                 [action.glide]\nlabel = \"Glide\"\n{flags}\n"
            );

            assert_eq!(validate_toml(&toml).is_ok(), valid, "{flags}");
        }
    }

    #[test]
    fn validate_rejects_continuous_action_without_socket_daemon() {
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
            command = "runner"

            [action.glide]
            label = "Glide"
            continuous = true
        "#;

        assert!(validate_toml(toml).is_err());
    }
}

mod command_rules {
    use super::*;

    #[test]
    fn validate_rejects_absolute_runtime_command() {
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
            command = "/bin/sh"
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_rejects_relative_daemon_socket() {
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
            socket = "qol-p.sock"
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_accepts_unix_style_absolute_daemon_socket() {
        let manifest = PluginManifest {
            daemon: Some(DaemonConfig {
                enabled: true,
                command: "qol-pointz".to_string(),
                socket: Some("/tmp/qol-p.sock".to_string()),
                port: None,
                extra_ports: Vec::new(),
                inherit_listener: false,
            }),
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn validate_rejects_script_runtime_command() {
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
            command = "run.sh"
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_accepts_binary_command_names() {
        let manifest = PluginManifest {
            daemon: Some(DaemonConfig {
                enabled: true,
                command: "qol-pointz".to_string(),
                socket: None,
                port: None,
                extra_ports: Vec::new(),
                inherit_listener: false,
            }),
            runtime: Some(RuntimeConfig {
                command: "window_actions_2".to_string(),
                actions: None,
            }),
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        #[test]
        fn valid_action_ids_are_accepted(value in valid_basename_strategy()) {
            prop_assert!(is_valid_action_id(&value));
        }

        #[test]
        fn valid_command_basenames_are_accepted(value in valid_basename_strategy()) {
            prop_assert!(is_valid_command_basename(&value));
        }
    }
}

mod menu_rules {
    use super::*;

    #[test]
    fn validate_rejects_invalid_action_id_in_menu() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = [
                { type = "action", id = "--bad", label = "Run", action = "run" }
            ]
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_rejects_duplicate_action_id_in_menu() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = [
                { type = "action", id = "run", label = "Run", action = "run" },
                { type = "action", id = "run", label = "Run Again", action = "run" }
            ]
        "#;

        assert!(validate_toml(toml).is_err());
    }
}

mod runtime_rules {
    use super::*;

    #[test]
    fn validate_rejects_runtime_capabilities_without_runtime() {
        for capability in ["doctor", "release_host"] {
            let toml = format!(
                r#"
                [plugin]
                id = "test-plugin"
                name = "P"
                description = ""
                version = "0.0.1"

                [menu]
                label = "M"
                items = []

                [capabilities]
                {capability} = true
            "#
            );

            let error = validate_toml(&toml).unwrap_err();

            assert!(
                error.to_string().contains(&format!(
                    "capabilities.{capability} requires a standalone [runtime] command"
                )),
                "{error}"
            );
        }
    }

    #[test]
    fn validate_accepts_doctor_capability_with_runtime() {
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
            command = "plugin-test"

            [capabilities]
            doctor = true
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    #[test]
    fn validate_rejects_invalid_action_id_in_runtime_map() {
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
            actions = { "--bad" = ["show"] }
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_rejects_runtime_actions_missing_menu_action_mapping() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = [
                { type = "action", id = "run", label = "Run", action = "run" },
                { type = "action", id = "settings", label = "Settings", action = "settings" }
            ]

            [runtime]
            command = "launcher"
            actions = { run = ["show"] }
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_accepts_runtime_actions_covering_all_menu_actions() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = [
                { type = "action", id = "run", label = "Run", action = "run" },
                { type = "action", id = "settings", label = "Settings", action = "settings" }
            ]

            [runtime]
            command = "launcher"
            actions = { run = ["show"], settings = ["config"] }
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    #[test]
    fn validate_does_not_require_runtime_mapping_for_checkbox_items() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = [
                { type = "action", id = "record", label = "Record", action = "run" },
                { type = "checkbox", id = "audio-enable", label = "Audio", action = "toggle-config", config_key = "audio.enabled" }
            ]

            [runtime]
            command = "qol-shot"
            actions = { record = ["record"] }
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    #[test]
    fn validate_accepts_action_type_runtime_menu_pair() {
        let manifest = PluginManifest {
            menu: MenuConfig {
                label: "M".to_string(),
                items: vec![MenuItem::Action {
                    id: "run".to_string(),
                    label: "Run".to_string(),
                    action: ActionType::Run,
                    config_key: None,
                }],
            },
            runtime: Some(RuntimeConfig {
                command: "runner".to_string(),
                actions: Some(
                    [("run".to_string(), vec!["exec".to_string()])]
                        .into_iter()
                        .collect(),
                ),
            }),
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn validate_accepts_action_catalog_without_runtime_action_map() {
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

            [action.open]
            label = "Open"
            args = ["open"]

            [action.settings]
            label = "Settings"
            kind = "settings"
            args = ["settings"]
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    #[test]
    fn validate_rejects_runtime_action_map_that_duplicates_catalog_entry() {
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
            actions = { open = ["show"] }

            [action.open]
            label = "Open"
            args = ["open"]
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_rejects_non_catalog_runtime_action_map_when_catalog_is_declared() {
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
            actions = { hidden = ["hidden"] }

            [action.open]
            label = "Open"
            args = ["open"]
        "#;

        assert!(validate_toml(toml).is_err());
    }

    #[test]
    fn validate_rejects_toggle_config_catalog_entry_without_config_key() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [action.audio]
            label = "Audio"
            kind = "toggle-config"
        "#;

        assert!(validate_toml(toml).is_err());
    }
}

mod peer_rules {
    use super::*;

    fn manifest_with_peer(uid: Option<&str>, kind: &str) -> PluginManifest {
        let uid = uid
            .map(|uid| format!("uid = \"{uid}\"\n"))
            .unwrap_or_default();
        let toggle_config = kind == "toggle-config";
        let config_key = if toggle_config {
            "config_key = \"enabled\"\n"
        } else {
            ""
        };
        let args = if toggle_config {
            ""
        } else {
            "args = [\"reconnect\"]\n"
        };
        let source = format!(
            r#"
[plugin]
id = "test-plugin"
{uid}name = "P"
description = ""
version = "0.0.1"

[menu]
label = "M"
items = []

[action.reconnect]
label = "Reconnect"
kind = "{kind}"
{config_key}{args}peer = {{ replay = "idempotent" }}
"#
        );
        manifest_from_toml(&source)
    }

    #[test]
    fn validate_accepts_peer_exposure_on_a_run_action_with_uid() {
        assert!(manifest_with_peer(Some("uid-test"), "run")
            .validate()
            .is_ok());
    }

    #[test]
    fn validate_rejects_peer_exposure_without_a_frozen_uid() {
        let error = manifest_with_peer(None, "run").validate().unwrap_err();
        assert!(error.to_string().contains("frozen [plugin].uid"), "{error}");
    }

    #[test]
    fn validate_rejects_peer_exposure_on_non_run_actions() {
        for kind in ["settings", "toggle-config"] {
            let error = manifest_with_peer(Some("uid-test"), kind)
                .validate()
                .unwrap_err();
            assert!(
                error.to_string().contains("kind is run"),
                "kind {kind}: {error}"
            );
        }
    }
}

mod dependency_rules {
    use super::*;

    #[test]
    fn validate_rejects_invalid_binary_dependency_name() {
        let manifest = PluginManifest {
            dependencies: Some(Dependencies {
                binaries: vec![BinaryDependency {
                    name: "runner.sh".to_string(),
                    repo: "qol-tools/example".to_string(),
                    pattern: "runner-{os}-{arch}".to_string(),
                }],
                system: Vec::new(),
            }),
            ..base_manifest()
        };

        assert!(manifest.validate().is_err());
    }

    #[test]
    fn validate_accepts_binary_dependency_name() {
        let manifest = PluginManifest {
            dependencies: Some(Dependencies {
                binaries: vec![BinaryDependency {
                    name: "runner".to_string(),
                    repo: "qol-tools/example".to_string(),
                    pattern: "runner-{os}-{arch}".to_string(),
                }],
                system: Vec::new(),
            }),
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    fn vhid() -> SystemDependency {
        SystemDependency {
            name: "Karabiner-DriverKit-VirtualHIDDevice".to_string(),
            platforms: vec![Os::Macos.name().to_string()],
            min_version: "8.6.0".to_string(),
            license: "Unlicense".to_string(),
            url: "https://github.com/pqrs-org/Karabiner-DriverKit-VirtualHIDDevice".to_string(),
        }
    }

    fn with_system(system: SystemDependency) -> PluginManifest {
        PluginManifest {
            dependencies: Some(Dependencies {
                binaries: Vec::new(),
                system: vec![system],
            }),
            ..base_manifest()
        }
    }

    #[test]
    fn validate_accepts_a_complete_system_dependency() {
        assert!(with_system(vhid()).validate().is_ok());
    }

    #[test]
    fn validate_rejects_a_system_dependency_with_an_unparseable_min_version() {
        let error = with_system(SystemDependency {
            min_version: "8.6".to_string(),
            ..vhid()
        })
        .validate()
        .unwrap_err();
        assert!(error.to_string().contains("min_version"), "{error}");
    }

    #[test]
    fn validate_rejects_a_system_dependency_with_an_unknown_platform() {
        let error = with_system(SystemDependency {
            platforms: vec!["darwin".to_string()],
            ..vhid()
        })
        .validate()
        .unwrap_err();
        assert!(error.to_string().contains("darwin"), "{error}");
    }

    #[test]
    fn validate_rejects_a_system_dependency_with_blank_fields() {
        for blank in [
            SystemDependency {
                name: " ".to_string(),
                ..vhid()
            },
            SystemDependency {
                license: String::new(),
                ..vhid()
            },
            SystemDependency {
                url: String::new(),
                ..vhid()
            },
            SystemDependency {
                platforms: Vec::new(),
                ..vhid()
            },
        ] {
            assert!(with_system(blank).validate().is_err());
        }
    }

    #[test]
    fn parse_version_reads_three_numeric_parts_only() {
        assert_eq!(parse_version("8.6.0"), Some((8, 6, 0)));
        assert_eq!(parse_version("10.20.30"), Some((10, 20, 30)));
        assert_eq!(parse_version("8.6"), None);
        assert_eq!(parse_version("8.6.0.1"), None);
        assert_eq!(parse_version("8.x.0"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn parse_and_validate_reads_system_dependencies_from_toml() {
        let raw = r#"
[plugin]
id = "qol-example"
uid = "e1bc6f9b-95e0-46c5-951b-6cc5de5c6d87"
name = "Example"
description = "Example"
version = "1.0.0"

[menu]
label = "Example"
items = []

[[dependencies.system]]
name = "Karabiner-DriverKit-VirtualHIDDevice"
platforms = ["macos"]
min_version = "8.6.0"
license = "Unlicense"
url = "https://github.com/pqrs-org/Karabiner-DriverKit-VirtualHIDDevice"
"#;
        let manifest = PluginManifest::parse_and_validate(raw).unwrap();
        let system = &manifest.dependencies.unwrap().system;
        assert_eq!(system, &vec![vhid()]);
    }
}

mod shortcut_rules {
    use super::*;

    #[test]
    fn validate_accepts_shortcut_for_executable_menu_action() {
        let manifest = PluginManifest {
            menu: MenuConfig {
                label: "M".to_string(),
                items: vec![MenuItem::Action {
                    id: "open".to_string(),
                    label: "Open".to_string(),
                    action: ActionType::Run,
                    config_key: None,
                }],
            },
            shortcuts: vec![ShortcutDeclaration {
                id: "open".to_string(),
                name: "Open Plugin".to_string(),
                enabled: true,
                export_to_launcher: true,
                action: "open".to_string(),
                app_window: false,
            }],
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn validate_accepts_shortcut_for_catalog_action() {
        let manifest = PluginManifest {
            actions: [(
                "open".to_string(),
                ActionDeclaration {
                    label: "Open".to_string(),
                    verb: None,
                    thing: None,
                    result: None,
                    kind: ActionType::Run,
                    continuous: false,
                    while_held: false,
                    args: Some(vec!["open".to_string()]),
                    config_key: None,
                    checked: false,
                    picture: None,
                    hotkey: true,
                    switch: None,
                    peer: None,
                    platforms: None,
                },
            )]
            .into_iter()
            .collect(),
            shortcuts: vec![ShortcutDeclaration {
                id: "open".to_string(),
                name: "Open Plugin".to_string(),
                enabled: true,
                export_to_launcher: true,
                action: "open".to_string(),
                app_window: false,
            }],
            ..base_manifest()
        };

        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn validate_rejects_shortcut_for_unknown_action() {
        let manifest = PluginManifest {
            shortcuts: vec![ShortcutDeclaration {
                id: "open".to_string(),
                name: "Open Plugin".to_string(),
                enabled: true,
                export_to_launcher: true,
                action: "missing".to_string(),
                app_window: false,
            }],
            ..base_manifest()
        };

        assert!(manifest.validate().is_err());
    }

    #[test]
    fn validate_rejects_duplicate_shortcut_ids() {
        let manifest = PluginManifest {
            menu: MenuConfig {
                label: "M".to_string(),
                items: vec![MenuItem::Action {
                    id: "open".to_string(),
                    label: "Open".to_string(),
                    action: ActionType::Run,
                    config_key: None,
                }],
            },
            shortcuts: vec![
                ShortcutDeclaration {
                    id: "open".to_string(),
                    name: "Open".to_string(),
                    enabled: true,
                    export_to_launcher: true,
                    action: "open".to_string(),
                    app_window: false,
                },
                ShortcutDeclaration {
                    id: "open".to_string(),
                    name: "Open Again".to_string(),
                    enabled: true,
                    export_to_launcher: true,
                    action: "open".to_string(),
                    app_window: false,
                },
            ],
            ..base_manifest()
        };

        assert!(manifest.validate().is_err());
    }

    #[test]
    fn validate_rejects_two_app_window_shortcuts() {
        let shortcut = |id: &str| ShortcutDeclaration {
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            export_to_launcher: true,
            action: "open".to_string(),
            app_window: true,
        };
        let manifest = PluginManifest {
            menu: MenuConfig {
                label: "M".to_string(),
                items: vec![MenuItem::Action {
                    id: "open".to_string(),
                    label: "Open".to_string(),
                    action: ActionType::Run,
                    config_key: None,
                }],
            },
            shortcuts: vec![shortcut("open"), shortcut("reopen")],
            ..base_manifest()
        };

        let error = manifest.validate().unwrap_err();

        assert!(error.to_string().contains("app_window"), "got: {error}");
    }
}

mod default_for_rules {
    use super::*;

    const HEADER: &str = r#"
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
        args = ["open"]
    "#;

    fn with_default_for(tables: &str) -> String {
        format!("{HEADER}\n{tables}")
    }

    #[test]
    fn accepts_declared_action() {
        let toml = with_default_for(
            r#"
            [[default_for]]
            role = "slot.launcher"
            action = "open"
            "#,
        );

        assert!(validate_toml(&toml).is_ok());
    }

    #[test]
    fn accepts_absent_section() {
        let manifest = manifest_from_toml(HEADER);

        assert!(manifest.default_for.is_empty());
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn rejects_unknown_action() {
        let toml = with_default_for(
            r#"
            [[default_for]]
            role = "slot.launcher"
            action = "missing"
            "#,
        );

        assert!(validate_toml(&toml).is_err());
    }

    #[test]
    fn rejects_duplicate_role() {
        let toml = with_default_for(
            r#"
            [[default_for]]
            role = "slot.launcher"
            action = "open"

            [[default_for]]
            role = "slot.launcher"
            action = "open"
            "#,
        );

        assert!(validate_toml(&toml).is_err());
    }

    #[test]
    fn rejects_empty_role() {
        let toml = with_default_for(
            r#"
            [[default_for]]
            role = "  "
            action = "open"
            "#,
        );

        assert!(validate_toml(&toml).is_err());
    }

    #[test]
    fn accepts_distinct_roles_for_one_action() {
        let toml = with_default_for(
            r#"
            [[default_for]]
            role = "slot.launcher"
            action = "open"

            [[default_for]]
            role = "slot.window_switcher"
            action = "open"
            "#,
        );

        assert!(validate_toml(&toml).is_ok());
    }
}

mod launcher_rules {
    use super::*;

    #[test]
    fn launcher_flow_requires_query() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "flow"
            title = "qol memory"
            prompt = "Ask memory"
        "#;

        let error = validate_toml(toml).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher.query is required for kind = \"flow\""));
    }

    #[test]
    fn launcher_flow_rejects_invalid_query_name() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "flow"
            title = "qol memory"
            query = "Rows"
        "#;

        let error = validate_toml(toml).unwrap_err();

        assert!(error
            .to_string()
            .contains("invalid launcher.query name: Rows"));
    }

    #[test]
    fn launcher_app_rejects_query_and_row_actions() {
        let query_toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "app"
            title = "App"
            query = "rows"
        "#;

        let error = validate_toml(query_toml).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher.query is only valid for kind = \"flow\""));

        let row_actions_toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "app"
            title = "App"

            [[launcher.row_actions]]
            action = "open"
        "#;

        let error = validate_toml(row_actions_toml).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher.row_actions are only valid for kind = \"flow\""));
    }

    #[test]
    fn launcher_row_action_must_be_declared() {
        let toml = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "flow"
            title = "qol memory"
            query = "rows"

            [[launcher.row_actions]]
            action = "missing"
        "#;

        let error = validate_toml(toml).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher.row_actions references undeclared action: missing"));
    }

    #[test]
    fn launcher_flow_parses_and_validates() {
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
            args = ["open"]

            [launcher]
            kind = "flow"
            title = "qol memory"
            prompt = "Ask memory"
            query = "rows"

            [[launcher.row_actions]]
            action = "open"
        "#;

        assert!(validate_toml(toml).is_ok());
    }

    fn flow_toml(extra: &str) -> String {
        format!(
            r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [action.pin]
            label = "Pin"
            args = ["pin"]

            [launcher]
            kind = "flow"
            title = "Clipboard"
            query = "rows"
            {extra}
        "#
        )
    }

    #[test]
    fn launcher_flow_accepts_enter_and_panel() {
        for extra in [
            "enter = \"copy\"\npanel = \"preview\"",
            "enter = \"paste\"\npanel = \"none\"",
            "enter = \"detail\"",
            "enter = \"action:pin\"",
        ] {
            assert!(validate_toml(&flow_toml(extra)).is_ok(), "{extra}");
        }

        let manifest = manifest_from_toml(&flow_toml("enter = \"copy\"\npanel = \"preview\""));
        let launcher = manifest.launcher.unwrap();
        assert_eq!(launcher.enter, Some(crate::launcher_flows::FlowEnter::Copy));
        assert_eq!(
            launcher.panel,
            Some(crate::launcher_flows::FlowPanel::Preview)
        );
    }

    #[test]
    fn launcher_flow_rejects_unknown_enter_and_panel() {
        for extra in [
            "enter = \"open\"",
            "enter = \"action:\"",
            "panel = \"side\"",
        ] {
            assert!(
                toml::from_str::<PluginManifest>(&flow_toml(extra)).is_err(),
                "{extra}"
            );
        }
    }

    #[test]
    fn launcher_enter_action_must_be_declared() {
        let error = validate_toml(&flow_toml("enter = \"action:missing\"")).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher.enter references undeclared action: missing"));
    }

    #[test]
    fn launcher_app_rejects_enter_and_panel() {
        for (extra, message) in [
            (
                "enter = \"copy\"",
                "launcher.enter is only valid for kind = \"flow\"",
            ),
            (
                "panel = \"preview\"",
                "launcher.panel is only valid for kind = \"flow\"",
            ),
        ] {
            let toml = format!(
                r#"
                [plugin]
                id = "test-plugin"
                name = "P"
                description = ""
                version = "0.0.1"

                [menu]
                label = "M"
                items = []

                [launcher]
                kind = "app"
                title = "App"
                {extra}
            "#
            );

            let error = validate_toml(&toml).unwrap_err();

            assert!(error.to_string().contains(message), "{error}");
        }
    }

    fn flow_manifest() -> PluginManifest {
        manifest_from_toml(
            r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "flow"
            title = "qol memory"
            query = "rows"
        "#,
        )
    }

    #[test]
    fn launcher_runtime_rejects_undeclared_query() {
        let manifest = flow_manifest();
        let runtime = qol_config::contract::parse_runtime_spec_str(
            "schema_version = 1\n\n[query.other]\ndescription = \"Other\"\npoll_interval_ms = 1\n",
        )
        .unwrap();

        let error = validate_launcher_runtime(&manifest, Some(&runtime)).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher flow query not declared: rows"));
    }

    #[test]
    fn launcher_runtime_requires_query_input() {
        let manifest = flow_manifest();
        let runtime = qol_config::contract::parse_runtime_spec_str(
            "schema_version = 1\n\n[query.rows]\ndescription = \"Rows\"\npoll_interval_ms = 1\n",
        )
        .unwrap();

        let error = validate_launcher_runtime(&manifest, Some(&runtime)).unwrap_err();

        assert!(error
            .to_string()
            .contains("launcher flow query rows must declare a query input"));
    }

    #[test]
    fn launcher_runtime_accepts_declared_query() {
        let manifest = flow_manifest();
        let runtime = qol_config::contract::parse_runtime_spec_str(
            "schema_version = 1\n\n[query.rows]\ndescription = \"Rows\"\npoll_interval_ms = 1\ninput = { query = \"typed text\" }\n",
        )
        .unwrap();

        assert!(validate_launcher_runtime(&manifest, Some(&runtime)).is_ok());
    }

    #[test]
    fn launcher_detail_names_a_query_and_belongs_to_flows() {
        assert!(validate_toml(&flow_toml("detail = \"detail\"")).is_ok());
        let manifest = manifest_from_toml(&flow_toml("detail = \"detail\""));
        assert_eq!(manifest.launcher.unwrap().detail.as_deref(), Some("detail"));

        let error = validate_toml(&flow_toml("detail = \"Detail!\"")).unwrap_err();
        assert!(error
            .to_string()
            .contains("invalid launcher.detail name: Detail!"));

        let app = r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "M"
            items = []

            [launcher]
            kind = "app"
            title = "App"
            detail = "detail"
        "#;
        let error = validate_toml(app).unwrap_err();
        assert!(error
            .to_string()
            .contains("launcher.detail is only valid for kind = \"flow\""));
    }

    #[test]
    fn launcher_runtime_checks_the_detail_query() {
        let manifest = manifest_from_toml(&flow_toml("detail = \"detail\""));
        let rows = "schema_version = 1\n\n[query.rows]\ndescription = \"Rows\"\npoll_interval_ms = 1\ninput = { query = \"typed text\" }\n";
        let cases = [
            ("", Some("launcher flow detail query not declared: detail")),
            (
                "\n[query.detail]\ndescription = \"Detail\"\npoll_interval_ms = 1\n",
                Some("launcher flow detail query detail must declare an id input"),
            ),
            (
                "\n[query.detail]\ndescription = \"Detail\"\npoll_interval_ms = 1\ninput = { id = \"row id\" }\n",
                None,
            ),
        ];
        for (extra, expected) in cases {
            let runtime =
                qol_config::contract::parse_runtime_spec_str(&format!("{rows}{extra}")).unwrap();

            let result = validate_launcher_runtime(&manifest, Some(&runtime));

            match expected {
                Some(message) => assert!(
                    result.as_ref().unwrap_err().to_string().contains(message),
                    "{result:?}"
                ),
                None => assert!(result.is_ok(), "{result:?}"),
            }
        }
    }
}

mod switch_rules {
    use super::*;

    fn lamp(switch: &str, extra: &str) -> String {
        format!(
            r#"
            [plugin]
            id = "test-plugin"
            name = "P"
            description = ""
            version = "0.0.1"

            [menu]
            label = "P"
            items = []

            [runtime]
            command = "lamp"

            [action.lamp_on]
            label = "Turn lamp on"

            [action.lamp_off]
            label = "Turn lamp off"

            [action.settings]
            label = "Settings"
            kind = "settings"

            [action.other_lamp]
            label = "Toggle other lamp"
            switch = {{ on = "lamp_on", off = "lamp_off" }}

            [action.toggle_lamp]
            label = "Toggle lamp"
            switch = {{ {switch} }}
            {extra}
            "#
        )
    }

    #[test]
    fn a_switch_names_two_other_run_actions() {
        for (switch, extra) in [
            (r#"on = "lamp_on", off = "lamp_off""#, ""),
            (r#"on = "lamp_on", off = "lamp_off""#, r#"args = ["flip"]"#),
            (
                r#"on = "lamp_on", off = "lamp_off", query = "status", value = "lit""#,
                "",
            ),
        ] {
            let result = validate_toml(&lamp(switch, extra));
            assert!(result.is_ok(), "{switch} {extra}: {result:?}");
        }
    }

    #[test]
    fn the_plugin_never_receives_a_switch_the_tray_flips() {
        let sides = r#"on = "lamp_on", off = "lamp_off""#;
        for (switch, received) in [
            (sides.to_owned(), true),
            (
                format!(r#"{sides}, query = "status", value = "lit""#),
                false,
            ),
        ] {
            let manifest = manifest_from_toml(&lamp(&switch, ""));

            let sent = manifest.plugin_actions();

            assert_eq!(
                sent.iter().any(|action| action.id == "toggle_lamp"),
                received
            );
            assert!(sent.iter().any(|action| action.id == "lamp_on"));
            assert!(manifest.executable_action_ids().contains("toggle_lamp"));
        }
    }

    #[test]
    fn a_switch_that_cannot_flip_is_refused() {
        let sides = r#"on = "lamp_on", off = "lamp_off""#;
        let cases = [
            (sides.to_owned(), "continuous = true", "when it runs once"),
            (format!(r#"{sides}, query = "status""#), "", "or neither"),
            (format!(r#"{sides}, value = "lit""#), "", "or neither"),
            (
                format!(r#"{sides}, query = "status", value = "lit""#),
                r#"args = ["flip"]"#,
                "cannot set args",
            ),
            (
                r#"on = "lamp_on", off = "lamp_on""#.to_owned(),
                "",
                "two other actions",
            ),
            (
                r#"on = "lamp_on", off = "toggle_lamp""#.to_owned(),
                "",
                "two other actions",
            ),
            (
                r#"on = "lamp_on", off = "missing""#.to_owned(),
                "",
                "not a run action",
            ),
            (
                r#"on = "lamp_on", off = "settings""#.to_owned(),
                "",
                "not a run action",
            ),
            (
                r#"on = "lamp_on", off = "other_lamp""#.to_owned(),
                "",
                "not a run action",
            ),
        ];
        for (switch, extra, expected) in cases {
            let error = validate_toml(&lamp(&switch, extra)).unwrap_err();
            assert!(
                error.to_string().contains(expected),
                "{switch} {extra}: {error}"
            );
        }
    }

    #[test]
    fn the_other_side_is_read_from_the_named_value() {
        let switch = SwitchDeclaration {
            on: "lamp_on".into(),
            off: "lamp_off".into(),
            query: Some("status".into()),
            value: Some("lamp.lit".into()),
        };
        let cases = [
            (
                serde_json::json!({ "lamp": { "lit": true } }),
                Some("lamp_off"),
            ),
            (
                serde_json::json!({ "lamp": { "lit": false } }),
                Some("lamp_on"),
            ),
            (serde_json::json!({ "lamp": { "lit": null } }), None),
            (serde_json::json!({ "lamp": { "lit": "yes" } }), None),
            (serde_json::json!({ "lit": true }), None),
            (serde_json::Value::Null, None),
        ];
        for (answer, expected) in cases {
            assert_eq!(switch.other_side(&answer), expected, "{answer}");
        }
        let own = SwitchDeclaration {
            query: None,
            value: None,
            ..switch
        };
        assert_eq!(own.other_side(&serde_json::json!({ "lit": true })), None);
    }
}
