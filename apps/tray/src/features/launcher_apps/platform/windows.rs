use super::super::icon::{LauncherIcon, MarkFiles};
use super::super::LauncherEntry;
use super::link_names::{link_names, link_path, LINK_EXTENSION};
use crate::installer::boot_environment::paths_equal_canonicalized;
use crate::platform::windows::ico::ico_from_pngs;
use crate::platform::windows::shortcut::{self, Shortcut};
use crate::shortcuts::model::AppRef;
use anyhow::{anyhow, Context, Result};
use qol_apps::shell_link::{expand_environment, LinkTarget, ShellLink};
use qol_apps::AppRoot;
use qol_platform::native::registry::{self, Hive, View};
use qol_platform::native::wide::wide_nul;
use qol_theme::Mark;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::UI::Shell::ExtractIconExW;

const ICONS_DIR: &str = "start-menu-icons";
const MARK_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];
const APP_ICON_PIXELS: usize = 256;
const ICON_EXTENSION: &str = "ico";
const TARGET_APP_STEM: &str = "target-app";
const APP_PATHS_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";

pub(super) fn sync(entries: &[LauncherEntry], target: &Path, marks: &MarkFiles) -> Result<()> {
    let icons = crate::paths::base_data_dir()?.join(ICONS_DIR);
    let programs = qol_apps::start_menu::program_roots();
    sync_into(&apps_dir()?, &icons, &programs, entries, target, marks)
}

pub(super) fn publish_synced() {
    use qol_runtime::protocol::RuntimeEvent;

    match apps_dir() {
        Ok(dir) => crate::runtime::publish(&[RuntimeEvent::LauncherAppsSynced { dir }]),
        Err(error) => log::warn!("launcher_apps: skipping LauncherAppsSynced: {error:#}"),
    }
}

fn apps_dir() -> Result<PathBuf> {
    Ok(crate::paths::start_menu_programs_dir()?.join(shortcut::LAUNCHER_FOLDER))
}

fn sync_into(
    dir: &Path,
    icons_dir: &Path,
    programs: &[AppRoot],
    entries: &[LauncherEntry],
    target: &Path,
    marks: &MarkFiles,
) -> Result<()> {
    for folder in [dir, icons_dir] {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("Failed to create {}", folder.display()))?;
    }
    let mut icons = IconFiles::new(icons_dir, InstalledLinks::new(programs, dir));
    let names = link_names(entries);
    for (entry, name) in entries.iter().zip(&names) {
        super::verify_target(entry, target)?;
        let Some(link) = link_path(dir, name) else {
            log::warn!(
                "launcher_apps: refusing link {name:?} outside {}",
                dir.display()
            );
            continue;
        };
        let icon = icons.location(&entry.icon, marks, &link)?;
        let arguments = qol_apps::shell_execute::join_args(&entry.exec_args);
        let wanted = Shortcut {
            target,
            arguments: &arguments,
            icon: &icon,
            description: &entry.description,
        };
        if !link_matches(&link, &wanted) {
            shortcut::write(&link, &wanted)?;
        }
    }
    remove_stale(dir, LINK_EXTENSION, names.iter().map(String::as_str));
    remove_stale(
        icons_dir,
        ICON_EXTENSION,
        icons.kept.iter().map(String::as_str),
    );
    Ok(())
}

fn link_matches(link: &Path, wanted: &Shortcut<'_>) -> bool {
    let Some(existing) = ShellLink::read(link) else {
        return false;
    };
    let LinkTarget::Path(target) = existing.target(link, env_var) else {
        return false;
    };
    paths_equal_canonicalized(&target, wanted.target)
        && existing.arguments.as_deref().unwrap_or_default() == wanted.arguments
        && existing.description.as_deref().unwrap_or_default() == wanted.description
        && existing
            .icon_location
            .is_some_and(|icon| paths_equal_canonicalized(Path::new(&icon), wanted.icon))
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn remove_stale<'a>(dir: &Path, extension: &str, keep: impl IntoIterator<Item = &'a str>) {
    let keep: HashSet<String> = keep.into_iter().map(str::to_lowercase).collect();
    let Ok(listing) = std::fs::read_dir(dir) else {
        return;
    };
    for path in listing.flatten().map(|item| item.path()) {
        let ours = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension));
        let kept = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| keep.contains(&name.to_lowercase()));
        if ours && !kept {
            if let Err(error) = std::fs::remove_file(&path) {
                log::warn!(
                    "launcher_apps: failed to remove {}: {error}",
                    path.display()
                );
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AppTarget {
    Path(PathBuf),
    AppUserModelId(String),
}

fn resolve(app: &AppRef, app_paths: impl Fn(&str) -> Option<String>) -> Option<AppTarget> {
    match app {
        AppRef::BundleId { id } => {
            let id = id.trim();
            (!id.is_empty()).then(|| AppTarget::AppUserModelId(id.to_string()))
        }
        AppRef::Path { path } => existing_path(path).map(AppTarget::Path),
        AppRef::Name { name } => {
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            qol_process::locate(name)
                .ok()
                .or_else(|| existing_path(&app_paths(name)?))
                .map(AppTarget::Path)
        }
    }
}

fn existing_path(raw: &str) -> Option<PathBuf> {
    let unquoted = raw.trim().trim_matches('"').trim();
    if unquoted.is_empty() {
        return None;
    }
    let path = PathBuf::from(expand_environment(unquoted, env_var)?);
    path.exists().then_some(path)
}

fn registered_app_path(name: &str) -> Option<String> {
    let keys = [name.to_string(), format!("{name}.exe")];
    [Hive::CurrentUser, Hive::LocalMachine]
        .into_iter()
        .flat_map(|hive| keys.iter().map(move |key| (hive, key)))
        .find_map(|(hive, key)| {
            registry::read_string(hive, &format!(r"{APP_PATHS_KEY}\{key}"), "", View::Default)
                .ok()
                .flatten()
                .filter(|value| !value.trim().is_empty())
        })
}

fn carries_own_icon(path: &Path) -> bool {
    let exe = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !exe || !path.is_file() {
        return false;
    }
    let wide = wide_nul(path);
    unsafe { ExtractIconExW(wide.as_ptr(), -1, null_mut(), null_mut(), 0) > 0 }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

struct InstalledLinks<'a> {
    roots: &'a [AppRoot],
    own: &'a Path,
    targets: Option<Vec<(PathBuf, PathBuf)>>,
}

impl<'a> InstalledLinks<'a> {
    fn new(roots: &'a [AppRoot], own: &'a Path) -> Self {
        Self {
            roots,
            own,
            targets: None,
        }
    }

    fn link_to(&mut self, target: &Path) -> Option<PathBuf> {
        let (roots, own) = (self.roots, self.own);
        let target = canonical(target);
        self.targets
            .get_or_insert_with(|| link_targets(roots, own))
            .iter()
            .find(|(_, linked)| *linked == target)
            .map(|(link, _)| link.clone())
    }
}

fn link_targets(roots: &[AppRoot], own: &Path) -> Vec<(PathBuf, PathBuf)> {
    let own = canonical(own);
    roots
        .iter()
        .flat_map(qol_apps::start_menu::shortcut_paths)
        .filter(|link| !canonical(link).starts_with(&own))
        .filter_map(|link| {
            let LinkTarget::Path(target) = ShellLink::read(&link)?.target(&link, env_var) else {
                return None;
            };
            Some((link, canonical(&target)))
        })
        .collect()
}

struct IconFiles<'a> {
    dir: &'a Path,
    installed: InstalledLinks<'a>,
    marks: HashMap<Mark, PathBuf>,
    kept: HashSet<String>,
}

impl<'a> IconFiles<'a> {
    fn new(dir: &'a Path, installed: InstalledLinks<'a>) -> Self {
        Self {
            dir,
            installed,
            marks: HashMap::new(),
            kept: HashSet::new(),
        }
    }

    fn location(&mut self, icon: &LauncherIcon, marks: &MarkFiles, link: &Path) -> Result<PathBuf> {
        let mark = match icon {
            LauncherIcon::Mark(mark) => *mark,
            LauncherIcon::TargetApp(app) => match self.app_icon(app, link)? {
                Some(path) => return Ok(path),
                None => Mark::App,
            },
        };
        if let Some(path) = self.marks.get(&mark) {
            return Ok(path.clone());
        }
        let svg = marks.entry_svg(mark);
        let pngs = MARK_SIZES
            .iter()
            .map(|&size| {
                super::raster::svg_png(&svg, size)
                    .map(|png| (size, png))
                    .ok_or_else(|| anyhow!("Failed to render the {} mark", mark.name()))
            })
            .collect::<Result<Vec<_>>>()?;
        let path = self.write(mark.name(), &pngs)?;
        self.marks.insert(mark, path.clone());
        Ok(path)
    }

    fn app_icon(&mut self, app: &AppRef, link: &Path) -> Result<Option<PathBuf>> {
        match resolve(app, registered_app_path) {
            Some(AppTarget::AppUserModelId(id)) => {
                match qol_app_icon::icon_png_for_bundle_id(&id, APP_ICON_PIXELS) {
                    Some(png) => self.write_target_app(png).map(Some),
                    None => Ok(self.last_good(link)),
                }
            }
            Some(AppTarget::Path(path)) => self.path_icon(&path),
            None => Ok(self.last_good(link)),
        }
    }

    fn path_icon(&mut self, path: &Path) -> Result<Option<PathBuf>> {
        if carries_own_icon(path) {
            return Ok(Some(path.to_path_buf()));
        }
        let png = self
            .installed
            .link_to(path)
            .and_then(|link| qol_app_icon::icon_png_for_path(&link, APP_ICON_PIXELS))
            .or_else(|| qol_app_icon::icon_png_for_path(path, APP_ICON_PIXELS));
        png.map(|png| self.write_target_app(png)).transpose()
    }

    fn last_good(&mut self, link: &Path) -> Option<PathBuf> {
        let location = PathBuf::from(ShellLink::read(link)?.icon_location?);
        let name = location.file_name()?.to_str()?.to_string();
        let ours = is_target_app_icon(&name)
            && location
                .parent()
                .is_some_and(|parent| paths_equal_canonicalized(parent, self.dir))
            && location.is_file();
        if !ours {
            return None;
        }
        self.kept.insert(name);
        Some(location)
    }

    fn write_target_app(&mut self, png: Vec<u8>) -> Result<PathBuf> {
        self.write(TARGET_APP_STEM, &[(APP_ICON_PIXELS as u32, png)])
    }

    fn write(&mut self, stem: &str, pngs: &[(u32, Vec<u8>)]) -> Result<PathBuf> {
        let images: Vec<(u32, &[u8])> = pngs
            .iter()
            .map(|(size, png)| (*size, png.as_slice()))
            .collect();
        let ico = ico_from_pngs(&images);
        let digest: String = Sha256::digest(&ico)[..6]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let name = format!("{stem}-{digest}.{ICON_EXTENSION}");
        let path = self.dir.join(&name);
        if !path.is_file() {
            std::fs::write(&path, &ico)
                .with_context(|| format!("Failed to write {}", path.display()))?;
        }
        self.kept.insert(name);
        Ok(path)
    }
}

fn is_target_app_icon(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with(&format!("{TARGET_APP_STEM}-"))
        && lower.ends_with(&format!(".{ICON_EXTENSION}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(file_stem: &str, display_name: &str, icon: LauncherIcon) -> LauncherEntry {
        LauncherEntry {
            file_stem: file_stem.into(),
            display_name: display_name.into(),
            description: format!("QoL: {display_name}"),
            bundle_id: String::new(),
            exec_args: vec!["exec".into(), "shortcut".into(), file_stem.into()],
            shortcut_action: None,
            icon,
            window_class: None,
        }
    }

    fn mark(file_stem: &str, display_name: &str) -> LauncherEntry {
        entry(file_stem, display_name, LauncherIcon::Mark(Mark::Shortcuts))
    }

    fn system_program(name: &str) -> PathBuf {
        PathBuf::from(std::env::var("SystemRoot").unwrap())
            .join("System32")
            .join(name)
    }

    fn file_name(path: &Path) -> &str {
        path.file_name().and_then(|name| name.to_str()).unwrap()
    }

    #[test]
    fn sync_writes_one_link_per_entry_and_prunes_only_its_own_stale_files() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Programs").join("QoL");
        let icons = temp.path().join("icons");
        let target = temp.path().join("bin").join("qol-tray.exe");
        let app = temp.path().join("bin").join("app.exe");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, b"MZ").unwrap();
        std::fs::write(&app, b"MZ").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(dir.join("Retired.lnk"), b"old").unwrap();
        std::fs::write(dir.join("desktop.ini"), b"keep").unwrap();
        std::fs::write(icons.join("retired-000000000000.ico"), b"old").unwrap();
        let marks = MarkFiles::in_dir(temp.path().join("marks"), 0);
        let entries = [
            mark("command-add", "QoL \u{203a} Add Shortcut"),
            entry(
                "shortcut-app",
                "My App",
                LauncherIcon::TargetApp(AppRef::Path {
                    path: app.display().to_string(),
                }),
            ),
        ];

        sync_into(&dir, &icons, &[], &entries, &target, &marks).unwrap();

        let canonical = |path: &Path| std::fs::canonicalize(path).unwrap();
        let read = |name: &str| ShellLink::read(&dir.join(name)).expect(name);
        let added = read("QoL \u{203a} Add Shortcut.lnk");
        assert_eq!(
            added.arguments.as_deref(),
            Some("exec shortcut command-add")
        );
        assert_eq!(
            added.description.as_deref(),
            Some("QoL: QoL \u{203a} Add Shortcut")
        );
        let mark_icon = PathBuf::from(added.icon_location.unwrap());
        assert_eq!(canonical(mark_icon.parent().unwrap()), canonical(&icons));
        assert!(std::fs::read(&mark_icon)
            .unwrap()
            .starts_with(&[0, 0, 1, 0]));
        let app_icon = PathBuf::from(read("My App.lnk").icon_location.unwrap());
        assert_eq!(canonical(app_icon.parent().unwrap()), canonical(&icons));
        assert!(is_target_app_icon(file_name(&app_icon)), "{app_icon:?}");
        assert!(std::fs::read(&app_icon).unwrap().starts_with(&[0, 0, 1, 0]));
        assert!(!dir.join("Retired.lnk").exists());
        assert!(dir.join("desktop.ini").exists());
        assert!(!icons.join("retired-000000000000.ico").exists());

        let written = std::fs::metadata(dir.join("My App.lnk"))
            .unwrap()
            .modified()
            .unwrap();
        sync_into(&dir, &icons, &[], &entries, &target, &marks).unwrap();
        let rewritten = std::fs::metadata(dir.join("My App.lnk"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(written, rewritten);
        assert!(mark_icon.is_file());
        assert!(app_icon.is_file());
    }

    #[test]
    fn app_refs_resolve_to_one_existing_target() {
        let temp_root = PathBuf::from(std::env::var("TEMP").unwrap());
        let temp = tempfile::tempdir_in(&temp_root).unwrap();
        let script = temp.path().join("a b.bat");
        std::fs::write(&script, "@echo off").unwrap();
        let folder = temp.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        let under_temp = script
            .strip_prefix(&temp_root)
            .unwrap()
            .display()
            .to_string();
        let shown = script.display().to_string();
        let missing = temp.path().join("missing.bat").display().to_string();
        let registered = format!("\"{shown}\"");
        let app_paths = |name: &str| match name {
            "registered-app" => Some(registered.clone()),
            "stale-app" => Some(missing.clone()),
            _ => None,
        };
        let path = |raw: String| AppRef::Path { path: raw };
        let name = |raw: &str| AppRef::Name { name: raw.into() };
        let found = |path: &Path| Some(AppTarget::Path(canonical(path)));
        let cases = [
            ("plain path", path(shown.clone()), found(&script)),
            (
                "quoted path",
                path(format!(" \"{shown}\" ")),
                found(&script),
            ),
            (
                "path under %TEMP%",
                path(format!(r"%TEMP%\{under_temp}")),
                found(&script),
            ),
            ("folder", path(folder.display().to_string()), found(&folder)),
            ("missing path", path(missing.clone()), None),
            (
                "undefined variable",
                path(r"%QOL_UNDEFINED_TEST_VAR%\a.bat".into()),
                None,
            ),
            ("blank path", path("  ".into()), None),
            (
                "name on PATH",
                name("cmd"),
                found(&system_program("cmd.exe")),
            ),
            ("name in App Paths", name("registered-app"), found(&script)),
            ("App Paths entry pointing nowhere", name("stale-app"), None),
            ("unknown name", name("qol-unknown-test-app"), None),
            ("blank name", name(" "), None),
            (
                "app user model id",
                AppRef::BundleId {
                    id: " Vendor.App_0000!App ".into(),
                },
                Some(AppTarget::AppUserModelId("Vendor.App_0000!App".into())),
            ),
            (
                "blank app user model id",
                AppRef::BundleId { id: String::new() },
                None,
            ),
        ];
        for (label, app, expected) in cases {
            let resolved = resolve(&app, &app_paths).map(|target| match target {
                AppTarget::Path(path) => AppTarget::Path(canonical(&path)),
                AppTarget::AppUserModelId(id) => AppTarget::AppUserModelId(id),
            });
            assert_eq!(resolved, expected, "{label}");
        }
    }

    #[test]
    fn resolved_targets_get_their_own_icon_and_unresolved_ones_none() {
        enum Expected {
            Location(PathBuf),
            WrittenIcon,
            Nothing,
        }
        let temp = tempfile::tempdir().unwrap();
        let icons = temp.path().join("icons");
        let own = temp.path().join("Programs").join("QoL");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        let script = temp.path().join("tool.bat");
        std::fs::write(&script, "@echo off").unwrap();
        let stub = temp.path().join("stub.exe");
        std::fs::write(&stub, b"MZ").unwrap();
        let folder = temp.path().join("folder");
        std::fs::create_dir(&folder).unwrap();
        let path = |path: &Path| AppRef::Path {
            path: path.display().to_string(),
        };
        let cases = [
            (
                "exe with its own icon, found by name",
                AppRef::Name { name: "cmd".into() },
                Expected::Location(system_program("cmd.exe")),
            ),
            ("script", path(&script), Expected::WrittenIcon),
            ("exe without an icon", path(&stub), Expected::WrittenIcon),
            ("folder", path(&folder), Expected::WrittenIcon),
            (
                "missing target with no earlier link",
                path(&temp.path().join("gone.bat")),
                Expected::Nothing,
            ),
        ];
        let mut files = IconFiles::new(&icons, InstalledLinks::new(&[], &own));
        for (label, app, expected) in cases {
            let icon = files.app_icon(&app, &own.join("Entry.lnk")).unwrap();
            match expected {
                Expected::Location(want) => {
                    assert_eq!(
                        icon.map(|icon| canonical(&icon)),
                        Some(canonical(&want)),
                        "{label}"
                    );
                }
                Expected::WrittenIcon => {
                    let icon = icon.unwrap_or_else(|| panic!("{label}: no icon"));
                    assert_eq!(
                        canonical(icon.parent().unwrap()),
                        canonical(&icons),
                        "{label}"
                    );
                    assert!(is_target_app_icon(file_name(&icon)), "{label}: {icon:?}");
                    assert!(
                        std::fs::read(&icon).unwrap().starts_with(&[0, 0, 1, 0]),
                        "{label}"
                    );
                }
                Expected::Nothing => assert_eq!(icon, None, "{label}"),
            }
        }
    }

    #[test]
    fn a_target_borrows_the_icon_of_its_start_menu_link_outside_the_qol_folder() {
        let temp = tempfile::tempdir().unwrap();
        let programs = temp.path().join("Programs");
        let own = programs.join("QoL");
        let icons = temp.path().join("icons");
        std::fs::create_dir_all(&icons).unwrap();
        let script = temp.path().join("bin").join("tool.bat");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        std::fs::write(&script, "@echo off").unwrap();
        let cmd = system_program("cmd.exe");
        let link_to_script = |link: &Path| {
            shortcut::write(
                link,
                &Shortcut {
                    target: &script,
                    arguments: "",
                    icon: &cmd,
                    description: "Tool",
                },
            )
            .unwrap();
        };
        let roots = [AppRoot {
            path: programs.clone(),
            max_depth: 4,
        }];
        let app = AppRef::Path {
            path: script.display().to_string(),
        };
        let icon_bytes = |roots: &[AppRoot]| {
            let mut files = IconFiles::new(&icons, InstalledLinks::new(roots, &own));
            let icon = files
                .app_icon(&app, &own.join("Entry.lnk"))
                .unwrap()
                .expect("the script has an icon");
            std::fs::read(icon).unwrap()
        };
        let plain = icon_bytes(&[]);

        link_to_script(&own.join("Tool.lnk"));
        assert_eq!(icon_bytes(&roots), plain, "a QoL link is never borrowed");

        let installed = programs.join("Tools").join("Tool.lnk");
        link_to_script(&installed);
        let png = qol_app_icon::icon_png_for_path(&installed, APP_ICON_PIXELS).expect("renders");
        let borrowed = ico_from_pngs(&[(APP_ICON_PIXELS as u32, png.as_slice())]);
        assert_ne!(borrowed, plain);
        assert_eq!(icon_bytes(&roots), borrowed);
    }

    #[test]
    fn a_target_that_goes_missing_keeps_its_last_good_icon() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("Programs").join("QoL");
        let icons = temp.path().join("icons");
        let bin = temp.path().join("bin");
        let target = bin.join("qol-tray.exe");
        let script = bin.join("tool.bat");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(&target, b"MZ").unwrap();
        std::fs::write(&script, "@echo off").unwrap();
        let marks = MarkFiles::in_dir(temp.path().join("marks"), 0);
        let app = |path: &Path| {
            LauncherIcon::TargetApp(AppRef::Path {
                path: path.display().to_string(),
            })
        };
        let entries = [
            entry("shortcut-tool", "Tool", app(&script)),
            entry("shortcut-gone", "Gone", app(&bin.join("gone.bat"))),
        ];
        let icon_of = |name: &str| {
            let link = ShellLink::read(&dir.join(name)).expect(name);
            PathBuf::from(link.icon_location.expect(name))
        };

        sync_into(&dir, &icons, &[], &entries, &target, &marks).unwrap();
        let good = icon_of("Tool.lnk");
        let never_found = icon_of("Gone.lnk");
        assert!(is_target_app_icon(file_name(&good)), "{good:?}");
        assert!(
            !is_target_app_icon(file_name(&never_found)),
            "{never_found:?}"
        );

        std::fs::remove_file(&script).unwrap();
        sync_into(&dir, &icons, &[], &entries, &target, &marks).unwrap();

        assert_eq!(canonical(&icon_of("Tool.lnk")), canonical(&good));
        assert!(good.is_file());
        assert_eq!(canonical(&icon_of("Gone.lnk")), canonical(&never_found));
    }
}
