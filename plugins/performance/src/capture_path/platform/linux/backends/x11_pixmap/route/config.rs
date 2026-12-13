use std::iter::once;
use std::path::{Path, PathBuf};

use qol_host_defaults::xdg::XdgDirs;

pub(super) const GENERAL: &str = "portals.conf";
pub(super) const IMPL_SCREENCAST: &str = "org.freedesktop.impl.portal.ScreenCast";
const SUBDIR: &str = "xdg-desktop-portal";
const PREFERRED: &str = "[preferred]";

pub(super) fn search_dirs(dirs: &XdgDirs, sysconf: &Path, datadir: &Path) -> Vec<PathBuf> {
    once(dirs.config_home.join(SUBDIR))
        .chain(dirs.config_dirs.iter().map(|dir| dir.join(SUBDIR)))
        .chain(once(sysconf.to_path_buf()))
        .chain(once(dirs.data_home.join(SUBDIR)))
        .chain(dirs.data_dirs.iter().map(|dir| dir.join(SUBDIR)))
        .chain(once(datadir.to_path_buf()))
        .collect()
}

pub(super) fn find(search_dirs: &[PathBuf], desktops: &[String]) -> Option<PathBuf> {
    search_dirs.iter().find_map(|dir| {
        desktops
            .iter()
            .map(|desktop| dir.join(format!("{desktop}-{GENERAL}")))
            .chain(once(dir.join(GENERAL)))
            .find(|path| path.is_file())
    })
}

pub(super) fn generate(source: Option<&str>, portal_name: &str) -> String {
    let line = format!("{IMPL_SCREENCAST}={portal_name};");
    let mut lines: Vec<String> = Vec::new();
    let mut in_preferred = false;
    let mut placed = false;
    for raw in source.unwrap_or_default().lines() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') {
            if in_preferred && !placed {
                place(&mut lines, &line);
                placed = true;
            }
            in_preferred = trimmed == PREFERRED;
            lines.push(raw.to_string());
            continue;
        }
        if in_preferred && key_of(trimmed) == Some(IMPL_SCREENCAST) {
            continue;
        }
        lines.push(raw.to_string());
    }
    if in_preferred && !placed {
        place(&mut lines, &line);
        placed = true;
    }
    if !placed {
        if lines.iter().any(|existing| !existing.trim().is_empty()) {
            trim_trailing_blank(&mut lines);
            lines.push(String::new());
        } else {
            lines.clear();
        }
        lines.push(PREFERRED.to_string());
        lines.push(line);
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn place(lines: &mut Vec<String>, line: &str) {
    let after_last_text = lines
        .iter()
        .rposition(|existing| !existing.trim().is_empty())
        .map_or(0, |index| index + 1);
    lines.insert(after_last_text, line.to_string());
}

fn trim_trailing_blank(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|last| last.trim().is_empty()) {
        lines.pop();
    }
}

fn key_of(line: &str) -> Option<&str> {
    if line.starts_with('#') {
        return None;
    }
    line.split_once('=').map(|(key, _)| key.trim())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const NAME: &str = "own";

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn fixture(root: &Path) -> (XdgDirs, PathBuf, PathBuf) {
        let dirs = XdgDirs {
            config_home: root.join("home/.config"),
            config_dirs: vec![root.join("etc/xdg"), root.join("etc/xdg2")],
            data_home: root.join("home/.local/share"),
            data_dirs: vec![root.join("usr/local/share"), root.join("usr/share")],
        };
        (
            dirs,
            root.join("etc/xdg-desktop-portal"),
            root.join("datadir/xdg-desktop-portal"),
        )
    }

    #[test]
    fn the_config_is_the_one_the_frontend_would_have_read() {
        let desktops = vec!["x-cinnamon".to_string(), "gnome".to_string()];
        let cases: [(&[&str], Option<&str>); 12] = [
            (&[], None),
            (
                &["datadir/xdg-desktop-portal/portals.conf"],
                Some("datadir/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "datadir/xdg-desktop-portal/portals.conf",
                    "usr/share/xdg-desktop-portal/gnome-portals.conf",
                ],
                Some("usr/share/xdg-desktop-portal/gnome-portals.conf"),
            ),
            (
                &[
                    "usr/share/xdg-desktop-portal/gnome-portals.conf",
                    "usr/local/share/xdg-desktop-portal/portals.conf",
                ],
                Some("usr/local/share/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "usr/local/share/xdg-desktop-portal/portals.conf",
                    "home/.local/share/xdg-desktop-portal/portals.conf",
                ],
                Some("home/.local/share/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "home/.local/share/xdg-desktop-portal/x-cinnamon-portals.conf",
                    "etc/xdg-desktop-portal/portals.conf",
                ],
                Some("etc/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "etc/xdg-desktop-portal/portals.conf",
                    "etc/xdg2/xdg-desktop-portal/gnome-portals.conf",
                ],
                Some("etc/xdg2/xdg-desktop-portal/gnome-portals.conf"),
            ),
            (
                &[
                    "etc/xdg2/xdg-desktop-portal/x-cinnamon-portals.conf",
                    "etc/xdg/xdg-desktop-portal/portals.conf",
                ],
                Some("etc/xdg/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "etc/xdg/xdg-desktop-portal/x-cinnamon-portals.conf",
                    "home/.config/xdg-desktop-portal/portals.conf",
                ],
                Some("home/.config/xdg-desktop-portal/portals.conf"),
            ),
            (
                &[
                    "home/.config/xdg-desktop-portal/portals.conf",
                    "home/.config/xdg-desktop-portal/gnome-portals.conf",
                ],
                Some("home/.config/xdg-desktop-portal/gnome-portals.conf"),
            ),
            (
                &[
                    "home/.config/xdg-desktop-portal/gnome-portals.conf",
                    "home/.config/xdg-desktop-portal/x-cinnamon-portals.conf",
                ],
                Some("home/.config/xdg-desktop-portal/x-cinnamon-portals.conf"),
            ),
            (
                &[
                    "home/.config/xdg-desktop-portal/mate-portals.conf",
                    "home/.config/xdg-desktop-portal/X-Cinnamon-portals.conf",
                    "usr/share/xdg-desktop-portal/portals.conf",
                ],
                Some("usr/share/xdg-desktop-portal/portals.conf"),
            ),
        ];
        for (files, expected) in cases {
            let root = tempfile::tempdir().unwrap();
            for file in files {
                write(&root.path().join(file), "[preferred]\n");
            }
            let (dirs, sysconf, datadir) = fixture(root.path());
            let found = find(&search_dirs(&dirs, &sysconf, &datadir), &desktops);
            assert_eq!(
                found,
                expected.map(|tail| root.path().join(tail)),
                "files: {files:?}"
            );
        }
    }

    #[test]
    fn a_folder_named_like_a_config_is_not_one() {
        let root = tempfile::tempdir().unwrap();
        let (dirs, sysconf, datadir) = fixture(root.path());
        fs::create_dir_all(dirs.config_home.join(SUBDIR).join(GENERAL)).unwrap();
        write(&datadir.join(GENERAL), "[preferred]\n");
        assert_eq!(
            find(&search_dirs(&dirs, &sysconf, &datadir), &[]),
            Some(datadir.join(GENERAL))
        );
    }

    #[test]
    fn the_generated_config_keeps_everything_and_names_one_screencast_backend() {
        let cases = [
            (None, "[preferred]\norg.freedesktop.impl.portal.ScreenCast=own;\n"),
            (Some(""), "[preferred]\norg.freedesktop.impl.portal.ScreenCast=own;\n"),
            (
                Some("\n\n"),
                "[preferred]\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[preferred]\ndefault=xapp;gtk;\norg.freedesktop.impl.portal.Secret=gnome-keyring;\n"),
                "[preferred]\ndefault=xapp;gtk;\norg.freedesktop.impl.portal.Secret=gnome-keyring;\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[preferred]\norg.freedesktop.impl.portal.ScreenCast=gnome;\ndefault=gtk;\n"),
                "[preferred]\ndefault=gtk;\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[preferred]\n  org.freedesktop.impl.portal.ScreenCast = gnome;wlr;\ndefault=*\n"),
                "[preferred]\ndefault=*\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("# kept\n[preferred]\ndefault=gtk;\n\n[other]\norg.freedesktop.impl.portal.ScreenCast=kept;\n"),
                "# kept\n[preferred]\ndefault=gtk;\norg.freedesktop.impl.portal.ScreenCast=own;\n\n[other]\norg.freedesktop.impl.portal.ScreenCast=kept;\n",
            ),
            (
                Some("[preferred]\n#org.freedesktop.impl.portal.ScreenCast=gnome;\ndefault=gtk;\n"),
                "[preferred]\n#org.freedesktop.impl.portal.ScreenCast=gnome;\ndefault=gtk;\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[other]\nkey=value\n\n"),
                "[other]\nkey=value\n\n[preferred]\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[preferred]"),
                "[preferred]\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
            (
                Some("[preferred]\r\ndefault=gtk;\r\n"),
                "[preferred]\ndefault=gtk;\norg.freedesktop.impl.portal.ScreenCast=own;\n",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(generate(source, NAME), expected, "source: {source:?}");
        }
    }

    #[test]
    fn generating_from_a_generated_config_changes_nothing() {
        let sources = [
            None,
            Some("[preferred]\ndefault=gtk;\n"),
            Some("[other]\na=b\n"),
            Some("[preferred]\norg.freedesktop.impl.portal.ScreenCast=x;\n[other]\nc=d\n"),
        ];
        for source in sources {
            let once = generate(source, NAME);
            assert_eq!(generate(Some(&once), NAME), once, "source: {source:?}");
        }
    }
}
