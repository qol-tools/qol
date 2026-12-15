pub mod app;
pub mod apps;
pub mod capture_path;
pub mod cli;
pub mod host_change;
pub mod picker_link;
pub mod start;
pub mod ui;

pub(crate) const PLUGIN_ID: &str = env!("QOL_PLUGIN_ID");
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
