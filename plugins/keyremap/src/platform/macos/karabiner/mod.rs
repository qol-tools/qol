pub(crate) mod backend;
pub(crate) mod canary;
pub(crate) mod compile;
pub(crate) mod document;
pub(crate) mod hotkeys;
mod key_codes;
pub(crate) mod service;
pub(crate) mod store;
pub(crate) mod system_modifier_keys;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

const CLI_NAME: &str = "karabiner_cli";
const CLI_PATHS: [&str; 2] = [
    "/Applications/Karabiner-Elements.app/Contents/Helpers/karabiner_cli",
    "/Library/Application Support/org.pqrs/Karabiner-Elements/bin/karabiner_cli",
];
const CLI_SEARCH_DEPTH: usize = 5;

pub(crate) fn cli_path() -> Option<PathBuf> {
    cli_path_beside(service::core_service_pid())
}

pub(crate) fn cli_path_beside(core_pid: Option<u32>) -> Option<PathBuf> {
    let core_image = core_pid.and_then(|pid| qol_process::process_image_path(pid).ok());
    find_cli(core_image.as_deref(), |path| path.is_file())
}

pub(crate) fn cli_places() -> String {
    format!(
        "beside the running Karabiner-Core-Service, {}",
        CLI_PATHS.join(", ")
    )
}

fn find_cli(core_image: Option<&Path>, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let beside = core_image
        .into_iter()
        .flat_map(|image| image.ancestors().skip(1).take(CLI_SEARCH_DEPTH))
        .flat_map(|dir| [dir.join(CLI_NAME), dir.join("bin").join(CLI_NAME)]);
    beside
        .chain(CLI_PATHS.iter().map(PathBuf::from))
        .find(|path| exists(path))
}

pub(crate) fn report(compiled: &compile::Compiled) -> Value {
    json!({
        "complex_modifications_rule": compiled.rule,
        "simple_modifications": compiled.simple_modifications,
        "system_modifier_keys": compiled.device_modifications,
        "not_compiled": compiled
            .gaps
            .iter()
            .map(|gap| json!({ "rule": gap.rule, "reason": gap.reason }))
            .collect::<Vec<_>>(),
    })
}

pub(crate) fn sync_summary(
    synced: &document::Synced,
    compiled: &compile::Compiled,
    path: &Path,
) -> String {
    let path = path.display();
    let profile = &synced.profile;
    let count = compiled.rule["manipulators"].as_array().map_or(0, Vec::len);
    let mut lines = vec![if synced.changed {
        format!("Wrote {count} Key Remap rules to the \"{profile}\" profile in {path}.")
    } else {
        format!(
            "{path} already has the current {count} Key Remap rules in the \"{profile}\" profile."
        )
    }];
    lines.push(format!(
        "They stay off until Key Remap sets {}; to try them now run: '{}' --set-variables '{{\"{}\":1}}'",
        compile::ACTIVE_VARIABLE,
        cli_path()
            .unwrap_or_else(|| PathBuf::from(CLI_PATHS[0]))
            .display(),
        compile::ACTIVE_VARIABLE
    ));
    let carried: usize = synced
        .sidecar
        .device_modifications
        .iter()
        .map(|device| device.simple_modifications.len())
        .sum();
    if carried > 0 {
        lines.push(format!(
            "Carried {carried} System Settings modifier key change(s) to the same keyboards in Karabiner-Elements."
        ));
    }
    if synced.edited_by_hand {
        lines.push(
            "The Key Remap block had been edited in Karabiner-Elements; it was replaced."
                .to_string(),
        );
    }
    for key in &synced.conflicts {
        lines.push(format!(
            "karabiner.json already changes {key}, so Key Remap's modifier key change for {key} is not applied."
        ));
    }
    for gap in &compiled.gaps {
        lines.push(format!("Not compiled: {}: {}", gap.rule, gap.reason));
    }
    lines.join("\n") + "\n"
}

pub(crate) fn remove_summary(removed: &document::Removed, path: &Path) -> String {
    let path = path.display();
    let mut text = if removed.changed {
        format!("Removed Key Remap's rules from {path}.\n")
    } else {
        format!("{path} has no Key Remap rules.\n")
    };
    if removed.untracked {
        text.push_str("Key Remap has no record of the modifier key changes it wrote, so remove any left in simple_modifications in Karabiner-Elements.\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE_17: &str = "/Applications/Karabiner-Elements.app/Contents/Helpers/Karabiner-Core-Service.app/Contents/MacOS/Karabiner-Core-Service";
    const CORE_16: &str = "/Library/Application Support/org.pqrs/Karabiner-Elements/Karabiner-Core-Service.app/Contents/MacOS/Karabiner-Core-Service";

    #[test]
    fn karabiner_cli_is_found_beside_the_running_core_service_before_known_paths() {
        let cases: [(Option<&str>, &[&str], Option<&str>); 6] = [
            (Some(CORE_17), &[CLI_PATHS[0], CLI_PATHS[1]], Some(CLI_PATHS[0])),
            (Some(CORE_16), &[CLI_PATHS[0], CLI_PATHS[1]], Some(CLI_PATHS[1])),
            (
                Some("/Applications/Karabiner-Elements.app/Contents/Tools/Karabiner-Core-Service.app/Contents/MacOS/Karabiner-Core-Service"),
                &["/Applications/Karabiner-Elements.app/Contents/Tools/karabiner_cli", CLI_PATHS[0]],
                Some("/Applications/Karabiner-Elements.app/Contents/Tools/karabiner_cli"),
            ),
            (None, &[CLI_PATHS[1]], Some(CLI_PATHS[1])),
            (Some(CORE_17), &[CLI_PATHS[1]], Some(CLI_PATHS[1])),
            (Some(CORE_17), &[], None),
        ];
        for (core, present, expected) in cases {
            let found = find_cli(core.map(Path::new), |path| {
                present.iter().any(|candidate| Path::new(candidate) == path)
            });
            assert_eq!(found, expected.map(PathBuf::from), "{core:?} {present:?}");
        }
    }
}
