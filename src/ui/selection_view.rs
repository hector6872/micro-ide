//! Ratatui buffer selection rendering, drag-scroll, and text extraction.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vt100::Parser;

use crate::domain::{
    app::App,
    diff::wrap_diff_lines,
    editor::{WordCharClass, classify_word_char, slice_str_by_cols},
    pty::PtySession,
    selection::{
        PanelSelection, SelectionTarget, clamp_pos_to_rect, content_to_screen,
        normalized_content_bounds, screen_to_content, selection_col_range_for_row,
    },
    style::StyledLine,
};

pub const DOUBLE_CLICK_TIMEOUT: Duration = Duration::from_millis(400);
#[derive(Clone, Copy, Debug)]
pub struct ClickTracker {
    pub last_time: Instant,
    pub last_col: u16,
    pub last_row: u16,
}

pub fn register_left_click(
    tracker: &mut Option<ClickTracker>,
    col: u16,
    row: u16,
    now: Instant,
) -> bool {
    if let Some(prev) = *tracker
        && prev.last_col == col
        && prev.last_row == row
        && now.saturating_duration_since(prev.last_time) <= DOUBLE_CLICK_TIMEOUT
    {
        *tracker = None;
        return true;
    }
    *tracker = Some(ClickTracker {
        last_time: now,
        last_col: col,
        last_row: row,
    });
    false
}

pub fn word_col_bounds_in_buffer(
    buf: &ratatui::buffer::Buffer,
    rect: Rect,
    col: u16,
    row: u16,
) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height == 0 {
        return None;
    }
    let buf_area = buf.area;
    let min_x = rect.left().max(buf_area.left());
    let max_x = rect.right().min(buf_area.right()).saturating_sub(1);
    let min_y = rect.top().max(buf_area.top());
    let max_y = rect.bottom().min(buf_area.bottom()).saturating_sub(1);
    if min_x > max_x || min_y > max_y || col < min_x || col > max_x || row < min_y || row > max_y {
        return None;
    }
    let cell_class = |x: u16| -> WordCharClass {
        buf[(x, row)]
            .symbol()
            .chars()
            .next()
            .map(classify_word_char)
            .unwrap_or(WordCharClass::Space)
    };
    let target = cell_class(col);
    if target == WordCharClass::Space {
        return None;
    }
    let mut start = col;
    while start > min_x && cell_class(start - 1) == target {
        start -= 1;
    }
    let mut end = col;
    while end < max_x && cell_class(end + 1) == target {
        end += 1;
    }
    Some((start, end))
}

pub fn highlight_panel_selection(
    buf: &mut ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
) {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return;
    }
    let (c_start, c_end) = normalized_content_bounds(sel);
    let start = content_to_screen(c_start, sel.panel_rect, scroll);
    let end = content_to_screen(c_end, sel.panel_rect, scroll);
    let buf_area = buf.area;
    let y_min = (sel.panel_rect.top() as isize).max(buf_area.top() as isize);
    let y_max = (sel.panel_rect.bottom().saturating_sub(1) as isize)
        .min(buf_area.bottom().saturating_sub(1) as isize);
    let y_start = start.1.max(y_min);
    let y_end = end.1.min(y_max);
    if y_start > y_end {
        return;
    }
    for y in (y_start as u16)..=(y_end as u16) {
        if let Some((col_start, col_end)) =
            selection_col_range_for_row(sel.panel_rect, start, end, y)
        {
            let x_start = col_start.max(buf_area.left());
            let x_end = col_end.min(buf_area.right().saturating_sub(1));
            for x in x_start..=x_end {
                buf[(x, y)].modifier.toggle(Modifier::REVERSED);
            }
        }
    }
}

pub fn extract_panel_selection_text(
    buf: &ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
) -> String {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (c_start, c_end) = normalized_content_bounds(sel);
    let start = content_to_screen(c_start, sel.panel_rect, scroll);
    let end = content_to_screen(c_end, sel.panel_rect, scroll);
    let buf_area = buf.area;
    let y_min = (sel.panel_rect.top() as isize).max(buf_area.top() as isize);
    let y_max = (sel.panel_rect.bottom().saturating_sub(1) as isize)
        .min(buf_area.bottom().saturating_sub(1) as isize);
    let y_start = start.1.max(y_min);
    let y_end = end.1.min(y_max);
    if y_start > y_end {
        return String::new();
    }
    let mut lines = Vec::new();
    for y in (y_start as u16)..=(y_end as u16) {
        if let Some((col_start, col_end)) =
            selection_col_range_for_row(sel.panel_rect, start, end, y)
        {
            let x_start = col_start.max(buf_area.left());
            let x_end = col_end.min(buf_area.right().saturating_sub(1));
            let mut line = String::new();
            for x in x_start..=x_end {
                line.push_str(buf[(x, y)].symbol());
            }
            lines.push(line.trim_end_matches(' ').to_string());
        }
    }
    lines.join("\n")
}

pub fn extract_line_range_selection_text<I, S>(
    lines_iter: I,
    start: (isize, isize),
    end: (isize, isize),
) -> String
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    let start_row = start.1.max(0) as usize;
    let end_row = end.1.max(0) as usize;
    if end.1 < 0 || start_row > end_row {
        return String::new();
    }
    let start_col = start.0.max(0) as usize;
    let end_col = end.0.max(0) as usize;
    let mut out = Vec::new();
    for (row_idx, line) in lines_iter.enumerate().skip(start_row) {
        if row_idx > end_row {
            break;
        }
        let s = line.as_ref();
        let c_start = if row_idx == start_row { start_col } else { 0 };
        let c_end = if row_idx == end_row {
            Some(end_col)
        } else {
            None
        };
        out.push(slice_str_by_cols(s, c_start, c_end));
    }
    out.join("\n")
}

pub fn extract_editor_selection_text(
    editor_buf: &str,
    tab_size: usize,
    sel: &PanelSelection,
) -> String {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    let tab_spaces = " ".repeat(tab_size);
    extract_line_range_selection_text(
        editor_buf.split('\n').map(|l| l.replace('\t', &tab_spaces)),
        start,
        end,
    )
}

pub fn extract_diff_selection_text(
    diff_lines: &[StyledLine],
    diff_wrap: bool,
    sel: &PanelSelection,
) -> String {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    if !diff_wrap {
        return extract_line_range_selection_text(
            diff_lines.iter().map(StyledLine::plain_text),
            start,
            end,
        );
    }
    let wrapped = wrap_diff_lines(diff_lines, sel.panel_rect.width);
    extract_line_range_selection_text(wrapped.iter().map(StyledLine::plain_text), start, end)
}

pub fn extract_paragraph_selection_text(
    lines: &[Line<'static>],
    wrap: bool,
    sel: &PanelSelection,
) -> String {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    if !wrap {
        return extract_line_range_selection_text(
            lines.iter().map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            }),
            start,
            end,
        );
    }
    let start_row = start.1.max(0) as usize;
    let end_row = end.1.max(0) as usize;
    if end.1 < 0 || start_row > end_row {
        return String::new();
    }
    let total_rows = (end_row - start_row + 1).min(4096) as u16;
    let tmp_area = Rect::new(0, 0, sel.panel_rect.width, total_rows);
    let mut tmp_buf = ratatui::buffer::Buffer::empty(tmp_area);
    let widget = Paragraph::new(lines.to_vec())
        .wrap(Wrap { trim: false })
        .scroll((start_row.min(u16::MAX as usize) as u16, 0));
    ratatui::widgets::Widget::render(widget, tmp_area, &mut tmp_buf);
    let mut out = Vec::new();
    for rel_y in 0..total_rows {
        let abs_y = start_row + rel_y as usize;
        let c_start = if abs_y == start_row {
            (start.0.max(0) as u16).min(sel.panel_rect.width.saturating_sub(1))
        } else {
            0
        };
        let c_end = if abs_y == end_row {
            (end.0.max(0) as u16).min(sel.panel_rect.width.saturating_sub(1))
        } else {
            sel.panel_rect.width.saturating_sub(1)
        };
        if c_start <= c_end {
            let mut line = String::new();
            for x in c_start..=c_end {
                line.push_str(tmp_buf[(x, rel_y)].symbol());
            }
            out.push(line.trim_end_matches(' ').to_string());
        }
    }
    out.join("\n")
}

pub fn extract_pty_selection_text(parser: &Arc<Mutex<Parser>>, sel: &PanelSelection) -> String {
    if sel.is_empty() || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    let mut parser = parser.lock().unwrap();
    let orig_sb = parser.screen().scrollback();
    let (rows, cols) = parser.screen().size();
    let (rows, cols) = (rows.get(), cols.get());
    let max_col = cols.saturating_sub(1);
    let start_y = start.1;
    let end_y = end.1;
    let mut out = Vec::new();
    for cy in start_y..=end_y {
        let cur_sb = parser.screen().scrollback() as isize;
        let mut r = cy + cur_sb;
        if r < 0 || r >= rows as isize {
            let target_sb = if cy < 0 { (-cy) as usize } else { 0 };
            parser.screen_mut().set_scrollback(target_sb);
            let actual_sb = parser.screen().scrollback() as isize;
            r = cy + actual_sb;
        }
        if r >= 0 && (r as u16) < rows {
            let c_start = if cy == start_y {
                (start.0.max(0) as u16).min(max_col)
            } else {
                0
            };
            let c_end = if cy == end_y {
                (end.0.max(0) as u16).min(max_col)
            } else {
                max_col
            };
            if c_start <= c_end {
                let mut line = String::new();
                for c in c_start..=c_end {
                    if let Some(cell) = parser.screen().cell(r as u16, c) {
                        if cell.is_wide_continuation() {
                            continue;
                        }
                        let text = cell.contents();
                        if text.is_empty() {
                            line.push(' ');
                        } else {
                            line.push_str(text);
                        }
                    } else {
                        line.push(' ');
                    }
                }
                out.push(line.trim_end_matches(' ').to_string());
            }
        }
    }
    parser.screen_mut().set_scrollback(orig_sb);
    out.join("\n")
}

pub fn selection_scroll_offset(
    target: SelectionTarget,
    app: &App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) -> (isize, isize) {
    match target {
        SelectionTarget::ScreenOnly => (0, 0),
        SelectionTarget::Editor => (app.editor_scroll.1 as isize, app.editor_scroll.0 as isize),
        SelectionTarget::Diff => (
            if app.diff_wrap {
                0
            } else {
                app.diff_h_scroll as isize
            },
            app.diff_scroll as isize,
        ),
        SelectionTarget::BranchDiff => app
            .branch_diff_modal
            .as_ref()
            .map(|m| {
                (
                    if m.diff_wrap {
                        0
                    } else {
                        m.diff_scroll_x as isize
                    },
                    m.diff_scroll_y as isize,
                )
            })
            .unwrap_or((0, 0)),
        SelectionTarget::CommitDetail => app
            .commit_detail_modal
            .as_ref()
            .map(|m| {
                (
                    if m.wrap { 0 } else { m.scroll_x as isize },
                    m.scroll_y as isize,
                )
            })
            .unwrap_or((0, 0)),
        SelectionTarget::MarkdownPreview => app
            .markdown_preview_modal
            .as_ref()
            .map(|m| (m.scroll_x as isize, m.scroll_y as isize))
            .unwrap_or((0, 0)),
        SelectionTarget::LocalPty => (
            0,
            -(main_pty.parser.lock().unwrap().screen().scrollback() as isize),
        ),
        SelectionTarget::RemotePty => (
            0,
            remote_pty
                .map(|p| -(p.parser.lock().unwrap().screen().scrollback() as isize))
                .unwrap_or(0),
        ),
        SelectionTarget::AgentPty => (
            0,
            agent_pty
                .map(|p| -(p.parser.lock().unwrap().screen().scrollback() as isize))
                .unwrap_or(0),
        ),
    }
}

pub fn scroll_selection_target_vertically(
    sel: PanelSelection,
    up: bool,
    lines: u16,
    app: &mut App,
    main_pty: &mut PtySession,
    remote_pty: Option<&mut PtySession>,
    agent_pty: Option<&mut PtySession>,
) {
    let target = sel.target;
    let panel_rect = sel.panel_rect;
    let scroll_pty_if_normal = |pty: &mut PtySession| {
        let mut parser = pty.parser.lock().unwrap();
        let screen = parser.screen();
        if screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
            && !screen.alternate_screen()
        {
            let cur = screen.scrollback();
            let next = if up {
                cur.saturating_add(lines as usize)
            } else {
                cur.saturating_sub(lines as usize)
            };
            parser.screen_mut().set_scrollback(next);
        }
    };
    match target {
        SelectionTarget::ScreenOnly => {}
        SelectionTarget::Editor => {
            if up {
                app.editor_scroll.0 = app.editor_scroll.0.saturating_sub(lines);
            } else {
                app.scroll_editor_down(lines, panel_rect.height);
            }
        }
        SelectionTarget::Diff => {
            if up {
                app.diff_scroll = app.diff_scroll.saturating_sub(lines);
            } else {
                app.scroll_diff_down(lines);
            }
        }
        SelectionTarget::BranchDiff => {
            if let Some(ref mut modal) = app.branch_diff_modal {
                if up {
                    modal.diff_scroll_y = modal.diff_scroll_y.saturating_sub(lines);
                } else {
                    let max_y = modal.max_diff_vertical_scroll();
                    modal.diff_scroll_y = modal.diff_scroll_y.saturating_add(lines).min(max_y);
                }
            }
        }
        SelectionTarget::CommitDetail => {
            if let Some(ref mut modal) = app.commit_detail_modal {
                if up {
                    modal.scroll_y = modal.scroll_y.saturating_sub(lines);
                } else {
                    modal.scroll_y = modal.scroll_y.saturating_add(lines).min(modal.max_scroll_y);
                }
            }
        }
        SelectionTarget::MarkdownPreview => {
            if let Some(ref mut modal) = app.markdown_preview_modal {
                if up {
                    modal.scroll_y = modal.scroll_y.saturating_sub(lines);
                } else {
                    modal.scroll_y = modal.scroll_y.saturating_add(lines).min(modal.max_scroll_y);
                }
            }
        }
        SelectionTarget::LocalPty => scroll_pty_if_normal(main_pty),
        SelectionTarget::RemotePty => {
            if let Some(pty) = remote_pty {
                scroll_pty_if_normal(pty);
            }
        }
        SelectionTarget::AgentPty => {
            if let Some(pty) = agent_pty {
                scroll_pty_if_normal(pty);
            }
        }
    }
}

pub fn update_panel_selection_on_drag(
    mouse_col: u16,
    mouse_row: u16,
    app: &mut App,
    main_pty: &mut PtySession,
    mut remote_pty: Option<&mut PtySession>,
    mut agent_pty: Option<&mut PtySession>,
) {
    let Some(sel) = app.panel_selection else {
        return;
    };
    if !sel.is_dragging {
        return;
    }
    if mouse_row < sel.panel_rect.top() {
        let lines = (sel.panel_rect.top() - mouse_row).min(3);
        scroll_selection_target_vertically(
            sel,
            true,
            lines,
            app,
            main_pty,
            remote_pty.as_deref_mut(),
            agent_pty.as_deref_mut(),
        );
    } else if mouse_row >= sel.panel_rect.bottom() {
        let lines = (mouse_row - sel.panel_rect.bottom() + 1).min(3);
        scroll_selection_target_vertically(
            sel,
            false,
            lines,
            app,
            main_pty,
            remote_pty.as_deref_mut(),
            agent_pty.as_deref_mut(),
        );
    }
    let scroll = selection_scroll_offset(
        sel.target,
        app,
        main_pty,
        remote_pty.as_deref(),
        agent_pty.as_deref(),
    );
    let clamped = clamp_pos_to_rect(mouse_col, mouse_row, sel.panel_rect);
    if let Some(ref mut s) = app.panel_selection {
        s.cursor = screen_to_content(clamped, s.panel_rect, scroll);
        s.is_dragging = true;
    }
}

pub fn update_dragging_selection_cursor(
    mouse_col: u16,
    mouse_row: u16,
    app: &mut App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) {
    let Some(sel) = app.panel_selection else {
        return;
    };
    if !sel.is_dragging {
        return;
    }
    let scroll = selection_scroll_offset(sel.target, app, main_pty, remote_pty, agent_pty);
    let clamped = clamp_pos_to_rect(mouse_col, mouse_row, sel.panel_rect);
    if let Some(ref mut s) = app.panel_selection {
        s.cursor = screen_to_content(clamped, s.panel_rect, scroll);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn start_panel_selection(
    rect: Rect,
    target: SelectionTarget,
    col: u16,
    row: u16,
    is_double_click: bool,
    last_frame_buffer: Option<&ratatui::buffer::Buffer>,
    last_selected_text: &mut Option<String>,
    app: &mut App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) {
    let scroll = selection_scroll_offset(target, app, main_pty, remote_pty, agent_pty);
    if is_double_click {
        if let Some(frame_buf) = last_frame_buffer
            && let Some((start_col, end_col)) = word_col_bounds_in_buffer(frame_buf, rect, col, row)
        {
            let sel = PanelSelection::word(rect, target, start_col, end_col, row, scroll);
            *last_selected_text = Some(extract_panel_selection_text_with_sources(
                frame_buf, &sel, scroll, app, main_pty, remote_pty, agent_pty,
            ));
            app.panel_selection = Some(sel);
        } else {
            *last_selected_text = None;
        }
    } else {
        app.panel_selection = Some(PanelSelection::start(rect, target, col, row, scroll));
    }
}

pub fn build_char_wrapped_lines(
    text: &str,
    width: usize,
    selection: Option<(usize, usize)>,
) -> Vec<Line<'static>> {
    let w = width.max(1);
    if text.is_empty() {
        return vec![Line::from("")];
    }
    let mut lines = Vec::new();
    let mut row_start = 0usize;
    let mut col_chars = 0usize;
    for (idx, _ch) in text.char_indices() {
        if col_chars == w {
            lines.push(build_selected_line_slice(text, row_start, idx, selection));
            row_start = idx;
            col_chars = 0;
        }
        col_chars += 1;
    }
    lines.push(build_selected_line_slice(
        text,
        row_start,
        text.len(),
        selection,
    ));
    lines
}

pub fn build_selected_line_slice(
    text: &str,
    start: usize,
    end: usize,
    selection: Option<(usize, usize)>,
) -> Line<'static> {
    if let Some((sel_s, sel_e)) = selection {
        let ov_s = sel_s.max(start).min(end);
        let ov_e = sel_e.max(start).min(end);
        if ov_s < ov_e {
            let mut spans = Vec::new();
            if start < ov_s {
                spans.push(Span::raw(text[start..ov_s].to_string()));
            }
            spans.push(Span::styled(
                text[ov_s..ov_e].to_string(),
                Style::default().add_modifier(Modifier::REVERSED),
            ));
            if ov_e < end {
                spans.push(Span::raw(text[ov_e..end].to_string()));
            }
            return Line::from(spans);
        }
    }
    Line::from(text[start..end].to_string())
}

pub fn extract_panel_selection_text_with_sources(
    buf: &ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
    app: &App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) -> String {
    let (start, end) = normalized_content_bounds(sel);
    let fits_viewport = start.1 >= scroll.1 && end.1 < scroll.1 + sel.panel_rect.height as isize;
    match sel.target {
        SelectionTarget::ScreenOnly => extract_panel_selection_text(buf, sel, scroll),
        SelectionTarget::Editor if !fits_viewport => {
            extract_editor_selection_text(&app.editor_buf, app.settings.tab_size, sel)
        }
        SelectionTarget::Diff if !fits_viewport => {
            extract_diff_selection_text(&app.diff_lines, app.diff_wrap, sel)
        }
        SelectionTarget::BranchDiff if !fits_viewport => app
            .branch_diff_modal
            .as_ref()
            .and_then(|m| m.selected_entry().map(|e| (&e.diff_lines, m.diff_wrap)))
            .map(|(lines, wrap)| extract_diff_selection_text(lines, wrap, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        SelectionTarget::CommitDetail if !fits_viewport => app
            .commit_detail_modal
            .as_ref()
            .map(|m| {
                let lines: Vec<Line<'static>> = if m.message.is_empty() {
                    vec![Line::from("")]
                } else {
                    m.message
                        .lines()
                        .map(|l| Line::from(l.to_string()))
                        .collect()
                };
                extract_paragraph_selection_text(&lines, m.wrap, sel)
            })
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        SelectionTarget::MarkdownPreview if !fits_viewport => app
            .markdown_preview_modal
            .as_ref()
            .map(|m| extract_diff_selection_text(&m.rendered_lines, false, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        SelectionTarget::LocalPty if !fits_viewport => {
            extract_pty_selection_text(&main_pty.parser, sel)
        }
        SelectionTarget::RemotePty if !fits_viewport => remote_pty
            .map(|p| extract_pty_selection_text(&p.parser, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        SelectionTarget::AgentPty if !fits_viewport => agent_pty
            .map(|p| extract_pty_selection_text(&p.parser, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        _ => extract_panel_selection_text(buf, sel, scroll),
    }
}

