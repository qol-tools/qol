use std::borrow::Cow;
use std::io::Write;
use std::process::Stdio;

use anyhow::{bail, Context, Result};

use super::files::FileForms;
use super::offer::Offer;

const TOOL: &str = "wl-copy";

pub(super) fn available() -> bool {
    qol_process::locate(TOOL).is_ok()
}

pub(super) fn copy(offer: Offer, data: &[u8]) -> Result<()> {
    let mut child = qol_process::command(TOOL)
        .args(arguments(offer))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("failed to run wl-copy")?;
    let written = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(&offered(offer, data)));
    let status = child.wait().context("failed to wait for wl-copy")?;
    written
        .context("wl-copy has no input")?
        .context("failed to write to wl-copy")?;
    if !status.success() {
        bail!("wl-copy exited with {status}");
    }
    Ok(())
}

fn arguments(offer: Offer) -> &'static [&'static str] {
    match offer {
        Offer::Text => &[],
        Offer::Png => &["--type", "image/png"],
        Offer::Files(_) => &["--type", "text/uri-list"],
    }
}

fn offered(offer: Offer, data: &[u8]) -> Cow<'_, [u8]> {
    match offer {
        Offer::Text | Offer::Png => Cow::Borrowed(data),
        Offer::Files(taking) => Cow::Owned(FileForms::read(data, taking).uri_list.to_vec()),
    }
}
