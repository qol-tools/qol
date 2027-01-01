pub mod app;
pub mod cli;
pub(crate) mod config;
pub mod doctor;
pub mod peripherals;
pub mod pointers;

pub(crate) const PLUGIN_ID: &str = env!("QOL_PLUGIN_ID");
