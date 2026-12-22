use anyhow::{bail, Result};

use crate::pointers::{Inventory, Mouse};

fn unavailable<T>() -> Result<T> {
    bail!(
        "independent cursors are not available on {} yet",
        qol_platform::os::current_label()
    )
}

pub(crate) fn supported() -> bool {
    false
}

pub(crate) fn inventory() -> Result<Inventory> {
    unavailable()
}

pub(crate) fn run(_: &[Mouse]) -> Result<()> {
    unavailable()
}

pub(crate) fn recover() -> Result<()> {
    unavailable()
}
