mod flow;
mod recorder;
mod report;

use std::sync::OnceLock;

pub use flow::{
    has_reached, raise, reached, start, start_with_heal, wait_reached, Flow, Heal, Miss,
};
pub use recorder::{record, Step};
pub(crate) use report::WRITTEN_TARGET;
pub use report::{dir, list, Summary};

pub const HEAL_RESTART_EXIT_CODE: i32 = 75;

pub fn restart_process() -> ! {
    std::process::exit(HEAL_RESTART_EXIT_CODE)
}

pub fn live_trace(budget: usize, cost: impl Fn(&str) -> usize) -> String {
    let mut lines = report::live_header();
    lines.extend(newest_that_fit(
        report::step_lines(&recorder::snapshot()),
        budget,
        cost,
    ));
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

fn newest_that_fit(steps: Vec<String>, budget: usize, cost: impl Fn(&str) -> usize) -> Vec<String> {
    let mut used = 0usize;
    let mut kept = 0;
    for line in steps.iter().rev() {
        used = used.saturating_add(cost(line));
        if used > budget {
            break;
        }
        kept += 1;
    }
    let left_out = steps.len() - kept;
    let mut lines = vec![String::new()];
    if left_out > 0 {
        lines.push(format!("older lines left out: {left_out}"));
    }
    lines.push("steps, oldest first:".into());
    lines.extend(steps.into_iter().skip(left_out));
    lines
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

#[cfg(test)]
mod tests {
    use super::newest_that_fit;

    fn with_newline(line: &str) -> usize {
        line.len() + 1
    }

    fn hashes_twice(line: &str) -> usize {
        line.len() + line.matches('#').count()
    }

    #[test]
    fn a_line_costs_what_the_caller_says_it_costs() {
        let steps = || vec!["a##".to_string(), "bbbb".to_string(), "####".to_string()];
        let cases: &[(usize, &[&str])] = &[
            (17, &["", "steps, oldest first:", "a##", "bbbb", "####"]),
            (
                16,
                &[
                    "",
                    "older lines left out: 1",
                    "steps, oldest first:",
                    "bbbb",
                    "####",
                ],
            ),
            (
                11,
                &[
                    "",
                    "older lines left out: 2",
                    "steps, oldest first:",
                    "####",
                ],
            ),
            (7, &["", "older lines left out: 3", "steps, oldest first:"]),
        ];
        for (budget, expected) in cases {
            assert_eq!(
                newest_that_fit(steps(), *budget, hashes_twice),
                *expected,
                "{budget}"
            );
        }
    }

    #[test]
    fn a_live_trace_keeps_the_newest_lines_that_fit() {
        let steps = || vec!["aaaa".to_string(), "bbbb".to_string(), "cccc".to_string()];
        let cases: &[(usize, &[&str])] = &[
            (100, &["", "steps, oldest first:", "aaaa", "bbbb", "cccc"]),
            (15, &["", "steps, oldest first:", "aaaa", "bbbb", "cccc"]),
            (
                14,
                &[
                    "",
                    "older lines left out: 1",
                    "steps, oldest first:",
                    "bbbb",
                    "cccc",
                ],
            ),
            (
                5,
                &[
                    "",
                    "older lines left out: 2",
                    "steps, oldest first:",
                    "cccc",
                ],
            ),
            (0, &["", "older lines left out: 3", "steps, oldest first:"]),
        ];
        for (max_bytes, expected) in cases {
            assert_eq!(
                newest_that_fit(steps(), *max_bytes, with_newline),
                *expected,
                "{max_bytes}"
            );
        }
        assert_eq!(
            newest_that_fit(Vec::new(), 0, with_newline),
            ["", "steps, oldest first:"]
        );
    }
}
