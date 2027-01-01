use anyhow::Result;
use qol_runtime::NotHere;

use crate::pointers::{Device, Dot, Inventory, Mouse};

const NO_OWN_CURSORS: NotHere = NotHere::new(
    &[
        "toggle_cursors",
        "cursors_on",
        "cursors_off",
        "toggle_cursor_focus",
        "cursor_focus_on",
        "cursor_focus_off",
        "main_mouse",
        "cursor_dot_color",
        "cursor_dot_size",
    ],
    "only Linux can show a cursor for each mouse in qol yet",
);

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
    Err(NO_OWN_CURSORS.into())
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
