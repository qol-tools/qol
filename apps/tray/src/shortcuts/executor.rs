use anyhow::{anyhow, Result};
use std::fmt;
use std::time::Duration;

use super::device_programs::{self, DevicePrograms};
use super::model::{AppRef, Shortcut, ShortcutAction};
use super::platform;

const ANSWER_TIMEOUT: Duration = Duration::from_secs(12);
const PROGRAM_CHANGED: &str = "this shortcut's program was changed outside this device; save it again in Settings to allow it here";

#[derive(Debug)]
pub enum ExecuteByIdError {
    InvalidId(String),
    LoadFailed(anyhow::Error),
    NotFound(String),
    ExecuteFailed(anyhow::Error),
}

impl fmt::Display for ExecuteByIdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(message) => formatter.write_str(message),
            Self::LoadFailed(error) => write!(formatter, "failed to load shortcuts: {error}"),
            Self::NotFound(id) => write!(formatter, "shortcut '{id}' not found"),
            Self::ExecuteFailed(error) => write!(formatter, "failed to execute shortcut: {error}"),
        }
    }
}

impl std::error::Error for ExecuteByIdError {}

pub fn execute_by_id(id: &str) -> std::result::Result<(), ExecuteByIdError> {
    super::validation::validate_id(id).map_err(ExecuteByIdError::InvalidId)?;
    let config = super::store::load().map_err(ExecuteByIdError::LoadFailed)?;
    let shortcut = super::store::find_by_id(&config, id)
        .ok_or_else(|| ExecuteByIdError::NotFound(id.to_string()))?;
    execute(&shortcut).map_err(ExecuteByIdError::ExecuteFailed)
}

pub fn execute(shortcut: &Shortcut) -> Result<()> {
    if !shortcut.enabled {
        log::warn!("Shortcut skipped: id={} reason=disabled", shortcut.id);
        qol_runtime::probe!("SHORTCUT_SKIP", "id={} reason=disabled", shortcut.id);
        return Err(anyhow!("shortcut '{}' is disabled", shortcut.id));
    }
    let action = shortcut.action.kind();
    log::info!("Shortcut executing: id={} action={}", shortcut.id, action);
    qol_runtime::probe!("SHORTCUT_EXEC", "id={} action={action}", shortcut.id);

    let result = ensure_program_trusted(shortcut).and_then(|()| match &shortcut.action {
        ShortcutAction::OpenUrl {
            url,
            browser_override,
        } => open_url(url, browser_override.as_ref()),
        ShortcutAction::LaunchApp { app } => launch_app(app),
        ShortcutAction::PluginAction { plugin_id, action } => run_plugin_action(plugin_id, action),
    });

    match &result {
        Ok(()) => {
            log::info!("Shortcut completed: id={} action={}", shortcut.id, action);
            qol_runtime::probe!("SHORTCUT_OK", "id={} action={action}", shortcut.id);
        }
        Err(error) => {
            log::error!(
                "Shortcut failed: id={} action={} error={:#}",
                shortcut.id,
                action,
                error
            );
            qol_runtime::probe!(
                "SHORTCUT_FAIL",
                "id={} action={action} error={}",
                shortcut.id,
                trace_error(error)
            );
        }
    }

    result
}

fn ensure_program_trusted(shortcut: &Shortcut) -> Result<()> {
    if !device_programs::carries_program(shortcut) {
        return Ok(());
    }
    let device = device_programs::load().unwrap_or_else(|error| {
        log::warn!(
            "Shortcut programs unreadable: id={} error={:#}",
            shortcut.id,
            error
        );
        DevicePrograms::new()
    });
    ensure_program_matches(shortcut, &device)
}

fn ensure_program_matches(shortcut: &Shortcut, device: &DevicePrograms) -> Result<()> {
    if device_programs::program_matches(shortcut, device) {
        return Ok(());
    }
    Err(anyhow!(PROGRAM_CHANGED))
}

fn open_url(url: &str, browser: Option<&AppRef>) -> Result<()> {
    let browser = match browser {
        Some(browser) => browser,
        None => {
            log::debug!("Shortcut open_url using default browser");
            return qol_apps::desktop_integration::open_with_default_app(url)
                .map_err(|error| anyhow!("failed to open url: {error}"));
        }
    };
    log::debug!(
        "Shortcut open_url using browser override: kind={}",
        app_ref_kind(browser)
    );
    super::validation::ensure_program_allowed(browser).map_err(|error| anyhow!(error))?;
    platform::open_url_in_browser(url, browser)
}

fn launch_app(app: &AppRef) -> Result<()> {
    log::debug!("Shortcut launch_app: kind={}", app_ref_kind(app));
    super::validation::ensure_program_allowed(app).map_err(|error| anyhow!(error))?;
    platform::launch_app(app)
}

fn run_plugin_action(plugin_id: &str, action: &str) -> Result<()> {
    let path = qol_conventions::api_routes::plugin_told_action(plugin_id, action);
    match qol_plugin_api::host_exec::post_to_daemon_with_timeout(&path, "", ANSWER_TIMEOUT) {
        Ok((status, _)) if (200..300).contains(&status) => Ok(()),
        Ok((status, body)) if body.is_empty() => {
            Err(anyhow!("plugin action request failed with HTTP {}", status))
        }
        Ok((_, body)) => Err(anyhow!(body)),
        Err(_) => Err(anyhow!("qol-tray is not running")),
    }
}

fn app_ref_kind(app: &AppRef) -> &'static str {
    match app {
        AppRef::BundleId { .. } => "bundle_id",
        AppRef::Path { .. } => "path",
        AppRef::Name { .. } => "name",
    }
}

fn trace_error(error: &anyhow::Error) -> String {
    error
        .to_string()
        .chars()
        .take(160)
        .map(|c| if c.is_ascii_control() { '_' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shortcuts::model::ShortcutsConfig;

    fn launch(id: &str, app_name: &str) -> Shortcut {
        Shortcut {
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            export_to_launcher: false,
            source: None,
            action: ShortcutAction::LaunchApp {
                app: AppRef::Name {
                    name: app_name.to_string(),
                },
            },
        }
    }

    fn open_with(id: &str, browser: Option<&str>) -> Shortcut {
        Shortcut {
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            export_to_launcher: false,
            source: None,
            action: ShortcutAction::OpenUrl {
                url: "https://x.io".to_string(),
                browser_override: browser.map(|name| AppRef::Name {
                    name: name.to_string(),
                }),
            },
        }
    }

    fn device_of(shortcuts: Vec<Shortcut>) -> DevicePrograms {
        device_programs::programs_of(&ShortcutsConfig { shortcuts })
    }

    #[test]
    fn a_program_is_refused_without_a_device_entry() {
        let device = DevicePrograms::new();
        let cases = [
            launch("app", "firefox"),
            open_with("browser", Some("firefox")),
        ];

        for shortcut in cases {
            let error = ensure_program_matches(&shortcut, &device).unwrap_err();
            assert_eq!(error.to_string(), PROGRAM_CHANGED, "id: {}", shortcut.id);
        }
    }

    #[test]
    fn a_program_is_refused_when_it_differs_from_the_device_entry() {
        let device = device_of(vec![
            launch("app", "firefox"),
            open_with("browser", Some("firefox")),
        ]);
        let cases = [launch("app", "npx"), open_with("browser", Some("npx"))];

        for shortcut in cases {
            let error = ensure_program_matches(&shortcut, &device).unwrap_err();
            assert_eq!(error.to_string(), PROGRAM_CHANGED, "id: {}", shortcut.id);
        }
    }

    #[test]
    fn an_equal_program_and_a_program_less_shortcut_are_accepted() {
        let device = device_of(vec![
            launch("app", "firefox"),
            open_with("browser", Some("firefox")),
        ]);
        let cases = [
            launch("app", "firefox"),
            open_with("browser", Some("firefox")),
            open_with("plain", None),
        ];

        for shortcut in cases {
            ensure_program_matches(&shortcut, &device).unwrap();
        }
    }

    #[test]
    fn execute_launches_nothing_when_the_device_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let _guard = crate::paths::push_test_path_root(dir.path());

        let error = execute(&launch("app", "firefox")).unwrap_err();

        assert_eq!(error.to_string(), PROGRAM_CHANGED);
    }
}
