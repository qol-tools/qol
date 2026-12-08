use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{found, inside, told, walked, Drives, TOP, UNCHECKED};
use crate::ops::platform;

fn table() -> Vec<PathBuf> {
    [
        "/",
        "/proc",
        "/home",
        "/home/me/mnt/nas",
        "/home/me/mnt/nas/deep",
        "/media/me/USB STICK",
        "/home/me/chroot/home",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

fn mounted_at(at: &str) -> Option<String> {
    Some(inside(Path::new(at)))
}

#[test]
fn a_folder_with_a_drive_below_it_names_the_deepest_one_and_other_folders_pass() {
    let cases = [
        ("/home/me/Documents", None),
        ("/home/me/mntx", None),
        ("/home/me/mnt/na", None),
        ("/home/me/mnt/nas/deep/er", None),
        ("/home/me/mnt", mounted_at("/home/me/mnt/nas/deep")),
        ("/home/me", mounted_at("/home/me/mnt/nas/deep")),
        ("/home/me/chroot", mounted_at("/home/me/chroot/home")),
        ("/media/me", mounted_at("/media/me/USB STICK")),
        ("/home/me/mnt/nas", mounted_at("/home/me/mnt/nas/deep")),
    ];
    for (folder, expected) in cases {
        for top_counts in [true, false] {
            assert_eq!(
                told(&table(), Path::new(folder), top_counts),
                expected,
                "{folder} {top_counts}"
            );
        }
    }
}

#[test]
fn the_top_of_a_drive_counts_only_when_asked() {
    for folder in ["/home/me/mnt/nas/deep", "/media/me/USB STICK", "/proc"] {
        assert_eq!(
            told(&table(), Path::new(folder), true),
            Some(TOP.to_string()),
            "{folder}"
        );
        assert_eq!(told(&table(), Path::new(folder), false), None, "{folder}");
    }
}

#[test]
fn an_empty_mount_table_stops_nothing() {
    assert_eq!(told(&[], Path::new("/home/me"), true), None);
}

fn below(root: &Path, way: &str) -> PathBuf {
    way.split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn tree() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    for folder in ["top/a/deep", "top/b", "other"] {
        fs::create_dir_all(below(temp.path(), folder)).unwrap();
    }
    fs::write(below(temp.path(), "top/a/file"), "x").unwrap();
    temp
}

fn mounted_on(mount: Option<PathBuf>) -> impl Fn(&Path) -> io::Result<u64> {
    move |path| {
        let away = mount.as_ref().is_some_and(|mount| path.starts_with(mount));
        Ok(if away { 2 } else { 1 })
    }
}

fn no_link_mounts(_link: &Path) -> bool {
    false
}

#[derive(Clone, Copy, Debug)]
enum Told {
    Nothing,
    Top,
    Inside(&'static str),
}

impl Told {
    fn said(self, root: &Path) -> Option<String> {
        match self {
            Told::Nothing => None,
            Told::Top => Some(TOP.to_string()),
            Told::Inside(way) => Some(inside(&below(root, way))),
        }
    }
}

#[test]
fn comparing_drives_finds_one_below_a_folder_and_tells_the_top_of_one_only_when_asked() {
    let temp = tree();
    let root = temp.path();
    let deep = Told::Inside("top/a/deep");
    let cases = [
        (None, "top", Told::Nothing, Told::Nothing),
        (Some("top/a/deep"), "top", deep, deep),
        (Some("top/a/deep"), "top/a", deep, deep),
        (Some("top/a/deep"), "top/b", Told::Nothing, Told::Nothing),
        (
            Some("top/a"),
            "top",
            Told::Inside("top/a"),
            Told::Inside("top/a"),
        ),
        (
            Some("top/b"),
            "top",
            Told::Inside("top/b"),
            Told::Inside("top/b"),
        ),
        (Some("other"), "top", Told::Nothing, Told::Nothing),
        (Some("top"), "top", Told::Top, Told::Nothing),
        (Some("top/a"), "top/a", Told::Top, Told::Nothing),
        (Some("top"), "top/a", Told::Nothing, Told::Nothing),
    ];
    for (mount, folder, with_top, without_top) in cases {
        let volume = mounted_on(mount.map(|way| below(root, way)));
        let drives = Drives {
            volume: &volume,
            mounted_link: &no_link_mounts,
        };
        for (top_counts, expected) in [(true, with_top), (false, without_top)] {
            assert_eq!(
                walked(&below(root, folder), top_counts, &drives),
                expected.said(root),
                "{mount:?} {folder} {top_counts}"
            );
        }
    }
}

#[test]
fn a_folder_that_cannot_be_compared_is_refused_and_one_that_vanished_is_passed_over() {
    let temp = tree();
    let root = temp.path();
    let broken = below(root, "top/b");
    let cases = [
        (io::ErrorKind::PermissionDenied, Some(UNCHECKED.to_string())),
        (io::ErrorKind::NotFound, None),
    ];
    for (kind, expected) in cases {
        let volume = |path: &Path| -> io::Result<u64> {
            if path == broken {
                return Err(kind.into());
            }
            Ok(1)
        };
        let drives = Drives {
            volume: &volume,
            mounted_link: &no_link_mounts,
        };
        for top_counts in [true, false] {
            assert_eq!(
                walked(&below(root, "top"), top_counts, &drives),
                expected,
                "{kind:?} {top_counts}"
            );
        }
    }
}

#[test]
fn a_parent_that_cannot_be_compared_refuses_only_when_the_top_of_a_drive_counts() {
    let temp = tree();
    let root = temp.path();
    let volume = |path: &Path| -> io::Result<u64> {
        if path == root {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(1)
    };
    let drives = Drives {
        volume: &volume,
        mounted_link: &no_link_mounts,
    };

    let folder = below(root, "top");

    assert_eq!(walked(&folder, true, &drives), Some(UNCHECKED.to_string()));
    assert_eq!(walked(&folder, false, &drives), None);
}

#[cfg(unix)]
#[test]
fn a_link_is_never_followed_and_counts_only_when_it_mounts_a_drive() {
    let temp = tree();
    let root = temp.path();
    let other = fs::canonicalize(below(root, "other")).unwrap();
    let link = below(root, "top/a/link");
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let volume = |path: &Path| -> io::Result<u64> {
        let real = fs::canonicalize(path)?;
        Ok(if real.starts_with(&other) { 2 } else { 1 })
    };
    let cases = [(false, None), (true, Some(inside(&link)))];
    for (mounts, expected) in cases {
        let mounted_link = |_link: &Path| mounts;
        let drives = Drives {
            volume: &volume,
            mounted_link: &mounted_link,
        };
        for top_counts in [true, false] {
            assert_eq!(
                walked(&below(root, "top"), top_counts, &drives),
                expected,
                "{mounts} {top_counts}"
            );
        }
    }
}

#[test]
fn a_plain_folder_passes_on_the_running_system_with_and_without_a_list_of_drives() {
    let temp = tree();
    let top = below(temp.path(), "top");
    let system = Drives {
        volume: &platform::volume_of,
        mounted_link: &platform::mounts_a_drive,
    };
    for top_counts in [true, false] {
        assert_eq!(
            walked(&top, top_counts, &system),
            None,
            "compared by drive, {top_counts}"
        );
        assert_eq!(found(&top, top_counts), None, "found, {top_counts}");
    }
}

#[test]
fn a_file_and_a_missing_path_are_never_refused() {
    let temp = tree();
    for way in ["top/a/file", "missing"] {
        for top_counts in [true, false] {
            assert_eq!(
                found(&below(temp.path(), way), top_counts),
                None,
                "{way} {top_counts}"
            );
        }
    }
}
