use qol_gpui::Word;
use std::collections::BTreeSet;

use qol_config::text::plural;
use qol_gpui::settings_panel::SettingsValueTone;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PluginState {
    NotInstalled,
    Installed,
    Queued,
    Installing,
    UpdateQueued,
    Updating,
    Failed,
    Removing,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct Source {
    pub(super) repo: String,
    pub(super) builtin: bool,
    pub(super) index: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct CatalogPlugin {
    pub(super) id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) description: String,
    #[serde(default)]
    pub(super) available: Option<String>,
    #[serde(default)]
    pub(super) installed: Option<String>,
    pub(super) state: PluginState,
    #[serde(default)]
    pub(super) error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct Snapshot {
    #[serde(default)]
    pub(super) can_add_sources: bool,
    #[serde(default)]
    pub(super) sources: Vec<Source>,
    #[serde(default)]
    pub(super) plugins: Vec<CatalogPlugin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Plugins,
    Sources,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowAction {
    Install(String),
    Cancel(String),
    Remove(String),
    AddSource(String),
    RemoveSource(String),
}

impl RowAction {
    pub(super) fn attempt(&self) -> String {
        match self {
            Self::Install(id) => format!("install {id}"),
            Self::Cancel(id) => format!("cancel the install of {id}"),
            Self::Remove(id) => format!("remove {id}"),
            Self::AddSource(repo) => format!("add {repo}"),
            Self::RemoveSource(repo) => format!("remove {repo}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Enter {
    OpenSources,
    StartAdd,
    CommitAdd,
    Run(RowAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowKind {
    Header,
    Item,
    Add,
    Field,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) kind: RowKind,
    pub(super) label: String,
    pub(super) description: Option<String>,
    pub(super) value: Option<String>,
    pub(super) tone: SettingsValueTone,
    pub(super) spinner: bool,
    pub(super) affordance: Option<Word>,
    pub(super) enter: Option<(Enter, Word)>,
    pub(super) delete: Option<(RowAction, Word)>,
}

impl Row {
    fn new(kind: RowKind, label: impl Into<String>, description: Option<String>) -> Self {
        Self {
            kind,
            label: label.into(),
            description,
            value: None,
            tone: SettingsValueTone::Normal,
            spinner: false,
            affordance: None,
            enter: None,
            delete: None,
        }
    }

    fn header(title: &str, colophon: &str) -> Self {
        Self::new(RowKind::Header, title, Some(colophon.to_string()))
    }

    fn item(label: impl Into<String>, description: Option<String>) -> Self {
        Self::new(RowKind::Item, label, description)
    }

    fn value(mut self, value: impl Into<String>, tone: SettingsValueTone) -> Self {
        self.value = Some(value.into());
        self.tone = tone;
        self
    }

    fn spinner(mut self) -> Self {
        self.spinner = true;
        self
    }

    fn affordance(mut self, label: Word) -> Self {
        self.affordance = Some(label);
        self
    }

    /// Whether enter opens a deeper level, so the row ends in the open part.
    pub(super) fn opens(&self) -> bool {
        matches!(self.enter, Some((Enter::OpenSources, _)))
    }

    fn enter(mut self, enter: Enter, verb: Word) -> Self {
        self.enter = Some((enter, verb));
        self
    }

    fn delete(mut self, action: RowAction, verb: Word) -> Self {
        self.delete = Some((action, verb));
        self
    }
}

pub(super) struct Visit<'a> {
    pub(super) requested: &'a [String],
    pub(super) seen: &'a BTreeSet<String>,
}

pub(super) fn plugin_rows(snapshot: &Snapshot, visit: &Visit<'_>) -> Vec<Row> {
    let mut rows = vec![Row::header("sources", "where plugins come from.")];
    rows.push(
        Row::item(
            "Plugin sources",
            Some(plural(snapshot.sources.len(), "source", "sources")),
        )
        .enter(Enter::OpenSources, Word::OPEN),
    );

    let mut not_installed = snapshot
        .plugins
        .iter()
        .filter(|plugin| state_of(plugin, visit) == PluginState::NotInstalled)
        .collect::<Vec<_>>();
    not_installed.sort_by_key(|plugin| plugin.name.to_lowercase());
    if !not_installed.is_empty() {
        rows.push(Row::header("not installed", "offered by your sources."));
        rows.extend(not_installed.into_iter().map(not_installed_row));
    }

    rows.push(Row::header("installed", "running on this computer."));
    rows.extend(
        snapshot
            .plugins
            .iter()
            .filter(|plugin| in_queue(plugin.state))
            .map(|plugin| installed_row(plugin, visit)),
    );
    let mut sent = snapshot
        .plugins
        .iter()
        .filter(|plugin| awaits_answer(plugin.state) && visit.requested.contains(&plugin.id))
        .collect::<Vec<_>>();
    sent.sort_by_key(|plugin| visit.requested.iter().position(|id| *id == plugin.id));
    rows.extend(sent.into_iter().map(|plugin| installed_row(plugin, visit)));
    let mut rest = snapshot
        .plugins
        .iter()
        .filter(|plugin| {
            let state = state_of(plugin, visit);
            state != PluginState::NotInstalled && !in_queue(state)
        })
        .collect::<Vec<_>>();
    rest.sort_by_key(|plugin| plugin.name.to_lowercase());
    rows.extend(rest.into_iter().map(|plugin| installed_row(plugin, visit)));
    rows
}

pub(super) fn source_rows(snapshot: &Snapshot, naming: bool) -> Vec<Row> {
    let mut rows = Vec::new();
    if snapshot.can_add_sources {
        rows.push(if naming {
            Row::new(
                RowKind::Field,
                "New source",
                Some("Type a GitHub repository like owner/repo, then press Enter.".to_string()),
            )
            .enter(Enter::CommitAdd, Word::ADD)
        } else {
            Row::new(RowKind::Add, "+ Add source", None).enter(Enter::StartAdd, Word::ADD)
        });
    }
    rows.extend(snapshot.sources.iter().map(|source| {
        let row = source_row(source);
        if source.builtin || !snapshot.can_add_sources {
            row
        } else {
            row.delete(RowAction::RemoveSource(source.repo.clone()), Word::REMOVE)
        }
    }));
    rows
}

fn in_queue(state: PluginState) -> bool {
    being_installed(state) || matches!(state, PluginState::UpdateQueued | PluginState::Updating)
}

fn being_installed(state: PluginState) -> bool {
    matches!(state, PluginState::Queued | PluginState::Installing)
}

#[derive(Debug, Default)]
pub(super) struct NewInstalls {
    ids: BTreeSet<String>,
    watching: bool,
}

impl NewInstalls {
    pub(super) fn ids(&self) -> &BTreeSet<String> {
        &self.ids
    }

    pub(super) fn insert(&mut self, id: String) {
        if self.watching {
            self.ids.insert(id);
        }
    }

    pub(super) fn observe(&mut self, snapshot: &Snapshot) {
        if !self.watching {
            return;
        }
        self.ids.extend(
            snapshot
                .plugins
                .iter()
                .filter(|plugin| being_installed(plugin.state))
                .map(|plugin| plugin.id.clone()),
        );
    }

    pub(super) fn watch(&mut self, watching: bool) {
        self.watching = watching;
        if !watching {
            self.forget();
        }
    }

    pub(super) fn forget(&mut self) {
        self.ids.clear();
    }
}

fn awaits_answer(state: PluginState) -> bool {
    matches!(state, PluginState::NotInstalled | PluginState::Failed)
}

fn source_row(source: &Source) -> Row {
    let origin = match &source.index {
        Some(url) => format!("Verified catalog, {}", url.trim_start_matches("https://")),
        None => format!("From GitHub, {}", source.repo),
    };
    let row = Row::item(&source.repo, Some(origin));
    if source.builtin {
        row.value("default", SettingsValueTone::Normal)
    } else {
        row
    }
}

fn not_installed_row(plugin: &CatalogPlugin) -> Row {
    Row::item(&plugin.name, description(plugin))
        .value(
            plugin.available.clone().unwrap_or_default(),
            SettingsValueTone::Normal,
        )
        .affordance(Word::INSTALL)
        .enter(
            Enter::Run(RowAction::Install(plugin.id.clone())),
            Word::INSTALL,
        )
}

fn installed_row(plugin: &CatalogPlugin, visit: &Visit<'_>) -> Row {
    let id = plugin.id.clone();
    match state_of(plugin, visit) {
        PluginState::Queued => Row::item(&plugin.name, description(plugin))
            .value("Waiting", SettingsValueTone::Muted)
            .delete(RowAction::Cancel(id), Word::CANCEL),
        PluginState::Installing => Row::item(&plugin.name, description(plugin))
            .value("Installing", SettingsValueTone::Muted)
            .spinner(),
        PluginState::UpdateQueued => {
            Row::item(&plugin.name, description(plugin)).value("Waiting", SettingsValueTone::Muted)
        }
        PluginState::Updating => Row::item(&plugin.name, description(plugin))
            .value("Updating", SettingsValueTone::Muted)
            .spinner(),
        PluginState::Removing => Row::item(&plugin.name, description(plugin))
            .value("Removing", SettingsValueTone::Muted)
            .spinner(),
        PluginState::Failed if plugin.installed.is_some() => Row::item(
            &plugin.name,
            plugin.error.clone().or_else(|| description(plugin)),
        )
        .value(
            plugin.installed.clone().unwrap_or_default(),
            SettingsValueTone::Normal,
        )
        .affordance(Word::REMOVE)
        .delete(RowAction::Remove(id), Word::REMOVE),
        PluginState::Failed => Row::item(&plugin.name, plugin.error.clone())
            .value("Could not install", SettingsValueTone::Danger)
            .affordance(Word::RETRY)
            .enter(Enter::Run(RowAction::Install(id)), Word::RETRY),
        PluginState::Installed | PluginState::NotInstalled => {
            let row = Row::item(&plugin.name, description(plugin));
            let version = plugin.installed.clone().unwrap_or_default();
            if visit.seen.contains(&plugin.id) {
                row.value(format!("Installed {version}"), SettingsValueTone::Success)
            } else {
                row.value(version, SettingsValueTone::Normal)
                    .affordance(Word::REMOVE)
                    .delete(RowAction::Remove(id), Word::REMOVE)
            }
        }
    }
}

fn description(plugin: &CatalogPlugin) -> Option<String> {
    (!plugin.description.is_empty()).then(|| plugin.description.clone())
}

fn state_of(plugin: &CatalogPlugin, visit: &Visit<'_>) -> PluginState {
    if awaits_answer(plugin.state) && visit.requested.contains(&plugin.id) {
        PluginState::Queued
    } else {
        plugin.state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(id: &str, name: &str, state: PluginState) -> CatalogPlugin {
        CatalogPlugin {
            id: id.to_string(),
            name: name.to_string(),
            description: format!("{name} plugin"),
            available: Some("1.2.0".to_string()),
            installed: (!matches!(
                state,
                PluginState::NotInstalled | PluginState::Queued | PluginState::Failed
            ))
            .then(|| "1.1.0".to_string()),
            state,
            error: None,
        }
    }

    fn snapshot(plugins: Vec<CatalogPlugin>) -> Snapshot {
        Snapshot {
            can_add_sources: true,
            sources: vec![
                Source {
                    repo: "qol-tools/qol".to_string(),
                    builtin: true,
                    index: Some("https://qol-tools.github.io/qol/plugins/index.json".to_string()),
                },
                Source {
                    repo: "me/tools".to_string(),
                    builtin: false,
                    index: None,
                },
            ],
            plugins,
        }
    }

    fn rows(snapshot: &Snapshot, requested: &[String], seen: &BTreeSet<String>) -> Vec<Row> {
        plugin_rows(snapshot, &Visit { requested, seen })
    }

    fn labels(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    fn row<'a>(rows: &'a [Row], label: &str) -> &'a Row {
        rows.iter()
            .find(|row| row.label == label)
            .unwrap_or_else(|| panic!("no row {label}"))
    }

    #[test]
    fn groups_hold_sources_then_not_installed_then_the_queue_and_the_rest() {
        let snapshot = snapshot(vec![
            plugin("installing", "Shot", PluginState::Installing),
            plugin("queued", "Bluetooth", PluginState::Queued),
            plugin("voice", "Voice", PluginState::NotInstalled),
            plugin("lights", "Lights", PluginState::Installed),
            plugin("alt", "alt-tab", PluginState::NotInstalled),
            plugin("failed", "Controllers", PluginState::Failed),
            plugin("removing", "Memory", PluginState::Removing),
        ]);
        let rows = rows(&snapshot, &[], &BTreeSet::new());
        assert_eq!(
            labels(&rows),
            [
                "sources",
                "Plugin sources",
                "not installed",
                "alt-tab",
                "Voice",
                "installed",
                "Shot",
                "Bluetooth",
                "Controllers",
                "Lights",
                "Memory",
            ]
        );
        let headers = rows
            .iter()
            .filter(|row| row.kind == RowKind::Header)
            .map(|row| (row.label.as_str(), row.description.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            headers,
            [
                ("sources", Some("where plugins come from.")),
                ("not installed", Some("offered by your sources.")),
                ("installed", Some("running on this computer.")),
            ]
        );
    }

    #[test]
    fn the_not_installed_group_hides_when_empty() {
        let snapshot = snapshot(vec![plugin("lights", "Lights", PluginState::Installed)]);
        let rows = rows(&snapshot, &[], &BTreeSet::new());
        assert_eq!(
            labels(&rows),
            ["sources", "Plugin sources", "installed", "Lights"]
        );
    }

    #[test]
    fn one_row_counts_the_sources_and_opens_their_page() {
        let mut snapshot = snapshot(Vec::new());
        let sources = |snapshot: &Snapshot| {
            row(&rows(snapshot, &[], &BTreeSet::new()), "Plugin sources").clone()
        };
        let both = sources(&snapshot);
        assert_eq!(both.description.as_deref(), Some("2 sources"));
        assert_eq!(both.value, None);
        assert_eq!(both.enter, Some((Enter::OpenSources, Word::OPEN)));
        snapshot.sources.truncate(1);
        assert_eq!(sources(&snapshot).description.as_deref(), Some("1 source"));
    }

    #[test]
    fn source_rows_name_the_repo_and_its_origin() {
        let rows = source_rows(&snapshot(Vec::new()), false);
        let builtin = row(&rows, "qol-tools/qol");
        assert_eq!(
            builtin.description.as_deref(),
            Some("Verified catalog, qol-tools.github.io/qol/plugins/index.json")
        );
        assert_eq!(builtin.value.as_deref(), Some("default"));
        assert_eq!(builtin.enter, None);
        assert_eq!(builtin.delete, None);
        let user = row(&rows, "me/tools");
        assert_eq!(user.value, None);
        assert_eq!(user.enter, None);
    }

    #[test]
    fn every_state_has_its_words_tone_and_keys() {
        let mut failed = plugin("failed", "Controllers", PluginState::Failed);
        failed.error = Some("The download stopped".to_string());
        let mut stuck = plugin("stuck", "Display", PluginState::Failed);
        stuck.installed = Some("1.1.0".to_string());
        stuck.error = Some("Uninstall failed".to_string());
        let snapshot = snapshot(vec![
            stuck,
            plugin("voice", "Voice", PluginState::NotInstalled),
            plugin("queued", "Bluetooth", PluginState::Queued),
            plugin("installing", "Shot", PluginState::Installing),
            plugin("update-queued", "Keyremap", PluginState::UpdateQueued),
            plugin("updating", "Monitor", PluginState::Updating),
            failed,
            plugin("removing", "Memory", PluginState::Removing),
            plugin("lights", "Lights", PluginState::Installed),
            plugin("sound", "Sound", PluginState::Installed),
        ]);
        let seen = BTreeSet::from(["sound".to_string()]);
        let rows = rows(&snapshot, &[], &seen);
        let cases = [
            (
                "Voice",
                "1.2.0",
                SettingsValueTone::Normal,
                false,
                Some(Word::INSTALL),
                Some((
                    Enter::Run(RowAction::Install("voice".into())),
                    Word::INSTALL,
                )),
                None,
            ),
            (
                "Bluetooth",
                "Waiting",
                SettingsValueTone::Muted,
                false,
                None,
                None,
                Some((RowAction::Cancel("queued".into()), Word::CANCEL)),
            ),
            (
                "Shot",
                "Installing",
                SettingsValueTone::Muted,
                true,
                None,
                None,
                None,
            ),
            (
                "Keyremap",
                "Waiting",
                SettingsValueTone::Muted,
                false,
                None,
                None,
                None,
            ),
            (
                "Monitor",
                "Updating",
                SettingsValueTone::Muted,
                true,
                None,
                None,
                None,
            ),
            (
                "Controllers",
                "Could not install",
                SettingsValueTone::Danger,
                false,
                Some(Word::RETRY),
                Some((Enter::Run(RowAction::Install("failed".into())), Word::RETRY)),
                None,
            ),
            (
                "Display",
                "1.1.0",
                SettingsValueTone::Normal,
                false,
                Some(Word::REMOVE),
                None,
                Some((RowAction::Remove("stuck".into()), Word::REMOVE)),
            ),
            (
                "Memory",
                "Removing",
                SettingsValueTone::Muted,
                true,
                None,
                None,
                None,
            ),
            (
                "Lights",
                "1.1.0",
                SettingsValueTone::Normal,
                false,
                Some(Word::REMOVE),
                None,
                Some((RowAction::Remove("lights".into()), Word::REMOVE)),
            ),
            (
                "Sound",
                "Installed 1.1.0",
                SettingsValueTone::Success,
                false,
                None,
                None,
                None,
            ),
        ];
        for (label, value, tone, spinner, affordance, enter, delete) in cases {
            let row = row(&rows, label);
            assert_eq!(row.value.as_deref(), Some(value), "{label}");
            assert_eq!(row.tone, tone, "{label}");
            assert_eq!(row.spinner, spinner, "{label}");
            assert_eq!(row.affordance, affordance, "{label}");
            assert_eq!(row.enter, enter, "{label}");
            assert_eq!(row.delete, delete, "{label}");
        }
        assert_eq!(
            row(&rows, "Controllers").description.as_deref(),
            Some("The download stopped")
        );
        assert_eq!(
            row(&rows, "Voice").description.as_deref(),
            Some("Voice plugin")
        );
        assert_eq!(
            row(&rows, "Display").description.as_deref(),
            Some("Uninstall failed")
        );
    }

    #[test]
    fn an_install_leaves_the_group_and_the_next_plugin_takes_the_cursor() {
        let snapshot = snapshot(vec![
            plugin("alt", "Alt Tab", PluginState::NotInstalled),
            plugin("bt", "Bluetooth", PluginState::NotInstalled),
            plugin("cli", "CLI Sessions", PluginState::NotInstalled),
            plugin("lights", "Lights", PluginState::Installed),
        ]);
        let seen = BTreeSet::new();
        let before = rows(&snapshot, &[], &seen);
        let cursor = before
            .iter()
            .position(|row| row.label == "Alt Tab")
            .unwrap();

        let requested = vec!["alt".to_string()];
        let after = rows(&snapshot, &requested, &seen);
        assert_eq!(after[cursor].label, "Bluetooth");

        let requested = vec!["alt".to_string(), "bt".to_string()];
        let after = rows(&snapshot, &requested, &seen);
        assert_eq!(after[cursor].label, "CLI Sessions");
        let installed = after
            .iter()
            .skip_while(|row| row.label != "installed")
            .skip(1)
            .map(|row| (row.label.as_str(), row.value.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(
            installed,
            [
                ("Alt Tab", Some("Waiting")),
                ("Bluetooth", Some("Waiting")),
                ("Lights", Some("1.1.0")),
            ]
        );
    }

    enum Step {
        Watch(bool),
        Leave,
        Request,
        Poll(PluginState, Option<&'static str>),
    }

    fn shot(state: PluginState, installed: Option<&str>) -> Snapshot {
        snapshot(vec![CatalogPlugin {
            installed: installed.map(str::to_string),
            ..plugin("shot", "Shot", state)
        }])
    }

    fn assert_shot_reads_installed(cases: &[(&str, &[Step], bool)]) {
        for (case, steps, reads_installed) in cases {
            let mut installs = NewInstalls::default();
            for step in *steps {
                match step {
                    Step::Watch(watching) => installs.watch(*watching),
                    Step::Leave => installs.forget(),
                    Step::Request => installs.insert("shot".to_string()),
                    Step::Poll(state, installed) => installs.observe(&shot(*state, *installed)),
                }
            }
            let done = shot(PluginState::Installed, Some("1.2.0"));
            installs.observe(&done);
            let rows = rows(&done, &[], installs.ids());
            let row = row(&rows, "Shot");
            let (value, delete) = if *reads_installed {
                ("Installed 1.2.0", None)
            } else {
                (
                    "1.2.0",
                    Some((RowAction::Remove("shot".into()), Word::REMOVE)),
                )
            };
            assert_eq!(row.value.as_deref(), Some(value), "{case}");
            assert_eq!(row.delete, delete, "{case}");
        }
    }

    #[test]
    fn an_update_keeps_remove_and_only_a_new_plugin_reads_installed() {
        use PluginState::{Installing, Queued, UpdateQueued, Updating};
        use Step::{Poll, Watch};
        assert_shot_reads_installed(&[
            (
                "an update waiting",
                &[Watch(true), Poll(UpdateQueued, Some("1.1.0"))],
                false,
            ),
            (
                "an update running",
                &[Watch(true), Poll(Updating, Some("1.1.0"))],
                false,
            ),
            (
                "an update read while its folder is swapped",
                &[
                    Watch(true),
                    Poll(UpdateQueued, Some("1.1.0")),
                    Poll(Updating, None),
                ],
                false,
            ),
            (
                "a new plugin waiting then installing",
                &[Watch(true), Poll(Queued, None), Poll(Installing, None)],
                true,
            ),
            (
                "a new plugin whose files landed before its job ended",
                &[Watch(true), Poll(Installing, Some("1.2.0"))],
                true,
            ),
        ]);
    }

    #[test]
    fn installed_lasts_only_while_someone_watches() {
        use PluginState::{Installed, Installing};
        use Step::{Leave, Poll, Request, Watch};
        assert_shot_reads_installed(&[
            (
                "watched to the end",
                &[Watch(true), Poll(Installing, None)],
                true,
            ),
            ("requested on this page", &[Watch(true), Request], true),
            ("never watched", &[Poll(Installing, None)], false),
            ("requested without focus", &[Request], false),
            (
                "the window closed before it finished",
                &[Watch(true), Poll(Installing, None), Watch(false)],
                false,
            ),
            (
                "requested, then the window closed",
                &[Watch(true), Request, Watch(false)],
                false,
            ),
            (
                "finished while the window was closed",
                &[
                    Watch(true),
                    Poll(Installing, None),
                    Watch(false),
                    Poll(Installing, None),
                    Poll(Installed, Some("1.2.0")),
                    Watch(true),
                ],
                false,
            ),
            (
                "the window reopened before it finished",
                &[
                    Watch(true),
                    Poll(Installing, None),
                    Watch(false),
                    Watch(true),
                    Poll(Installing, None),
                ],
                true,
            ),
            (
                "the page was left after it finished",
                &[
                    Watch(true),
                    Poll(Installing, None),
                    Poll(Installed, Some("1.2.0")),
                    Leave,
                ],
                false,
            ),
            (
                "the page was left and found it still installing",
                &[
                    Watch(true),
                    Poll(Installing, None),
                    Leave,
                    Poll(Installing, None),
                ],
                true,
            ),
        ]);
    }

    #[test]
    fn sent_installs_follow_the_queue_qol_tray_already_reported() {
        let snapshot = snapshot(vec![
            plugin("voice", "Voice", PluginState::NotInstalled),
            plugin("queued", "Bluetooth", PluginState::Queued),
            plugin("failed", "Controllers", PluginState::Failed),
            plugin("done", "Display", PluginState::Installed),
        ]);
        let requested = vec![
            "failed".to_string(),
            "voice".to_string(),
            "done".to_string(),
        ];
        let rows = rows(&snapshot, &requested, &BTreeSet::new());
        assert_eq!(
            labels(&rows),
            [
                "sources",
                "Plugin sources",
                "installed",
                "Bluetooth",
                "Controllers",
                "Voice",
                "Display",
            ]
        );
        assert_eq!(row(&rows, "Controllers").value.as_deref(), Some("Waiting"));
    }

    #[test]
    fn the_sources_page_starts_with_the_add_row() {
        let snapshot = snapshot(Vec::new());
        let rows = source_rows(&snapshot, false);
        assert_eq!(labels(&rows), ["+ Add source", "qol-tools/qol", "me/tools"]);
        assert_eq!(rows[0].kind, RowKind::Add);
        assert_eq!(rows[0].enter, Some((Enter::StartAdd, Word::ADD)));
        assert_eq!(rows[1].value.as_deref(), Some("default"));
        assert_eq!(rows[1].enter, None);
        assert_eq!(rows[1].delete, None);
        assert_eq!(
            rows[2].description.as_deref(),
            Some("From GitHub, me/tools")
        );
        assert_eq!(
            rows[2].delete,
            Some((RowAction::RemoveSource("me/tools".into()), Word::REMOVE))
        );

        let typing = source_rows(&snapshot, true);
        assert_eq!(typing[0].kind, RowKind::Field);
        assert_eq!(typing[0].enter, Some((Enter::CommitAdd, Word::ADD)));
        assert_eq!(typing.len(), rows.len());
    }

    #[test]
    fn the_sources_page_only_lists_sources_while_adding_is_off() {
        let mut snapshot = snapshot(Vec::new());
        snapshot.can_add_sources = false;
        let rows = source_rows(&snapshot, false);
        assert_eq!(labels(&rows), ["qol-tools/qol", "me/tools"]);
        assert!(rows.iter().all(|row| row.delete.is_none()));
    }

    #[test]
    fn the_payload_parses_every_state() {
        let snapshot: Snapshot = serde_json::from_str(
            r#"{
                "revalidating": false,
                "sources": [{ "repo": "qol-tools/qol", "builtin": true }],
                "plugins": [
                    { "id": "a", "name": "A", "description": "", "available": "1.0.0", "installed": null, "state": "not_installed", "error": null },
                    { "id": "b", "name": "B", "description": "", "available": "1.0.0", "installed": "1.0.0", "state": "installed", "error": null },
                    { "id": "c", "name": "C", "description": "", "available": "1.0.0", "installed": null, "state": "queued", "error": null },
                    { "id": "d", "name": "D", "description": "", "available": "1.0.0", "installed": null, "state": "installing", "error": null },
                    { "id": "g", "name": "G", "description": "", "available": "1.1.0", "installed": "1.0.0", "state": "update_queued", "error": null },
                    { "id": "h", "name": "H", "description": "", "available": "1.1.0", "installed": "1.0.0", "state": "updating", "error": null },
                    { "id": "e", "name": "E", "description": "", "available": "1.0.0", "installed": null, "state": "failed", "error": "no asset" },
                    { "id": "f", "name": "F", "description": "", "available": null, "installed": "1.0.0", "state": "removing", "error": null }
                ]
            }"#,
        )
        .unwrap();
        let states = snapshot
            .plugins
            .iter()
            .map(|plugin| plugin.state)
            .collect::<Vec<_>>();
        assert_eq!(
            states,
            [
                PluginState::NotInstalled,
                PluginState::Installed,
                PluginState::Queued,
                PluginState::Installing,
                PluginState::UpdateQueued,
                PluginState::Updating,
                PluginState::Failed,
                PluginState::Removing,
            ]
        );
        assert_eq!(snapshot.sources[0].repo, "qol-tools/qol");
    }
}
