//! Presentation-agnostic panel text selection state and coordinate helpers.

use std::time::Duration;

use crate::domain::{os::copy_to_clipboard, style::ViewportRect};

pub const COPY_FLASH_DURATION: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionTarget {
    ScreenOnly,
    #[cfg_attr(not(test), allow(dead_code))]
    Editor,
    Diff,
    BranchDiff,
    CommitDetail,
    MarkdownPreview,
    LocalPty,
    RemotePty,
    AgentPty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelSelection {
    pub panel_rect: ViewportRect,
    pub target: SelectionTarget,
    /// Anchor in content coordinates `(scroll_x + rel_col, scroll_y + rel_row)`.
    pub anchor: (isize, isize),
    /// Cursor in content coordinates `(scroll_x + rel_col, scroll_y + rel_row)`.
    pub cursor: (isize, isize),
    pub is_dragging: bool,
    pub include_single_cell: bool,
}

impl PanelSelection {
    pub fn is_empty(&self) -> bool {
        !self.include_single_cell && self.anchor == self.cursor
    }

    #[cfg(test)]
    pub fn screen_only(
        panel_rect: impl Into<ViewportRect>,
        anchor: (u16, u16),
        cursor: (u16, u16),
    ) -> Self {
        let panel_rect = panel_rect.into();
        let a = clamp_pos_to_rect(anchor.0, anchor.1, panel_rect);
        let c = clamp_pos_to_rect(cursor.0, cursor.1, panel_rect);
        Self {
            panel_rect,
            target: SelectionTarget::ScreenOnly,
            anchor: screen_to_content(a, panel_rect, (0, 0)),
            cursor: screen_to_content(c, panel_rect, (0, 0)),
            is_dragging: false,
            include_single_cell: false,
        }
    }

    pub fn start(
        panel_rect: impl Into<ViewportRect>,
        target: SelectionTarget,
        col: u16,
        row: u16,
        scroll: (isize, isize),
    ) -> Self {
        let panel_rect = panel_rect.into();
        let clamped = clamp_pos_to_rect(col, row, panel_rect);
        let content_pos = screen_to_content(clamped, panel_rect, scroll);
        Self {
            panel_rect,
            target,
            anchor: content_pos,
            cursor: content_pos,
            is_dragging: true,
            include_single_cell: false,
        }
    }

    pub fn word(
        panel_rect: impl Into<ViewportRect>,
        target: SelectionTarget,
        start_col: u16,
        end_col: u16,
        row: u16,
        scroll: (isize, isize),
    ) -> Self {
        let panel_rect = panel_rect.into();
        let a = clamp_pos_to_rect(start_col, row, panel_rect);
        let c = clamp_pos_to_rect(end_col, row, panel_rect);
        Self {
            panel_rect,
            target,
            anchor: screen_to_content(a, panel_rect, scroll),
            cursor: screen_to_content(c, panel_rect, scroll),
            is_dragging: false,
            include_single_cell: true,
        }
    }
}

pub fn clamp_pos_to_rect(col: u16, row: u16, rect: ViewportRect) -> (u16, u16) {
    if rect.width == 0 || rect.height == 0 {
        return (rect.x, rect.y);
    }
    let max_x = rect.right().saturating_sub(1);
    let max_y = rect.bottom().saturating_sub(1);
    (col.clamp(rect.x, max_x), row.clamp(rect.y, max_y))
}

pub fn screen_to_content(
    pos: (u16, u16),
    rect: ViewportRect,
    scroll: (isize, isize),
) -> (isize, isize) {
    (
        scroll.0 + (pos.0 as isize - rect.x as isize),
        scroll.1 + (pos.1 as isize - rect.y as isize),
    )
}

pub fn content_to_screen(
    pos: (isize, isize),
    rect: ViewportRect,
    scroll: (isize, isize),
) -> (isize, isize) {
    (
        rect.x as isize + (pos.0 - scroll.0),
        rect.y as isize + (pos.1 - scroll.1),
    )
}

pub fn normalized_content_bounds(sel: &PanelSelection) -> ((isize, isize), (isize, isize)) {
    if (sel.anchor.1, sel.anchor.0) <= (sel.cursor.1, sel.cursor.0) {
        (sel.anchor, sel.cursor)
    } else {
        (sel.cursor, sel.anchor)
    }
}

pub fn selection_col_range_for_row(
    rect: ViewportRect,
    start: (isize, isize),
    end: (isize, isize),
    row: u16,
) -> Option<(u16, u16)> {
    let row_i = row as isize;
    if rect.width == 0 || rect.height == 0 || row_i < start.1 || row_i > end.1 {
        return None;
    }
    let min_x = rect.x as isize;
    let max_x = rect.right().saturating_sub(1) as isize;
    let c_start = if row_i == start.1 {
        start.0.max(min_x)
    } else {
        min_x
    };
    let c_end = if row_i == end.1 {
        end.0.min(max_x)
    } else {
        max_x
    };
    if c_start > c_end {
        None
    } else {
        Some((c_start as u16, c_end as u16))
    }
}

pub fn format_copied_selection_status(text: &str) -> String {
    let lines = text.lines().count().max(1);
    if lines > 1 {
        format!("Copied {lines} lines")
    } else {
        let chars = text.chars().count();
        let char_word = if chars == 1 { "char" } else { "chars" };
        format!("Copied {chars} {char_word}")
    }
}

pub fn copy_panel_selection_status(text: &str) -> String {
    match copy_to_clipboard(text) {
        Ok(()) => format_copied_selection_status(text),
        Err(err) => format!("Copy failed: {err}"),
    }
}
