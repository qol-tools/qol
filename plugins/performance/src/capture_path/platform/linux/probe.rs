use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use qol_host_defaults::xdg::XdgDirs;
use qol_process::BoundedCommandOutput;

const SCREENCAST: &str = "org.freedesktop.impl.portal.ScreenCast";
const PORTALS: &str = "xdg-desktop-portal/portals";
const FRONTEND: &str = "xdg-desktop-portal";
const FRONTEND_PATHS: [&str; 2] = [
    "/usr/libexec/xdg-desktop-portal",
    "/usr/lib/xdg-desktop-portal",
];
const FRONTEND_TIMEOUT: Duration = Duration::from_secs(5);
const FRONTEND_OUTPUT_LIMIT: usize = 4096;
const LEFTOVERS: [(Base, &str); 3] = [
    (
        Base::ConfigHome,
        "systemd/user/xdg-desktop-portal.service.d/xcast.conf",
    ),
    (Base::DataHome, "xdg-desktop-portal/portals/xcast.portal"),
    (
        Base::DataHome,
        "dbus-1/services/org.freedesktop.impl.portal.desktop.xcast.service",
    ),
];

#[derive(Debug, Clone, Copy)]
enum Base {
    ConfigHome,
    DataHome,
}

pub(super) fn portal_dirs(dirs: &XdgDirs) -> Vec<PathBuf> {
    std::iter::once(&dirs.data_home)
        .chain(&dirs.data_dirs)
        .map(|dir| dir.join(PORTALS))
        .collect()
}

pub(super) fn other_backends(
    portal_dirs: &[PathBuf],
    desktops: &[String],
    own_bus: &str,
) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for dir in portal_dirs {
        for path in portal_files(dir)? {
            let Some(text) = read_portal(&path)? else {
                continue;
            };
            if offers_screencast(&text, desktops, own_bus) {
                found.push(file_name(&path));
            }
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

pub(super) fn offers_screencast(text: &str, desktops: &[String], own_bus: &str) -> bool {
    let portal = PortalEntry::parse(text);
    portal.interfaces.iter().any(|name| name == SCREENCAST)
        && portal.bus_name.as_deref() != Some(own_bus)
        && (portal.use_in.is_empty() || portal.use_in.iter().any(|name| desktops.contains(name)))
}

pub(super) fn leftovers(dirs: &XdgDirs) -> Vec<PathBuf> {
    LEFTOVERS
        .iter()
        .map(|(base, tail)| match base {
            Base::ConfigHome => dirs.config_home.join(tail),
            Base::DataHome => dirs.data_home.join(tail),
        })
        .filter(|path| path.symlink_metadata().is_ok())
        .collect()
}

pub(super) fn frontend_version() -> Result<String, String> {
    let known: Vec<PathBuf> = FRONTEND_PATHS.iter().map(PathBuf::from).collect();
    let path = qol_process::locate_with(FRONTEND, &known)
        .map_err(|_| format!("{FRONTEND} is not installed"))?;
    let mut command = Command::new(&path);
    qol_process::hide_console_window(&mut command);
    command.arg("--version");
    let output = qol_process::run_owned_with_output_timeout(
        command,
        FRONTEND_TIMEOUT,
        FRONTEND_OUTPUT_LIMIT,
    )
    .map_err(|error| format!("{} could not run: {error}", path.display()))?;
    let completed = match output {
        BoundedCommandOutput::Completed(completed) => completed,
        BoundedCommandOutput::TimedOut { .. } => {
            return Err(format!(
                "{} --version did not answer within {}s",
                path.display(),
                FRONTEND_TIMEOUT.as_secs()
            ))
        }
    };
    if !completed.status.success() {
        return Err(format!(
            "{} --version exited with {}",
            path.display(),
            completed.status
        ));
    }
    let stdout = String::from_utf8_lossy(completed.stdout.as_bytes());
    parse_version(&stdout).ok_or_else(|| {
        format!(
            "{} --version printed no version: {}",
            path.display(),
            stdout.trim()
        )
    })
}

pub(super) fn parse_version(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .find_map(|line| line.split_whitespace().last())
        .filter(|token| token.starts_with(|first: char| first.is_ascii_digit()))
        .map(str::to_string)
}

#[derive(Debug, Default)]
struct PortalEntry {
    bus_name: Option<String>,
    interfaces: Vec<String>,
    use_in: Vec<String>,
}

impl PortalEntry {
    fn parse(text: &str) -> Self {
        let mut entry = Self::default();
        let mut in_portal = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_portal = line == "[portal]";
                continue;
            }
            let Some((key, value)) = line.split_once('=').filter(|_| in_portal) else {
                continue;
            };
            match key.trim() {
                "DBusName" => entry.bus_name = Some(value.trim().to_string()),
                "Interfaces" => entry.interfaces = list(value, false),
                "UseIn" => entry.use_in = list(value, true),
                _ => {}
            }
        }
        entry
    }
}

fn list(value: &str, lowercase: bool) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(|item| {
            if lowercase {
                item.to_ascii_lowercase()
            } else {
                item.to_string()
            }
        })
        .collect()
}

fn portal_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{} could not be read: {error}", dir.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{} could not be read: {error}", dir.display()))?
            .path();
        if path
            .extension()
            .is_some_and(|extension| extension == "portal")
        {
            files.push(path);
        }
    }
    Ok(files)
}

fn read_portal(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN_BUS: &str = "org.example.own";

    fn desktops(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn xdg(root: &Path) -> XdgDirs {
        XdgDirs {
            config_home: root.join("config"),
            config_dirs: Vec::new(),
            data_home: root.join("data"),
            data_dirs: vec![root.join("system")],
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn a_portal_file_offers_screencast_only_when_it_applies_here() {
        let cases = [
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n",
                &["x-cinnamon"][..],
                true,
            ),
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.Screenshot;org.freedesktop.impl.portal.ScreenCast\nUseIn=X-Cinnamon;MATE;\n",
                &["x-cinnamon"][..],
                true,
            ),
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\nUseIn=gnome\n",
                &["x-cinnamon"][..],
                false,
            ),
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\nUseIn=gnome\n",
                &[][..],
                false,
            ),
            (
                "[portal]\nDBusName=org.example.own\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n",
                &["x-cinnamon"][..],
                false,
            ),
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.Screenshot;org.freedesktop.impl.portal.Settings;\n",
                &["x-cinnamon"][..],
                false,
            ),
            (
                "[portal]\nDBusName=org.example.a\nInterfaces=org.freedesktop.impl.portal.ScreenCastX;\n",
                &["x-cinnamon"][..],
                false,
            ),
            (
                "[other]\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n[portal]\nDBusName=org.example.a\n",
                &["x-cinnamon"][..],
                false,
            ),
            (
                "  [portal]  \n DBusName = org.example.a \n Interfaces = org.freedesktop.impl.portal.ScreenCast ; \n",
                &["x-cinnamon"][..],
                true,
            ),
            ("", &["x-cinnamon"][..], false),
        ];
        for (text, names, offers) in cases {
            assert_eq!(
                offers_screencast(text, &desktops(names), OWN_BUS),
                offers,
                "portal: {text:?} desktops: {names:?}"
            );
        }
    }

    #[test]
    fn other_backends_are_found_in_every_portal_folder_once() {
        let root = tempfile::tempdir().unwrap();
        let dirs = xdg(root.path());
        let screencast = "[portal]\nDBusName=org.example.cast\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n";
        write(
            &dirs.data_home.join(PORTALS).join("cast.portal"),
            screencast,
        );
        write(
            &dirs.data_dirs[0].join(PORTALS).join("cast.portal"),
            screencast,
        );
        write(
            &dirs.data_dirs[0].join(PORTALS).join("other.portal"),
            "[portal]\nDBusName=org.example.cast2\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n",
        );
        write(
            &dirs.data_dirs[0].join(PORTALS).join("gtk.portal"),
            "[portal]\nDBusName=org.example.gtk\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n",
        );
        write(
            &dirs.data_dirs[0].join(PORTALS).join("notes.txt"),
            screencast,
        );
        write(
            &dirs.data_home.join(PORTALS).join("own.portal"),
            "[portal]\nDBusName=org.example.own\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n",
        );

        let found = other_backends(&portal_dirs(&dirs), &desktops(&["x-cinnamon"]), OWN_BUS);

        assert_eq!(
            found,
            Ok(vec!["cast.portal".to_string(), "other.portal".to_string()])
        );
    }

    #[test]
    fn missing_portal_folders_and_broken_links_mean_no_backend() {
        let root = tempfile::tempdir().unwrap();
        let dirs = xdg(root.path());
        let portals = dirs.data_home.join(PORTALS);
        fs::create_dir_all(&portals).unwrap();
        std::os::unix::fs::symlink(root.path().join("gone.portal"), portals.join("gone.portal"))
            .unwrap();

        let found = other_backends(&portal_dirs(&dirs), &desktops(&["x-cinnamon"]), OWN_BUS);

        assert_eq!(found, Ok(Vec::new()));
    }

    #[test]
    fn leftovers_name_each_file_of_the_proof_of_concept_that_is_present() {
        let root = tempfile::tempdir().unwrap();
        let dirs = xdg(root.path());
        assert!(leftovers(&dirs).is_empty());

        let dropin = dirs
            .config_home
            .join("systemd/user/xdg-desktop-portal.service.d/xcast.conf");
        write(&dropin, "[Service]\n");
        assert_eq!(leftovers(&dirs), vec![dropin.clone()]);

        let portal = dirs
            .data_home
            .join("xdg-desktop-portal/portals/xcast.portal");
        write(
            &dirs
                .data_home
                .join("xdg-desktop-portal/portals/xcast.portal.disabled-1"),
            "",
        );
        std::os::unix::fs::symlink(root.path().join("gone"), &portal).unwrap();
        assert_eq!(leftovers(&dirs), vec![dropin, portal]);
    }

    #[test]
    fn the_frontend_version_is_the_last_word_of_its_first_line() {
        let cases = [
            ("xdg-desktop-portal 1.20.0\n", Some("1.20.0")),
            ("xdg-desktop-portal 1.22.1", Some("1.22.1")),
            ("\n\nxdg-desktop-portal 1.18.4\n", Some("1.18.4")),
            ("xdg-desktop-portal\n", None),
            ("", None),
            ("version unknown\n", None),
        ];
        for (stdout, version) in cases {
            assert_eq!(
                parse_version(stdout).as_deref(),
                version,
                "stdout: {stdout:?}"
            );
        }
    }
}
