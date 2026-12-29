use anyhow::{bail, Result};
use std::path::PathBuf;

pub(crate) fn device_id() -> Result<String> {
    bail!("no device residency identity derived on this platform")
}

pub(crate) fn requester_config_root() -> Option<PathBuf> {
    None
}
