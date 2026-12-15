use std::path::PathBuf;

use crate::apps::{AppRow, CensusError, RunningCopy};

const UNSUPPORTED: &str = "qol-performance lists running apps on Linux only";

pub(crate) fn running(_app: &AppRow) -> Result<Vec<RunningCopy>, CensusError> {
    Err(CensusError::Unsupported(UNSUPPORTED))
}

pub(crate) fn detect() -> Result<Vec<AppRow>, CensusError> {
    Err(CensusError::Unsupported(UNSUPPORTED))
}

pub(crate) fn entry_listed(_app: &AppRow) -> bool {
    false
}

pub(crate) fn store_dir() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_census_names_why_it_cannot_answer() {
        let unsupported = CensusError::Unsupported(UNSUPPORTED);

        assert_eq!(running(&AppRow::discord()), Err(unsupported.clone()));
        assert_eq!(detect(), Err(unsupported));
    }

    #[test]
    fn no_app_is_listed_and_nothing_is_kept() {
        assert!(!entry_listed(&AppRow::discord()));
        assert_eq!(store_dir(), None);
    }
}
