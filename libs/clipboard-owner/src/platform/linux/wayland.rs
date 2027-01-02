use std::borrow::Cow;
use std::io::Write;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use qol_process::{run_owned_with_output_timeout, BoundedCommandOutput};

use super::files::{FileForms, URI_LIST};
use super::offer::Offer;
use super::reading::{self, MOST_BYTES};
use crate::Files;

const TOOL: &str = "wl-copy";
const READ_TOOL: &str = "wl-paste";
const READ_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) fn can_read() -> bool {
    qol_process::locate(READ_TOOL).is_ok()
}

pub(super) fn files() -> Result<Option<Files>> {
    reading::found(read)
}

fn read(kind: &str) -> Result<Option<Vec<u8>>> {
    let mut command = qol_process::command(READ_TOOL);
    command.args(["--no-newline", "--type", kind]);
    match run_owned_with_output_timeout(command, READ_TIMEOUT, MOST_BYTES)? {
        BoundedCommandOutput::Completed(output) => Ok(output
            .status
            .success()
            .then(|| output.stdout.as_bytes().to_vec())),
        BoundedCommandOutput::TimedOut { .. } => bail!("wl-paste did not answer"),
    }
}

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
        Offer::Files(_) => &["--type", URI_LIST],
    }
}

fn offered(offer: Offer, data: &[u8]) -> Cow<'_, [u8]> {
    match offer {
        Offer::Text | Offer::Png => Cow::Borrowed(data),
        Offer::Files(taking) => Cow::Owned(FileForms::read(data, taking).uri_list.to_vec()),
    }
}
