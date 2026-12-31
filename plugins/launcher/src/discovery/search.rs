#[cfg(debug_assertions)]
use super::trace;
use crate::discovery::{AppEntry, FileEntry};
use crate::frecency::FrequencyData;
use qol_plugin_api::launcher_actions::ActionEntry;
use qol_plugin_api::launcher_flows::FlowEntry;
use qol_search::{fuzzy_match_prepared, prepare_fuzzy_query, FuzzyMatch, PreparedFuzzyQuery};
use std::collections::HashMap;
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

#[derive(Clone, Copy, Debug)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    Prefix,
    Contains,
    Fuzzy,
}

pub struct Scored {
    pub source: ResultSource,
    pub index: usize,
    pub m: FuzzyMatch,
    pub match_kind: MatchKind,
    pub frecency_bonus: i32,
    pub manual_boost: i32,
}

#[derive(Clone, Copy)]
pub struct EntrySlices<'a> {
    pub apps: &'a [AppEntry],
    pub files: &'a [FileEntry],
    pub flows: &'a [FlowEntry],
    pub actions: &'a [ActionEntry],
}

pub fn filtered(
    entries: EntrySlices<'_>,
    query: &str,
    mode: SearchMode,
    fuzziness: Fuzziness,
    frecency: Option<&FrecencyConfig>,
) -> Vec<Scored> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let prepared = PreparedQuery::new(query);

    let boosts = frecency.map(|f| f.boosts).unwrap_or(&*EMPTY_BOOSTS);
    let results: Vec<Scored> = match mode {
        SearchMode::Apps => entries
            .apps
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let name_key = lowercased_name(&entry.name);
                let bonus = frecency_bonus_for_key(&name_key, &prepared, frecency);
                let boost = boosts.get(&name_key).copied().unwrap_or(0);
                score_app(index, &entry.name, &name_key, &prepared, bonus, boost)
            })
            .chain(
                entries
                    .flows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, entry)| score_flow(index, &entry.title, &prepared)),
            )
            .chain(
                entries
                    .actions
                    .iter()
                    .enumerate()
                    .filter_map(|(index, entry)| score_action(index, entry, &prepared, frecency)),
            )
            .collect(),
        SearchMode::Files => entries
            .files
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| score_file(index, &entry.name, &prepared, fuzziness))
            .collect(),
    };
    sort_by_score(results)
}

pub fn filtered_from_candidates(
    entries: EntrySlices<'_>,
    candidates: &[Scored],
    query: &str,
    mode: SearchMode,
    fuzziness: Fuzziness,
    frecency: Option<&FrecencyConfig>,
) -> Vec<Scored> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let prepared = PreparedQuery::new(query);

    let results: Vec<Scored> = match mode {
        SearchMode::Apps => {
            let boosts = frecency.map(|f| f.boosts).unwrap_or(&*EMPTY_BOOSTS);
            candidates
                .iter()
                .filter(|candidate| !matches!(candidate.source, ResultSource::File))
                .filter_map(|candidate| match candidate.source {
                    ResultSource::App => {
                        let entry = entries.apps.get(candidate.index)?;
                        let name_key = lowercased_name(&entry.name);
                        let bonus = frecency_bonus_for_key(&name_key, &prepared, frecency);
                        let boost = boosts.get(&name_key).copied().unwrap_or(0);
                        score_app(
                            candidate.index,
                            &entry.name,
                            &name_key,
                            &prepared,
                            bonus,
                            boost,
                        )
                    }
                    ResultSource::Flow => {
                        let entry = entries.flows.get(candidate.index)?;
                        score_flow(candidate.index, &entry.title, &prepared)
                    }
                    ResultSource::Action => {
                        let entry = entries.actions.get(candidate.index)?;
                        score_action(candidate.index, entry, &prepared, frecency)
                    }
                    ResultSource::File | ResultSource::Recent => None,
                })
                .collect()
        }
        SearchMode::Files => candidates
            .iter()
            .filter(|candidate| matches!(candidate.source, ResultSource::File))
            .filter_map(|candidate| {
                let entry = entries.files.get(candidate.index)?;
                score_file(candidate.index, &entry.name, &prepared, fuzziness)
            })
            .collect(),
    };
    sort_by_score(results)
}

pub struct FrecencyConfig<'a> {
    pub data: &'a FrequencyData,
    pub now: u64,
    pub half_life_days: f64,
    pub bonus_weight: i32,
    pub boosts: &'a HashMap<String, i32>,
}

struct PreparedQuery<'a> {
    lower: String,
    hint: Option<&'a str>,
    fuzzy: PreparedFuzzyQuery,
    words: Vec<(String, PreparedFuzzyQuery)>,
}

impl<'a> PreparedQuery<'a> {
    fn new(query: &'a str) -> Self {
        Self {
            lower: lowercased_query(query),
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

fn lowercased_query(query: &str) -> String {
    #[cfg(debug_assertions)]
    trace::count_query_lower();
    query.trim().to_lowercase()
}

fn frecency_bonus_for_key(
    name_key: &str,
    query: &PreparedQuery<'_>,
    config: Option<&FrecencyConfig>,
) -> i32 {
    let Some(cfg) = config else { return 0 };
    let raw = crate::frecency::frequency_bonus(
        name_key,
        cfg.data,
        cfg.now,
        cfg.half_life_days,
        cfg.bonus_weight,
    );
    cap_frecency_bonus_prepared(raw, name_key, &query.lower)
}

static EMPTY_BOOSTS: std::sync::LazyLock<HashMap<String, i32>> =
    std::sync::LazyLock::new(HashMap::new);

fn score_app(
    index: usize,
    name: &str,
    name_key: &str,
    query: &PreparedQuery<'_>,
    frecency_bonus: i32,
    manual_boost: i32,
) -> Option<Scored> {
    #[cfg(debug_assertions)]
    trace::count_fuzzy_call();
    let mut m = fuzzy_match_prepared(&query.fuzzy, name)?;
    let match_kind = classify_lowered_match(name_key, &query.lower);
    m.score -= frecency_bonus + manual_boost;
    Some(Scored {
        source: ResultSource::App,
        index,
        m,
        match_kind,
        frecency_bonus,
        manual_boost,
    })
}

fn score_file(
    index: usize,
    name: &str,
    query: &PreparedQuery<'_>,
    fuzziness: Fuzziness,
) -> Option<Scored> {
    #[cfg(debug_assertions)]
    trace::count_fuzzy_call();
    let mut m = fuzzy_match_prepared(&query.fuzzy, name)?;
    let name_key = lowercased_name(name);
    let match_kind = classify_lowered_match(&name_key, &query.lower);
    apply_extension_rule(name, query.hint, fuzziness, &mut m)?;
    Some(Scored {
        source: ResultSource::File,
        index,
        m,
        match_kind,
        frecency_bonus: 0,
        manual_boost: 0,
    })
}

const FLOW_PIN_BONUS: i32 = 10_000;

fn score_flow(index: usize, title: &str, query: &PreparedQuery<'_>) -> Option<Scored> {
    #[cfg(debug_assertions)]
    trace::count_fuzzy_call();
    let mut m = fuzzy_match_prepared(&query.fuzzy, title)?;
    let title_key = lowercased_name(title);
    if title_key.starts_with(&query.lower)
        || title_key
            .split_whitespace()
            .any(|word| word.starts_with(&query.lower))
        || contains_at_word_boundary(&title_key, &query.lower)
    {
        m.score -= FLOW_PIN_BONUS;
    }
    Some(Scored {
        source: ResultSource::Flow,
        index,
        m,
        match_kind: classify_lowered_match(&title_key, &query.lower),
        frecency_bonus: 0,
        manual_boost: 0,
    })
}

const ACTION_BEHIND_APPS: i32 = 40;
const PLUGIN_NAME_ONLY: i32 = 60;
const TOGGLE_FIRST: i32 = 30;

fn score_action(
    index: usize,
    entry: &ActionEntry,
    query: &PreparedQuery<'_>,
    frecency: Option<&FrecencyConfig>,
) -> Option<Scored> {
    let label_key = lowercased_name(&entry.label);
    let plugin_key = lowercased_name(&entry.plugin);
    let mut score = ACTION_BEHIND_APPS;
    for (word, fuzzy) in &query.words {
        #[cfg(debug_assertions)]
        trace::count_fuzzy_call();
        score += if starts_a_word(&label_key, word) {
            fuzzy_match_prepared(fuzzy, &entry.label)?.score
        } else if starts_a_word(&plugin_key, word) {
            fuzzy_match_prepared(fuzzy, &entry.plugin)?.score + PLUGIN_NAME_ONLY
        } else {
            return None;
        };
    }
    if entry.toggles {
        score -= TOGGLE_FIRST;
    }
    let raw_bonus = frecency.map_or(0, |cfg| {
        crate::frecency::frequency_bonus(
            &entry.key().to_lowercase(),
            cfg.data,
            cfg.now,
            cfg.half_life_days,
            cfg.bonus_weight,
        )
    });
    let frecency_bonus = cap_frecency_bonus_prepared(raw_bonus, &label_key, &query.lower);
    Some(Scored {
        source: ResultSource::Action,
        index,
        m: FuzzyMatch {
            score: score - frecency_bonus,
            positions: Vec::new(),
        },
        match_kind: classify_lowered_match(&label_key, &query.lower),
        frecency_bonus,
        manual_boost: 0,
    })
}

fn starts_a_word(text: &str, word: &str) -> bool {
    let mut inside = false;
    text.char_indices().any(|(at, character)| {
        let starts = character.is_alphanumeric() && !inside;
        inside = character.is_alphanumeric();
        starts && text[at..].starts_with(word)
    })
}

fn apply_extension_rule(
    name: &str,
    hint: Option<&str>,
    fuzziness: Fuzziness,
    m: &mut FuzzyMatch,
) -> Option<()> {
    let Some(hint) = hint else {
        return Some(());
    };
    let ext_match = matches_extension(name, hint);
    match fuzziness {
        Fuzziness::Strict if !ext_match => None,
        Fuzziness::Balanced if ext_match => {
            m.score -= 120;
            Some(())
        }
        Fuzziness::Balanced => {
            m.score += 120;
            Some(())
        }
        _ => Some(()),
    }
}

fn sort_by_score(mut results: Vec<Scored>) -> Vec<Scored> {
    results.sort_by_key(|s| s.m.score);
    results
}

#[cfg(test)]
fn cap_frecency_bonus(raw_bonus: i32, name: &str, query: &str) -> i32 {
    let query = lowercased_query(query);
    let name = lowercased_name(name);
    cap_frecency_bonus_prepared(raw_bonus, &name, &query)
}

fn cap_frecency_bonus_prepared(raw_bonus: i32, name: &str, query: &str) -> i32 {
    if raw_bonus <= 0 {
        return 0;
    }

    if query.is_empty() {
        return 0;
    }

    let base_cap = (query.chars().count() as i32 * 40).clamp(80, 240);
    let cap = if name.starts_with(query) || contains_at_word_boundary(name, query) {
        base_cap
    } else if name.contains(query) {
        base_cap / 2
    } else {
        base_cap / 3
    };

    raw_bonus.min(cap.max(0))
}

fn contains_at_word_boundary(name: &str, query: &str) -> bool {
    let name_chars: Vec<char> = name.chars().collect();
    let query_chars: Vec<char> = query.chars().collect();
    if query_chars.len() > name_chars.len() {
        return false;
    }
    for start in 0..=name_chars.len() - query_chars.len() {
        if !query_chars
            .iter()
            .zip(name_chars[start..start + query_chars.len()].iter())
            .all(|(q, c)| q == c)
        {
            continue;
        }
        let end = start + query_chars.len();
        let at_word_start = start == 0 || matches!(name_chars[start - 1], ' ' | '-' | '_' | '/');
        let at_word_end =
            end == name_chars.len() || matches!(name_chars[end], ' ' | '-' | '_' | '/');
        if at_word_start && at_word_end {
            return true;
        }
    }
    false
}

fn classify_lowered_match(name: &str, query: &str) -> MatchKind {
    if name.starts_with(query) {
        return MatchKind::Prefix;
    }
    if name.contains(query) {
        return MatchKind::Contains;
    }

    MatchKind::Fuzzy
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
            let results = filtered(
                EntrySlices {
                    apps: &apps,
                    files: &files,
                    flows: &flows,
                    actions: &[],
                },
                &query,
                SearchMode::Files,
                Fuzziness::Strict,
                None,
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
    fn flow_title_prefix_ranks_before_apps() {
        let apps = vec![DesktopEntry {
            name: "Memory Manager".to_string(),
            exec: vec!["x".to_string()],
            path: PathBuf::from("/a/mem"),
        }];
        let files: Vec<FileEntry> = Vec::new();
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

        let results = filtered(
            EntrySlices {
                apps: &apps,
                files: &files,
                flows: &flows,
                actions: &[],
            },
            "mem",
            SearchMode::Apps,
            Fuzziness::Balanced,
            None,
        );
        assert_eq!(results.len(), 2);
        assert!(matches!(results[0].source, ResultSource::Flow));
        assert_eq!(flows[results[0].index].title, "qol memory");
        assert!(matches!(results[1].source, ResultSource::App));

        let results = filtered(
            EntrySlices {
                apps: &apps,
                files: &files,
                flows: &flows,
                actions: &[],
            },
            "manager",
            SearchMode::Apps,
            Fuzziness::Balanced,
            None,
        );
        assert_eq!(results.len(), 1);
        assert!(matches!(results[0].source, ResultSource::App));
        assert_eq!(apps[results[0].index].name, "Memory Manager");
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
            flows: &[],
            actions,
        };
        filtered(entries, query, SearchMode::Apps, Fuzziness::Balanced, None)
            .iter()
            .map(|scored| match scored.source {
                ResultSource::App => apps[scored.index].name.clone(),
                _ => actions[scored.index].label.clone(),
            })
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
            flows: &[],
            actions: &actions,
        };
        for query in ["m", "mute", "output", "mute output"] {
            let results = filtered(entries, query, SearchMode::Apps, Fuzziness::Balanced, None);
            assert_eq!(results.len(), 2, "query {query}");
            assert!(
                matches!(results[0].source, ResultSource::App),
                "query {query}"
            );
        }
    }

    #[test]
    fn an_action_used_often_comes_before_its_neighbours() {
        let actions = sound_actions();
        let mut data = FrequencyData::default();
        for _ in 0..5 {
            crate::frecency::record(&mut data, "qol-sound/mic-mute".to_string(), 100);
        }
        let frecency = FrecencyConfig {
            data: &data,
            now: 100,
            half_life_days: 7.0,
            bonus_weight: 500,
            boosts: &EMPTY_BOOSTS,
        };
        let entries = EntrySlices {
            apps: &[],
            files: &[],
            flows: &[],
            actions: &actions,
        };
        let results = filtered(
            entries,
            "mute",
            SearchMode::Apps,
            Fuzziness::Balanced,
            Some(&frecency),
        );
        assert_eq!(actions[results[0].index].label, "Mute microphone");
    }

    proptest! {
        #[test]
        fn typing_on_finds_the_same_actions_as_typing_it_at_once(
            query in "[a-z ]{1,12}",
            split in 1usize..12,
        ) {
            let actions = sound_actions();
            let entries = EntrySlices { apps: &[], files: &[], flows: &[], actions: &actions };
            let start = &query[..split.min(query.len())];
            prop_assume!(!start.trim().is_empty());
            let first = filtered(entries, start, SearchMode::Apps, Fuzziness::Balanced, None);
            let grown = filtered_from_candidates(
                entries, &first, &query, SearchMode::Apps, Fuzziness::Balanced, None,
            );
            let fresh = filtered(entries, &query, SearchMode::Apps, Fuzziness::Balanced, None);
            let rows = |results: &[Scored]| {
                results.iter().map(|scored| (scored.index, scored.m.score)).collect::<Vec<_>>()
            };
            prop_assert_eq!(rows(&grown), rows(&fresh));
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

    #[test]
    fn frecency_bonus_is_strongly_capped_for_non_contiguous_matches() {
        // "ter" fuzzy in "Update Manager": base_cap = (3*40).clamp(80,240) = 120, /3 = 40
        let capped = cap_frecency_bonus(2000, "Update Manager", "ter");
        assert_eq!(capped, 40);
    }

    #[test]
    fn frecency_bonus_allows_more_for_prefix_matches() {
        // "ter" prefix of "Terminal": base_cap = 120
        let capped = cap_frecency_bonus(2000, "Terminal", "ter");
        assert_eq!(capped, 120);
    }

    #[test]
    fn frecency_cap_word_boundary_gets_full_cap() {
        let capped = cap_frecency_bonus(2000, "Visual Studio Code", "code");
        let base_cap = (4 * 40_i32).clamp(80, 240);
        assert_eq!(capped, base_cap);
    }

    #[test]
    fn frecency_cap_mid_word_gets_halved() {
        let capped = cap_frecency_bonus(2000, "Barcode", "code");
        let base_cap = (4 * 40_i32).clamp(80, 240);
        assert_eq!(capped, base_cap / 2);
    }
}
