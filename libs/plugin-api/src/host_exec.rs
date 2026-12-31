use base64::Engine;
use qol_conventions::api_routes;
use qol_runtime::local_http::{Client, Method};
use serde_json::Value;
use std::fmt;
use std::io;
use std::time::Duration;

const DAEMON_IO_TIMEOUT: Duration = Duration::from_secs(5);

pub const ACTION_INVOKE_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug)]
pub enum InvokeError {
    TrayAbsent(String),
    NotInstalled,
    Refused(String),
    NotReady(String),
    Unknown(String),
}

impl InvokeError {
    pub fn may_have_run(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

impl fmt::Display for InvokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TrayAbsent(detail) => write!(f, "qol-tray is not reachable: {detail}"),
            Self::NotInstalled => f.write_str("the plugin is not installed"),
            Self::Refused(message) => write!(f, "the plugin refused the action: {message}"),
            Self::NotReady(message) => write!(f, "the plugin is not ready: {message}"),
            Self::Unknown(detail) => write!(f, "the action may or may not have run: {detail}"),
        }
    }
}

impl std::error::Error for InvokeError {}

pub fn read_auth_token() -> io::Result<String> {
    let path = qol_config::http_auth_token_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Could not determine HTTP auth token path",
        )
    })?;
    let metadata = std::fs::symlink_metadata(&path)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP auth token path is not a regular file",
        ));
    }
    let token = std::fs::read_to_string(&path)?;
    let token = token.trim();
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP auth token is not valid base64url",
            )
        })?;
    if decoded.len() != 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP auth token must be 32 bytes",
        ));
    }
    Ok(token.to_string())
}

pub fn get_from_daemon(path: &str) -> io::Result<(u16, String)> {
    let response = daemon_client(DAEMON_IO_TIMEOUT)?.request(Method::Get, path, None)?;
    Ok((response.status, response.body))
}

pub fn post_to_daemon(path: &str, body: &str) -> io::Result<(u16, String)> {
    post_to_daemon_with_timeout(path, body, DAEMON_IO_TIMEOUT)
}

pub fn post_to_daemon_with_timeout(
    path: &str,
    body: &str,
    timeout: Duration,
) -> io::Result<(u16, String)> {
    let body = if body.is_empty() { "{}" } else { body };
    let response = daemon_client(timeout)?.request(Method::Post, path, Some(body))?;
    Ok((response.status, response.body))
}

pub fn save_plugin_config_keys(plugin_id: &str, keys: &serde_json::Value) -> io::Result<()> {
    let body = serde_json::to_string(keys)?;
    let route = api_routes::config_route(&api_routes::plugin_base(plugin_id));
    let response = daemon_client(DAEMON_IO_TIMEOUT)?.request(Method::Put, &route, Some(&body))?;
    if response.status == 200 {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "tray refused the config save ({}): {}",
        response.status,
        response.body.trim()
    )))
}

fn daemon_client(timeout: Duration) -> io::Result<Client> {
    Ok(tray_client(read_auth_token()?, timeout))
}

fn tray_client(token: String, timeout: Duration) -> Client {
    Client::tray(token).with_io_timeout(timeout)
}

pub fn invoke_plugin_action(
    plugin_id: &str,
    action: &str,
    input: &Value,
    timeout: Duration,
) -> Result<Option<Value>, InvokeError> {
    if !crate::manifest::is_valid_plugin_id(plugin_id) {
        return Err(InvokeError::Refused(format!(
            "invalid plugin id: {plugin_id}"
        )));
    }
    if !crate::manifest::is_valid_action_id(action) {
        return Err(InvokeError::Refused(format!("invalid action id: {action}")));
    }
    let token = read_auth_token().map_err(|error| InvokeError::TrayAbsent(error.to_string()))?;
    let route = api_routes::plugin_action(plugin_id, action);
    let response = tray_client(token, timeout)
        .request(Method::Post, &route, Some(&input.to_string()))
        .map_err(|error| transport_error(&error))?;
    interpret_response(response.status, &response.body)
}

fn transport_error(error: &io::Error) -> InvokeError {
    match error.kind() {
        io::ErrorKind::ConnectionRefused
        | io::ErrorKind::NotFound
        | io::ErrorKind::AddrNotAvailable
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable
        | io::ErrorKind::PermissionDenied => InvokeError::TrayAbsent(error.to_string()),
        _ => InvokeError::Unknown(error.to_string()),
    }
}

fn interpret_response(status: u16, body: &str) -> Result<Option<Value>, InvokeError> {
    let message = response_message(body);
    match status {
        200 => Ok(serde_json::from_str::<Value>(body)
            .ok()
            .and_then(|mut value| value.get_mut("data").map(Value::take))
            .filter(|data| !data.is_null())),
        404 => Err(InvokeError::NotInstalled),
        409 => Err(InvokeError::Refused(
            message.unwrap_or_else(|| format!("HTTP {status}")),
        )),
        400..=499 => Err(InvokeError::Refused(match message {
            Some(message) => format!("HTTP {status}: {message}"),
            None => format!("HTTP {status}"),
        })),
        500 | 502 | 503 => Err(InvokeError::NotReady(
            message.unwrap_or_else(|| format!("HTTP {status}")),
        )),
        _ => Err(InvokeError::Unknown(match message {
            Some(message) => format!("HTTP {status}: {message}"),
            None => format!("HTTP {status}"),
        })),
    }
}

fn response_message(body: &str) -> Option<String> {
    let from_json = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("message")?.as_str().map(str::to_string))
        .filter(|message| !message.trim().is_empty());
    from_json.or_else(|| {
        let trimmed = body.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

pub fn run_exec(target: &str, action: &str) -> Result<(), String> {
    qol_runtime::probe!(
        "ACTION_EXEC",
        "plugin={} action={} phase=start",
        target,
        action
    );
    if target == "shortcut" {
        return fire_shortcut_request(action);
    }
    if !crate::manifest::is_valid_plugin_id(target) {
        return Err(format!("Invalid plugin id: {target}"));
    }
    if !crate::manifest::is_valid_action_id(action) {
        return Err(format!("Invalid action id: {action}"));
    }
    fire_action_request(target, action)
}

pub fn press_action(plugin_id: &str, action_id: &str) -> Result<(), String> {
    fire_daemon_post(
        plugin_id,
        action_id,
        &api_routes::plugin_press(plugin_id, action_id),
    )
}

fn fire_shortcut_request(id: &str) -> Result<(), String> {
    if crate::manifest::validate_safe_identifier(id).is_err() {
        return Err(format!("Invalid shortcut id: {id}"));
    }
    fire_daemon_post("shortcut", id, &format!("/api/shortcuts/{id}/execute"))
}

fn fire_action_request(plugin_id: &str, action_id: &str) -> Result<(), String> {
    let path = format!("/api/plugins/{plugin_id}/actions/{action_id}");
    fire_daemon_post(plugin_id, action_id, &path)
}

fn fire_daemon_post(plugin_id: &str, action_id: &str, path: &str) -> Result<(), String> {
    #[cfg(debug_assertions)]
    let started = std::time::Instant::now();
    #[cfg(not(debug_assertions))]
    let started = ();
    trace_action_exec("send", plugin_id, action_id, &started);
    let result = post_to_daemon(path, "");
    trace_action_exec("sent", plugin_id, action_id, &started);
    match result {
        Ok((status, _)) if (200..300).contains(&status) => Ok(()),
        Ok((status, body)) if body.is_empty() => Err(format!("Request failed (HTTP {status})")),
        Ok((_, body)) => Err(body),
        Err(_) => Err("qol-tray is not running".to_string()),
    }
}

#[cfg(debug_assertions)]
fn trace_action_exec(phase: &str, plugin_id: &str, action_id: &str, started: &std::time::Instant) {
    qol_runtime::probe!(
        "ACTION_EXEC",
        "plugin={plugin_id} action={action_id} phase={phase} elapsed_ms={}",
        started.elapsed().as_millis()
    );
}

#[cfg(not(debug_assertions))]
fn trace_action_exec(phase: &str, plugin_id: &str, action_id: &str, started: &()) {
    let _ = (phase, plugin_id, action_id, started);
}

#[cfg(test)]
mod tests {
    use super::{interpret_response, run_exec, transport_error, InvokeError};
    use serde_json::{json, Value};
    use std::io;

    fn label(result: Result<Option<Value>, InvokeError>) -> String {
        match result {
            Ok(None) => "ok none".to_string(),
            Ok(Some(data)) => format!("ok {data}"),
            Err(InvokeError::TrayAbsent(detail)) => format!("tray-absent {detail}"),
            Err(InvokeError::NotInstalled) => "not-installed".to_string(),
            Err(InvokeError::Refused(message)) => format!("refused {message}"),
            Err(InvokeError::NotReady(message)) => format!("not-ready {message}"),
            Err(InvokeError::Unknown(detail)) => format!("unknown {detail}"),
        }
    }

    #[test]
    fn statuses_map_to_the_invoke_outcomes() {
        let refused = r#"{"success":false,"message":"not an image"}"#;
        let not_ready = r#"{"success":false,"message":"Action execution failed"}"#;
        let cases = [
            (
                200,
                r#"{"success":true,"message":"Action dispatched"}"#,
                "ok none",
            ),
            (
                200,
                r#"{"success":true,"message":"Action dispatched","data":{"shown":true}}"#,
                r#"ok {"shown":true}"#,
            ),
            (200, r#"{"success":true,"data":null}"#, "ok none"),
            (200, "", "ok none"),
            (200, "not json", "ok none"),
            (404, "", "not-installed"),
            (
                404,
                r#"{"success":false,"message":"gone"}"#,
                "not-installed",
            ),
            (409, refused, "refused not an image"),
            (409, "plain words", "refused plain words"),
            (409, "", "refused HTTP 409"),
            (500, not_ready, "not-ready Action execution failed"),
            (502, "", "not-ready HTTP 502"),
            (503, "busy", "not-ready busy"),
            (
                400,
                r#"{"message":"Invalid plugin ID"}"#,
                "refused HTTP 400: Invalid plugin ID",
            ),
            (401, "", "refused HTTP 401"),
            (429, "slow down", "refused HTTP 429: slow down"),
            (408, "", "refused HTTP 408"),
            (504, "", "unknown HTTP 504"),
            (201, "", "unknown HTTP 201"),
        ];
        for (status, body, expected) in cases {
            assert_eq!(
                label(interpret_response(status, body)),
                expected,
                "status {status} body {body:?}"
            );
        }
    }

    #[test]
    fn only_an_unknown_outcome_may_have_run() {
        let cases = [
            (InvokeError::TrayAbsent(String::new()), false),
            (InvokeError::NotInstalled, false),
            (InvokeError::Refused(String::new()), false),
            (InvokeError::NotReady(String::new()), false),
            (InvokeError::Unknown(String::new()), true),
        ];
        for (error, expected) in cases {
            assert_eq!(error.may_have_run(), expected, "{error:?}");
        }
    }

    #[test]
    fn transport_failures_before_anything_was_sent_mean_the_tray_is_absent() {
        let absent = [
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::NotFound,
            io::ErrorKind::AddrNotAvailable,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::PermissionDenied,
        ];
        for kind in absent {
            assert!(
                matches!(
                    transport_error(&io::Error::from(kind)),
                    InvokeError::TrayAbsent(_)
                ),
                "{kind:?}"
            );
        }
        let unknown = [
            io::ErrorKind::TimedOut,
            io::ErrorKind::WouldBlock,
            io::ErrorKind::UnexpectedEof,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::InvalidData,
        ];
        for kind in unknown {
            assert!(
                matches!(
                    transport_error(&io::Error::from(kind)),
                    InvokeError::Unknown(_)
                ),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn invalid_ids_are_refused_before_any_request() {
        let input = json!({});
        let timeout = super::ACTION_INVOKE_TIMEOUT;
        assert!(matches!(
            super::invoke_plugin_action("bad id!", "open", &input, timeout),
            Err(InvokeError::Refused(_))
        ));
        assert!(matches!(
            super::invoke_plugin_action("qol-image-viewer", "bad action!", &input, timeout),
            Err(InvokeError::Refused(_))
        ));
    }

    #[test]
    fn run_exec_rejects_invalid_plugin_and_action_ids_without_network() {
        assert!(run_exec("bad plugin id!", "settings").is_err());
        assert!(run_exec("qol-monitor", "bad action!").is_err());
        assert!(run_exec("shortcut", "bad id!").is_err());
        assert!(run_exec("qol-monitor", "").is_err());
    }
}
