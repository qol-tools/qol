use anyhow::Result;
use qol_runtime::NotHere;

const NO_RECLAIM: NotHere = NotHere::new(
    &["reclaim_device"],
    "Windows has no way to reclaim Bluetooth audio in qol yet",
);

pub const RECLAIM_SUPPORTED: bool = false;

pub fn reclaim_output(_address: &str) -> Result<()> {
    Err(NO_RECLAIM.into())
}
