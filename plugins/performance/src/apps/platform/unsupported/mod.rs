use crate::apps::{AppRow, CensusError, RunningCopy};

const UNSUPPORTED: &str = "qol-performance lists running apps on Linux only";

pub(crate) fn running(_app: &AppRow) -> Result<Vec<RunningCopy>, CensusError> {
    Err(CensusError::Unsupported(UNSUPPORTED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_census_names_why_it_cannot_answer() {
        assert_eq!(
            running(&crate::apps::APPS[0]),
            Err(CensusError::Unsupported(UNSUPPORTED))
        );
    }
}
