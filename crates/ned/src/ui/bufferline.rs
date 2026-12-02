//! Bufferline rendering: top tab bar showing open buffer tabs.

use ned_core::editor;
use ned_tui::geometry::point;
use ned_tui::Screen;

use crate::theme_bridge::{merge_style, style_for_scope};
use crate::ui::draw_str;

/// A clickable buffer tab region on the bufferline.
#[derive(Debug, Clone, Copy)]
pub struct buffer_tab {
    /// Document ID this tab represents.
    pub doc_id: usize,
    /// Starting screen column of the tab (inclusive).
    pub col: u16,
    /// Ending screen column (exclusive).
    pub end_col: u16,
}

/// Renders the bufferline tab bar at the given screen row.
///
/// Returns the list of clickable tab regions for mouse handling.
///
/// # Panics
/// Panics if a document referenced by the editor does not exist.
pub fn render_bufferline(
    screen: &mut Screen,
    ed: &editor,
    width: u16,
    row: u16,
) -> Vec<buffer_tab> {
    let theme = &ed.config.theme;
    let base_bg = style_for_scope(theme, "ui.background");
    let base_text = style_for_scope(theme, "ui.text");
    let default_style = merge_style(base_bg, base_text);

    let bufferline_style =
        merge_style(default_style, style_for_scope(theme, "ui.bufferline"));
    let active_style = merge_style(
        bufferline_style,
        style_for_scope(theme, "ui.bufferline.active"),
    );
    let inactive_style = merge_style(
        bufferline_style,
        style_for_scope(theme, "ui.bufferline.inactive"),
    );
    let modified_style = merge_style(
        bufferline_style,
        style_for_scope(theme, "ui.bufferline.modified"),
    );

    // Clear the row with bufferline background.
    for c in 0..width {
        screen.set(point(c, row), &bufferline_style, " ");
    }

    let mut tabs = Vec::new();
    let mut col: u16 = 0;

    // Collect document IDs in sorted order for stable rendering.
    let mut doc_ids: Vec<usize> = ed.documents.keys().copied().collect();
    doc_ids.sort_unstable();

    for (i, &doc_id) in doc_ids.iter().enumerate() {
        let Some(doc) = ed.documents.get(&doc_id) else {
            continue;
        };

        let is_active = doc_id == ed.active_doc_id;
        let is_modified = doc.is_modified();

        let name = doc
            .path()
            .and_then(|p| p.file_name().and_then(|s| s.to_str()))
            .map_or_else(|| "[scratch]".to_string(), ToString::to_string);

        let sep = if i > 0 { " " } else { "" };
        let tab_prefix = format!("{sep}{name}");
        let mod_mark = if is_modified { " [+]" } else { "" };

        let tab_style = if is_active {
            active_style
        } else {
            inactive_style
        };

        let tab_start = col;

        // Draw separator between tabs.
        if i > 0 && col < width {
            screen.set(point(col, row), &tab_style, " ");
            col += 1;
        }

        // Draw tab name.
        col = draw_str(screen, col, row, &tab_prefix, &tab_style, width);

        // Draw modified indicator.
        if is_modified && col < width {
            col = draw_str(screen, col, row, mod_mark, &modified_style, width);
        }

        tabs.push(buffer_tab {
            doc_id,
            col: tab_start,
            end_col: col,
        });

        // Add spacing after tab.
        if col < width {
            col = col.saturating_add(1);
        }
    }

    tabs
}
