pub mod platform;
pub mod serving;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use qol_sync::Mutex;

static CUT_TAKEN_AS_COPY: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taking {
    Copy,
    Cut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub paths: Vec<PathBuf>,
    pub taking: Taking,
}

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

pub fn put_files(app: &str, paths: &[PathBuf], taking: Taking) -> Result<Taking> {
    let taken = platform::put_files(app, paths, taking)?;
    let cut_lost = taking == Taking::Cut && taken == Taking::Copy;
    *CUT_TAKEN_AS_COPY.lock() = if cut_lost { paths.to_vec() } else { Vec::new() };
    Ok(taken)
}

pub fn files() -> Result<Option<Files>> {
    let Some(mut files) = platform::files()? else {
        return Ok(None);
    };
    if files.paths == *CUT_TAKEN_AS_COPY.lock() {
        files.taking = Taking::Cut;
    }
    Ok(Some(files))
}

pub fn run_holder() -> Option<ExitCode> {
    platform::run_holder()
}
