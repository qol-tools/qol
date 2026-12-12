mod cli;
mod platform;

pub(super) use self::cli::choose_harness;

pub(self) fn display_name(id: &str) -> &str {
    match id {
        "claude" => "Claude Code",
        "pi" => "Pi",
        other => other,
    }
}
