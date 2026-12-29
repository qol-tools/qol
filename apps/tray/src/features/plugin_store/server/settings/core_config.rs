use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::super::types::{AppState, MAX_CONFIG_SIZE};
use super::http_json::{self, blocking};

type HttpResult<T> = Result<T, Box<Response>>;

#[derive(Serialize)]
struct CoreConfigResponse {
    theme: String,
    accent: String,
    native_theme: String,
    animations: &'static str,
    profile: String,
    residency: bool,
    hold_driver_updates: bool,
    try_pull_request_builds: bool,
}

#[derive(Deserialize)]
struct CoreConfigRequest {
    #[serde(flatten)]
    values: BTreeMap<String, serde_json::Value>,
}

fn current_config() -> CoreConfigResponse {
    CoreConfigResponse {
        theme: crate::features::theme::current_theme_key(),
        accent: crate::features::theme::current_accent_key(),
        native_theme: crate::features::theme::current_native_theme_key(),
        animations: crate::features::theme::current_animations().key(),
        profile: crate::paths::active_profile_name(),
        residency: qol_host_fixes::residency::HostResidency::current().is_resident(),
        hold_driver_updates: crate::features::profile::driver_hold::enabled().unwrap_or(true),
        try_pull_request_builds: crate::features::profile::pull_request_builds::enabled(),
    }
}

pub(in super::super) async fn get_core_config() -> impl IntoResponse {
    blocking("core config", get_core_config_inner).await
}

pub(in super::super) async fn set_core_config(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    blocking("core config", move || set_core_config_inner(&state, body)).await
}

fn get_core_config_inner() -> HttpResult<Response> {
    core_config_response(&current_config())
}

fn set_core_config_inner(state: &AppState, body: axum::body::Bytes) -> HttpResult<Response> {
    let request: CoreConfigRequest = http_json::parse_json_body(body, MAX_CONFIG_SIZE)?;
    for (field, value) in &request.values {
        dispatch_field(state, field, value)?;
    }
    core_config_response(&current_config())
}

fn dispatch_field(state: &AppState, field: &str, value: &serde_json::Value) -> HttpResult<()> {
    let result = match field {
        "theme" => {
            crate::features::theme::save_selected_theme_key(Some(as_str(field, value)?.as_str()))
        }
        "accent" => {
            crate::features::theme::save_selected_accent_key(Some(as_str(field, value)?.as_str()))
                .inspect(|_| crate::features::theme::show_current_look(&state.plugin_manager))
        }
        "native_theme" => crate::features::theme::save_selected_native_theme_key(Some(
            as_str(field, value)?.as_str(),
        ))
        .inspect(|_| crate::features::theme::show_current_look(&state.plugin_manager)),
        "animations" => crate::features::theme::save_animations(&as_str(field, value)?),
        "profile" => crate::features::profile::registry::switch_active_profile(
            &state.daemon,
            &as_str(field, value)?,
        ),
        "residency" => set_residency(as_bool(field, value)?),
        "hold_driver_updates" => crate::features::profile::driver_hold::set(as_bool(field, value)?)
            .inspect(|()| follow_driver_hold()),
        "try_pull_request_builds" => {
            crate::features::profile::pull_request_builds::set(as_bool(field, value)?)
        }
        _ => return Err(Box::new(bad_request(&format!("unknown field: {field}")))),
    };
    result.map_err(|error| Box::new(bad_request(&format!("{error:#}"))))
}

fn set_residency(resident: bool) -> anyhow::Result<()> {
    let value = if resident {
        qol_host_fixes::residency::HostResidency::Resident
    } else {
        qol_host_fixes::residency::HostResidency::Portable
    };
    crate::features::resident_policy::apply_residency(value)?;
    follow_driver_hold();
    log::info!("core settings: residency set to {}", value.as_str());
    Ok(())
}

fn follow_driver_hold() {
    crate::features::resident_policy::driver_hold::spawn_follow(
        qol_host_fixes::heal::Trigger::UserRequested,
    );
}

fn as_str(field: &str, value: &serde_json::Value) -> HttpResult<String> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| Box::new(bad_request(&format!("{field} expects a string"))))
}

fn as_bool(field: &str, value: &serde_json::Value) -> HttpResult<bool> {
    value
        .as_bool()
        .ok_or_else(|| Box::new(bad_request(&format!("{field} expects a boolean"))))
}

fn core_config_response(config: &CoreConfigResponse) -> HttpResult<Response> {
    let json = http_json::encode_json(config, "Failed to serialize core config")?;
    Ok(http_json::json_response(json))
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, message.to_string()).into_response()
}
