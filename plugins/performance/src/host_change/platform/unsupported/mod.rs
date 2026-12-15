use std::path::{Path, PathBuf};

use crate::apps::AppRow;
use crate::host_change::{ChangeError, ChangeState, Prepared, Undone};

const UNSUPPORTED: &str = "Turning on the faster path works on Linux only.";

pub(crate) fn state(_app: &AppRow) -> ChangeState {
    ChangeState::Unavailable(UNSUPPORTED.to_string())
}

pub(crate) fn prepare(_app: &AppRow, _plugin_binary: &Path) -> Result<Prepared, ChangeError> {
    Err(ChangeError::Unavailable(UNSUPPORTED.to_string()))
}

pub(crate) fn install(_prepared: &Prepared) -> Result<(), ChangeError> {
    Err(ChangeError::Unavailable(UNSUPPORTED.to_string()))
}

pub(crate) fn remove(_app: &AppRow) -> Result<Undone<PathBuf>, ChangeError> {
    Err(ChangeError::Unavailable(UNSUPPORTED.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_says_the_change_is_unavailable() {
        let app = &AppRow::discord();
        let unavailable = ChangeError::Unavailable(UNSUPPORTED.to_string());
        assert_eq!(
            state(app),
            ChangeState::Unavailable(UNSUPPORTED.to_string())
        );
        assert_eq!(
            prepare(app, Path::new("/opt/qol")).unwrap_err(),
            unavailable
        );
        assert_eq!(remove(app).unwrap_err(), unavailable);
        let prepared = Prepared {
            wrapper: String::new(),
            launcher: Path::new("/usr/bin/app").to_path_buf(),
        };
        assert_eq!(install(&prepared).unwrap_err(), unavailable);
    }
}

pub(crate) fn is_wrapper(_program: &std::path::Path) -> bool {
    false
}
