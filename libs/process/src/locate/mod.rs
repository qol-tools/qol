mod platform;

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotFound {
    pub tool: String,
    pub tried: Vec<PathBuf>,
}

impl fmt::Display for NotFound {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.tried.is_empty() {
            return write!(
                formatter,
                "{} was not found: there was no place to look",
                self.tool
            );
        }
        let tried: Vec<String> = self
            .tried
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        write!(
            formatter,
            "{} is in none of: {}",
            self.tool,
            tried.join(", ")
        )
    }
}

impl std::error::Error for NotFound {}

pub fn locate(tool: &str) -> Result<PathBuf, NotFound> {
    locate_with(tool, &[])
}

pub fn locate_with(tool: &str, known: &[PathBuf]) -> Result<PathBuf, NotFound> {
    search(
        tool,
        &search_dirs(std::env::var_os("PATH"), platform::system_dirs()),
        known,
        &platform::extensions(),
        platform::is_executable,
    )
}

pub fn command(tool: &str) -> Command {
    Command::new(locate(tool).unwrap_or_else(|_| PathBuf::from(tool)))
}

pub fn locate_privileged(tool: &str, known: &[PathBuf]) -> Result<PathBuf, NotFound> {
    search(tool, &[], known, &[], platform::is_executable)
}

fn search_dirs(path: Option<OsString>, system: Vec<PathBuf>) -> Vec<PathBuf> {
    path.map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .chain(system)
        .collect()
}

fn search(
    tool: &str,
    dirs: &[PathBuf],
    known: &[PathBuf],
    extensions: &[String],
    is_executable: impl Fn(&Path) -> bool,
) -> Result<PathBuf, NotFound> {
    let named = Path::new(tool);
    let bases: Vec<PathBuf> = if tool.is_empty() {
        Vec::new()
    } else if named.is_absolute() || named.components().count() > 1 {
        vec![named.to_path_buf()]
    } else {
        dirs.iter()
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(named))
            .collect()
    };
    let candidates = bases
        .iter()
        .flat_map(|base| with_extensions(base, extensions))
        .chain(known.iter().filter(|path| path.is_absolute()).cloned());
    let mut tried = Vec::new();
    for candidate in candidates {
        if tried.contains(&candidate) {
            continue;
        }
        if is_executable(&candidate) {
            return Ok(candidate);
        }
        tried.push(candidate);
    }
    Err(NotFound {
        tool: tool.to_string(),
        tried,
    })
}

fn with_extensions(base: &Path, extensions: &[String]) -> Vec<PathBuf> {
    let keep_bare = extensions.is_empty() || base.extension().is_some();
    let mut names: Vec<PathBuf> = keep_bare.then(|| base.to_path_buf()).into_iter().collect();
    names.extend(extensions.iter().map(|extension| {
        let mut name = base.as_os_str().to_owned();
        name.push(extension);
        PathBuf::from(name)
    }));
    names
}

#[cfg(test)]
mod tests;
