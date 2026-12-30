pub mod account;
pub mod cap;
mod config;
pub mod defaults;
pub mod lane_exec;
pub mod login;
pub mod own_cores;
pub mod setup;
pub mod surface;

pub use config::sessions_config_path;

pub(crate) fn device_id() -> anyhow::Result<String> {
    qol_host_fixes::residency::current_device_id()
}
