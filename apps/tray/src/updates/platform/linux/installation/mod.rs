use anyhow::{bail, Context, Result};
use qol_process::BoundedCommandOutput;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_OUTPUT_LIMIT: usize = 8192;

pub(super) fn install(source: &Path, target: &Path, version: Option<&str>) -> Result<()> {
    let staged = stage(source, target)?;
    verify_identity(&staged, version)?;
    promote(&staged, target, version, PROBE_TIMEOUT)
}

pub(super) fn verify(binary: &Path, version: Option<&str>) -> Result<()> {
    verify_with(binary, version, verify_identity)
}

fn verify_with(
    binary: &Path,
    version: Option<&str>,
    identity: impl FnOnce(&Path, Option<&str>) -> Result<()>,
) -> Result<()> {
    identity(binary, version)?;
    probe(binary, version, PROBE_TIMEOUT)
}

fn verify_identity(binary: &Path, version: Option<&str>) -> Result<()> {
    crate::updates::verify_host_update(
        binary,
        version,
        qol_artifact::ArtifactExpectation::with_exact_target,
    )
}

fn stage(source: &Path, target: &Path) -> Result<tempfile::TempPath> {
    let parent = target
        .parent()
        .context("Update destination has no parent")?;
    let staged = tempfile::Builder::new()
        .prefix(".qol-tray-update-")
        .tempfile_in(parent)
        .context("Failed to create update staging file")?
        .into_temp_path();
    std::fs::copy(source, &staged).context("Failed to stage update")?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    Ok(staged)
}

fn promote(staged: &Path, target: &Path, version: Option<&str>, timeout: Duration) -> Result<()> {
    probe(staged, version, timeout)?;
    std::fs::rename(staged, target).context("Failed to replace installed tray")?;
    log::info!("[self-update] compatibility probe passed; installed verified update");
    Ok(())
}

fn probe(binary: &Path, version: Option<&str>, timeout: Duration) -> Result<()> {
    verify_launch(binary, version, timeout).map_err(|error| {
        log::error!("[self-update] compatibility probe rejected update: {error:#}");
        error.context(crate::updates::IncompatibleUpdate)
    })
}

fn verify_launch(binary: &Path, version: Option<&str>, timeout: Duration) -> Result<()> {
    let mut command = Command::new(binary);
    command.arg("--version");
    let output = qol_process::run_eager_candidate(command, timeout, PROBE_OUTPUT_LIMIT)
        .context("Could not execute staged tray")?;
    let output = match output {
        BoundedCommandOutput::Completed(output) => output,
        BoundedCommandOutput::TimedOut { .. } => bail!("Staged tray version check timed out"),
    };
    if !output.status.success() {
        bail!(
            "Staged tray version check failed ({}): {}",
            output.status,
            String::from_utf8_lossy(output.stderr.as_bytes()).trim()
        );
    }
    let reply = std::str::from_utf8(output.stdout.as_bytes())?.trim();
    let actual = reply
        .strip_prefix("qol-tray ")
        .context("Unexpected staged tray version reply")?;
    semver::Version::parse(actual).context("Invalid staged tray version")?;
    if output.stdout.is_truncated() || version.is_some_and(|expected| expected != actual) {
        bail!("Staged tray version reply does not match the update");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
