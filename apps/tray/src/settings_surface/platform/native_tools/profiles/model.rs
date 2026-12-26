use qol_gpui::Word;
use std::collections::BTreeMap;

use qol_gpui::settings_panel::commit::words;
use qol_gpui::settings_panel::components::{Launch, SettingsAnswer, SettingsQuestion};
use qol_gpui::settings_panel::SettingsValueTone;
use serde_json::Value as Json;

use super::super::updates::model::long_age;
use super::data::{
    Backup, Conflict, GitHubConnect, Health, Profile, ProfileChoice, Review, Side, Snapshot,
    SyncStatus,
};

const MAX_SHOWN_CHARS: usize = 40;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Main,
    Profiles,
    Backups,
    Review,
    Choice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChoiceAnswer {
    Existing,
    Fresh,
}

pub(super) fn profile_question() -> SettingsQuestion<ChoiceAnswer> {
    SettingsQuestion::new(
        "your profile",
        "how this computer gets its settings and plugins",
    )
    .answer(SettingsAnswer::new(
        ChoiceAnswer::Existing,
        "Use my existing profile",
        "Sign in to GitHub, pick your profile and install its plugins",
        Word::SIGN_IN,
    ))
    .answer(SettingsAnswer::new(
        ChoiceAnswer::Fresh,
        "Start fresh",
        "Keep what this computer has. You can sign in later on this page.",
        Word::START,
    ))
}

pub(super) fn card_to_raise(sync: &SyncStatus, level: Level, raised: &[Level]) -> Option<Level> {
    if level != Level::Main {
        return None;
    }
    let card = match sync.github_connect {
        GitHubConnect::Choosing => Level::Profiles,
        GitHubConnect::Idle | GitHubConnect::Failed { .. }
            if sync.profile_choice != ProfileChoice::Made =>
        {
            Level::Choice
        }
        GitHubConnect::Idle
        | GitHubConnect::Failed { .. }
        | GitHubConnect::Waiting { .. }
        | GitHubConnect::Connecting
        | GitHubConnect::Installing
        | GitHubConnect::Incomplete { .. } => return None,
    };
    (!raised.contains(&card)).then_some(card)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action {
    OpenProfiles,
    Use(String),
    NewProfile,
    Sync,
    Connect,
    VisitGitHub,
    Auto {
        pull_on_launch: bool,
        push_on_change: bool,
    },
    Disconnect,
    InstallPlugins,
    OpenReview,
    Pick(usize),
    Resolve,
    OpenBackups,
    LaunchBackup(String),
    Export,
    Import,
}

impl Action {
    /// Whether this action goes one level deeper, so its row ends in the open
    /// part whatever its verb says.
    pub(super) fn opens_a_level(&self) -> bool {
        matches!(
            self,
            Action::OpenProfiles | Action::OpenReview | Action::OpenBackups
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dot {
    Idle,
    Success,
    Warning,
    Danger,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    None,
    Text(String, SettingsValueTone),
    Choice { word: String, art: String },
    Toggle(bool),
    Chip,
    Name,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) header: bool,
    pub(super) dot: Option<Dot>,
    pub(super) spinner: bool,
    pub(super) value: Value,
    pub(super) verb: Option<Word>,
    pub(super) opens: bool,
    pub(super) launch: Option<Launch>,
    pub(super) chip_when_selected: bool,
    pub(super) action: Option<Action>,
}

impl Row {
    fn new(label: impl Into<String>, detail: impl Into<String>, action: Option<Action>) -> Self {
        let opens = action.as_ref().is_some_and(Action::opens_a_level);
        Self {
            label: label.into(),
            detail: detail.into(),
            header: false,
            dot: None,
            spinner: false,
            value: Value::None,
            verb: None,
            opens,
            launch: None,
            chip_when_selected: false,
            action,
        }
    }

    fn header(title: &str, colophon: &str) -> Self {
        Self {
            header: true,
            ..Self::new(title, colophon, None)
        }
    }

    fn value(mut self, value: Value) -> Self {
        self.value = value;
        self
    }

    fn verb(mut self, verb: Word) -> Self {
        self.verb = Some(verb);
        self
    }

    fn opens(mut self) -> Self {
        self.verb = Some(Word::OPEN);
        self.opens = true;
        self
    }

    fn launches(mut self, launch: Launch) -> Self {
        self.launch = Some(launch);
        self
    }

    fn toggle(self, on: bool) -> Self {
        self.value(Value::Toggle(on))
            .verb(if on { Word::TURN_OFF } else { Word::TURN_ON })
    }

    fn chip(self, verb: Word) -> Self {
        self.value(Value::Chip).verb(verb)
    }

    fn dot(mut self, dot: Dot) -> Self {
        self.dot = Some(dot);
        self
    }

    fn spinner(mut self) -> Self {
        self.spinner = true;
        self
    }

    fn when_selected(mut self) -> Self {
        self.chip_when_selected = true;
        self
    }
}

pub(super) struct Page<'a> {
    pub(super) snapshot: &'a Snapshot,
    pub(super) syncing: bool,
    pub(super) note: Option<&'a str>,
    pub(super) naming: bool,
    pub(super) now_secs: i64,
}

pub(super) fn main_rows(page: &Page<'_>) -> Vec<Row> {
    let snapshot = page.snapshot;
    let sync = &snapshot.sync;
    let mut rows = vec![Row::header(
        "profile",
        "the settings this computer runs with",
    )];
    let arts = letter_arts(&snapshot.profiles);
    let active = snapshot.profiles.iter().position(|profile| profile.active);
    let (word, art) = match active {
        Some(index) => (snapshot.profiles[index].name.clone(), arts[index].clone()),
        None => (String::new(), "letters:?".to_string()),
    };
    rows.push(
        Row::new(
            "Profile",
            page.note.unwrap_or_default(),
            Some(Action::OpenProfiles),
        )
        .value(Value::Choice { word, art })
        .opens(),
    );
    rows.push(Row::header("sync", "keep your profiles on every computer"));
    rows.push(status_row(sync, page.syncing, page.now_secs));
    if sync.configured {
        rows.push(
            Row::new(
                "Sync on start",
                "Get the latest setup when qol starts",
                Some(Action::Auto {
                    pull_on_launch: !sync.pull_on_launch,
                    push_on_change: sync.push_on_change,
                }),
            )
            .toggle(sync.pull_on_launch),
        );
        rows.push(
            Row::new(
                "Sync after changes",
                "Send every change to GitHub",
                Some(Action::Auto {
                    pull_on_launch: sync.pull_on_launch,
                    push_on_change: !sync.push_on_change,
                }),
            )
            .toggle(sync.push_on_change),
        );
        rows.push(
            Row::new(
                "Stop syncing",
                "Your setup stays here and on GitHub",
                Some(Action::Disconnect),
            )
            .chip(Word::DISCONNECT),
        );
    }
    rows.push(Row::header("this computer", "stays here"));
    rows.push(backups_row(sync));
    rows.push(
        Row::new(
            "Export to a file",
            "Every setting, hotkey and plugin in one file",
            Some(Action::Export),
        )
        .chip(Word::EXPORT),
    );
    rows.push(
        Row::new(
            "Import from a file",
            "Replace this setup with a saved one",
            Some(Action::Import),
        )
        .chip(Word::IMPORT),
    );
    rows
}

pub(super) fn profile_rows(page: &Page<'_>) -> Vec<Row> {
    let profiles = &page.snapshot.profiles;
    let arts = letter_arts(profiles);
    let choosing = page.snapshot.sync.github_connect == GitHubConnect::Choosing;
    let colophon = if choosing {
        "pick the one this computer runs with"
    } else {
        "one set of settings each"
    };
    let mut rows = vec![Row::header("profiles", colophon)];
    for (profile, art) in profiles.iter().zip(arts) {
        let plugins = plugins_text(profile.plugins);
        let row = if profile.active && !choosing {
            Row::new(&profile.name, plugins, None)
        } else {
            Row::new(
                &profile.name,
                plugins,
                Some(Action::Use(profile.name.clone())),
            )
            .verb(Word::USE_HERE)
            .when_selected()
        };
        rows.push(row.value(Value::Choice {
            word: if profile.active && !choosing {
                "in use here".to_string()
            } else {
                String::new()
            },
            art,
        }));
    }
    if choosing {
        return rows;
    }
    let active = profiles
        .iter()
        .find(|profile| profile.active)
        .map(|profile| profile.name.as_str())
        .unwrap_or("default");
    rows.push(if page.naming {
        Row::new(
            "New profile",
            format!("Type a name, then Enter. It starts as a copy of {active}."),
            Some(Action::NewProfile),
        )
        .value(Value::Name)
        .verb(Word::CREATE)
    } else {
        Row::new(
            "New profile",
            "A new set of settings",
            Some(Action::NewProfile),
        )
        .chip(Word::NEW)
        .when_selected()
    });
    rows
}

pub(super) fn backup_rows(backups: Option<&[Backup]>) -> Vec<Row> {
    let Some(backups) = backups else {
        return vec![Row::header("backups", "reading the list")];
    };
    if backups.is_empty() {
        return vec![
            Row::header("backups", "saved before sync replaces anything"),
            Row::new(
                "No backups yet",
                "One is saved before sync replaces anything",
                None,
            ),
        ];
    }
    let mut rows = vec![Row::header(
        "backups",
        "saved before sync replaced something",
    )];
    rows.extend(backups.iter().map(|backup| {
        Row::new(
            backup_when(&backup.file_name).unwrap_or_else(|| backup.file_name.clone()),
            backup_kind(&backup.file_name),
            Some(Action::LaunchBackup(backup.file_name.clone())),
        )
        .value(Value::Text(
            qol_gpui::format::format_bytes(backup.size_bytes),
            SettingsValueTone::Muted,
        ))
        .verb(Word::OPEN)
        .launches(Launch::file(&backup.file_name, backup.opens_with.clone()))
    }));
    rows
}

fn status_row(sync: &SyncStatus, syncing: bool, now: i64) -> Row {
    if syncing {
        return Row::new("Syncing", repo_text(sync), None).spinner();
    }
    match &sync.github_connect {
        GitHubConnect::Waiting {
            user_code,
            verification_uri,
        } => {
            return Row::new(
                "Waiting for GitHub",
                format!(
                    "Enter {user_code} at {}. The code is copied.",
                    strip_scheme(verification_uri)
                ),
                Some(Action::VisitGitHub),
            )
            .dot(Dot::Warning)
            .verb(Word::OPEN_GITHUB)
            .launches(Launch::link())
        }
        GitHubConnect::Connecting => {
            return Row::new(
                "Connecting to GitHub",
                "Bringing your profiles to this computer",
                None,
            )
            .spinner()
        }
        GitHubConnect::Choosing => {
            return Row::new(
                "Signed in",
                "Pick the profile this computer runs with",
                Some(Action::OpenProfiles),
            )
            .dot(Dot::Warning)
            .chip(Word::CHOOSE)
        }
        GitHubConnect::Installing => {
            return Row::new(
                "Installing plugins",
                "Adding the plugins from your profile",
                None,
            )
            .spinner()
        }
        GitHubConnect::Incomplete { message } => {
            return Row::new(
                "Some plugins are missing",
                message.clone(),
                Some(Action::InstallPlugins),
            )
            .dot(Dot::Danger)
            .chip(Word::RETRY)
        }
        GitHubConnect::Idle | GitHubConnect::Failed { .. } => {}
    }
    if !sync.configured {
        return match &sync.github_connect {
            GitHubConnect::Failed { message } => {
                Row::new("Not syncing", message.clone(), Some(Action::Connect)).dot(Dot::Danger)
            }
            _ => Row::new(
                "Not syncing",
                "Sign in to GitHub to keep this setup on every computer",
                Some(Action::Connect),
            )
            .dot(Dot::Idle),
        }
        .chip(Word::CONNECT);
    }
    match sync.health {
        Health::Error => Row::new(
            "Sync failed",
            sync.last_error
                .clone()
                .unwrap_or_else(|| "The last sync stopped with an error".to_string()),
            Some(Action::Sync),
        )
        .dot(Dot::Danger)
        .chip(Word::SYNC),
        Health::Attention if sync.conflict_count > 0 => Row::new(
            "Sync is waiting on you",
            match sync.conflict_count {
                1 => "1 setting changed here and on another computer. Pick which to keep."
                    .to_string(),
                count => format!(
                    "{count} settings changed here and on another computer. Pick which to keep."
                ),
            },
            Some(Action::OpenReview),
        )
        .dot(Dot::Warning)
        .chip(Word::REVIEW),
        Health::Attention => Row::new(
            "Sync needs attention",
            sync.incident
                .as_ref()
                .map(|incident| incident.message.clone())
                .unwrap_or_else(|| "Your changes are kept as the newest backup".to_string()),
            Some(Action::OpenBackups),
        )
        .dot(Dot::Warning)
        .chip(Word::BACKUPS),
        Health::Healthy | Health::NotConfigured => {
            Row::new(synced_label(sync, now), repo_text(sync), Some(Action::Sync))
                .dot(Dot::Success)
                .chip(Word::SYNC)
        }
    }
}

pub(super) fn default_picks(conflicts: &[Conflict]) -> Vec<Side> {
    conflicts
        .iter()
        .map(|conflict| newer_side(conflict).unwrap_or(Side::Mine))
        .collect()
}

pub(super) fn carried_picks(
    earlier: &[Conflict],
    picks: &[Side],
    conflicts: &[Conflict],
) -> Vec<Side> {
    conflicts
        .iter()
        .zip(default_picks(conflicts))
        .map(|(conflict, default)| {
            earlier
                .iter()
                .zip(picks)
                .find(|(old, _)| old.file == conflict.file && old.key_path == conflict.key_path)
                .map_or(default, |(_, side)| *side)
        })
        .collect()
}

pub(super) fn review_rows(review: Option<&Review>, picks: &[Side]) -> Vec<Row> {
    let Some(review) = review else {
        return vec![Row::header("review", "reading the changes")];
    };
    if review.conflicts.is_empty() {
        return vec![
            Row::header("review", "nothing left to pick"),
            Row::new("All settled", "Sync already sorted these out", None),
        ];
    }
    let mut rows = vec![Row::header(
        "review",
        "changed here and on another computer",
    )];
    for (index, conflict) in review.conflicts.iter().enumerate() {
        let (field, mine, theirs) = difference(conflict);
        let newer = newer_side(conflict);
        let mark = |side: Side| if newer == Some(side) { " (newer)" } else { "" };
        let side = picks.get(index).copied().unwrap_or(Side::Mine);
        rows.push(
            Row::new(
                setting_label(conflict, &review.names, field.as_deref()),
                format!(
                    "This computer {mine}{} · GitHub {theirs}{}",
                    mark(Side::Mine),
                    mark(Side::Remote)
                ),
                Some(Action::Pick(index)),
            )
            .value(Value::Text(
                match side {
                    Side::Mine => "keep this computer's",
                    Side::Remote => "keep GitHub's",
                }
                .to_string(),
                SettingsValueTone::Normal,
            ))
            .verb(Word::SWITCH),
        );
    }
    rows.push(
        Row::new(
            "Use these picks",
            "Both sides are saved as a backup first",
            Some(Action::Resolve),
        )
        .chip(words::USE_PICKS),
    );
    rows
}

fn newer_side(conflict: &Conflict) -> Option<Side> {
    let edited = |at: Option<&str>| at.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    let mine = edited(conflict.local_edited.as_deref())?;
    let theirs = edited(conflict.remote_edited.as_deref())?;
    match mine.cmp(&theirs) {
        std::cmp::Ordering::Greater => Some(Side::Mine),
        std::cmp::Ordering::Less => Some(Side::Remote),
        std::cmp::Ordering::Equal => None,
    }
}

fn difference(conflict: &Conflict) -> (Option<String>, String, String) {
    if let (Some(mine), Some(theirs)) = (conflict.local.as_object(), conflict.remote.as_object()) {
        let differing = mine
            .keys()
            .chain(theirs.keys().filter(|key| !mine.contains_key(*key)))
            .filter(|key| mine.get(*key) != theirs.get(*key))
            .collect::<Vec<_>>();
        let key = differing
            .iter()
            .find(|key| key.as_str() == "version")
            .or_else(|| differing.first());
        if let Some(key) = key {
            return (
                Some(key.to_string()),
                shown(mine.get(*key)),
                shown(theirs.get(*key)),
            );
        }
    }
    (
        None,
        shown(Some(&conflict.local)),
        shown(Some(&conflict.remote)),
    )
}

fn shown(value: Option<&Json>) -> String {
    let text = match value {
        None | Some(Json::Null) => "not set".to_string(),
        Some(Json::Bool(true)) => "on".to_string(),
        Some(Json::Bool(false)) => "off".to_string(),
        Some(Json::String(text)) => text.clone(),
        Some(Json::Number(number)) => number.to_string(),
        Some(Json::Array(items)) => items
            .iter()
            .map(|item| shown(Some(item)))
            .collect::<Vec<_>>()
            .join(", "),
        Some(Json::Object(map)) => format!("{} settings", map.len()),
    };
    if text.chars().count() <= MAX_SHOWN_CHARS {
        return text;
    }
    let clipped = text.chars().take(MAX_SHOWN_CHARS - 1).collect::<String>();
    format!("{}…", clipped.trim_end())
}

fn setting_label(
    conflict: &Conflict,
    names: &BTreeMap<String, String>,
    field: Option<&str>,
) -> String {
    let lock = conflict.file.ends_with("plugins.lock.json");
    let owner = match conflict.plugin.as_deref() {
        Some(plugin) => match names.get(plugin) {
            Some(name) => name.clone(),
            None if lock => plugin.to_string(),
            None => "Plugin".to_string(),
        },
        None => file_title(&conflict.file),
    };
    let what = if lock {
        field.unwrap_or("plugin").to_string()
    } else {
        spaced(&conflict.key_path)
    };
    format!("{owner} {what}")
}

fn spaced(key_path: &str) -> String {
    key_path.replace(['.', '_', '-'], " ").to_lowercase()
}

fn file_title(file: &str) -> String {
    let stem = file.rsplit('/').next().unwrap_or(file);
    let stem = stem.strip_suffix(".json").unwrap_or(stem).replace('-', " ");
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => stem,
    }
}

fn backups_row(sync: &SyncStatus) -> Row {
    if sync.backup_count == 0 {
        return Row::new(
            "Backups",
            "None yet. One is saved before sync replaces anything.",
            None,
        )
        .value(Value::Text("0".to_string(), SettingsValueTone::Muted));
    }
    let newest = sync
        .latest_backup_file
        .as_deref()
        .and_then(backup_day)
        .map(|day| format!(" · newest {day}"))
        .unwrap_or_default();
    Row::new(
        "Backups",
        format!("Saved before sync replaced anything{newest}"),
        Some(Action::OpenBackups),
    )
    .value(Value::Text(
        sync.backup_count.to_string(),
        SettingsValueTone::Normal,
    ))
    .opens()
}

fn synced_label(sync: &SyncStatus, now: i64) -> String {
    let Some(at) = sync
        .last_sync_at
        .as_deref()
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
    else {
        return "Synced".to_string();
    };
    let secs = now.saturating_sub(at.timestamp()).max(0) as u64;
    if secs < 60 {
        "Synced just now".to_string()
    } else {
        format!("Synced {} ago", long_age(secs))
    }
}

fn repo_text(sync: &SyncStatus) -> String {
    sync.repo_url
        .as_deref()
        .map(|url| strip_scheme(url.trim_end_matches(".git")).to_string())
        .unwrap_or_default()
}

fn strip_scheme(url: &str) -> &str {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
}

pub(super) fn letter_arts(profiles: &[Profile]) -> Vec<String> {
    let names = profiles
        .iter()
        .map(|profile| profile.name.as_str())
        .collect::<Vec<_>>();
    qol_gpui::pictures::letters_for(&names)
        .into_iter()
        .map(|letters| format!("letters:{letters}"))
        .collect()
}

fn plugins_text(count: usize) -> String {
    match count {
        0 => "Nothing set up yet".to_string(),
        1 => "1 plugin set up".to_string(),
        count => format!("{count} plugins set up"),
    }
}

fn backup_parts(file_name: &str) -> Option<(usize, u32, &str, &str, &str)> {
    let (date, rest) = file_name.split_once('-')?;
    let (time, _) = rest.split_once('-')?;
    if date.len() != 8 || time.len() != 6 {
        return None;
    }
    let month = date.get(4..6)?.parse::<usize>().ok()?.checked_sub(1)?;
    let day = date.get(6..8)?.parse::<u32>().ok()?;
    MONTHS.get(month)?;
    Some((
        month,
        day,
        date.get(0..4)?,
        time.get(0..2)?,
        time.get(2..4)?,
    ))
}

fn backup_day(file_name: &str) -> Option<String> {
    let (month, day, _, _, _) = backup_parts(file_name)?;
    Some(format!("{day} {}", MONTHS[month]))
}

fn backup_when(file_name: &str) -> Option<String> {
    let (month, day, year, hour, minute) = backup_parts(file_name)?;
    Some(format!("{day} {} {year}, {hour}:{minute}", MONTHS[month]))
}

fn backup_kind(file_name: &str) -> &'static str {
    if file_name.ends_with("-conflict.json") {
        "Saved when both sides had changes"
    } else {
        "Saved before sync replaced it"
    }
}

#[cfg(test)]
mod tests {
    use super::super::data::Incident;
    use super::*;
    use qol_platform::Os;
    use serde_json::json;

    fn profile(name: &str, active: bool, plugins: usize) -> Profile {
        Profile {
            name: name.to_string(),
            active,
            plugins,
        }
    }

    fn sync(configured: bool, health: Health) -> SyncStatus {
        SyncStatus {
            configured,
            repo_url: configured
                .then(|| "https://github.com/KMRH47/qol-tray-profiles.git".to_string()),
            health,
            pull_on_launch: true,
            push_on_change: true,
            has_github_token: configured,
            last_sync_at: Some("2026-10-05T10:00:00+00:00".to_string()),
            incident: None,
            last_error: None,
            backup_count: 9,
            conflict_count: 0,
            latest_backup_file: Some("20260811-103430-conflict.json".to_string()),
            github_connect: GitHubConnect::Idle,
            profile_choice: ProfileChoice::Made,
        }
    }

    fn snapshot(configured: bool) -> Snapshot {
        Snapshot {
            profiles: vec![profile("default", true, 11), profile("work", false, 1)],
            sync: sync(
                configured,
                if configured {
                    Health::Healthy
                } else {
                    Health::NotConfigured
                },
            ),
        }
    }

    fn page(snapshot: &Snapshot) -> Page<'_> {
        Page {
            snapshot,
            syncing: false,
            note: None,
            naming: false,
            now_secs: chrono::DateTime::parse_from_rfc3339("2026-10-05T10:04:00+00:00")
                .unwrap()
                .timestamp(),
        }
    }

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    fn unchosen(connect: GitHubConnect) -> SyncStatus {
        SyncStatus {
            github_connect: connect,
            profile_choice: ProfileChoice::Unasked,
            ..sync(false, Health::NotConfigured)
        }
    }

    #[test]
    fn the_profile_card_is_raised_until_a_choice_is_made() {
        let failed = || GitHubConnect::Failed {
            message: "no".to_string(),
        };
        for choice in [ProfileChoice::Unasked, ProfileChoice::Unanswered] {
            for connect in [GitHubConnect::Idle, failed()] {
                let sync = SyncStatus {
                    profile_choice: choice,
                    ..unchosen(connect.clone())
                };
                assert_eq!(
                    card_to_raise(&sync, Level::Main, &[]),
                    Some(Level::Choice),
                    "choice: {choice:?} connect: {connect:?}"
                );
                assert_eq!(card_to_raise(&sync, Level::Main, &[Level::Choice]), None);
                assert_eq!(card_to_raise(&sync, Level::Backups, &[]), None);
            }
        }
        let made = SyncStatus {
            profile_choice: ProfileChoice::Made,
            ..unchosen(GitHubConnect::Idle)
        };
        assert_eq!(card_to_raise(&made, Level::Main, &[]), None);
        let waiting = unchosen(GitHubConnect::Connecting);
        assert_eq!(card_to_raise(&waiting, Level::Main, &[]), None);
    }

    #[test]
    fn a_sign_in_with_several_profiles_raises_the_pick_card() {
        let sync = SyncStatus {
            github_connect: GitHubConnect::Choosing,
            ..sync(true, Health::Healthy)
        };

        assert_eq!(
            card_to_raise(&sync, Level::Main, &[Level::Choice]),
            Some(Level::Profiles)
        );
        assert_eq!(card_to_raise(&sync, Level::Main, &[Level::Profiles]), None);
    }

    #[test]
    fn a_pick_offers_every_profile_and_no_new_one() {
        let mut snapshot = snapshot(true);
        snapshot.sync.github_connect = GitHubConnect::Choosing;
        let rows = profile_rows(&page(&snapshot));

        assert_eq!(labels(&rows), ["profiles", "default", "work"]);
        assert_eq!(rows[0].detail, "pick the one this computer runs with");
        assert_eq!(rows[1].action, Some(Action::Use("default".to_string())));
        assert_eq!(rows[2].action, Some(Action::Use("work".to_string())));
    }

    #[test]
    fn the_sync_row_follows_the_profile_setup() {
        let cases = [
            (
                GitHubConnect::Choosing,
                "Signed in",
                Some(Action::OpenProfiles),
                Some(Word::CHOOSE),
            ),
            (GitHubConnect::Installing, "Installing plugins", None, None),
            (
                GitHubConnect::Incomplete {
                    message: "Not installed: plugin-a".to_string(),
                },
                "Some plugins are missing",
                Some(Action::InstallPlugins),
                Some(Word::RETRY),
            ),
        ];
        for (connect, label, action, verb) in cases {
            let sync = SyncStatus {
                github_connect: connect.clone(),
                ..sync(true, Health::Healthy)
            };
            let row = status_row(&sync, false, 0);
            assert_eq!(row.label, label, "connect: {connect:?}");
            assert_eq!(row.action, action, "connect: {connect:?}");
            assert_eq!(row.verb, verb, "connect: {connect:?}");
        }
    }

    #[test]
    fn the_first_question_offers_the_existing_profile_first() {
        let question = profile_question();

        assert_eq!(question.title().as_ref(), "your profile");
        assert_eq!(question.selected(), Some(ChoiceAnswer::Existing));
        let answers: Vec<_> = question
            .answers()
            .iter()
            .map(|answer| answer.label.as_ref())
            .collect();
        assert_eq!(answers, ["Use my existing profile", "Start fresh"]);
    }

    #[test]
    fn a_synced_page_reads_profile_then_sync_then_this_computer() {
        let snapshot = snapshot(true);
        let rows = main_rows(&page(&snapshot));
        assert_eq!(
            labels(&rows),
            [
                "profile",
                "Profile",
                "sync",
                "Synced 4 minutes ago",
                "Sync on start",
                "Sync after changes",
                "Stop syncing",
                "this computer",
                "Backups",
                "Export to a file",
                "Import from a file",
            ]
        );
        assert_eq!(rows[3].detail, "github.com/KMRH47/qol-tray-profiles");
        assert_eq!(rows[3].action, Some(Action::Sync));
        assert_eq!(rows[4].value, Value::Toggle(true));
        assert_eq!(
            rows[4].action,
            Some(Action::Auto {
                pull_on_launch: false,
                push_on_change: true,
            })
        );
        assert_eq!(rows[5].value, Value::Toggle(true));
        assert_eq!(
            rows[5].action,
            Some(Action::Auto {
                pull_on_launch: true,
                push_on_change: false,
            })
        );
        assert_eq!(
            rows[8].detail,
            "Saved before sync replaced anything · newest 11 Aug"
        );
        assert_eq!(
            rows[8].value,
            Value::Text("9".to_string(), SettingsValueTone::Normal)
        );
        assert!(rows[8].opens);
    }

    #[test]
    fn the_profile_row_shows_the_profile_in_use_with_its_letter() {
        let snapshot = snapshot(true);
        let rows = main_rows(&page(&snapshot));
        assert_eq!(
            rows[1].value,
            Value::Choice {
                word: "default".to_string(),
                art: "letters:D".to_string(),
            }
        );
        assert!(rows[1].opens);
        assert_eq!(rows[1].action, Some(Action::OpenProfiles));
    }

    #[test]
    fn an_unsynced_page_offers_connect_and_hides_the_sync_switches() {
        let snapshot = snapshot(false);
        let rows = main_rows(&page(&snapshot));
        assert!(!labels(&rows).contains(&"Sync on start"));
        assert!(!labels(&rows).contains(&"Sync after changes"));
        assert!(!labels(&rows).contains(&"Stop syncing"));
        assert_eq!(rows[3].label, "Not syncing");
        assert_eq!(rows[3].action, Some(Action::Connect));
        assert_eq!(rows[3].verb, Some(Word::CONNECT));
    }

    #[test]
    fn a_pending_sign_in_shows_the_code_and_opens_github() {
        let mut snapshot = snapshot(false);
        snapshot.sync.github_connect = GitHubConnect::Waiting {
            user_code: "WDJB-MJHT".to_string(),
            verification_uri: "https://github.com/login/device".to_string(),
        };
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Waiting for GitHub");
        assert_eq!(
            rows[3].detail,
            "Enter WDJB-MJHT at github.com/login/device. The code is copied."
        );
        assert_eq!(rows[3].action, Some(Action::VisitGitHub));
        assert_eq!(rows[3].launch, Some(Launch::link()));
        assert!(!rows[3].opens);
        snapshot.sync.github_connect = GitHubConnect::Connecting;
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Connecting to GitHub");
        assert!(rows[3].spinner);
    }

    #[test]
    fn a_failed_sign_in_says_why_and_offers_connect_again() {
        let mut snapshot = snapshot(false);
        snapshot.sync.github_connect = GitHubConnect::Failed {
            message: "The code expired.".to_string(),
        };
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Not syncing");
        assert_eq!(rows[3].detail, "The code expired.");
        assert_eq!(rows[3].dot, Some(Dot::Danger));
        assert_eq!(rows[3].action, Some(Action::Connect));
    }

    #[test]
    fn sync_trouble_turns_the_status_row_into_the_next_step() {
        let mut snapshot = snapshot(true);
        snapshot.sync.health = Health::Error;
        snapshot.sync.last_error = Some("GitHub refused the push".to_string());
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Sync failed");
        assert_eq!(rows[3].dot, Some(Dot::Danger));
        assert_eq!(rows[3].action, Some(Action::Sync));
        snapshot.sync.health = Health::Attention;
        snapshot.sync.incident = Some(Incident {
            message: "Another computer replaced your changes".to_string(),
        });
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Sync needs attention");
        assert_eq!(rows[3].action, Some(Action::OpenBackups));
    }

    #[test]
    fn a_setting_changed_on_both_computers_asks_for_a_pick() {
        let mut snapshot = snapshot(true);
        snapshot.sync.health = Health::Attention;
        snapshot.sync.conflict_count = 1;
        snapshot.sync.incident = Some(Incident {
            message: "1 setting(s) differ (local d28527c vs remote e56fa16)".to_string(),
        });
        let rows = main_rows(&page(&snapshot));
        assert_eq!(rows[3].label, "Sync is waiting on you");
        assert_eq!(
            rows[3].detail,
            "1 setting changed here and on another computer. Pick which to keep."
        );
        assert_eq!(rows[3].action, Some(Action::OpenReview));
        assert_eq!(rows[3].verb, Some(Word::REVIEW));
    }

    fn removeapp_conflict() -> Conflict {
        Conflict {
            file: "default/core/plugins.lock.json".to_string(),
            plugin: Some("qol-removeapp".to_string()),
            key_path: "plugins.qol-removeapp".to_string(),
            local: json!({"id": "qol-removeapp", "version": "0.67.1", "platforms": [Os::Linux.name(), Os::Macos.name()]}),
            remote: json!({"id": "qol-removeapp", "version": "0.79.2", "platforms": [Os::Linux.name(), Os::Macos.name(), Os::Windows.name()]}),
            local_edited: Some("2026-10-07T21:07:24+00:00".to_string()),
            remote_edited: Some("2026-10-18T17:16:47+00:00".to_string()),
        }
    }

    fn opacity_conflict() -> Conflict {
        Conflict {
            file: "default/core/plugin-configs/uid-alt-tab.json".to_string(),
            plugin: Some("uid-alt-tab".to_string()),
            key_path: "appearance.window_opacity".to_string(),
            local: json!(0.9),
            remote: json!(0.75),
            local_edited: Some("2026-10-19T08:00:00+00:00".to_string()),
            remote_edited: Some("2026-10-01T08:00:00+00:00".to_string()),
        }
    }

    #[test]
    fn review_names_each_setting_and_both_values_with_the_newer_picked() {
        let review = Review {
            conflicts: vec![removeapp_conflict(), opacity_conflict()],
            names: BTreeMap::from([
                ("qol-removeapp".to_string(), "Remove App".to_string()),
                ("uid-alt-tab".to_string(), "Alt Tab".to_string()),
            ]),
        };
        let picks = default_picks(&review.conflicts);
        assert_eq!(picks, [Side::Remote, Side::Mine]);
        let rows = review_rows(Some(&review), &picks);
        assert_eq!(
            labels(&rows),
            [
                "review",
                "Remove App version",
                "Alt Tab appearance window opacity",
                "Use these picks",
            ]
        );
        assert_eq!(
            rows[1].detail,
            "This computer 0.67.1 · GitHub 0.79.2 (newer)"
        );
        assert_eq!(
            rows[1].value,
            Value::Text("keep GitHub's".to_string(), SettingsValueTone::Normal)
        );
        assert_eq!(rows[1].action, Some(Action::Pick(0)));
        assert_eq!(rows[1].verb, Some(Word::SWITCH));
        assert_eq!(rows[2].detail, "This computer 0.9 (newer) · GitHub 0.75");
        assert_eq!(rows[3].action, Some(Action::Resolve));
        assert_eq!(rows[3].verb, Some(words::USE_PICKS));
    }

    #[test]
    fn review_falls_back_when_names_and_edit_times_are_missing() {
        let mut conflict = opacity_conflict();
        conflict.local_edited = None;
        let mut hotkeys = conflict.clone();
        hotkeys.file = "default/core/hotkeys.json".to_string();
        hotkeys.plugin = None;
        hotkeys.key_path = "toggle".to_string();
        hotkeys.local = json!("a long value that keeps going far past the forty character mark");
        let review = Review {
            conflicts: vec![conflict, hotkeys],
            names: BTreeMap::new(),
        };
        let picks = default_picks(&review.conflicts);
        assert_eq!(picks, [Side::Mine, Side::Mine]);
        let rows = review_rows(Some(&review), &picks);
        assert_eq!(rows[1].label, "Plugin appearance window opacity");
        assert_eq!(rows[1].detail, "This computer 0.9 · GitHub 0.75");
        assert_eq!(rows[2].label, "Hotkeys toggle");
        assert_eq!(
            rows[2].detail,
            "This computer a long value that keeps going far past… · GitHub 0.75"
        );
    }

    #[test]
    fn a_second_review_keeps_the_picks_already_made() {
        let earlier = [removeapp_conflict(), opacity_conflict()];
        let mut blur = opacity_conflict();
        blur.key_path = "appearance.blur".to_string();
        let again = [opacity_conflict(), blur, removeapp_conflict()];
        assert_eq!(
            carried_picks(&earlier, &[Side::Mine, Side::Remote], &again),
            [Side::Remote, Side::Mine, Side::Mine]
        );
    }

    #[test]
    fn review_reads_loading_and_settled_states() {
        assert_eq!(labels(&review_rows(None, &[])), ["review"]);
        let rows = review_rows(Some(&Review::default()), &[]);
        assert_eq!(labels(&rows), ["review", "All settled"]);
        assert_eq!(rows[1].action, None);
    }

    #[test]
    fn the_list_marks_the_profile_in_use_and_switches_to_the_others() {
        let snapshot = snapshot(true);
        let rows = profile_rows(&page(&snapshot));
        assert_eq!(
            labels(&rows),
            ["profiles", "default", "work", "New profile"]
        );
        assert_eq!(rows[1].detail, "11 plugins set up");
        assert!(matches!(&rows[1].value, Value::Choice { word, .. } if word == "in use here"));
        assert!(matches!(&rows[2].value, Value::Choice { word, .. } if word.is_empty()));
        assert_eq!(rows[1].action, None);
        assert_eq!(rows[2].detail, "1 plugin set up");
        assert_eq!(rows[2].action, Some(Action::Use("work".to_string())));
        assert_eq!(rows[2].verb, Some(Word::USE_HERE));
        assert_eq!(rows[3].value, Value::Chip);
    }

    #[test]
    fn naming_turns_new_profile_into_a_field_that_copies_the_profile_in_use() {
        let snapshot = snapshot(true);
        let mut page = page(&snapshot);
        page.naming = true;
        let rows = profile_rows(&page);
        let last = rows.last().unwrap();
        assert_eq!(last.value, Value::Name);
        assert_eq!(
            last.detail,
            "Type a name, then Enter. It starts as a copy of default."
        );
    }

    #[test]
    fn backups_read_their_date_and_why_they_were_saved() {
        let rows = backup_rows(Some(&[
            Backup {
                file_name: "20260811-103430-conflict.json".to_string(),
                size_bytes: 97_280,
                opens_with: Some("Visual Studio Code".to_string()),
            },
            Backup {
                file_name: "20260426-075742-pushed.json".to_string(),
                size_bytes: 7_900,
                opens_with: None,
            },
        ]));
        assert_eq!(
            labels(&rows),
            ["backups", "11 Aug 2026, 10:34", "26 Apr 2026, 07:57"]
        );
        assert_eq!(rows[1].detail, "Saved when both sides had changes");
        assert_eq!(rows[2].detail, "Saved before sync replaced it");
        assert_eq!(
            rows[1].launch,
            Some(Launch::file(
                "20260811-103430-conflict.json",
                Some("Visual Studio Code".to_string())
            ))
        );
        assert!(!rows[1].opens);
        assert_eq!(
            rows[1].action,
            Some(Action::LaunchBackup(
                "20260811-103430-conflict.json".to_string()
            ))
        );
    }
}
