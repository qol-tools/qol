use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{AppEntry, AppRoot};

pub const LAUNCHER_ICON_KEY: &str = "QoLLauncherIcon";

const EXCLUDED_LAUNCHERS: &[&str] = &["Spotlight", "Launchpad"];

mod platform;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstalledApp {
    pub name: String,
    pub bundle_id: Option<String>,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundleFacts {
    pub identifier: Option<String>,
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub version: Option<String>,
    pub executable: Option<String>,
    pub category: Option<String>,
    pub copyright: Option<String>,
    pub launcher_icon: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub enum Spotlight<'a> {
    Disabled,
    All,
    Roots(&'a [PathBuf]),
}

pub fn macos_cache_dir() -> Option<PathBuf> {
    platform::cache_dir()
}

pub fn macos_launcher_roots() -> Vec<AppRoot> {
    platform::launcher_roots()
}

pub fn scan_macos_launcher_root(root: &AppRoot) -> Vec<AppEntry> {
    let mut entries = Vec::new();
    collect_launcher_entries(&root.path, 0, root.max_depth, &mut entries);
    entries.retain(|entry| {
        !EXCLUDED_LAUNCHERS
            .iter()
            .any(|excluded| excluded.eq_ignore_ascii_case(&entry.name))
    });
    entries
}

pub fn macos_launcher_change(root: &AppRoot, path: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(&root.path).ok()?;
    let mut affected = root.path.clone();
    for (depth, component) in relative.components().enumerate() {
        affected.push(component);
        let name = component.as_os_str().to_str()?;
        if has_launcher_extension(name) {
            return Some(affected);
        }
        if name.starts_with('.') || depth >= root.max_depth {
            return None;
        }
    }
    (affected != root.path).then_some(affected)
}

pub fn read_macos_bundle_facts(path: &Path) -> BundleFacts {
    platform::bundle_facts(path)
}

pub fn macos_installed_apps(app_dirs: &[PathBuf], spotlight: Spotlight<'_>) -> Vec<InstalledApp> {
    let mut candidates = direct_child_paths(app_dirs);
    match spotlight {
        Spotlight::Disabled => {}
        Spotlight::All => candidates.extend(platform::spotlight_app_paths(&[])),
        Spotlight::Roots(roots) => {
            candidates.extend(platform::spotlight_app_paths(roots));
        }
    }
    macos_inventory_from_paths(candidates, app_dirs)
}

pub fn macos_inventory_from_paths(
    candidates: impl IntoIterator<Item = PathBuf>,
    preferred_roots: &[PathBuf],
) -> Vec<InstalledApp> {
    let mut best: HashMap<PathBuf, (usize, InstalledApp)> = HashMap::new();
    for path in candidates {
        let Some(app) = read_macos_app_bundle(path.clone()) else {
            continue;
        };
        let identity = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        let rank = location_rank(&path, preferred_roots);
        if best.get(&identity).is_none_or(|(seen, _)| rank < *seen) {
            best.insert(identity, (rank, app));
        }
    }
    let mut apps = best.into_values().map(|(_, app)| app).collect::<Vec<_>>();
    apps.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.path.cmp(&right.path))
    });
    apps
}

pub fn read_macos_app_bundle(path: PathBuf) -> Option<InstalledApp> {
    if !is_macos_app_bundle(&path) {
        return None;
    }
    let facts = platform::bundle_facts(&path);
    let name = facts.name.unwrap_or_else(|| {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("Unknown")
            .to_string()
    });
    Some(InstalledApp {
        name,
        bundle_id: facts.identifier,
        path,
    })
}

pub fn is_macos_app_bundle(path: &Path) -> bool {
    if path.extension().and_then(|extension| extension.to_str()) != Some("app") {
        return false;
    }
    if path.ancestors().skip(1).any(|ancestor| {
        ancestor
            .extension()
            .and_then(|extension| extension.to_str())
            == Some("app")
            || ancestor.file_name().is_some_and(|name| name == "Contents")
    }) {
        return false;
    }
    path.join("Contents/Info.plist").is_file()
}

pub fn macos_enclosing_bundle(path: &Path) -> Option<PathBuf> {
    let resolved = fs::canonicalize(path).ok()?;
    resolved
        .ancestors()
        .filter(|ancestor| has_app_extension(ancestor))
        .last()
        .map(Path::to_path_buf)
}

pub fn macos_app_named<'a>(apps: &'a [InstalledApp], name: &str) -> Option<&'a InstalledApp> {
    let wanted = app_name_key(name)?;
    apps.iter()
        .find(|app| {
            app.name.to_lowercase() == wanted
                || bundle_stem(&app.path).is_some_and(|stem| stem == wanted)
        })
        .or_else(|| {
            apps.iter().find(|app| {
                platform::bundle_facts(&app.path)
                    .display_name
                    .is_some_and(|display| display.to_lowercase() == wanted)
            })
        })
}

pub fn macos_app_for_program<'a>(
    apps: &'a [InstalledApp],
    program: &Path,
) -> Option<&'a InstalledApp> {
    let stem = program.file_stem()?.to_str()?;
    let wanted = app_name_key(stem)?;
    macos_app_named(apps, stem).or_else(|| {
        apps.iter().find(|app| {
            platform::bundle_facts(&app.path)
                .executable
                .is_some_and(|executable| executable.to_lowercase() == wanted)
        })
    })
}

fn app_name_key(name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    let key = lower.strip_suffix(".app").unwrap_or(&lower);
    (!key.is_empty()).then(|| key.to_string())
}

fn bundle_stem(path: &Path) -> Option<String> {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .map(str::to_lowercase)
}

fn has_app_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
}

fn collect_launcher_entries(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    entries: &mut Vec<AppEntry>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if let Some(app) = launcher_entry(&path) {
            entries.push(app);
            continue;
        }
        if !path.is_dir() || depth >= max_depth {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        collect_launcher_entries(&path, depth + 1, max_depth, entries);
    }
}

fn launcher_entry(path: &Path) -> Option<AppEntry> {
    if !is_launcher_path(path) {
        return None;
    }
    Some(AppEntry {
        name: path.file_stem()?.to_str()?.to_string(),
        exec: platform::launcher_exec(path),
        path: path.to_path_buf(),
    })
}

fn is_launcher_path(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(has_launcher_extension)
}

fn has_launcher_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("app") || extension.eq_ignore_ascii_case("prefPane")
        })
}

fn direct_child_paths(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots
        .iter()
        .filter_map(|root| fs::read_dir(root).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .collect()
}

fn location_rank(path: &Path, roots: &[PathBuf]) -> usize {
    roots
        .iter()
        .position(|root| path.parent() == Some(root.as_path()))
        .unwrap_or(roots.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.acme.foo</string>
<key>CFBundleName</key><string>Foo</string>
</dict></plist>"#;

    fn write_bundle(path: &Path, plist: &str) {
        fs::create_dir_all(path.join("Contents")).unwrap();
        fs::write(path.join("Contents/Info.plist"), plist).unwrap();
    }

    fn named_plist(name: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleName</key><string>{name}</string></dict></plist>"
        )
    }

    #[test]
    fn top_level_bundle_validation_rejects_helpers_and_incomplete_paths() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("Real.app");
        let helper = real.join("Contents/Helpers/Helper.app");
        write_bundle(&real, INFO_PLIST);
        write_bundle(&helper, INFO_PLIST);
        fs::create_dir_all(temp.path().join("Ghost.app")).unwrap();

        let cases = [
            (real, true),
            (helper, false),
            (temp.path().join("Ghost.app"), false),
            (temp.path().join("folder"), false),
        ];
        for (path, expected) in cases {
            assert_eq!(is_macos_app_bundle(&path), expected, "{}", path.display());
        }
    }

    #[test]
    fn inventory_dedupes_paths_without_collapsing_equal_names() {
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("Applications");
        let secondary = temp.path().join("home/Applications");
        let duplicate = primary.join("Dupe.app");
        let other = secondary.join("Dupe.app");
        write_bundle(&duplicate, &named_plist("Dupe"));
        write_bundle(&other, &named_plist("Dupe"));

        let apps = macos_inventory_from_paths(
            [duplicate.clone(), duplicate.clone(), other.clone()],
            &[primary, secondary],
        );

        assert_eq!(apps.iter().filter(|app| app.name == "Dupe").count(), 2);
        assert_eq!(apps.iter().filter(|app| app.path == duplicate).count(), 1);
        assert!(apps.iter().any(|app| app.path == other));
    }

    #[test]
    fn launcher_change_maps_each_path_to_the_entry_a_rescan_must_refresh() {
        let root = AppRoot {
            path: PathBuf::from("/Applications"),
            max_depth: 2,
        };
        let cases = [
            (
                "/Applications/Firefox Developer Edition.app",
                Some("/Applications/Firefox Developer Edition.app"),
            ),
            (
                "/Applications/Firefox.app/Contents/Info.plist",
                Some("/Applications/Firefox.app"),
            ),
            (
                "/Applications/Firefox.app/Contents/MacOS/firefox",
                Some("/Applications/Firefox.app"),
            ),
            (
                "/Applications/Utilities/Disk Utility.app",
                Some("/Applications/Utilities/Disk Utility.app"),
            ),
            (
                "/Applications/Adobe/Tools/Bridge.APP/Contents",
                Some("/Applications/Adobe/Tools/Bridge.APP"),
            ),
            (
                "/Applications/Network.prefPane",
                Some("/Applications/Network.prefPane"),
            ),
            ("/Applications/Utilities", Some("/Applications/Utilities")),
            (
                "/Applications/Adobe/Tools",
                Some("/Applications/Adobe/Tools"),
            ),
            ("/Applications/Adobe/Tools/readme.txt", None),
            ("/Applications/Adobe/Tools/Deep/Hidden.app", None),
            ("/Applications/.DS_Store", None),
            ("/Applications/Utilities/.localized", None),
            ("/Applications", None),
            ("/Users/someone/Downloads/Firefox.app", None),
        ];
        for (path, expected) in cases {
            assert_eq!(
                macos_launcher_change(&root, Path::new(path)),
                expected.map(PathBuf::from),
                "{path}"
            );
        }
    }

    #[test]
    fn launcher_change_agrees_with_the_scan_about_which_bundles_count() {
        let temp = tempfile::tempdir().unwrap();
        let root = AppRoot {
            path: temp.path().to_path_buf(),
            max_depth: 2,
        };
        let shallow = temp.path().join("Top.app");
        let nested = temp.path().join("Group/Inner/Nested.app");
        let too_deep = temp.path().join("Group/Inner/Deeper/Lost.app");
        for bundle in [&shallow, &nested, &too_deep] {
            write_bundle(bundle, INFO_PLIST);
        }

        let scanned: Vec<PathBuf> = scan_macos_launcher_root(&root)
            .into_iter()
            .map(|entry| entry.path)
            .collect();

        for bundle in [&shallow, &nested, &too_deep] {
            let changed = macos_launcher_change(&root, &bundle.join("Contents/Info.plist"));
            assert_eq!(
                changed.as_ref() == Some(bundle),
                scanned.contains(bundle),
                "{}",
                bundle.display()
            );
        }
    }

    #[test]
    fn launcher_scan_finds_apps_and_preference_panes_but_excludes_system_launchers() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("Nested/ChatGPT.app")).unwrap();
        fs::create_dir_all(temp.path().join("Color.prefPane")).unwrap();
        fs::create_dir_all(temp.path().join("Spotlight.app")).unwrap();
        let root = AppRoot {
            path: temp.path().to_path_buf(),
            max_depth: 2,
        };

        let entries = scan_macos_launcher_root(&root);

        assert!(entries.iter().any(|entry| entry.name == "ChatGPT"));
        assert!(entries.iter().any(|entry| entry.name == "Color"));
        assert!(entries.iter().all(|entry| entry.name != "Spotlight"));
    }

    #[test]
    fn enclosing_bundle_resolves_a_path_to_its_outermost_app() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let outer = root.join("Outer.app");
        let inner = outer.join("Contents/Helpers/Inner.APP");
        let binary = outer.join("Contents/MacOS/outer");
        let inner_binary = inner.join("Contents/MacOS/inner");
        let script = root.join("bin/tool.sh");
        write_bundle(&outer, INFO_PLIST);
        write_bundle(&inner, INFO_PLIST);
        for file in [&binary, &inner_binary, &script] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }

        let cases = [
            (outer.clone(), Some(&outer)),
            (binary, Some(&outer)),
            (outer.join("Contents"), Some(&outer)),
            (inner, Some(&outer)),
            (inner_binary, Some(&outer)),
            (script, None),
            (root.join("bin"), None),
            (root.join("Missing.app/Contents/MacOS/missing"), None),
        ];
        for (path, expected) in cases {
            assert_eq!(
                macos_enclosing_bundle(&path).as_ref(),
                expected,
                "{}",
                path.display()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn enclosing_bundle_follows_symlinks_into_a_bundle() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let outer = root.join("Outer.app");
        let binary = outer.join("Contents/MacOS/outer");
        let script = root.join("scripts/tool.sh");
        write_bundle(&outer, INFO_PLIST);
        for file in [&binary, &script] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        fs::create_dir_all(root.join("bin")).unwrap();
        let links = [
            ("bin/outer", binary),
            ("Linked.app", outer.clone()),
            ("bin/tool", script),
            ("bin/dangling", root.join("Gone.app/Contents/MacOS/gone")),
        ];
        for (link, target) in &links {
            std::os::unix::fs::symlink(target, root.join(link)).unwrap();
        }

        let cases = [
            ("bin/outer", Some(&outer)),
            ("Linked.app", Some(&outer)),
            ("Linked.app/Contents/MacOS/outer", Some(&outer)),
            ("bin/tool", None),
            ("bin/dangling", None),
        ];
        for (link, expected) in cases {
            let path = root.join(link);
            assert_eq!(
                macos_enclosing_bundle(&path).as_ref(),
                expected,
                "{}",
                path.display()
            );
        }
    }

    fn fake_inventory(root: &Path, stems: &[&str]) -> Vec<InstalledApp> {
        let paths: Vec<PathBuf> = stems
            .iter()
            .map(|stem| root.join(format!("{stem}.app")))
            .collect();
        for (path, stem) in paths.iter().zip(stems) {
            write_bundle(path, &named_plist(stem));
        }
        macos_inventory_from_paths(paths, &[root.to_path_buf()])
    }

    #[test]
    fn app_lookup_matches_names_the_way_open_dash_a_does() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let apps = fake_inventory(root, &["Foo", "Bar Baz", "Éditeur"]);
        let foo = root.join("Foo.app");
        let bar = root.join("Bar Baz.app");
        let editeur = root.join("Éditeur.app");

        let named = [
            ("Foo", Some(&foo)),
            ("foo", Some(&foo)),
            ("FOO.app", Some(&foo)),
            ("Foo.APP", Some(&foo)),
            ("bar baz", Some(&bar)),
            ("ÉDITEUR", Some(&editeur)),
            ("Fo", None),
            ("Foo Bar", None),
            (".app", None),
            ("", None),
        ];
        for (name, expected) in named {
            assert_eq!(
                macos_app_named(&apps, name).map(|app| &app.path),
                expected,
                "name: {name:?}"
            );
        }

        let programs = [
            ("/a/bin/foo", Some(&foo)),
            ("/a/bin/Foo.sh", Some(&foo)),
            ("/a/b/bar baz.command", Some(&bar)),
            ("/a/bin/qux", None),
            ("/a/bin/.app", None),
            ("/", None),
        ];
        for (program, expected) in programs {
            assert_eq!(
                macos_app_for_program(&apps, Path::new(program)).map(|app| &app.path),
                expected,
                "program: {program:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn app_lookup_reads_bundle_names_display_names_and_executables() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let studio = root.join("Foo Studio.app");
        let plain = root.join("Plain.app");
        write_bundle(
            &studio,
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleName</key><string>Foo</string>\
             <key>CFBundleDisplayName</key><string>Foo Pro</string>\
             <key>CFBundleExecutable</key><string>foo-bin</string>\
             </dict></plist>",
        );
        write_bundle(&plain, &named_plist("Plain"));
        let apps =
            macos_inventory_from_paths([studio.clone(), plain.clone()], &[root.to_path_buf()]);

        let named = [
            ("foo", Some(&studio)),
            ("Foo Studio", Some(&studio)),
            ("FOO PRO", Some(&studio)),
            ("foo-bin", None),
            ("plain", Some(&plain)),
        ];
        for (name, expected) in named {
            assert_eq!(
                macos_app_named(&apps, name).map(|app| &app.path),
                expected,
                "name: {name:?}"
            );
        }

        let programs = [
            ("/a/bin/foo-bin", Some(&studio)),
            ("/a/bin/FOO-BIN", Some(&studio)),
            ("/a/bin/foo pro", Some(&studio)),
            ("/a/bin/run", None),
        ];
        for (program, expected) in programs {
            assert_eq!(
                macos_app_for_program(&apps, Path::new(program)).map(|app| &app.path),
                expected,
                "program: {program:?}"
            );
        }
    }

    #[test]
    fn direct_inventory_scans_each_configured_root() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("Applications");
        let second = temp.path().join("System/Applications");
        write_bundle(&first.join("Foo.app"), INFO_PLIST);
        write_bundle(&second.join("Bar.app"), &named_plist("Bar"));
        let roots = vec![first, second];

        let apps = macos_installed_apps(&roots, Spotlight::Disabled);

        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Bar");
        assert_eq!(apps[1].name, "Foo");
    }
}
