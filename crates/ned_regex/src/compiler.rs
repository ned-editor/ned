//! NFA bytecode compiler for `ned_regex`.

use crate::parser::{anchor_kind, ast};

/// NFA bytecode instruction executed by `PikeVM`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum inst {
    /// Matches a single character, respecting case sensitivity configuration.
    char {
        /// Target character to match.
        c: char,
        /// Pre-computed case-folded version of `c` for case-insensitive matching.
        /// Only used when `case_insensitive` is true.
        folded: char,
        /// Whether comparison ignores casing differences.
        case_insensitive: bool,
    },
    /// Matches a character class with inclusive ranges.
    char_class {
        /// Character ranges `(start, end)`.
        ranges: Vec<(char, char)>,
        /// Pre-computed case-folded ranges for case-insensitive matching.
        /// Only used when `case_insensitive` is true.
        folded_ranges: Vec<(char, char)>,
        /// Whether the character class is negated (`[^...]`).
        negated: bool,
        /// Whether comparison ignores casing differences.
        case_insensitive: bool,
    },
    /// Matches any single character (excluding newline unless specified).
    any_char {
        /// Whether dot also matches newline.
        dot_matches_newline: bool,
    },
    /// Asserts line beginning (`^`).
    assert_start_line,
    /// Asserts line ending (`$`).
    assert_end_line,
    /// Asserts word boundary (`\b`).
    assert_word_boundary,
    /// Asserts non-word boundary (`\B`).
    assert_non_word_boundary,
    /// Asserts start of buffer (`\A`).
    assert_start_buffer,
    /// Asserts end of buffer (`\z`).
    assert_end_buffer,
    /// Non-deterministic split into two execution branches.
    split {
        /// Primary branch target instruction index.
        target1: usize,
        /// Secondary branch target instruction index.
        target2: usize,
    },
    /// Unconditional jump to target instruction index.
    jump {
        /// Target instruction index.
        target: usize,
    },
    /// Acceptance instruction indicating successful match.
    match_success,
    /// Marks the start of a capture group.
    capture_start {
        /// Capture group index (1-based; 0 is the full match).
        index: usize,
    },
    /// Marks the end of a capture group.
    capture_end {
        /// Capture group index (1-based; 0 is the full match).
        index: usize,
    },
}

/// Compiled NFA program containing sequential bytecode instructions.
///
/// The boolean fields are distinct, independently meaningful configuration flags.
/// Grouping them into an options struct would add indirection without clarity.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug)]
pub struct nfa_program {
    /// Linear sequence of NFA instructions.
    pub insts: Vec<inst>,
    /// Whether the pattern begins with an anchor assertion.
    pub is_anchored_start: bool,
    /// Whether matching is case-insensitive.
    pub case_insensitive: bool,
    /// Optional literal prefix extracted from the pattern for fast searching.
    /// If present, the matcher can use fast string search to find candidate positions.
    pub literal_prefix: Option<String>,
    /// Whether `.` matches newline characters.
    pub dot_matches_newline: bool,
    /// Whether `^` and `$` match at line boundaries (not just start/end of input).
    pub multi_line: bool,
    /// Number of capture groups in the pattern (excluding the implicit group 0).
    pub num_captures: usize,
}

/// Compiles an AST into an `nfa_program`.
pub struct pattern_compiler {
    /// Compiled NFA instructions being built.
    insts: Vec<inst>,
    /// Whether matching ignores casing differences.
    case_insensitive: bool,
    /// Whether `.` matches newline characters.
    dot_matches_newline: bool,
    /// Whether `^` and `$` match at line boundaries.
    multi_line: bool,
    /// Next capture group index to assign (1-based).
    next_capture: usize,
}

impl pattern_compiler {
    /// Compiles `root` AST node into an NFA program with default options.
    #[must_use]
    pub fn compile(root: &ast, case_insensitive: bool) -> nfa_program {
        Self::compile_with_options(root, case_insensitive, false, true)
    }

    /// Compiles `root` AST node into an NFA program with full option control.
    #[must_use]
    pub fn compile_with_options(
        root: &ast,
        case_insensitive: bool,
        dot_matches_newline: bool,
        multi_line: bool,
    ) -> nfa_program {
        let is_anchored_start = Self::check_anchored_start(root);
        let literal_prefix = Self::extract_literal_prefix(root);
        let mut comp = Self {
            insts: Vec::new(),
            case_insensitive,
            dot_matches_newline,
            multi_line,
            next_capture: 1,
        };

        comp.compile_node(root);
        comp.insts.push(inst::match_success);

        nfa_program {
            insts: comp.insts,
            is_anchored_start,
            case_insensitive,
            literal_prefix,
            dot_matches_newline: comp.dot_matches_newline,
            multi_line: comp.multi_line,
            num_captures: comp.next_capture - 1,
        }
    }

    /// Extracts a literal prefix from the AST if the pattern starts with consecutive literals.
    /// Returns None if the pattern starts with a non-literal construct (anchor, quantifier, alternation, etc.).
    fn extract_literal_prefix(root: &ast) -> Option<String> {
        let mut prefix = String::new();
        Self::collect_leading_literals(root, &mut prefix);
        if prefix.is_empty() {
            None
        } else {
            Some(prefix)
        }
    }

    /// Recursively collects leading literal characters from the AST.
    /// Stops at the first non-literal node (`quantifier`, `alternation`, `anchor`, `char_class`, `any_char`, etc.).
    fn collect_leading_literals(node: &ast, prefix: &mut String) {
        match node {
            ast::literal(c) => {
                prefix.push(*c);
            }
            ast::concat(nodes) => {
                for n in nodes {
                    let before_len = prefix.len();
                    Self::collect_leading_literals(n, prefix);
                    // If we didn't add anything, this node wasn't a pure leading literal sequence
                    if prefix.len() == before_len {
                        break;
                    }
                }
            }
            ast::group(inner) => {
                Self::collect_leading_literals(inner, prefix);
            }
            // Stop at any other node type - these break the literal prefix
            ast::empty
            | ast::char_class { .. }
            | ast::any_char
            | ast::anchor(_)
            | ast::alternation(_)
            | ast::repetition { .. } => {}
        }
    }

    /// Returns true if `node` is anchored to the start of the input.
    fn check_anchored_start(node: &ast) -> bool {
        match node {
            ast::anchor(anchor_kind::start_line | anchor_kind::start_buffer) => true,
            ast::concat(nodes) => nodes.first().is_some_and(Self::check_anchored_start),
            ast::group(inner) => Self::check_anchored_start(inner),
            ast::alternation(branches) => {
                !branches.is_empty() && branches.iter().all(Self::check_anchored_start)
            }
            _ => false,
        }
    }

    /// Compiles a single AST `node` into NFA instructions, appending to `self.insts`.
    ///
    /// This is a single recursive-descent pass over the AST; splitting it into smaller
    /// helpers would thread `self` and `node` through many signatures without improving
    /// clarity, so the line-limit lint is allowed here.
    #[allow(clippy::too_many_lines)]
    fn compile_node(&mut self, node: &ast) {
        match node {
            ast::empty => {}
            ast::literal(c) => {
                let folded = if self.case_insensitive { c.to_ascii_lowercase() } else { *c };
                self.insts.push(inst::char {
                    c: *c,
                    folded,
                    case_insensitive: self.case_insensitive,
                });
            }
            ast::char_class { ranges, negated } => {
                let folded_ranges = if self.case_insensitive {
                    ranges.iter().map(|(s, e)| (s.to_ascii_lowercase(), e.to_ascii_lowercase())).collect()
                } else {
                    Vec::new()
                };
                self.insts.push(inst::char_class {
                    ranges: ranges.clone(),
                    folded_ranges,
                    negated: *negated,
                    case_insensitive: self.case_insensitive,
                });
            }
            ast::any_char => {
                self.insts.push(inst::any_char {
                    dot_matches_newline: self.dot_matches_newline,
                });
            }
            ast::anchor(kind) => match kind {
                anchor_kind::start_line => self.insts.push(inst::assert_start_line),
                anchor_kind::end_line => self.insts.push(inst::assert_end_line),
                anchor_kind::word_boundary => self.insts.push(inst::assert_word_boundary),
                anchor_kind::non_word_boundary => self.insts.push(inst::assert_non_word_boundary),
                anchor_kind::start_buffer => self.insts.push(inst::assert_start_buffer),
                anchor_kind::end_buffer => self.insts.push(inst::assert_end_buffer),
            },
            ast::concat(nodes) => {
                for n in nodes {
                    self.compile_node(n);
                }
            }
            ast::alternation(branches) => {
                if branches.is_empty() {
                    return;
                }
                if branches.len() == 1 {
                    self.compile_node(&branches[0]);
                    return;
                }

                let mut end_jumps = Vec::new();
                let last_idx = branches.len() - 1;

                for (i, branch) in branches.iter().enumerate() {
                    if i < last_idx {
                        let split_idx = self.insts.len();
                        self.insts.push(inst::split {
                            target1: 0,
                            target2: 0,
                        });

                        let b_start = self.insts.len();
                        self.compile_node(branch);
                        let j_idx = self.insts.len();
                        self.insts.push(inst::jump { target: 0 });
                        end_jumps.push(j_idx);

                        let next_branch_start = self.insts.len();
                        if let inst::split {
                            ref mut target1,
                            ref mut target2,
                        } = self.insts[split_idx]
                        {
                            *target1 = b_start;
                            *target2 = next_branch_start;
                        }
                    } else {
                        self.compile_node(branch);
                    }
                }

                let end_pos = self.insts.len();
                for j_idx in end_jumps {
                    if let inst::jump { ref mut target } = self.insts[j_idx] {
                        *target = end_pos;
                    }
                }
            }
            ast::group(inner) => {
                let capture_index = self.next_capture;
                self.next_capture += 1;
                self.insts.push(inst::capture_start { index: capture_index });
                self.compile_node(inner);
                self.insts.push(inst::capture_end { index: capture_index });
            }
            ast::repetition {
                node,
                min,
                max,
                greedy,
            } => {
                // Compile the mandatory minimum repetitions
                for _ in 0..*min {
                    self.compile_node(node);
                }

                match max {
                    Some(m) if *m == *min => {
                        // Exact match count, already emitted min repetitions
                    }
                    Some(m) => {
                        // Bounded optional repetitions
                        let remaining = (*m).saturating_sub(*min);
                        let mut end_patches = Vec::new();

                        for _ in 0..remaining {
                            let split_idx = self.insts.len();
                            self.insts.push(inst::split {
                                target1: 0,
                                target2: 0,
                            });

                            let body_start = self.insts.len();
                            self.compile_node(node);

                            let next_start = self.insts.len();
                            if *greedy {
                                if let inst::split {
                                    ref mut target1,
                                    ref mut target2,
                                } = self.insts[split_idx]
                                {
                                    *target1 = body_start;
                                    *target2 = next_start; // will patch to end
                                }
                            } else if let inst::split {
                                ref mut target1,
                                ref mut target2,
                            } = self.insts[split_idx]
                            {
                                *target1 = next_start; // will patch to end
                                *target2 = body_start;
                            }
                            end_patches.push((split_idx, *greedy));
                        }

                        let end_pos = self.insts.len();
                        for (split_idx, is_greedy) in end_patches {
                            if let inst::split {
                                ref mut target1,
                                ref mut target2,
                            } = self.insts[split_idx]
                            {
                                if is_greedy {
                                    *target2 = end_pos;
                                } else {
                                    *target1 = end_pos;
                                }
                            }
                        }
                    }
                    None => {
                        // Unbounded repetition (*)
                        let split_idx = self.insts.len();
                        self.insts.push(inst::split {
                            target1: 0,
                            target2: 0,
                        });

                        let body_start = self.insts.len();
                        self.compile_node(node);
                        self.insts.push(inst::jump { target: split_idx });

                        let end_pos = self.insts.len();
                        if *greedy {
                            if let inst::split {
                                ref mut target1,
                                ref mut target2,
                            } = self.insts[split_idx]
                            {
                                *target1 = body_start;
                                *target2 = end_pos;
                            }
                        } else if let inst::split {
                            ref mut target1,
                            ref mut target2,
                        } = self.insts[split_idx]
                        {
                            *target1 = end_pos;
                            *target2 = body_start;
                        }
                    }
                }
            }
        }
    }
}
