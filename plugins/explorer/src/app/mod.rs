mod daemon;
mod dispatch;
mod resident;
mod route;
#[cfg(test)]
mod tests;
mod wire;

use std::path::PathBuf;

pub use dispatch::run as dispatch;
pub use resident::serve as serve_resident;
pub use route::Launch;
pub use wire::READY;

const ENV_DISPATCHED: &str = "QOL_EXPLORER_DISPATCHED";

pub fn launch(args: &[String]) -> Launch {
    route::launch(
        args,
        qol_plugin_daemon::daemon::asked_to_replace_existing(),
        dispatched(),
    )
}

pub fn open(start: Option<PathBuf>) -> anyhow::Result<()> {
    let keep_ready = crate::config::load().keep_ready;
    match route::cli_open(dispatched(), keep_ready) {
        route::CliOpen::InProcess => crate::ui::open(start),
        route::CliOpen::AskDispatcher => {
            if daemon::ask_open(start.as_deref()) {
                return Ok(());
            }
            crate::ui::open(start)
        }
    }
}

pub fn dispatcher_answers() -> bool {
    daemon::answers()
}

fn dispatched() -> bool {
    std::env::var_os(ENV_DISPATCHED).is_some()
}
