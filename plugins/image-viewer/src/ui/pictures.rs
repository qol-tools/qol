use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{App, Task, Window};
use qol_gpui::image::decode::DecodedImage;
use qol_gpui::image_registry::REGISTRY;

enum Slot {
    Ready(DecodedImage),
    Failed,
}

#[derive(Default)]
pub(crate) struct Pictures {
    slots: HashMap<PathBuf, Slot>,
    pending: HashMap<PathBuf, Task<()>>,
}

impl Pictures {
    pub(crate) fn ready(&self, path: &Path) -> Option<&DecodedImage> {
        match self.slots.get(path) {
            Some(Slot::Ready(decoded)) => Some(decoded),
            Some(Slot::Failed) | None => None,
        }
    }

    pub(crate) fn failed(&self, path: &Path) -> bool {
        matches!(self.slots.get(path), Some(Slot::Failed))
    }

    pub(crate) fn is_pending(&self, path: &Path) -> bool {
        self.pending.contains_key(path)
    }

    pub(crate) fn is_missing(&self, path: &Path) -> bool {
        !self.slots.contains_key(path) && !self.pending.contains_key(path)
    }

    pub(crate) fn forget_failure(&mut self, path: &Path) {
        if self.failed(path) {
            self.slots.remove(path);
        }
    }

    pub(crate) fn start(&mut self, path: PathBuf, task: Task<()>) {
        self.pending.insert(path, task);
    }

    pub(crate) fn finish(&mut self, path: PathBuf, decoded: Option<DecodedImage>) {
        if let Some(finished) = self.pending.remove(&path) {
            finished.detach();
        }
        match decoded {
            Some(decoded) => {
                REGISTRY.retain(&decoded.image);
                self.slots.insert(path, Slot::Ready(decoded));
            }
            None => {
                self.slots.insert(path, Slot::Failed);
            }
        }
    }

    pub(crate) fn keep_only(
        &mut self,
        wanted: &[PathBuf],
        cx: &mut App,
        mut window: Option<&mut Window>,
    ) {
        self.pending.retain(|path, _| wanted.contains(path));
        let evicted: Vec<PathBuf> = self
            .slots
            .keys()
            .filter(|path| !wanted.contains(path))
            .cloned()
            .collect();
        for path in evicted {
            if let Some(Slot::Ready(decoded)) = self.slots.remove(&path) {
                REGISTRY.release(decoded.image, cx, window.as_deref_mut());
            }
        }
    }

    pub(crate) fn release_all(&mut self, cx: &mut App, mut window: Option<&mut Window>) {
        self.pending.clear();
        for (_, slot) in self.slots.drain() {
            if let Slot::Ready(decoded) = slot {
                REGISTRY.release(decoded.image, cx, window.as_deref_mut());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pictures;
    use std::path::PathBuf;

    #[test]
    fn a_failed_picture_is_decoded_again_once_its_failure_is_forgotten() {
        let path = PathBuf::from("/pictures/broken.png");
        let mut pictures = Pictures::default();
        pictures.finish(path.clone(), None);
        assert!(pictures.failed(&path));
        assert!(!pictures.is_missing(&path));
        pictures.forget_failure(&path);
        assert!(!pictures.failed(&path));
        assert!(pictures.is_missing(&path));
    }

    #[test]
    fn forgetting_a_picture_that_never_failed_changes_nothing() {
        let path = PathBuf::from("/pictures/fine.png");
        let mut pictures = Pictures::default();
        pictures.forget_failure(&path);
        assert!(pictures.is_missing(&path));
    }
}
