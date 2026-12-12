use std::ffi::OsString;
use std::process::ExitCode;

fn main() -> ExitCode {
    qol_log::init_stderr();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() && qol_plugin_daemon::daemon::launched_as_daemon(&[]) {
        return qol_screenshare::app::run();
    }
    qol_screenshare::cli::exit_code(args)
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
            Some("qol-screenshare")
        );
    }

    #[test]
    fn the_manifest_declares_the_resident_daemon() {
        let manifest = manifest();
        let daemon = manifest.daemon.as_ref().expect("daemon must be declared");
        assert!(daemon.enabled);
        assert_eq!(daemon.command, "qol-screenshare");
        assert_eq!(daemon.socket.as_deref(), Some("/tmp/qol-screenshare.sock"));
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
