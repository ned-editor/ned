//! Bounded fuzzy subsequence scoring and optimal alignment engine.
//!
//! Provides deterministic linear/quadratic bounded subsequence matching with
//! bonuses for word/path boundaries, consecutive hits, exact case, and basename
//! locality.

/// Maximum candidate character length evaluated in dynamic programming matrix.
const MAX_DP_CANDIDATE_LEN: usize = 1024;
/// Maximum query character length evaluated.
const MAX_QUERY_LEN: usize = 64;

/// Base score awarded for any matching character.
const SCORE_MATCH: i64 = 16;
/// Bonus awarded for consecutive character matches.
const BONUS_CONSECUTIVE: i64 = 24;
/// Bonus awarded for matching at the start of the candidate string.
const BONUS_START: i64 = 28;
/// Bonus awarded for matching immediately after a path separator (`/` or `\`).
const BONUS_PATH_BOUNDARY: i64 = 32;
/// Bonus awarded for matching immediately after a word delimiter (`_`, `-`, `.`, space).
const BONUS_WORD_BOUNDARY: i64 = 20;
/// Bonus awarded for camelCase boundary (lowercase followed by uppercase).
const BONUS_CAMEL: i64 = 18;
/// Bonus awarded for matching exact case.
const BONUS_EXACT_CASE: i64 = 8;
/// Bonus awarded for characters matched inside the filename basename.
const BONUS_BASENAME: i64 = 12;
/// Bonus awarded for matching the first character of the filename basename.
const BONUS_BASENAME_START: i64 = 30;

/// Represents the result of a successful fuzzy match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct fuzzy_match {
    /// Total computed match score (higher is better).
    pub score: i64,
    /// 0-based character indices within the candidate string that matched.
    pub indices: Vec<usize>,
}

/// Configuration options and execution state for fuzzy matching.
#[derive(Clone, Debug)]
pub struct fuzzy_matcher {
    /// Whether smart-case matching is enabled (case-insensitive unless query has uppercase).
    pub smart_case: bool,
    /// Maximum candidate length in characters before truncation.
    pub max_candidate_len: usize,
}

impl Default for fuzzy_matcher {
    fn default() -> Self {
        Self {
            smart_case: true,
            max_candidate_len: 4096,
        }
    }
}

impl fuzzy_matcher {
    /// Creates a new default fuzzy matcher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if `query` is a subsequence of `candidate` (smart-case honoured).
    ///
    /// Fast O(N) linear scan, zero allocations. Use this when only a boolean match decision
    /// is needed — no score, no alignment.
    #[must_use]
    pub fn is_match(&self, query: &str, candidate: &str) -> bool {
        if query.is_empty() {
            return true;
        }

        let q_chars: Vec<char> = query.chars().take(MAX_QUERY_LEN).collect();
        let effective_cap = self.max_candidate_len.min(MAX_DP_CANDIDATE_LEN);
        let c_chars: Vec<char> = candidate.chars().take(effective_cap).collect();

        if q_chars.len() > c_chars.len() {
            return false;
        }

        let case_insensitive = if self.smart_case {
            !q_chars.iter().any(|c| c.is_uppercase())
        } else {
            false
        };

        is_subsequence(&q_chars, &c_chars, case_insensitive)
    }

    /// Evaluates `candidate` against `query` and returns match score and indices if matched.
    #[must_use]
    pub fn score_candidate(&self, query: &str, candidate: &str) -> Option<fuzzy_match> {
        if query.is_empty() {
            return Some(fuzzy_match {
                score: 0,
                indices: Vec::new(),
            });
        }

        let q_chars: Vec<char> = query.chars().take(MAX_QUERY_LEN).collect();

        // Effective candidate cap: configured max, bounded by the absolute DP safety ceiling.
        let effective_cap = self.max_candidate_len.min(MAX_DP_CANDIDATE_LEN);
        let c_chars: Vec<char> = candidate.chars().take(effective_cap).collect();

        if q_chars.len() > c_chars.len() {
            return None;
        }

        let case_insensitive = if self.smart_case {
            !q_chars.iter().any(|c| c.is_uppercase())
        } else {
            false
        };

        // 1. Fast linear subsequence check (O(N) early exit with zero allocations)
        if !is_subsequence(&q_chars, &c_chars, case_insensitive) {
            return None;
        }

        // 2. Compute match scores and optimal alignment
        Self::align_and_score(&q_chars, &c_chars, case_insensitive)
    }

    /// Scores and ranks a collection of candidate items against `query`.
    ///
    /// Returns a list of `(original_index, fuzzy_match)` sorted descending by score,
    /// with deterministic tie-breaking preserving original item index order.
    /// At most `max_results` entries are returned; the rest are discarded.
    pub fn filter_and_rank<T, F>(
        &self,
        query: &str,
        items: &[T],
        key: F,
        max_results: usize,
    ) -> Vec<(usize, fuzzy_match)>
    where
        F: Fn(&T) -> &str,
    {
        if query.is_empty() {
            return items
                .iter()
                .enumerate()
                .take(max_results)
                .map(|(idx, _)| {
                    (
                        idx,
                        fuzzy_match {
                            score: 0,
                            indices: Vec::new(),
                        },
                    )
                })
                .collect();
        }

        let mut results = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            let text = key(item);
            if let Some(m) = self.score_candidate(query, text) {
                results.push((idx, m));
            }
        }

        // Deterministic sort: highest score first, stable tie-break on lower index
        results.sort_by(|(idx_a, match_a), (idx_b, match_b)| {
            match_b
                .score
                .cmp(&match_a.score)
                .then_with(|| idx_a.cmp(idx_b))
        });

        results.truncate(max_results);
        results
    }

    /// Computes optimal score and matching indices using dynamic programming alignment.
    ///
    /// Uses two rolling score rows (previous / current) instead of a full m×n matrix, so
    /// each candidate costs O(n) score memory rather than O(m×n). The parent table is still
    /// O(m×n) for backtracking, but the big `i64` matrix is eliminated.
    #[allow(clippy::too_many_lines, clippy::cast_possible_wrap)]
    fn align_and_score(
        q_chars: &[char],
        c_chars: &[char],
        case_insensitive: bool,
    ) -> Option<fuzzy_match> {
        let m = q_chars.len();
        // c_chars is already capped at effective_cap (<= MAX_DP_CANDIDATE_LEN) by the caller.
        let n = c_chars.len();

        let last_slash_idx = c_chars[..n].iter().rposition(|&c| c == '/' || c == '\\');

        // Rolling score rows: prev_row holds scores for query prefix i-1,
        // curr_row is built for prefix i from prev_row.
        let mut prev_row = vec![i64::MIN; n];
        let mut curr_row = vec![i64::MIN; n];

        // Parent table for backtracking: parent[i * n + j] = candidate index k < j.
        let mut parent: Vec<Option<usize>> = vec![None; m * n];

        // Row 0: matching first query character
        let q0 = q_chars[0];
        for j in 0..n {
            let cj = c_chars[j];
            if chars_match(q0, cj, case_insensitive) {
                let mut score = SCORE_MATCH;
                score += compute_boundary_bonus(c_chars, j, last_slash_idx);
                if q0 == cj {
                    score += BONUS_EXACT_CASE;
                }
                // Slight penalty for distance from start of string or basename
                let dist_penalty = if let Some(slash) = last_slash_idx {
                    if j > slash {
                        ((j - slash - 1) as i64).min(10)
                    } else {
                        (j as i64).min(20)
                    }
                } else {
                    (j as i64).min(20)
                };
                prev_row[j] = score - dist_penalty;
            }
        }

        // Subsequent rows
        for (i, &qi) in q_chars.iter().enumerate().take(m).skip(1) {
            // Track maximum score in previous row up to j - 1
            let mut best_prev_k: Option<usize> = None;
            let mut best_prev_score = i64::MIN;

            // Reset current row
            curr_row.fill(i64::MIN);

            for j in 0..n {
                let cj = c_chars[j];

                // Update best_prev before considering matching at j
                if j > 0 {
                    let k = j - 1;
                    let prev_val = prev_row[k];
                    if prev_val > best_prev_score {
                        best_prev_score = prev_val;
                        best_prev_k = Some(k);
                    }
                }

                if !chars_match(qi, cj, case_insensitive) {
                    continue;
                }

                let mut current_best = i64::MIN;
                let mut chosen_parent = None;

                // Option A: Consecutive match from immediately preceding character (j - 1)
                if j > 0 {
                    let consec_prev = prev_row[j - 1];
                    if consec_prev != i64::MIN {
                        let mut consec_score = consec_prev + SCORE_MATCH + BONUS_CONSECUTIVE;
                        if qi == cj {
                            consec_score += BONUS_EXACT_CASE;
                        }
                        if let Some(slash) = last_slash_idx {
                            if j > slash {
                                consec_score += BONUS_BASENAME;
                            }
                        }
                        if consec_score > current_best {
                            current_best = consec_score;
                            chosen_parent = Some(j - 1);
                        }
                    }
                }

                // Option B: Match from any earlier candidate position k < j - 1
                if let Some(k) = best_prev_k {
                    if k < j.saturating_sub(1) && best_prev_score != i64::MIN {
                        let mut non_consec = best_prev_score + SCORE_MATCH;
                        non_consec += compute_boundary_bonus(c_chars, j, last_slash_idx);
                        if qi == cj {
                            non_consec += BONUS_EXACT_CASE;
                        }
                        let gap = ((j - k) as i64).min(10);
                        non_consec -= gap;
                        if non_consec > current_best {
                            current_best = non_consec;
                            chosen_parent = Some(k);
                        }
                    }
                }

                if current_best != i64::MIN {
                    curr_row[j] = current_best;
                    parent[i * n + j] = chosen_parent;
                }
            }

            // Swap rows: curr_row becomes prev_row for the next query character.
            std::mem::swap(&mut prev_row, &mut curr_row);
        }

        // After the final swap, prev_row holds the last query row (m - 1).
        let mut best_last_j = None;
        let mut best_total_score = i64::MIN;

        for (j, &score) in prev_row.iter().enumerate() {
            if score > best_total_score {
                best_total_score = score;
                best_last_j = Some(j);
            }
        }

        let best_j = best_last_j?;

        // Backtrack to extract matched indices
        let mut indices = Vec::with_capacity(m);
        let mut curr_j = best_j;
        indices.push(curr_j);

        for i in (1..m).rev() {
            let row_offset = i * n;
            let p = parent[row_offset + curr_j]?;
            indices.push(p);
            curr_j = p;
        }

        indices.reverse();

        // Apply slight total length penalty so more concise matches rank higher
        let length_penalty = (c_chars.len() as i64) / 4;
        let final_score = best_total_score.saturating_sub(length_penalty);

        Some(fuzzy_match {
            score: final_score,
            indices,
        })
    }
}

/// Checks if character `query_char` matches `cand_char` honoring case insensitivity.
#[inline]
fn chars_match(query_char: char, cand_char: char, case_insensitive: bool) -> bool {
    if case_insensitive {
        query_char.eq_ignore_ascii_case(&cand_char)
    } else {
        query_char == cand_char
    }
}

/// Performs a fast linear subsequence verification across `q_chars` and `c_chars`.
fn is_subsequence(q_chars: &[char], c_chars: &[char], case_insensitive: bool) -> bool {
    let mut qi = 0;
    for &c in c_chars {
        if chars_match(q_chars[qi], c, case_insensitive) {
            qi += 1;
            if qi == q_chars.len() {
                return true;
            }
        }
    }
    false
}

/// Computes boundary bonus for candidate character at index `j`.
fn compute_boundary_bonus(c_chars: &[char], j: usize, last_slash_idx: Option<usize>) -> i64 {
    let mut bonus = 0;

    if j == 0 {
        bonus += BONUS_START;
    } else {
        let prev = c_chars[j - 1];
        if prev == '/' || prev == '\\' {
            bonus += BONUS_PATH_BOUNDARY;
        } else if prev == '_' || prev == '-' || prev == '.' || prev == ' ' || prev == ':' {
            bonus += BONUS_WORD_BOUNDARY;
        } else if prev.is_lowercase() && c_chars[j].is_uppercase() {
            bonus += BONUS_CAMEL;
        }
    }

    if let Some(slash) = last_slash_idx {
        if j == slash + 1 {
            bonus += BONUS_BASENAME_START;
        } else if j > slash {
            bonus += BONUS_BASENAME;
        }
    }

    bonus
}

/// Convenience helper scoring a single candidate string with default options.
#[must_use]
pub fn score_candidate(query: &str, candidate: &str) -> Option<fuzzy_match> {
    fuzzy_matcher::default().score_candidate(query, candidate)
}

/// Convenience helper returning the matched character indices for `text` given `query`.
#[must_use]
pub fn match_indices(query: &str, text: &str) -> Vec<usize> {
    score_candidate(query, text)
        .map(|m| m.indices)
        .unwrap_or_default()
}

/// Returns `true` if `query` is a subsequence of `candidate` (case rules honoured by `smart_case`).
///
/// This is the fast O(N) linear scan with zero allocations — useful when the caller only needs
/// to know whether a match exists, without computing a score or alignment.
#[must_use]
pub fn is_match(query: &str, candidate: &str) -> bool {
    fuzzy_matcher::default().is_match(query, candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_match_scores_and_indices() {
        let m = score_candidate("abc", "abc").unwrap();
        assert_eq!(m.indices, vec![0, 1, 2]);
        assert!(m.score > 0);
    }

    #[test]
    fn subsequence_match() {
        let m = score_candidate("ac", "abcdef").unwrap();
        assert_eq!(m.indices, vec![0, 2]);
    }

    #[test]
    fn no_match_returns_none() {
        assert!(score_candidate("xyz", "abc").is_none());
        assert!(score_candidate("abcd", "abc").is_none());
    }

    #[test]
    fn empty_query_matches_everything() {
        let m = score_candidate("", "anything").unwrap();
        assert_eq!(m.score, 0);
        assert_eq!(m.indices, Vec::<usize>::new());
    }

    #[test]
    fn smart_case_ignores_case_for_lowercase_query() {
        let m = score_candidate("abc", "ABC").unwrap();
        assert_ne!(m.indices, Vec::new());
    }

    #[test]
    fn case_sensitive_when_query_has_uppercase() {
        // 'A' != 'a' in case-sensitive mode, so "Abc" cannot match "abc"
        assert!(score_candidate("Abc", "abc").is_none());
    }

    #[test]
    fn is_match_boolean() {
        assert!(is_match("abc", "aabbcc"));
        assert!(!is_match("xyz", "abc"));
        assert!(is_match("", "anything"));
    }

    #[test]
    fn filter_and_rank_orders_by_score() {
        let matcher = fuzzy_matcher::default();
        let items = vec!["zxy", "abc", "axbyc"];
        let ranked = matcher.filter_and_rank("abc", &items, |s| *s, 10);
        assert_ne!(ranked, Vec::new());
        // Scores should be descending
        for w in ranked.windows(2) {
            assert!(w[0].1.score >= w[1].1.score);
        }
    }

    #[test]
    fn filter_and_rank_caps_results() {
        let matcher = fuzzy_matcher::default();
        let items: Vec<String> = (0..100).map(|i| format!("item{i}")).collect();
        let ranked = matcher.filter_and_rank("item", &items, |s| s.as_str(), 5);
        assert_eq!(ranked.len(), 5);
    }

    #[test]
    fn boundary_bonus_after_path_separator() {
        // Match after '/' should get path boundary bonus
        let m1 = score_candidate("b", "a/b").unwrap();
        let m2 = score_candidate("b", "ab").unwrap();
        // Both match single char 'b', but "a/b" has path boundary before 'b'
        assert!(m1.score >= m2.score);
    }
}
