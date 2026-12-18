use super::super::icon::{LauncherIcon, MarkFiles};
use super::super::LauncherEntry;
use crate::shortcuts::model::{AppRef, ShortcutAction};
use anyhow::{Context, Result};
use qol_apps::InstalledApp;
use qol_theme::Mark;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const ICON_FILE: &str = "icon";
const ICON_PIXELS: u32 = 1024;
const ICON_SOURCE_KEY: &str = "QoLIconSource";
const ICON_TARGET_KEY: &str = "QoLIconTarget";

struct Inventory {
    apps: OnceCell<Vec<InstalledApp>>,
    export_dir: PathBuf,
}

impl Inventory {
    fn installed(export_dir: &Path) -> Self {
        Self {
            apps: OnceCell::new(),
            export_dir: export_dir.to_path_buf(),
        }
    }

    fn apps(&self) -> &[InstalledApp] {
        self.apps.get_or_init(|| installed_apps(&self.export_dir))
    }
}

fn installed_apps(export_dir: &Path) -> Vec<InstalledApp> {
    let roots: Vec<PathBuf> = qol_apps::macos_launcher_roots()
        .into_iter()
        .map(|root| root.path)
        .collect();
    let exported = [
        export_dir.to_path_buf(),
        std::fs::canonicalize(export_dir).unwrap_or_else(|_| export_dir.to_path_buf()),
    ];
    let mut apps = qol_apps::macos_installed_apps(&roots, qol_apps::Spotlight::Roots(&roots));
    apps.retain(|app| !exported.iter().any(|dir| app.path.starts_with(dir)));
    apps
}

#[derive(Debug, PartialEq, Eq)]
struct IconRecord {
    source: String,
    target: String,
}

enum BundleIcon {
    Resolved { png: Vec<u8>, record: IconRecord },
    Kept(IconRecord),
    Mark(Mark),
}

impl BundleIcon {
    fn record(&self) -> Option<&IconRecord> {
        match self {
            BundleIcon::Resolved { record, .. } | BundleIcon::Kept(record) => Some(record),
            BundleIcon::Mark(_) => None,
        }
    }
}

pub(super) fn sync(entries: &[LauncherEntry], target: &Path, marks: &MarkFiles) -> Result<()> {
    let dir = apps_dir()?;
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create launcher apps dir {}", dir.display()))?;

    let app_names = app_dirnames(entries);
    let expected: HashSet<String> = app_names.values().cloned().collect();
    let inventory = Inventory::installed(&dir);

    for entry in entries {
        let Some(app_name) = app_names.get(&entry.file_stem) else {
            continue;
        };
        let app_dir = dir.join(app_name);
        write_app_bundle(&app_dir, entry, target, marks, &inventory)?;
    }

    clean_stale(&dir, &expected)?;
    Ok(())
}

pub(super) fn apps_dir() -> Result<PathBuf> {
    Ok(crate::paths::user_home_dir()?
        .join("Applications")
        .join("QoL"))
}

pub(super) fn publish_synced() {
    use qol_runtime::protocol::RuntimeEvent;

    match apps_dir() {
        Ok(dir) => crate::runtime::publish(&[RuntimeEvent::LauncherAppsSynced { dir }]),
        Err(error) => log::warn!("launcher_apps: skipping LauncherAppsSynced: {error:#}"),
    }
}

fn app_dirnames(entries: &[LauncherEntry]) -> HashMap<String, String> {
    let sanitized: Vec<String> = entries.iter().map(sanitized_display_name).collect();

    let mut counts = HashMap::new();
    for name in &sanitized {
        *counts.entry(name.as_str()).or_insert(0usize) += 1;
    }

    let mut names = HashMap::new();
    for (entry, base) in entries.iter().zip(&sanitized) {
        let app_name = if counts.get(base.as_str()).copied().unwrap_or(0) <= 1 {
            format!("{}.app", base)
        } else {
            format!("{} ({}).app", base, entry.file_stem)
        };
        names.insert(entry.file_stem.clone(), app_name);
    }
    names
}

fn sanitized_display_name(entry: &LauncherEntry) -> String {
    let mut name = String::with_capacity(entry.display_name.len());
    for ch in entry.display_name.chars() {
        if ch == '/' || ch == ':' || ch.is_control() {
            name.push(' ');
            continue;
        }
        name.push(ch);
    }

    let collapsed = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim().trim_matches('.');
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    entry.file_stem.clone()
}

fn write_app_bundle(
    app_dir: &Path,
    entry: &LauncherEntry,
    target: &Path,
    marks: &MarkFiles,
    inventory: &Inventory,
) -> Result<()> {
    if build_shortcut_script(entry).is_none() {
        super::verify_target(entry, target)?;
    }
    let contents_dir = app_dir.join("Contents");
    let macos_dir = contents_dir.join("MacOS");
    let resources_dir = contents_dir.join("Resources");
    let run_path = macos_dir.join("run");
    let plist_path = contents_dir.join("Info.plist");
    let icon_path = bundle_icon_path(app_dir);

    let bundle_icon = bundle_icon(&entry.icon, app_dir, inventory);
    let expected_script = build_script(target, entry);
    let expected_plist = build_info_plist(
        entry,
        launcher_icon(&entry.icon, marks).as_deref(),
        bundle_icon.record(),
    );
    let expected_icon = icon_png(bundle_icon, marks).map(|png| icns(&png));

    if file_matches(&run_path, &expected_script)
        && file_matches(&plist_path, &expected_plist)
        && is_executable(&run_path)
        && expected_icon
            .as_ref()
            .is_none_or(|icon| std::fs::read(&icon_path).is_ok_and(|current| &current == icon))
    {
        return Ok(());
    }

    std::fs::create_dir_all(&macos_dir)?;
    std::fs::write(&plist_path, &expected_plist)?;
    write_executable(&run_path, &expected_script)?;
    if let Some(icon) = expected_icon {
        std::fs::create_dir_all(&resources_dir)?;
        std::fs::write(&icon_path, icon)?;
    }
    Ok(())
}

fn icon_png(icon: BundleIcon, marks: &MarkFiles) -> Option<Vec<u8>> {
    match icon {
        BundleIcon::Resolved { png, .. } => Some(png),
        BundleIcon::Kept(_) => None,
        BundleIcon::Mark(mark) => super::raster::svg_png(&marks.entry_svg(mark), ICON_PIXELS),
    }
}

fn bundle_icon(icon: &LauncherIcon, app_dir: &Path, inventory: &Inventory) -> BundleIcon {
    let app = match icon {
        LauncherIcon::Mark(mark) => return BundleIcon::Mark(*mark),
        LauncherIcon::TargetApp(app) => app,
    };
    let target = target_key(app);
    if let Some(source) = resolve_bundle(app, inventory) {
        if let Some(png) = qol_app_icon::icon_png_for_path(&source, ICON_PIXELS as usize) {
            let record = IconRecord {
                source: source.display().to_string(),
                target,
            };
            return BundleIcon::Resolved { png, record };
        }
    }
    match recorded_icon(app_dir) {
        Some(record) if record.target == target => BundleIcon::Kept(record),
        Some(_) | None => BundleIcon::Mark(Mark::App),
    }
}

fn target_key(app: &AppRef) -> String {
    match app {
        AppRef::BundleId { id } => format!("bundle_id:{id}"),
        AppRef::Path { path } => format!("path:{path}"),
        AppRef::Name { name } => format!("name:{name}"),
    }
}

fn bundle_icon_path(app_dir: &Path) -> PathBuf {
    app_dir
        .join("Contents/Resources")
        .join(format!("{ICON_FILE}.icns"))
}

fn recorded_icon(app_dir: &Path) -> Option<IconRecord> {
    if !bundle_icon_path(app_dir).is_file() {
        return None;
    }
    let plist = plist::Value::from_file(app_dir.join("Contents/Info.plist")).ok()?;
    let dictionary = plist.as_dictionary()?;
    let string = |key: &str| {
        dictionary
            .get(key)
            .and_then(plist::Value::as_string)
            .map(str::to_string)
    };
    Some(IconRecord {
        source: string(ICON_SOURCE_KEY)?,
        target: string(ICON_TARGET_KEY)?,
    })
}

fn resolve_bundle(app: &AppRef, inventory: &Inventory) -> Option<PathBuf> {
    match app {
        AppRef::BundleId { id } => bundle_for_id(id),
        AppRef::Path { path } => resolve_path(Path::new(path), inventory),
        AppRef::Name { name } if Path::new(name).is_absolute() => {
            resolve_path(Path::new(name), inventory)
        }
        AppRef::Name { name } => {
            qol_apps::macos_app_named(inventory.apps(), name).map(|app| app.path.clone())
        }
    }
}

fn resolve_path(path: &Path, inventory: &Inventory) -> Option<PathBuf> {
    qol_apps::macos_enclosing_bundle(path).or_else(|| {
        qol_apps::macos_app_for_program(inventory.apps(), path).map(|app| app.path.clone())
    })
}

fn bundle_for_id(bundle_id: &str) -> Option<PathBuf> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    objc2::rc::autoreleasepool(|_pool| {
        let url = NSWorkspace::sharedWorkspace()
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?;
        Some(PathBuf::from(url.path()?.to_string()))
    })
}

fn launcher_icon(icon: &LauncherIcon, marks: &MarkFiles) -> Option<PathBuf> {
    match icon {
        LauncherIcon::Mark(mark) => Some(marks.path(*mark)),
        LauncherIcon::TargetApp(_) => None,
    }
}

fn icns(png: &[u8]) -> Vec<u8> {
    let entry_len = 8 + png.len();
    let total_len = 8 + entry_len;
    let mut icns = Vec::with_capacity(total_len);
    icns.extend_from_slice(b"icns");
    icns.extend_from_slice(&(total_len as u32).to_be_bytes());
    icns.extend_from_slice(b"ic10");
    icns.extend_from_slice(&(entry_len as u32).to_be_bytes());
    icns.extend_from_slice(png);
    icns
}

fn file_matches(path: &Path, expected: &str) -> bool {
    path.is_file()
        && std::fs::read_to_string(path)
            .ok()
            .is_some_and(|s| s == expected)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn build_info_plist(
    entry: &LauncherEntry,
    launcher_icon: Option<&Path>,
    icon_record: Option<&IconRecord>,
) -> String {
    let name = xml_escape(&entry.display_name);
    let mut extra_keys = String::new();
    if let Some(path) = launcher_icon {
        extra_keys.push_str(&plist_string(
            qol_apps::LAUNCHER_ICON_KEY,
            &path.display().to_string(),
        ));
    }
    if let Some(record) = icon_record {
        extra_keys.push_str(&plist_string(ICON_SOURCE_KEY, &record.source));
        extra_keys.push_str(&plist_string(ICON_TARGET_KEY, &record.target));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         <key>CFBundleExecutable</key><string>run</string>\n\
         <key>CFBundleIconFile</key><string>{}</string>\n\
         <key>CFBundleDisplayName</key><string>{}</string>\n\
         <key>CFBundleName</key><string>{}</string>\n\
         <key>CFBundleIdentifier</key><string>{}</string>\n\
         <key>CFBundlePackageType</key><string>APPL</string>\n\
         <key>CFBundleVersion</key><string>1</string>\n\
         <key>CFBundleShortVersionString</key><string>1</string>\n\
         <key>LSUIElement</key><true/>\n\
         {}\
         </dict>\n\
         </plist>\n",
        ICON_FILE, name, name, entry.bundle_id, extra_keys
    )
}

fn plist_string(key: &str, value: &str) -> String {
    format!("<key>{}</key><string>{}</string>\n", key, xml_escape(value))
}

fn write_executable(path: &Path, script: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, script)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn build_script(target: &Path, entry: &LauncherEntry) -> String {
    if let Some(script) = build_shortcut_script(entry) {
        return script;
    }
    let bin = shell_escape_single_quote(&target.display().to_string());
    let args: String = entry
        .exec_args
        .iter()
        .map(|a| format!("'{}'", shell_escape_single_quote(a)))
        .collect::<Vec<_>>()
        .join(" ");
    format!("#!/bin/sh\nexec '{}' {}\n", bin, args)
}

fn build_shortcut_script(entry: &LauncherEntry) -> Option<String> {
    let action = entry.shortcut_action.as_ref()?;
    match action {
        ShortcutAction::OpenUrl {
            url,
            browser_override,
        } => Some(build_open_script(open_url_args(
            url,
            browser_override.as_ref(),
        ))),
        ShortcutAction::LaunchApp { app } => Some(build_open_script(open_app_args(app))),
        ShortcutAction::PluginAction { .. } => None,
    }
}

fn build_open_script(args: Vec<String>) -> String {
    let args = args
        .iter()
        .map(|arg| format!("'{}'", shell_escape_single_quote(arg)))
        .collect::<Vec<_>>()
        .join(" ");
    format!("#!/bin/sh\nexec /usr/bin/open {}\n", args)
}

fn open_url_args(url: &str, browser_override: Option<&AppRef>) -> Vec<String> {
    let mut args = open_target_args(browser_override);
    args.push(url.to_string());
    args
}

fn open_app_args(app: &AppRef) -> Vec<String> {
    open_target_args(Some(app))
}

fn open_target_args(app: Option<&AppRef>) -> Vec<String> {
    let Some(app) = app else {
        return Vec::new();
    };
    match app {
        AppRef::BundleId { id } => vec!["-b".into(), id.clone()],
        AppRef::Path { path } => vec!["-a".into(), path.clone()],
        AppRef::Name { name } => vec!["-a".into(), name.clone()],
    }
}

fn clean_stale(dir: &Path, expected: &HashSet<String>) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = match name.to_str() {
            Some(s) => s,
            None => continue,
        };
        if !name_str.ends_with(".app") {
            continue;
        }
        if expected.contains(name_str) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
    Ok(())
}

fn shell_escape_single_quote(s: &str) -> String {
    s.replace('\'', "'\\''")
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::model::{AppRef, ShortcutAction};
    use proptest::prelude::*;

    fn entry(file_stem: &str, display_name: &str) -> LauncherEntry {
        LauncherEntry {
            file_stem: file_stem.to_string(),
            display_name: display_name.to_string(),
            description: String::new(),
            bundle_id: String::new(),
            exec_args: Vec::new(),
            shortcut_action: None,
            icon: LauncherIcon::Mark(Mark::Qol),
            window_class: None,
        }
    }

    fn shortcut_entry(action: ShortcutAction) -> LauncherEntry {
        LauncherEntry {
            file_stem: "shortcut-browser".to_string(),
            display_name: "Open Browser".to_string(),
            description: String::new(),
            bundle_id: "com.qol-tools.shortcut.browser".to_string(),
            exec_args: vec!["exec".into(), "shortcut".into(), "browser".into()],
            shortcut_action: Some(action),
            icon: LauncherIcon::Mark(Mark::Qol),
            window_class: None,
        }
    }

    fn no_apps() -> Inventory {
        fixed_inventory(Vec::new())
    }

    fn fixed_inventory(apps: Vec<InstalledApp>) -> Inventory {
        Inventory {
            apps: OnceCell::from(apps),
            export_dir: PathBuf::new(),
        }
    }

    fn write_fake_bundle(path: &Path, plist: &str, executable: &str) {
        std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        std::fs::write(path.join("Contents/Info.plist"), plist).unwrap();
        std::fs::write(path.join("Contents/MacOS").join(executable), "").unwrap();
    }

    fn launch_entry(app: AppRef) -> LauncherEntry {
        LauncherEntry {
            icon: LauncherIcon::TargetApp(app.clone()),
            ..shortcut_entry(ShortcutAction::LaunchApp { app })
        }
    }

    fn fallback_entry() -> LauncherEntry {
        LauncherEntry {
            file_stem: "shortcut-browser".to_string(),
            display_name: "Open Browser".to_string(),
            description: String::new(),
            bundle_id: "com.qol-tools.shortcut.browser".to_string(),
            exec_args: vec!["exec".into(), "shortcut".into(), "browser".into()],
            shortcut_action: None,
            icon: LauncherIcon::Mark(Mark::Qol),
            window_class: None,
        }
    }

    #[test]
    fn app_dirnames_preserve_friendly_names() {
        let names = app_dirnames(&[entry("shortcut-browser", "Open Browser")]);

        assert_eq!(
            names.get("shortcut-browser"),
            Some(&"Open Browser.app".to_string())
        );
    }

    #[test]
    fn app_dirnames_sanitize_unsafe_display_names() {
        let names = app_dirnames(&[entry("shortcut-docs", "Docs:/Team\nPortal")]);

        assert_eq!(
            names.get("shortcut-docs"),
            Some(&"Docs Team Portal.app".to_string())
        );
    }

    #[test]
    fn app_dirnames_fallback_to_file_stem_when_name_is_empty_after_sanitize() {
        let names = app_dirnames(&[entry("shortcut-empty", "/:\n\r\t")]);

        assert_eq!(
            names.get("shortcut-empty"),
            Some(&"shortcut-empty.app".to_string())
        );
    }

    #[test]
    fn app_dirnames_disambiguate_duplicates() {
        let names = app_dirnames(&[
            entry("shortcut-a", "Open Browser"),
            entry("shortcut-b", "Open Browser"),
        ]);

        assert_eq!(
            names.get("shortcut-a"),
            Some(&"Open Browser (shortcut-a).app".to_string())
        );
        assert_eq!(
            names.get("shortcut-b"),
            Some(&"Open Browser (shortcut-b).app".to_string())
        );
    }

    #[test]
    fn build_script_generates_direct_open_commands_for_shortcuts() {
        let binary = Path::new("/Applications/qol-tray.app/Contents/MacOS/qol-tray");
        let cases = [
            (
                ShortcutAction::OpenUrl {
                    url: "https://example.com".to_string(),
                    browser_override: None,
                },
                "#!/bin/sh\nexec /usr/bin/open 'https://example.com'\n",
            ),
            (
                ShortcutAction::OpenUrl {
                    url: "https://example.com/docs?q=1".to_string(),
                    browser_override: Some(AppRef::BundleId {
                        id: "com.google.Chrome".to_string(),
                    }),
                },
                "#!/bin/sh\nexec /usr/bin/open '-b' 'com.google.Chrome' 'https://example.com/docs?q=1'\n",
            ),
            (
                ShortcutAction::OpenUrl {
                    url: "https://exa'mple.com/path".to_string(),
                    browser_override: Some(AppRef::Path {
                        path: "/Applications/Arc Browser.app".to_string(),
                    }),
                },
                "#!/bin/sh\nexec /usr/bin/open '-a' '/Applications/Arc Browser.app' 'https://exa'\\''mple.com/path'\n",
            ),
            (
                ShortcutAction::OpenUrl {
                    url: "https://example.com".to_string(),
                    browser_override: Some(AppRef::Name {
                        name: "Google Chrome".to_string(),
                    }),
                },
                "#!/bin/sh\nexec /usr/bin/open '-a' 'Google Chrome' 'https://example.com'\n",
            ),
            (
                ShortcutAction::LaunchApp {
                    app: AppRef::BundleId {
                        id: "com.apple.Safari".to_string(),
                    },
                },
                "#!/bin/sh\nexec /usr/bin/open '-b' 'com.apple.Safari'\n",
            ),
            (
                ShortcutAction::LaunchApp {
                    app: AppRef::Path {
                        path: "/Applications/Visual Studio Code.app".to_string(),
                    },
                },
                "#!/bin/sh\nexec /usr/bin/open '-a' '/Applications/Visual Studio Code.app'\n",
            ),
            (
                ShortcutAction::LaunchApp {
                    app: AppRef::Name {
                        name: "iTerm".to_string(),
                    },
                },
                "#!/bin/sh\nexec /usr/bin/open '-a' 'iTerm'\n",
            ),
        ];

        for (action, expected) in cases {
            let script = build_script(binary, &shortcut_entry(action));
            assert_eq!(script, expected);
        }
    }

    #[test]
    fn build_script_falls_back_to_qol_tray_exec_without_shortcut_action() {
        let script = build_script(
            Path::new("/Applications/qol-tray.app/Contents/MacOS/qol-tray"),
            &fallback_entry(),
        );

        assert_eq!(
            script,
            "#!/bin/sh\nexec '/Applications/qol-tray.app/Contents/MacOS/qol-tray' 'exec' 'shortcut' 'browser'\n"
        );
    }

    #[test]
    fn build_script_falls_back_to_qol_tray_exec_for_plugin_action_shortcuts() {
        let script = build_script(
            Path::new("/Applications/qol-tray.app/Contents/MacOS/qol-tray"),
            &shortcut_entry(ShortcutAction::PluginAction {
                plugin_id: "qol-cli-sessions".to_string(),
                action: "open".to_string(),
            }),
        );

        assert_eq!(
            script,
            "#!/bin/sh\nexec '/Applications/qol-tray.app/Contents/MacOS/qol-tray' 'exec' 'shortcut' 'browser'\n"
        );
    }

    #[test]
    fn icns_wraps_one_png_entry_with_big_endian_lengths() {
        let icns = icns(b"PNG");

        assert_eq!(&icns[..4], b"icns");
        assert_eq!(u32::from_be_bytes(icns[4..8].try_into().unwrap()), 19);
        assert_eq!(&icns[8..12], b"ic10");
        assert_eq!(u32::from_be_bytes(icns[12..16].try_into().unwrap()), 11);
        assert_eq!(&icns[16..], b"PNG");
    }

    #[test]
    fn info_plist_names_the_bundle_icon() {
        assert!(build_info_plist(&entry("shortcut-a", "A"), None, None)
            .contains("<key>CFBundleIconFile</key><string>icon</string>"));
    }

    #[test]
    fn mark_entries_point_the_launcher_at_their_mark_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let marks = MarkFiles::in_dir(tmp.path().join("marks"), 0);
        let app = tmp.path().join("Open Browser.app");

        write_app_bundle(
            &app,
            &shortcut_entry(ShortcutAction::OpenUrl {
                url: "https://example.com".to_string(),
                browser_override: None,
            }),
            &tmp.path().join("qol-tray"),
            &marks,
            &no_apps(),
        )
        .unwrap();

        assert_eq!(
            qol_apps::read_macos_bundle_facts(&app).launcher_icon,
            Some(marks.path(Mark::Qol).display().to_string())
        );
    }

    #[test]
    fn target_app_entries_keep_the_app_icon() {
        let marks = MarkFiles::in_dir(PathBuf::from("/marks"), 0);
        let icon = LauncherIcon::TargetApp(AppRef::Name {
            name: "Safari".to_string(),
        });

        assert_eq!(launcher_icon(&icon, &marks), None);
    }

    #[test]
    fn build_script_keeps_qol_tray_for_command_entries() {
        let entry = LauncherEntry {
            file_stem: "command-shortcuts-add".to_string(),
            display_name: "QoL \u{203a} Add Shortcut".to_string(),
            description: String::new(),
            bundle_id: String::new(),
            exec_args: vec!["open".into(), "shortcuts/add".into()],
            shortcut_action: None,
            icon: LauncherIcon::Mark(Mark::Qol),
            window_class: None,
        };
        let script = build_script(
            Path::new("/Applications/qol-tray.app/Contents/MacOS/qol-tray"),
            &entry,
        );

        assert_eq!(
            script,
            "#!/bin/sh\nexec '/Applications/qol-tray.app/Contents/MacOS/qol-tray' 'open' 'shortcuts/add'\n"
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        #[test]
        fn prop_sanitized_display_name_always_returns_safe_non_empty_name(
            display_name in any::<String>(),
            file_stem in "[A-Za-z0-9_-]{1,32}"
        ) {
            let sanitized = sanitized_display_name(&LauncherEntry {
                file_stem: file_stem.clone(),
                display_name,
                description: String::new(),
                bundle_id: String::new(),
                exec_args: Vec::new(),
                shortcut_action: None,
                icon: LauncherIcon::Mark(Mark::Qol),
                window_class: None,
            });

            prop_assert!(!sanitized.is_empty());
            prop_assert!(!sanitized.contains('/'));
            prop_assert!(!sanitized.contains(':'));
            prop_assert!(!sanitized.chars().any(|ch| ch.is_control()));
            prop_assert!(!sanitized.starts_with('.'));
            prop_assert!(!sanitized.ends_with('.'));
        }
    }

    #[test]
    fn app_bundle_refuses_a_missing_referenced_binary() {
        let tmp = tempfile::TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");

        let error = write_app_bundle(
            tmp.path(),
            &entry("command-shortcuts-add", "Add Shortcut"),
            &binary,
            &MarkFiles::in_dir(tmp.path().join("marks"), 0),
            &no_apps(),
        )
        .unwrap_err();

        assert!(error.to_string().contains("missing binary"), "got: {error}");
        assert!(
            !tmp.path().join("Contents").exists(),
            "a dead app bundle must not be written"
        );
    }

    #[test]
    fn app_bundle_without_a_binary_reference_skips_verification() {
        let tmp = tempfile::TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");

        write_app_bundle(
            tmp.path(),
            &shortcut_entry(ShortcutAction::OpenUrl {
                url: "https://example.com".to_string(),
                browser_override: None,
            }),
            &binary,
            &MarkFiles::in_dir(tmp.path().join("marks"), 0),
            &no_apps(),
        )
        .unwrap();

        let script = std::fs::read_to_string(tmp.path().join("Contents/MacOS/run")).unwrap();
        assert!(script.starts_with("#!/bin/sh\nexec /usr/bin/open"));
    }

    #[test]
    fn every_app_reference_resolves_to_the_app_bundle_it_names() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let foo = root.join("Foo.app");
        let bar = root.join("Bar.app");
        write_fake_bundle(
            &foo,
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleName</key><string>Foo</string>\
             <key>CFBundleDisplayName</key><string>Foo Pro</string>\
             <key>CFBundleExecutable</key><string>foo-bin</string>\
             </dict></plist>",
            "foo-bin",
        );
        write_fake_bundle(
            &bar,
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleName</key><string>Bar</string>\
             </dict></plist>",
            "bar",
        );
        let scripts = root.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        for script in ["bar.sh", "foo-bin", "other.sh"] {
            std::fs::write(scripts.join(script), "#!/bin/sh\n").unwrap();
        }
        let foo_binary = foo.join("Contents/MacOS/foo-bin");
        let link = root.join("foo-link");
        std::os::unix::fs::symlink(&foo_binary, &link).unwrap();
        let inventory = fixed_inventory(qol_apps::macos_inventory_from_paths(
            [foo.clone(), bar.clone()],
            std::slice::from_ref(&root),
        ));
        let path = |path: &Path| AppRef::Path {
            path: path.display().to_string(),
        };
        let name = |name: &str| AppRef::Name {
            name: name.to_string(),
        };

        let cases = [
            (path(&foo), Some(&foo)),
            (path(&foo_binary), Some(&foo)),
            (path(&link), Some(&foo)),
            (path(&scripts.join("bar.sh")), Some(&bar)),
            (path(&scripts.join("foo-bin")), Some(&foo)),
            (path(&scripts.join("other.sh")), None),
            (path(&root.join("Gone.app/Contents/MacOS/gone")), None),
            (name("Foo"), Some(&foo)),
            (name("foo pro"), Some(&foo)),
            (name("BAR.app"), Some(&bar)),
            (name(&foo_binary.display().to_string()), Some(&foo)),
            (name("Baz"), None),
        ];
        for (app, expected) in cases {
            assert_eq!(
                resolve_bundle(&app, &inventory).as_ref(),
                expected,
                "app: {app:?}"
            );
        }
    }

    #[test]
    fn an_unresolvable_target_keeps_the_last_good_icon_of_the_same_target() {
        let missing = AppRef::Path {
            path: "/a/b/missing-tool".to_string(),
        };
        let other = AppRef::Name {
            name: "Other".to_string(),
        };
        let good = b"GOOD".to_vec();
        let record = |app: &AppRef| IconRecord {
            source: "/a/Tool.app".to_string(),
            target: target_key(app),
        };
        let cases = [
            ("nothing recorded", None, false, false),
            ("same target recorded", Some(record(&missing)), true, true),
            ("other target recorded", Some(record(&other)), true, false),
            ("record without icon", Some(record(&missing)), false, false),
        ];
        for (label, recorded, with_icon, keeps) in cases {
            let tmp = tempfile::TempDir::new().unwrap();
            let marks = MarkFiles::in_dir(tmp.path().join("marks"), 0);
            let app_dir = tmp.path().join("Tool.app");
            let entry = launch_entry(missing.clone());
            let icon_path = bundle_icon_path(&app_dir);
            std::fs::create_dir_all(icon_path.parent().unwrap()).unwrap();
            if let Some(record) = &recorded {
                std::fs::write(
                    app_dir.join("Contents/Info.plist"),
                    build_info_plist(&entry, None, Some(record)),
                )
                .unwrap();
            }
            if with_icon {
                std::fs::write(&icon_path, &good).unwrap();
            }

            write_app_bundle(
                &app_dir,
                &entry,
                &tmp.path().join("qol-tray"),
                &marks,
                &no_apps(),
            )
            .unwrap();

            let icon = std::fs::read(&icon_path).unwrap();
            let kept = recorded_icon(&app_dir);
            if keeps {
                assert_eq!(icon, good, "{label}");
                assert_eq!(kept, recorded, "{label}");
                continue;
            }
            let mark = icns(&icon_png(BundleIcon::Mark(Mark::App), &marks).unwrap());
            assert_eq!(icon, mark, "{label}");
            assert_eq!(kept, None, "{label}");
        }
    }

    #[test]
    #[cfg_attr(
        target_arch = "x86_64",
        ignore = "the icon service of GitHub's macOS 26 Intel runner never answers"
    )]
    fn a_resolved_icon_is_recorded_with_its_source_bundle() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let tool = root.join("Tool.app");
        write_fake_bundle(
            &tool,
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
             <key>CFBundleName</key><string>Tool</string>\
             </dict></plist>",
            "tool",
        );
        let app = AppRef::Path {
            path: tool.join("Contents/MacOS/tool").display().to_string(),
        };
        let app_dir = root.join("Exported.app");
        let marks = MarkFiles::in_dir(root.join("marks"), 0);

        write_app_bundle(
            &app_dir,
            &launch_entry(app.clone()),
            &root.join("qol-tray"),
            &marks,
            &no_apps(),
        )
        .unwrap();

        assert_eq!(
            recorded_icon(&app_dir),
            Some(IconRecord {
                source: tool.display().to_string(),
                target: target_key(&app),
            })
        );
        let icon = std::fs::read(bundle_icon_path(&app_dir)).unwrap();
        let mark = icns(&icon_png(BundleIcon::Mark(Mark::App), &marks).unwrap());
        assert_ne!(icon, mark);
    }

    #[test]
    fn apps_dir_stays_under_the_test_path_root() {
        let root = tempfile::TempDir::new().unwrap();
        let _guard = crate::paths::push_test_path_root(root.path());

        assert_eq!(
            apps_dir().unwrap(),
            root.path().join("home/Applications/QoL")
        );
    }
}
