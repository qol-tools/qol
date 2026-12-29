#[cfg(not(target_os = "linux"))]
mod fallback;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub use fallback::{Keeper, OwnCores};
#[cfg(target_os = "linux")]
pub use linux::{Keeper, OwnCores};
