use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

use crate::start::{AppShims, ShareOutcome};

mod platform;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Host,
    Qol,
    Other,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Frames {
    OnCard,
    Memory,
    UnknownUntilStream,
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub provider: Provider,
    pub frames: Frames,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    X11,
    Wayland,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cursor {
    Hidden,
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub monitor: String,
    pub cursor: Cursor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Chosen(String),
    Cancelled,
}

pub trait Picker: Send + Sync {
    fn open(&self, preselect: Option<&str>) -> Result<Box<dyn PickerWindow>, PathError>;
}

pub trait PickerWindow: Send + Sync {
    fn wait(&self) -> Result<Pick, PathError>;
    fn cancel(&self);
}

pub trait DisplayChanges: Send {
    fn next_change(&mut self) -> bool;
}

pub type ShareEnded = Arc<dyn Fn(&ShareOutcome) + Send + Sync>;

pub struct Portal {
    pub(crate) _serving: Box<dyn Send>,
}

pub trait Shims {
    fn install_shims(&self) -> Result<(), PathError>;
    fn remove_shims(&self) -> Result<(), PathError>;
    fn running_on_path(&self) -> Result<Vec<u32>, PathError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotX11(Session),
    Unsupported(String),
    Unreadable(String),
    OtherBackend(Vec<String>),
    PortalDirSet(String),
    ProofOfConcept(PathBuf),
    NoRuntimeFolder,
    Owned,
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotX11(session) => write!(
                formatter,
                "qol provides screen frames only in an X11 session, and this session is {}",
                session_label(*session)
            ),
            Self::Unsupported(reason) => {
                write!(
                    formatter,
                    "the capture path is not supported here: {reason}"
                )
            }
            Self::Unreadable(reason) => write!(
                formatter,
                "what claiming the path depends on could not be read: {reason}"
            ),
            Self::OtherBackend(backends) => write!(
                formatter,
                "another ScreenCast backend is installed ({}), so the stock install provides \
                 screen sharing",
                backends.join(", ")
            ),
            Self::PortalDirSet(value) => write!(
                formatter,
                "the portal frontend already reads its portals from {value}"
            ),
            Self::ProofOfConcept(path) => write!(
                formatter,
                "the proof of concept is installed ({}); run its scripts/uninstall.sh",
                path.display()
            ),
            Self::NoRuntimeFolder => {
                formatter.write_str("the session has no runtime folder for the portal route")
            }
            Self::Owned => {
                formatter.write_str("another qol-screenshare process owns the portal route")
            }
        }
    }
}

fn session_label(session: Session) -> &'static str {
    match session {
        Session::X11 => "X11",
        Session::Wayland => "Wayland",
        Session::Unknown => "of an unknown type",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    NotBuilt(&'static str),
    Unsupported(String),
    Refused(Refusal),
    Route(String),
    Shims(String),
    Fault(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt(what) => write!(formatter, "{what} is not built yet"),
            Self::Unsupported(reason) | Self::Fault(reason) => formatter.write_str(reason),
            Self::Refused(refusal) => write!(formatter, "the path stays off: {refusal}"),
            Self::Route(reason) => write!(formatter, "the portal route: {reason}"),
            Self::Shims(reason) => write!(formatter, "the start shims: {reason}"),
        }
    }
}

impl std::error::Error for PathError {}

pub fn report() -> Report {
    platform::report()
}

pub fn claim() -> Result<(), PathError> {
    platform::claim(&AppShims)
}

pub fn release() -> Result<(), PathError> {
    platform::release(&AppShims)
}

pub fn refusal() -> Option<Refusal> {
    platform::refusal()
}

pub fn serve(
    picker: Arc<dyn Picker>,
    changes: Box<dyn DisplayChanges>,
    ended: ShareEnded,
) -> Result<Portal, PathError> {
    platform::serve(picker, changes, ended)
}

pub fn stream(share: &Share, on_node: &mut dyn FnMut(u32)) -> Result<(), PathError> {
    platform::stream(share, on_node)
}

pub fn support() -> Result<&'static str, String> {
    platform::support()
}

pub fn session() -> Session {
    platform::session()
}

pub fn frontend_version() -> Result<String, String> {
    platform::frontend_version()
}

pub fn other_backends() -> Result<Vec<String>, String> {
    platform::other_backends()
}

pub fn leftovers() -> Result<Vec<PathBuf>, String> {
    platform::leftovers()
}
