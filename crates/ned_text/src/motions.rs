//! Pure motion transformation functions over rope text buffers and selection ranges.

use ned_rope::rope;

use crate::chars::{char_is_whitespace, char_is_word};
use crate::graphemes::{
    ensure_grapheme_boundary_prev, next_grapheme_boundary, nth_next_grapheme_boundary,
    nth_prev_grapheme_boundary, prev_grapheme_boundary,
};
use crate::line_endings::char_is_line_ending;
use crate::ranges::{direction, range};
use crate::selections::selection;

/// Movement behavior: whether to move the cursor point or extend the active selection.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum movement {
    /// Collapses selection to a cursor point at the new destination.
    move_,
    /// Keeps the anchor fixed and extends the head to the new destination.
    extend,
}

/// Moves the cursor horizontally by `count` grapheme clusters.
#[must_use]
pub fn move_horizontally(
    buffer: &rope,
    r: range,
    dir: direction,
    count: usize,
    behavior: movement,
) -> range {
    let pos = r.cursor(buffer);
    let new_pos = match dir {
        direction::forward => nth_next_grapheme_boundary(buffer, pos, count),
        direction::backward => nth_prev_grapheme_boundary(buffer, pos, count),
    };
    r.put_cursor(buffer, new_pos, behavior == movement::extend)
}

/// Moves the cursor vertically by `count` lines, maintaining sticky visual column.
#[must_use]
pub fn move_vertically(
    buffer: &rope,
    r: range,
    dir: direction,
    count: usize,
    behavior: movement,
) -> range {
    if buffer.is_empty() {
        return r;
    }

    let pos = r.cursor(buffer);
    let line_idx = buffer.byte_to_line(buffer.char_to_byte(pos));
    let line_start_byte = buffer.line_to_byte(line_idx).unwrap_or(0);
    let line_start_char = buffer.byte_to_char(line_start_byte);
    let current_col = u32::try_from(pos.saturating_sub(line_start_char)).unwrap_or(u32::MAX);

    let sticky_col = r.old_visual_position.map_or(current_col, |(_, col)| col);

    let max_line = buffer.line_count().saturating_sub(1);
    let target_line = match dir {
        direction::forward => (line_idx + count).min(max_line),
        direction::backward => line_idx.saturating_sub(count),
    };

    let target_start_byte = buffer.line_to_byte(target_line).unwrap_or(0);
    let target_start_char = buffer.byte_to_char(target_start_byte);
    let target_end_byte = buffer
        .line_to_byte(target_line + 1)
        .unwrap_or_else(|| buffer.byte_len());
    let mut target_end_char = buffer.byte_to_char(target_end_byte);

    // Strip trailing line ending from target line length so cursor stays on content.
    while target_end_char > target_start_char {
        if let Some(ch) = buffer.char_at(target_end_char - 1) {
            if char_is_line_ending(ch) {
                target_end_char -= 1;
                continue;
            }
        }
        break;
    }

    let target_len = target_end_char.saturating_sub(target_start_char);
    let target_char_offset = (sticky_col as usize).min(target_len);
    let raw_target_pos = target_start_char + target_char_offset;
    let aligned_target_pos = ensure_grapheme_boundary_prev(buffer, raw_target_pos);

    let mut new_range = r.put_cursor(buffer, aligned_target_pos, behavior == movement::extend);
    new_range.old_visual_position = Some((0, sticky_col));
    new_range
}

/// Moves the cursor forward to the start of the next word.
#[must_use]
pub fn move_word_forward(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head >= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        if pos >= len {
            break;
        }

        let start_ch = buffer.char_at(pos).unwrap_or(' ');
        if char_is_word(start_ch) {
            while pos < len {
                if let Some(ch) = buffer.char_at(pos) {
                    if !char_is_word(ch) {
                        break;
                    }
                }
                pos = next_grapheme_boundary(buffer, pos);
            }
        } else if !char_is_whitespace(start_ch) && !char_is_line_ending(start_ch) {
            while pos < len {
                if let Some(ch) = buffer.char_at(pos) {
                    if char_is_word(ch) || char_is_whitespace(ch) || char_is_line_ending(ch) {
                        break;
                    }
                }
                pos = next_grapheme_boundary(buffer, pos);
            }
        }

        // Skip subsequent whitespace
        while pos < len {
            if let Some(ch) = buffer.char_at(pos) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = next_grapheme_boundary(buffer, pos);
        }
    }

    if behavior == movement::extend {
        r.put_cursor(buffer, pos, true)
    } else {
        range::new(anchor, pos)
    }
}

/// Moves the cursor backward to the start of the previous word.
#[must_use]
pub fn move_word_backward(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head <= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        if pos == 0 {
            break;
        }

        // Skip whitespace backward
        while pos > 0 {
            let prev = prev_grapheme_boundary(buffer, pos);
            if let Some(ch) = buffer.char_at(prev) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = prev;
        }

        if pos == 0 {
            break;
        }

        let char_before = prev_grapheme_boundary(buffer, pos);
        let ch = buffer.char_at(char_before).unwrap_or(' ');
        if char_is_word(ch) {
            while pos > 0 {
                let prev = prev_grapheme_boundary(buffer, pos);
                if let Some(c) = buffer.char_at(prev) {
                    if !char_is_word(c) {
                        break;
                    }
                }
                pos = prev;
            }
        } else {
            while pos > 0 {
                let prev = prev_grapheme_boundary(buffer, pos);
                if let Some(c) = buffer.char_at(prev) {
                    if char_is_word(c) || char_is_whitespace(c) || char_is_line_ending(c) {
                        break;
                    }
                }
                pos = prev;
            }
        }
    }

    if behavior == movement::extend {
        r.put_cursor(buffer, pos, true)
    } else {
        range::new(anchor, pos)
    }
}

/// Moves the cursor to the end of the current or next word.
#[must_use]
pub fn move_word_end(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head >= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        pos = next_grapheme_boundary(buffer, pos);
        // Skip whitespace
        while pos < len {
            if let Some(ch) = buffer.char_at(pos) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = next_grapheme_boundary(buffer, pos);
        }

        if pos >= len {
            break;
        }

        let ch = buffer.char_at(pos).unwrap_or(' ');
        if char_is_word(ch) {
            while pos < len {
                let next = next_grapheme_boundary(buffer, pos);
                if let Some(c) = buffer.char_at(next) {
                    if !char_is_word(c) {
                        break;
                    }
                } else {
                    break;
                }
                pos = next;
            }
        } else {
            while pos < len {
                let next = next_grapheme_boundary(buffer, pos);
                if let Some(c) = buffer.char_at(next) {
                    if char_is_word(c) || char_is_whitespace(c) || char_is_line_ending(c) {
                        break;
                    }
                } else {
                    break;
                }
                pos = next;
            }
        }
    }

    let end_head = next_grapheme_boundary(buffer, pos).min(len);
    if behavior == movement::extend {
        r.put_cursor(buffer, end_head, true)
    } else {
        range::new(anchor, end_head)
    }
}

/// Moves the cursor forward to the start of the next long word (WORD).
#[must_use]
pub fn move_long_word_forward(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head >= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        if pos >= len {
            break;
        }

        // Consume non-whitespace
        while pos < len {
            if let Some(ch) = buffer.char_at(pos) {
                if char_is_whitespace(ch) || char_is_line_ending(ch) {
                    break;
                }
            }
            pos = next_grapheme_boundary(buffer, pos);
        }

        // Skip subsequent whitespace
        while pos < len {
            if let Some(ch) = buffer.char_at(pos) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = next_grapheme_boundary(buffer, pos);
        }
    }

    if behavior == movement::extend {
        r.put_cursor(buffer, pos, true)
    } else {
        range::new(anchor, pos)
    }
}

/// Moves the cursor backward to the start of the previous long word (WORD).
#[must_use]
pub fn move_long_word_backward(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head <= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        if pos == 0 {
            break;
        }

        // Skip whitespace backward
        while pos > 0 {
            let prev = prev_grapheme_boundary(buffer, pos);
            if let Some(ch) = buffer.char_at(prev) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = prev;
        }

        if pos == 0 {
            break;
        }

        // Scan non-whitespace backward
        while pos > 0 {
            let prev = prev_grapheme_boundary(buffer, pos);
            if let Some(c) = buffer.char_at(prev) {
                if char_is_whitespace(c) || char_is_line_ending(c) {
                    break;
                }
            }
            pos = prev;
        }
    }

    if behavior == movement::extend {
        r.put_cursor(buffer, pos, true)
    } else {
        range::new(anchor, pos)
    }
}

/// Moves the cursor to the end of the current or next long word (WORD).
#[must_use]
pub fn move_long_word_end(buffer: &rope, r: range, count: usize, behavior: movement) -> range {
    let len = buffer.char_len();
    if len == 0 {
        return range::point(0);
    }

    let anchor = match behavior {
        movement::move_ => {
            if r.head >= r.anchor {
                r.head
            } else {
                r.anchor
            }
        }
        movement::extend => r.anchor,
    };

    let mut pos = match behavior {
        movement::move_ => anchor,
        movement::extend => r.head,
    };

    for _ in 0..count {
        pos = next_grapheme_boundary(buffer, pos);
        // Skip whitespace
        while pos < len {
            if let Some(ch) = buffer.char_at(pos) {
                if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                    break;
                }
            }
            pos = next_grapheme_boundary(buffer, pos);
        }

        if pos >= len {
            break;
        }

        // Advance to end of non-whitespace
        while pos < len {
            let next = next_grapheme_boundary(buffer, pos);
            if let Some(c) = buffer.char_at(next) {
                if char_is_whitespace(c) || char_is_line_ending(c) {
                    break;
                }
            } else {
                break;
            }
            pos = next;
        }
    }

    let end_head = next_grapheme_boundary(buffer, pos).min(len);
    if behavior == movement::extend {
        r.put_cursor(buffer, end_head, true)
    } else {
        range::new(anchor, end_head)
    }
}

/// Moves the cursor to the start of the current logical line.
#[must_use]
pub fn move_line_start(buffer: &rope, r: range, behavior: movement) -> range {
    let pos = r.cursor(buffer);
    let line_idx = buffer.byte_to_line(buffer.char_to_byte(pos));
    let line_start_byte = buffer.line_to_byte(line_idx).unwrap_or(0);
    let line_start_char = buffer.byte_to_char(line_start_byte);
    r.put_cursor(buffer, line_start_char, behavior == movement::extend)
}

/// Moves the cursor to the end of the current logical line (before line break).
#[must_use]
pub fn move_line_end(buffer: &rope, r: range, behavior: movement) -> range {
    let pos = r.cursor(buffer);
    let line_idx = buffer.byte_to_line(buffer.char_to_byte(pos));
    let next_line_byte = buffer
        .line_to_byte(line_idx + 1)
        .unwrap_or_else(|| buffer.byte_len());
    let mut line_end_char = buffer.byte_to_char(next_line_byte);

    while line_end_char > 0 {
        if let Some(ch) = buffer.char_at(line_end_char - 1) {
            if char_is_line_ending(ch) {
                line_end_char -= 1;
                continue;
            }
        }
        break;
    }

    r.put_cursor(buffer, line_end_char, behavior == movement::extend)
}

/// Moves the cursor to the first non-whitespace character of the current line.
#[must_use]
pub fn move_first_non_whitespace(buffer: &rope, r: range, behavior: movement) -> range {
    let pos = r.cursor(buffer);
    let line_idx = buffer.byte_to_line(buffer.char_to_byte(pos));
    let line_start_byte = buffer.line_to_byte(line_idx).unwrap_or(0);
    let mut char_idx = buffer.byte_to_char(line_start_byte);
    let next_line_byte = buffer
        .line_to_byte(line_idx + 1)
        .unwrap_or_else(|| buffer.byte_len());
    let line_end_char = buffer.byte_to_char(next_line_byte);

    while char_idx < line_end_char {
        if let Some(ch) = buffer.char_at(char_idx) {
            if !char_is_whitespace(ch) || char_is_line_ending(ch) {
                break;
            }
        }
        char_idx = next_grapheme_boundary(buffer, char_idx);
    }

    r.put_cursor(buffer, char_idx, behavior == movement::extend)
}

/// Returns `true` when the line at `line_idx` is empty or whitespace-only.
#[must_use]
fn line_is_blank(buffer: &rope, line_idx: usize) -> bool {
    let start_byte = buffer.line_to_byte(line_idx).unwrap_or(0);
    let end_byte = buffer
        .line_to_byte(line_idx + 1)
        .unwrap_or_else(|| buffer.byte_len());
    let mut char_idx = buffer.byte_to_char(start_byte);
    let end_char = buffer.byte_to_char(end_byte);
    while char_idx < end_char {
        if let Some(ch) = buffer.char_at(char_idx) {
            if !char_is_whitespace(ch) && !char_is_line_ending(ch) {
                return false;
            }
        }
        char_idx = next_grapheme_boundary(buffer, char_idx);
    }
    true
}

/// Moves the cursor to the start of the next paragraph (blank-line-delimited block).
#[must_use]
pub fn move_next_paragraph(
    buffer: &rope,
    r: range,
    count: usize,
    behavior: movement,
) -> range {
    let mut pos = r.cursor(buffer);
    let mut new_r = r;

    for _ in 0..count {
        let mut line = buffer.byte_to_line(buffer.char_to_byte(pos));
        let max_line = buffer.line_count().saturating_sub(1);

        // Skip forward while on non-empty lines (rest of current paragraph).
        while line < max_line && !line_is_blank(buffer, line) {
            line += 1;
        }
        // Skip forward while on blank lines (the paragraph gap).
        while line < max_line && line_is_blank(buffer, line) {
            line += 1;
        }

        let target_byte = buffer.line_to_byte(line).unwrap_or(0);
        pos = buffer.byte_to_char(target_byte);
        new_r = new_r.put_cursor(buffer, pos, behavior == movement::extend);
    }

    new_r
}

/// Moves the cursor to the start of the previous paragraph (blank-line-delimited block).
#[must_use]
pub fn move_prev_paragraph(
    buffer: &rope,
    r: range,
    count: usize,
    behavior: movement,
) -> range {
    let mut pos = r.cursor(buffer);
    let mut new_r = r;

    for _ in 0..count {
        let mut line = buffer.byte_to_line(buffer.char_to_byte(pos));

        // Go backward to the start of the current non-empty block.
        while line > 0 && !line_is_blank(buffer, line - 1) {
            line -= 1;
        }

        if line == 0 {
            new_r = new_r.put_cursor(buffer, 0, behavior == movement::extend);
            continue;
        }

        // Skip backward past blank lines to reach the previous paragraph block.
        while line > 0 && line_is_blank(buffer, line - 1) {
            line -= 1;
        }

        if line == 0 {
            new_r = new_r.put_cursor(buffer, 0, behavior == movement::extend);
            continue;
        }

        // Go backward to the start of that paragraph block.
        while line > 0 && !line_is_blank(buffer, line - 1) {
            line -= 1;
        }

        let target_byte = buffer.line_to_byte(line).unwrap_or(0);
        pos = buffer.byte_to_char(target_byte);
        new_r = new_r.put_cursor(buffer, pos, behavior == movement::extend);
    }

    new_r
}

/// Selects the entire line(s) under the selection range (Helix `x` motion).
#[must_use]
pub fn extend_line(buffer: &rope, r: range, count: usize) -> range {
    if buffer.is_empty() {
        return range::point(0);
    }

    let cursor_pos = r.cursor(buffer);
    let current_line = buffer.byte_to_line(buffer.char_to_byte(cursor_pos));
    let max_line = buffer.line_count().saturating_sub(1);
    let target_end_line = (current_line + count).min(max_line + 1);

    let start_byte = buffer.line_to_byte(current_line).unwrap_or(0);
    let start_char = buffer.byte_to_char(start_byte);

    let end_byte = buffer
        .line_to_byte(target_end_line)
        .unwrap_or_else(|| buffer.byte_len());
    let end_char = buffer.byte_to_char(end_byte);

    range::new(start_char, end_char)
}

/// Finds the `count`-th occurrence of `ch` in `dir` from `r.cursor(buffer)`.
///
/// When `inclusive` is false (`t`/`T` motions), stops one grapheme before
/// (forward) or after (backward) the match. Returns `r` unchanged if not found.
#[must_use]
pub fn move_find_char(
    buffer: &rope,
    r: range,
    ch: char,
    dir: direction,
    inclusive: bool,
    count: usize,
    behavior: movement,
) -> range {
    let start = r.cursor(buffer);
    let len = buffer.char_len();

    match dir {
        direction::forward => {
            let mut pos = start;
            let mut found = 0;
            while pos < len {
                if buffer.char_at(pos) == Some(ch) {
                    found += 1;
                    if found == count {
                        let target = if inclusive {
                            pos
                        } else {
                            prev_grapheme_boundary(buffer, pos)
                        };
                        return r.put_cursor(buffer, target, behavior == movement::extend);
                    }
                }
                pos = next_grapheme_boundary(buffer, pos);
            }
        }
        direction::backward => {
            let mut pos = start;
            let mut found = 0;
            while pos > 0 {
                let prev = prev_grapheme_boundary(buffer, pos);
                if buffer.char_at(prev) == Some(ch) {
                    found += 1;
                    if found == count {
                        let target = if inclusive {
                            prev
                        } else {
                            next_grapheme_boundary(buffer, prev)
                        };
                        return r.put_cursor(buffer, target, behavior == movement::extend);
                    }
                }
                pos = prev;
            }
        }
    }

    r
}

/// Applies a pure motion transformation to each range in a multi-selection.
#[must_use]
pub fn apply_motion(_buffer: &rope, sel: &selection, f: impl Fn(range) -> range) -> selection {
    let new_ranges: Vec<range> = sel.ranges().iter().map(|&r| f(r)).collect();
    selection::new(new_ranges, sel.primary_index())
}
