use std::io::{self, Write};

use anyhow::Result;

use super::super::harness::{self, SwitchboardHarness};
use super::{display_name, platform};

fn render_menu(
    out: &mut dyn Write,
    harnesses: &[&'static dyn SwitchboardHarness],
    selected: usize,
) -> io::Result<()> {
    write!(out, "\x1b[2J\x1b[H")?;
    writeln!(out, "\x1b[1mSwitchboard\x1b[0m — choose harness\r")?;
    writeln!(out, "\r")?;
    for (idx, harness) in harnesses.iter().enumerate() {
        let model = harness.resolved_default_model();
        let name = display_name(harness.id());
        if idx == selected {
            writeln!(
                out,
                "  \x1b[1;33m▸ {}  {:<14}\x1b[0m \x1b[2m{}\x1b[0m\r",
                idx + 1,
                name,
                model
            )?;
        } else {
            writeln!(
                out,
                "    {}  {:<14} \x1b[2m{}\x1b[0m\r",
                idx + 1,
                name,
                model
            )?;
        }
    }
    writeln!(out, "\r")?;
    writeln!(
        out,
        "  \x1b[2m[1-{}] pick · [↑/↓ + Enter] confirm · [Esc] cancel\x1b[0m\r",
        harnesses.len()
    )?;
    out.flush()
}

pub(in crate::switchboard) fn choose_harness(
    default_harness: &'static dyn SwitchboardHarness,
) -> Result<Option<&'static dyn SwitchboardHarness>> {
    let harnesses = harness::all();
    let initial = harnesses
        .iter()
        .position(|h| h.id() == default_harness.id())
        .unwrap_or(0);
    let mut stdout = io::stdout();
    let picked = platform::run_loop(&mut stdout, harnesses.len(), initial, |out, selected| {
        render_menu(out, harnesses, selected)
    })?;
    write!(stdout, "\x1b[2J\x1b[H")?;
    stdout.flush()?;
    Ok(picked.map(|idx| harnesses[idx]))
}
