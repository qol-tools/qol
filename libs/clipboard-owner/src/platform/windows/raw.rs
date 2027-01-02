use std::ptr::null_mut;
use std::time::Duration;

use anyhow::{anyhow, Result};
use qol_platform::native::wide::wide_nul;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const OPEN_ATTEMPTS: u32 = 10;
const OPEN_RETRY_DELAY: Duration = Duration::from_millis(25);

pub fn registered_format(name: &str) -> Result<u32> {
    let wide = wide_nul(name);
    let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    if format == 0 {
        return Err(anyhow!(
            "failed to register the {name} clipboard format: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(format)
}

pub fn write_clipboard(entries: &[(u32, &[u8])]) -> Result<()> {
    let _clipboard = OpenClipboardGuard::open()?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err(anyhow!(
            "failed to empty the clipboard: {}",
            std::io::Error::last_os_error()
        ));
    }
    for (format, bytes) in entries {
        set_clipboard_bytes(*format, bytes)?;
    }
    Ok(())
}

struct OpenClipboardGuard;

impl OpenClipboardGuard {
    fn open() -> Result<Self> {
        for _ in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return Ok(Self);
            }
            std::thread::sleep(OPEN_RETRY_DELAY);
        }
        Err(anyhow!(
            "failed to open the clipboard: {}",
            std::io::Error::last_os_error()
        ))
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<()> {
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
    if memory.is_null() {
        return Err(anyhow!(
            "failed to allocate {} clipboard bytes: {}",
            bytes.len(),
            std::io::Error::last_os_error()
        ));
    }
    let target = unsafe { GlobalLock(memory) };
    if target.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { GlobalFree(memory) };
        return Err(anyhow!("failed to lock clipboard memory: {error}"));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        GlobalUnlock(memory);
    }
    if unsafe { SetClipboardData(format, memory) }.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { GlobalFree(memory) };
        return Err(anyhow!(
            "failed to place clipboard format {format}: {error}"
        ));
    }
    Ok(())
}
