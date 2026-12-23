use std::collections::BTreeSet;

use qol_config::text::plural;
use qol_connection_health::ConnectionHealth;
use serde::Deserialize;

use super::pull_request_build::{self, Job};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TargetState {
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

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct Trial {
    pub(super) pull_request: u64,
    #[serde(default)]
    pub(super) head: String,
    #[serde(default)]
    pub(super) tray: bool,
    #[serde(default)]
    pub(super) newer: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct UpdateTarget {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) current: String,
    #[serde(default)]
    pub(super) latest: Option<String>,
    pub(super) state: TargetState,
    #[serde(default)]
    pub(super) progress: Option<f64>,
    #[serde(default)]
    pub(super) error: Option<String>,
    #[serde(default)]
    pub(super) updated_from: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct UpdatesSnapshot {
    pub(super) checking: bool,
    pub(super) checks_enabled: bool,
    #[serde(default)]
    pub(super) last_checked_secs: Option<u64>,
    #[serde(default)]
    pub(super) last_success_secs: Option<u64>,
    #[serde(default)]
    pub(super) check_error: Option<String>,
    #[serde(default)]
    pub(super) connection: ConnectionHealth,
    pub(super) running: bool,
    #[serde(default)]
    pub(super) trial: Option<Trial>,
    #[serde(default)]
    pub(super) can_try_pull_requests: bool,
    #[serde(default)]
    pub(super) pull_request_build: Option<Job>,
    pub(super) host: UpdateTarget,
    #[serde(default)]
    pub(super) plugins: Vec<UpdateTarget>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ValueTone {
    Normal,
    Muted,
    Attention,
    Danger,
    Success,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    Check,
    Update(String),
    UpdateAll,
    StopUpdates,
    TryPullRequest(u64),
    TryWithTray(u64),
    EndTry,
    KeepTray,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SummaryDot {
    Danger,
    Warning,
    Success,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) dot: Option<SummaryDot>,
    pub(super) busy: bool,
    pub(super) label: String,
    pub(super) description: String,
    pub(super) action: Option<RowAction>,
    pub(super) action_label: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TargetRow {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) value: String,
    pub(super) tone: ValueTone,
    pub(super) description: Option<String>,
    pub(super) action: Option<RowAction>,
    pub(super) action_label: Option<&'static str>,
    pub(super) attention: bool,
    pub(super) spinner: bool,
}

impl Summary {
    pub(super) fn dimmed(&self) -> bool {
        self.action.is_none() && self.action_label.is_some()
    }
}

impl TargetRow {
    pub(super) fn dimmed(&self) -> bool {
        self.action.is_none() && self.action_label.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PluginsRow {
    pub(super) description: String,
    pub(super) value: String,
    pub(super) tone: ValueTone,
    pub(super) attention: bool,
    pub(super) spinner: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PageModel {
    pub(super) summary: Summary,
    pub(super) check: TargetRow,
    pub(super) host: TargetRow,
    pub(super) plugins: PluginsRow,
}

pub(super) fn page(snapshot: &UpdatesSnapshot) -> PageModel {
    PageModel {
        summary: summary(snapshot),
        check: check_row(snapshot),
        host: host_row(&snapshot.host, snapshot.trial.as_ref()),
        plugins: plugins_row(snapshot),
    }
}

pub(super) fn plugins_row(snapshot: &UpdatesSnapshot) -> PluginsRow {
    let plugins = &snapshot.plugins;
    let count = |wanted: &[TargetState]| {
        plugins
            .iter()
            .filter(|plugin| wanted.contains(&plugin.state))
            .count()
    };
    let description = if plugins.is_empty() {
        "No plugins installed".to_string()
    } else {
        plural(plugins.len(), "plugin", "plugins")
    };
    let row = |value: String, tone: ValueTone, attention: bool, spinner: bool| PluginsRow {
        description: description.clone(),
        value,
        tone,
        attention,
        spinner,
    };
    let failed = count(&[TargetState::Failed]);
    if failed > 0 {
        return row(format!("{failed} failed"), ValueTone::Danger, true, false);
    }
    if count(&[TargetState::Updating, TargetState::Queued]) > 0 {
        return row("Updating".to_string(), ValueTone::Muted, false, true);
    }
    let available = count(&[TargetState::Available]);
    if available > 0 {
        let text = plural(available, "update", "updates");
        return if snapshot.trial.is_none() {
            row(text, ValueTone::Attention, true, false)
        } else {
            row(text, ValueTone::Muted, false, false)
        };
    }
    if count(&[TargetState::Trial]) > 0 {
        let text = snapshot.trial.as_ref().map_or_else(
            || "Pull request build".to_string(),
            |trial| format!("PR #{}", trial.pull_request),
        );
        return row(text, ValueTone::Normal, false, false);
    }
    if count(&[TargetState::Unchecked]) > 0 {
        return row("Not checked".to_string(), ValueTone::Muted, false, false);
    }
    row("Up to date".to_string(), ValueTone::Muted, false, false)
}

pub(super) fn plugin_card_rows(
    snapshot: &UpdatesSnapshot,
    visited: &BTreeSet<String>,
) -> Vec<TargetRow> {
    let trial = snapshot.trial.as_ref();
    let mut rows = snapshot
        .plugins
        .iter()
        .map(|plugin| match plugin.state {
            TargetState::Trial => trial_row(plugin.id.clone(), plugin.name.clone(), trial),
            TargetState::UpToDate if visited.contains(&plugin.id) => {
                finished_row(plugin, &plugin.current)
            }
            TargetState::UpToDate => resting_row(plugin, None),
            TargetState::Unchecked => resting_row(plugin, Some("Not checked yet")),
            TargetState::DevLinked => resting_row(plugin, Some("Linked to a worktree")),
            TargetState::DevBuild => resting_row(plugin, Some("Development build")),
            _ => paused(active_row(plugin), trial),
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.name.to_lowercase());
    rows
}

fn resting_row(plugin: &UpdateTarget, description: Option<&str>) -> TargetRow {
    TargetRow {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        value: plugin.current.clone(),
        tone: ValueTone::Muted,
        description: description.map(str::to_string),
        action: None,
        action_label: None,
        attention: false,
        spinner: false,
    }
}

fn active_row(plugin: &UpdateTarget) -> TargetRow {
    let mut row = TargetRow {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        value: String::new(),
        tone: ValueTone::Normal,
        description: None,
        action: None,
        action_label: None,
        attention: false,
        spinner: false,
    };
    match plugin.state {
        TargetState::Available => {
            row.value = version_jump(&plugin.current, plugin.latest.as_deref());
            row.tone = ValueTone::Attention;
            row.action = Some(RowAction::Update(plugin.id.clone()));
            row.action_label = Some("Update");
            row.attention = true;
        }
        TargetState::Queued => {
            row.value = "Waiting".to_string();
            row.tone = ValueTone::Muted;
        }
        TargetState::Updating => {
            row.value = "Updating".to_string();
            row.tone = ValueTone::Muted;
            row.spinner = true;
        }
        TargetState::Failed => {
            row.value = "Update failed".to_string();
            row.tone = ValueTone::Danger;
            row.description = plugin.error.clone();
            row.action = Some(RowAction::Update(plugin.id.clone()));
            row.action_label = Some("Retry");
            row.attention = true;
        }
        _ => {}
    }
    row
}

fn trial_row(id: String, name: String, trial: Option<&Trial>) -> TargetRow {
    TargetRow {
        id,
        name,
        value: trial.map_or_else(
            || "Pull request build".to_string(),
            |trial| format!("PR #{}", trial.pull_request),
        ),
        tone: ValueTone::Normal,
        description: trial
            .filter(|trial| !trial.head.is_empty())
            .map(|trial| format!("Built from {}", trial.head)),
        action: None,
        action_label: None,
        attention: false,
        spinner: false,
    }
}

fn paused(mut row: TargetRow, trial: Option<&Trial>) -> TargetRow {
    if trial.is_none() || row.action.is_none() {
        return row;
    }
    row.action = None;
    row.action_label = None;
    row.attention = false;
    row.tone = ValueTone::Muted;
    row.description = Some(PAUSED_UNTIL.to_string());
    row
}

const PAUSED_UNTIL: &str = "Waits until the try ends";

fn finished_row(plugin: &UpdateTarget, version: &str) -> TargetRow {
    TargetRow {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        value: format!("Updated to {version}"),
        tone: ValueTone::Success,
        description: None,
        action: None,
        action_label: None,
        attention: false,
        spinner: false,
    }
}

pub(super) fn host_row(host: &UpdateTarget, trial: Option<&Trial>) -> TargetRow {
    if host.state == TargetState::Trial {
        return trial_row(host.id.clone(), "Version".to_string(), trial);
    }
    paused(version_row(host), trial)
}

fn version_row(host: &UpdateTarget) -> TargetRow {
    let mut row = TargetRow {
        id: host.id.clone(),
        name: "Version".to_string(),
        value: host.current.clone(),
        tone: ValueTone::Normal,
        description: None,
        action: None,
        action_label: None,
        attention: false,
        spinner: false,
    };
    match host.state {
        TargetState::Available => {
            row.value = version_jump(&host.current, host.latest.as_deref());
            row.tone = ValueTone::Attention;
            row.description = Some("Restarts qol to finish".to_string());
            row.action = Some(RowAction::Update(host.id.clone()));
            row.action_label = Some("Update");
            row.attention = true;
        }
        TargetState::Queued => {
            row.value = "Waiting".to_string();
            row.tone = ValueTone::Muted;
            row.description = Some("Waits for the plugins, then restarts qol".to_string());
        }
        TargetState::Updating => {
            row.value = download_value(host.progress);
            row.tone = ValueTone::Muted;
            row.description = Some("Restarts qol to finish".to_string());
            row.spinner = true;
        }
        TargetState::Failed => {
            row.value = "Update failed".to_string();
            row.tone = ValueTone::Danger;
            row.description = host.error.clone();
            row.action = Some(RowAction::Update(host.id.clone()));
            row.action_label = Some("Retry");
            row.attention = true;
        }
        TargetState::DevBuild => {
            row.value = "Development build".to_string();
            row.tone = ValueTone::Muted;
            row.description = Some("Updates come from Recompile".to_string());
        }
        TargetState::Unchecked => {
            row.description = Some("Not checked for updates".to_string());
        }
        TargetState::UpToDate | TargetState::DevLinked | TargetState::Trial => {
            row.description = host
                .updated_from
                .as_ref()
                .map(|from| format!("Updated from {from}"));
        }
    }
    row
}

pub(super) fn summary(snapshot: &UpdatesSnapshot) -> Summary {
    if job_running(snapshot) {
        let host_updating = matches!(
            snapshot.host.state,
            TargetState::Queued | TargetState::Updating
        );
        let description = if host_updating {
            "qol restarts when the download is done".to_string()
        } else {
            pending_names(snapshot, &[TargetState::Queued, TargetState::Updating])
        };
        let plugins_queued = snapshot
            .plugins
            .iter()
            .any(|plugin| plugin.state == TargetState::Queued);
        return Summary {
            dot: None,
            busy: true,
            label: if host_updating {
                "Updating qol-tray"
            } else {
                "Updating plugins"
            }
            .to_string(),
            description,
            action: plugins_queued.then_some(RowAction::StopUpdates),
            action_label: Some("Stop"),
        };
    }
    if let Some(summary) = pull_request_build::busy_summary(snapshot) {
        return summary;
    }
    if let Some(summary) = snapshot
        .trial
        .as_ref()
        .and_then(pull_request_build::newer_summary)
    {
        return summary;
    }
    if let Some(trial) = &snapshot.trial {
        return Summary {
            dot: None,
            busy: false,
            label: "Updates paused".to_string(),
            description: format!(
                "Trying pull request #{} until {}.",
                trial.pull_request,
                pull_request_build::ends_try(snapshot)
            ),
            action: check_action(snapshot),
            action_label: Some(check_label(snapshot)),
        };
    }
    let failed = pending_names(snapshot, &[TargetState::Failed]);
    let available = pending_names(snapshot, &[TargetState::Available]);
    let failed_count = pending_count(snapshot, TargetState::Failed);
    let available_count = pending_count(snapshot, TargetState::Available);
    if failed_count + available_count > 0 {
        let (label, names, dot) = match (failed_count, available_count) {
            (0, count) => (
                plural(count, "update waiting", "updates waiting"),
                available,
                SummaryDot::Warning,
            ),
            (count, 0) => (
                plural(count, "update failed", "updates failed"),
                failed,
                SummaryDot::Danger,
            ),
            (count, _) => (
                plural(count, "update failed", "updates failed"),
                format!("{failed} failed, {available} waiting"),
                SummaryDot::Danger,
            ),
        };
        let verb = if available_count > 0 {
            "Update all"
        } else {
            "Retry all"
        };
        return Summary {
            dot: Some(dot),
            busy: false,
            label,
            description: format!("{names}."),
            action: Some(RowAction::UpdateAll),
            action_label: Some(verb),
        };
    }
    let checked = checked_subject(snapshot);
    if snapshot.checking {
        return Summary {
            dot: None,
            busy: true,
            label: "Checking for updates".to_string(),
            description: format!("{checked}."),
            action: check_action(snapshot),
            action_label: Some(check_label(snapshot)),
        };
    }
    if let Some(error) = &snapshot.check_error {
        return Summary {
            dot: Some(SummaryDot::Warning),
            busy: false,
            label: "Couldn't check for updates".to_string(),
            description: format!("{error}."),
            action: check_action(snapshot),
            action_label: Some(check_label(snapshot)),
        };
    }
    let unchecked = unchecked_names(snapshot);
    if !unchecked.is_empty() {
        return Summary {
            dot: Some(SummaryDot::Warning),
            busy: false,
            label: "Not checked yet".to_string(),
            description: format!("{unchecked}."),
            action: check_action(snapshot),
            action_label: Some(check_label(snapshot)),
        };
    }
    let label = if snapshot.checks_enabled {
        "Everything is up to date"
    } else {
        "Plugins are up to date"
    };
    Summary {
        dot: Some(SummaryDot::Success),
        busy: false,
        label: label.to_string(),
        description: format!("{checked}."),
        action: check_action(snapshot),
        action_label: Some(check_label(snapshot)),
    }
}

fn check_row(snapshot: &UpdatesSnapshot) -> TargetRow {
    if let Some(trial) = snapshot
        .trial
        .as_ref()
        .filter(|_| snapshot.can_try_pull_requests)
    {
        let action = check_action(snapshot);
        return TargetRow {
            id: CHECK_ROW_ID.to_string(),
            name: "Checks".to_string(),
            value: if snapshot.checking {
                "Checking".to_string()
            } else {
                format!("#{} only", trial.pull_request)
            },
            tone: ValueTone::Muted,
            description: Some(pull_request_build::NEWER_CHECKS.to_string()),
            action_label: Some("Check now"),
            action,
            attention: false,
            spinner: snapshot.checking,
        };
    }
    if snapshot.trial.is_some() {
        return TargetRow {
            id: CHECK_ROW_ID.to_string(),
            name: "Checks".to_string(),
            value: "Paused".to_string(),
            tone: ValueTone::Muted,
            description: Some(pull_request_build::checks_resume(snapshot).to_string()),
            action: None,
            action_label: Some("Check now"),
            attention: false,
            spinner: false,
        };
    }
    let failed = snapshot.check_error.is_some() && !snapshot.checking;
    let value = match (snapshot.checking, snapshot.last_checked_secs) {
        (true, _) => "Checking".to_string(),
        (false, Some(secs)) => format!("{} ago", long_age(secs)),
        (false, None) => "Never".to_string(),
    };
    let description = if failed {
        snapshot
            .last_success_secs
            .map(|secs| format!("Last good check {} ago", long_age(secs)))
    } else if snapshot.checks_enabled {
        Some("qol checks by itself every 5 hours".to_string())
    } else {
        None
    };
    let action = check_action(snapshot);
    TargetRow {
        id: CHECK_ROW_ID.to_string(),
        name: "Last checked".to_string(),
        tone: if snapshot.checking || snapshot.last_checked_secs.is_none() {
            ValueTone::Muted
        } else {
            ValueTone::Normal
        },
        value,
        description,
        action_label: action.as_ref().map(|_| check_label(snapshot)),
        action,
        attention: false,
        spinner: snapshot.checking,
    }
}

const CHECK_ROW_ID: &str = "last-checked";

fn checked_subject(snapshot: &UpdatesSnapshot) -> String {
    let plugins = plural(snapshot.plugins.len(), "plugin", "plugins");
    if snapshot.checks_enabled {
        format!("qol-tray {} and {plugins}", snapshot.host.current)
    } else {
        plugins
    }
}

fn check_action(snapshot: &UpdatesSnapshot) -> Option<RowAction> {
    can_check(snapshot).then_some(RowAction::Check)
}

fn check_label(snapshot: &UpdatesSnapshot) -> &'static str {
    if snapshot.check_error.is_some() {
        "Try again"
    } else {
        "Check now"
    }
}

fn unchecked_names(snapshot: &UpdatesSnapshot) -> String {
    let plugins = snapshot
        .plugins
        .iter()
        .filter(|plugin| plugin.state == TargetState::Unchecked)
        .count();
    let mut names = Vec::new();
    if snapshot.host.state == TargetState::Unchecked {
        names.push(snapshot.host.name.clone());
    }
    if plugins > 0 {
        names.push(plural(plugins, "plugin", "plugins"));
    }
    join_names(&names)
}

pub(in super::super) fn long_age(secs: u64) -> String {
    if secs < 60 {
        "less than a minute".to_string()
    } else if secs < 3600 {
        let minutes = secs / 60;
        plural(minutes as usize, "minute", "minutes")
    } else if secs < 2 * 86_400 {
        let hours = secs / 3600;
        plural(hours as usize, "hour", "hours")
    } else {
        plural((secs / 86_400) as usize, "day", "days")
    }
}

pub(super) fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [single] => single.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

fn pending_names(snapshot: &UpdatesSnapshot, states: &[TargetState]) -> String {
    let mut names = snapshot
        .plugins
        .iter()
        .filter(|plugin| states.contains(&plugin.state))
        .map(|plugin| plugin.name.clone())
        .collect::<Vec<_>>();
    names.sort_by_key(|name| name.to_lowercase());
    if states.contains(&snapshot.host.state) {
        names.insert(0, snapshot.host.name.clone());
    }
    join_names(&names)
}

fn pending_count(snapshot: &UpdatesSnapshot, state: TargetState) -> usize {
    usize::from(snapshot.host.state == state)
        + snapshot
            .plugins
            .iter()
            .filter(|plugin| plugin.state == state)
            .count()
}

pub(super) fn can_check(snapshot: &UpdatesSnapshot) -> bool {
    (snapshot.trial.is_none() || snapshot.can_try_pull_requests)
        && !snapshot.checking
        && !job_running(snapshot)
}

fn job_running(snapshot: &UpdatesSnapshot) -> bool {
    snapshot.running
        || matches!(
            snapshot.host.state,
            TargetState::Queued | TargetState::Updating
        )
        || snapshot
            .plugins
            .iter()
            .any(|plugin| matches!(plugin.state, TargetState::Queued | TargetState::Updating))
}

fn version_jump(current: &str, latest: Option<&str>) -> String {
    match latest {
        Some(latest) => format!("{current} \u{2192} {latest}"),
        None => current.to_string(),
    }
}

pub(super) fn download_value(progress: Option<f64>) -> String {
    let percent = progress.unwrap_or(0.0).clamp(0.0, 100.0).round() as i64;
    format!("Downloading {percent}%")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{
        can_check, check_row, host_row, join_names, long_age, page, plugin_card_rows, plugins_row,
        summary, RowAction, SummaryDot, TargetState, Trial, UpdateTarget, UpdatesSnapshot,
        ValueTone,
    };

    #[test]
    fn the_snapshot_carries_the_tray_connection_health() {
        let host =
            r#""host":{"id":"qol-tray","name":"qol-tray","current":"1.0.0","state":"up_to_date"}"#;
        let older: UpdatesSnapshot = serde_json::from_str(&format!(
            r#"{{"checking":true,"checks_enabled":true,"running":false,{host}}}"#
        ))
        .unwrap();
        assert_eq!(
            older.connection.level,
            qol_connection_health::Level::Unknown
        );
        let slow: UpdatesSnapshot = serde_json::from_str(&format!(
            r#"{{"checking":true,"checks_enabled":true,"running":false,"connection":{{"level":"slow","cause":"waiting"}},{host}}}"#
        ))
        .unwrap();
        assert_eq!(slow.connection.level, qol_connection_health::Level::Slow);
        assert_eq!(
            slow.connection.cause,
            Some(qol_connection_health::Cause::Waiting)
        );
    }

    #[test]
    fn the_snapshot_carries_the_pull_request_build_gate() {
        use super::super::pull_request_build::Job;
        let host =
            r#""host":{"id":"qol-tray","name":"qol-tray","current":"1.0.0","state":"up_to_date"}"#;
        let off: UpdatesSnapshot = serde_json::from_str(&format!(
            r#"{{"checking":false,"checks_enabled":true,"running":false,{host}}}"#
        ))
        .unwrap();
        assert!(!off.can_try_pull_requests);
        assert_eq!(off.pull_request_build, None);
        let on: UpdatesSnapshot = serde_json::from_str(&format!(
            r#"{{"checking":false,"checks_enabled":true,"running":false,"can_try_pull_requests":true,"pull_request_build":{{"state":"getting","number":621}},{host}}}"#
        ))
        .unwrap();
        assert!(on.can_try_pull_requests);
        assert_eq!(
            on.pull_request_build,
            Some(Job::Getting {
                number: 621,
                percent: None
            })
        );
    }

    fn target(id: &str, name: &str, state: TargetState) -> UpdateTarget {
        UpdateTarget {
            id: id.to_string(),
            name: name.to_string(),
            current: "1.0.0".to_string(),
            latest: Some("1.1.0".to_string()),
            state,
            progress: None,
            error: None,
            updated_from: None,
        }
    }

    fn snapshot(host: UpdateTarget, plugins: Vec<UpdateTarget>) -> UpdatesSnapshot {
        UpdatesSnapshot {
            checking: false,
            checks_enabled: true,
            last_checked_secs: Some(120),
            last_success_secs: Some(120),
            check_error: None,
            connection: Default::default(),
            running: false,
            trial: None,
            can_try_pull_requests: false,
            pull_request_build: None,
            host,
            plugins,
        }
    }

    fn trying() -> Trial {
        Trial {
            pull_request: 435,
            head: "eb1f5793b".to_string(),
            tray: false,
            newer: None,
        }
    }

    #[test]
    fn a_newer_build_of_the_tried_pull_request_reads_as_an_update() {
        let mut during = snapshot(
            target("qol-tray", "qol-tray", TargetState::Trial),
            vec![target("launcher", "Launcher", TargetState::Trial)],
        );
        during.can_try_pull_requests = true;
        let cases = [
            (false, None, None, "Updates paused"),
            (
                false,
                Some("a1b2c3d4e"),
                Some(RowAction::TryPullRequest(435)),
                "New build of #435",
            ),
            (
                true,
                Some("a1b2c3d4e"),
                Some(RowAction::TryWithTray(435)),
                "New build of #435",
            ),
        ];
        for (tray, newer, update, label) in cases {
            during.trial = Some(Trial {
                tray,
                newer: newer.map(str::to_string),
                ..trying()
            });
            let status = summary(&during);
            assert_eq!(status.label, label, "tray={tray} newer={newer:?}");
            if update.is_some() {
                assert_eq!(status.action, update, "tray={tray}");
                assert_eq!(status.action_label, Some("Update"));
                assert_eq!(status.dot, Some(SummaryDot::Warning));
            } else {
                assert_eq!(status.action, Some(RowAction::Check));
            }
        }

        let check = check_row(&during);
        assert_eq!(check.value, "#435 only");
        assert_eq!(check.action, Some(RowAction::Check));
        assert!(can_check(&during));
    }

    #[test]
    fn a_try_pauses_checks_and_updates_and_names_the_pull_request() {
        let mut during = snapshot(
            target("qol-tray", "qol-tray", TargetState::Trial),
            vec![
                target("launcher", "Launcher", TargetState::Trial),
                target("shot", "Shot", TargetState::Available),
                target("lights", "Lights", TargetState::UpToDate),
            ],
        );
        during.trial = Some(trying());

        let status = summary(&during);
        assert_eq!(status.label, "Updates paused");
        assert_eq!(
            status.description,
            "Trying pull request #435 until qol pr off."
        );
        assert_eq!(status.action, None);
        assert!(status.dimmed());
        assert_eq!(status.dot, None);

        let check = check_row(&during);
        assert_eq!(check.name, "Checks");
        assert_eq!(check.value, "Paused");
        assert_eq!(check.action, None);
        assert_eq!(check.action_label, Some("Check now"));
        assert!(check.dimmed());
        assert!(!can_check(&during));

        let host = host_row(&during.host, during.trial.as_ref());
        assert_eq!(host.value, "PR #435");
        assert_eq!(host.description.as_deref(), Some("Built from eb1f5793b"));
        assert_eq!(host.action, None);

        let rows = plugin_card_rows(&during, &BTreeSet::new());
        let names: Vec<_> = rows
            .iter()
            .map(|row| (row.name.as_str(), row.value.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("Launcher", "PR #435"),
                ("Lights", "1.0.0"),
                ("Shot", "1.0.0 \u{2192} 1.1.0")
            ]
        );
        assert_eq!(rows[2].action, None);
        assert!(!rows[2].attention);
        assert_eq!(
            rows[2].description.as_deref(),
            Some("Waits until the try ends")
        );
    }

    #[test]
    fn a_plugin_only_try_keeps_the_tray_version_but_holds_its_update() {
        let mut during = snapshot(
            target("qol-tray", "qol-tray", TargetState::Available),
            vec![target("launcher", "Launcher", TargetState::Trial)],
        );
        during.trial = Some(trying());
        let host = host_row(&during.host, during.trial.as_ref());
        assert_eq!(host.value, "1.0.0 \u{2192} 1.1.0");
        assert_eq!(host.action, None);
        assert!(!host.dimmed());
        assert_eq!(
            host.description.as_deref(),
            Some("Waits until the try ends")
        );
    }

    #[test]
    fn an_update_running_when_the_try_began_still_reads_as_running() {
        let mut during = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("shot", "Shot", TargetState::Updating)],
        );
        during.trial = Some(trying());
        assert_eq!(summary(&during).label, "Updating plugins");
    }

    #[test]
    fn long_age_spells_out_the_unit_for_descriptions() {
        let cases = [
            (30, "less than a minute"),
            (60, "1 minute"),
            (720, "12 minutes"),
            (3600, "1 hour"),
            (21_600, "6 hours"),
            (86_400, "24 hours"),
            (4 * 86_400, "4 days"),
        ];
        for (secs, expected) in cases {
            assert_eq!(long_age(secs), expected, "secs={secs}");
        }
    }

    #[test]
    fn join_names_reads_like_a_sentence() {
        let names = |values: &[&str]| {
            values
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(join_names(&names(&[])), "");
        assert_eq!(join_names(&names(&["Bluetooth"])), "Bluetooth");
        assert_eq!(
            join_names(&names(&["Bluetooth", "Launcher"])),
            "Bluetooth and Launcher"
        );
        assert_eq!(
            join_names(&names(&["qol-tray", "CLI Sessions", "Launcher"])),
            "qol-tray, CLI Sessions and Launcher"
        );
    }

    fn with_plugins(plugins: Vec<UpdateTarget>) -> UpdatesSnapshot {
        snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            plugins,
        )
    }

    #[test]
    fn the_plugins_row_counts_installed_plugins_or_says_none() {
        let none = plugins_row(&with_plugins(vec![]));
        assert_eq!(none.description, "No plugins installed");
        assert_eq!(none.value, "Up to date");

        let one = plugins_row(&with_plugins(vec![target(
            "cli",
            "CLI Sessions",
            TargetState::UpToDate,
        )]));
        assert_eq!(one.description, "1 plugin");

        let two = plugins_row(&with_plugins(vec![
            target("cli", "CLI Sessions", TargetState::UpToDate),
            target("lights", "Lights", TargetState::UpToDate),
        ]));
        assert_eq!(two.description, "2 plugins");
    }

    #[test]
    fn the_plugins_row_shows_failures_before_anything_else() {
        let row = plugins_row(&with_plugins(vec![
            target("bt", "Bluetooth", TargetState::Failed),
            target("cli", "CLI Sessions", TargetState::Failed),
            target("lights", "Lights", TargetState::Updating),
            target("shot", "Shot", TargetState::Available),
        ]));
        assert_eq!(row.value, "2 failed");
        assert_eq!(row.tone, ValueTone::Danger);
        assert!(row.attention);
        assert!(!row.spinner);
    }

    #[test]
    fn the_plugins_row_shows_running_updates_before_waiting_ones() {
        for running in [TargetState::Updating, TargetState::Queued] {
            let row = plugins_row(&with_plugins(vec![
                target("lights", "Lights", running),
                target("shot", "Shot", TargetState::Available),
            ]));
            assert_eq!(row.value, "Updating", "{running:?}");
            assert_eq!(row.tone, ValueTone::Muted);
            assert!(row.spinner);
            assert!(!row.attention);
        }
    }

    #[test]
    fn the_plugins_row_counts_waiting_updates_and_asks_for_attention() {
        let one = plugins_row(&with_plugins(vec![
            target("shot", "Shot", TargetState::Available),
            target("lights", "Lights", TargetState::UpToDate),
        ]));
        assert_eq!(one.value, "1 update");
        assert_eq!(one.tone, ValueTone::Attention);
        assert!(one.attention);
        assert!(!one.spinner);

        let two = plugins_row(&with_plugins(vec![
            target("shot", "Shot", TargetState::Available),
            target("cli", "CLI Sessions", TargetState::Available),
        ]));
        assert_eq!(two.value, "2 updates");
    }

    #[test]
    fn the_plugins_row_mutes_waiting_updates_during_a_try() {
        let mut during = with_plugins(vec![
            target("launcher", "Launcher", TargetState::Trial),
            target("shot", "Shot", TargetState::Available),
        ]);
        during.trial = Some(trying());
        let row = plugins_row(&during);
        assert_eq!(row.value, "1 update");
        assert_eq!(row.tone, ValueTone::Muted);
        assert!(!row.attention);
    }

    #[test]
    fn the_plugins_row_names_the_tried_pull_request() {
        let mut during = with_plugins(vec![
            target("launcher", "Launcher", TargetState::Trial),
            target("lights", "Lights", TargetState::UpToDate),
        ]);
        during.trial = Some(trying());
        let row = plugins_row(&during);
        assert_eq!(row.value, "PR #435");
        assert_eq!(row.tone, ValueTone::Normal);
        assert!(!row.attention);

        during.trial = None;
        assert_eq!(plugins_row(&during).value, "Pull request build");
    }

    #[test]
    fn the_plugins_row_reports_unchecked_and_up_to_date() {
        let unchecked = plugins_row(&with_plugins(vec![
            target("cli", "CLI Sessions", TargetState::Unchecked),
            target("lights", "Lights", TargetState::UpToDate),
        ]));
        assert_eq!(unchecked.value, "Not checked");
        assert_eq!(unchecked.tone, ValueTone::Muted);
        assert!(!unchecked.attention);

        let current = plugins_row(&with_plugins(vec![
            target("cli", "CLI Sessions", TargetState::UpToDate),
            target("os-themes", "OS Themes", TargetState::DevLinked),
        ]));
        assert_eq!(current.value, "Up to date");
        assert_eq!(current.tone, ValueTone::Muted);
        assert!(!current.attention);
        assert!(!current.spinner);
    }

    #[test]
    fn the_plugin_card_lists_every_plugin_in_name_order_with_its_version() {
        let mut lights = target("lights", "lights", TargetState::UpToDate);
        lights.current = "2.3.4".to_string();
        let snapshot = with_plugins(vec![
            target("qol-launcher", "Launcher", TargetState::UpToDate),
            lights,
            target("bluetooth", "Bluetooth", TargetState::UpToDate),
        ]);
        let rows = plugin_card_rows(&snapshot, &BTreeSet::new());
        let listed = rows
            .iter()
            .map(|row| (row.name.as_str(), row.value.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            listed,
            [
                ("Bluetooth", "1.0.0"),
                ("Launcher", "1.0.0"),
                ("lights", "2.3.4")
            ]
        );
        assert_eq!(rows[0].tone, ValueTone::Muted);
        assert_eq!(rows[0].description, None);
        assert_eq!(rows[0].action, None);
        assert_eq!(rows[0].action_label, None);
    }

    #[test]
    fn a_visited_up_to_date_plugin_reads_updated_to_its_version() {
        let snapshot = with_plugins(vec![
            target("qol-launcher", "Launcher", TargetState::UpToDate),
            target("lights", "Lights", TargetState::UpToDate),
        ]);
        let visited = BTreeSet::from(["qol-launcher".to_string()]);
        let rows = plugin_card_rows(&snapshot, &visited);
        assert_eq!(rows[0].name, "Launcher");
        assert_eq!(rows[0].value, "Updated to 1.0.0");
        assert_eq!(rows[0].tone, ValueTone::Success);
        assert_eq!(rows[1].value, "1.0.0");
        assert_eq!(rows[1].tone, ValueTone::Muted);
    }

    #[test]
    fn unchecked_dev_linked_and_dev_build_plugins_say_why_they_rest() {
        let snapshot = with_plugins(vec![
            target("cli", "CLI Sessions", TargetState::Unchecked),
            target("os-themes", "OS Themes", TargetState::DevLinked),
            target("shot", "Shot", TargetState::DevBuild),
        ]);
        let rows = plugin_card_rows(&snapshot, &BTreeSet::new());
        let described = rows
            .iter()
            .map(|row| (row.value.as_str(), row.description.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            described,
            [
                ("1.0.0", Some("Not checked yet")),
                ("1.0.0", Some("Linked to a worktree")),
                ("1.0.0", Some("Development build")),
            ]
        );
        assert!(rows
            .iter()
            .all(|row| row.action.is_none() && row.tone == ValueTone::Muted));
    }

    #[test]
    fn a_visited_unchecked_plugin_still_reads_as_not_checked() {
        let snapshot = with_plugins(vec![target("cli", "CLI Sessions", TargetState::Unchecked)]);
        let visited = BTreeSet::from(["cli".to_string()]);
        let rows = plugin_card_rows(&snapshot, &visited);
        assert_eq!(rows[0].description.as_deref(), Some("Not checked yet"));
        assert_eq!(rows[0].tone, ValueTone::Muted);
    }

    #[test]
    fn the_plugin_card_keeps_work_rows_actionable_outside_a_try() {
        let mut failing = target("bt", "Bluetooth", TargetState::Failed);
        failing.error = Some("The download stopped".to_string());
        let snapshot = with_plugins(vec![
            target("cli", "CLI Sessions", TargetState::Available),
            failing,
            target("lights", "Lights", TargetState::Queued),
        ]);
        let rows = plugin_card_rows(&snapshot, &BTreeSet::new());
        assert_eq!(rows[0].value, "Update failed");
        assert_eq!(rows[0].action, Some(RowAction::Update("bt".into())));
        assert_eq!(rows[0].action_label, Some("Retry"));
        assert_eq!(rows[1].value, "1.0.0 \u{2192} 1.1.0");
        assert_eq!(rows[1].tone, ValueTone::Attention);
        assert_eq!(rows[1].action, Some(RowAction::Update("cli".into())));
        assert_eq!(rows[1].action_label, Some("Update"));
        assert!(rows[1].attention);
        assert_eq!(rows[2].value, "Waiting");
    }

    #[test]
    fn the_plugin_card_pauses_updates_during_a_try_but_still_lists_everyone() {
        let mut during = with_plugins(vec![
            target("launcher", "Launcher", TargetState::Trial),
            target("shot", "Shot", TargetState::Available),
            target("lights", "Lights", TargetState::UpToDate),
            target("cli", "CLI Sessions", TargetState::Unchecked),
        ]);
        during.trial = Some(trying());
        let rows = plugin_card_rows(&during, &BTreeSet::new());
        let names = rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["CLI Sessions", "Launcher", "Lights", "Shot"]);
        assert_eq!(rows[1].value, "PR #435");
        assert_eq!(rows[1].description.as_deref(), Some("Built from eb1f5793b"));
        assert_eq!(rows[3].action, None);
        assert!(!rows[3].attention);
        assert_eq!(rows[3].tone, ValueTone::Muted);
        assert_eq!(
            rows[3].description.as_deref(),
            Some("Waits until the try ends")
        );
    }

    #[test]
    fn summary_never_calls_unchecked_rows_up_to_date() {
        let plugins = vec![
            target("cli", "CLI Sessions", TargetState::Unchecked),
            target("lights", "Lights", TargetState::Unchecked),
        ];
        let mut offline = snapshot(
            target("qol-tray", "qol-tray", TargetState::Unchecked),
            plugins,
        );
        offline.check_error = Some("No connection to GitHub".to_string());
        let failed = summary(&offline);
        assert_eq!(failed.dot, Some(SummaryDot::Warning));
        assert_eq!(failed.label, "Couldn't check for updates");
        assert_eq!(failed.description, "No connection to GitHub.");
        assert_eq!(failed.action, Some(RowAction::Check));
        assert_eq!(failed.action_label, Some("Try again"));

        offline.checking = true;
        let checking = summary(&offline);
        assert!(checking.busy);
        assert_eq!(checking.dot, None);
        assert_eq!(checking.label, "Checking for updates");
        assert_eq!(checking.description, "qol-tray 1.0.0 and 2 plugins.");
        assert_eq!(checking.action, None);
        assert!(checking.dimmed());

        let fresh = snapshot(
            target("qol-tray", "qol-tray", TargetState::Unchecked),
            vec![target("cli", "CLI Sessions", TargetState::UpToDate)],
        );
        let fresh = summary(&fresh);
        assert_eq!(fresh.label, "Not checked yet");
        assert_eq!(fresh.description, "qol-tray.");
        assert_eq!(fresh.action, Some(RowAction::Check));
        assert_eq!(fresh.action_label, Some("Check now"));

        let plugin_only = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("cli", "CLI Sessions", TargetState::Unchecked)],
        );
        assert_eq!(summary(&plugin_only).label, "Not checked yet");

        let waiting = snapshot(
            target("qol-tray", "qol-tray", TargetState::Unchecked),
            vec![target("cli", "CLI Sessions", TargetState::Available)],
        );
        assert_eq!(summary(&waiting).label, "1 update waiting");
    }

    #[test]
    fn summary_running_wins_over_failures_and_waiting_updates() {
        let mut running = snapshot(
            target("qol-tray", "qol-tray", TargetState::Queued),
            vec![target("cli", "CLI Sessions", TargetState::Failed)],
        );
        running.running = true;
        let busy = summary(&running);
        assert!(busy.busy);
        assert_eq!(busy.label, "Updating qol-tray");
        assert_eq!(busy.description, "qol restarts when the download is done");
        assert_eq!(busy.action, None);
        assert_eq!(busy.action_label, Some("Stop"));
        assert!(busy.dimmed());

        let mut host_running = snapshot(
            target("qol-tray", "qol-tray", TargetState::Updating),
            vec![],
        );
        host_running.running = true;
        let host = summary(&host_running);
        assert_eq!(host.label, "Updating qol-tray");
        assert_eq!(host.description, "qol restarts when the download is done");

        let plugin_running = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![
                target("ln", "Launcher", TargetState::Queued),
                target("cli", "CLI Sessions", TargetState::Updating),
            ],
        );
        let busy = summary(&plugin_running);
        assert!(busy.busy);
        assert_eq!(busy.label, "Updating plugins");
        assert_eq!(busy.description, "CLI Sessions and Launcher");
        assert_eq!(busy.action, Some(RowAction::StopUpdates));
        assert_eq!(busy.action_label, Some("Stop"));

        let last_plugin_running = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("cli", "CLI Sessions", TargetState::Updating)],
        );
        let finishing = summary(&last_plugin_running);
        assert_eq!(finishing.description, "CLI Sessions");
        assert_eq!(finishing.action, None);
    }

    #[test]
    fn summary_prefers_failures_then_waiting_then_everything_current() {
        let failed = snapshot(
            target("qol-tray", "qol-tray", TargetState::Failed),
            vec![target("bt", "Bluetooth", TargetState::Failed)],
        );
        let failed_summary = summary(&failed);
        assert_eq!(failed_summary.dot, Some(SummaryDot::Danger));
        assert_eq!(failed_summary.label, "2 updates failed");
        assert_eq!(failed_summary.description, "qol-tray and Bluetooth.");
        assert_eq!(failed_summary.action, Some(RowAction::UpdateAll));
        assert_eq!(failed_summary.action_label, Some("Retry all"));

        let waiting = snapshot(
            target("qol-tray", "qol-tray", TargetState::Available),
            vec![target("cli", "CLI Sessions", TargetState::Available)],
        );
        let waiting_summary = summary(&waiting);
        assert_eq!(waiting_summary.dot, Some(SummaryDot::Warning));
        assert_eq!(waiting_summary.label, "2 updates waiting");
        assert_eq!(waiting_summary.description, "qol-tray and CLI Sessions.");
        assert_eq!(waiting_summary.action, Some(RowAction::UpdateAll));
        assert_eq!(waiting_summary.action_label, Some("Update all"));

        let current = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("cli", "CLI Sessions", TargetState::UpToDate)],
        );
        let current_summary = summary(&current);
        assert_eq!(current_summary.dot, Some(SummaryDot::Success));
        assert_eq!(current_summary.label, "Everything is up to date");
        assert_eq!(current_summary.description, "qol-tray 1.0.0 and 1 plugin.");
        assert_eq!(current_summary.action, Some(RowAction::Check));
        assert_eq!(current_summary.action_label, Some("Check now"));
    }

    #[test]
    fn one_pending_row_reads_in_the_singular_and_still_offers_its_all_button() {
        let failed = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("bt", "Bluetooth", TargetState::Failed)],
        );
        let one_failed = summary(&failed);
        assert_eq!(one_failed.label, "1 update failed");
        assert_eq!(one_failed.description, "Bluetooth.");
        assert_eq!(one_failed.action, Some(RowAction::UpdateAll));
        assert_eq!(one_failed.action_label, Some("Retry all"));

        let waiting = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("bt", "Bluetooth", TargetState::Available)],
        );
        let one_waiting = summary(&waiting);
        assert_eq!(one_waiting.label, "1 update waiting");
        assert_eq!(one_waiting.action, Some(RowAction::UpdateAll));
        assert_eq!(one_waiting.action_label, Some("Update all"));

        let offline = UpdatesSnapshot {
            check_error: Some("Couldn't reach GitHub".to_string()),
            ..waiting.clone()
        };
        assert_eq!(summary(&offline).action_label, Some("Update all"));
        assert_eq!(check_row(&offline).action_label, Some("Try again"));

        let mixed = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![
                target("bt", "Bluetooth", TargetState::Failed),
                target("cli", "CLI Sessions", TargetState::Available),
            ],
        );
        let mixed = summary(&mixed);
        assert_eq!(mixed.label, "1 update failed");
        assert_eq!(mixed.description, "Bluetooth failed, CLI Sessions waiting.");
        assert_eq!(mixed.action, Some(RowAction::UpdateAll));
        assert_eq!(mixed.action_label, Some("Update all"));
    }

    #[test]
    fn host_row_derives_every_state() {
        let available = host_row(
            &target("qol-tray", "qol-tray", TargetState::Available),
            None,
        );
        assert_eq!(available.name, "Version");
        assert_eq!(available.value, "1.0.0 \u{2192} 1.1.0");
        assert_eq!(available.tone, ValueTone::Attention);
        assert_eq!(available.action, Some(RowAction::Update("qol-tray".into())));
        assert_eq!(
            available.description.as_deref(),
            Some("Restarts qol to finish")
        );
        assert!(available.attention);

        let queued = host_row(&target("qol-tray", "qol-tray", TargetState::Queued), None);
        assert_eq!(queued.value, "Waiting");
        assert_eq!(queued.tone, ValueTone::Muted);
        assert_eq!(queued.action, None);
        assert_eq!(
            queued.description.as_deref(),
            Some("Waits for the plugins, then restarts qol")
        );

        let mut updating = target("qol-tray", "qol-tray", TargetState::Updating);
        updating.progress = Some(42.4);
        let updating = host_row(&updating, None);
        assert_eq!(updating.value, "Downloading 42%");
        assert!(updating.spinner);
        assert_eq!(updating.tone, ValueTone::Muted);

        let mut failed = target("qol-tray", "qol-tray", TargetState::Failed);
        failed.error = Some("The download stopped".to_string());
        let failed = host_row(&failed, None);
        assert_eq!(failed.value, "Update failed");
        assert_eq!(failed.tone, ValueTone::Danger);
        assert_eq!(failed.description.as_deref(), Some("The download stopped"));
        assert_eq!(failed.action_label, Some("Retry"));

        let dev = host_row(&target("qol-tray", "qol-tray", TargetState::DevBuild), None);
        assert_eq!(dev.value, "Development build");
        assert_eq!(
            dev.description.as_deref(),
            Some("Updates come from Recompile")
        );
        assert_eq!(dev.action, None);

        let mut current = target("qol-tray", "qol-tray", TargetState::UpToDate);
        current.updated_from = Some("1.0.0".to_string());
        let current = host_row(&current, None);
        assert_eq!(current.value, "1.0.0");
        assert_eq!(current.description.as_deref(), Some("Updated from 1.0.0"));
        assert_eq!(current.tone, ValueTone::Normal);

        let unchecked = host_row(
            &target("qol-tray", "qol-tray", TargetState::Unchecked),
            None,
        );
        assert_eq!(unchecked.value, "1.0.0");
        assert_eq!(
            unchecked.description.as_deref(),
            Some("Not checked for updates")
        );
        assert_eq!(unchecked.action, None);
    }

    #[test]
    fn the_status_row_and_the_last_checked_row_both_offer_a_check() {
        let mut disabled = snapshot(
            target("qol-tray", "qol-tray", TargetState::DevBuild),
            vec![target("cli", "CLI Sessions", TargetState::Unchecked)],
        );
        disabled.checks_enabled = false;
        disabled.last_checked_secs = None;
        disabled.check_error = Some("No connection to GitHub".to_string());
        let row = summary(&disabled);
        assert_eq!(row.label, "Couldn't check for updates");
        assert_eq!(row.action, Some(RowAction::Check));
        assert_eq!(row.action_label, Some("Try again"));
        let check = check_row(&disabled);
        assert_eq!(check.name, "Last checked");
        assert_eq!(check.value, "Never");
        assert_eq!(
            check.description,
            Some("Last good check 2 minutes ago".into())
        );
        assert_eq!(check.action, Some(RowAction::Check));
        assert_eq!(check.action_label, Some("Try again"));

        disabled.check_error = None;
        disabled.plugins = vec![
            target("cli", "CLI Sessions", TargetState::Available),
            target("lights", "Lights", TargetState::Available),
        ];
        let row = summary(&disabled);
        assert_eq!(row.label, "2 updates waiting");
        assert_eq!(row.description, "CLI Sessions and Lights.");
        assert_eq!(row.action, Some(RowAction::UpdateAll));
        assert_eq!(row.action_label, Some("Update all"));
        let check = check_row(&disabled);
        assert_eq!(check.description, None);
        assert_eq!(check.action, Some(RowAction::Check));
        assert_eq!(check.action_label, Some("Check now"));

        disabled.plugins = vec![target("cli", "CLI Sessions", TargetState::UpToDate)];
        let row = summary(&disabled);
        assert_eq!(row.label, "Plugins are up to date");
        assert_eq!(row.description, "1 plugin.");
        assert_eq!(row.action, Some(RowAction::Check));

        let failed = UpdatesSnapshot {
            check_error: Some("Couldn't reach GitHub".to_string()),
            last_success_secs: Some(3 * 86_400),
            ..snapshot(
                target("qol-tray", "qol-tray", TargetState::Unchecked),
                vec![target("cli", "CLI Sessions", TargetState::Unchecked)],
            )
        };
        let row = summary(&failed);
        assert_eq!(row.label, "Couldn't check for updates");
        assert_eq!(row.description, "Couldn't reach GitHub.");
        let check = check_row(&failed);
        assert_eq!(check.value, "2 minutes ago");
        assert_eq!(check.description, Some("Last good check 3 days ago".into()));
        assert_eq!(check.action_label, Some("Try again"));

        let never_succeeded = UpdatesSnapshot {
            last_success_secs: None,
            ..failed.clone()
        };
        assert_eq!(check_row(&never_succeeded).description, None);

        let never = UpdatesSnapshot {
            last_checked_secs: None,
            last_success_secs: None,
            ..snapshot(
                target("qol-tray", "qol-tray", TargetState::Unchecked),
                vec![],
            )
        };
        assert_eq!(summary(&never).label, "Not checked yet");
        let check = check_row(&never);
        assert_eq!(check.value, "Never");
        assert_eq!(check.tone, ValueTone::Muted);
        assert_eq!(
            check.description,
            Some("qol checks by itself every 5 hours".into())
        );
        assert_eq!(check.action_label, Some("Check now"));

        let rechecking = UpdatesSnapshot {
            checking: true,
            ..snapshot(
                target("qol-tray", "qol-tray", TargetState::UpToDate),
                vec![],
            )
        };
        let row = summary(&rechecking);
        assert!(row.busy);
        assert_eq!(row.label, "Checking for updates");
        assert_eq!(row.action, None);
        let check = check_row(&rechecking);
        assert_eq!(check.value, "Checking");
        assert!(check.spinner);
        assert_eq!(check.action, None);

        let pending_while_checking = UpdatesSnapshot {
            checking: true,
            ..snapshot(
                target("qol-tray", "qol-tray", TargetState::UpToDate),
                vec![target("cli", "CLI Sessions", TargetState::Available)],
            )
        };
        let row = summary(&pending_while_checking);
        assert!(!row.busy);
        assert_eq!(row.dot, Some(SummaryDot::Warning));
        assert_eq!(row.label, "1 update waiting");
        assert_eq!(row.action, Some(RowAction::UpdateAll));
        assert!(check_row(&pending_while_checking).spinner);
    }

    #[test]
    fn the_last_checked_row_has_no_button_while_an_update_runs() {
        let updating = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("cli", "CLI Sessions", TargetState::Updating)],
        );
        let check = check_row(&updating);
        assert_eq!(check.value, "2 minutes ago");
        assert_eq!(check.action, None);
        assert_eq!(check.action_label, None);
    }

    #[test]
    fn a_check_can_start_with_updates_waiting_but_not_while_one_runs() {
        let waiting = snapshot(
            target("qol-tray", "qol-tray", TargetState::Available),
            vec![target("cli", "CLI Sessions", TargetState::Available)],
        );
        assert_eq!(summary(&waiting).action, Some(RowAction::UpdateAll));
        assert!(can_check(&waiting));
        let checking = UpdatesSnapshot {
            checking: true,
            ..waiting.clone()
        };
        assert!(!can_check(&checking));
        let updating = snapshot(
            target("qol-tray", "qol-tray", TargetState::Queued),
            vec![target("cli", "CLI Sessions", TargetState::Updating)],
        );
        assert!(!can_check(&updating));
        let running = UpdatesSnapshot {
            running: true,
            ..waiting
        };
        assert!(!can_check(&running));
    }

    #[test]
    fn page_holds_the_groups_and_one_plugins_row() {
        let snapshot = snapshot(
            target("qol-tray", "qol-tray", TargetState::Available),
            vec![
                target("bt", "Bluetooth", TargetState::UpToDate),
                target("cli", "CLI Sessions", TargetState::Available),
            ],
        );
        let model = page(&snapshot);
        assert_eq!(model.plugins.description, "2 plugins");
        assert_eq!(model.plugins.value, "1 update");
        assert_eq!(model.plugins.tone, ValueTone::Attention);
        assert_eq!(model.host.value, "1.0.0 \u{2192} 1.1.0");
        assert_eq!(model.summary.label, "2 updates waiting");
    }

    #[test]
    fn a_pull_request_job_shows_on_the_status_and_its_row() {
        use super::pull_request_build::{busy_summary, needs_tray, row, Job};
        let mut state = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![],
        );
        let off = row(&state);
        assert_eq!(
            (off.value.as_str(), off.opens, off.spinner),
            ("Off", true, false)
        );
        assert_eq!(busy_summary(&state), None);

        state.pull_request_build = Some(Job::Getting {
            number: 621,
            percent: None,
        });
        let getting = row(&state);
        assert_eq!(
            (getting.value.as_str(), getting.opens, getting.spinner),
            ("#621", false, true)
        );
        let status = summary(&state);
        assert!(status.busy);
        assert_eq!(status.label, "Getting pull request #621");

        state.pull_request_build = Some(Job::NeedsTray { number: 621 });
        assert_eq!(needs_tray(&state), Some(621));
        assert!(row(&state).opens);
        assert!(!summary(&state).busy);

        state.trial = Some(trying());
        state.pull_request_build = Some(Job::Ending);
        let ending = row(&state);
        assert_eq!((ending.value.as_str(), ending.spinner), ("Off", true));
        assert_eq!(summary(&state).label, "Ending the try");

        state.pull_request_build = Some(Job::Failed {
            message: "gh run failed".to_string(),
        });
        let failed = row(&state);
        assert_eq!(failed.value, "#435");
        assert_eq!(failed.description, "gh run failed.");
        assert!(failed.attention && failed.opens);
    }

    #[test]
    fn a_running_plugin_update_keeps_its_stop_while_a_pull_request_loads() {
        use super::pull_request_build::Job;
        let mut state = snapshot(
            target("qol-tray", "qol-tray", TargetState::UpToDate),
            vec![target("launcher", "Launcher", TargetState::Queued)],
        );
        state.running = true;
        state.pull_request_build = Some(Job::Getting {
            number: 621,
            percent: None,
        });
        let status = summary(&state);
        assert_eq!(status.label, "Updating plugins");
        assert_eq!(status.action, Some(RowAction::StopUpdates));
    }
}
