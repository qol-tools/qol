use std::path::PathBuf;
use std::sync::Arc;

use crate::discovery;
use qol_frecency::ranking::{RankKey, Ranking};
use qol_plugin_api::launcher_actions::ActionEntry;
use qol_plugin_api::launcher_flows::FlowEntry;

use super::search::{
    self, EntrySlices, Fuzziness, ResultItem, ResultSource, Row, Scored, SearchMode,
};
#[cfg(debug_assertions)]
use super::trace::{self, FilterSample};

const MAX_FILTER_HISTORY: usize = 16;
const MOST_USED_LIMIT: usize = 8;
pub const RECENT_LIMIT: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BeforeTyping {
    pub apps: bool,
    pub files: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct FilterKey {
    query: String,
    mode: SearchMode,
    fuzziness: Fuzziness,
}

pub struct EntryStore {
    app_entries: Arc<Vec<discovery::AppEntry>>,
    file_entries: Arc<Vec<discovery::FileEntry>>,
    flow_entries: Arc<Vec<FlowEntry>>,
    action_entries: Arc<Vec<ActionEntry>>,
    cache: Vec<Scored>,
    cache_key: Option<FilterKey>,
    filter_history: Vec<(FilterKey, Vec<Scored>)>,
    ranking: Ranking,
    recent_entries: Vec<discovery::FileEntry>,
    before_typing: BeforeTyping,
}

impl EntryStore {
    pub fn new(
        app_entries: Arc<Vec<discovery::AppEntry>>,
        file_entries: Arc<Vec<discovery::FileEntry>>,
        flow_entries: Arc<Vec<FlowEntry>>,
        action_entries: Arc<Vec<ActionEntry>>,
    ) -> Self {
        let usage_path = qol_frecency::default_store_path(qol_conventions::launcher::WINDOW_TITLE);
        discovery::legacy_store::move_legacy_store(&usage_path);
        let raises_path = usage_path.with_file_name(qol_conventions::launcher::BOOSTS_FILE_NAME);
        Self {
            app_entries,
            file_entries,
            flow_entries,
            action_entries,
            cache: Vec::new(),
            cache_key: None,
            filter_history: Vec::new(),
            ranking: Ranking::load(usage_path, raises_path),
            recent_entries: Vec::new(),
            before_typing: BeforeTyping::default(),
        }
    }

    pub fn set_before_typing(&mut self, before_typing: BeforeTyping) {
        if self.before_typing != before_typing {
            self.before_typing = before_typing;
            self.invalidate_cache();
        }
    }

    pub fn set_recent_files(&mut self, paths: Vec<PathBuf>) {
        let recent: Vec<discovery::FileEntry> = paths
            .into_iter()
            .take(RECENT_LIMIT)
            .filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(discovery::FileEntry { name, path })
            })
            .collect();
        if self.recent_entries != recent {
            self.recent_entries = recent;
            self.invalidate_cache();
        }
    }

    pub fn ensure_filtered(&mut self, query: &str, mode: SearchMode, fuzziness: Fuzziness) {
        let key = FilterKey {
            query: query.to_owned(),
            mode,
            fuzziness,
        };
        if self.cache_key.as_ref() == Some(&key) {
            return;
        }
        #[cfg(debug_assertions)]
        let started = std::time::Instant::now();
        #[cfg(debug_assertions)]
        trace::reset_counters();

        if let Some(prev_key) = self.cache_key.take() {
            let prev_results = std::mem::take(&mut self.cache);
            if self.filter_history.len() >= MAX_FILTER_HISTORY {
                self.filter_history.remove(0);
            }
            self.filter_history.push((prev_key, prev_results));
        }

        if let Some(idx) = self.filter_history.iter().position(|(k, _)| k == &key) {
            let (_, results) = self.filter_history.remove(idx);
            #[cfg(debug_assertions)]
            let result_count = results.len();
            self.cache = results;
            self.cache_key = Some(key);
            #[cfg(debug_assertions)]
            trace::filter(FilterSample {
                path: "history_cache",
                query,
                mode,
                fuzziness,
                app_count: self.app_entries.len(),
                file_count: self.file_entries.len(),
                candidate_count: result_count,
                result_count,
                elapsed_us: started.elapsed().as_micros(),
            });
            return;
        }

        let incremental = self
            .filter_history
            .last()
            .map(|(prev, _)| Self::can_incremental_filter(prev, &key))
            .unwrap_or(false);
        #[cfg(debug_assertions)]
        let (path, candidate_count) = if incremental {
            (
                "incremental",
                self.filter_history
                    .last()
                    .map(|(_, results)| results.len())
                    .unwrap_or(0),
            )
        } else {
            (
                "full",
                match mode {
                    SearchMode::Apps => self.app_entries.len(),
                    SearchMode::Files => self.file_entries.len(),
                },
            )
        };

        self.cache = if incremental {
            let (_, previous) = self.filter_history.last().unwrap();
            let mut rows: Vec<Row> = previous.iter().map(Scored::row).collect();
            rows.sort_unstable();
            search::filtered(self.entries(), rows, query, fuzziness, &self.ranking)
        } else {
            self.filtered_full(query, mode, fuzziness)
        };
        self.cache_key = Some(key);
        #[cfg(debug_assertions)]
        trace::filter(FilterSample {
            path,
            query,
            mode,
            fuzziness,
            app_count: self.app_entries.len(),
            file_count: self.file_entries.len(),
            candidate_count,
            result_count: self.cache.len(),
            elapsed_us: started.elapsed().as_micros(),
        });
    }

    pub fn results(&self) -> &[Scored] {
        &self.cache
    }

    pub fn get(&self, index: usize) -> Option<&Scored> {
        self.cache.get(index)
    }

    pub fn searchable(&self, mode: SearchMode) -> bool {
        match mode {
            SearchMode::Apps => !self.app_entries.is_empty(),
            SearchMode::Files => !self.file_entries.is_empty(),
        }
    }

    pub fn result_count(&self) -> usize {
        self.cache.len()
    }

    pub fn replace_entries(
        &mut self,
        app_entries: Arc<Vec<discovery::AppEntry>>,
        file_entries: Arc<Vec<discovery::FileEntry>>,
        flow_entries: Arc<Vec<FlowEntry>>,
        action_entries: Arc<Vec<ActionEntry>>,
    ) {
        if Arc::ptr_eq(&self.app_entries, &app_entries)
            && Arc::ptr_eq(&self.file_entries, &file_entries)
            && Arc::ptr_eq(&self.flow_entries, &flow_entries)
            && Arc::ptr_eq(&self.action_entries, &action_entries)
        {
            return;
        }
        self.app_entries = app_entries;
        self.file_entries = file_entries;
        self.flow_entries = flow_entries;
        self.action_entries = action_entries;
        self.cache.clear();
        self.cache_key = None;
        self.filter_history.clear();
    }

    pub fn flow_entry(&self, plugin_id: &str) -> Option<FlowEntry> {
        self.flow_entries
            .iter()
            .find(|entry| entry.plugin_id == plugin_id)
            .cloned()
    }

    pub fn name(&self, scored: &Scored) -> &str {
        let Row { source, index } = scored.row();
        match source {
            ResultSource::App => &self.app_entries[index].name,
            ResultSource::File => &self.file_entries[index].name,
            ResultSource::Recent => &self.recent_entries[index].name,
            ResultSource::Flow => &self.flow_entries[index].title,
            ResultSource::Action => &self.action_entries[index].label,
        }
    }

    pub fn rank_key(&self, scored: &Scored) -> Option<RankKey> {
        Some(RankKey::of(&self.item(scored)?))
    }

    pub fn item(&self, scored: &Scored) -> Option<ResultItem<'_>> {
        self.entries().item(scored.row())
    }

    fn entries(&self) -> EntrySlices<'_> {
        EntrySlices {
            apps: &self.app_entries,
            files: &self.file_entries,
            recent: &self.recent_entries,
            flows: &self.flow_entries,
            actions: &self.action_entries,
        }
    }

    fn can_incremental_filter(previous: &FilterKey, next: &FilterKey) -> bool {
        let previous_hint = search::extension_hint(&previous.query);
        previous.mode == next.mode
            && previous.fuzziness == next.fuzziness
            && !previous.query.trim().is_empty()
            && next.query.starts_with(&previous.query)
            && (previous_hint.is_none() || previous_hint == search::extension_hint(&next.query))
    }

    pub fn step_selected(
        &mut self,
        selected: usize,
        up: bool,
        query: &str,
        mode: SearchMode,
        fuzziness: Fuzziness,
    ) -> Option<usize> {
        let scored = *self.get(selected)?;
        let key = self.rank_key(&scored)?;
        self.ranking.step(key, &self.cache, selected, up)?;
        self.invalidate_cache();
        self.ensure_filtered(query, mode, fuzziness);
        self.cache
            .iter()
            .position(|result| result.row() == scored.row())
    }

    pub fn invalidate_cache(&mut self) {
        self.cache.clear();
        self.cache_key = None;
        self.filter_history.clear();
    }

    pub fn record_use(&mut self, scored: &Scored) {
        if let Some(key) = self.rank_key(scored) {
            self.ranking.record(key);
        }
    }

    fn filtered_full(&self, query: &str, mode: SearchMode, fuzziness: Fuzziness) -> Vec<Scored> {
        if query.trim().is_empty() {
            return self.before_typing_results(mode);
        }
        let entries = self.entries();
        search::filtered(entries, entries.rows(mode), query, fuzziness, &self.ranking)
    }

    fn before_typing_results(&self, mode: SearchMode) -> Vec<Scored> {
        let entries = self.entries();
        let listed = |rows: Vec<Row>| {
            rows.into_iter()
                .filter_map(move |row| Some((row, entries.item(row)?)))
        };
        match mode {
            SearchMode::Apps if self.before_typing.apps => self
                .ranking
                .most_used(listed(entries.rows(mode)), MOST_USED_LIMIT),
            SearchMode::Files if self.before_typing.files => {
                let recent = (0..entries.recent.len())
                    .map(|index| Row {
                        source: ResultSource::Recent,
                        index,
                    })
                    .collect();
                self.ranking.in_order(listed(recent))
            }
            SearchMode::Apps | SearchMode::Files => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn store(temp: &TempDir) -> EntryStore {
        EntryStore {
            app_entries: Arc::new(Vec::new()),
            file_entries: Arc::new(Vec::new()),
            flow_entries: Arc::new(Vec::new()),
            action_entries: Arc::new(Vec::new()),
            cache: Vec::new(),
            cache_key: None,
            filter_history: Vec::new(),
            ranking: Ranking::load(temp.path().join("usage"), temp.path().join("raises")),
            recent_entries: Vec::new(),
            before_typing: BeforeTyping::default(),
        }
    }

    fn app(name: &str) -> discovery::AppEntry {
        discovery::AppEntry {
            name: name.to_string(),
            exec: vec!["/usr/bin/true".to_string()],
            path: PathBuf::from(format!("/{name}.desktop")),
        }
    }

    fn file(name: &str) -> discovery::FileEntry {
        discovery::FileEntry {
            name: name.to_string(),
            path: PathBuf::from(format!("/work/{name}")),
        }
    }

    fn flow(title: &str) -> FlowEntry {
        FlowEntry {
            plugin_id: "qol-flow".to_string(),
            title: title.to_string(),
            prompt: title.to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: None,
            enter: Default::default(),
            panel: Default::default(),
            detail: None,
        }
    }

    fn action(label: &str, toggles: bool) -> ActionEntry {
        ActionEntry {
            plugin_id: "qol-sound".to_string(),
            plugin: "Sound".to_string(),
            action: label.to_lowercase().replace(' ', "-"),
            label: label.to_string(),
            picture: None,
            toggles,
        }
    }

    fn names(store: &EntryStore) -> Vec<String> {
        store
            .results()
            .iter()
            .map(|scored| store.name(scored).to_owned())
            .collect()
    }

    fn every_kind(temp: &TempDir, mode: SearchMode) -> EntryStore {
        let mut store = store(temp);
        match mode {
            SearchMode::Apps => {
                store.app_entries = Arc::new(vec![app("Rank app"), app("Other rank app")]);
                store.flow_entries = Arc::new(vec![flow("Rank flow")]);
                store.action_entries =
                    Arc::new(vec![action("Rank toggle", true), action("Rank on", false)]);
            }
            SearchMode::Files => {
                store.file_entries = Arc::new(vec![file("rank.md"), file("old rank.md")]);
            }
        }
        store
    }

    #[test]
    fn every_kind_of_row_can_be_raised_to_the_top_and_lowered_again() {
        for mode in [SearchMode::Apps, SearchMode::Files] {
            let rows = every_kind(&TempDir::new().unwrap(), mode)
                .entries()
                .rows(mode);
            for row in rows {
                let temp = TempDir::new().unwrap();
                let mut store = every_kind(&temp, mode);
                store.ensure_filtered("rank", mode, Fuzziness::Balanced);
                let place = |store: &EntryStore| {
                    store
                        .results()
                        .iter()
                        .position(|placed| placed.row() == row)
                };
                let first = place(&store).unwrap();
                let mut selected = first;
                while selected > 0 {
                    let raised = store
                        .step_selected(selected, true, "rank", mode, Fuzziness::Balanced)
                        .unwrap();
                    assert_eq!(raised, selected - 1, "{row:?}");
                    selected = raised;
                }
                assert_eq!(place(&store), Some(0), "{row:?}");
                for expected in 1..=first {
                    let lowered =
                        store.step_selected(expected - 1, false, "rank", mode, Fuzziness::Balanced);
                    assert_eq!(lowered, Some(expected), "{row:?}");
                }
                let lowered = store.step_selected(first, false, "rank", mode, Fuzziness::Balanced);
                assert_eq!(lowered, Some(first), "{row:?}");
            }
        }
    }

    #[test]
    fn one_use_brings_every_kind_of_row_to_the_top() {
        for mode in [SearchMode::Apps, SearchMode::Files] {
            let rows = every_kind(&TempDir::new().unwrap(), mode)
                .entries()
                .rows(mode);
            for row in rows {
                let temp = TempDir::new().unwrap();
                let mut store = every_kind(&temp, mode);
                let key = RankKey::of(&store.entries().item(row).unwrap());
                store.ranking.record(key);

                store.ensure_filtered("rank", mode, Fuzziness::Balanced);

                assert_eq!(store.results()[0].row(), row);
            }
        }
    }

    #[test]
    fn a_longer_extension_finds_files_the_shorter_one_filtered_out() {
        let temp = TempDir::new().unwrap();
        let mut store = store(&temp);
        store.file_entries = Arc::new(["notes.r", "notes.rs", "notes.rst"].map(file).to_vec());

        for query in ["notes.r", "notes.rs", "notes.rst"] {
            store.ensure_filtered(query, SearchMode::Files, Fuzziness::Strict);
            assert_eq!(names(&store), [query], "query {query}");
        }
    }

    #[test]
    fn typing_after_a_blank_searches_everything() {
        let temp = TempDir::new().unwrap();
        let mut store = every_kind(&temp, SearchMode::Apps);
        store.before_typing.apps = true;
        store.ensure_filtered(" ", SearchMode::Apps, Fuzziness::Balanced);
        assert_eq!(store.result_count(), 0);

        store.ensure_filtered(" rank", SearchMode::Apps, Fuzziness::Balanced);

        let found = names(&store);
        store.invalidate_cache();
        store.ensure_filtered(" rank", SearchMode::Apps, Fuzziness::Balanced);
        assert!(!found.is_empty());
        assert_eq!(found, names(&store));
    }

    #[test]
    fn the_most_used_list_holds_every_kind_in_order_of_use_and_raise() {
        let temp = TempDir::new().unwrap();
        let mut store = every_kind(&temp, SearchMode::Apps);
        store.before_typing.apps = true;
        let uses = [
            (ResultSource::App, 3),
            (ResultSource::Flow, 2),
            (ResultSource::Action, 1),
        ];
        for (source, count) in uses {
            for _ in 0..count {
                let row = Row { source, index: 0 };
                let key = RankKey::of(&store.entries().item(row).unwrap());
                store.ranking.record(key);
            }
        }
        store.ensure_filtered("", SearchMode::Apps, Fuzziness::Balanced);
        assert_eq!(names(&store), ["Rank app", "Rank flow", "Rank toggle"]);

        let raised = store.step_selected(2, true, "", SearchMode::Apps, Fuzziness::Balanced);

        assert_eq!(raised, Some(1));
        assert_eq!(names(&store), ["Rank app", "Rank toggle", "Rank flow"]);
    }

    #[test]
    fn a_recent_file_can_be_raised() {
        let temp = TempDir::new().unwrap();
        let mut store = store(&temp);
        store.before_typing.files = true;
        store.set_recent_files(["a.md", "b.md", "c.md"].map(PathBuf::from).to_vec());
        store.ensure_filtered("", SearchMode::Files, Fuzziness::Balanced);
        assert_eq!(names(&store), ["a.md", "b.md", "c.md"]);

        store.step_selected(2, true, "", SearchMode::Files, Fuzziness::Balanced);

        assert_eq!(names(&store), ["a.md", "c.md", "b.md"]);
    }
}
