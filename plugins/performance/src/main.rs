use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    qol_log::init_stderr();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() && qol_plugin_daemon::daemon::launched_as_daemon(&[]) {
        return qol_performance::app::run();
    }
    qol_performance::cli::exit_code(args)
}

#[cfg(test)]
mod tests {
    use qol_plugin_api::manifest::PluginManifest;

    qol_plugin_api::assert_plugin_toml_valid!();

    fn manifest() -> PluginManifest {
        PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid")
    }

    #[test]
    fn the_manifest_declares_the_headless_contract() {
        let manifest = manifest();
        assert!(manifest.capabilities.doctor);
        assert_eq!(
            manifest
                .runtime
                .as_ref()
                .map(|runtime| runtime.command.as_str()),
            Some("qol-performance")
        );
    }

    #[test]
    fn the_manifest_declares_the_resident_daemon() {
        let manifest = manifest();
        let daemon = manifest.daemon.as_ref().expect("daemon must be declared");
        assert!(daemon.enabled);
        assert_eq!(daemon.command, "qol-performance");
        assert_eq!(daemon.socket.as_deref(), Some("/tmp/qol-performance.sock"));
    }

    #[test]
    fn the_manifest_offers_the_settings_action() {
        let manifest = manifest();
        assert!(manifest
            .executable_actions()
            .iter()
            .any(|action| action.id == "settings"));
    }

    #[test]
    fn every_action_the_daemon_takes_is_in_the_manifest_catalog() {
        let catalog = manifest().executable_action_ids();
        let runtime = include_str!("../qol-runtime.toml");
        let declared: Vec<&str> = runtime
            .lines()
            .filter_map(|line| line.strip_prefix("[action."))
            .filter_map(|rest| rest.strip_suffix(']'))
            .collect();
        assert!(!declared.is_empty());
        for action in declared {
            assert!(catalog.contains(action), "action: {action}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_settings_contract_validates_with_its_runtime() {
        let config =
            qol_config::contract::parse_spec("qol-config.toml").expect("qol-config.toml invalid");
        let runtime = qol_config::contract::parse_runtime_spec("qol-runtime.toml")
            .expect("qol-runtime.toml invalid");

        qol_config::contract::validate_contracts(&config, Some(&runtime))
            .expect("qol-config.toml and qol-runtime.toml must validate together");

        let apps = config.field("apps").expect("the apps list must exist");
        assert_eq!(apps.query.as_deref(), Some("apps"));
        let rows: Vec<(&str, Option<&str>)> = apps
            .row_actions
            .iter()
            .map(|action| (action.action.as_str(), action.when.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                ("turn_on", Some("can_turn_on")),
                ("turn_off", Some("can_turn_off"))
            ]
        );
        for action in &apps.row_actions {
            let input = action.input.as_ref().expect("a row action carries its app");
            assert_eq!(input.get("app").map(String::as_str), Some("{id}"));
        }
        assert!(config.field("offer_faster_paths").is_some());
        let mut actions: Vec<&str> = runtime.actions.keys().map(String::as_str).collect();
        actions.sort_unstable();
        assert_eq!(
            actions,
            ["confirm_turn_on", "open_settings", "turn_off", "turn_on"]
        );
        assert!(runtime.queries.contains_key("apps"));
    }

    #[test]
    fn the_manifest_ships_on_linux_and_tests_everywhere() {
        let manifest = manifest();
        assert_eq!(
            manifest.plugin.platforms,
            Some(vec![qol_platform::Os::Linux.name().to_string()])
        );
        assert_eq!(
            manifest.build.test_platforms,
            vec![
                qol_platform::Os::Macos.name().to_string(),
                qol_platform::Os::Windows.name().to_string()
            ]
        );
    }
}
