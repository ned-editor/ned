//! AST syntax highlighter engine coordinating rope buffers and document-level syntax trees.

use ned_rope::rope;

use crate::grammars::grammar_def;
use crate::parsers::parse_document_ast;
use crate::spans::highlight_span;
use crate::tree::syntax_tree;

/// High-level AST syntax highlighter for a text document.
#[derive(Debug, Clone, Default)]
pub struct syntax_highlighter {
    /// Active grammar definition.
    grammar: Option<grammar_def>,
    /// Cached concrete syntax tree for the document.
    tree: Option<syntax_tree>,
    /// Line-indexed highlight spans projected from the AST.
    line_spans: Vec<Vec<highlight_span>>,
    /// First line index that requires re-highlighting. Lines below this are cached and clean.
    /// `usize::MAX` means the highlighter is fully clean.
    dirty_from: usize,
}

/// Sentinel meaning the highlighter has no dirty lines.
const CLEAN: usize = usize::MAX;

impl syntax_highlighter {
    /// Creates a new highlighter with optional grammar.
    ///
    /// Starts dirty from line `0` so the first render performs a full parse; after that,
    /// edits invalidate only the affected line range.
    #[must_use]
    pub fn new(grammar: Option<grammar_def>) -> Self {
        Self {
            grammar,
            tree: None,
            line_spans: Vec::new(),
            dirty_from: 0,
        }
    }

    /// Sets or updates the active grammar definition.
    pub fn set_grammar(&mut self, grammar: Option<grammar_def>) {
        self.grammar = grammar;
        self.tree = None;
        self.line_spans.clear();
        self.dirty_from = 0;
    }

    /// Returns a reference to the active grammar, if configured.
    #[must_use]
    pub fn grammar(&self) -> Option<&grammar_def> {
        self.grammar.as_ref()
    }

    /// Returns a reference to the parsed AST syntax tree, if available.
    #[must_use]
    pub fn syntax_tree(&self) -> Option<&syntax_tree> {
        self.tree.as_ref()
    }

    /// Ensures that the AST syntax tree is parsed and up to date with the buffer.
    pub fn ensure_parsed(&mut self, buffer: &rope) {
        if self.dirty_from != CLEAN {
            self.reparse(buffer);
        }
    }

    /// Returns a reference to the parsed AST syntax tree, ensuring it is up to date with `buffer`.
    #[must_use]
    pub fn ensure_syntax_tree(&mut self, buffer: &rope) -> Option<&syntax_tree> {
        if self.dirty_from != CLEAN {
            self.reparse(buffer);
        }
        self.tree.as_ref()
    }

    /// Invalidates cached line spans starting from `line_idx`.
    ///
    /// Lines before `line_idx` are unchanged by the edit and keep their cached spans; only
    /// lines at or after `line_idx` are re-projected on the next render.
    pub fn invalidate_from(&mut self, line_idx: usize) {
        self.dirty_from = self.dirty_from.min(line_idx);
        self.line_spans.truncate(line_idx);
    }

    /// Highlights a single line of text from the buffer, filling `out_spans`.
    pub fn highlight_line(
        &mut self,
        buffer: &rope,
        line_idx: usize,
        out_spans: &mut Vec<highlight_span>,
    ) {
        if self.dirty_from != CLEAN && self.dirty_from <= line_idx {
            self.reparse(buffer);
        }

        if let Some(spans) = self.line_spans.get(line_idx) {
            out_spans.extend_from_slice(spans);
        }
    }

    /// Highlights a range of visible lines for viewport rendering.
    ///
    /// Only re-parses when at least one line in `[start_line, end_line]` is dirty.
    #[must_use]
    pub fn highlight_viewport(
        &mut self,
        buffer: &rope,
        start_line: usize,
        end_line: usize,
    ) -> Vec<(usize, Vec<highlight_span>)> {
        if self.dirty_from != CLEAN && self.dirty_from <= end_line {
            self.reparse(buffer);
        }

        let mut results = Vec::with_capacity(end_line.saturating_sub(start_line) + 1);
        for l in start_line..=end_line {
            let spans = self.line_spans.get(l).cloned().unwrap_or_default();
            results.push((l, spans));
        }

        results
    }

    /// Reparses the document text into an AST and projects spans across lines.
    ///
    /// Only lines at or above `dirty_from` are re-projected; lines below it keep their
    /// cached spans because an edit at `dirty_from` cannot change earlier lines.
    ///
    /// This function handles grammar lookup, tree parsing, and span projection in one
    /// pass; splitting it would require re-passing the buffer and grammar through
    /// multiple helpers without improving clarity.
    #[allow(clippy::too_many_lines)]
    fn reparse(&mut self, buffer: &rope) {
        let from = self.dirty_from;
        self.dirty_from = CLEAN;

        let Some(grammar) = self.grammar.as_ref() else {
            self.tree = None;
            self.line_spans.clear();
            return;
        };

        let text = buffer.to_string();
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let num_chars = chars.len();

        // 1. Parse whole document into AST
        let tree = parse_document_ast(&text, grammar);
        let leaf_spans = tree.collect_spans();
        self.tree = Some(tree);

        // 2. Precompute line start offsets and line lengths in char units
        let mut line_starts: Vec<usize> = Vec::new();
        line_starts.push(0);
        for (i, (_, ch)) in chars.iter().enumerate() {
            if *ch == '\n' {
                line_starts.push(i + 1);
            }
        }

        let num_lines = line_starts.len();
        // Clamp the dirty region to the actual line count (edits may have deleted lines).
        let effective_from = from.min(num_lines);

        let mut line_bounds: Vec<(usize, usize)> = Vec::with_capacity(num_lines);
        for l in 0..num_lines {
            let s = line_starts[l];
            let e = if l + 1 < num_lines {
                let mut end = line_starts[l + 1] - 1;
                if end > s && chars[end - 1].1 == '\r' {
                    end -= 1;
                }
                end
            } else {
                num_chars
            };
            line_bounds.push((s, e));
        }

        // Keep clean spans below `effective_from`; ensure every line has an entry.
        self.line_spans.truncate(effective_from);
        if self.line_spans.len() < num_lines {
            self.line_spans.resize(num_lines, Vec::new());
        }

        // 3. Project global leaf spans onto lines. Clean lines (`l < effective_from`) are
        //    skipped so their cached spans are preserved; dirty lines are (re)computed.
        for span in leaf_spans {
            if span.start >= span.end {
                continue;
            }

            let l1 = match line_starts.binary_search(&span.start) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            };
            let l2 = match line_starts.binary_search(&span.end.saturating_sub(1)) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            };

            let first_dirty = l1.max(effective_from);
            if first_dirty > l2 {
                continue; // span lies entirely above the dirty region
            }

            if l1 == l2 {
                let l = l1;
                let (line_s, line_e) = line_bounds[l];
                let start_in_line = span.start.saturating_sub(line_s);
                let end_in_line =
                    (span.end.saturating_sub(line_s)).min(line_e.saturating_sub(line_s));
                if start_in_line < end_in_line {
                    self.line_spans[l].push(highlight_span::new(
                        start_in_line,
                        end_in_line,
                        span.kind,
                    ));
                }
            } else {
                // First line (only if it is in the dirty region)
                if l1 >= effective_from {
                    let (line_s, line_e) = line_bounds[l1];
                    let start_in_line = span.start.saturating_sub(line_s);
                    let end_in_line = line_e.saturating_sub(line_s);
                    if start_in_line < end_in_line {
                        self.line_spans[l1].push(highlight_span::new(
                            start_in_line,
                            end_in_line,
                            span.kind,
                        ));
                    }
                }

                // Intermediate lines
                let inter_start = (l1 + 1).max(effective_from);
                for (l, &(ls, le)) in line_bounds
                    .iter()
                    .enumerate()
                    .take(l2)
                    .skip(inter_start)
                {
                    let line_len = le.saturating_sub(ls);
                    if line_len > 0 {
                        self.line_spans[l].push(highlight_span::new(0, line_len, span.kind));
                    }
                }

                // Last line
                if l2 >= effective_from {
                    let (line_s, line_e) = line_bounds[l2];
                    let end_in_line =
                        (span.end.saturating_sub(line_s)).min(line_e.saturating_sub(line_s));
                    if end_in_line > 0 {
                        self.line_spans[l2].push(highlight_span::new(0, end_in_line, span.kind));
                    }
                }
            }
        }
    }
}
