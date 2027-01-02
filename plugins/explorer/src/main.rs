use std::process::ExitCode;

use qol_explorer::app::{self, Launch};
use qol_explorer::cli;

fn main() -> ExitCode {
    qol_log::init_stderr();
    if let Some(exit_code) = qol_clipboard_owner::run_holder() {
        return exit_code;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match app::launch(&args) {
        Launch::Dispatcher => {
            app::dispatch();
            ExitCode::SUCCESS
        }
        Launch::Resident => cli::resident(),
        Launch::Cli => cli::exit_code(args),
    }
}

#[cfg(test)]
mod tests {
    use qol_plugin_api::manifest::PluginManifest;

    qol_plugin_api::assert_plugin_toml_valid!();

    #[test]
    fn live_manifest_declares_the_headless_contract() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        assert!(manifest.capabilities.doctor);
        assert_eq!(
            manifest.catalog_runtime_args("open"),
            Some(vec!["open".to_string()])
        );
    }

    #[test]
    fn the_daemon_is_the_runtime_binary_on_the_inherited_listener_and_takes_theme_changes() {
        let manifest =
            PluginManifest::load_and_validate("plugin.toml").expect("plugin.toml invalid");
        let daemon = manifest
            .daemon
            .expect("Explorer declares its dispatcher daemon");
        let runtime = manifest
            .runtime
            .expect("Explorer declares its runtime command");
        assert!(daemon.enabled);
        assert!(daemon.inherit_listener);
        assert_eq!(daemon.command, runtime.command);
        assert!(manifest.capabilities.gpui);
    }
}
