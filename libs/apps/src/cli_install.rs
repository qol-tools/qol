use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub const CLI_BINARY_NAME: &str = "qol";

pub fn cargo_home(from_env: Option<&OsStr>, home: &Path) -> PathBuf {
    match from_env {
        Some(path) => PathBuf::from(path),
        None => home.join(".cargo"),
    }
}

pub fn installed_cli(cargo_home: &Path) -> PathBuf {
    cargo_home
        .join("bin")
        .join(format!("{CLI_BINARY_NAME}{}", std::env::consts::EXE_SUFFIX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_installed_in_the_cargo_bin_folder() {
        let home = Path::new("home");
        let cases = [
            (None, home.join(".cargo")),
            (Some(OsStr::new("elsewhere")), PathBuf::from("elsewhere")),
        ];
        for (from_env, expected) in cases {
            let cargo_home = cargo_home(from_env, home);
            assert_eq!(cargo_home, expected, "{from_env:?}");
            let installed = installed_cli(&cargo_home);
            assert_eq!(installed.parent(), Some(expected.join("bin").as_path()));
            assert_eq!(installed.file_stem(), Some(OsStr::new("qol")));
        }
    }
}
