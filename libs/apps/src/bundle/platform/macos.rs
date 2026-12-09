use std::path::{Path, PathBuf};
use std::process::Command;

use crate::bundle::BundleFacts;
use crate::AppRoot;

use super::BundlePlatform;

const LAUNCHER_ROOT_DEPTH: usize = 2;

pub(super) struct Platform;

impl BundlePlatform for Platform {
    fn cache_dir(&self) -> Option<PathBuf> {
        std::env::var("HOME")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(|home| PathBuf::from(format!("{home}/Library/Caches")))
    }

    fn launcher_roots(&self) -> Vec<AppRoot> {
        let home = std::env::var("HOME").unwrap_or_default();
        let mut roots = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Library/CoreServices"),
            PathBuf::from("/System/Library/CoreServices/Applications"),
            PathBuf::from("/System/Library/PreferencePanes"),
        ];
        if !home.is_empty() {
            roots.push(PathBuf::from(format!("{home}/Applications")));
        }
        roots
            .into_iter()
            .map(|path| AppRoot {
                path,
                max_depth: LAUNCHER_ROOT_DEPTH,
            })
            .filter(|root| root.path.is_dir())
            .collect()
    }

    fn bundle_facts(&self, app_path: &Path) -> BundleFacts {
        let Ok(value) = plist::Value::from_file(app_path.join("Contents/Info.plist")) else {
            return BundleFacts::default();
        };
        let Some(dictionary) = value.as_dictionary() else {
            return BundleFacts::default();
        };
        let string = |key: &str| {
            dictionary
                .get(key)
                .and_then(|value| value.as_string())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        BundleFacts {
            identifier: string("CFBundleIdentifier"),
            name: string("CFBundleName"),
            display_name: string("CFBundleDisplayName"),
            version: string("CFBundleShortVersionString").or_else(|| string("CFBundleVersion")),
            executable: string("CFBundleExecutable"),
            category: string("LSApplicationCategoryType"),
            copyright: string("NSHumanReadableCopyright"),
            launcher_icon: string(crate::bundle::LAUNCHER_ICON_KEY),
        }
    }

    fn spotlight_app_paths(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        let mut command = Command::new("/usr/bin/mdfind");
        for root in roots {
            command.arg("-onlyin").arg(root);
        }
        command.arg("kMDItemContentType == 'com.apple.application-bundle'");
        let Ok(output) = command.output() else {
            return Vec::new();
        };
        if !output.status.success() {
            return Vec::new();
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(PathBuf::from)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_facts_read_the_info_plist() {
        let temp = tempfile::tempdir().unwrap();
        let bundle = temp.path().join("Foo.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(
            bundle.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.acme.foo</string>
<key>CFBundleName</key><string>Foo</string>
<key>CFBundleDisplayName</key><string>Foo Studio</string>
<key>CFBundleShortVersionString</key><string>2.1</string>
<key>CFBundleVersion</key><string>2100</string>
<key>CFBundleExecutable</key><string>foo</string>
<key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
<key>NSHumanReadableCopyright</key><string> </string>
<key>QoLLauncherIcon</key><string>/data/launcher-icons/link.svg</string>
</dict></plist>"#,
        )
        .unwrap();

        assert_eq!(
            Platform.bundle_facts(&bundle),
            BundleFacts {
                identifier: Some("com.acme.foo".to_string()),
                name: Some("Foo".to_string()),
                display_name: Some("Foo Studio".to_string()),
                version: Some("2.1".to_string()),
                executable: Some("foo".to_string()),
                category: Some("public.app-category.developer-tools".to_string()),
                copyright: None,
                launcher_icon: Some("/data/launcher-icons/link.svg".to_string()),
            }
        );
        assert_eq!(
            Platform.bundle_facts(&temp.path().join("Missing.app")),
            BundleFacts::default()
        );
    }
}
