mod holder;
mod selection;
mod wayland;

use anyhow::Result;
use qol_platform::LinuxDisplayBackend;

use crate::Content;

pub(crate) use holder::run_holder;
pub use selection::{hidden_window, X11Selection};

pub(crate) fn put(app: &str, content: Content, data: &[u8]) -> Result<()> {
    let wayland = qol_platform::linux_display_backend() == LinuxDisplayBackend::Wayland;
    if wayland && wayland::available() {
        match wayland::copy(content, data) {
            Ok(()) => return Ok(()),
            Err(error) => log::warn!("copying over X11 instead: {error:#}"),
        }
    }
    holder::hand_over(app, content, data)
}
