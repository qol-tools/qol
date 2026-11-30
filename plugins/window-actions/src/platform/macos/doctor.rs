use std::path::{Path, PathBuf};

use qol_headless::DoctorCheckResult;
use serde_json::json;

const REQUIRED_FRAMEWORKS: [&str; 4] = [
    "/System/Library/Frameworks/ApplicationServices.framework",
    "/System/Library/Frameworks/AppKit.framework",
    "/System/Library/Frameworks/CoreFoundation.framework",
    "/System/Library/Frameworks/CoreGraphics.framework",
];

pub(crate) fn platform_supported_check() -> DoctorCheckResult {
    DoctorCheckResult::ok(
        "platform_supported",
        "macOS is declared and supported through native Accessibility APIs",
    )
}

pub(crate) fn required_binaries_check() -> DoctorCheckResult {
    let missing_frameworks = REQUIRED_FRAMEWORKS
        .iter()
        .filter(|path| !Path::new(path).is_dir())
        .copied()
        .collect::<Vec<_>>();
    let ps = resolve_command("ps");
    let details = json!({
        "frameworks": REQUIRED_FRAMEWORKS,
        "missing_frameworks": missing_frameworks,
        "ps": ps.as_ref().map(|path| path.display().to_string()),
        "executed": false,
    });

    if !missing_frameworks.is_empty() || ps.is_none() {
        return DoctorCheckResult::fail(
            "required_binaries",
            "Required macOS framework or ps metadata is unavailable",
        )
        .with_fix("Restore the standard macOS system frameworks and /bin/ps")
        .with_details(details);
    }

    DoctorCheckResult::ok(
        "required_binaries",
        "Required macOS frameworks and ps are available",
    )
    .with_details(details)
}

fn resolve_command(command: &str) -> Option<PathBuf> {
    qol_process::locate(command).ok()
}
