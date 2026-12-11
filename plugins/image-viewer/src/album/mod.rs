mod folder;

use std::path::{Path, PathBuf};

pub(crate) use folder::images_beside;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Album {
    images: Vec<PathBuf>,
    current: usize,
}

impl Album {
    pub(crate) fn new(path: PathBuf, mut images: Vec<PathBuf>) -> Self {
        let current = match images.iter().position(|image| *image == path) {
            Some(index) => index,
            None => {
                images.push(path);
                images.len() - 1
            }
        };
        Self { images, current }
    }

    pub(crate) fn current(&self) -> &Path {
        &self.images[self.current]
    }

    pub(crate) fn step_next(&mut self) -> bool {
        self.move_to(self.current + 1)
    }

    pub(crate) fn step_previous(&mut self) -> bool {
        match self.current.checked_sub(1) {
            Some(index) => self.move_to(index),
            None => false,
        }
    }

    pub(crate) fn position_label(&self) -> String {
        format!("{} of {}", self.current + 1, self.images.len())
    }

    pub(crate) fn file_name(&self) -> String {
        self.current()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.current().display().to_string())
    }

    pub(crate) fn wanted(&self) -> Vec<PathBuf> {
        let mut wanted = vec![self.images[self.current].clone()];
        if let Some(next) = self.images.get(self.current + 1) {
            wanted.push(next.clone());
        }
        if let Some(previous) = self.current.checked_sub(1) {
            wanted.push(self.images[previous].clone());
        }
        wanted
    }

    fn move_to(&mut self, index: usize) -> bool {
        if index >= self.images.len() || index == self.current {
            return false;
        }
        self.current = index;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::Album;
    use std::path::PathBuf;

    fn photos(count: usize) -> Vec<PathBuf> {
        (1..=count)
            .map(|index| PathBuf::from(format!("/pictures/{index:02}.png")))
            .collect()
    }

    fn album_at(count: usize, index: usize) -> Album {
        let images = photos(count);
        Album::new(images[index].clone(), images)
    }

    #[test]
    fn the_opened_picture_is_the_current_one() {
        let album = album_at(24, 2);
        assert_eq!(album.current(), PathBuf::from("/pictures/03.png"));
        assert_eq!(album.position_label(), "3 of 24");
        assert_eq!(album.file_name(), "03.png");
    }

    #[test]
    fn a_picture_missing_from_the_list_is_appended() {
        let album = Album::new(PathBuf::from("/elsewhere/new.png"), photos(3));
        assert_eq!(album.current(), PathBuf::from("/elsewhere/new.png"));
        assert_eq!(album.position_label(), "4 of 4");
    }

    #[test]
    fn an_empty_list_holds_just_the_picture() {
        let album = Album::new(PathBuf::from("/a/only.png"), Vec::new());
        assert_eq!(album.position_label(), "1 of 1");
        assert_eq!(album.wanted(), vec![PathBuf::from("/a/only.png")]);
    }

    #[test]
    fn stepping_moves_by_one_and_says_whether_it_moved() {
        let mut album = album_at(5, 2);
        assert!(album.step_next());
        assert_eq!(album.position_label(), "4 of 5");
        assert!(album.step_previous());
        assert!(album.step_previous());
        assert_eq!(album.position_label(), "2 of 5");
    }

    #[test]
    fn stepping_stops_at_both_ends() {
        let mut album = album_at(3, 0);
        assert!(!album.step_previous());
        assert_eq!(album.position_label(), "1 of 3");
        assert!(album.step_next());
        assert!(album.step_next());
        assert!(!album.step_next());
        assert_eq!(album.position_label(), "3 of 3");
    }

    #[test]
    fn a_single_picture_never_steps() {
        let mut album = album_at(1, 0);
        assert!(!album.step_next());
        assert!(!album.step_previous());
        assert_eq!(album.position_label(), "1 of 1");
    }

    #[test]
    fn the_wanted_pictures_are_the_current_then_its_neighbours() {
        let images = photos(5);
        let middle = album_at(5, 2);
        assert_eq!(
            middle.wanted(),
            vec![images[2].clone(), images[3].clone(), images[1].clone()]
        );
        let first = album_at(5, 0);
        assert_eq!(first.wanted(), vec![images[0].clone(), images[1].clone()]);
        let last = album_at(5, 4);
        assert_eq!(last.wanted(), vec![images[4].clone(), images[3].clone()]);
    }
}
