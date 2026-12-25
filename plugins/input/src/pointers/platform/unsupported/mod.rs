use anyhow::{bail, Result};

use crate::pointers::{Device, Inventory, Mouse};

pub(crate) enum Stopper {}

impl Stopper {
    pub(crate) fn stop(&self) {
        match *self {}
    }
}

fn unavailable<T>() -> Result<T> {
    bail!(
        "Not available on {} yet.",
        qol_platform::os::current_label()
    )
}

pub(crate) fn color_name(_cursor: usize) -> &'static str {
    "coloured"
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

pub(crate) fn run_until(_: &[Mouse], _started: impl FnOnce(Stopper) -> Result<()>) -> Result<()> {
    unavailable()
}

pub(crate) fn watch(_changed: impl Fn(Vec<Device>)) -> Result<()> {
    unavailable()
}

pub(crate) fn recover() -> Result<()> {
    unavailable()
}
