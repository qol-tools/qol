pub mod platform;
pub mod serving;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taking {
    Copy,
    Cut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    Text,
    Png,
    Files(Taking),
}

pub fn put_text(app: &str, text: &str) -> Result<()> {
    platform::put(app, Content::Text, text.as_bytes())
}

pub fn put_png(app: &str, png: &[u8]) -> Result<()> {
    platform::put(app, Content::Png, png)
}

pub fn put_files(app: &str, paths: &[PathBuf], taking: Taking) -> Result<()> {
    platform::put_files(app, paths, taking)
}

pub fn run_holder() -> Option<ExitCode> {
    platform::run_holder()
}
