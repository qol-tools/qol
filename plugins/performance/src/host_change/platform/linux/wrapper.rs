use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::digest::sha256_hex;
use crate::host_change::ChangeError;

const SHEBANG: &str = "#!/bin/sh\n";
const MARKER: &str = "# qol-performance-wrapper v2 sha256:";
const OWNER_EXECUTE: u32 = 0o100;
const OTHER_WRITERS: u32 = 0o022;

pub(super) fn check_plugin(binary: &Path) -> Result<(), String> {
    let file = fs::symlink_metadata(binary)
        .map_err(|error| format!("Cannot check {}: {error}", binary.display()))?;
    let user = fs::metadata("/proc/self")
        .map_err(|error| format!("Cannot check the current user: {error}"))?;
    if !file.is_file() || file.uid() != user.uid() || file.mode() & OWNER_EXECUTE == 0 {
        return Err(
            "Reinstall Performance. Its executable must belong to you and be runnable.".into(),
        );
    }
    if file.mode() & OTHER_WRITERS != 0 {
        return Err(
            "Reinstall Performance. Its executable allows other users to write to it.".into(),
        );
    }
    Ok(())
}

pub(super) fn render(
    plugin_binary: &Path,
    command: &str,
    real: &Path,
) -> Result<String, ChangeError> {
    let plugin = quoted_path(plugin_binary)?;
    let real = quoted_path(real)?;
    let command = quoted_word(command)?;
    let tail = format!(
        "if [ \"$(id -u)\" != 0 ] && [ -x {plugin} ] && [ -O {plugin} ] && [ -z \"$(find {plugin} -maxdepth 0 -perm /022 2>/dev/null)\" ]; then\n  exec {plugin} start {command} --real {real} -- \"$@\"\nfi\nexec {real} \"$@\"\n"
    );
    let sum = sha256_hex(&[SHEBANG.as_bytes(), tail.as_bytes()]);
    Ok(format!("{SHEBANG}{MARKER}{sum}\n{tail}"))
}

pub(crate) fn is_wrapper(program: &Path) -> bool {
    use std::io::Read;

    let Ok(file) = fs::File::open(program) else {
        return false;
    };
    let mut bytes = Vec::new();
    file.take(64 * 1024).read_to_end(&mut bytes).is_ok() && verdict(&bytes).is_some()
}

pub(super) fn verdict(content: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(content).ok()?;
    let tail = text.strip_prefix(SHEBANG)?;
    let (marker, tail) = tail.split_once('\n')?;
    let recorded = marker.strip_prefix(MARKER)?;
    let expected = sha256_hex(&[SHEBANG.as_bytes(), tail.as_bytes()]);
    (recorded == expected).then(|| sha256_hex(&[content]))
}

fn quoted_path(path: &Path) -> Result<String, ChangeError> {
    match path.to_str() {
        Some(text) if path.is_absolute() && !text.contains(['\'', '\n', '\0']) => {
            Ok(format!("'{text}'"))
        }
        _ => Err(unwritable(&path.display().to_string())),
    }
}

fn quoted_word(word: &str) -> Result<String, ChangeError> {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if plain {
        Ok(format!("'{word}'"))
    } else {
        Err(unwritable(word))
    }
}

fn unwritable(text: &str) -> ChangeError {
    ChangeError::Unavailable(format!("{text} cannot be written into a starter script."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered() -> String {
        render(
            Path::new("/opt/qol/performance"),
            "discord",
            Path::new("/usr/bin/discord.qol-real"),
        )
        .unwrap()
    }

    #[test]
    fn the_launcher_requires_an_executable_only_its_owner_can_write() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("performance");
        fs::write(&plugin, b"plugin").unwrap();
        for (mode, accepted) in [
            (0o775, false),
            (0o757, false),
            (0o644, false),
            (0o755, true),
            (0o700, true),
        ] {
            fs::set_permissions(&plugin, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(check_plugin(&plugin).is_ok(), accepted, "{mode:o}");
        }
    }

    #[test]
    fn the_starter_is_plain_sh_that_falls_back_to_the_real_launcher() {
        let text = rendered();
        assert!(text.starts_with("#!/bin/sh\n# qol-performance-wrapper v2 sha256:"));
        assert!(text.contains(
            "if [ \"$(id -u)\" != 0 ] && [ -x '/opt/qol/performance' ] && [ -O '/opt/qol/performance' ] && [ -z \"$(find '/opt/qol/performance' -maxdepth 0 -perm /022 2>/dev/null)\" ]; then\n"
        ));
        assert!(text.contains(
            "  exec '/opt/qol/performance' start 'discord' --real '/usr/bin/discord.qol-real' -- \"$@\"\nfi\n"
        ));
        assert!(text.ends_with("exec '/usr/bin/discord.qol-real' \"$@\"\n"));
    }

    #[test]
    fn only_the_installed_wrapper_should_delegate_to_the_second_start() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("app");
        fs::write(&program, rendered()).unwrap();
        assert!(is_wrapper(&program));
        fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        assert!(!is_wrapper(&program));
    }

    #[test]
    fn a_starter_we_wrote_verifies_and_reports_its_file_sha() {
        let text = rendered();
        assert_eq!(
            verdict(text.as_bytes()),
            Some(sha256_hex(&[text.as_bytes()]))
        );
    }

    #[test]
    fn any_edit_or_foreign_file_fails_the_check() {
        let text = rendered();
        let cases = [
            ("appended line", format!("{text}echo hi\n")),
            ("changed path", text.replace("/opt/qol", "/opt/evil")),
            (
                "no marker",
                "#!/bin/sh\nexec /usr/bin/discord.real \"$@\"\n".to_string(),
            ),
            ("no shebang", text.replacen("#!/bin/sh\n", "", 1)),
            ("empty", String::new()),
        ];
        for (label, content) in cases {
            assert_eq!(verdict(content.as_bytes()), None, "case: {label}");
        }
        assert_eq!(verdict(&[0xff, 0xfe]), None);
    }

    #[test]
    fn paths_that_could_break_out_of_the_quotes_are_refused() {
        let cases = [
            ("quote", "/opt/it's/performance"),
            ("newline", "/opt/a\nb/performance"),
            ("relative", "performance"),
            ("empty", ""),
        ];
        for (label, path) in cases {
            let result = render(Path::new(path), "discord", Path::new("/usr/bin/real"));
            assert!(
                matches!(result, Err(ChangeError::Unavailable(_))),
                "case: {label}"
            );
        }
        let odd_command = render(
            Path::new("/opt/qol/performance"),
            "dis cord",
            Path::new("/usr/bin/real"),
        );
        assert!(matches!(odd_command, Err(ChangeError::Unavailable(_))));
    }
}
