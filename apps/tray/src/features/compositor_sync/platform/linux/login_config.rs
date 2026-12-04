use anyhow::{Context, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

pub(super) const FILE: &str = ".nvidia-settings-rc";
const ATTRIBUTE: &str = "AllowFlipping";

pub(super) fn allow_flipping() -> Option<bool> {
    stored(&std::fs::read_to_string(path().ok()?).ok()?)
}

pub(super) fn set_allow_flipping(allowed: bool) -> Result<()> {
    let path = path()?;
    let path = std::fs::canonicalize(&path)
        .with_context(|| format!("{} is not there to edit", path.display()))?;
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("{} could not be read", path.display()))?;
    let mode = std::fs::metadata(&path)
        .with_context(|| format!("{} could not be inspected", path.display()))?
        .permissions()
        .mode()
        & 0o7777;
    qol_fs::atomic_write_durable_mode(&path, rewritten(&text, allowed).as_bytes(), mode)
        .with_context(|| format!("{} could not be written", path.display()))
}

fn path() -> Result<PathBuf> {
    Ok(crate::paths::user_home_dir()?.join(FILE))
}

fn stored(text: &str) -> Option<bool> {
    let mut flags = text.lines().filter_map(flag).peekable();
    flags.peek()?;
    Some(flags.any(|allowed| allowed))
}

fn flag(line: &str) -> Option<bool> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    if key.rsplit('/').next()?.trim() != ATTRIBUTE {
        return None;
    }
    match value.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn rewritten(text: &str, allowed: bool) -> String {
    let value = if allowed { "1" } else { "0" };
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches(['\n', '\r']);
            match (flag(body), body.split_once('=')) {
                (Some(_), Some((key, _))) => format!("{key}={value}{}", &line[body.len()..]),
                _ => line.to_string(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = "# Generated on Wed Sep 16 12:10:17 2026\n\nRcFileLocale = C\n\n0/SyncToVBlank=1\n0/AllowFlipping=1\n0/FXAA=0\n";

    #[test]
    fn the_stored_flag_is_read_from_any_screen_and_comments_are_skipped() {
        let cases = [
            ("on for screen 0", SAVED, Some(true)),
            ("off", "0/AllowFlipping=0\n", Some(false)),
            ("named display", "host:0.0/AllowFlipping=1\n", Some(true)),
            ("no screen prefix", "AllowFlipping = 1\n", Some(true)),
            (
                "one screen still on",
                "0/AllowFlipping=0\n1/AllowFlipping=1\n",
                Some(true),
            ),
            ("commented out", "# 0/AllowFlipping=1\n", None),
            ("another attribute", "0/AllowFlippingExtra=1\n", None),
            ("not stored", "0/SyncToVBlank=1\n", None),
            ("unreadable value", "0/AllowFlipping=yes\n", None),
            ("empty file", "", None),
        ];
        for (name, text, expected) in cases {
            assert_eq!(stored(text), expected, "{name}");
        }
    }

    #[test]
    fn a_rewrite_changes_only_the_flag_and_keeps_every_other_byte() {
        let off = rewritten(SAVED, false);
        assert_eq!(off, SAVED.replace("AllowFlipping=1", "AllowFlipping=0"));
        assert_eq!(rewritten(&off, true), SAVED, "a restore is exact");
        let cases = [
            (
                "windows line ends",
                "0/AllowFlipping=1\r\n0/FXAA=0\r\n",
                "0/AllowFlipping=0\r\n0/FXAA=0\r\n",
            ),
            ("no final newline", "0/AllowFlipping=1", "0/AllowFlipping=0"),
            (
                "a comment stays",
                "# 0/AllowFlipping=1\n",
                "# 0/AllowFlipping=1\n",
            ),
            (
                "every screen",
                "0/AllowFlipping=1\n1/AllowFlipping=1\n",
                "0/AllowFlipping=0\n1/AllowFlipping=0\n",
            ),
            ("nothing stored", "0/FXAA=0\n", "0/FXAA=0\n"),
        ];
        for (name, text, expected) in cases {
            assert_eq!(rewritten(text, false), expected, "{name}");
        }
    }
}
