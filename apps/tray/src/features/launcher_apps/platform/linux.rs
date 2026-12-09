use super::super::icon::{LauncherIcon, MarkFiles};
use super::super::LauncherEntry;
use crate::platform::linux::INSTALLER_DESKTOP_ENTRIES;
use crate::shortcuts::model::AppRef;
use anyhow::{Context, Result};
use qol_apps::desktop::{escape_desktop_entry_value, format_desktop_exec_command, DesktopExecArg};
use qol_apps::icon_theme::IconTheme;
use qol_apps::DesktopIcon;
use qol_host_defaults::handler::backends::desktop_entry::OPENER_ID;
use qol_theme::Mark;
use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const DESKTOP_PREFIX: &str = "qol-";
const LAUNCHERS: [&str; 17] = [
    "env",
    "flatpak",
    "snap",
    "sh",
    "bash",
    "dash",
    "zsh",
    "java",
    "wine",
    "mono",
    "node",
    "perl",
    "ruby",
    "sudo",
    "pkexec",
    "xdg-open",
    "gtk-launch",
];

pub(super) fn sync(entries: &[LauncherEntry], target: &Path, marks: &MarkFiles) -> Result<()> {
    let dir = apps_dir()?;
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create applications dir {}", dir.display()))?;

    let expected: HashSet<String> = entries.iter().map(desktop_filename).collect();

    let found = OnceCell::new();
    for entry in entries {
        let icon = icon_value(&entry.icon, marks, || found.get_or_init(TargetIcons::scan));
        write_desktop_file(&dir, entry, target, &icon)?;
    }

    clean_stale(&dir, &expected)?;
    Ok(())
}

pub(super) fn apps_dir() -> Result<PathBuf> {
    Ok(crate::paths::xdg_data_home()?.join("applications"))
}

pub(super) fn publish_synced() {
    use qol_runtime::protocol::RuntimeEvent;

    match apps_dir() {
        Ok(dir) => crate::runtime::publish(&[RuntimeEvent::LauncherAppsSynced { dir }]),
        Err(error) => log::warn!("launcher_apps: skipping LauncherAppsSynced: {error:#}"),
    }
}

fn desktop_filename(entry: &LauncherEntry) -> String {
    format!("{}{}.desktop", DESKTOP_PREFIX, entry.file_stem)
}

struct TargetIcons {
    entries: Vec<DesktopIcon>,
    theme: IconTheme,
}

impl TargetIcons {
    fn scan() -> Self {
        Self {
            entries: qol_apps::desktop::linux_app_roots()
                .iter()
                .flat_map(qol_apps::desktop::scan_desktop_icons)
                .collect(),
            theme: IconTheme::load(),
        }
    }
}

fn icon_value<'a>(
    icon: &LauncherIcon,
    marks: &MarkFiles,
    found: impl FnOnce() -> &'a TargetIcons,
) -> String {
    let mark = match icon {
        LauncherIcon::Mark(mark) => *mark,
        LauncherIcon::TargetApp(app) => match target_app_icon(app, found()) {
            Some(icon) => return icon,
            None => Mark::App,
        },
    };
    marks
        .app_path(mark)
        .unwrap_or_else(|| marks.path(mark))
        .display()
        .to_string()
}

fn target_app_icon(app: &AppRef, found: &TargetIcons) -> Option<String> {
    let (AppRef::BundleId { id: program }
    | AppRef::Path { path: program }
    | AppRef::Name { name: program }) = app;
    let paths = program_paths(program.trim());
    let mut names: Vec<&str> = Vec::new();
    for name in paths.iter().filter_map(|path| file_name(path)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    borrowed_icon(&paths, &names, &found.entries).or_else(|| {
        names
            .iter()
            .find(|name| found.theme.find(name).is_some())
            .map(|name| (*name).to_owned())
    })
}

fn program_paths(program: &str) -> Vec<PathBuf> {
    let given = PathBuf::from(program);
    let located = (!program.is_empty() && !program.contains('/'))
        .then(|| qol_process::locate(program).ok())
        .flatten();
    let mut paths = vec![given];
    paths.extend(located);
    let targets: Vec<PathBuf> = paths
        .iter()
        .filter(|path| path.is_absolute())
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    for target in targets {
        if !paths.contains(&target) {
            paths.push(target);
        }
    }
    paths
}

fn borrowed_icon(paths: &[PathBuf], names: &[&str], entries: &[DesktopIcon]) -> Option<String> {
    entries
        .iter()
        .filter(|entry| {
            !file_name(&entry.path).is_some_and(|name| name.starts_with(DESKTOP_PREFIX))
        })
        .filter_map(|entry| Some((match_rank(entry, paths, names)?, entry)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, entry)| entry.icon.clone())
}

fn match_rank(entry: &DesktopIcon, paths: &[PathBuf], names: &[&str]) -> Option<(usize, usize)> {
    let program = entry
        .exec
        .iter()
        .map(String::as_str)
        .find(|token| *token != "env" && !token.contains('='))
        .map(Path::new);
    if program
        .is_some_and(|program| program.is_absolute() && paths.iter().any(|path| path == program))
    {
        return Some((0, 0));
    }
    let stem = entry.path.file_stem().and_then(|stem| stem.to_str());
    let by_program = program
        .and_then(file_name)
        .filter(|program| !is_launcher(program))
        .and_then(|program| names.iter().position(|name| *name == program))
        .map(|at| (1, at));
    let by_file = names
        .iter()
        .position(|name| {
            stem.is_some_and(|stem| stem == *name || stem == format!("{name}_{name}"))
                || entry
                    .exec
                    .iter()
                    .any(|token| token.strip_prefix("--command=") == Some(*name))
        })
        .map(|at| (2, at));
    by_program.or(by_file)
}

fn is_launcher(program: &str) -> bool {
    LAUNCHERS.contains(&program) || program.starts_with("python")
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

fn write_desktop_file(dir: &Path, entry: &LauncherEntry, target: &Path, icon: &str) -> Result<()> {
    super::verify_target(entry, target)?;
    let exec_args = entry
        .exec_args
        .iter()
        .map(|arg| DesktopExecArg::Literal(arg.as_str()))
        .collect::<Vec<_>>();
    let exec = format_desktop_exec_command(target, &exec_args);
    let name = escape_desktop_entry_value(&entry.display_name);
    let comment = escape_desktop_entry_value(&entry.description);
    let icon = escape_desktop_entry_value(icon);

    let mut content = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={}\n\
         Comment={}\n\
         Exec={}\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=Utility;\n\
         StartupNotify=false\n",
        name, comment, exec, icon
    );
    if let Some(window_class) = &entry.window_class {
        content.push_str(&format!(
            "StartupWMClass={}\n",
            escape_desktop_entry_value(window_class)
        ));
    }

    let path = dir.join(desktop_filename(entry));
    write_executable(&path, &content)?;
    Ok(())
}

fn write_executable(path: &Path, content: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, content)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn is_kept_entry(name: &str) -> bool {
    name == OPENER_ID || INSTALLER_DESKTOP_ENTRIES.contains(&name)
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
        if !name_str.starts_with(DESKTOP_PREFIX) || !name_str.ends_with(".desktop") {
            continue;
        }
        if expected.contains(name_str) || is_kept_entry(name_str) {
            continue;
        }
        let _ = std::fs::remove_file(entry.path());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const ICON: &str = "/icons/link.svg";

    fn installed(dir: &Path, stem: &str, content: &str) -> Option<DesktopIcon> {
        let path = dir.join(format!("{stem}.desktop"));
        qol_apps::desktop::parse_desktop_icon_content(content, &path)
    }

    fn app(name: &str) -> LauncherIcon {
        LauncherIcon::TargetApp(AppRef::Name { name: name.into() })
    }

    fn path(path: &Path) -> LauncherIcon {
        LauncherIcon::TargetApp(AppRef::Path {
            path: path.display().to_string(),
        })
    }

    #[test]
    fn desktop_file_names_its_icon() {
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");
        std::fs::write(&binary, "").unwrap();

        write_desktop_file(tmp.path(), &entry(&["exec"]), &binary, ICON).unwrap();

        let content =
            std::fs::read_to_string(tmp.path().join("qol-shortcut-space.desktop")).unwrap();
        assert!(content.lines().any(|line| line == format!("Icon={ICON}")));
    }

    #[test]
    fn desktop_file_links_only_an_app_window_to_its_window_class() {
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");
        std::fs::write(&binary, "").unwrap();
        let app_window = LauncherEntry {
            file_stem: "shortcut-qol-explorer-open".to_string(),
            window_class: Some("qol-explorer".to_string()),
            ..entry(&["exec"])
        };

        write_desktop_file(tmp.path(), &app_window, &binary, ICON).unwrap();
        write_desktop_file(tmp.path(), &entry(&["exec"]), &binary, ICON).unwrap();

        let linked =
            std::fs::read_to_string(tmp.path().join("qol-shortcut-qol-explorer-open.desktop"))
                .unwrap();
        let plain = std::fs::read_to_string(tmp.path().join("qol-shortcut-space.desktop")).unwrap();
        assert!(linked
            .lines()
            .any(|line| line == "StartupWMClass=qol-explorer"));
        assert!(!plain.contains("StartupWMClass"));
    }

    #[test]
    fn mark_icons_point_at_the_mark_file() {
        let marks = MarkFiles::in_dir(PathBuf::from("/marks"), 0);

        let icon = icon_value(&LauncherIcon::Mark(Mark::Sound), &marks, || {
            unreachable!("a mark never scans installed apps")
        });

        assert_eq!(icon, "/marks/sound.svg");
    }

    #[test]
    fn a_mark_with_desktop_art_shows_that_art_in_every_entry() {
        let marks = MarkFiles::in_dir(PathBuf::from("/marks"), 0);
        let icon = icon_value(&LauncherIcon::Mark(Mark::Explorer), &marks, || {
            unreachable!("a mark never scans installed apps")
        });

        assert_eq!(icon, "/marks/explorer.app.svg");
    }

    #[test]
    fn target_apps_take_the_icon_of_their_program() {
        let tmp = TempDir::new().unwrap();
        let marks = MarkFiles::in_dir(PathBuf::from("/marks"), 0);
        let icons = tmp.path().join("icons");
        let index = icons.join("hicolor/index.theme");
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(
            &index,
            "[Icon Theme]\nDirectories=256x256/apps\n[256x256/apps]\nSize=256\nType=Fixed\n",
        )
        .unwrap();
        for name in ["qolzz-script", "qolzz-shared"] {
            let icon = icons.join(format!("hicolor/256x256/apps/{name}.png"));
            std::fs::create_dir_all(icon.parent().unwrap()).unwrap();
            std::fs::write(icon, "").unwrap();
        }
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("qolzz-script");
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let real = bin.join("qolzz-real-browser");
        std::fs::write(&real, "").unwrap();
        let alias = bin.join("qolzz-browser");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let shared = bin.join("qolzz-shared");
        std::fs::write(&shared, "").unwrap();

        let dir = tmp.path();
        let entry = |stem: &str, body: &str| {
            installed(dir, stem, &format!("[Desktop Entry]\nName={stem}\n{body}"))
        };
        let found = TargetIcons {
            entries: [
                entry("qol-shortcut-zfox", "Exec=/usr/bin/qolzz-fox\nIcon=qol-own\n"),
                entry("org.zfox", "Exec=/usr/bin/qolzz-fox %u\nIcon=zfox\n"),
                entry("qolzz-kitten", "Exec=kitten-launcher\nIcon=kitten-icon\n"),
                entry("hidden-menu", "NoDisplay=true\nExec=qolzz-quiet\nIcon=quiet-icon\n"),
                entry("gone", "Hidden=true\nExec=qolzz-gone\nIcon=gone-icon\n"),
                entry(
                    "qolzz-snap_qolzz-snap",
                    "Exec=env BAMF_DESKTOP_FILE_HINT=/x.desktop /snap/bin/qolzz-snap %U\nIcon=/snap/icon.png\n",
                ),
                entry(
                    "org.zink.Inkscape",
                    "Exec=/usr/bin/flatpak run --branch=stable --command=qolzz-ink org.zink.Inkscape\nIcon=org.zink.Inkscape\n",
                ),
                entry("browser", "Exec=qolzz-real-browser\nIcon=browser-icon\n"),
                entry("tool-a", "Exec=/opt/a/qolzz-tool\nIcon=a-tool\n"),
                entry("tool-b", "Exec=/opt/b/qolzz-tool\nIcon=b-tool\n"),
                entry(
                    "act",
                    "Exec=qolzz-act\nIcon=right\n[Desktop Action new]\nExec=qolzz-act --new\nIcon=wrong\n",
                ),
                entry("qolzz-shared", "Exec=qolzz-shared\nIcon=shared-entry\n"),
                entry("script-app", "Exec=python3 /opt/script-app.py\nIcon=script-app\n"),
            ]
            .into_iter()
            .flatten()
            .collect(),
            theme: IconTheme::from_dirs("hicolor", &[icons]),
        };

        let cases = [
            ("program name", app("qolzz-fox"), "zfox"),
            (
                "program path",
                path(Path::new("/opt/bin/qolzz-fox")),
                "zfox",
            ),
            ("entry file name", app("qolzz-kitten"), "kitten-icon"),
            ("menu-hidden entry", app("qolzz-quiet"), "quiet-icon"),
            ("hidden entry", app("qolzz-gone"), "/marks/app.svg"),
            ("snap env prefix", app("qolzz-snap"), "/snap/icon.png"),
            ("flatpak command", app("qolzz-ink"), "org.zink.Inkscape"),
            ("symlink target", path(&alias), "browser-icon"),
            (
                "full path first",
                path(Path::new("/opt/b/qolzz-tool")),
                "b-tool",
            ),
            ("entry group only", app("qolzz-act"), "right"),
            ("entry before theme", path(&shared), "shared-entry"),
            ("theme icon", path(&script), "qolzz-script"),
            ("nothing", app("qolzz-missing"), "/marks/app.svg"),
            (
                "interpreter of another entry",
                path(Path::new("/qolzz/none/python3")),
                "/marks/app.svg",
            ),
        ];
        for (case, icon, expected) in cases {
            assert_eq!(icon_value(&icon, &marks, || &found), expected, "{case}");
        }
    }

    fn entry(exec_args: &[&str]) -> LauncherEntry {
        LauncherEntry {
            file_stem: "shortcut-space".to_string(),
            display_name: "Open Space".to_string(),
            description: "QoL Shortcut: Open Space".to_string(),
            bundle_id: "com.qol-tools.shortcut.space".to_string(),
            exec_args: exec_args.iter().map(|arg| arg.to_string()).collect(),
            shortcut_action: None,
            icon: LauncherIcon::Mark(Mark::Link),
            window_class: None,
        }
    }

    #[test]
    fn desktop_file_quotes_binary_and_literal_args() {
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");
        std::fs::write(&binary, "").unwrap();

        write_desktop_file(
            tmp.path(),
            &entry(&["exec", "shortcut id", "path%to%tool"]),
            &binary,
            ICON,
        )
        .unwrap();

        let content =
            std::fs::read_to_string(tmp.path().join("qol-shortcut-space.desktop")).unwrap();
        assert!(content.lines().any(|line| {
            line == format!(
                "Exec=\"{}\" \"exec\" \"shortcut id\" \"path%%to%%tool\"",
                binary.display()
            )
        }));
    }

    #[test]
    fn desktop_file_keeps_qol_tray_for_command_entries() {
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");
        std::fs::write(&binary, "").unwrap();
        let command_entry = LauncherEntry {
            file_stem: "command-shortcuts-add".to_string(),
            display_name: "Add Shortcut".to_string(),
            description: String::new(),
            bundle_id: String::new(),
            exec_args: vec!["open".into(), "shortcuts/add".into()],
            shortcut_action: None,
            icon: LauncherIcon::Mark(Mark::Shortcuts),
            window_class: None,
        };

        write_desktop_file(tmp.path(), &command_entry, &binary, ICON).unwrap();

        let content =
            std::fs::read_to_string(tmp.path().join("qol-command-shortcuts-add.desktop")).unwrap();
        assert!(content.lines().any(|line| {
            line == format!("Exec=\"{}\" \"open\" \"shortcuts/add\"", binary.display())
        }));
    }

    #[test]
    fn desktop_file_is_executable_so_cinnamon_runs_it_instead_of_opening_nemo() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");
        std::fs::write(&binary, "").unwrap();

        write_desktop_file(
            tmp.path(),
            &entry(&["exec", "shortcut", "id"]),
            &binary,
            ICON,
        )
        .unwrap();

        let mode = std::fs::metadata(tmp.path().join("qol-shortcut-space.desktop"))
            .unwrap()
            .permissions()
            .mode();
        assert!(
            mode & 0o111 != 0,
            "desktop entry must be executable, mode={mode:o}"
        );
    }

    #[test]
    fn stale_cleanup_keeps_the_installer_entries() {
        let dir = TempDir::new().unwrap();
        for name in INSTALLER_DESKTOP_ENTRIES
            .iter()
            .chain(&["qol-shortcut-gone.desktop", "qol-command-kept.desktop"])
        {
            std::fs::write(dir.path().join(name), "[Desktop Entry]\n").unwrap();
        }
        let expected = HashSet::from(["qol-command-kept.desktop".to_string()]);

        clean_stale(dir.path(), &expected).unwrap();

        for name in INSTALLER_DESKTOP_ENTRIES {
            assert!(dir.path().join(name).exists(), "{name} was removed");
        }
        assert!(dir.path().join("qol-command-kept.desktop").exists());
        assert!(!dir.path().join("qol-shortcut-gone.desktop").exists());
    }

    #[test]
    fn stale_cleanup_keeps_the_host_default_opener() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join(OPENER_ID), "[Desktop Entry]\n").unwrap();
        std::fs::write(
            dir.path().join("qol-shortcut-gone.desktop"),
            "[Desktop Entry]\n",
        )
        .unwrap();

        clean_stale(dir.path(), &HashSet::new()).unwrap();

        assert!(dir.path().join(OPENER_ID).exists());
        assert!(!dir.path().join("qol-shortcut-gone.desktop").exists());
    }

    #[test]
    fn desktop_file_refuses_a_missing_referenced_binary() {
        let tmp = TempDir::new().unwrap();
        let binary = tmp.path().join("qol-tray");

        let error = write_desktop_file(
            tmp.path(),
            &entry(&["exec", "shortcut", "id"]),
            &binary,
            ICON,
        )
        .unwrap_err();

        assert!(error.to_string().contains("missing binary"), "got: {error}");
        assert!(
            !tmp.path().join("qol-shortcut-space.desktop").exists(),
            "a dead desktop entry must not be written"
        );
    }

    #[test]
    fn apps_dir_stays_under_the_test_path_root() {
        let root = TempDir::new().unwrap();
        let _guard = crate::paths::push_test_path_root(root.path());

        assert_eq!(
            apps_dir().unwrap(),
            root.path().join("home/.local/share/applications")
        );
    }
}
