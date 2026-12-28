mod import_export;
mod profiles;
mod sync;

use axum::{
    body::Bytes,
    extract::FromRef,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::Arc;

const MAX_PROFILE_REQUEST_SIZE: usize = 1024 * 1024;

#[derive(Clone)]
pub(crate) struct ProfileHttpState {
    pub(crate) plugins_dir: PathBuf,
    pub(crate) plugin_manager: crate::plugins::SharedPluginManager,
    pub(crate) daemon: crate::daemon::Daemon,
    pub(crate) sync_service: Arc<crate::features::profile::sync::SyncService>,
    pub(crate) github_connect: Arc<crate::features::profile::sync::GitHubConnect>,
}

pub(crate) fn routes<S>() -> Router<S>
where
    ProfileHttpState: FromRef<S>,
    S: Clone + Send + Sync + 'static,
{
    Router::new()
        .route("/config/export", get(import_export::export_config))
        .route("/config/import", post(import_export::import_config))
        .route("/profiles", get(profiles::list_profiles))
        .route("/profiles", post(profiles::create_profile))
        .route("/profiles/choice", post(profiles::record_choice))
        .route("/profiles/adopt", post(profiles::adopt_profile))
        .route("/sync/auto", post(sync::set_auto_sync))
        .route("/sync/providers", get(sync::get_sync_providers))
        .route("/sync/status", get(sync::get_sync_status))
        .route("/sync/github/bootstrap", post(sync::bootstrap_sync_github))
        .route("/sync/github/connect", post(sync::connect_sync_github))
        .route("/sync/connect", post(sync::connect_sync))
        .route("/sync/now", post(sync::sync_now))
        .route("/sync/pull", post(sync::pull_sync))
        .route("/sync/push", post(sync::push_sync))
        .route("/sync/disconnect", post(sync::disconnect_sync))
        .route("/sync/conflicts", get(sync::get_sync_conflicts))
        .route(
            "/sync/conflicts/resolve",
            post(sync::resolve_sync_conflicts),
        )
        .route("/sync/backups", get(sync::list_sync_backups))
        .route("/sync/backups/open-dir", post(sync::open_sync_backups_dir))
        .route(
            "/sync/backups/{file_name}/open",
            post(sync::open_sync_backup_file),
        )
        .route("/sync/backups/{file_name}", get(sync::preview_sync_backup))
}

fn parse_json_body<T: DeserializeOwned>(body: Bytes) -> Result<T, Box<Response>> {
    if body.len() > MAX_PROFILE_REQUEST_SIZE {
        return Err(Box::new(config_too_large_response()));
    }
    serde_json::from_slice(&body).map_err(|_| Box::new(invalid_json_response()))
}

fn failed_response(error: &anyhow::Error) -> Response {
    log::error!("[profile] {error:#}");
    match qol_runtime::Refusal::within(error.as_ref()) {
        Some(refusal) => (StatusCode::BAD_REQUEST, refusal.to_string()).into_response(),
        None => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")).into_response(),
    }
}

fn invalid_json_response() -> Response {
    (StatusCode::BAD_REQUEST, "Invalid JSON").into_response()
}

fn config_too_large_response() -> Response {
    (StatusCode::PAYLOAD_TOO_LARGE, "Config too large").into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Payload {
        value: String,
    }

    #[test]
    fn only_a_reason_written_for_people_is_a_bad_request() {
        let taken = anyhow::Error::from(qol_runtime::Refusal::new("work already exists."));
        assert_eq!(
            failed_response(&taken.context("copying")).status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            failed_response(&anyhow::anyhow!("os error 13")).status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn parse_json_body_rejects_oversize_requests() {
        let body = Bytes::from(vec![b'x'; MAX_PROFILE_REQUEST_SIZE + 1]);
        let result = parse_json_body::<Payload>(body);
        assert!(result.is_err());
    }

    #[test]
    fn parse_json_body_accepts_valid_json_within_limit() {
        let body = Bytes::from_static(br#"{"value":"ok"}"#);
        let result = parse_json_body::<Payload>(body).unwrap();
        assert_eq!(result.value, "ok");
    }
}
