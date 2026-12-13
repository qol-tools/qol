pub mod app;
pub mod capture_path;
pub mod cli;
pub mod start;
pub mod ui;

pub(crate) const PLUGIN_ID: &str = env!("QOL_PLUGIN_ID");
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
