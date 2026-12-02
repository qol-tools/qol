use std::env;
use std::path::{Path, PathBuf};

pub(super) const INSTALL_HINT: &str = "Install ffmpeg with: winget install Gyan.FFmpeg";

const EXECUTABLE: &str = "ffmpeg.exe";
const WINGET_PACKAGE_PREFIX: &str = "Gyan.FFmpeg";

pub(super) fn resolve_ffmpeg() -> Option<PathBuf> {
    let beside_shot = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(EXECUTABLE)));
    let mut known: Vec<PathBuf> = beside_shot.into_iter().collect();
    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        known.extend(winget_packages(Path::new(&local_app_data)));
    }
    qol_process::locate_with(EXECUTABLE, &known).ok()
}

fn winget_packages(local_app_data: &Path) -> Vec<PathBuf> {
    let packages = local_app_data
        .join("Microsoft")
        .join("WinGet")
        .join("Packages");
    let Ok(entries) = std::fs::read_dir(packages) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(WINGET_PACKAGE_PREFIX)
        })
        .filter_map(|entry| std::fs::read_dir(entry.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|build| build.path().join("bin").join(EXECUTABLE))
        .collect()
}
