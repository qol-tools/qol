use std::process::ExitCode;

fn main() -> ExitCode {
    qol_log::init_stderr();
    let args: Vec<String> = std::env::args().skip(1).collect();

    if qol_image_viewer::app::should_run_daemon(&args) {
        qol_runtime::probe!(
            "IMAGE_VIEWER_ENTRY",
            "mode=daemon args={} socket_env={}",
            args.len(),
            qol_plugin_daemon::daemon::handed_socket().is_ok()
        );
        qol_image_viewer::app::run();
        return ExitCode::SUCCESS;
    }

    qol_runtime::probe!(
        "IMAGE_VIEWER_ENTRY",
        "mode=cli args={} socket_env={}",
        args.len(),
        qol_plugin_daemon::daemon::handed_socket().is_ok()
    );
    qol_image_viewer::cli::exit_code(args)
}

#[cfg(test)]
mod tests {
    use qol_plugin_api::manifest::PluginManifest;

    qol_plugin_api::assert_plugin_toml_valid!();

    #[test]
    fn live_image_viewer_manifest_declares_the_headless_contract() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        assert!(manifest.capabilities.doctor);
        assert_eq!(
            manifest.catalog_runtime_args("settings"),
            Some(vec!["settings".to_string()]),
            "the settings action runs the settings command"
        );
    }

    #[test]
    fn the_open_action_is_declared_but_stays_off_the_hotkey_list() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        assert_eq!(
            manifest.catalog_runtime_args(qol_conventions::image_viewer::VIEW_ACTION),
            Some(vec!["view".to_string()])
        );
        assert!(!manifest
            .hotkey_action_ids()
            .contains(qol_conventions::image_viewer::VIEW_ACTION));
    }

    #[test]
    fn the_daemon_is_the_runtime_binary_on_the_inherited_listener() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        let daemon = manifest.daemon.expect("daemon section");
        assert!(daemon.enabled);
        assert!(daemon.inherit_listener);
        let runtime = manifest.runtime.expect("runtime section");
        assert_eq!(daemon.command, runtime.command);
    }
}
