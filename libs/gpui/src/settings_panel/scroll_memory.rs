use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ScrollMemory {
    pages: BTreeMap<String, f32>,
}

impl ScrollMemory {
    pub(super) fn offset(&self, page: &str) -> f32 {
        self.pages.get(page).copied().unwrap_or(0.0).max(0.0)
    }

    pub(super) fn set(&mut self, page: &str, offset: f32) -> bool {
        let offset = offset.max(0.0).round();
        if self.offset(page) == offset {
            return false;
        }
        if offset == 0.0 {
            self.pages.remove(page);
        } else {
            self.pages.insert(page.to_string(), offset);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ScrollMemory;

    #[test]
    fn a_page_gets_back_the_offset_stored_for_it_and_zero_when_none_is() {
        let mut memory = ScrollMemory::default();
        assert!(memory.set("explorer", 312.4));
        assert!(memory.set("launcher", 40.0));
        assert_eq!(memory.offset("explorer"), 312.0);
        assert_eq!(memory.offset("launcher"), 40.0);
        assert_eq!(memory.offset("shot"), 0.0);
    }

    #[test]
    fn storing_the_same_offset_again_changes_nothing() {
        let mut memory = ScrollMemory::default();
        memory.set("explorer", 100.0);
        assert!(!memory.set("explorer", 100.3));
    }

    #[test]
    fn scrolling_back_to_the_top_forgets_the_page() {
        let mut memory = ScrollMemory::default();
        memory.set("explorer", 100.0);
        assert!(memory.set("explorer", 0.0));
        assert_eq!(memory, ScrollMemory::default());
    }

    #[test]
    fn a_negative_offset_is_read_as_the_top() {
        let mut memory = ScrollMemory::default();
        assert!(!memory.set("explorer", -8.0));
        assert_eq!(memory.offset("explorer"), 0.0);
    }

    #[test]
    fn the_stored_form_round_trips_and_older_files_load() {
        let mut memory = ScrollMemory::default();
        memory.set("explorer", 64.0);
        let text = serde_json::to_string(&memory).unwrap();
        let back: ScrollMemory = serde_json::from_str(&text).unwrap();
        assert_eq!(back.offset("explorer"), 64.0);
        let empty: ScrollMemory = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, ScrollMemory::default());
    }
}
