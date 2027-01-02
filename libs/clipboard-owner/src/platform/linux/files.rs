use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Taking;

pub(super) const URI_LIST: &str = "text/uri-list";
pub(super) const MARKED_FILES: &str = "x-special/gnome-copied-files";
pub(super) const CUT_MARK: &str = "application/x-kde-cutselection";
pub(super) const CUT_MARK_SET: &[u8] = b"1";
const BETWEEN: u8 = 0;

pub(super) fn payload(paths: &[PathBuf]) -> Vec<u8> {
    paths
        .iter()
        .map(|path| path.as_os_str().as_bytes())
        .collect::<Vec<_>>()
        .join(&BETWEEN)
}

pub(super) struct FileForms {
    pub(super) plain: Arc<[u8]>,
    pub(super) uri_list: Arc<[u8]>,
    pub(super) marked: Arc<[u8]>,
}

impl FileForms {
    pub(super) fn read(payload: &[u8], taking: Taking) -> Self {
        let paths: Vec<&Path> = payload
            .split(|byte| *byte == BETWEEN)
            .map(|path| Path::new(OsStr::from_bytes(path)))
            .collect();
        let uris: Vec<String> = paths.iter().map(|path| qol_fs::file_uri(path)).collect();
        let plain = paths
            .iter()
            .map(|path| path.as_os_str().as_bytes())
            .collect::<Vec<_>>()
            .join(&b'\n');
        Self {
            plain: plain.into(),
            uri_list: uris
                .iter()
                .map(|uri| format!("{uri}\r\n"))
                .collect::<String>()
                .into_bytes()
                .into(),
            marked: format!("{}\n{}", word(taking), uris.join("\n"))
                .into_bytes()
                .into(),
        }
    }
}

fn word(taking: Taking) -> &'static str {
    match taking {
        Taking::Copy => "copy",
        Taking::Cut => "cut",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_reach_other_apps_in_every_form_they_read() {
        let paths = [PathBuf::from("/a b/x.txt"), PathBuf::from("/c")];
        for (taking, word) in [(Taking::Copy, "copy"), (Taking::Cut, "cut")] {
            let forms = FileForms::read(&payload(&paths), taking);
            assert_eq!(&forms.plain[..], b"/a b/x.txt\n/c");
            assert_eq!(&forms.uri_list[..], b"file:///a%20b/x.txt\r\nfile:///c\r\n");
            assert_eq!(
                String::from_utf8_lossy(&forms.marked),
                format!("{word}\nfile:///a%20b/x.txt\nfile:///c")
            );
        }
    }
}
