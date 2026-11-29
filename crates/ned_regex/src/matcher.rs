//! Thompson NFA (`PikeVM`) matching engine for `ned_regex`.

use crate::compiler::{inst, nfa_program};

/// Represents a matched range within haystack text by byte offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct regex_match {
    /// Start byte offset (inclusive).
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
    /// Capture group matches, where index 0 is the full match.
    /// `None` if the group did not participate in the match.
    pub captures: Vec<Option<regex_match>>,
}

impl regex_match {
    /// Constructs a new match range with no captures.
    #[inline]
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            captures: Vec::new(),
        }
    }

    /// Constructs a new match range with captures.
    #[inline]
    #[must_use]
    pub fn new_with_captures(start: usize, end: usize, captures: Vec<Option<regex_match>>) -> Self {
        Self {
            start,
            end,
            captures,
        }
    }

    /// Returns the matched byte range.
    #[inline]
    #[must_use]
    pub const fn range(&self) -> std::ops::Range<usize> {
        self.start..self.end
    }

    /// Extracts the matched substring from `haystack`.
    #[inline]
    #[must_use]
    pub fn as_str<'a>(&self, haystack: &'a str) -> &'a str {
        &haystack[self.start..self.end]
    }

    /// Extracts the substring for capture group `index` from `haystack`.
    /// Returns `None` if the group did not participate or index is out of bounds.
    #[inline]
    #[must_use]
    pub fn capture<'a>(&self, haystack: &'a str, index: usize) -> Option<&'a str> {
        self.captures.get(index).and_then(|m| m.as_ref()).map(|m| m.as_str(haystack))
    }
}

#[derive(Clone, Debug)]
/// A single NFA execution thread during `PikeVM` simulation.
struct thread {
    /// Current instruction pointer (program counter).
    pc: usize,
    /// Starting byte offset of this thread's match attempt.
    start_byte: usize,
    /// Capture group start/end byte offsets.
    /// Index 0 is reserved for the full match (set at `match_success`).
    /// Index i (i >= 1) holds the start byte of capture group i.
    captures: Vec<Option<(usize, usize)>>,
}

/// `PikeVM` execution context.
pub struct pattern_matcher<'a> {
    /// Compiled NFA program to execute against.
    program: &'a nfa_program,
}

impl<'a> pattern_matcher<'a> {
    /// Creates a new matcher for compiled NFA `program`.
    #[inline]
    #[must_use]
    pub const fn new(program: &'a nfa_program) -> Self {
        Self { program }
    }

    /// Creates a new thread at `pc` starting at `start_byte` with capture storage.
    fn thread_at(&self, pc: usize, start_byte: usize) -> thread {
        let captures = if self.program.num_captures > 0 {
            vec![None; self.program.num_captures + 1]
        } else {
            Vec::new()
        };
        thread {
            pc,
            start_byte,
            captures,
        }
    }

    /// Searches for the leftmost match in `haystack` starting at `start_byte`.
    ///
    /// The single-threaded simulation loop is intentionally kept together so the
    /// thread visit-generation logic stays local; the line-limit lint is allowed here.
    #[allow(clippy::too_many_lines)]
    #[must_use]
    pub fn find_at(&self, haystack: &str, start_byte: usize) -> Option<regex_match> {
        let start_byte = if start_byte >= haystack.len() {
            haystack.len()
        } else if haystack.is_char_boundary(start_byte) {
            start_byte
        } else {
            haystack
                .char_indices()
                .map(|(i, _)| i)
                .find(|&i| i >= start_byte)
                .unwrap_or(haystack.len())
        };

        // Fast path: if we have a literal prefix AND case-sensitive matching, use string search
        // For case-insensitive, fall back to slow path (would need case-insensitive string search)
        if !self.program.case_insensitive {
            if let Some(prefix) = &self.program.literal_prefix {
                return self.find_at_with_prefix(haystack, start_byte, prefix);
            }
        }

        self.find_at_slow(haystack, start_byte)
    }

    /// Fast path using literal prefix for candidate position search.
    fn find_at_with_prefix(&self, haystack: &str, start_byte: usize, prefix: &str) -> Option<regex_match> {
        let search_start = start_byte.min(haystack.len());
        let haystack_suffix = &haystack[search_start..];

        // Find all occurrences of the prefix
        let mut candidate_pos = haystack_suffix.find(prefix);
        while let Some(rel_pos) = candidate_pos {
            let abs_pos = search_start + rel_pos;
            // Run NFA simulation starting at this candidate position
            if let Some(m) = self.run_nfa_at(haystack, abs_pos) {
                return Some(m.clone());
            }
            // Continue searching for next occurrence
            let next_search_start = abs_pos + 1;
            if next_search_start >= haystack.len() {
                break;
            }
            candidate_pos = haystack[next_search_start..].find(prefix).map(|p| p + next_search_start - search_start);
        }
        None
    }

    /// Original NFA simulation (slow path without prefix optimization).
    #[allow(clippy::too_many_lines)]
    fn find_at_slow(&self, haystack: &str, start_byte: usize) -> Option<regex_match> {
        let mut curr_threads = Vec::with_capacity(32);
        let mut next_threads = Vec::with_capacity(32);
        let mut visited = vec![0u32; self.program.insts.len()];
        let mut gen = 1u32;

        let mut best_match: Option<regex_match> = None;

        for (rel_offset, c) in haystack[start_byte..].char_indices() {
            let curr_byte = start_byte + rel_offset;
            let next_byte = curr_byte + c.len_utf8();

            // If unanchored (or anchored at start_line at an allowed boundary), spawn a thread
            let can_spawn = if self.program.is_anchored_start {
                if self.program.multi_line {
                    curr_byte == 0 || (curr_byte > 0 && haystack[..curr_byte].ends_with('\n'))
                } else {
                    curr_byte == 0
                }
            } else {
                true
            };

            if can_spawn {
                let should_spawn = match best_match {
                    Some(ref m) => curr_byte < m.start,
                    None => true,
                };

                if should_spawn {
                    self.add_thread(
                        self.thread_at(0, curr_byte),
                        curr_byte,
                        haystack,
                        &mut curr_threads,
                        &mut visited,
                        gen,
                        &mut best_match,
                    );
                }
            }

            // Check if we have an optimal match and no earlier starting threads remain
            if let Some(ref m) = best_match {
                if (curr_threads.is_empty() || curr_threads.iter().all(|t| t.start_byte > m.start))
                    && (m.start != m.end || curr_byte > m.start)
                {
                    return Some(m.clone());
                }
            }

            // Step active threads across character `c`
            gen = gen.wrapping_add(1);
            if gen == 0 {
                visited.fill(0);
                gen = 1;
            }

            for t in curr_threads.drain(..) {
                if let Some(ref m) = best_match {
                    if t.start_byte > m.start {
                        continue;
                    }
                }

                if t.pc >= self.program.insts.len() {
                    continue;
                }

                match &self.program.insts[t.pc] {
                    inst::char {
                        c: target_c,
                        folded,
                        case_insensitive,
                    } => {
                        let matched = if *case_insensitive {
                            // Use precomputed folded character for fast comparison
                            c.to_ascii_lowercase() == *folded
                        } else {
                            c == *target_c
                        };

                        if matched {
                            self.add_thread(
                                thread {
                                    pc: t.pc + 1,
                                    start_byte: t.start_byte,
                                    captures: t.captures.clone(),
                                },
                                next_byte,
                                haystack,
                                &mut next_threads,
                                &mut visited,
                                gen,
                                &mut best_match,
                            );
                        }
                    }
                    inst::char_class {
                        ranges,
                        folded_ranges,
                        negated,
                        case_insensitive,
                    } => {
                        let in_ranges = if *case_insensitive {
                            // Use precomputed folded ranges
                            folded_ranges.iter().any(|(s, e)| {
                                let lc = c.to_ascii_lowercase();
                                lc >= *s && lc <= *e
                            })
                        } else {
                            ranges.iter().any(|(s, e)| c >= *s && c <= *e)
                        };

                        let matched = in_ranges != *negated;
                        if matched {
                            self.add_thread(
                                thread {
                                    pc: t.pc + 1,
                                    start_byte: t.start_byte,
                                    captures: t.captures.clone(),
                                },
                                next_byte,
                                haystack,
                                &mut next_threads,
                                &mut visited,
                                gen,
                                &mut best_match,
                            );
                        }
                    }
                    inst::any_char {
                        dot_matches_newline,
                    } if (*dot_matches_newline || c != '\n') => {
                        self.add_thread(
                            thread {
                                pc: t.pc + 1,
                                start_byte: t.start_byte,
                                captures: t.captures.clone(),
                            },
                            next_byte,
                            haystack,
                            &mut next_threads,
                            &mut visited,
                            gen,
                            &mut best_match,
                        );
                    }
                    _ => {}
                }
            }

            std::mem::swap(&mut curr_threads, &mut next_threads);
        }

        // Final evaluation at end of haystack
        let curr_byte = haystack.len();
        let can_spawn = if self.program.is_anchored_start {
            if self.program.multi_line {
                curr_byte == 0 || (curr_byte > 0 && haystack[..curr_byte].ends_with('\n'))
            } else {
                curr_byte == 0
            }
        } else {
            true
        };

        if can_spawn {
            let should_spawn = match best_match {
                Some(ref m) => curr_byte < m.start,
                None => true,
            };

            if should_spawn {
                self.add_thread(
                    self.thread_at(0, curr_byte),
                    curr_byte,
                    haystack,
                    &mut curr_threads,
                    &mut visited,
                    gen,
                    &mut best_match,
                );
            }
        }

        best_match
    }

    /// Runs NFA simulation starting at a specific byte position.
    /// Returns the first match found at or after this position.
    ///
    /// This is the core `PikeVM` loop; splitting it would thread `best_match`, `visited`,
    /// `gen`, and the thread vectors through many helpers without improving clarity.
    #[allow(clippy::too_many_lines)]
    fn run_nfa_at(&self, haystack: &str, start_byte: usize) -> Option<regex_match> {
        let mut curr_threads = Vec::with_capacity(32);
        let mut next_threads = Vec::with_capacity(32);
        let mut visited = vec![0u32; self.program.insts.len()];
        let mut gen = 1u32;

        let mut best_match: Option<regex_match> = None;

        // Spawn initial thread at start_byte
        self.add_thread(
            self.thread_at(0, start_byte),
            start_byte,
            haystack,
            &mut curr_threads,
            &mut visited,
            gen,
            &mut best_match,
        );

        // Process characters from start_byte onwards
        for (rel_offset, c) in haystack[start_byte..].char_indices() {
            let curr_byte = start_byte + rel_offset;
            let next_byte = curr_byte + c.len_utf8();

            // Check if we have an optimal match and no earlier starting threads remain
            if let Some(ref m) = best_match {
                if (curr_threads.is_empty() || curr_threads.iter().all(|t| t.start_byte > m.start))
                    && (m.start != m.end || curr_byte > m.start)
                {
                    return Some(m.clone());
                }
            }

            // Step active threads across character `c`
            gen = gen.wrapping_add(1);
            if gen == 0 {
                visited.fill(0);
                gen = 1;
            }

            for t in curr_threads.drain(..) {
                if let Some(ref m) = best_match {
                    if t.start_byte > m.start {
                        continue;
                    }
                }

                if t.pc >= self.program.insts.len() {
                    continue;
                }

                match &self.program.insts[t.pc] {
                    inst::char {
                        c: target_c,
                        folded,
                        case_insensitive,
                    } => {
                        let matched = if *case_insensitive {
                            // Use precomputed folded character for fast comparison
                            c.to_ascii_lowercase() == *folded
                        } else {
                            c == *target_c
                        };

                        if matched {
                            self.add_thread(
                                thread {
                                    pc: t.pc + 1,
                                    start_byte: t.start_byte,
                                    captures: t.captures.clone(),
                                },
                                next_byte,
                                haystack,
                                &mut next_threads,
                                &mut visited,
                                gen,
                                &mut best_match,
                            );
                        }
                    }
                    inst::char_class {
                        ranges,
                        folded_ranges,
                        negated,
                        case_insensitive,
                    } => {
                        let in_ranges = if *case_insensitive {
                            // Use precomputed folded ranges
                            folded_ranges.iter().any(|(s, e)| {
                                let lc = c.to_ascii_lowercase();
                                lc >= *s && lc <= *e
                            })
                        } else {
                            ranges.iter().any(|(s, e)| c >= *s && c <= *e)
                        };

                        let matched = in_ranges != *negated;
                        if matched {
                            self.add_thread(
                                thread {
                                    pc: t.pc + 1,
                                    start_byte: t.start_byte,
                                    captures: t.captures.clone(),
                                },
                                next_byte,
                                haystack,
                                &mut next_threads,
                                &mut visited,
                                gen,
                                &mut best_match,
                            );
                        }
                    }
                    inst::any_char {
                        dot_matches_newline,
                    } if (*dot_matches_newline || c != '\n') => {
                        self.add_thread(
                            thread {
                                pc: t.pc + 1,
                                start_byte: t.start_byte,
                                captures: t.captures.clone(),
                            },
                            next_byte,
                            haystack,
                            &mut next_threads,
                            &mut visited,
                            gen,
                            &mut best_match,
                        );
                    }
                    _ => {}
                }
            }

            std::mem::swap(&mut curr_threads, &mut next_threads);
        }

        // Final evaluation at end of haystack
        let curr_byte = haystack.len();
        if let Some(ref m) = best_match {
            if (curr_threads.is_empty() || curr_threads.iter().all(|t| t.start_byte > m.start))
                && (m.start != m.end || curr_byte > m.start)
            {
                return Some(m.clone());
            }
        }

        best_match
    }

    /// Recursively follows NFA transitions from thread `t`, recording matches and
    /// enqueuing successor threads. Takes 8 arguments to carry the full simulation
    /// state; splitting it would thread more state through without clarity gain.
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_lines)]
    fn add_thread(
        &self,
        t: thread,
        curr_byte: usize,
        haystack: &str,
        thread_list: &mut Vec<thread>,
        visited: &mut [u32],
        gen: u32,
        best_match: &mut Option<regex_match>,
    ) {
        if t.pc >= self.program.insts.len() {
            return;
        }

        if visited[t.pc] == gen {
            return;
        }
        visited[t.pc] = gen;

        match &self.program.insts[t.pc] {
            inst::match_success => {
                // Build captures: index 0 = full match, index i = capture group i
                let mut captures = vec![None; self.program.num_captures + 1];
                captures[0] = Some(regex_match::new(t.start_byte, curr_byte));
                for (i, cap) in t.captures.iter().enumerate().skip(1) {
                    if let Some((start, end)) = cap {
                        captures[i] = Some(regex_match::new(*start, *end));
                    }
                }
                let candidate = regex_match::new_with_captures(t.start_byte, curr_byte, captures);
                match best_match {
                    None => {
                        *best_match = Some(candidate);
                    }
                    Some(ref current) => {
                        if candidate.start < current.start
                            || (candidate.start == current.start && candidate.end >= current.end)
                        {
                            *best_match = Some(candidate);
                        }
                    }
                }
            }
            inst::split { target1, target2 } => {
                let (t1, t2) = (*target1, *target2);
                self.add_thread(
                    thread {
                        pc: t1,
                        start_byte: t.start_byte,
                        captures: t.captures.clone(),
                    },
                    curr_byte,
                    haystack,
                    thread_list,
                    visited,
                    gen,
                    best_match,
                );
                self.add_thread(
                    thread {
                        pc: t2,
                        start_byte: t.start_byte,
                        captures: t.captures.clone(),
                    },
                    curr_byte,
                    haystack,
                    thread_list,
                    visited,
                    gen,
                    best_match,
                );
            }
            inst::jump { target } => {
                let target = *target;
                self.add_thread(
                    thread {
                        pc: target,
                        start_byte: t.start_byte,
                        captures: t.captures.clone(),
                    },
                    curr_byte,
                    haystack,
                    thread_list,
                    visited,
                    gen,
                    best_match,
                );
            }
            inst::assert_start_line => {
                let at_line_start = if self.program.multi_line {
                    curr_byte == 0 || (curr_byte > 0 && haystack[..curr_byte].ends_with('\n'))
                } else {
                    curr_byte == 0
                };
                if at_line_start {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::assert_end_line => {
                let at_line_end = if self.program.multi_line {
                    curr_byte == haystack.len()
                        || haystack[curr_byte..].starts_with('\n')
                        || haystack[curr_byte..].starts_with("\r\n")
                } else {
                    curr_byte == haystack.len()
                };
                if at_line_end {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::assert_start_buffer => {
                if curr_byte == 0 {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::assert_end_buffer => {
                if curr_byte == haystack.len() {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::assert_word_boundary => {
                let prev_word = if curr_byte > 0 {
                    haystack[..curr_byte]
                        .chars()
                        .next_back()
                        .is_some_and(is_word_char)
                } else {
                    false
                };
                let curr_word = if curr_byte < haystack.len() {
                    haystack[curr_byte..]
                        .chars()
                        .next()
                        .is_some_and(is_word_char)
                } else {
                    false
                };

                if prev_word != curr_word {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::assert_non_word_boundary => {
                let prev_word = if curr_byte > 0 {
                    haystack[..curr_byte]
                        .chars()
                        .next_back()
                        .is_some_and(is_word_char)
                } else {
                    false
                };
                let curr_word = if curr_byte < haystack.len() {
                    haystack[curr_byte..]
                        .chars()
                        .next()
                        .is_some_and(is_word_char)
                } else {
                    false
                };

                if prev_word == curr_word {
                    self.add_thread(
                        thread {
                            pc: t.pc + 1,
                            start_byte: t.start_byte,
                            captures: t.captures.clone(),
                        },
                        curr_byte,
                        haystack,
                        thread_list,
                        visited,
                        gen,
                        best_match,
                    );
                }
            }
            inst::capture_start { index } => {
                let mut captures = t.captures;
                if *index < captures.len() {
                    captures[*index] = Some((curr_byte, curr_byte));
                }
                self.add_thread(
                    thread {
                        pc: t.pc + 1,
                        start_byte: t.start_byte,
                        captures,
                    },
                    curr_byte,
                    haystack,
                    thread_list,
                    visited,
                    gen,
                    best_match,
                );
            }
            inst::capture_end { index } => {
                let mut captures = t.captures;
                if *index < captures.len() {
                    if let Some((start, _)) = captures[*index] {
                        captures[*index] = Some((start, curr_byte));
                    }
                }
                self.add_thread(
                    thread {
                        pc: t.pc + 1,
                        start_byte: t.start_byte,
                        captures,
                    },
                    curr_byte,
                    haystack,
                    thread_list,
                    visited,
                    gen,
                    best_match,
                );
            }
            _ => {
                thread_list.push(t);
            }
        }
    }
}

/// Returns true if `c` is a word character (alphanumeric or underscore).
#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
