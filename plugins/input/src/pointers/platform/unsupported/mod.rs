use anyhow::{bail, Result};

use crate::pointers::{Device, Dot, Inventory, Mouse};

pub(crate) enum Remote {}

impl Remote {
    pub(crate) fn stop(&self) {
        match *self {}
    }

    pub(crate) fn paint(&self, _cursor: usize, _dot: Dot) {
        match *self {}
    }
}

fn unavailable<T>() -> Result<T> {
    bail!(
        "Not available on {} yet.",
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

pub(crate) fn run_until(
    _: &[Mouse],
    _dots: &[Dot],
    _started: impl FnOnce(Remote) -> Result<()>,
) -> Result<()> {
    unavailable()
}

pub(crate) fn watch(_changed: impl Fn(Vec<Device>)) -> Result<()> {
    unavailable()
}

pub(crate) fn recover() -> Result<()> {
    unavailable()
}
