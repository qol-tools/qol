use std::fmt;
use std::io;
use std::path::PathBuf;

use qol_runtime::{could_not, CouldNot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailureReason {
    Permission,
    Missing,
    NotAFolder,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingError {
    pub folder: PathBuf,
    pub reason: FailureReason,
}

impl ListingError {
    pub fn from_io(folder: PathBuf, error: &io::Error) -> Self {
        let reason = match error.kind() {
            io::ErrorKind::PermissionDenied => FailureReason::Permission,
            io::ErrorKind::NotFound => FailureReason::Missing,
            io::ErrorKind::NotADirectory => FailureReason::NotAFolder,
            _ => {
                log::warn!("cannot list {}: {error}", folder.display());
                FailureReason::Other(error.to_string())
            }
        };
        Self { folder, reason }
    }

    pub fn failure(&self) -> CouldNot {
        let folder = super::display_name(self.folder.as_os_str());
        let failure = could_not(format!("open {folder}"));
        match &self.reason {
            FailureReason::Permission => failure.because("You do not have permission"),
            FailureReason::Missing => failure.because("It does not exist"),
            FailureReason::NotAFolder => failure.because("It is not a folder"),
            FailureReason::Other(_) => failure,
        }
    }
}

impl fmt::Display for FailureReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Permission => f.write_str("No permission"),
            Self::Missing => f.write_str("Does not exist"),
            Self::NotAFolder => f.write_str("Not a folder"),
            Self::Other(_) => f.write_str("Could not read"),
        }
    }
}

impl fmt::Display for ListingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.failure(), f)
    }
}

impl std::error::Error for ListingError {}
