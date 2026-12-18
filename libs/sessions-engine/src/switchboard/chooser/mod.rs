mod cli;
mod platform;

pub(super) use self::cli::{choose_harness, launch_failure};

fn display_name(id: &str) -> &str {
    match id {
        "claude" => "Claude Code",
        "pi" => "Pi",
        "agy" => "Antigravity",
        other => other,
    }
}
