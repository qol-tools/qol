use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;

use crate::start::AppShims;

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

pub struct Portal {
    pub(crate) _serving: Box<dyn Send>,
}

pub trait Shims {
    fn install_shims(&self) -> Result<(), PathError>;
    fn remove_shims(&self) -> Result<(), PathError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathError {
    NotBuilt(&'static str),
    Unsupported(String),
    Picker(String),
    Portal(String),
}

impl fmt::Display for PathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt(what) => write!(formatter, "{what} is not built yet"),
            Self::Unsupported(reason) => formatter.write_str(reason),
            Self::Picker(reason) => write!(formatter, "the monitor picker failed: {reason}"),
            Self::Portal(reason) => write!(formatter, "the ScreenCast portal failed: {reason}"),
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

pub fn serve(
    picker: Arc<dyn Picker>,
    changes: Box<dyn DisplayChanges>,
) -> Result<Portal, PathError> {
    platform::serve(picker, changes)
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
