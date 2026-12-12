use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use qol_host_defaults::xdg::{desktops_from, XdgDirs};

use super::config::{self, IMPL_SCREENCAST};
use super::record::Entry;
use super::Layout;

pub(super) const PORTAL_NAME: &str = crate::PLUGIN_ID;
pub(super) const PORTAL_DIR_VARIABLE: &str = "XDG_DESKTOP_PORTAL_DIR";
const PORTAL_EXTENSION: &str = "portal";
const CURRENT_DESKTOP: &str = "XDG_CURRENT_DESKTOP";
const HOME: &str = "HOME";

pub(super) fn entries(
    layout: &Layout,
    manager: &HashMap<String, String>,
    bus_name: &str,
) -> Result<Vec<Entry>, String> {
    let dirs = manager_dirs(layout, manager)?;
    let desktops = manager
        .get(CURRENT_DESKTOP)
        .map(|raw| desktops_from(raw))
        .unwrap_or_default();
    let dropin_folder = layout
        .dropin
        .parent()
        .ok_or_else(|| format!("{} has no folder", layout.dropin.display()))?;
    let mut entries = missing_folders(&layout.runtime, &layout.route)?;
    entries.extend(missing_folders(&layout.runtime, dropin_folder)?);
    entries.push(Entry::File {
        path: layout
            .route
            .join(format!("{PORTAL_NAME}.{PORTAL_EXTENSION}")),
        content: portal_text(bus_name),
    });
    entries.extend(links(&layout.system_portals, &layout.route)?);
    entries.push(Entry::File {
        path: layout.route.join(config::GENERAL),
        content: config::generate(
            source_config(&dirs, layout, &desktops)?.as_deref(),
            PORTAL_NAME,
        ),
    });
    entries.push(Entry::File {
        path: layout.dropin.clone(),
        content: dropin_text(&layout.route),
    });
    Ok(entries)
}

pub(super) fn portal_text(bus_name: &str) -> String {
    format!("[portal]\nDBusName={bus_name}\nInterfaces={IMPL_SCREENCAST};\n")
}

pub(super) fn dropin_text(route: &Path) -> String {
    let value = route
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("[Service]\nEnvironment=\"{PORTAL_DIR_VARIABLE}={value}\"\n")
}

fn manager_dirs(layout: &Layout, manager: &HashMap<String, String>) -> Result<XdgDirs, String> {
    XdgDirs::from_lookup(|name| {
        manager
            .get(name)
            .cloned()
            .or_else(|| (name == HOME).then(|| layout.home.clone()).flatten())
    })
    .ok_or_else(|| "the user manager's environment names no home folder".to_string())
}

fn source_config(
    dirs: &XdgDirs,
    layout: &Layout,
    desktops: &[String],
) -> Result<Option<String>, String> {
    let search = config::search_dirs(dirs, &layout.sysconf_config, &layout.datadir_config);
    config::find(&search, desktops)
        .map(|path| {
            fs::read_to_string(&path)
                .map_err(|error| format!("{} could not be read: {error}", path.display()))
        })
        .transpose()
}

fn missing_folders(runtime: &Path, folder: &Path) -> Result<Vec<Entry>, String> {
    if folder == runtime || !folder.starts_with(runtime) {
        return Err(format!(
            "{} is not inside the runtime folder {}",
            folder.display(),
            runtime.display()
        ));
    }
    let mut missing: Vec<Entry> = folder
        .ancestors()
        .take_while(|ancestor| *ancestor != runtime)
        .filter(|ancestor| ancestor.symlink_metadata().is_err())
        .map(|ancestor| Entry::Folder {
            path: ancestor.to_path_buf(),
        })
        .collect();
    missing.reverse();
    Ok(missing)
}

fn links(system_portals: &Path, route: &Path) -> Result<Vec<Entry>, String> {
    let listing = match fs::read_dir(system_portals) {
        Ok(listing) => listing,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "{} could not be read: {error}",
                system_portals.display()
            ))
        }
    };
    let own = format!("{PORTAL_NAME}.{PORTAL_EXTENSION}");
    let mut names: Vec<String> = Vec::new();
    for item in listing {
        let item = item
            .map_err(|error| format!("{} could not be read: {error}", system_portals.display()))?;
        let name = item.file_name().to_string_lossy().into_owned();
        if Path::new(&name)
            .extension()
            .is_some_and(|extension| extension == PORTAL_EXTENSION)
            && name != own
        {
            names.push(name);
        }
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| Entry::Link {
            path: route.join(&name),
            target: system_portals.join(&name),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn missing_folders_are_listed_from_the_top_and_only_inside_the_runtime_folder() {
        let root = tempfile::tempdir().unwrap();
        let runtime = root.path().join("run");
        fs::create_dir_all(runtime.join("a")).unwrap();

        let cases = [
            (
                runtime.join("a/b/c"),
                Ok(vec![runtime.join("a/b"), runtime.join("a/b/c")]),
            ),
            (runtime.join("a"), Ok(Vec::new())),
            (runtime.join("d"), Ok(vec![runtime.join("d")])),
            (runtime.clone(), Err(())),
            (root.path().join("elsewhere"), Err(())),
        ];
        for (folder, expected) in cases {
            let found = missing_folders(&runtime, &folder)
                .map_err(|_| ())
                .map(|entries| {
                    entries
                        .into_iter()
                        .map(|entry| entry.path().to_path_buf())
                        .collect::<Vec<_>>()
                });
            assert_eq!(found, expected, "folder: {}", folder.display());
        }
    }

    #[test]
    fn every_system_portal_but_a_namesake_of_ours_is_linked_in_name_order() {
        let root = tempfile::tempdir().unwrap();
        let system = root.path().join("portals");
        let route = root.path().join("route");
        assert_eq!(links(&system, &route), Ok(Vec::new()));

        fs::create_dir_all(&system).unwrap();
        for name in [
            "xapp.portal",
            "gtk.portal",
            "notes.txt",
            "portal",
            "gnome-keyring.portal",
        ] {
            fs::write(system.join(name), "").unwrap();
        }
        fs::write(system.join(format!("{PORTAL_NAME}.portal")), "").unwrap();

        let linked: Vec<(PathBuf, PathBuf)> = links(&system, &route)
            .unwrap()
            .into_iter()
            .map(|entry| match entry {
                Entry::Link { path, target } => (path, target),
                other => panic!("not a link: {other:?}"),
            })
            .collect();
        let expected: Vec<(PathBuf, PathBuf)> =
            ["gnome-keyring.portal", "gtk.portal", "xapp.portal"]
                .iter()
                .map(|name| (route.join(name), system.join(name)))
                .collect();
        assert_eq!(linked, expected);
    }

    #[test]
    fn the_dropin_points_the_frontend_at_the_route_folder() {
        let cases = [
            (
                "/run/user/1000/qol-screenshare/portals",
                "[Service]\nEnvironment=\"XDG_DESKTOP_PORTAL_DIR=/run/user/1000/qol-screenshare/portals\"\n",
            ),
            (
                "/run/a b/%i\"x",
                "[Service]\nEnvironment=\"XDG_DESKTOP_PORTAL_DIR=/run/a b/%%i\\\"x\"\n",
            ),
        ];
        for (route, expected) in cases {
            assert_eq!(dropin_text(Path::new(route)), expected, "route: {route:?}");
        }
        assert_eq!(
            portal_text("org.example.own"),
            "[portal]\nDBusName=org.example.own\nInterfaces=org.freedesktop.impl.portal.ScreenCast;\n"
        );
    }
}
