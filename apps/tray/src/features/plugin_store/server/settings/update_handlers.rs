use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use qol_connection_health::ConnectionHealth;
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use super::super::helpers::validate_plugin_id;
use super::super::plugin_services;
use super::super::types::{AppState, MAX_CONFIG_SIZE};
use super::http_json;
use crate::installer::trial::Trial;
use crate::updates::jobs::{self, JobState, Operation, UpdateJob};
use crate::version::is_newer_version;

pub(super) const ATTENTION_QUERY: &str = "attention";
pub(super) const HOST_PLUGIN_ID: &str = jobs::HOST_ID;
const HOST_UPDATE: Operation = Operation::Host {
    confirm_after_restart: true,
    update_plugins: Vec::new(),
};
const ATTENTION_AFTER_SECS: u64 = 24 * 60 * 60;
const PLUGIN_LIST_FAILED: &str = "Couldn't load the plugin list";
const NO_UPDATE: &str = "No update is available";
const DEV_LINKED_PLUGIN: &str = "A dev-linked plugin can't be updated here";
const RUNNING_UPDATE_KEEPS_GOING: &str = "The current update can't be stopped";

type PlannedJob = (String, Operation);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum RowState {
    UpToDate,
    Unchecked,
    Available,
    Queued,
    Updating,
    Failed,
    DevBuild,
    DevLinked,
    Trial,
}

struct UpdatesView {
    checking: bool,
    checks_enabled: bool,
    last_attempt: Option<SystemTime>,
    last_success: Option<SystemTime>,
    check_error: Option<String>,
    connection: ConnectionHealth,
    tray_start: SystemTime,
    trial: Option<Trial>,
    newer_build: Option<String>,
    host: HostView,
    plugins: Vec<PluginView>,
}

struct HostView {
    current: String,
    latest: Option<String>,
    update_available: bool,
    checked: bool,
    dev_build: bool,
    tried: bool,
    job: Option<UpdateJob>,
    updated_from: Option<String>,
}

struct PluginView {
    id: String,
    name: String,
    current: String,
    latest: Option<String>,
    checked: bool,
    dev_linked: bool,
    tried: bool,
    job: Option<UpdateJob>,
}

struct CatalogHealth {
    checking: bool,
    failed: bool,
    fetched_at: Option<u64>,
    fetched_this_run: bool,
}

impl CatalogHealth {
    fn read(state: &AppState) -> Self {
        let fetched_at = state
            .plugins_cache
            .read()
            .as_ref()
            .map(|cache| cache.timestamp);
        Self {
            checking: state.plugins_revalidating.load(Ordering::SeqCst),
            failed: state.plugins_revalidation_failed_at.load(Ordering::SeqCst) != 0,
            fetched_at,
            fetched_this_run: fetched_at
                .is_some_and(|fetched_at| fetched_since(fetched_at, crate::updates::tray_start())),
        }
    }

    fn checked(&self) -> bool {
        self.fetched_at.is_some() && self.fetched_this_run && !self.failed
    }
}

fn fetched_since(fetched_at: u64, start: SystemTime) -> bool {
    start
        .duration_since(SystemTime::UNIX_EPOCH)
        .is_ok_and(|start| fetched_at >= start.as_secs())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct UpdatesPayload {
    checking: bool,
    checks_enabled: bool,
    last_checked_secs: Option<u64>,
    last_success_secs: Option<u64>,
    check_error: Option<String>,
    connection: ConnectionHealth,
    running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    trial: Option<TrialPayload>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    can_try_pull_requests: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pull_request_build: Option<super::pull_request_builds::Job>,
    host: HostPayload,
    plugins: Vec<PluginPayload>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct TrialPayload {
    pull_request: u64,
    head: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    tray: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    newer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct HostPayload {
    id: &'static str,
    name: &'static str,
    current: String,
    latest: Option<String>,
    state: RowState,
    progress: Option<u8>,
    error: Option<String>,
    updated_from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
struct PluginPayload {
    id: String,
    name: String,
    current: String,
    latest: Option<String>,
    state: RowState,
    error: Option<String>,
}

#[derive(Serialize)]
struct AttentionPayload {
    #[serde(rename = "__core-updates")]
    core_updates: bool,
}

#[derive(Default, Deserialize)]
pub(super) struct CoreActionRequest {
    #[serde(default)]
    pub(super) id: Option<String>,
    #[serde(default)]
    pub(super) repo: Option<String>,
}

#[derive(Serialize)]
struct CoreActionResponse {
    success: bool,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UpdateTarget {
    Host,
    Plugin(String),
}

pub(super) async fn get_updates(state: AppState) -> Response {
    crate::features::connection_health::note_interest();
    http_json::blocking("updates query", move || {
        let view = collect_view(&state);
        let mut payload = build_updates_payload(&view, SystemTime::now());
        if super::pull_request_builds::shown() {
            payload.can_try_pull_requests = true;
            payload.pull_request_build = super::pull_request_builds::current();
        }
        let json = http_json::encode_json(&payload, "Failed to serialize updates")?;
        Ok(http_json::json_response(json))
    })
    .await
}

pub(super) async fn get_attention(state: AppState) -> Response {
    http_json::blocking("attention query", move || {
        let view = collect_view(&state);
        let now = SystemTime::now();
        let payload = build_updates_payload(&view, now);
        let tray_started_secs = secs_since(now, Some(view.tray_start)).unwrap_or(0);
        let body = AttentionPayload {
            core_updates: updates_attention(&payload, tray_started_secs),
        };
        let json = http_json::encode_json(&body, "Failed to serialize attention")?;
        Ok(http_json::json_response(json))
    })
    .await
}

pub(super) async fn post_core_action(
    Path(action): Path<String>,
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Response {
    let request = match action_request(&body) {
        Ok(request) => request,
        Err((status, message)) => return action_error(status, message),
    };
    match action.as_str() {
        "check_updates" => check_updates_action(&state),
        "update" => start_update_action(&state, request.id.as_deref()),
        "update_all" => start_update_all_action(&state),
        "stop_updates" => stop_updates_action(),
        _ => super::pull_request_builds::post_action(&state, &action, &request)
            .or_else(|| super::plugins_handlers::post_plugins_action(&state, &action, &request))
            .unwrap_or_else(|| action_error(StatusCode::NOT_FOUND, "Unknown action")),
    }
}

fn action_request(body: &[u8]) -> Result<CoreActionRequest, (StatusCode, &'static str)> {
    if body.is_empty() {
        return Ok(CoreActionRequest::default());
    }
    if body.len() > MAX_CONFIG_SIZE {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "Request too large"));
    }
    serde_json::from_slice(body).map_err(|_| (StatusCode::BAD_REQUEST, "Invalid JSON"))
}

fn trial_refusal() -> Option<Response> {
    crate::installer::trial::current()
        .map(|trial| action_error(StatusCode::CONFLICT, paused_message(&trial)))
}

fn paused_message(trial: &Trial) -> String {
    format!(
        "Updates are paused while you try pull request #{}. qol pr off ends the try.",
        trial.pull_request
    )
}

fn check_updates_action(state: &AppState) -> Response {
    if let Some(refused) = trial_refusal().filter(|_| !super::pull_request_builds::shown()) {
        return refused;
    }
    let Some(check) = super::super::update_check::claim(state) else {
        return action_ok("Already checking for updates");
    };
    tokio::spawn(check);
    action_ok("Checking for updates")
}

fn start_update_action(state: &AppState, id: Option<&str>) -> Response {
    if let Some(refused) = trial_refusal() {
        return refused;
    }
    let target = match update_target(id) {
        Ok(target) => target,
        Err((status, message)) => return action_error(status, message),
    };
    match target {
        UpdateTarget::Host => start_host_update(),
        UpdateTarget::Plugin(id) => start_plugin_update(state, id),
    }
}

fn start_host_update() -> Response {
    let available = crate::updates::host_update_available();
    if let Some(message) = host_update_refusal(
        crate::updates::checks_enabled(),
        jobs::get(jobs::HOST_ID).is_some_and(|job| job.state != JobState::Failed),
        available,
        crate::updates::check_health().latest_succeeded(),
    ) {
        return action_error(StatusCode::CONFLICT, message);
    }
    let waits = jobs::QUEUE.busy();
    match jobs::push(jobs::HOST_ID, HOST_UPDATE) {
        Ok(()) if waits => action_ok("Restarts when the other updates finish"),
        Ok(()) => action_ok("Update started"),
        Err(message) => action_error(StatusCode::CONFLICT, message),
    }
}

fn start_plugin_update(state: &AppState, id: String) -> Response {
    let plugins = plugin_views(state);
    let Some(plugin) = plugins.iter().find(|plugin| plugin.id == id) else {
        return action_error(StatusCode::NOT_FOUND, format!("Unknown plugin: {id}"));
    };
    if let Some(message) = plugin_update_refusal(plugin_row_state(plugin)) {
        return action_error(StatusCode::CONFLICT, message);
    }
    match jobs::push(&id, Operation::Update) {
        Ok(()) => action_ok("Update started"),
        Err(message) => action_error(StatusCode::CONFLICT, message),
    }
}

fn start_update_all_action(state: &AppState) -> Response {
    if let Some(refused) = trial_refusal() {
        return refused;
    }
    let plugins = plugin_views(state);
    let host_available = crate::updates::host_update_available();
    let plan = update_all_plan(&plugins, host_available);
    if let Some(message) = update_all_refusal(jobs::QUEUE.busy(), &plan) {
        return action_error(StatusCode::CONFLICT, message);
    }
    for (id, operation) in plan {
        if let Err(message) = jobs::push(&id, operation) {
            return action_error(StatusCode::CONFLICT, message);
        }
    }
    action_ok("Update started")
}

fn stop_updates_action() -> Response {
    let stopped = jobs::QUEUE.cancel_queued(|_, operation| {
        matches!(operation, Operation::Update | Operation::Host { .. })
    });
    match stop_outcome(stopped, jobs::QUEUE.busy()) {
        Ok(message) => action_ok(message),
        Err(message) => action_error(StatusCode::CONFLICT, message),
    }
}

fn stop_outcome(stopped: usize, busy: bool) -> Result<&'static str, &'static str> {
    match (stopped, busy) {
        (0, true) => Err(RUNNING_UPDATE_KEEPS_GOING),
        (0, false) => Err("Nothing to stop"),
        _ => Ok("Stopping after the current update"),
    }
}

fn collect_view(state: &AppState) -> UpdatesView {
    let health = crate::updates::check_health();
    let catalog = CatalogHealth::read(state);
    let checks_enabled = crate::updates::checks_enabled();
    let trial = crate::installer::trial::current();
    let plugins = plugin_views_during(state, trial.as_ref());
    let host_checked = health.latest_succeeded();
    UpdatesView {
        checking: health.checking || catalog.checking || super::super::update_check::running(state),
        checks_enabled,
        last_attempt: health.last_attempt,
        last_success: last_good_check(health.last_success, catalog.fetched_at),
        check_error: check_error(health.last_error, catalog.failed),
        connection: crate::features::connection_health::current(),
        tray_start: crate::updates::tray_start(),
        host: HostView {
            current: crate::updates::current_version().to_string(),
            latest: crate::updates::latest_version(),
            update_available: crate::updates::host_update_available(),
            checked: host_checked,
            dev_build: !checks_enabled,
            tried: trial.as_ref().is_some_and(|trial| trial.tray),
            job: jobs::get(jobs::HOST_ID),
            updated_from: crate::updates::updated_from(),
        },
        newer_build: trial
            .as_ref()
            .and_then(super::pull_request_builds::newer_build),
        trial,
        plugins,
    }
}

fn last_good_check(
    host: Option<SystemTime>,
    catalog_fetched_at: Option<u64>,
) -> Option<SystemTime> {
    let catalog = SystemTime::UNIX_EPOCH + Duration::from_secs(catalog_fetched_at?);
    Some(host?.min(catalog))
}

fn check_error(host: Option<String>, catalog_failed: bool) -> Option<String> {
    host.or_else(|| catalog_failed.then(|| PLUGIN_LIST_FAILED.to_string()))
}

fn plugin_views(state: &AppState) -> Vec<PluginView> {
    plugin_views_during(state, None)
}

fn plugin_views_during(state: &AppState, trial: Option<&Trial>) -> Vec<PluginView> {
    let installed = plugin_services::list_installed(state);
    let checked = CatalogHealth::read(state).checked();
    let jobs = jobs::snapshot();
    installed
        .plugins
        .into_iter()
        .map(|plugin| PluginView {
            id: plugin.id.as_str().to_string(),
            name: plugin.name,
            current: plugin.version,
            latest: plugin.available_version,
            checked,
            dev_linked: plugin.source == Some("dev_linked"),
            tried: trial
                .is_some_and(|trial| trial.plugins.iter().any(|id| id == plugin.id.as_str())),
            job: update_job(jobs.get(plugin.id.as_str())),
        })
        .collect()
}

fn update_job(job: Option<&UpdateJob>) -> Option<UpdateJob> {
    job.filter(|job| job.state != JobState::Removing).cloned()
}

fn build_updates_payload(view: &UpdatesView, now: SystemTime) -> UpdatesPayload {
    let mut plugins: Vec<&PluginView> = view.plugins.iter().collect();
    plugins.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    UpdatesPayload {
        checking: view.checking,
        checks_enabled: view.checks_enabled,
        last_checked_secs: secs_since(now, view.last_attempt),
        last_success_secs: secs_since(now, view.last_success),
        check_error: view.check_error.clone(),
        connection: view.connection,
        running: view
            .host
            .job
            .as_ref()
            .is_some_and(|job| job.state == JobState::Updating)
            || view.plugins.iter().any(|plugin| {
                matches!(
                    plugin_row_state(plugin),
                    RowState::Queued | RowState::Updating
                )
            }),
        trial: view.trial.as_ref().map(|trial| TrialPayload {
            pull_request: trial.pull_request,
            head: trial.head.clone(),
            tray: trial.update_restarts_tray,
            newer: view.newer_build.clone(),
        }),
        can_try_pull_requests: false,
        pull_request_build: None,
        host: host_payload(view),
        plugins: plugins.into_iter().map(plugin_payload).collect(),
    }
}

fn host_payload(view: &UpdatesView) -> HostPayload {
    let state = host_row_state(view);
    HostPayload {
        id: HOST_PLUGIN_ID,
        name: HOST_PLUGIN_ID,
        current: view.host.current.clone(),
        latest: view.host.latest.clone(),
        state,
        progress: if state == RowState::Updating {
            view.host.job.as_ref().and_then(|job| job.progress)
        } else {
            None
        },
        error: if state == RowState::Failed {
            view.host.job.as_ref().and_then(|job| job.reason.clone())
        } else {
            None
        },
        updated_from: view.host.updated_from.clone(),
    }
}

fn plugin_payload(plugin: &PluginView) -> PluginPayload {
    let state = plugin_row_state(plugin);
    PluginPayload {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        current: plugin.current.clone(),
        latest: plugin.latest.clone(),
        state,
        error: if state == RowState::Failed {
            plugin.job.as_ref().and_then(|job| job.reason.clone())
        } else {
            None
        },
    }
}

fn host_row_state(view: &UpdatesView) -> RowState {
    if view.host.tried {
        return RowState::Trial;
    }
    if view.host.dev_build {
        return RowState::DevBuild;
    }
    if let Some(job) = &view.host.job {
        return job_row_state(job);
    }
    if view.host.update_available {
        RowState::Available
    } else if view.host.checked {
        RowState::UpToDate
    } else {
        RowState::Unchecked
    }
}

fn plugin_row_state(plugin: &PluginView) -> RowState {
    if let Some(job) = &plugin.job {
        return job_row_state(job);
    }
    if plugin.tried {
        return RowState::Trial;
    }
    if plugin.dev_linked {
        return RowState::DevLinked;
    }
    if is_available(&plugin.current, plugin.latest.as_deref()) {
        RowState::Available
    } else if plugin.checked {
        RowState::UpToDate
    } else {
        RowState::Unchecked
    }
}

fn plugin_update_refusal(state: RowState) -> Option<&'static str> {
    match state {
        RowState::Available | RowState::Failed | RowState::Queued | RowState::Updating => None,
        RowState::DevLinked => Some(DEV_LINKED_PLUGIN),
        RowState::UpToDate | RowState::Unchecked | RowState::DevBuild | RowState::Trial => {
            Some(NO_UPDATE)
        }
    }
}

fn job_row_state(job: &UpdateJob) -> RowState {
    match job.state {
        JobState::Queued => RowState::Queued,
        JobState::Updating | JobState::Removing => RowState::Updating,
        JobState::Failed => RowState::Failed,
    }
}

fn updates_attention(payload: &UpdatesPayload, tray_started_secs: u64) -> bool {
    if let Some(trial) = &payload.trial {
        return trial.newer.is_some();
    }
    let needs_attention = |state: RowState| matches!(state, RowState::Available | RowState::Failed);
    if needs_attention(payload.host.state) {
        return true;
    }
    if payload
        .plugins
        .iter()
        .any(|plugin| needs_attention(plugin.state))
    {
        return true;
    }
    if !payload.checks_enabled {
        return false;
    }
    let idle_secs = match payload.last_success_secs {
        Some(since_success) => since_success.min(tray_started_secs),
        None => tray_started_secs,
    };
    idle_secs > ATTENTION_AFTER_SECS
}

fn secs_since(now: SystemTime, moment: Option<SystemTime>) -> Option<u64> {
    moment.map(|moment| {
        now.duration_since(moment)
            .map(|age| age.as_secs())
            .unwrap_or(0)
    })
}

fn is_available(current: &str, latest: Option<&str>) -> bool {
    let Some(latest) = latest else {
        return false;
    };
    current != "unknown" && is_newer_version(latest, current)
}

fn update_target(id: Option<&str>) -> Result<UpdateTarget, (StatusCode, &'static str)> {
    let Some(id) = id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Err((StatusCode::BAD_REQUEST, "A plugin id is required"));
    };
    if id == HOST_PLUGIN_ID {
        return Ok(UpdateTarget::Host);
    }
    validate_plugin_id(id).map_err(|message| (StatusCode::BAD_REQUEST, message))?;
    Ok(UpdateTarget::Plugin(id.to_string()))
}

fn host_update_refusal(
    checks_enabled: bool,
    running: bool,
    available: bool,
    checked: bool,
) -> Option<&'static str> {
    if !checks_enabled {
        return Some("Development builds update through Recompile");
    }
    if running {
        return Some(crate::updates::UPDATE_ALREADY_RUNNING);
    }
    if !available {
        return Some(if checked {
            "qol-tray is up to date"
        } else {
            NO_UPDATE
        });
    }
    None
}

fn update_all_refusal(running: bool, plan: &[PlannedJob]) -> Option<&'static str> {
    if running {
        Some(crate::updates::UPDATE_ALREADY_RUNNING)
    } else if plan.is_empty() {
        Some("Nothing to update")
    } else {
        None
    }
}

fn update_all_plan(plugins: &[PluginView], host_available: bool) -> Vec<PlannedJob> {
    let mut candidates: Vec<&PluginView> = plugins
        .iter()
        .filter(|plugin| {
            plugin
                .job
                .as_ref()
                .is_some_and(|job| job.state == JobState::Failed)
                || is_available(&plugin.current, plugin.latest.as_deref())
        })
        .collect();
    candidates.sort_by(|left, right| {
        left.name
            .to_lowercase()
            .cmp(&right.name.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    let plugin_ids = candidates.into_iter().map(|plugin| plugin.id.clone());
    if host_available {
        let host = Operation::Host {
            confirm_after_restart: true,
            update_plugins: plugin_ids.collect(),
        };
        return vec![(jobs::HOST_ID.to_string(), host)];
    }
    plugin_ids.map(|id| (id, Operation::Update)).collect()
}

pub(super) fn update_put_back(state: &AppState, put_back: &[String]) {
    let host_available =
        crate::updates::checks_enabled() && crate::updates::host_update_available();
    for (id, operation) in put_back_plan(plugin_views(state), put_back, host_available) {
        if let Err(message) = jobs::push(&id, operation) {
            log::warn!("[pull-request-builds] could not update {id}: {message}");
        }
    }
}

fn put_back_plan(
    plugins: Vec<PluginView>,
    put_back: &[String],
    host_available: bool,
) -> Vec<PlannedJob> {
    let plugins: Vec<PluginView> = plugins
        .into_iter()
        .filter(|plugin| put_back.contains(&plugin.id))
        .collect();
    let host = host_available && put_back.iter().any(|id| id == HOST_PLUGIN_ID);
    update_all_plan(&plugins, host)
}

pub(super) fn action_ok(message: &str) -> Response {
    Json(CoreActionResponse {
        success: true,
        message: message.to_string(),
    })
    .into_response()
}

pub(super) fn action_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(CoreActionResponse {
            success: false,
            message: message.into(),
        }),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(id: &str, name: &str, current: &str, latest: Option<&str>) -> PluginView {
        PluginView {
            id: id.to_string(),
            name: name.to_string(),
            current: current.to_string(),
            latest: latest.map(str::to_string),
            checked: true,
            dev_linked: false,
            tried: false,
            job: None,
        }
    }

    fn job(state: JobState, reason: Option<&str>) -> Option<UpdateJob> {
        Some(UpdateJob {
            state,
            operation: Operation::Update,
            progress: None,
            reason: reason.map(str::to_string),
            order: 0,
        })
    }

    fn host(current: &str, latest: Option<&str>) -> HostView {
        HostView {
            current: current.to_string(),
            latest: latest.map(str::to_string),
            update_available: is_available(current, latest),
            checked: true,
            dev_build: false,
            tried: false,
            job: None,
            updated_from: None,
        }
    }

    fn view(host: HostView, plugins: Vec<PluginView>) -> UpdatesView {
        UpdatesView {
            checking: false,
            checks_enabled: true,
            last_attempt: None,
            last_success: None,
            check_error: None,
            connection: ConnectionHealth::default(),
            tray_start: SystemTime::UNIX_EPOCH,
            trial: None,
            newer_build: None,
            host,
            plugins,
        }
    }

    fn trial(tray: bool, plugins: &[&str]) -> Trial {
        Trial {
            pull_request: 435,
            head: "eb1f5793b".to_string(),
            tray,
            update_restarts_tray: tray,
            plugins: plugins.iter().map(|id| (*id).to_string()).collect(),
        }
    }

    #[test]
    fn wire_query_names_are_stable() {
        assert_eq!(ATTENTION_QUERY, "attention");
    }

    #[test]
    fn payload_reports_every_field_in_the_wire_shape() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let launcher = plugin("qol-launcher", "Launcher", "1.63.1", Some("1.64.0"));
        let mut state = view(host("3.66.1", Some("3.67.0")), vec![launcher]);
        state.checking = true;
        state.last_attempt = Some(now - Duration::from_secs(5));
        state.last_success = Some(now - Duration::from_secs(10));
        state.connection = ConnectionHealth {
            level: qol_connection_health::Level::Slow,
            cause: Some(qol_connection_health::Cause::Waiting),
            latency_ms: Some(240),
        };
        let payload = build_updates_payload(&state, now);
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({
                "checking": true,
                "checks_enabled": true,
                "last_checked_secs": 5,
                "last_success_secs": 10,
                "check_error": null,
                "connection": {
                    "level": "slow",
                    "cause": "waiting",
                    "latency_ms": 240
                },
                "running": false,
                "host": {
                    "id": "qol-tray",
                    "name": "qol-tray",
                    "current": "3.66.1",
                    "latest": "3.67.0",
                    "state": "available",
                    "progress": null,
                    "error": null,
                    "updated_from": null
                },
                "plugins": [{
                    "id": "qol-launcher",
                    "name": "Launcher",
                    "current": "1.63.1",
                    "latest": "1.64.0",
                    "state": "available",
                    "error": null
                }]
            })
        );
    }

    #[test]
    fn payload_omits_detail_unless_the_row_carries_it() {
        let mut state = view(host("3.66.1", Some("3.67.0")), vec![]);
        state.checks_enabled = false;
        state.host.dev_build = true;
        state.check_error = Some("GitHub returned 500".to_string());
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        assert_eq!(payload.host.state, RowState::DevBuild);
        assert_eq!(payload.host.error, None);
        assert_eq!(payload.host.progress, None);

        state.checks_enabled = true;
        state.host.dev_build = false;
        state.host.job = job(JobState::Failed, Some("The update could not be installed"));
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        assert_eq!(payload.host.state, RowState::Failed);
        assert_eq!(
            payload.host.error.as_deref(),
            Some("The update could not be installed")
        );

        state.host.job = job(JobState::Updating, None);
        state.host.job.as_mut().unwrap().progress = Some(42);
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        assert_eq!(payload.host.state, RowState::Updating);
        assert_eq!(payload.host.progress, Some(42));
        assert!(payload.running);
    }

    #[test]
    fn host_row_state_precedence() {
        let mut state = view(host("3.66.1", Some("3.67.0")), vec![]);
        assert_eq!(host_row_state(&state), RowState::Available);

        state.host.update_available = false;
        assert_eq!(host_row_state(&state), RowState::UpToDate);

        state.host.checked = false;
        assert_eq!(host_row_state(&state), RowState::Unchecked);

        state.host.update_available = true;
        assert_eq!(host_row_state(&state), RowState::Available);

        state.host.job = job(JobState::Failed, Some("No connection to GitHub"));
        assert_eq!(host_row_state(&state), RowState::Failed);

        state.host.job = job(JobState::Updating, None);
        assert_eq!(host_row_state(&state), RowState::Updating);

        state.host.dev_build = true;
        assert_eq!(host_row_state(&state), RowState::DevBuild);

        state.host.tried = true;
        assert_eq!(host_row_state(&state), RowState::Trial);
    }

    #[test]
    fn a_try_marks_what_it_replaced_and_silences_the_attention_dot() {
        let mut tried = plugin("qol-launcher", "Launcher", "1.63.1", Some("1.64.0"));
        tried.tried = true;
        let waiting = plugin("qol-shot", "Shot", "1.0.0", Some("1.1.0"));
        let mut state = view(host("3.66.1", Some("3.67.0")), vec![tried, waiting]);
        state.host.tried = true;
        state.trial = Some(trial(true, &["qol-launcher"]));
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        let wire = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            wire["trial"],
            serde_json::json!({ "pull_request": 435, "head": "eb1f5793b", "tray": true })
        );
        assert_eq!(wire["host"]["state"], "trial");
        assert_eq!(wire["plugins"][0]["state"], "trial");
        assert_eq!(wire["plugins"][1]["state"], "available");
        assert!(!updates_attention(&payload, 0));
        assert_eq!(plugin_update_refusal(RowState::Trial), Some(NO_UPDATE));
    }

    #[test]
    fn a_newer_build_of_the_tried_pull_request_asks_for_attention() {
        let mut state = view(host("3.66.1", None), Vec::new());
        state.trial = Some(trial(false, &["qol-launcher"]));
        state.newer_build = Some("a1b2c3d4e".to_string());
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        let wire = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            wire["trial"],
            serde_json::json!({ "pull_request": 435, "head": "eb1f5793b", "newer": "a1b2c3d4e" })
        );
        assert!(updates_attention(&payload, 0));
    }

    #[test]
    fn a_tried_tray_build_that_no_longer_runs_still_tells_the_page_an_update_restarts_qol() {
        let mut state = view(host("3.66.1", None), Vec::new());
        state.trial = Some(Trial {
            update_restarts_tray: true,
            ..trial(false, &["qol-launcher"])
        });
        state.newer_build = Some("a1b2c3d4e".to_string());
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        let wire = serde_json::to_value(&payload).unwrap();
        assert_eq!(
            wire["trial"],
            serde_json::json!({
                "pull_request": 435,
                "head": "eb1f5793b",
                "tray": true,
                "newer": "a1b2c3d4e"
            })
        );
    }

    #[test]
    fn the_paused_message_names_the_pull_request_and_the_way_out() {
        assert_eq!(
            paused_message(&trial(false, &["qol-launcher"])),
            "Updates are paused while you try pull request #435. qol pr off ends the try."
        );
    }

    #[test]
    fn plugin_row_states_cover_jobs_dev_links_and_versions() {
        let mut released = plugin("qol-launcher", "Launcher", "1.63.1", Some("1.64.0"));
        assert_eq!(plugin_row_state(&released), RowState::Available);

        released.latest = Some("1.63.1".to_string());
        assert_eq!(plugin_row_state(&released), RowState::UpToDate);

        released.checked = false;
        assert_eq!(plugin_row_state(&released), RowState::Unchecked);

        released.latest = Some("1.64.0".to_string());
        assert_eq!(plugin_row_state(&released), RowState::Available);

        released.dev_linked = true;
        assert_eq!(plugin_row_state(&released), RowState::DevLinked);

        released.job = job(JobState::Queued, None);
        assert_eq!(plugin_row_state(&released), RowState::Queued);
        released.job = job(JobState::Updating, None);
        assert_eq!(plugin_row_state(&released), RowState::Updating);
        released.job = job(JobState::Failed, Some("No connection to GitHub"));
        assert_eq!(plugin_row_state(&released), RowState::Failed);
    }

    #[test]
    fn a_removing_plugin_shows_on_the_updates_page_with_no_job() {
        let removing = job(JobState::Removing, None);
        assert_eq!(update_job(removing.as_ref()), None);
        for state in [JobState::Queued, JobState::Updating, JobState::Failed] {
            let kept = job(state, None);
            assert_eq!(update_job(kept.as_ref()), kept, "state: {state:?}");
        }
        assert_eq!(update_job(None), None);
    }

    #[test]
    fn payload_sorts_plugins_by_name_case_insensitively_and_marks_running() {
        let mut alpha = plugin("plugin-alpha", "Alpha", "1.0.0", None);
        alpha.job = job(JobState::Queued, None);
        let mut beta = plugin("plugin-beta", "beta", "1.0.0", None);
        beta.job = job(JobState::Failed, Some("No connection to GitHub"));
        let zed = plugin("plugin-zed", "Zed", "1.0.0", None);
        let state = view(host("3.66.1", None), vec![zed, beta, alpha]);
        let payload = build_updates_payload(&state, SystemTime::UNIX_EPOCH);
        let ids: Vec<&str> = payload.plugins.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["plugin-alpha", "plugin-beta", "plugin-zed"]);
        assert_eq!(payload.plugins[0].state, RowState::Queued);
        assert_eq!(payload.plugins[1].state, RowState::Failed);
        assert_eq!(
            payload.plugins[1].error.as_deref(),
            Some("No connection to GitHub")
        );
        assert_eq!(payload.plugins[2].state, RowState::UpToDate);
        assert!(payload.running);
    }

    #[test]
    fn rows_claim_up_to_date_only_after_the_latest_check_succeeded() {
        let health = |failed, fetched_at, fetched_this_run| CatalogHealth {
            checking: false,
            failed,
            fetched_at,
            fetched_this_run,
        };
        assert!(health(false, Some(1), true).checked());
        assert!(!health(false, Some(1), false).checked());
        assert!(!health(true, Some(1), true).checked());
        assert!(!health(false, None, true).checked());
        assert!(!health(true, None, false).checked());
    }

    #[test]
    fn only_a_plugin_list_fetched_since_the_tray_started_counts_as_checked() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_700);
        assert!(fetched_since(1_000, start));
        assert!(fetched_since(19_000, start));
        assert!(!fetched_since(999, start));
    }

    #[test]
    fn the_last_good_check_is_the_older_of_the_two_sources() {
        let at = |secs| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(last_good_check(at(500), Some(300)), at(300));
        assert_eq!(last_good_check(at(200), Some(300)), at(200));
        assert_eq!(last_good_check(None, Some(300)), None);
        assert_eq!(last_good_check(at(500), None), None);
    }

    #[test]
    fn a_failed_plugin_list_shows_when_the_host_check_has_no_error() {
        assert_eq!(
            check_error(Some("No connection to GitHub".to_string()), true).as_deref(),
            Some("No connection to GitHub")
        );
        assert_eq!(
            check_error(None, true).as_deref(),
            Some("Couldn't load the plugin list")
        );
        assert_eq!(check_error(None, false), None);
    }

    #[test]
    fn a_plugin_updates_only_when_its_row_offers_it() {
        let cases = [
            (RowState::Available, None),
            (RowState::Failed, None),
            (RowState::Queued, None),
            (RowState::Updating, None),
            (RowState::UpToDate, Some("No update is available")),
            (RowState::Unchecked, Some("No update is available")),
            (RowState::DevBuild, Some("No update is available")),
            (RowState::Trial, Some("No update is available")),
            (
                RowState::DevLinked,
                Some("A dev-linked plugin can't be updated here"),
            ),
        ];
        for (state, expected) in cases {
            assert_eq!(plugin_update_refusal(state), expected, "state: {state:?}");
        }
    }

    #[test]
    fn stop_names_a_running_update_it_cannot_cancel() {
        let cases = [
            (2, true, Ok("Stopping after the current update")),
            (1, false, Ok("Stopping after the current update")),
            (0, true, Err("The current update can't be stopped")),
            (0, false, Err("Nothing to stop")),
        ];
        for (stopped, busy, expected) in cases {
            assert_eq!(
                stop_outcome(stopped, busy),
                expected,
                "stopped={stopped} busy={busy}"
            );
        }
    }

    #[test]
    fn action_bodies_parse_or_refuse_in_json() {
        assert!(action_request(b"").is_ok_and(|request| request.id.is_none()));
        assert!(action_request(br#"{"id":"qol-launcher"}"#)
            .is_ok_and(|request| request.id.as_deref() == Some("qol-launcher")));
        assert_eq!(
            action_request(b"{nope").err(),
            Some((StatusCode::BAD_REQUEST, "Invalid JSON"))
        );
        let large = vec![b' '; MAX_CONFIG_SIZE + 1];
        assert_eq!(
            action_request(&large).err(),
            Some((StatusCode::PAYLOAD_TOO_LARGE, "Request too large"))
        );
    }

    #[test]
    fn secs_since_is_zero_for_future_moments_and_none_without_a_moment() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert_eq!(secs_since(now, None), None);
        assert_eq!(secs_since(now, Some(now)), Some(0));
        assert_eq!(
            secs_since(now, Some(now - Duration::from_secs(30))),
            Some(30)
        );
        assert_eq!(
            secs_since(now, Some(now + Duration::from_secs(30))),
            Some(0)
        );
    }

    #[test]
    fn availability_requires_a_newer_known_latest() {
        let cases = [
            ("1.0.0", Some("1.0.1"), true),
            ("1.2.2", Some("1.2.4-rc.1"), true),
            ("1.0.0", Some("1.0.0"), false),
            ("1.0.0", None, false),
            ("unknown", Some("1.0.1"), false),
        ];
        for (current, latest, expected) in cases {
            assert_eq!(
                is_available(current, latest),
                expected,
                "current={current} latest={latest:?}"
            );
        }
    }

    #[test]
    fn attention_rule_table() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let day = 24 * 60 * 60;
        type Case = (&'static str, bool, bool, bool, Option<u64>, u64, bool);
        let cases: &[Case] = &[
            ("host update available", true, false, true, Some(1), 1, true),
            ("plugin update failed", false, true, true, Some(1), 1, true),
            ("nothing to show", false, false, true, Some(1), 1, false),
            (
                "success under a day ago",
                false,
                false,
                true,
                Some(day - 1),
                day * 5,
                false,
            ),
            (
                "success over a day ago",
                false,
                false,
                true,
                Some(day + 1),
                day + 1,
                true,
            ),
            (
                "success over a day ago but the tray just started",
                false,
                false,
                true,
                Some(day + 1),
                1,
                false,
            ),
            (
                "no success since the tray started over a day ago",
                false,
                false,
                true,
                None,
                day + 1,
                true,
            ),
            (
                "no success and the tray just started",
                false,
                false,
                true,
                None,
                1,
                false,
            ),
            (
                "checks disabled never raises on age",
                false,
                false,
                false,
                None,
                day * 5,
                false,
            ),
        ];
        for (
            name,
            host_available,
            plugin_failed,
            checks_enabled,
            last_success_secs,
            tray_started_secs,
            expected,
        ) in cases
        {
            let mut state = view(
                host("3.66.1", host_available.then_some("3.67.0")),
                if *plugin_failed {
                    let mut failed = plugin("plugin-a", "A", "1.0.0", None);
                    failed.job = job(JobState::Failed, Some("No connection to GitHub"));
                    vec![failed]
                } else {
                    Vec::new()
                },
            );
            state.checks_enabled = *checks_enabled;
            state.last_success = last_success_secs.map(|secs| now - Duration::from_secs(secs));
            let payload = build_updates_payload(&state, now);
            assert_eq!(
                updates_attention(&payload, *tray_started_secs),
                *expected,
                "case: {name}"
            );
        }
    }

    #[test]
    fn attention_payload_keys_the_core_updates_source() {
        let body = serde_json::to_value(AttentionPayload { core_updates: true }).unwrap();
        assert_eq!(body, serde_json::json!({ "__core-updates": true }));
    }

    #[test]
    fn update_target_validation_table() {
        let cases: &[(Option<&str>, Result<UpdateTarget, StatusCode>)] = &[
            (None, Err(StatusCode::BAD_REQUEST)),
            (Some(""), Err(StatusCode::BAD_REQUEST)),
            (Some("   "), Err(StatusCode::BAD_REQUEST)),
            (Some("../bad"), Err(StatusCode::BAD_REQUEST)),
            (Some("bad/path"), Err(StatusCode::BAD_REQUEST)),
            (
                Some("qol-launcher"),
                Ok(UpdateTarget::Plugin("qol-launcher".to_string())),
            ),
            (Some("qol-tray"), Ok(UpdateTarget::Host)),
        ];
        for (input, expected) in cases {
            let actual = update_target(*input).map_err(|(status, _)| status);
            assert_eq!(&actual, expected, "input: {input:?}");
        }
    }

    #[test]
    fn host_update_refusal_table() {
        let cases = [
            (
                false,
                false,
                true,
                true,
                Some("Development builds update through Recompile"),
            ),
            (true, true, true, true, Some("An update is already running")),
            (
                true,
                true,
                false,
                false,
                Some("An update is already running"),
            ),
            (true, false, false, true, Some("qol-tray is up to date")),
            (true, false, false, false, Some("No update is available")),
            (true, false, true, false, None),
            (true, false, true, true, None),
        ];
        for (checks_enabled, running, available, checked, expected) in cases {
            assert_eq!(
                host_update_refusal(checks_enabled, running, available, checked),
                expected,
                "checks_enabled={checks_enabled} running={running} available={available} checked={checked}"
            );
        }
    }

    #[test]
    fn update_all_refusal_table() {
        let plan = [("plugin-a".to_string(), Operation::Update)];
        let empty: [PlannedJob; 0] = [];
        let cases: &[(bool, &[PlannedJob], Option<&str>)] = &[
            (true, plan.as_slice(), Some("An update is already running")),
            (false, &empty, Some("Nothing to update")),
            (false, plan.as_slice(), None),
        ];
        for (running, plan, expected) in cases {
            assert_eq!(update_all_refusal(*running, plan), *expected);
        }
    }

    #[test]
    fn what_a_try_put_back_is_updated_and_nothing_else() {
        let plugins = || {
            vec![
                plugin("qol-alt-tab", "Alt Tab", "1.0.0", Some("1.1.0")),
                plugin("qol-launcher", "Launcher", "1.0.0", Some("1.0.0")),
                plugin("qol-lights", "Lights", "1.0.0", Some("1.1.0")),
            ]
        };
        let put_back = ["qol-alt-tab".to_string(), "qol-launcher".to_string()];
        assert_eq!(
            put_back_plan(plugins(), &put_back, true),
            vec![("qol-alt-tab".to_string(), Operation::Update)]
        );
        let with_tray = ["qol-alt-tab".to_string(), HOST_PLUGIN_ID.to_string()];
        assert_eq!(
            put_back_plan(plugins(), &with_tray, true),
            vec![(
                HOST_PLUGIN_ID.to_string(),
                Operation::Host {
                    confirm_after_restart: true,
                    update_plugins: vec!["qol-alt-tab".to_string()],
                }
            )]
        );
        assert_eq!(
            put_back_plan(plugins(), &with_tray, false),
            vec![("qol-alt-tab".to_string(), Operation::Update)]
        );
    }

    #[test]
    fn update_all_plan_orders_plugins_by_name_and_carries_them_across_the_host_restart() {
        let mut failed = plugin("qol-alt-tab", "Alt Tab", "1.0.0", None);
        failed.job = job(JobState::Failed, Some("No connection to GitHub"));
        let launcher = plugin("qol-launcher", "Launcher", "1.0.0", Some("1.1.0"));
        let gamma = plugin("plugin-gamma", "Gamma", "1.0.0", Some("1.0.0"));
        let zed = plugin("plugin-zed", "Zed", "1.0.0", Some("2.0.0"));
        let mut linked = plugin("plugin-linked", "Linked", "1.0.0", None);
        linked.dev_linked = true;
        let plugins = vec![zed, gamma, linked, failed, launcher];

        let ordered = ["qol-alt-tab", "qol-launcher", "plugin-zed"].map(str::to_string);
        assert_eq!(
            update_all_plan(&plugins, true),
            vec![(
                "qol-tray".to_string(),
                Operation::Host {
                    confirm_after_restart: true,
                    update_plugins: ordered.to_vec(),
                }
            )]
        );
        assert_eq!(
            update_all_plan(&plugins, false),
            ordered.map(|id| (id, Operation::Update)).to_vec()
        );
        assert_eq!(update_all_plan(&[], false), Vec::new());
        assert_eq!(
            update_all_plan(&[], true),
            vec![("qol-tray".to_string(), HOST_UPDATE)]
        );
    }

    #[test]
    fn action_response_serializes_success_and_message() {
        let body = serde_json::to_value(CoreActionResponse {
            success: true,
            message: "Update started".to_string(),
        })
        .unwrap();
        assert_eq!(
            body,
            serde_json::json!({"success": true, "message": "Update started"})
        );
    }
}
