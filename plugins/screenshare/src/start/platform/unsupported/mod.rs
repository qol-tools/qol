use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::start::{AppRow, Launch, RunningCopy, StartError};

pub(crate) const OPENERS: &[&str] = &[];

const UNSUPPORTED: &str = "qol-screenshare starts apps on the GPU capture path on Linux only";

fn unsupported() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, UNSUPPORTED)
}

pub(crate) fn state_dir() -> Result<PathBuf, StartError> {
    Err(StartError::Unsupported(UNSUPPORTED))
}

pub(crate) fn ensure_state_dir() -> Result<PathBuf, StartError> {
    Err(StartError::Unsupported(UNSUPPORTED))
}

pub(crate) fn shim_dir() -> Option<PathBuf> {
    None
}

pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_file()
}

pub(crate) fn create_executable(_path: &Path, _content: &[u8]) -> io::Result<()> {
    Err(unsupported())
}

pub(crate) fn exec(_launch: &Launch) -> io::Error {
    unsupported()
}

pub(crate) fn running_copies(_app: &AppRow) -> io::Result<Vec<RunningCopy>> {
    Err(unsupported())
}

pub(crate) fn login_age() -> Option<Duration> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_host_answer_names_why_it_is_missing() {
        assert_eq!(state_dir(), Err(StartError::Unsupported(UNSUPPORTED)));
        assert_eq!(
            ensure_state_dir(),
            Err(StartError::Unsupported(UNSUPPORTED))
        );
        assert_eq!(shim_dir(), None);
        assert_eq!(login_age(), None);
        assert!(OPENERS.is_empty());
        let unsupported_kind = |error: io::Error| error.kind() == io::ErrorKind::Unsupported;
        assert!(create_executable(Path::new("a"), b"").is_err_and(unsupported_kind));
        assert!(running_copies(&crate::start::APPS[0]).is_err_and(unsupported_kind));
        let launch = Launch {
            program: PathBuf::from("a"),
            args: Vec::new(),
            set: Vec::new(),
        };
        assert!(unsupported_kind(exec(&launch)));
    }
}
