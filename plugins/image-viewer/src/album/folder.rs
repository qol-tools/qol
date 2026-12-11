use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

use qol_gpui::image::decode::is_viewable;

pub(crate) fn images_beside(path: &Path) -> io::Result<Vec<PathBuf>> {
    let folder = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the picture has no folder"))?;
    let mut images = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let candidate = entry?.path();
        if is_viewable(&candidate) && candidate.is_file() {
            images.push(candidate);
        }
    }
    images.sort_by(|left, right| {
        name_order(&file_name_of(left), &file_name_of(right)).then_with(|| left.cmp(right))
    });
    Ok(images)
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn name_order(left: &str, right: &str) -> Ordering {
    let left: Vec<char> = left.to_lowercase().chars().collect();
    let right: Vec<char> = right.to_lowercase().chars().collect();
    let (mut at_left, mut at_right) = (0, 0);
    loop {
        match (left.get(at_left), right.get(at_right)) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) if a.is_ascii_digit() && b.is_ascii_digit() => {
                let (a_end, b_end) = (digits_end(&left, at_left), digits_end(&right, at_right));
                let order = digits_order(&left[at_left..a_end], &right[at_right..b_end]);
                if order != Ordering::Equal {
                    return order;
                }
                at_left = a_end;
                at_right = b_end;
            }
            (Some(a), Some(b)) => {
                let order = a.cmp(b);
                if order != Ordering::Equal {
                    return order;
                }
                at_left += 1;
                at_right += 1;
            }
        }
    }
}

fn digits_end(characters: &[char], start: usize) -> usize {
    let run = characters[start..]
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    start + run
}

fn digits_order(left: &[char], right: &[char]) -> Ordering {
    let left = &left[left.iter().take_while(|digit| **digit == '0').count()..];
    let right = &right[right.iter().take_while(|digit| **digit == '0').count()..];
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

#[cfg(test)]
mod tests {
    use super::{images_beside, name_order};
    use std::cmp::Ordering;
    use std::path::PathBuf;

    fn sorted(names: &[&str]) -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
        names.sort_by(|left, right| name_order(left, right));
        names
    }

    #[test]
    fn numbers_inside_names_sort_by_value() {
        assert_eq!(
            sorted(&["img10.png", "img2.png", "img1.png", "img100.png"]),
            ["img1.png", "img2.png", "img10.png", "img100.png"]
        );
    }

    #[test]
    fn case_does_not_split_names() {
        assert_eq!(
            sorted(&["b.png", "A.png", "a2.png", "C.png"]),
            ["A.png", "a2.png", "b.png", "C.png"]
        );
    }

    #[test]
    fn leading_zeros_compare_by_value() {
        assert_eq!(name_order("a007.png", "a7.png"), Ordering::Equal);
        assert_eq!(name_order("a008.png", "a7.png"), Ordering::Greater);
    }

    #[test]
    fn a_name_that_is_a_prefix_sorts_first() {
        assert_eq!(name_order("a", "a1"), Ordering::Less);
        assert_eq!(name_order("a1", "a"), Ordering::Greater);
        assert_eq!(name_order("", ""), Ordering::Equal);
    }

    #[test]
    fn digits_sort_before_letters() {
        assert_eq!(name_order("1a.png", "a1.png"), Ordering::Less);
    }

    #[test]
    fn a_folder_lists_its_viewable_files_by_name() {
        let folder = tempfile::tempdir().expect("temp folder");
        for name in ["b10.png", "b2.PNG", "a.jpg", "notes.txt", "c.webp"] {
            std::fs::write(folder.path().join(name), b"x").expect("write file");
        }
        std::fs::create_dir(folder.path().join("sub.png")).expect("folder named like a picture");
        let listed = images_beside(&folder.path().join("a.jpg")).expect("list");
        let names: Vec<String> = listed
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.jpg", "b2.PNG", "b10.png", "c.webp"]);
    }

    #[test]
    fn a_picture_without_a_folder_has_no_listing() {
        assert!(images_beside(&PathBuf::from("/")).is_err());
    }
}
