//! Shared window model for qol-tools window consumers (alt-tab, window-actions).
//!
//! Owns the platform-neutral window identity, geometry, and the window
//! operation contract. Platform backends live in the consuming plugins and
//! implement [`WindowOps`]; this crate holds only pure types and the trait.

pub mod clients;
pub mod focus;
pub mod foreground;
mod geometry;
mod ops;
pub mod platform;
pub mod snapshot;
mod window_id;

pub mod display;

pub use display::{
    validate_layout, DisplayEnumerator, DisplayHandle, DisplayMode, DisplayOps, DisplayPlacement,
    DisplaySnapshot, Platform,
};
pub use geometry::{MonitorBounds, WindowRect};
pub use ops::WindowOps;
pub use window_id::WindowId;
