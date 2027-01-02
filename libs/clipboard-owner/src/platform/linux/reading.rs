use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use anyhow::Result;
use x11rb::protocol::xproto::ConnectionExt as _;

use super::files::{CUT_MARK, CUT_MARK_SET, MARKED_FILES, URI_LIST};
use super::selection::hidden_window;
use super::transfer::X11Transfer;
use crate::{Files, Taking};

pub(super) const MOST_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn from_x11() -> Result<Option<Files>> {
    let (conn, screen) = x11rb::connect(None)?;
    let window = hidden_window(&conn, screen)?;
    let transfer = X11Transfer::new(&conn, window, MOST_BYTES)?;
    found(|kind| {
        let target = conn.intern_atom(false, kind.as_bytes())?.reply()?.atom;
        transfer.read(&conn, target, x11rb::CURRENT_TIME, |_| Ok(()))
    })
}

pub(super) fn found(
    mut read: impl FnMut(&str) -> Result<Option<Vec<u8>>>,
) -> Result<Option<Files>> {
    if let Some(files) = read(MARKED_FILES)?.and_then(|data| marked(&data)) {
        return Ok(Some(files));
    }
    let Some(paths) = read(URI_LIST)?.and_then(|data| paths(&String::from_utf8_lossy(&data)))
    else {
        return Ok(None);
    };
    let cut = read(CUT_MARK)?.is_some_and(|mark| mark.starts_with(CUT_MARK_SET));
    let taking = if cut { Taking::Cut } else { Taking::Copy };
    Ok(Some(Files { paths, taking }))
}

fn marked(data: &[u8]) -> Option<Files> {
    let text = String::from_utf8_lossy(data);
    let (word, list) = text.split_once('\n')?;
    let taking = match word.trim_end() {
        "copy" => Taking::Copy,
        "cut" => Taking::Cut,
        _ => return None,
    };
    Some(Files {
        paths: paths(list)?,
        taking,
    })
}

fn paths(list: &str) -> Option<Vec<PathBuf>> {
    let paths: Vec<PathBuf> = list
        .lines()
        .filter_map(|line| qol_fs::file_uri_bytes(line.trim_end()))
        .map(|path| PathBuf::from(OsString::from_vec(path)))
        .collect();
    (!paths.is_empty()).then_some(paths)
}

#[cfg(test)]
mod tests {
    use super::super::files::{payload, FileForms};
    use super::*;

    type Offer<'a> = &'a [(&'a str, &'a [u8])];

    fn read(offered: Offer) -> Option<Files> {
        found(|kind| {
            Ok(offered
                .iter()
                .find(|(name, _)| *name == kind)
                .map(|(_, data)| data.to_vec()))
        })
        .unwrap()
    }

    fn files(paths: &[&str], taking: Taking) -> Option<Files> {
        Some(Files {
            paths: paths.iter().map(PathBuf::from).collect(),
            taking,
        })
    }

    #[test]
    fn files_are_read_from_every_form_other_apps_offer() {
        let list: &[u8] = b"# copied\r\nfile:///a%20b\r\nhttps://x.y/z\r\n";
        let cases: &[(Offer, Option<Files>)] = &[
            (&[], None),
            (&[("text/plain", b"/a")], None),
            (&[(URI_LIST, b"https://x.y/z\r\n")], None),
            (&[(URI_LIST, list)], files(&["/a b"], Taking::Copy)),
            (
                &[(URI_LIST, list), (CUT_MARK, b"1")],
                files(&["/a b"], Taking::Cut),
            ),
            (
                &[(URI_LIST, list), (CUT_MARK, b"0")],
                files(&["/a b"], Taking::Copy),
            ),
            (
                &[
                    (MARKED_FILES, b"cut\nfile:///c\nfile:///d"),
                    (URI_LIST, list),
                ],
                files(&["/c", "/d"], Taking::Cut),
            ),
            (
                &[(MARKED_FILES, b"link\nfile:///c"), (URI_LIST, list)],
                files(&["/a b"], Taking::Copy),
            ),
        ];
        for (offered, expected) in cases {
            assert_eq!(&read(offered), expected, "{offered:?}");
        }
    }

    #[test]
    fn what_qol_offers_reads_back_the_same() {
        let names = ["/a b/x%.txt", "/c"];
        for taking in [Taking::Copy, Taking::Cut] {
            let forms = FileForms::read(&payload(&names.map(PathBuf::from)), taking);
            let expected = files(&names, taking);
            assert_eq!(read(&[(MARKED_FILES, &forms.marked)]), expected);
        }
    }
}
