use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Result};

use crate::{Content, Files, Taking};

pub(crate) fn put(_app: &str, _content: Content, _data: &[u8]) -> Result<()> {
    bail!("qol takes the clipboard itself on Linux only")
}

pub(crate) fn put_files(_app: &str, _paths: &[PathBuf], _taking: Taking) -> Result<Taking> {
    bail!("qol cannot copy files on this system")
}

pub(crate) fn files() -> Result<Option<Files>> {
    bail!("qol cannot read copied files on this system")
}

pub(crate) fn run_holder() -> Option<ExitCode> {
    None
}
