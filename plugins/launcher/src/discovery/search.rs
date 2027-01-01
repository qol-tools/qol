#[cfg(debug_assertions)]
use super::trace;
use crate::discovery::{AppEntry, FileEntry};
use qol_frecency::ranking::{Found, Placed, Ranked, Ranking};
use qol_plugin_api::launcher_actions::ActionEntry;
use qol_plugin_api::launcher_flows::FlowEntry;
use qol_search::{fuzzy_match_prepared, prepare_fuzzy_query, FuzzyMatch, PreparedFuzzyQuery};
use std::borrow::Cow;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fuzziness {
    Strict,
    Balanced,
    Loose,
}

impl Fuzziness {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strict => "Strict",
            Self::Balanced => "Balanced",
            Self::Loose => "Loose",
        }
    }

    pub fn more(self) -> Self {
        match self {
            Self::Strict => Self::Balanced,
            Self::Balanced => Self::Loose,
            Self::Loose => Self::Loose,
        }
    }

    pub fn less(self) -> Self {
        match self {
            Self::Strict => Self::Strict,
            Self::Balanced => Self::Strict,
            Self::Loose => Self::Balanced,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchMode {
    Apps,
    Files,
}

impl SearchMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Apps => "Apps",
            Self::Files => "Files",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Apps => Self::Files,
            Self::Files => Self::Apps,
        }
    }
}

pub enum ResultItem<'a> {
    App(&'a AppEntry),
    File(&'a FileEntry),
    Flow(&'a FlowEntry),
    Action(&'a ActionEntry),
}

impl Ranked for ResultItem<'_> {
    fn rank_key(&self) -> Cow<'_, str> {
        match self {
            Self::App(entry) => Cow::Borrowed(&entry.name),
            Self::File(entry) => entry.path.to_string_lossy(),
            Self::Flow(entry) => Cow::Owned(format!("{}?{}", entry.plugin_id, entry.query)),
            Self::Action(entry) => Cow::Owned(entry.key()),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::App(entry) => &entry.name,
            Self::File(entry) => &entry.name,
            Self::Flow(entry) => &entry.title,
            Self::Action(entry) => &entry.label,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ResultSource {
    App,
    File,
    Recent,
    Flow,
    Action,
}

impl ResultSource {
    pub fn is_file(self) -> bool {
        matches!(self, Self::File | Self::Recent)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    pub source: ResultSource,
    pub index: usize,
}

pub type Scored = Placed<Row>;

#[derive(Clone, Copy)]
pub struct EntrySlices<'a> {
    pub apps: &'a [AppEntry],
    pub files: &'a [FileEntry],
    pub recent: &'a [FileEntry],
    pub flows: &'a [FlowEntry],
    pub actions: &'a [ActionEntry],
}

impl<'a> EntrySlices<'a> {
    pub fn item(self, row: Row) -> Option<ResultItem<'a>> {
        match row.source {
            ResultSource::App => self.apps.get(row.index).map(ResultItem::App),
            ResultSource::File => self.files.get(row.index).map(ResultItem::File),
            ResultSource::Recent => self.recent.get(row.index).map(ResultItem::File),
            ResultSource::Flow => self.flows.get(row.index).map(ResultItem::Flow),
            ResultSource::Action => self.actions.get(row.index).map(ResultItem::Action),
        }
    }

    pub fn rows(self, mode: SearchMode) -> Vec<Row> {
        let sources = match mode {
            SearchMode::Apps => vec![
                (ResultSource::App, self.apps.len()),
                (ResultSource::Flow, self.flows.len()),
                (ResultSource::Action, self.actions.len()),
            ],
            SearchMode::Files => vec![(ResultSource::File, self.files.len())],
        };
        sources
            .into_iter()
            .flat_map(|(source, count)| (0..count).map(move |index| Row { source, index }))
            .collect()
    }
}

pub fn filtered(
    entries: EntrySlices<'_>,
    rows: impl IntoIterator<Item = Row>,
    query: &str,
    fuzziness: Fuzziness,
    ranking: &Ranking,
) -> Vec<Scored> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let prepared = PreparedQuery::new(query);
    ranking.searched(
        query,
        rows.into_iter().filter_map(|row| {
            let entry = entries.item(row)?;
            let matched = match_entry(&entry, &prepared, fuzziness)?;
            Some(Found {
                row,
                entry,
                matched,
            })
        }),
    )
}

struct PreparedQuery<'a> {
    hint: Option<&'a str>,
    fuzzy: PreparedFuzzyQuery,
    words: Vec<(String, PreparedFuzzyQuery)>,
}

impl<'a> PreparedQuery<'a> {
    fn new(query: &'a str) -> Self {
        Self {
            hint: extension_hint(query),
            fuzzy: prepare_fuzzy_query(query),
            words: query
                .split_whitespace()
                .map(|word| (word.to_lowercase(), prepare_fuzzy_query(word)))
                .collect(),
        }
    }
}

fn lowercased_name(name: &str) -> String {
    #[cfg(debug_assertions)]
    trace::count_name_lower();
    name.to_lowercase()
}

fn match_entry(
    entry: &ResultItem<'_>,
    query: &PreparedQuery<'_>,
    fuzziness: Fuzziness,
) -> Option<FuzzyMatch> {
    match entry {
        ResultItem::App(app) => match_text(&query.fuzzy, &app.name),
        ResultItem::Flow(flow) => match_text(&query.fuzzy, &flow.title),
        ResultItem::Action(action) => match_action(action, query),
        ResultItem::File(file) => match_text(&query.fuzzy, &file.name)
            .and_then(|matched| match_extension(matched, &file.name, query.hint, fuzziness)),
    }
}

fn match_text(query: &PreparedFuzzyQuery, text: &str) -> Option<FuzzyMatch> {
    #[cfg(debug_assertions)]
    trace::count_fuzzy_call();
    fuzzy_match_prepared(query, text)
}

const ACTION_BEHIND_APPS: u32 = 10;
const SIDE_BEHIND_TOGGLE: u32 = 30;
const PLUGIN_NAME_ONLY: u32 = 60;

fn match_action(entry: &ActionEntry, query: &PreparedQuery<'_>) -> Option<FuzzyMatch> {
    let label_key = lowercased_name(&entry.label);
    let plugin_key = lowercased_name(&entry.plugin);
    let matched = query
        .words
        .iter()
        .map(|(word, fuzzy)| {
            if starts_a_word(&label_key, word) {
                return match_text(fuzzy, &entry.label);
            }
            if starts_a_word(&plugin_key, word) {
                return match_text(fuzzy, &entry.plugin)
                    .map(|matched| matched.behind(PLUGIN_NAME_ONLY));
            }
            None
        })
        .reduce(|all, next| Some(all?.and(next?)))??
        .behind(ACTION_BEHIND_APPS);
    if entry.toggles {
        return Some(matched);
    }
    Some(matched.behind(SIDE_BEHIND_TOGGLE))
}

fn starts_a_word(text: &str, word: &str) -> bool {
    let mut inside = false;
    text.char_indices().any(|(at, character)| {
        let starts = character.is_alphanumeric() && !inside;
        inside = character.is_alphanumeric();
        starts && text[at..].starts_with(word)
    })
}

const OTHER_EXTENSION: u32 = 240;

fn match_extension(
    matched: FuzzyMatch,
    name: &str,
    hint: Option<&str>,
    fuzziness: Fuzziness,
) -> Option<FuzzyMatch> {
    if hint.is_none_or(|hint| matches_extension(name, hint)) {
        return Some(matched);
    }
    match fuzziness {
        Fuzziness::Strict => None,
        Fuzziness::Balanced => Some(matched.behind(OTHER_EXTENSION)),
        Fuzziness::Loose => Some(matched),
    }
}

pub(super) fn extension_hint(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let (_, suffix) = trimmed.rsplit_once('.')?;
    let hint = suffix.trim().trim_matches('"').trim_matches('\'');
    if hint.is_empty()
        || hint
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '\\')
    {
        return None;
    }
    Some(hint)
}

fn matches_extension(name: &str, hint: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(hint))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::AppEntry as DesktopEntry;
    use proptest::prelude::*;
    use std::path::PathBuf;

    fn no_history() -> Ranking {
        Ranking::load(
            PathBuf::from("/nowhere/usage"),
            PathBuf::from("/nowhere/raises"),
        )
    }

    fn search(entries: EntrySlices<'_>, query: &str, mode: SearchMode) -> Vec<Row> {
        filtered(
            entries,
            entries.rows(mode),
            query,
            Fuzziness::Strict,
            &no_history(),
        )
        .iter()
        .map(Placed::row)
        .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn prop_files_mode_extension_hint_only_returns_matching_extensions(
            ext in "[a-z]{1,5}",
            other_ext in "[a-z]{1,5}",
            query_stem in "[a-z0-9]{0,8}"
        ) {
            prop_assume!(ext != other_ext);

            let apps: Vec<DesktopEntry> = Vec::new();
            let flows: Vec<FlowEntry> = Vec::new();
            let files = vec![
                FileEntry { name: format!("alpha.{ext}"), path: PathBuf::from("/tmp/alpha") },
                FileEntry { name: format!("beta.{other_ext}"), path: PathBuf::from("/tmp/beta") },
                FileEntry { name: "gamma".to_string(), path: PathBuf::from("/tmp/gamma") },
            ];
            let query = format!("{query_stem}.{ext}");
            let results = search(
                EntrySlices {
                    apps: &apps,
                    files: &files,
                    recent: &[],
                    flows: &flows,
                    actions: &[],
                },
                &query,
                SearchMode::Files,
            );

            for result in results {
                prop_assert!(
                    matches!(result.source, ResultSource::File),
                    "non-file result returned in file mode"
                );
                let file = &files[result.index];
                prop_assert!(
                    matches_extension(&file.name, &ext),
                    "file '{}' should have extension '{}'",
                    file.name,
                    ext
                );
            }
        }
    }

    #[test]
    fn only_the_match_decides_between_a_flow_and_an_app() {
        let app = |name: &str| DesktopEntry {
            name: name.to_string(),
            exec: vec!["x".to_string()],
            path: PathBuf::from("/a/mem"),
        };
        let apps = vec![app("Memory Manager"), app("Team Maker")];
        let flows = vec![FlowEntry {
            plugin_id: "qol-memory".to_string(),
            title: "qol memory".to_string(),
            prompt: "qol memory".to_string(),
            query: "rows".to_string(),
            row_actions: Vec::new(),
            icon: None,
            enter: Default::default(),
            panel: Default::default(),
            detail: None,
        }];
        let entries = EntrySlices {
            apps: &apps,
            files: &[],
            recent: &[],
            flows: &flows,
            actions: &[],
        };

        let names: Vec<String> = search(entries, "mem", SearchMode::Apps)
            .into_iter()
            .map(|row| entries.item(row).unwrap().name().to_owned())
            .collect();

        assert_eq!(names, ["Memory Manager", "qol memory"]);
    }

    fn action(plugin: &str, action: &str, label: &str, toggles: bool) -> ActionEntry {
        ActionEntry {
            plugin_id: format!("qol-{}", plugin.to_lowercase()),
            plugin: plugin.to_string(),
            action: action.to_string(),
            label: label.to_string(),
            picture: None,
            toggles,
        }
    }

    fn sound_actions() -> Vec<ActionEntry> {
        vec![
            action("Sound", "volume-up", "Volume up", false),
            action("Sound", "mute", "Mute output", false),
            action("Sound", "unmute", "Unmute output", false),
            action("Sound", "toggle-mute", "Toggle output mute", true),
            action("Sound", "mic-mute", "Mute microphone", false),
            action("Sound", "toggle-mic-mute", "Toggle microphone mute", true),
        ]
    }

    fn found(apps: &[DesktopEntry], actions: &[ActionEntry], query: &str) -> Vec<String> {
        let entries = EntrySlices {
            apps,
            files: &[],
            recent: &[],
            flows: &[],
            actions,
        };
        search(entries, query, SearchMode::Apps)
            .into_iter()
            .map(|row| entries.item(row).unwrap().name().to_owned())
            .collect()
    }

    #[test]
    fn typing_finds_actions_by_their_words_and_their_plugin() {
        let actions = sound_actions();
        let cases: &[(&str, &[&str])] = &[
            (
                "mute",
                &[
                    "Toggle output mute",
                    "Toggle microphone mute",
                    "Mute output",
                    "Mute microphone",
                ],
            ),
            ("volume", &["Volume up"]),
            ("sound vol", &["Volume up"]),
            ("vol sound", &["Volume up"]),
            ("mute mic", &["Toggle microphone mute", "Mute microphone"]),
            ("olume", &[]),
            ("mute lights", &[]),
        ];
        for (query, expected) in cases {
            assert_eq!(found(&[], &actions, query), *expected, "query {query}");
        }
        assert_eq!(found(&[], &actions, "sound").len(), actions.len());
    }

    #[test]
    fn an_app_stays_ahead_of_an_action_with_the_same_name() {
        let apps = vec![DesktopEntry {
            name: "Mute output".to_string(),
            exec: vec!["x".to_string()],
            path: PathBuf::from("/a/mute"),
        }];
        let actions = vec![action("Sound", "toggle-mute", "Mute output", true)];
        let entries = EntrySlices {
            apps: &apps,
            files: &[],
            recent: &[],
            flows: &[],
            actions: &actions,
        };
        for query in ["m", "mute", "output", "mute output"] {
            let results = search(entries, query, SearchMode::Apps);
            assert_eq!(results.len(), 2, "query {query}");
            assert_eq!(results[0].source, ResultSource::App, "query {query}");
        }
    }

    proptest! {
        #[test]
        fn typing_on_finds_the_same_actions_as_typing_it_at_once(
            query in "[a-z ]{1,12}",
            split in 1usize..12,
        ) {
            let actions = sound_actions();
            let entries = EntrySlices {
                apps: &[], files: &[], recent: &[], flows: &[], actions: &actions,
            };
            let start = &query[..split.min(query.len())];
            prop_assume!(!start.trim().is_empty());
            let first = search(entries, start, SearchMode::Apps);
            let grown = filtered(entries, first, &query, Fuzziness::Strict, &no_history());
            let fresh = search(entries, &query, SearchMode::Apps);
            prop_assert_eq!(grown.iter().map(Placed::row).collect::<Vec<_>>(), fresh);
        }
    }

    #[test]
    fn every_search_mode_has_a_distinct_human_label() {
        let labels: Vec<&str> = [SearchMode::Apps, SearchMode::Files]
            .iter()
            .map(|mode| mode.label())
            .collect();
        assert_eq!(labels.len(), 2);
        assert!(labels.iter().all(|label| !label.is_empty()));
        assert_ne!(labels[0], labels[1]);
    }
}
