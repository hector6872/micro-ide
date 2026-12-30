//! Presentation-agnostic text editing, cursor movement, word boundaries, wrapping, and paging helpers.

use crate::domain::{settings::AgentQueueEditMode, style::ViewportRect};

pub fn clamp_pos_to_viewport(col: u16, row: u16, rect: ViewportRect) -> (u16, u16) {
    let max_x = rect.x.saturating_add(rect.width.saturating_sub(1));
    let max_y = rect.y.saturating_add(rect.height.saturating_sub(1));
    (col.clamp(rect.x, max_x), row.clamp(rect.y, max_y))
}

pub fn truncate_with_ellipsis(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    match max_chars {
        0 => String::new(),
        1 => "…".to_string(),
        n => {
            let mut out: String = s.chars().take(n - 1).collect();
            out.push('…');
            out
        }
    }
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EditorPrompt {
    None,
    GotoLine,
    Search,
    ConfirmSave,
}


pub fn max_vertical_scroll(line_count: usize, viewport_height: u16) -> u16 {
    let visible = usize::from(viewport_height.max(1));
    u16::try_from(line_count.saturating_sub(visible)).unwrap_or(u16::MAX)
}


pub fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp == 0 || cp < 0x20 || (0x7f..0xa0).contains(&cp) {
        return 0;
    }
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

pub fn split_str_by_display_width(text: &str, first_w: usize, cont_w: usize) -> Vec<&str> {
    let first_w = first_w.max(1);
    let cont_w = cont_w.max(1);
    if text.is_empty() {
        return vec![""];
    }
    let mut chunks = Vec::new();
    let mut chunk_start = 0;
    let mut chunk_w = 0;
    let mut limit = first_w;
    for (byte_idx, ch) in text.char_indices() {
        let ch_w = char_display_width(ch);
        if chunk_w > 0 && chunk_w + ch_w > limit {
            chunks.push(&text[chunk_start..byte_idx]);
            chunk_start = byte_idx;
            chunk_w = ch_w;
            limit = cont_w;
        } else {
            chunk_w += ch_w;
        }
    }
    chunks.push(&text[chunk_start..]);
    chunks
}


pub fn clamp_char_boundary(s: &str, offset: usize) -> usize {
    let mut pos = offset.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

pub fn normalized_selection_range(
    s: &str,
    anchor: Option<usize>,
    cursor: usize,
) -> Option<(usize, usize)> {
    let anchor = clamp_char_boundary(s, anchor?);
    let cursor = clamp_char_boundary(s, cursor);
    if anchor == cursor {
        None
    } else if anchor < cursor {
        Some((anchor, cursor))
    } else {
        Some((cursor, anchor))
    }
}

pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn sanitize_single_line_paste(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordCharClass {
    Word,
    Punct,
    Space,
}

pub fn classify_word_char(c: char) -> WordCharClass {
    if is_word_char(c) {
        WordCharClass::Word
    } else if c.is_whitespace() {
        WordCharClass::Space
    } else {
        WordCharClass::Punct
    }
}


pub fn word_byte_bounds_at_offset(buf: &str, offset: usize) -> Option<(usize, usize)> {
    if buf.is_empty() {
        return None;
    }
    let mut idx = offset.min(buf.len());
    while idx > 0 && !buf.is_char_boundary(idx) {
        idx -= 1;
    }
    let ch = buf[idx..].chars().next()?;
    if ch == '\n' {
        return None;
    }
    let target = classify_word_char(ch);
    if target == WordCharClass::Space {
        return None;
    }
    let mut start = idx;
    while start > 0 {
        let prev = buf[..start].chars().next_back().unwrap();
        if prev == '\n' || classify_word_char(prev) != target {
            break;
        }
        start -= prev.len_utf8();
    }
    let mut end = idx + ch.len_utf8();
    while end < buf.len() {
        let next = buf[end..].chars().next().unwrap();
        if next == '\n' || classify_word_char(next) != target {
            break;
        }
        end += next.len_utf8();
    }
    Some((start, end))
}


pub fn slice_str_by_cols(s: &str, start_col: usize, end_col: Option<usize>) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx < start_col {
            continue;
        }
        if let Some(end) = end_col
            && idx > end
        {
            break;
        }
        out.push(ch);
    }
    out.trim_end_matches(' ').to_string()
}


pub fn wrapped_single_line_byte_offset(
    text: &str,
    area: ViewportRect,
    scroll_y: usize,
    col: u16,
    row: u16,
) -> usize {
    if area.width == 0 || area.height == 0 {
        return text.len();
    }
    let clamped = clamp_pos_to_viewport(col, row, area);
    let rel_row = (clamped.1 - area.y) as usize + scroll_y;
    let rel_col = (clamped.0 - area.x) as usize;
    let target_char = rel_row
        .saturating_mul(area.width as usize)
        .saturating_add(rel_col);
    text.char_indices()
        .nth(target_char)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len())
}

pub fn single_line_byte_offset_at_col(
    text: &str,
    input_area: ViewportRect,
    scroll_x: usize,
    col: u16,
) -> usize {
    if input_area.width == 0 {
        return text.len();
    }
    let rel_col = col.saturating_sub(input_area.x) as usize;
    let target_char = scroll_x.saturating_add(rel_col);
    text.char_indices()
        .nth(target_char)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len())
}

pub fn single_line_insert_str(buf: &mut String, cursor: &mut usize, text: &str) {
    if text.is_empty() {
        return;
    }
    let pos = clamp_char_boundary(buf, *cursor);
    buf.insert_str(pos, text);
    *cursor = pos + text.len();
}


pub fn wrap_words_to_width(text: &str, max_width: usize) -> Vec<String> {
    let width = max_width.max(1);
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;

    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if current.is_empty() {
            if word_len <= width {
                current.push_str(word);
                current_len = word_len;
            } else {
                for ch in word.chars() {
                    if current_len == width {
                        lines.push(std::mem::take(&mut current));
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += 1;
                }
            }
        } else if current_len + 1 + word_len <= width {
            current.push(' ');
            current.push_str(word);
            current_len += 1 + word_len;
        } else {
            lines.push(std::mem::take(&mut current));
            current_len = 0;
            if word_len <= width {
                current.push_str(word);
                current_len = word_len;
            } else {
                for ch in word.chars() {
                    if current_len == width {
                        lines.push(std::mem::take(&mut current));
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += 1;
                }
            }
        }
    }

    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}


pub fn wrapped_text_height(text: &str, max_width: u16) -> u16 {
    let w = max_width.saturating_sub(6).max(1) as usize;
    let mut total = 0u16;
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            total = total.saturating_add(1);
            continue;
        }
        let mut line_count = 1u16;
        let mut cur = 0usize;
        for word in raw_line.split_inclusive(' ') {
            let word_len = word.chars().count();
            if cur > 0 && cur + word_len > w {
                line_count = line_count.saturating_add(1);
                cur = 0;
            }
            if word_len > w {
                let extra = (word_len - 1) / w;
                line_count = line_count.saturating_add(extra as u16);
                cur = word_len % w;
                if cur == 0 {
                    cur = w;
                }
            } else {
                cur += word_len;
            }
        }
        total = total.saturating_add(line_count);
    }
    total.max(1)
}


pub fn line_col_from_offset(buf: &str, offset: usize, tab_size: usize) -> (usize, usize) {
    let mut clamped = offset.min(buf.len());
    while clamped > 0 && !buf.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let before = &buf[..clamped];
    let line = before.matches('\n').count();
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = before[line_start..]
        .chars()
        .map(|c| if c == '\t' { tab_size } else { 1 })
        .sum();
    (line, col)
}

pub fn offset_from_line_col(
    buf: &str,
    target_line: usize,
    target_col: usize,
    tab_size: usize,
) -> usize {
    let mut offset = 0;
    let lines: Vec<&str> = buf.split('\n').collect();
    let line_idx = target_line.min(lines.len().saturating_sub(1));
    for line in &lines[..line_idx] {
        offset += line.len() + 1;
    }
    let line = lines[line_idx];
    let mut col = 0;
    let mut col_bytes = line.len();
    for (idx, c) in line.char_indices() {
        let w = if c == '\t' { tab_size } else { 1 };
        if col + w > target_col {
            col_bytes = idx;
            break;
        }
        col += w;
    }
    offset + col_bytes
}

pub fn prev_char_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    if pos == 0 {
        return 0;
    }
    pos -= 1;
    while pos > 0 && !buf.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

pub fn next_char_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    if pos >= buf.len() {
        return buf.len();
    }
    pos += 1;
    while pos < buf.len() && !buf.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn prev_word_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    while pos > 0 {
        let ch = buf[..pos].chars().next_back().unwrap();
        if is_word_char(ch) {
            break;
        }
        pos -= ch.len_utf8();
    }
    while pos > 0 {
        let ch = buf[..pos].chars().next_back().unwrap();
        if !is_word_char(ch) {
            break;
        }
        pos -= ch.len_utf8();
    }
    pos
}

pub fn next_word_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    while pos < buf.len() {
        let ch = buf[pos..].chars().next().unwrap();
        if is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    while pos < buf.len() {
        let ch = buf[pos..].chars().next().unwrap();
        if !is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    pos
}

/// Maps a viewport-relative row in a variable-height list to the item index.
pub fn queue_item_index_at_row(offset: usize, heights: &[u16], rel_row: u16) -> Option<usize> {
    let mut y = 0u16;
    for (idx, &h) in heights.iter().enumerate().skip(offset) {
        let next_y = y.saturating_add(h.max(1));
        if rel_row < next_y {
            return Some(idx);
        }
        y = next_y;
    }
    None
}

/// Computes the total height (including border and optional input row) for `LOCAL QUEUE`.
pub fn desired_agent_queue_height(
    queue: &[String],
    selected: usize,
    editing: Option<&AgentQueueEditMode>,
    agent_inner_width: u16,
    agent_inner_height: u16,
) -> u16 {
    if agent_inner_height < 5 {
        return 0;
    }
    let editing_h: u16 = if matches!(editing, Some(AgentQueueEditMode::Adding)) {
        1
    } else {
        0
    };
    let list_h: u16 = if queue.is_empty() {
        if editing_h > 0 { 0 } else { 1 }
    } else {
        let sel = selected.min(queue.len() - 1);
        let is_editing_item = matches!(editing, Some(AgentQueueEditMode::Editing(_)));
        let sel_lines = if editing_h == 0 && !is_editing_item {
            let content_width = usize::from(agent_inner_width.saturating_sub(2)).max(1);
            let prefix_w = format!("[{}] ", sel + 1).chars().count();
            let body_width = content_width.saturating_sub(prefix_w).max(1);
            wrap_words_to_width(&queue[sel], body_width).len() as u16
        } else {
            1
        };
        let other_items = (queue.len().saturating_sub(1) as u16).min(4);
        other_items.saturating_add(sel_lines)
    };
    let desired_queue_h = 2 + editing_h + list_h;
    let max_queue_h = agent_inner_height.saturating_sub(4).max(3);
    desired_queue_h.min(max_queue_h)
}


pub fn editor_gutter_width(total_lines: usize) -> u16 {
    let digits = total_lines.max(1).to_string().len();
    (digits + 2) as u16
}

pub fn find_next_match(buf: &str, query: &str, start: usize) -> Option<usize> {
    if query.is_empty() || buf.len() < query.len() {
        return None;
    }
    let b = buf.as_bytes();
    let q = query.as_bytes();
    let max_start = buf.len() - q.len();
    let mut clamped = start.min(buf.len());
    while clamped > 0 && !buf.is_char_boundary(clamped) {
        clamped -= 1;
    }
    for idx in (clamped..=max_start).chain(0..clamped.min(max_start + 1)) {
        if buf.is_char_boundary(idx) && b[idx..idx + q.len()].eq_ignore_ascii_case(q) {
            return Some(idx);
        }
    }
    None
}

pub fn ensure_editor_cursor_visible(
    buf: &str,
    cursor: usize,
    scroll: &mut (u16, u16),
    viewport: ViewportRect,
    tab_size: usize,
) {
    if viewport.width == 0 || viewport.height == 0 {
        return;
    }
    let (row, col) = line_col_from_offset(buf, cursor, tab_size);
    let vh = viewport.height as usize;
    let vw = viewport.width as usize;

    let mut sy = scroll.0 as usize;
    if row < sy {
        sy = row;
    } else if row >= sy + vh {
        sy = row - vh + 1;
    }

    let mut sx = scroll.1 as usize;
    if col < sx {
        sx = col;
    } else if col >= sx + vw {
        sx = col - vw + 1;
    }

    scroll.0 = sy as u16;
    scroll.1 = sx as u16;
}

pub fn cycle_index(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let current = current.min(len - 1);
    if forward {
        (current + 1) % len
    } else if current == 0 {
        len - 1
    } else {
        current - 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDir {
    Up,
    Down,
}

/// Detect page-up / page-down navigation keys in non-PTY panels, editors, and modals.
/// Accepts `PageUp`/`PageDown` (including `Shift+PageUp`/`Shift+PageDown`, which macOS
/// Terminal.app sends for `Shift+Fn+↑`/`↓`) and, when `allow_alt_arrows` is `true`,
/// `Alt+Up`/`Alt+Down` (`Opt+↑`/`Opt+↓` on macOS).

pub fn page_index(current: usize, len: usize, step: usize, down: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let current = current.min(len - 1);
    let step = step.max(1);
    if down {
        current.saturating_add(step).min(len - 1)
    } else {
        current.saturating_sub(step)
    }
}

pub fn wrapped_line_count(text: &str, width: u16) -> u16 {
    let w = width.max(1) as usize;
    text.lines()
        .map(|line| {
            let len = line.chars().count();
            if len == 0 { 1 } else { len.div_ceil(w) as u16 }
        })
        .sum::<u16>()
        .max(1)
}

