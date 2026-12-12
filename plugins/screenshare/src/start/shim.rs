use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

const HEADER: &[u8] = b"#!/bin/sh\n# qol-screenshare start shim\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShimFile {
    Absent,
    Ours,
    Foreign,
}

pub(super) fn start_shim(plugin: &Path, shim: &Path, command: &str) -> Vec<u8> {
    let mut text = HEADER.to_vec();
    assign(&mut text, "plugin", plugin.as_os_str());
    assign(&mut text, "shim", shim.as_os_str());
    assign(&mut text, "command", OsStr::new(command));
    text.extend_from_slice(
        br#"if [ -x "$plugin" ]; then
  exec "$plugin" start "$command" -- "$@"
fi
self=$(readlink -f -- "$shim" 2>/dev/null) || self=$shim
set -f
IFS=:
for dir in $PATH; do
  [ -n "$dir" ] || continue
  candidate=$dir/$command
  [ -f "$candidate" ] && [ -x "$candidate" ] || continue
  real=$(readlink -f -- "$candidate" 2>/dev/null) || real=$candidate
  [ "$real" = "$self" ] && continue
  head -c 64 -- "$candidate" 2>/dev/null | grep -q '^# qol-screenshare start shim$' && continue
  exec "$candidate" "$@"
done
printf '%s: not found\n' "$command" >&2
exit 127
"#,
    );
    text
}

pub(super) fn opener_shim(opener: &Path, env: &[(OsString, Option<OsString>)]) -> Vec<u8> {
    let mut text = HEADER.to_vec();
    text.extend_from_slice(b"exec env");
    for (name, value) in env {
        match value {
            Some(value) => {
                let mut word = name.clone();
                word.push("=");
                word.push(value);
                text.push(b' ');
                text.extend(quoted(&word));
            }
            None => {
                text.extend_from_slice(b" -u ");
                text.extend(quoted(name));
            }
        }
    }
    text.push(b' ');
    text.extend(quoted(opener.as_os_str()));
    text.extend_from_slice(b" \"$@\"\n");
    text
}

pub(super) fn classify(path: &Path) -> io::Result<ShimFile> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ShimFile::Absent),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() {
        return Ok(ShimFile::Foreign);
    }
    if is_ours(path)? {
        return Ok(ShimFile::Ours);
    }
    Ok(ShimFile::Foreign)
}

pub(super) fn is_ours(path: &Path) -> io::Result<bool> {
    let mut start = Vec::with_capacity(HEADER.len());
    File::open(path)?
        .take(HEADER.len() as u64)
        .read_to_end(&mut start)?;
    Ok(start == HEADER)
}

pub(super) fn remove_if_ours(path: &Path) -> io::Result<bool> {
    match classify(path)? {
        ShimFile::Ours => fs::remove_file(path).map(|()| true),
        ShimFile::Absent | ShimFile::Foreign => Ok(false),
    }
}

fn assign(text: &mut Vec<u8>, name: &str, value: &OsStr) {
    text.extend_from_slice(name.as_bytes());
    text.push(b'=');
    text.extend(quoted(value));
    text.push(b'\n');
}

fn quoted(value: &OsStr) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for byte in value.as_encoded_bytes() {
        match byte {
            b'\'' => quoted.extend_from_slice(b"'\\''"),
            other => quoted.push(*other),
        }
    }
    quoted.push(b'\'');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_one_single_quoted_word() {
        let cases = [
            ("", "''"),
            ("plain", "'plain'"),
            ("a b", "'a b'"),
            ("it's", "'it'\\''s'"),
            ("$HOME `x` \"q\" \\ %U", "'$HOME `x` \"q\" \\ %U'"),
            ("line\nbreak", "'line\nbreak'"),
            ("''", "''\\'''\\'''"),
        ];
        for (value, expected) in cases {
            assert_eq!(
                quoted(OsStr::new(value)),
                expected.as_bytes(),
                "value: {value:?}"
            );
        }
    }

    #[test]
    fn the_start_shim_names_the_plugin_the_shim_and_the_command() {
        let text = start_shim(Path::new("/a/b/plugin bin"), Path::new("/c/d/foo"), "foo");
        let text = String::from_utf8(text).unwrap();

        assert!(text.starts_with("#!/bin/sh\n# qol-screenshare start shim\n"));
        assert!(text.contains("\nplugin='/a/b/plugin bin'\n"), "{text}");
        assert!(text.contains("\nshim='/c/d/foo'\n"), "{text}");
        assert!(text.contains("\ncommand='foo'\n"), "{text}");
        assert!(text.contains("exec \"$plugin\" start \"$command\" -- \"$@\""));
        assert!(text.ends_with("exit 127\n"));
    }

    #[test]
    fn the_opener_shim_sets_and_clears_each_variable_before_the_opener() {
        let env = [
            (OsString::from("A_TYPE"), Some(OsString::from("x11"))),
            (OsString::from("B_DISPLAY"), None),
            (OsString::from("C_VALUE"), Some(OsString::from("it's"))),
        ];
        let text = opener_shim(Path::new("/x/y/open"), &env);

        assert_eq!(
            String::from_utf8(text).unwrap(),
            "#!/bin/sh\n# qol-screenshare start shim\nexec env 'A_TYPE=x11' -u 'B_DISPLAY' \
             'C_VALUE=it'\\''s' '/x/y/open' \"$@\"\n"
        );
    }
}
