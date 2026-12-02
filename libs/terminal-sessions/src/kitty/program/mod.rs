use std::path::PathBuf;

mod platform;

const KITTEN: &str = "kitten";

pub fn locate_kitten() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    qol_process::locate_with(KITTEN, &platform::install_candidates(home.as_deref())).ok()
}

pub(super) fn kitten_program() -> PathBuf {
    locate_kitten().unwrap_or_else(|| PathBuf::from(KITTEN))
}
