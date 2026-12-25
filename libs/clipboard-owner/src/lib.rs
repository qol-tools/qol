pub mod platform;
pub mod serving;

use std::process::ExitCode;

use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Content {
    Text,
    Png,
}

pub fn put_text(app: &str, text: &str) -> Result<()> {
    platform::put(app, Content::Text, text.as_bytes())
}

pub fn put_png(app: &str, png: &[u8]) -> Result<()> {
    platform::put(app, Content::Png, png)
}

pub fn run_holder() -> Option<ExitCode> {
    platform::run_holder()
}
