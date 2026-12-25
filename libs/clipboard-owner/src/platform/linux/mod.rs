mod holder;
mod selection;
mod wayland;

use anyhow::Result;
use qol_platform::LinuxDisplayBackend;

use crate::Content;

pub(crate) use holder::run_holder;
pub use selection::{hidden_window, X11Selection};

pub(crate) fn put(app: &str, content: Content, data: &[u8]) -> Result<()> {
    match qol_platform::linux_display_backend() {
        LinuxDisplayBackend::Wayland => wayland::copy(content, data),
        LinuxDisplayBackend::X11 | LinuxDisplayBackend::Unknown => {
            holder::hand_over(app, content, data)
        }
    }
}
