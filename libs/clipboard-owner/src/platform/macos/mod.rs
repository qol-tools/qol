use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSString, NSURL};

use crate::{Content, Files, Taking};

pub(crate) fn put(_app: &str, _content: Content, _data: &[u8]) -> Result<()> {
    bail!("qol takes the clipboard itself on Linux only")
}

pub(crate) fn put_files(_app: &str, paths: &[PathBuf], _taking: Taking) -> Result<Taking> {
    autoreleasepool(|_| {
        let files = paths
            .iter()
            .map(|path| {
                let path = path.to_str().context("the file name is not text")?;
                let file = NSURL::fileURLWithPath(&NSString::from_str(path));
                Ok(ProtocolObject::from_retained(file))
            })
            .collect::<Result<Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>>>>()?;
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        if !pasteboard.writeObjects(&NSArray::from_retained_slice(&files)) {
            bail!("macOS did not take the files");
        }
        Ok(Taking::Copy)
    })
}

pub(crate) fn files() -> Result<Option<Files>> {
    autoreleasepool(|_| {
        let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() else {
            return Ok(None);
        };
        let paths: Vec<PathBuf> = items
            .iter()
            .filter_map(|item| item.stringForType(unsafe { NSPasteboardTypeFileURL }))
            .filter_map(|url| NSURL::URLWithString(&url)?.filePathURL()?.path())
            .map(|path| PathBuf::from(path.to_string()))
            .collect();
        Ok((!paths.is_empty()).then_some(Files {
            paths,
            taking: Taking::Copy,
        }))
    })
}

pub(crate) fn run_holder() -> Option<ExitCode> {
    None
}
