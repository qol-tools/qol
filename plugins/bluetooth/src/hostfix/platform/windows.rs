use anyhow::{bail, Result};
use qol_runtime::NotHere;

const NO_HOST_FIX: NotHere = NotHere::new(
    &["apply_host_fix"],
    "Windows has no Bluetooth fixes in qol yet",
);

pub(crate) fn service_journal() -> Option<String> {
    None
}

pub(crate) fn audio_server() -> Option<String> {
    None
}

pub(crate) fn process_running(_process: &str) -> bool {
    false
}

pub(crate) fn stop_process(_process: &str) -> Result<()> {
    bail!(NO_HOST_FIX)
}

pub(crate) fn start_process(_process: &str) -> Result<()> {
    bail!(NO_HOST_FIX)
}

pub(crate) fn restart_service() -> Result<()> {
    bail!(NO_HOST_FIX)
}

pub(crate) fn read_autostart() -> Result<Option<String>> {
    Ok(None)
}

pub(crate) fn write_autostart(_content: &str) -> Result<()> {
    bail!(NO_HOST_FIX)
}

pub(crate) fn remove_autostart() -> Result<()> {
    bail!(NO_HOST_FIX)
}

pub(crate) fn supports_autostart() -> bool {
    false
}
