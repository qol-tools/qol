use std::process::ExitCode;

use anyhow::{bail, Result};

use crate::Content;

pub(crate) fn put(_app: &str, _content: Content, _data: &[u8]) -> Result<()> {
    bail!("qol takes the clipboard itself on Linux only")
}

pub(crate) fn run_holder() -> Option<ExitCode> {
    None
}
