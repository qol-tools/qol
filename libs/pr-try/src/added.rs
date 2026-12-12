use crate::install::{SwapKind, Swapped};
use crate::{platform, plugin_list, Places, RecordFile, State};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const PLUGIN_TOML: &str = "plugin.toml";
const STAGING_PREFIX: &str = ".pr-try-";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Add,
    Skip(&'static str),
}

impl Verdict {
    pub(crate) fn of(places: &Places, id: &str, carries_plugin_toml: bool) -> Self {
        let folder = places.plugins.join(id);
        if !carries_plugin_toml {
            return Self::Skip("not installed here, skipped");
        }
        if fs::symlink_metadata(&folder).is_ok() {
            return Self::Skip("its folder here holds no build of it, skipped");
        }
        if !plugin_list::kept(&places.config) {
            return Self::Skip("the tray has not listed its plugins here yet, skipped");
        }
        match plugin_list::lists(&places.config, id) {
            Ok(true) => Self::Skip("listed from another folder here, skipped"),
            Ok(false) => Self::Add,
            Err(_) => Self::Skip("the tray's plugin list is unreadable, skipped"),
        }
    }
}

pub(crate) struct Addition<'a> {
    pub(crate) id: &'a str,
    pub(crate) build: &'a Path,
    pub(crate) binary: &'a Path,
    pub(crate) bin_name: &'a str,
    pub(crate) contract_files: &'a [String],
}

pub(crate) fn install(
    addition: &Addition<'_>,
    places: &Places,
    state: &mut State,
    state_path: &Path,
) -> Result<()> {
    let folder = places.plugins.join(addition.id);
    if !state
        .plugins
        .iter()
        .any(|swapped| swapped.id == addition.id)
    {
        state.plugins.push(Swapped {
            id: addition.id.to_string(),
            target: folder.join(addition.bin_name),
            backup: places.backup_for(addition.id, addition.bin_name),
            kind: SwapKind::Added,
        });
    }
    state.save(state_path)?;
    let staging = staging_folder(&folder)?;
    remove_folder(&staging)?;
    fs::create_dir_all(&staging).with_context(|| format!("creating {}", staging.display()))?;
    copy(addition.binary, &staging.join(addition.bin_name))?;
    platform::make_runnable(&staging.join(addition.bin_name))?;
    for name in
        std::iter::once(PLUGIN_TOML).chain(addition.contract_files.iter().map(String::as_str))
    {
        copy(&addition.build.join(name), &staging.join(name))?;
    }
    remove_folder(&folder)?;
    fs::rename(&staging, &folder)
        .with_context(|| format!("moving {} to {}", staging.display(), folder.display()))?;
    plugin_list::add(&places.config, addition.id, &folder)
}

pub(crate) fn unlist(places: &Places, swapped: &Swapped) -> Result<()> {
    plugin_list::remove(&places.config, &swapped.id, crate::folder(&swapped.target)?)
}

pub(crate) fn remove(swapped: &Swapped) -> Result<()> {
    let folder = crate::folder(&swapped.target)?;
    remove_folder(&staging_folder(folder)?)?;
    remove_folder(folder)
}

fn staging_folder(folder: &Path) -> Result<PathBuf> {
    let name = folder
        .file_name()
        .with_context(|| format!("{} has no name", folder.display()))?;
    let mut staged = std::ffi::OsString::from(STAGING_PREFIX);
    staged.push(name);
    Ok(folder.with_file_name(staged))
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    fs::copy(source, target)
        .with_context(|| format!("copying {} to {}", source.display(), target.display()))?;
    Ok(())
}

fn remove_folder(folder: &Path) -> Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", folder.display()))
        }
        _ => Ok(()),
    }
}
