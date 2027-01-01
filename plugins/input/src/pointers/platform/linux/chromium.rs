use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const HEARS_EVERY_KEYBOARD: u32 = 160;
const SEPARATOR: &[u8] = b".0.";
const CHUNK: usize = 1 << 20;
const OVERLAP: usize = 32;

#[derive(Default)]
pub(super) struct Programs(HashMap<(u64, u64), bool>);

impl Programs {
    pub(super) fn hears_one_keyboard(&mut self, process: u32) -> io::Result<bool> {
        let program = File::open(format!("/proc/{process}/exe"))?;
        let found = program.metadata()?;
        let file = (found.dev(), found.ino());
        if let Some(&known) = self.0.get(&file) {
            return Ok(known);
        }
        let deaf = ships_chromium(process)?
            && newest_release(program)?.is_some_and(|release| release < HEARS_EVERY_KEYBOARD);
        self.0.insert(file, deaf);
        Ok(deaf)
    }
}

fn ships_chromium(process: u32) -> io::Result<bool> {
    let program = qol_process::process_image_path(process)?;
    let inside = program.strip_prefix("/").unwrap_or(&program);
    let seen = Path::new(&format!("/proc/{process}/root")).join(inside);
    seen.with_file_name("resources.pak").try_exists()
}

fn newest_release(mut program: impl Read) -> io::Result<Option<u32>> {
    let mut bytes = Vec::with_capacity(CHUNK + OVERLAP);
    let mut newest = None;
    while program
        .by_ref()
        .take(CHUNK as u64)
        .read_to_end(&mut bytes)?
        > 0
    {
        newest = newest.max(newest_in(&bytes));
        bytes.drain(..bytes.len().saturating_sub(OVERLAP));
    }
    Ok(newest)
}

fn newest_in(bytes: &[u8]) -> Option<u32> {
    bytes
        .windows(SEPARATOR.len())
        .enumerate()
        .filter(|&(_, found)| found == SEPARATOR)
        .filter_map(|(at, _)| release_around(bytes, at))
        .max()
}

fn release_around(bytes: &[u8], at: usize) -> Option<u32> {
    let (before, release) = bytes[at.checked_sub(4)?..at].split_first()?;
    let (build, rest) = digits(&bytes[at + SEPARATOR.len()..]);
    let (patch, rest) = digits(rest.strip_prefix(b".")?);
    let whole = !in_version(*before)
        && !in_version(*rest.first()?)
        && (4..=5).contains(&build.len())
        && (1..=3).contains(&patch.len());
    if !whole {
        return None;
    }
    std::str::from_utf8(release).ok()?.parse().ok()
}

fn digits(bytes: &[u8]) -> (&[u8], &[u8]) {
    let end = bytes.iter().position(|byte| !byte.is_ascii_digit());
    bytes.split_at(end.unwrap_or(bytes.len()))
}

fn in_version(byte: u8) -> bool {
    byte.is_ascii_digit() || byte == b'.'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_chromium_version_in_a_program_is_its_own() {
        let cases: [(&str, &[u8], Option<u32>); 10] = [
            ("a user agent", b"\0Chrome/152.0.7977.169 \0", Some(152)),
            ("a bare version", b"\x00159.0.8154.112\0", Some(159)),
            (
                "an older one beside it",
                b"\x00148.0.7778.280\0 110.0.5415.0\0",
                Some(148),
            ),
            ("a made up user agent", b" Chrome/120.0.0.0 ", None),
            ("an address", b" 192.0.2.146 ", None),
            ("a longer number", b" 2153.0.8010.12 ", None),
            ("a longer version", b" 153.0.8010.12.4 ", None),
            ("a letter in the number", b" a53.0.8010.12 ", None),
            ("cut off", b" 153.0.8010.1", None),
            ("nothing", b"", None),
        ];
        for (case, bytes, expected) in cases {
            assert_eq!(newest_in(bytes), expected, "case: {case}");
        }
    }

    #[test]
    fn a_version_across_two_reads_is_found() {
        let version = b"\0Chrome/153.0.8010.12\0";
        for before in CHUNK - version.len()..=CHUNK {
            let mut program = vec![b'x'; before];
            program.extend_from_slice(version);
            program.extend_from_slice(&[0; OVERLAP]);
            let found = newest_release(program.as_slice()).unwrap();
            assert_eq!(found, Some(153), "{before} bytes before");
        }
    }
}
