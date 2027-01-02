use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;

use anyhow::Result;
use windows_sys::Win32::System::Ole::CF_HDROP;

use super::raw::{registered_format, write_clipboard};
use crate::Taking;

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
