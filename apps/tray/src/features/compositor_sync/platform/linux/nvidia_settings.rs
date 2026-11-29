use anyhow::{bail, Context, Result};
use std::process::Command;
use std::time::Duration;

const BINARY: &str = "nvidia-settings";
const ATTRIBUTE: &str = "AllowFlipping";
const TIMEOUT: Duration = Duration::from_secs(5);
const OUTPUT_LIMIT: usize = 4096;

pub(super) fn allow_flipping() -> Result<bool> {
    let stdout = run(&["-t", "-q", ATTRIBUTE])?;
    parse_flag(&stdout)
        .with_context(|| format!("{BINARY} printed no {ATTRIBUTE} value: {stdout:?}"))
}

pub(super) fn set_allow_flipping(allowed: bool) -> Result<()> {
    let value = if allowed { "1" } else { "0" };
    run(&["-a", &format!("{ATTRIBUTE}={value}")])?;
    let now = allow_flipping()?;
    if now != allowed {
        bail!(
            "{BINARY} accepted {ATTRIBUTE}={value} but still reports {}",
            u8::from(now)
        );
    }
    Ok(())
}

fn run(args: &[&str]) -> Result<String> {
    let mut command = Command::new(BINARY);
    command.args(args);
    let output = qol_process::run_owned_with_output_timeout(command, TIMEOUT, OUTPUT_LIMIT)
        .with_context(|| format!("{BINARY} could not run"))?;
    let qol_process::BoundedCommandOutput::Completed(output) = output else {
        bail!("{BINARY} did not finish within {TIMEOUT:?}");
    };
    if !output.status.success() {
        bail!(
            "{BINARY} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(output.stderr.as_bytes()).trim()
        );
    }
    Ok(String::from_utf8_lossy(output.stdout.as_bytes()).into_owned())
}

fn parse_flag(stdout: &str) -> Option<bool> {
    match stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
    {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_printed_line_is_the_flag() {
        let cases = [
            ("on", "1\n", Some(true)),
            ("off", "0\n", Some(false)),
            ("leading blank line", "\n0\n", Some(false)),
            ("one value per screen", "1\n0\n", Some(true)),
            ("an error text", "ERROR: no display\n", None),
            ("nothing", "", None),
        ];
        for (name, stdout, expected) in cases {
            assert_eq!(parse_flag(stdout), expected, "{name}");
        }
    }
}
