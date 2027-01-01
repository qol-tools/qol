use crate::oci::sha256_digest;
use qol_platform::Os;
use qol_plugin_index::{asset_name, AssetArch, Blob};
use std::collections::{BTreeMap, BTreeSet};

pub const FONT_LICENSE_ASSET: &str = "IBM-Plex-OFL.txt";
pub const FONT_LICENSE_SOURCE: &str = "libs/gpui/assets/fonts/OFL.txt";

pub fn declared_platforms(plugin_toml: &str) -> BTreeSet<Os> {
    let Ok(manifest) = toml::from_str::<toml::Table>(plugin_toml) else {
        return BTreeSet::new();
    };
    let platforms = manifest
        .get("plugin")
        .and_then(|plugin| plugin.get("platforms"));
    match platforms {
        None => BTreeSet::from([Os::Linux]),
        Some(platforms) => platforms
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|os| os.as_str().and_then(Os::from_name))
            .collect(),
    }
}

pub fn own_machine_assets(
    plugin_toml: &str,
    assets: &BTreeMap<String, Blob>,
    source_license: Option<&[u8]>,
) -> BTreeSet<String> {
    let Ok(manifest) = toml::from_str::<toml::Table>(plugin_toml) else {
        return BTreeSet::new();
    };
    if !declared_platforms(plugin_toml).contains(&Os::Linux) {
        return BTreeSet::new();
    }
    let patterns: Vec<&str> = manifest
        .get("dependencies")
        .and_then(|dependencies| dependencies.get("binaries"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|binary| binary.get("pattern")?.as_str())
        .collect();
    let names = |os: Os| -> BTreeSet<String> {
        patterns
            .iter()
            .flat_map(|pattern| AssetArch::ALL.map(|arch| asset_name(pattern, os, arch)))
            .collect()
    };
    let elsewhere: BTreeSet<String> = Os::ALL
        .into_iter()
        .filter(|os| *os != Os::Linux)
        .flat_map(names)
        .collect();
    let mut own: BTreeSet<String> = names(Os::Linux).difference(&elsewhere).cloned().collect();
    let license_is_the_source = assets
        .get(FONT_LICENSE_ASSET)
        .zip(source_license)
        .is_some_and(|(blob, source)| blob.digest == sha256_digest(source));
    if license_is_the_source {
        own.insert(FONT_LICENSE_ASSET.to_string());
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_declared_linux_file_may_come_from_the_own_machine() {
        let binaries =
            "[[dependencies.binaries]]\nname = \"qol-shot\"\npattern = \"qol-shot-{os}-{arch}\"\n";
        let ambiguous =
            "[[dependencies.binaries]]\nname = \"qol-shot\"\npattern = \"qol-shot-{arch}\"\n";
        let linux: &[&str] = &["qol-shot-linux-aarch64", "qol-shot-linux-x86_64"];
        let every = "[plugin]\nplatforms = [\"linux\", \"macos\", \"windows\"]\n";
        let elsewhere = "[plugin]\nplatforms = [\"macos\", \"windows\"]\n";
        let cases: &[(&str, String, &[&str])] = &[
            ("every platform", format!("{every}{binaries}"), linux),
            ("no list", format!("[plugin]\n{binaries}"), linux),
            ("no linux", format!("{elsewhere}{binaries}"), &[]),
            ("no os in the name", format!("{every}{ambiguous}"), &[]),
            ("no binaries", every.to_string(), &[]),
            ("unreadable", "not toml [".to_string(), &[]),
        ];
        for (case, plugin_toml, expected) in cases {
            let names = own_machine_assets(plugin_toml, &BTreeMap::new(), None);
            assert_eq!(names.iter().collect::<Vec<_>>(), *expected, "{case}");
        }
    }

    #[test]
    fn the_font_license_may_come_from_the_own_machine_only_as_the_source_has_it() {
        let linux = "[plugin]\nplatforms = [\"linux\"]\n";
        let elsewhere = "[plugin]\nplatforms = [\"macos\"]\n";
        let license = Blob {
            digest: sha256_digest(b"license"),
            size: 7,
        };
        let assets = BTreeMap::from([(FONT_LICENSE_ASSET.to_string(), license)]);
        let source: &[u8] = b"license";
        let other: &[u8] = b"edited";
        let cases: &[(&str, &str, Option<&[u8]>, bool)] = &[
            ("same text", linux, Some(source), true),
            ("other text", linux, Some(other), false),
            ("no file in the source", linux, None, false),
            ("no linux", elsewhere, Some(source), false),
        ];
        for (case, plugin_toml, source_license, expected) in cases {
            let names = own_machine_assets(plugin_toml, &assets, *source_license);
            assert_eq!(names.contains(FONT_LICENSE_ASSET), *expected, "{case}");
        }
    }
}
