use std::fs;
use std::path::{Path, PathBuf};

const TOP: &str = "it is the top of a drive";

pub(super) fn reason(path: &Path) -> Option<String> {
    let (folder, points) = looked_up(path)?;
    told(&points, &folder, true)
}

pub(super) fn reason_inside(path: &Path) -> Option<String> {
    let (folder, points) = looked_up(path)?;
    told(&points, &folder, false)
}

fn looked_up(path: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let folder = fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if !folder {
        return None;
    }
    let real = fs::canonicalize(path).ok()?;
    match crate::places::mount_points() {
        Ok(points) => Some((real, points)),
        Err(error) => {
            log::debug!(
                "{} is not checked for a drive mounted inside it: {error}",
                path.display()
            );
            None
        }
    }
}

fn told(points: &[PathBuf], folder: &Path, top_counts: bool) -> Option<String> {
    let deepest = points
        .iter()
        .filter(|point| point.starts_with(folder))
        .max_by_key(|point| point.components().count())?;
    if deepest != folder {
        return Some(format!(
            "another drive is mounted inside it, at {}",
            deepest.display()
        ));
    }
    top_counts.then(|| TOP.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{told, TOP};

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

    fn inside(at: &str) -> Option<String> {
        Some(format!("another drive is mounted inside it, at {at}"))
    }

    #[test]
    fn a_folder_with_a_drive_below_it_names_the_deepest_one_and_other_folders_pass() {
        let cases = [
            ("/home/me/Documents", None),
            ("/home/me/mntx", None),
            ("/home/me/mnt/na", None),
            ("/home/me/mnt/nas/deep/er", None),
            ("/home/me/mnt", inside("/home/me/mnt/nas/deep")),
            ("/home/me", inside("/home/me/mnt/nas/deep")),
            ("/home/me/chroot", inside("/home/me/chroot/home")),
            ("/media/me", inside("/media/me/USB STICK")),
            ("/home/me/mnt/nas", inside("/home/me/mnt/nas/deep")),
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
}
