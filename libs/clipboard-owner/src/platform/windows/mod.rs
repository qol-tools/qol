mod files;
mod raw;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};

use crate::{Content, Files, Taking};

pub use raw::{registered_format, write_clipboard};

pub(crate) fn put(_app: &str, _content: Content, _data: &[u8]) -> Result<()> {
    bail!("qol takes the clipboard itself on Linux only")
}

pub(crate) fn put_files(_app: &str, paths: &[PathBuf], taking: Taking) -> Result<Taking> {
    files::put(paths, taking)?;
    Ok(taking)
}

pub(crate) fn files() -> Result<Option<Files>> {
    files::read()
}

pub(crate) fn run_holder() -> Option<ExitCode> {
    None
}
