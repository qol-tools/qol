mod platform;

#[cfg(windows)]
pub use platform::windows::{com, hooks, input, registry, security, session, shell, wide};

pub use platform::{cursor, drawn_cursors, overlay, x11_events};
