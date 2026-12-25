use std::io::Write;
use std::process::Stdio;

use anyhow::{bail, Context, Result};

use crate::Content;

const TOOL: &str = "wl-copy";

pub(super) fn copy(content: Content, data: &[u8]) -> Result<()> {
    if qol_process::locate(TOOL).is_err() {
        bail!("Copying on Wayland needs wl-copy. Install the wl-clipboard package.");
    }
    let mut child = qol_process::command(TOOL)
        .args(arguments(content))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to run wl-copy")?;
    let written = child.stdin.take().map(|mut stdin| stdin.write_all(data));
    let status = child.wait().context("failed to wait for wl-copy")?;
    written
        .context("wl-copy has no input")?
        .context("failed to write to wl-copy")?;
    if !status.success() {
        bail!("wl-copy exited with {status}");
    }
    Ok(())
}

fn arguments(content: Content) -> &'static [&'static str] {
    match content {
        Content::Text => &[],
        Content::Png => &["--type", "image/png"],
    }
}
