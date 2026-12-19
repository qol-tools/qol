use std::io::{self, Write};

use anyhow::Result;

use super::super::harness::{self, SwitchboardHarness};
use super::{display_name, platform};

struct Row {
    name: &'static str,
    model: String,
}

fn menu_rows(harnesses: &[&'static dyn SwitchboardHarness]) -> Vec<Row> {
    harnesses
        .iter()
        .map(|harness| Row {
            name: display_name(harness.id()),
            model: harness.resolved_default_model(),
        })
        .collect()
}

fn render_menu(
    out: &mut dyn Write,
    rows: &[Row],
    selected: usize,
    notice: Option<&str>,
) -> io::Result<()> {
    write!(out, "\x1b[2J\x1b[H")?;
    writeln!(out, "\x1b[1mSwitchboard\x1b[0m: choose harness\r")?;
    writeln!(out, "\r")?;
    if let Some(notice) = notice {
        for line in notice.lines() {
            writeln!(out, "  \x1b[31m{line}\x1b[0m\r")?;
        }
        writeln!(out, "\r")?;
    }
    for (idx, row) in rows.iter().enumerate() {
        if idx == selected {
            writeln!(
                out,
                "  \x1b[1;33m▸ {}  {:<14}\x1b[0m \x1b[2m{}\x1b[0m\r",
                idx + 1,
                row.name,
                row.model
            )?;
        } else {
            writeln!(
                out,
                "    {}  {:<14} \x1b[2m{}\x1b[0m\r",
                idx + 1,
                row.name,
                row.model
            )?;
        }
    }
    writeln!(out, "\r")?;
    writeln!(
        out,
        "  \x1b[2m[1-{}] pick · [↑/↓ + Enter] confirm · [Esc] cancel\x1b[0m\r",
        rows.len()
    )?;
    out.flush()
}

pub(in crate::switchboard) fn launch_failure(harness_id: &str, error: &anyhow::Error) -> String {
    format!(
        "{} did not open: {error:#}\nPick another harness, or press Esc to close this tab.",
        display_name(harness_id)
    )
}

pub(in crate::switchboard) fn choose_harness(
    default_harness: &'static dyn SwitchboardHarness,
    notice: Option<&str>,
) -> Result<Option<&'static dyn SwitchboardHarness>> {
    let harnesses = harness::all();
    let rows = menu_rows(harnesses);
    let initial = harnesses
        .iter()
        .position(|h| h.id() == default_harness.id())
        .unwrap_or(0);
    let mut stdout = io::stdout();
    let picked = platform::run_loop(&mut stdout, harnesses.len(), initial, |out, selected| {
        render_menu(out, &rows, selected, notice)
    })?;
    write!(stdout, "\x1b[2J\x1b[H")?;
    stdout.flush()?;
    Ok(picked.map(|idx| harnesses[idx]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(selected: usize, notice: Option<&str>) -> String {
        let rows = [
            Row {
                name: "Claude Code",
                model: "claude-opus-5-5".to_owned(),
            },
            Row {
                name: "Antigravity",
                model: "gemini-4-neon-medium".to_owned(),
            },
        ];
        let mut out = Vec::new();
        render_menu(&mut out, &rows, selected, notice).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_menu_lists_each_harness_with_its_model_and_marks_the_selected_one() {
        let menu = drawn(1, None);
        assert!(menu.contains("    1  Claude Code    \x1b[2mclaude-opus-5-5"));
        assert!(menu.contains("▸ 2  Antigravity   \x1b[0m \x1b[2mgemini-4-neon-medium"));
        assert!(menu.contains("[1-2] pick"));
        assert!(!menu.contains("did not open"));
    }

    #[test]
    fn a_harness_that_did_not_open_is_named_with_its_reason_over_the_menu() {
        let error = anyhow::anyhow!("tool `agy` is not declared in tool_models")
            .context("the launch was refused");
        let notice = launch_failure("agy", &error);
        assert_eq!(
            notice,
            "Antigravity did not open: the launch was refused: tool `agy` is not declared in tool_models\nPick another harness, or press Esc to close this tab."
        );
        let menu = drawn(0, Some(&notice));
        let failure = menu.find("Antigravity did not open").unwrap();
        let hint = menu.find("Pick another harness").unwrap();
        let first_row = menu.find("1  Claude Code").unwrap();
        assert!(failure < hint && hint < first_row);
    }
}
