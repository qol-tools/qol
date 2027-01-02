mod files;
mod holder;
mod offer;
mod reading;
mod selection;
mod transfer;
mod wayland;

use std::path::PathBuf;

use anyhow::Result;
use qol_platform::LinuxDisplayBackend;

use crate::{Content, Files, Taking};
use offer::Offer;

pub(crate) use holder::run_holder;
pub use selection::{hidden_window, X11Selection};
pub use transfer::X11Transfer;

pub(crate) fn files() -> Result<Option<Files>> {
    if on_wayland() && wayland::can_read() {
        return wayland::files();
    }
    reading::from_x11()
}

pub(crate) fn put_files(app: &str, paths: &[PathBuf], taking: Taking) -> Result<Taking> {
    let taken_by = hand(app, Offer::Files(taking), &files::payload(paths))?;
    Ok(match taken_by {
        TakenBy::X11 => taking,
        TakenBy::Wayland => Taking::Copy,
    })
}

pub(crate) fn put(app: &str, content: Content, data: &[u8]) -> Result<()> {
    hand(app, content.into(), data).map(|_| ())
}

fn on_wayland() -> bool {
    qol_platform::linux_display_backend() == LinuxDisplayBackend::Wayland
}

enum TakenBy {
    X11,
    Wayland,
}

fn hand(app: &str, offer: Offer, data: &[u8]) -> Result<TakenBy> {
    if on_wayland() && wayland::available() {
        match wayland::copy(offer, data) {
            Ok(()) => return Ok(TakenBy::Wayland),
            Err(error) => log::warn!("copying over X11 instead: {error:#}"),
        }
    }
    holder::hand_over(app, offer, data)?;
    Ok(TakenBy::X11)
}
