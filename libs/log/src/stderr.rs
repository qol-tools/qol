use std::io::Write;

struct StderrLogger;

static LOGGER: StderrLogger = StderrLogger;

/// Dependencies such as gpui log routine window setup at info; only their
/// warnings and errors reach a qol log.
const DEPENDENCY_LEVEL: log::Level = log::Level::Warn;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
            && (metadata.target().starts_with("qol") || metadata.level() <= DEPENDENCY_LEVEL)
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        if let Some(tag) = step_tag(record.level(), record.target()) {
            crate::incident::record(
                &format!("{tag} {}", record.target()),
                record.args().to_string(),
            );
        }
        let _ = writeln!(
            std::io::stderr().lock(),
            "{} {}: {}",
            record.level(),
            record.target(),
            record.args()
        );
    }

    fn flush(&self) {
        let _ = std::io::stderr().flush();
    }
}

fn step_tag(level: log::Level, target: &str) -> Option<&'static str> {
    if target == crate::incident::WRITTEN_TARGET {
        return None;
    }
    match level {
        log::Level::Error => Some("LOG_ERROR"),
        log::Level::Warn => Some("LOG_WARN"),
        log::Level::Info | log::Level::Debug | log::Level::Trace => None,
    }
}

/// Sends this process's `log::*!` records to stderr. Every qol process except
/// qol-tray calls it first thing in `main`; the tray relays plugin stderr into
/// its daemon log. A second call is a no-op.
pub fn init_stderr() {
    crate::incident::install_panic_hook();
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(if cfg!(debug_assertions) {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Info
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{step_tag, StderrLogger, DEPENDENCY_LEVEL};
    use log::{Level, Log, Metadata};

    #[test]
    fn only_warnings_and_errors_become_trace_steps() {
        let cases = [
            (
                Level::Error,
                "blade_graphics::hal::surface",
                Some("LOG_ERROR"),
            ),
            (Level::Warn, "qol_shot::app", Some("LOG_WARN")),
            (Level::Info, "qol_shot::app", None),
            (Level::Debug, "qol_shot::app", None),
            (Level::Trace, "qol_shot::app", None),
            (Level::Error, crate::incident::WRITTEN_TARGET, None),
        ];
        for (level, target, expected) in cases {
            assert_eq!(step_tag(level, target), expected, "{level} {target}");
        }
    }

    #[test]
    fn dependency_records_below_warn_are_dropped() {
        log::set_max_level(log::LevelFilter::Trace);
        let cases = [
            ("qol_alt_tab::picker", Level::Debug, true),
            ("qol_log", Level::Info, true),
            ("gpui::platform::linux::x11::client", Level::Info, false),
            ("gpui::window", Level::Debug, false),
            ("gpui::window", DEPENDENCY_LEVEL, true),
            ("zbus", Level::Error, true),
        ];
        for (target, level, expected) in cases {
            let metadata = Metadata::builder().target(target).level(level).build();
            assert_eq!(
                StderrLogger.enabled(&metadata),
                expected,
                "{target} at {level}"
            );
        }
    }
}
