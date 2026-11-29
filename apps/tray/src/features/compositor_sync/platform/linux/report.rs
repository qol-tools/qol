use super::model::Finding;
use qol_runtime::protocol::{NotificationLevel, NotificationMeta};
use std::path::PathBuf;
use std::time::Duration;

const SURFACE_READY_TIMEOUT: Duration = Duration::from_secs(30);
const REPORTED_FILE: &str = "compositor-sync-reported";

pub(super) fn report_once(finding: &Finding) {
    let marker = reported_marker();
    if marker
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .is_some_and(|reported| reported.trim() == finding.pid.to_string())
    {
        log::info!(
            "compositor sync: already told the user this session (compositor pid {})",
            finding.pid
        );
        return;
    }
    let _ = crate::settings_surface::wait_until_ready(SURFACE_READY_TIMEOUT);
    crate::surfaces::show_plugin_notification(
        None,
        &title(finding),
        &body(finding),
        NotificationLevel::Warn,
        None,
        None,
        None,
        None,
        NotificationMeta::default(),
    );
    let Some(marker) = marker else {
        return;
    };
    let written = marker
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| qol_fs::atomic_write(&marker, finding.pid.to_string().as_bytes()));
    if let Err(error) = written {
        log::warn!(
            "compositor sync: could not remember the report at {}: {error}",
            marker.display()
        );
    }
}

fn reported_marker() -> Option<PathBuf> {
    qol_config::cache_dir().map(|dir| dir.join(REPORTED_FILE))
}

fn title(finding: &Finding) -> String {
    format!(
        "{} can hold windows to {} Hz",
        finding.display_name(),
        finding.slowest.refresh_hz
    )
}

fn body(finding: &Finding) -> String {
    let remedy = finding.remedy_text();
    let mut chars = remedy.chars();
    let remedy: String = chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    format!("{}.\n\n{remedy}.", finding.summary())
}

#[cfg(test)]
mod tests {
    use super::super::model::{Output, Remedy};
    use super::*;

    #[test]
    fn the_toast_leads_with_the_cap_and_ends_with_the_remedy() {
        let finding = Finding {
            compositor: "cinnamon".into(),
            pid: 1785,
            fastest: Output {
                name: "DP-2".into(),
                refresh_hz: 165,
                primary: true,
            },
            slowest: Output {
                name: "HDMI-0".into(),
                refresh_hz: 60,
                primary: false,
            },
            synced_to: None,
            remedy: Remedy::Relogin {
                file: PathBuf::from("/home/u/.xsessionrc"),
                value: "DP-2".into(),
            },
        };
        assert_eq!(title(&finding), "Cinnamon can hold windows to 60 Hz");
        let body = body(&finding);
        assert!(
            body.ends_with(
                "/home/u/.xsessionrc already sets __GL_SYNC_DISPLAY_DEVICE=DP-2; log out and back in so Cinnamon starts with it."
            ),
            "{body}"
        );
    }
}
