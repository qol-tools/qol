mod flow;
mod recorder;
mod report;

use std::sync::OnceLock;

pub use flow::{has_reached, reached, start, start_with_heal, wait_reached, Flow, Heal, Miss};
pub use recorder::{record, Step};
pub use report::{dir, list, Summary};

pub const HEAL_RESTART_EXIT_CODE: i32 = 75;

pub fn restart_process() -> ! {
    std::process::exit(HEAL_RESTART_EXIT_CODE)
}

pub fn report_death(process: &str, cause: &str, output: &[String]) {
    let _ = report::write_for(
        process,
        report::Report {
            flow: "process",
            step: "died",
            what: format!("{process} {cause}"),
            details: Vec::new(),
            steps: output
                .iter()
                .map(|line| Step {
                    at_ms: 0,
                    tag: "OUTPUT".into(),
                    msg: line.clone(),
                    repeats: 0,
                    last_at_ms: 0,
                    last_msg: String::new(),
                })
                .collect(),
            wants_heal: false,
        },
    );
}

pub fn install_panic_hook() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_else(|| "unknown".into());
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let thread = std::thread::current();
        let _ = report::write(report::Report {
            flow: "panic",
            step: &location,
            what: format!(
                "thread {} panicked at {location}: {message}",
                thread.name().unwrap_or("unnamed")
            ),
            details: Vec::new(),
            steps: recorder::try_snapshot(),
            wants_heal: false,
        });
        previous(info);
    }));
}

pub(crate) fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_millis())
        .unwrap_or(0)
}

fn process_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        std::env::var(qol_conventions::ENV_PLUGIN_ID)
            .ok()
            .filter(|id| !id.is_empty())
            .or_else(|| {
                std::env::current_exe().ok().and_then(|exe| {
                    exe.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                })
            })
            .unwrap_or_else(|| "unknown".into())
    })
}
