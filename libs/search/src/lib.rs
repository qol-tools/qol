#[derive(Debug, Clone, PartialEq)]
pub struct FuzzyMatch {
    score: i32,
    pub positions: Vec<usize>,
}

impl FuzzyMatch {
    pub fn score(&self) -> i32 {
        self.score
    }

    pub fn behind(mut self, by: u32) -> Self {
        self.score = self.score.saturating_add_unsigned(by);
        self
    }

    pub fn and(mut self, other: Self) -> Self {
        self.score += other.score;
        self.positions.extend(other.positions);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreparedFuzzyQuery {
    query_orig: Vec<char>,
    query_lower: Vec<char>,
}

pub fn prepare_fuzzy_query(query: &str) -> PreparedFuzzyQuery {
    PreparedFuzzyQuery {
        query_orig: query.chars().collect(),
        query_lower: query.chars().flat_map(|c| c.to_lowercase()).collect(),
    }
}

pub fn fuzzy_match(query: &str, candidate: &str) -> Option<FuzzyMatch> {
    let prepared = prepare_fuzzy_query(query);
    fuzzy_match_prepared(&prepared, candidate)
}

pub fn fuzzy_match_prepared(prepared: &PreparedFuzzyQuery, candidate: &str) -> Option<FuzzyMatch> {
    if prepared.query_orig.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: vec![],
        });
    }
    if !contains_subsequence(&prepared.query_lower, candidate) {
        return None;
    }

    let c_orig: Vec<char> = candidate.chars().collect();
    let c_lower: Vec<char> = candidate.chars().map(lower_first).collect();

    let greedy = score_pass(
        &prepared.query_lower,
        &prepared.query_orig,
        &c_orig,
        &c_lower,
        false,
    );
    let boundary = score_pass(
        &prepared.query_lower,
        &prepared.query_orig,
        &c_orig,
        &c_lower,
        true,
    );
    let contiguous = score_contiguous_pass(
        &prepared.query_lower,
        &prepared.query_orig,
        &c_orig,
        &c_lower,
    );
    let word_match = score_word_match_pass(
        &prepared.query_lower,
        &prepared.query_orig,
        &c_orig,
        &c_lower,
    );

    [greedy, boundary, contiguous, word_match]
        .into_iter()
        .flatten()
        .min_by_key(|m| m.score)
}

fn contains_subsequence(query_lower: &[char], candidate: &str) -> bool {
    let mut remaining = query_lower.iter();
    let mut next = remaining.next();
    for c in candidate.chars() {
        let Some(&wanted) = next else { break };
        if lower_first(c) == wanted {
            next = remaining.next();
        }
    }
    next.is_none()
}

fn lower_first(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else {
        c.to_lowercase().next().unwrap()
    }
}

fn score_pass(
    query: &[char],
    query_orig: &[char],
    candidate: &[char],
    candidate_lower: &[char],
    prefer_boundary: bool,
) -> Option<FuzzyMatch> {
    let mut positions = Vec::with_capacity(query.len());
    let mut start = 0;

    for &qc in query {
        let pos = if prefer_boundary {
            find_boundary_match(qc, candidate, candidate_lower, start)
        } else {
            find_first_match(qc, candidate_lower, start)
        };

        let p = pos?;
        positions.push(p);
        start = p + 1;
    }

    Some(FuzzyMatch {
        score: compute_score(&positions, candidate, query_orig),
        positions,
    })
}

fn matching_windows<'a>(
    query: &'a [char],
    candidate_lower: &'a [char],
) -> impl Iterator<Item = (usize, usize)> + 'a {
    (0..=candidate_lower.len() - query.len()).filter_map(move |start| {
        let end = start + query.len();
        query
            .iter()
            .zip(candidate_lower[start..end].iter())
            .all(|(q, c)| q == c)
            .then_some((start, end))
    })
}

fn keep_first_on_tie(matches: impl Iterator<Item = FuzzyMatch>) -> Option<FuzzyMatch> {
    let mut best: Option<FuzzyMatch> = None;
    for candidate_match in matches {
        best = match best {
            Some(current) if current.score <= candidate_match.score => Some(current),
            _ => Some(candidate_match),
        };
    }
    best
}

fn score_contiguous_pass(
    query: &[char],
    query_orig: &[char],
    candidate: &[char],
    candidate_lower: &[char],
) -> Option<FuzzyMatch> {
    if query.len() > candidate_lower.len() {
        return None;
    }

    keep_first_on_tie(
        matching_windows(query, candidate_lower).map(|(start, end)| {
            let positions: Vec<usize> = (start..end).collect();
            FuzzyMatch {
                score: compute_score(&positions, candidate, query_orig),
                positions,
            }
        }),
    )
}

fn score_word_match_pass(
    query: &[char],
    query_orig: &[char],
    candidate: &[char],
    candidate_lower: &[char],
) -> Option<FuzzyMatch> {
    if query.len() > candidate_lower.len() {
        return None;
    }

    keep_first_on_tie(
        matching_windows(query, candidate_lower).filter_map(|(start, end)| {
            let at_word_start = start == 0 || is_separator(candidate[start - 1]);
            let at_word_end = end == candidate_lower.len() || is_separator(candidate[end]);
            if !at_word_start || !at_word_end {
                return None;
            }

            let positions: Vec<usize> = (start..end).collect();
            let word_bonus = -10 * query.len() as i32;
            Some(FuzzyMatch {
                score: compute_score(&positions, candidate, query_orig) + word_bonus,
                positions,
            })
        }),
    )
}

fn is_separator(c: char) -> bool {
    c == ' ' || c == '-' || c == '_' || c == '/'
}

fn find_first_match(query_char: char, candidate_lower: &[char], start: usize) -> Option<usize> {
    candidate_lower[start..]
        .iter()
        .position(|&c| c == query_char)
        .map(|p| p + start)
}

fn find_boundary_match(
    query_char: char,
    candidate: &[char],
    candidate_lower: &[char],
    start: usize,
) -> Option<usize> {
    let mut first = None;
    for (i, &ch) in candidate_lower.iter().enumerate().skip(start) {
        if ch == query_char {
            if first.is_none() {
                first = Some(i);
            }
            if is_boundary(candidate, i) {
                return Some(i);
            }
        }
    }
    first
}

fn is_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }

    let prev = chars[idx - 1];
    let curr = chars[idx];
    prev == ' '
        || prev == '-'
        || prev == '_'
        || prev == '/'
        || (curr.is_uppercase() && prev.is_lowercase())
}

fn compute_score(positions: &[usize], candidate: &[char], query_orig: &[char]) -> i32 {
    let mut score = 0i32;
    let query_len = query_orig.len();

    for (i, &pos) in positions.iter().enumerate() {
        let gap = if i == 0 && pos > 0 && is_boundary(candidate, pos) {
            pos.min(1)
        } else if i == 0 {
            pos
        } else {
            pos - positions[i - 1] - 1
        };

        score += gap as i32 * 3;

        if i > 0 && gap == 0 {
            score -= 4;
        }

        if is_boundary(candidate, pos) {
            score -= 6;
        }

        if pos == 0 {
            score -= 8;
        }

        if i < query_orig.len() && candidate[pos] == query_orig[i] {
            score -= 2;
        }
    }

    if query_len > 1 && is_fully_contiguous(positions) {
        score -= 12 * query_len as i32;
    }

    score
}

fn is_fully_contiguous(positions: &[usize]) -> bool {
    positions.len() > 1
        && positions
            .windows(2)
            .all(|window| window[1] == window[0] + 1)
}

#[cfg(test)]
mod tests {
    use super::fuzzy_match;

    #[test]
    fn word_match_beats_contiguous_substring() {
        let vscode = fuzzy_match("code", "Visual Studio Code").unwrap();
        let xcode = fuzzy_match("code", "Xcode").unwrap();
        assert!(
            vscode.score < xcode.score,
            "Visual Studio Code ({}) should score better than Xcode ({})",
            vscode.score,
            xcode.score
        );
    }

    #[test]
    fn word_match_not_triggered_for_substring() {
        let xcode = fuzzy_match("code", "Xcode").unwrap();
        let vscode = fuzzy_match("code", "Visual Studio Code").unwrap();
        assert!(xcode.score > vscode.score);
    }

    #[test]
    fn word_boundary_match_beats_non_boundary_substring() {
        let teams = fuzzy_match("team", "Microsoft Teams").unwrap();
        let steam = fuzzy_match("team", "Steam").unwrap();
        assert!(
            teams.score < steam.score,
            "Microsoft Teams ({}) should score better than Steam ({})",
            teams.score,
            steam.score
        );
    }

    #[test]
    fn unicode_lowercase_expansion_does_not_panic() {
        let result = fuzzy_match("l", "İstanbul").expect("should match trailing l in İstanbul");
        assert_eq!(result.positions, vec![7]);
    }

    #[test]
    fn non_ascii_candidates_match_case_insensitively() {
        assert!(fuzzy_match("éla", "Élan Vital").is_some());
        assert!(fuzzy_match("ÉLA", "élan vital").is_some());
    }

    #[test]
    fn out_of_order_query_is_rejected() {
        assert!(fuzzy_match("xof", "Firefox").is_none());
        assert!(fuzzy_match("ffx", "Firefox").is_some());
    }

    #[test]
    fn case_bonus_favors_exact_case() {
        let exact = fuzzy_match("Code", "Visual Studio Code").unwrap();
        let lower = fuzzy_match("code", "Visual Studio Code").unwrap();
        assert!(
            exact.score < lower.score,
            "Exact case ({}) should score better than lowercase ({})",
            exact.score,
            lower.score
        );
    }
}
