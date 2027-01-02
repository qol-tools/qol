use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use anyhow::Result;
use windows_sys::Win32::System::Ole::CF_HDROP;

use super::raw::{read_clipboard, registered_format, write_clipboard};
use crate::{Files, Taking};

const LIST_HEADER_BYTES: u32 = 20;
const WIDE_NAMES: u32 = 1;
const EFFECT_FORMAT_NAME: &str = "Preferred DropEffect";
const EFFECT_COPY: u32 = 1;
const EFFECT_MOVE: u32 = 2;

pub(super) fn put(paths: &[PathBuf], taking: Taking) -> Result<()> {
    let list = file_list(paths);
    let effect = effect(taking).to_le_bytes();
    let effect_format = registered_format(EFFECT_FORMAT_NAME)?;
    write_clipboard(&[(u32::from(CF_HDROP), &list), (effect_format, &effect)])
}

pub(super) fn read() -> Result<Option<Files>> {
    let effect_format = registered_format(EFFECT_FORMAT_NAME)?;
    let [list, effect] = read_clipboard([u32::from(CF_HDROP), effect_format])?;
    let Some(paths) = list.as_deref().and_then(listed) else {
        return Ok(None);
    };
    let cut = effect
        .as_deref()
        .and_then(number)
        .is_some_and(|effect| effect & EFFECT_MOVE != 0);
    let taking = if cut { Taking::Cut } else { Taking::Copy };
    Ok(Some(Files { paths, taking }))
}

fn number(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.first_chunk()?))
}

fn listed(list: &[u8]) -> Option<Vec<PathBuf>> {
    let names = usize::try_from(number(list)?).ok()?;
    if number(list.get(16..)?)? == 0 {
        return None;
    }
    let names: Vec<u16> = list
        .get(names..)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let paths: Vec<PathBuf> = names
        .split(|unit| *unit == 0)
        .take_while(|name| !name.is_empty())
        .map(|name| PathBuf::from(OsString::from_wide(name)))
        .collect();
    (!paths.is_empty()).then_some(paths)
}

fn effect(taking: Taking) -> u32 {
    match taking {
        Taking::Copy => EFFECT_COPY,
        Taking::Cut => EFFECT_MOVE,
    }
}

fn file_list(paths: &[PathBuf]) -> Vec<u8> {
    let no_point = [0u8; 12];
    let names = paths
        .iter()
        .flat_map(|path| path.as_os_str().encode_wide().chain([0]))
        .chain([0])
        .flat_map(u16::to_le_bytes);
    LIST_HEADER_BYTES
        .to_le_bytes()
        .into_iter()
        .chain(no_point)
        .chain(WIDE_NAMES.to_le_bytes())
        .chain(names)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_list_reads_back_the_same() {
        let paths = vec![PathBuf::from("C:\\a b"), PathBuf::from("D:\\b")];
        assert_eq!(listed(&file_list(&paths)), Some(paths));
        assert_eq!(listed(&file_list(&[])), None);
        assert_eq!(listed(&[]), None);
    }

    #[test]
    fn the_file_list_ends_every_name_and_then_itself() {
        let list = file_list(&[PathBuf::from("C:\\a"), PathBuf::from("D:\\b")]);
        assert_eq!(list[..4], 20u32.to_le_bytes());
        assert_eq!(list[4..16], [0; 12]);
        assert_eq!(list[16..20], 1u32.to_le_bytes());
        let names: Vec<u16> = list[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        assert_eq!(String::from_utf16_lossy(&names), "C:\\a\0D:\\b\0\0");
    }
}
