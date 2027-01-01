use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use qol_search::FuzzyMatch;

use super::{frequency_bonus, load, prune, record, save, FrequencyData};

const HALF_LIFE_DAYS: f64 = 7.0;
const USE_WEIGHT: i32 = 500;

pub trait Ranked {
    fn rank_key(&self) -> Cow<'_, str>;
    fn name(&self) -> &str;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankKey(String);

impl RankKey {
    pub fn of(entry: &impl Ranked) -> Self {
        Self(entry.rank_key().to_lowercase())
    }
}

pub struct Found<R, E> {
    pub row: R,
    pub entry: E,
    pub matched: FuzzyMatch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed<R> {
    row: R,
    score: f64,
    usage: i32,
    raise: f64,
}

impl<R: Copy> Placed<R> {
    pub fn row(&self) -> R {
        self.row
    }

    pub fn is_raised(&self) -> bool {
        self.raise > 0.0
    }

    pub fn weight(&self) -> f64 {
        f64::from(self.usage) + self.raise
    }
}

pub struct Ranking {
    usage: FrequencyData,
    usage_path: PathBuf,
    raises: HashMap<String, f64>,
    raises_path: PathBuf,
}

impl Ranking {
    pub fn load(usage_path: PathBuf, raises_path: PathBuf) -> Self {
        Self {
            usage: load(&usage_path),
            raises: load_raises(&raises_path),
            usage_path,
            raises_path,
        }
    }

    pub fn searched<R, E: Ranked>(
        &self,
        query: &str,
        found: impl IntoIterator<Item = Found<R, E>>,
    ) -> Vec<Placed<R>> {
        let query = query.trim().to_lowercase();
        let now = now_secs();
        in_place(found.into_iter().map(|found| {
            let (used, raise) = self.weights(&found.entry, now);
            let usage = capped(used, found.entry.name(), &query);
            Placed {
                row: found.row,
                score: f64::from(found.matched.score() - usage) - raise,
                usage,
                raise,
            }
        }))
    }

    pub fn most_used<R, E: Ranked>(
        &self,
        entries: impl IntoIterator<Item = (R, E)>,
        limit: usize,
    ) -> Vec<Placed<R>> {
        let now = now_secs();
        let mut placed = in_place(entries.into_iter().filter_map(|(row, entry)| {
            let (usage, raise) = self.weights(&entry, now);
            (usage > 0 || raise > 0.0).then_some(Placed {
                row,
                score: -f64::from(usage) - raise,
                usage,
                raise,
            })
        }));
        placed.truncate(limit);
        placed
    }

    pub fn in_order<R, E: Ranked>(
        &self,
        entries: impl IntoIterator<Item = (R, E)>,
    ) -> Vec<Placed<R>> {
        let now = now_secs();
        in_place(entries.into_iter().map(|(row, entry)| {
            let (_, raise) = self.weights(&entry, now);
            Placed {
                row,
                score: -raise,
                usage: 0,
                raise,
            }
        }))
    }

    pub fn record(&mut self, key: RankKey) {
        let now = now_secs();
        record(&mut self.usage, key.0, now);
        prune(&mut self.usage, now, HALF_LIFE_DAYS);
        save(&self.usage_path, &self.usage);
    }

    pub fn step<R>(
        &mut self,
        key: RankKey,
        list: &[Placed<R>],
        selected: usize,
        up: bool,
    ) -> Option<()> {
        let score = |at: usize| list.get(at).map(|placed| placed.score);
        let placed = list.get(selected)?;
        let unraised = placed.score + placed.raise;
        let target = if up {
            let above = score(selected.checked_sub(1)?)?;
            let beyond = selected.checked_sub(2).and_then(score);
            beyond.map_or(above - 1.0, |beyond| (above + beyond) / 2.0)
        } else {
            score(selected + 1).map_or(unraised, |below| {
                score(selected + 2).map_or(below + 1.0, |beyond| (below + beyond) / 2.0)
            })
        };
        let raise = unraised - target;
        self.raises.remove(&key.0);
        if raise > 0.0 {
            self.raises.insert(key.0, raise);
        }
        save_raises(&self.raises_path, &self.raises);
        Some(())
    }

    fn weights(&self, entry: &impl Ranked, now: u64) -> (i32, f64) {
        if self.usage.entries.is_empty() && self.raises.is_empty() {
            return (0, 0.0);
        }
        let key = RankKey::of(entry).0;
        let used = frequency_bonus(&key, &self.usage, now, HALF_LIFE_DAYS, USE_WEIGHT);
        (used, self.raises.get(&key).copied().unwrap_or(0.0))
    }
}

fn in_place<R>(placed: impl Iterator<Item = Placed<R>>) -> Vec<Placed<R>> {
    let mut placed: Vec<Placed<R>> = placed.collect();
    let count = placed.len() as f64;
    for (place, placed) in placed.iter_mut().enumerate() {
        placed.score += place as f64 / count;
    }
    placed.sort_by(|one, other| one.score.total_cmp(&other.score));
    placed
}

fn capped(used: i32, name: &str, query: &str) -> i32 {
    if used <= 0 || query.is_empty() {
        return 0;
    }
    let name = name.to_lowercase();
    let full = (query.chars().count() as i32 * 40).clamp(80, 240);
    let cap = if starts_a_word(&name, query) {
        full
    } else if name.contains(query) {
        full / 2
    } else {
        full / 3
    };
    used.min(cap)
}

fn starts_a_word(name: &str, query: &str) -> bool {
    name.match_indices(query).any(|(at, _)| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric())
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn load_raises(path: &Path) -> HashMap<String, f64> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(error) => {
            log::warn!("failed to read {}: {error}", path.display());
            return HashMap::new();
        }
    };
    match content.parse::<toml::Table>() {
        Ok(table) => table
            .into_iter()
            .filter_map(|(key, raise)| {
                let points = raise
                    .as_float()
                    .or_else(|| raise.as_integer().map(|points| points as f64))?;
                points.is_finite().then_some((key.to_lowercase(), points))
            })
            .collect(),
        Err(error) => {
            log::warn!("discarding corrupt {}: {error}", path.display());
            HashMap::new()
        }
    }
}

fn save_raises(path: &Path, raises: &HashMap<String, f64>) {
    let table: toml::Table = raises
        .iter()
        .map(|(key, raise)| (key.clone(), toml::Value::Float(*raise)))
        .collect();
    if let Err(error) = qol_fs::atomic_write(path, table.to_string().as_bytes()) {
        log::warn!("failed to save {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qol_search::fuzzy_match;
    use tempfile::TempDir;

    struct Entry(&'static str);

    impl Ranked for Entry {
        fn rank_key(&self) -> Cow<'_, str> {
            Cow::Borrowed(self.0)
        }

        fn name(&self) -> &str {
            self.0
        }
    }

    fn ranking(temp: &TempDir) -> Ranking {
        Ranking::load(
            temp.path().join("usage.json"),
            temp.path().join("raises.toml"),
        )
    }

    fn searched(
        ranking: &Ranking,
        query: &str,
        names: &[&'static str],
    ) -> Vec<Placed<&'static str>> {
        ranking.searched(
            query,
            names.iter().filter_map(|name| {
                Some(Found {
                    row: *name,
                    entry: Entry(name),
                    matched: fuzzy_match(query, name)?,
                })
            }),
        )
    }

    fn rows(placed: &[Placed<&'static str>]) -> Vec<&'static str> {
        placed.iter().map(Placed::row).collect()
    }

    #[test]
    fn usage_counts_less_the_looser_the_match() {
        let cases = [
            ("Terminal", "ter", 120),
            ("Visual Studio Code", "code", 160),
            ("Open switchboard", "swi", 120),
            ("QoL › Settings", "set", 120),
            ("Barcode", "code", 80),
            ("Update Manager", "ter", 40),
            ("Terminal", "", 0),
        ];
        for (name, query, expected) in cases {
            assert_eq!(capped(2000, name, query), expected, "{query} in {name}");
        }
        assert_eq!(capped(30, "Terminal", "ter"), 30);
    }

    #[test]
    fn one_use_puts_a_row_ahead_of_equal_matches() {
        let temp = TempDir::new().unwrap();
        let mut ranking = ranking(&temp);
        let names = ["Switch window", "Switch sound", "Open switchboard"];
        assert_eq!(rows(&searched(&ranking, "swi", &names))[2], names[2]);

        ranking.record(RankKey::of(&Entry(names[2])));

        assert_eq!(rows(&searched(&ranking, "swi", &names))[0], names[2]);
        let most_used = ranking.most_used(names.map(|name| (name, Entry(name))), 8);
        assert_eq!(rows(&most_used), [names[2]]);
    }

    #[test]
    fn a_raise_moves_one_place_at_a_time_and_survives_a_restart() {
        let temp = TempDir::new().unwrap();
        let mut ranking = ranking(&temp);
        let names = ["Rank a", "My rank b", "Prank c"];
        let last = || RankKey::of(&Entry("Prank c"));

        for (selected, expected) in [(2, 1), (1, 0)] {
            let list = searched(&ranking, "rank", &names);
            ranking.step(last(), &list, selected, true).unwrap();
            let list = searched(&ranking, "rank", &names);
            assert_eq!(list[expected].row(), "Prank c");
        }
        let list = searched(&ranking, "rank", &names);
        assert!(ranking.step(last(), &list, 0, true).is_none());

        ranking = self::ranking(&temp);
        let list = searched(&ranking, "rank", &names);
        assert_eq!(rows(&list), ["Prank c", "Rank a", "My rank b"]);

        for expected in [1, 2] {
            let list = searched(&ranking, "rank", &names);
            ranking.step(last(), &list, expected - 1, false).unwrap();
            let list = searched(&ranking, "rank", &names);
            assert_eq!(list[expected].row(), "Prank c");
        }
    }

    #[test]
    fn a_raise_moves_past_one_row_even_when_every_row_matches_alike() {
        let temp = TempDir::new().unwrap();
        let mut ranking = ranking(&temp);
        let names = ["Rank a", "Rank b", "Rank c", "Rank d"];
        let moves = [
            ("Rank d", true, ["Rank a", "Rank b", "Rank d", "Rank c"]),
            ("Rank c", true, ["Rank a", "Rank b", "Rank c", "Rank d"]),
            ("Rank d", true, ["Rank a", "Rank b", "Rank d", "Rank c"]),
            ("Rank d", true, ["Rank a", "Rank d", "Rank b", "Rank c"]),
            ("Rank d", true, ["Rank d", "Rank a", "Rank b", "Rank c"]),
            ("Rank d", false, ["Rank a", "Rank d", "Rank b", "Rank c"]),
            ("Rank d", false, ["Rank a", "Rank b", "Rank d", "Rank c"]),
        ];
        for (name, up, expected) in moves {
            let list = searched(&ranking, "rank", &names);
            let selected = list.iter().position(|placed| placed.row() == name);
            ranking
                .step(RankKey::of(&Entry(name)), &list, selected.unwrap(), up)
                .unwrap();
            ranking = self::ranking(&temp);
            assert_eq!(rows(&searched(&ranking, "rank", &names)), expected);
        }
    }

    #[test]
    fn a_raise_saved_as_a_whole_number_still_counts() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("raises.toml"), "\"rank b\" = 93").unwrap();
        let ranking = ranking(&temp);
        let list = searched(&ranking, "rank", &["Rank a", "Rank b"]);
        assert_eq!(rows(&list), ["Rank b", "Rank a"]);
        assert!(list[0].is_raised() && !list[1].is_raised());
    }

    #[test]
    fn a_dated_list_keeps_its_order_until_a_row_is_raised() {
        let temp = TempDir::new().unwrap();
        let mut ranking = ranking(&temp);
        let names = ["newest", "older", "oldest"];
        let list = ranking.in_order(names.map(|name| (name, Entry(name))));
        assert_eq!(rows(&list), names);

        ranking
            .step(RankKey::of(&Entry("oldest")), &list, 2, true)
            .unwrap();

        let list = ranking.in_order(names.map(|name| (name, Entry(name))));
        assert_eq!(rows(&list), ["newest", "oldest", "older"]);
    }

    #[test]
    fn a_broken_raises_file_starts_empty() {
        let temp = TempDir::new().unwrap();
        std::fs::write(temp.path().join("raises.toml"), "not = = toml").unwrap();
        assert!(ranking(&temp).raises.is_empty());
    }
}
