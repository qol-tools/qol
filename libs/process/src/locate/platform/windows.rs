use std::path::{Path, PathBuf};

const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

pub(in crate::locate) fn extensions() -> Vec<String> {
    parse_pathext(std::env::var("PATHEXT").ok().as_deref())
}

pub(in crate::locate) fn is_executable(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

pub(in crate::locate) fn system_dirs() -> Vec<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").map(|dir| {
        PathBuf::from(dir)
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
    });
    let machine =
        std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("WinGet").join("Links"));
    let system = std::env::var_os("SystemRoot").map(|dir| PathBuf::from(dir).join("System32"));
    local.into_iter().chain(machine).chain(system).collect()
}

fn parse_pathext(value: Option<&str>) -> Vec<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(DEFAULT_PATHEXT)
        .split(';')
        .map(str::trim)
        .filter(|extension| extension.starts_with('.'))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pathext_falls_back_to_the_windows_default_and_drops_junk() {
        let cases: [(Option<&str>, &[&str]); 3] = [
            (None, &[".COM", ".EXE", ".BAT", ".CMD"]),
            (Some("  "), &[".COM", ".EXE", ".BAT", ".CMD"]),
            (Some(".EXE; .PS1 ;exe;"), &[".EXE", ".PS1"]),
        ];
        for (value, expected) in cases {
            assert_eq!(parse_pathext(value), expected, "{value:?}");
        }
    }
}
