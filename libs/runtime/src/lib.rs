pub mod display;
pub mod event_tap_trace;
mod foreground_probe;
pub mod hook_liveness;
pub mod hotkey_relay;
pub mod keyremap_marker;
pub mod local_http;
pub mod pane_field;
pub mod probe;
pub mod protocol;

pub mod local_ipc;
pub mod peer_cred;

mod absent;
mod client;
mod could_not;
mod not_here;
pub mod plugin_config;
pub mod plugin_socket;
mod types;

mod watchdog;

pub use display::x11 as xrandr;
pub use foreground_probe::{foreground_probe, handed_label, rival_label, ForegroundProbe};
pub use pane_field::PaneField;

pub use absent::{no, Absent};
pub use client::{Notification, PlatformStateClient, Subscription};
pub use could_not::{could_not, CouldNot, Refusal};
pub use not_here::NotHere;
pub use types::{CursorPos, MonitorBounds, PlatformState, WindowBounds};
pub use watchdog::{spawn_host_death_watchdog, spawn_host_death_watchdog_with};
