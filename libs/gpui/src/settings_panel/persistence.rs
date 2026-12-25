use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use qol_conventions::api_routes;
use qol_runtime::local_http::{Client, Method, Session};

use super::failure::{ACTION_FAILED, LOAD_FAILED};

#[derive(serde::Deserialize)]
struct ActionResult {
    #[serde(default)]
    data: Option<serde_json::Value>,
    #[serde(default)]
    message: Option<String>,
}

pub(super) fn config_path(plugin_id: &str) -> anyhow::Result<PathBuf> {
    qol_config::plugin_config_write_path(plugin_id)
        .ok_or_else(|| anyhow::anyhow!("no plugin config path available"))
}

pub(super) fn panel_base(plugin_id: &str) -> String {
    if plugin_id == qol_conventions::CORE_PANEL_ID {
        "/api/core".to_string()
    } else if let Some(page) = plugin_id.strip_prefix(qol_conventions::CORE_PAGE_PREFIX) {
        format!("/api/core/{page}")
    } else {
        api_routes::plugin_base(plugin_id)
    }
}

pub(super) fn keeps_a_config_file(plugin_id: &str) -> bool {
    plugin_id != qol_conventions::CORE_PANEL_ID
        && !plugin_id.starts_with(qol_conventions::CORE_PAGE_PREFIX)
}

pub(super) fn query(base: &str, query: &str) -> Result<serde_json::Value, String> {
    let route = format!("{base}/queries/{query}");
    #[cfg(debug_assertions)]
    let started = std::time::Instant::now();
    let (status, body) =
        tray_http_session(Method::Get, &route, None).map_err(|error| error.to_string())?;
    #[cfg(debug_assertions)]
    qol_runtime::probe!(
        "SURFACE_ACTIVATION",
        "panel={base} phase=runtime-query query={query} status={status} elapsed_ms={}",
        started.elapsed().as_millis()
    );
    query_answer(query, status, &body)
}

pub(super) fn query_with_input(
    base: &str,
    query: &str,
    input: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    let route = format!("{base}/queries/{query}");
    let body = serde_json::to_string(input).map_err(|error| error.to_string())?;
    let (status, answer) =
        tray_http_session(Method::Post, &route, Some(&body)).map_err(|error| error.to_string())?;
    query_answer(query, status, &answer)
}

fn query_answer(query: &str, status: u16, body: &str) -> Result<serde_json::Value, String> {
    if status != 200 {
        log::debug!("query `{query}` failed with HTTP {status}: {body}");
        return Err(LOAD_FAILED.to_string());
    }
    serde_json::from_str(body)
        .map_err(|error| format!("query `{query}` returned invalid JSON: {error}"))
}

pub(super) fn run_action(
    base: &str,
    action: &str,
    input: &serde_json::Value,
) -> Result<Option<serde_json::Value>, String> {
    let route = format!("{base}/actions/{action}");
    let body = serde_json::to_string(input).map_err(|error| error.to_string())?;
    let (status, response) =
        tray_http(Method::Post, &route, Some(&body)).map_err(|error| error.to_string())?;
    if (200..300).contains(&status) {
        return action_result_data(&response);
    }
    log::warn!("action `{action}` failed with HTTP {status}: {response}");
    if status == 409 {
        if let Some(message) = serde_json::from_str::<ActionResult>(&response)
            .ok()
            .and_then(|result| result.message)
        {
            return Err(message);
        }
    }
    Err(ACTION_FAILED.to_string())
}

fn action_result_data(response: &str) -> Result<Option<serde_json::Value>, String> {
    let result: ActionResult = serde_json::from_str(response)
        .map_err(|error| format!("action returned invalid JSON: {error}"))?;
    Ok(result.data)
}

pub(super) fn daemon_port(base: &str) -> Option<u16> {
    let route = format!("{base}/config-form");
    let (status, body) = tray_http_session(Method::Get, &route, None).ok()?;
    if status != 200 {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()?
        .get("daemonPort")?
        .as_u64()?
        .try_into()
        .ok()
}

pub(super) fn load_values(base: &str, path: Option<&Path>) -> serde_json::Value {
    read_values(base, path).unwrap_or_else(|| serde_json::json!({}))
}

pub(super) fn read_values(base: &str, path: Option<&Path>) -> Option<serde_json::Value> {
    if let Ok((200, body)) = tray_http(Method::Get, &api_routes::config_route(base), None) {
        if let Ok(values) = serde_json::from_str(&body) {
            return Some(values);
        }
    }
    path.and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

fn over_stored_file(
    path: &Path,
    changed: &serde_json::Value,
    all: &serde_json::Value,
) -> serde_json::Value {
    let stored = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
    let (Some(serde_json::Value::Object(mut stored)), Some(changed)) =
        (stored, changed.as_object())
    else {
        return all.clone();
    };
    for (key, value) in changed {
        stored.insert(key.clone(), value.clone());
    }
    serde_json::Value::Object(stored)
}

pub(super) fn save_values(
    base: &str,
    path: Option<&Path>,
    changed: &serde_json::Value,
    all: &serde_json::Value,
) -> Result<(), String> {
    let body = match serde_json::to_string(changed) {
        Ok(body) => body,
        Err(error) => {
            log::error!("[{base}] settings serialize failed: {error:#}");
            return Err(format!("settings serialize failed: {error:#}"));
        }
    };
    let tray_error = match tray_http(Method::Put, &api_routes::config_route(base), Some(&body)) {
        Ok((200, _)) => {
            qol_runtime::probe!(
                "SETTINGS_PERSIST",
                "panel={base} transport=tray outcome=saved"
            );
            return Ok(());
        }
        Ok((status, payload)) => {
            qol_runtime::probe!(
                "SETTINGS_PERSIST",
                "panel={base} transport=tray outcome=rejected status={status}"
            );
            log::error!(
                "[{base}] settings save rejected by tray ({status}): {}",
                payload.trim()
            );
            return Err(format!(
                "settings save rejected by tray ({status}): {}",
                payload.trim()
            ));
        }
        Err(error) => {
            qol_runtime::probe!(
                "SETTINGS_PERSIST",
                "panel={base} transport=tray outcome=unavailable"
            );
            log::warn!("[{base}] tray unreachable, saving locally: {error:#}");
            error
        }
    };
    let Some(path) = path else {
        return Err(format!(
            "tray unreachable, no local path to save: {tray_error:#}"
        ));
    };
    let file_body = match serde_json::to_string(&over_stored_file(path, changed, all)) {
        Ok(body) => body,
        Err(error) => {
            log::error!("[{base}] settings serialize failed: {error:#}");
            return Err(format!("settings serialize failed: {error:#}"));
        }
    };
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, file_body));
    if let Err(error) = written {
        qol_runtime::probe!(
            "SETTINGS_PERSIST",
            "panel={base} transport=file outcome=failed"
        );
        log::error!("[{base}] settings save failed: {error:#}");
        return Err(format!("settings save failed: {error:#}"));
    }
    qol_runtime::probe!(
        "SETTINGS_PERSIST",
        "panel={base} transport=file outcome=saved"
    );
    Ok(())
}

fn tray_http(method: Method, route: &str, body: Option<&str>) -> anyhow::Result<(u16, String)> {
    let response = tray_client()?.request(method, route, body)?;
    Ok((response.status, response.body))
}

fn tray_client() -> anyhow::Result<Client> {
    use anyhow::Context as _;

    let token = std::env::var(qol_conventions::ENV_HTTP_TOKEN)
        .context("tray HTTP authentication token is unavailable")?;
    Ok(Client::tray(token).with_io_timeout(Duration::from_secs(2)))
}

thread_local! {
    static QUERY_SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fn tray_http_session(
    method: Method,
    route: &str,
    body: Option<&str>,
) -> anyhow::Result<(u16, String)> {
    QUERY_SESSION.with(|session| {
        let mut session = session.borrow_mut();
        let session = match &mut *session {
            Some(session) => session,
            none => none.insert(Session::new(tray_client()?)),
        };
        let response = session.request(method, route, body)?;
        Ok((response.status, response.body))
    })
}

#[cfg(test)]
mod tests {
    use super::action_result_data;
    use std::path::PathBuf;

    #[test]
    fn panel_base_maps_plugin_and_core_ids() {
        assert_eq!(super::panel_base("plugin-foo"), "/api/plugins/plugin-foo");
        assert_eq!(
            super::panel_base(qol_conventions::CORE_PANEL_ID),
            "/api/core"
        );
        assert_eq!(
            super::panel_base("__core-notifications"),
            "/api/core/notifications"
        );
        assert!(super::keeps_a_config_file("plugin-foo"));
        assert!(!super::keeps_a_config_file(qol_conventions::CORE_PANEL_ID));
        assert!(!super::keeps_a_config_file("__core-notifications"));
    }

    #[test]
    fn action_result_extracts_optional_daemon_data() {
        let cases = [
            (r#"{"success":true,"message":"Action dispatched"}"#, None),
            (
                r#"{"success":true,"message":"Action dispatched","data":{"dark":true}}"#,
                Some(serde_json::json!({"dark": true})),
            ),
        ];
        for (response, expected) in cases {
            assert_eq!(action_result_data(response).unwrap(), expected);
        }
    }

    #[test]
    fn action_result_rejects_invalid_json() {
        let error = action_result_data("not json").unwrap_err();
        assert!(error.starts_with("action returned invalid JSON:"));
    }

    static DIR_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "qol-gpui-persistence-{}-{}-{tag}",
            std::process::id(),
            DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn without_token<R>(body: impl FnOnce() -> R) -> R {
        let _guard = ENV_LOCK.lock().unwrap();
        let previous = std::env::var(qol_conventions::ENV_HTTP_TOKEN).ok();
        std::env::remove_var(qol_conventions::ENV_HTTP_TOKEN);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
        match previous {
            Some(token) => std::env::set_var(qol_conventions::ENV_HTTP_TOKEN, token),
            None => std::env::remove_var(qol_conventions::ENV_HTTP_TOKEN),
        }
        match result {
            Ok(value) => value,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    #[test]
    fn save_values_writes_local_file_when_tray_unreachable() {
        without_token(|| {
            let dir = temp_dir("local-write");
            let path = dir.join("config.json");
            let values = serde_json::json!({ "dark": true, "pins": [] });
            let changed = serde_json::json!({ "dark": true });
            super::save_values("panel-test", Some(&path), &changed, &values).unwrap();
            let read = || -> serde_json::Value {
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
            };
            assert_eq!(read(), values);
            std::fs::write(&path, r#"{ "dark": true, "pins": ["elsewhere"] }"#).unwrap();
            let stale = serde_json::json!({ "dark": false, "pins": [] });
            let changed = serde_json::json!({ "dark": false });
            super::save_values("panel-test", Some(&path), &changed, &stale).unwrap();
            assert_eq!(
                read(),
                serde_json::json!({ "dark": false, "pins": ["elsewhere"] })
            );
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn save_values_reports_missing_local_path_when_tray_unreachable() {
        without_token(|| {
            let error = super::save_values(
                "panel-test",
                None,
                &serde_json::json!({}),
                &serde_json::json!({}),
            )
            .unwrap_err();
            assert!(
                error.starts_with("tray unreachable, no local path to save:"),
                "unexpected error: {error}"
            );
        });
    }

    #[test]
    fn save_values_reports_local_write_failure() {
        without_token(|| {
            let dir = temp_dir("write-failure");
            let error = super::save_values(
                "panel-test",
                Some(&dir),
                &serde_json::json!({}),
                &serde_json::json!({}),
            )
            .unwrap_err();
            assert!(
                error.starts_with("settings save failed:"),
                "unexpected error: {error}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
