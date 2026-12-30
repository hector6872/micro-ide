//! Presentation-agnostic Markdown file discovery, parsing, and link resolution.

use git2::Repository;
use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::domain::{
    modals::{
        MarkdownHeading, MarkdownLinkSpan, MarkdownPreviewFocus, MarkdownPreviewPrompt,
        MarkdownPreviewSource,
    },
    style::{DomainColor, ListSelection, StyledLine, StyledSpan, TextModifier, TextStyle},
    theme::Theme,
};

pub fn is_markdown_path(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("md")
                || ext.eq_ignore_ascii_case("markdown")
                || ext.eq_ignore_ascii_case("mdx")
        })
}

pub fn collect_markdown_files_in_dir(root: &Path) -> Vec<String> {
    const MAX_FILES: usize = 2000;
    const SKIP_DIRS: &[&str] = &[
        ".git",
        ".micro-ide",
        "target",
        "node_modules",
        ".next",
        "dist",
        "build",
        ".venv",
        "venv",
        "__pycache__",
        ".cache",
    ];
    let repo = Repository::open(root).ok();
    let mut results: Vec<String> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        if results.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if results.len() >= MAX_FILES {
                break;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if ft.is_dir() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if SKIP_DIRS.contains(&name_str.as_ref()) {
                    continue;
                }
                if repo
                    .as_ref()
                    .is_some_and(|r| r.is_path_ignored(rel).unwrap_or(false))
                {
                    continue;
                }
                stack.push(path);
            } else if ft.is_file() && is_markdown_path(&rel_str) {
                if repo
                    .as_ref()
                    .is_some_and(|r| r.is_path_ignored(rel).unwrap_or(false))
                {
                    continue;
                }
                results.push(rel_str);
            }
        }
    }

    results.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    results
}


#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MdTableAlign {
    Left,
    Center,
    Right,
}


pub fn md_is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            if let Some(m) = marker {
                if m != ch {
                    return false;
                }
            } else {
                marker = Some(ch);
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

pub fn md_parse_atx_heading(trimmed: &str) -> Option<(usize, &str)> {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let title = rest.trim().trim_end_matches('#').trim();
    Some((hashes, title))
}

pub fn md_parse_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count, info))
}

pub fn md_is_fence_close(trimmed: &str, fence_char: char, fence_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= fence_len && trimmed[count..].trim().is_empty()
}

pub fn md_split_table_row(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') {
        return None;
    }
    let stripped = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or_else(|| trimmed.strip_prefix('|').unwrap_or(trimmed));
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = stripped.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            current.push('|');
            chars.next();
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    if cells.is_empty() { None } else { Some(cells) }
}

pub fn md_parse_table_separator(line: &str) -> Option<Vec<MdTableAlign>> {
    let cells = md_split_table_row(line)?;
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in &cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left = c.starts_with(':');
        let right = c.ends_with(':');
        let dashes = c.trim_matches(':');
        if dashes.is_empty() || !dashes.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => MdTableAlign::Center,
            (false, true) => MdTableAlign::Right,
            _ => MdTableAlign::Left,
        });
    }
    Some(aligns)
}

pub fn md_strip_simple_html_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(rel_end) = text[i..].find('>')
        {
            let tag = &text[i + 1..i + rel_end];
            let tag_trim = tag.trim();
            let lower = tag_trim.to_ascii_lowercase();
            let is_known_html = lower.starts_with('/')
                || lower.starts_with("br")
                || lower.starts_with("p ")
                || lower == "p"
                || lower.starts_with("sub")
                || lower.starts_with("sup")
                || lower.starts_with("img ")
                || lower.starts_with("a ")
                || lower.starts_with("div")
                || lower.starts_with("span")
                || lower.starts_with("details")
                || lower.starts_with("summary")
                || lower.starts_with("kbd")
                || lower.starts_with("code")
                || lower.starts_with("strong")
                || lower.starts_with("em")
                || lower.starts_with("b")
                || lower.starts_with("i")
                || lower.starts_with("h1")
                || lower.starts_with("h2")
                || lower.starts_with("h3")
                || lower.starts_with("!--");
            if is_known_html {
                if lower.starts_with("img ") {
                    if let Some(alt_pos) = lower.find("alt=\"") {
                        let start = alt_pos + 5;
                        if let Some(end_rel) = tag_trim[start..].find('"') {
                            let alt = &tag_trim[start..start + end_rel];
                            if !alt.is_empty() {
                                out.push_str(&format!("[img: {alt}] "));
                            }
                        }
                    }
                } else if lower.starts_with("br") {
                    out.push(' ');
                }
                i += rel_end + 1;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}


pub fn resolve_markdown_link_path(current_md_path: &str, url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
    {
        return None;
    }
    let clean = trimmed
        .split('#')
        .next()
        .unwrap_or(trimmed)
        .split('?')
        .next()
        .unwrap_or(trimmed)
        .trim();
    if clean.is_empty() {
        return None;
    }
    let base_dir = Path::new(current_md_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = base_dir.join(clean);
    let mut normalized = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if normalized
                    .components()
                    .next_back()
                    .is_some_and(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    normalized.pop();
                } else {
                    normalized.push("..");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let norm_str = normalized.to_string_lossy().replace('\\', "/");
    if is_markdown_path(&norm_str) && Path::new(&norm_str).is_file() {
        Some(norm_str)
    } else {
        None
    }
}


pub fn md_compute_table_col_widths(natural: &[usize], avail: usize) -> Vec<usize> {
    let col_count = natural.len();
    if col_count == 0 {
        return Vec::new();
    }
    let total_natural: usize = natural.iter().sum();
    if total_natural <= avail {
        return natural.to_vec();
    }
    let min_col = (avail / col_count).clamp(3, 10);
    let mut widths: Vec<usize> = natural.iter().map(|&w| w.min(min_col)).collect();
    let mut remaining = avail.saturating_sub(widths.iter().sum::<usize>());

    // Distribute remaining width proportionally to columns that still need space.
    while remaining > 0 {
        let deficit: Vec<(usize, usize)> = (0..col_count)
            .filter_map(|c| {
                let need = natural[c].saturating_sub(widths[c]);
                (need > 0).then_some((c, need))
            })
            .collect();
        if deficit.is_empty() {
            break;
        }
        let total_need: usize = deficit.iter().map(|&(_, n)| n).sum();
        let mut distributed = 0usize;
        for &(c, need) in &deficit {
            let share = ((remaining as u128 * need as u128) / total_need as u128) as usize;
            let add = share.min(need).min(remaining - distributed);
            widths[c] += add;
            distributed += add;
        }
        if distributed == 0 {
            // Give 1 char at a time to columns with the largest remaining need.
            let mut by_need = deficit;
            by_need.sort_by_key(|a| std::cmp::Reverse(a.1));
            for (c, _) in by_need {
                if remaining == 0 {
                    break;
                }
                widths[c] += 1;
                remaining -= 1;
            }
            break;
        }
        remaining -= distributed;
    }
    widths
}

pub fn md_parse_list_item(line: &str) -> Option<(usize, String, &str)> {
    let leading_spaces = line
        .chars()
        .take_while(|&c| c == ' ' || c == '\t')
        .map(|c| if c == '\t' { 2 } else { 1 })
        .sum::<usize>();
    let trimmed = line.trim_start();

    // Unordered list: -, *, + followed by whitespace
    if let Some(first) = trimmed.chars().next()
        && matches!(first, '-' | '*' | '+')
    {
        let after = &trimmed[1..];
        if after.starts_with(' ') || after.starts_with('\t') {
            let body = after.trim_start();
            // Task list checkbox: [x], [X], [ ]
            if let Some(rest) = body
                .strip_prefix("[x] ")
                .or_else(|| body.strip_prefix("[X] "))
            {
                return Some((leading_spaces, "☑ ".to_string(), rest));
            }
            if let Some(rest) = body.strip_prefix("[ ] ") {
                return Some((leading_spaces, "☐ ".to_string(), rest));
            }
            let level = leading_spaces / 2;
            let bullet = match level {
                0 => "• ",
                1 => "◦ ",
                _ => "▪ ",
            };
            return Some((leading_spaces, bullet.to_string(), body));
        }
    }

    // Ordered list: digits followed by '.' or ')' and whitespace
    let digit_len = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len > 0 && digit_len <= 4 && trimmed.len() > digit_len + 1 {
        let punct = trimmed.as_bytes()[digit_len];
        if (punct == b'.' || punct == b')')
            && matches!(trimmed.as_bytes()[digit_len + 1], b' ' | b'\t')
        {
            let marker = format!("{}. ", &trimmed[..digit_len]);
            let body = trimmed[digit_len + 2..].trim_start();
            return Some((leading_spaces, marker, body));
        }
    }

    None
}



#[derive(Clone, Debug)]
pub struct MarkdownPreviewModalState {
    pub path: String,
    pub source: MarkdownPreviewSource,
    pub raw_content: String,
    pub wrap: bool,
    pub show_link_urls: bool,
    pub show_summary: bool,
    pub focus: MarkdownPreviewFocus,
    pub browse_files: Vec<String>,
    pub selected_file: usize,
    pub files_list_state: ListSelection,
    pub headings: Vec<MarkdownHeading>,
    pub selected_heading: usize,
    pub summary_list_state: ListSelection,
    pub rendered_width: u16,
    pub rendered_wrap: bool,
    pub rendered_show_link_urls: bool,
    pub rendered_lines: Vec<StyledLine>,
    pub rendered_source_lines: Vec<Option<usize>>,
    pub rendered_links: Vec<Vec<MarkdownLinkSpan>>,
    pub pending_link_click: Option<(u16, u16, String)>,
    pub total_source_lines: usize,
    pub scroll_y: u16,
    pub scroll_x: u16,
    pub max_scroll_y: u16,
    pub max_scroll_x: u16,
    pub viewport_height: u16,
    pub prompt: MarkdownPreviewPrompt,
    pub prompt_input: String,
    pub prompt_cursor: usize,
    pub search_query: String,
    pub search_matches: Vec<usize>,
    pub search_match_idx: Option<usize>,
}

impl MarkdownPreviewModalState {
    pub fn new(
        path: String,
        source: MarkdownPreviewSource,
        raw_content: String,
        show_summary: bool,
        wrap: bool,
        show_link_urls: bool,
    ) -> Self {
        Self {
            path,
            source,
            raw_content,
            wrap,
            show_link_urls,
            show_summary,
            focus: if show_summary {
                MarkdownPreviewFocus::Summary
            } else {
                MarkdownPreviewFocus::Content
            },
            browse_files: Vec::new(),
            selected_file: 0,
            files_list_state: ListSelection::default(),
            headings: Vec::new(),
            selected_heading: 0,
            summary_list_state: ListSelection::default(),
            rendered_width: 0,
            rendered_wrap: wrap,
            rendered_show_link_urls: show_link_urls,
            rendered_lines: Vec::new(),
            rendered_source_lines: Vec::new(),
            rendered_links: Vec::new(),
            pending_link_click: None,
            total_source_lines: 0,
            scroll_y: 0,
            scroll_x: 0,
            max_scroll_y: 0,
            max_scroll_x: 0,
            viewport_height: 0,
            prompt: MarkdownPreviewPrompt::None,
            prompt_input: String::new(),
            prompt_cursor: 0,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_match_idx: None,
        }
    }

    pub fn new_browser(
        files: Vec<String>,
        initial_content: String,
        show_summary: bool,
        wrap: bool,
        show_link_urls: bool,
    ) -> Self {
        let initial_path = files.first().cloned().unwrap_or_default();
        let mut state = Self::new(
            initial_path,
            MarkdownPreviewSource::WorkingTree,
            initial_content,
            show_summary,
            wrap,
            show_link_urls,
        );
        state.browse_files = files;
        state.selected_file = 0;
        state.focus = MarkdownPreviewFocus::Files;
        state
    }

    pub fn has_files_pane(&self) -> bool {
        !self.browse_files.is_empty()
    }

    pub fn select_browse_file(&mut self, idx: usize) {
        let Some(path) = self.browse_files.get(idx).cloned() else {
            return;
        };
        self.selected_file = idx;
        if self.path == path && !self.rendered_lines.is_empty() {
            return;
        }
        self.path = path.clone();
        self.source = MarkdownPreviewSource::WorkingTree;
        self.raw_content = fs::read_to_string(&path)
            .unwrap_or_else(|err| format!("*Cannot read `{path}`: {err}*"));
        self.rendered_width = 0;
        self.rendered_lines.clear();
        self.rendered_source_lines.clear();
        self.rendered_links.clear();
        self.pending_link_click = None;
        self.total_source_lines = 0;
        self.headings.clear();
        self.selected_heading = 0;
        self.summary_list_state = ListSelection::default();
        self.scroll_y = 0;
        self.scroll_x = 0;
        self.max_scroll_y = 0;
        self.max_scroll_x = 0;
        self.search_matches.clear();
        self.search_match_idx = None;
    }

    pub fn cycle_focus(&mut self, forward: bool) {
        let mut panes = Vec::with_capacity(3);
        if self.has_files_pane() {
            panes.push(MarkdownPreviewFocus::Files);
        }
        if self.show_summary {
            panes.push(MarkdownPreviewFocus::Summary);
        }
        panes.push(MarkdownPreviewFocus::Content);
        if panes.len() <= 1 {
            self.focus = panes[0];
            return;
        }
        let pos = panes.iter().position(|&p| p == self.focus).unwrap_or(0);
        let next = if forward {
            (pos + 1) % panes.len()
        } else if pos == 0 {
            panes.len() - 1
        } else {
            pos - 1
        };
        self.focus = panes[next];
    }

    pub fn goto_line(&mut self, line_num_1based: usize) {
        let total_src = self.total_source_lines.max(1);
        let target_src = line_num_1based.clamp(1, total_src);
        let target_rendered = self
            .rendered_source_lines
            .iter()
            .enumerate()
            .find_map(|(r_idx, src)| src.filter(|&s| s >= target_src).map(|_| r_idx))
            .unwrap_or_else(|| self.rendered_lines.len().saturating_sub(1));
        self.scroll_y = u16::try_from(target_rendered)
            .unwrap_or(u16::MAX)
            .min(self.max_scroll_y);
        self.sync_selected_heading_to_scroll();
    }

    pub fn current_source_line(&self, body_h: u16) -> usize {
        let total_src = self.total_source_lines.max(1);
        if self.rendered_source_lines.is_empty() {
            return 1;
        }
        if self.scroll_y >= self.max_scroll_y {
            return total_src;
        }
        let end_idx =
            (self.scroll_y as usize + body_h as usize).min(self.rendered_source_lines.len());
        for idx in (0..end_idx).rev() {
            if let Some(src) = self.rendered_source_lines[idx] {
                return src.min(total_src);
            }
        }
        1
    }

    pub fn link_at(&self, row: usize, col: usize) -> Option<&str> {
        self.rendered_links.get(row)?.iter().find_map(|link| {
            (col >= link.start_col && col < link.end_col).then_some(link.url.as_str())
        })
    }

    pub fn ensure_rendered(&mut self, width: u16, theme: &Theme) {
        let target_width = width.max(20);
        if self.rendered_width == target_width
            && self.rendered_wrap == self.wrap
            && self.rendered_show_link_urls == self.show_link_urls
            && !self.rendered_lines.is_empty()
        {
            return;
        }
        self.rendered_width = target_width;
        self.rendered_wrap = self.wrap;
        self.rendered_show_link_urls = self.show_link_urls;
        self.total_source_lines = self.raw_content.lines().count().max(1);
        let (lines, source_lines, links, headings) = render_markdown_full(
            &self.raw_content,
            target_width as usize,
            self.wrap,
            self.show_link_urls,
            theme,
        );
        self.rendered_lines = lines;
        self.rendered_source_lines = source_lines;
        self.rendered_links = links;
        self.headings = headings;
        if self.headings.is_empty() {
            self.selected_heading = 0;
        } else {
            self.selected_heading = self.selected_heading.min(self.headings.len() - 1);
        }
        self.recompute_search_matches();
    }

    pub fn sync_selected_heading_to_scroll(&mut self) {
        if self.headings.is_empty() {
            self.selected_heading = 0;
            return;
        }
        let anchor = if self.max_scroll_y == 0 {
            self.scroll_y as usize
        } else {
            let sy = self.scroll_y as usize;
            let max_sy = self.max_scroll_y as usize;
            let span = self.viewport_height.saturating_sub(1) as usize;
            sy + (span * sy) / max_sy
        };
        let mut active = 0usize;
        for (idx, h) in self.headings.iter().enumerate() {
            if h.line_index <= anchor {
                active = idx;
            } else {
                break;
            }
        }
        self.selected_heading = active;
    }

    pub fn jump_to_heading(&mut self, heading_idx: usize) {
        if let Some(h) = self.headings.get(heading_idx) {
            self.selected_heading = heading_idx;
            self.scroll_y = u16::try_from(h.line_index)
                .unwrap_or(u16::MAX)
                .min(self.max_scroll_y);
        }
    }

    pub fn recompute_search_matches(&mut self) {
        self.search_matches.clear();
        if self.search_query.is_empty() {
            self.search_match_idx = None;
            return;
        }
        let needle = self.search_query.to_lowercase();
        for (idx, line) in self.rendered_lines.iter().enumerate() {
            let plain: String = line.spans.iter().map(|s| s.text.as_str()).collect();
            if plain.to_lowercase().contains(&needle) {
                self.search_matches.push(idx);
            }
        }
        if self.search_matches.is_empty() {
            self.search_match_idx = None;
        } else if let Some(cur) = self.search_match_idx {
            self.search_match_idx = Some(cur.min(self.search_matches.len() - 1));
        }
    }

    pub fn jump_to_match(&mut self, match_idx: usize) {
        if let Some(&line_idx) = self.search_matches.get(match_idx) {
            self.search_match_idx = Some(match_idx);
            let vh = self.viewport_height.max(1) as usize;
            let target = line_idx.saturating_sub(vh / 3);
            self.scroll_y = u16::try_from(target)
                .unwrap_or(u16::MAX)
                .min(self.max_scroll_y);
        }
    }

    pub fn find_next(&mut self, advance: bool) -> Option<(usize, usize)> {
        if self.search_query.is_empty() {
            return None;
        }
        if self.search_matches.is_empty() {
            self.recompute_search_matches();
        }
        let total = self.search_matches.len();
        if total == 0 {
            self.search_match_idx = None;
            return None;
        }
        let next_idx = if advance {
            match self.search_match_idx {
                Some(cur) => (cur + 1) % total,
                None => self
                    .search_matches
                    .iter()
                    .position(|&l| l >= self.scroll_y as usize)
                    .unwrap_or(0),
            }
        } else {
            self.search_matches
                .iter()
                .position(|&l| l >= self.scroll_y as usize)
                .unwrap_or(0)
        };
        self.jump_to_match(next_idx);
        Some((next_idx + 1, total))
    }

    pub fn is_editable(&self) -> bool {
        self.source == MarkdownPreviewSource::WorkingTree
    }
}

pub fn highlight_markdown_line(
    line: &StyledLine,
    query: &str,
    is_active_line: bool,
    theme: &Theme,
) -> StyledLine {
    if query.is_empty() {
        return line.clone();
    }
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    let qlen = query_chars.len();
    if qlen == 0 {
        return line.clone();
    }

    let mut styled_chars: Vec<(char, TextStyle)> = Vec::new();
    for span in &line.spans {
        for ch in span.text.chars() {
            styled_chars.push((ch, span.style));
        }
    }
    let lower_chars: Vec<char> = styled_chars
        .iter()
        .flat_map(|(ch, _)| ch.to_lowercase())
        .collect();
    if lower_chars.len() != styled_chars.len() {
        return line.clone();
    }

    let mut is_match = vec![false; styled_chars.len()];
    if styled_chars.len() >= qlen {
        let mut i = 0;
        while i + qlen <= styled_chars.len() {
            if lower_chars[i..i + qlen] == query_chars[..] {
                for m in &mut is_match[i..i + qlen] {
                    *m = true;
                }
                i += qlen;
            } else {
                i += 1;
            }
        }
    }
    if !is_match.iter().any(|&b| b) {
        return line.clone();
    }

    let match_style = if is_active_line {
        TextStyle::new()
            .fg(theme.accent_color)
            .add_modifier(TextModifier::REVERSED | TextModifier::BOLD)
    } else {
        TextStyle::new()
            .fg(theme.palette_color)
            .add_modifier(TextModifier::REVERSED)
    };

    let mut out_spans: Vec<StyledSpan> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_style: Option<TextStyle> = None;
    for ((ch, orig_style), matched) in styled_chars.into_iter().zip(is_match) {
        let style = if matched { match_style } else { orig_style };
        if cur_style == Some(style) {
            cur_text.push(ch);
        } else {
            if !cur_text.is_empty() {
                out_spans.push(StyledSpan::styled(
                    std::mem::take(&mut cur_text),
                    cur_style.unwrap_or_default(),
                ));
            }
            cur_text.push(ch);
            cur_style = Some(style);
        }
    }
    if !cur_text.is_empty() {
        out_spans.push(StyledSpan::styled(cur_text, cur_style.unwrap_or_default()));
    }
    StyledLine::from_spans(out_spans)
}

pub fn md_span_width(text: &str) -> usize {
    crate::domain::style::str_display_width(text)
}

pub fn md_spans_width(spans: &[StyledSpan]) -> usize {
    spans.iter().map(StyledSpan::width).sum()
}

pub fn md_push_link_span(
    line_links: &mut Vec<MarkdownLinkSpan>,
    start_col: usize,
    end_col: usize,
    url: &str,
) {
    if end_col <= start_col || url.is_empty() {
        return;
    }
    if let Some(last) = line_links.last_mut()
        && last.url == url
        && last.end_col == start_col
    {
        last.end_col = end_col;
        return;
    }
    line_links.push(MarkdownLinkSpan {
        start_col,
        end_col,
        url: url.to_string(),
    });
}

pub fn md_inline_spans_width(spans: &[(StyledSpan, Option<String>)]) -> usize {
    spans.iter().map(|(s, _)| s.width()).sum()
}

pub fn md_parse_inline(
    text: &str,
    base_style: TextStyle,
    show_link_urls: bool,
    theme: &Theme,
) -> Vec<(StyledSpan, Option<String>)> {
    let cleaned = md_strip_simple_html_tags(text);
    let mut spans: Vec<(StyledSpan, Option<String>)> = Vec::new();
    let mut buf = String::new();
    let bytes = cleaned.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let flush = |buf: &mut String, spans: &mut Vec<(StyledSpan, Option<String>)>| {
        if !buf.is_empty() {
            spans.push((StyledSpan::styled(std::mem::take(buf), base_style), None));
        }
    };

    while i < len {
        // Backslash escape
        if bytes[i] == b'\\' && i + 1 < len {
            let next = cleaned[i + 1..].chars().next().unwrap();
            if matches!(
                next,
                '\\' | '`'
                    | '*'
                    | '_'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '('
                    | ')'
                    | '#'
                    | '+'
                    | '-'
                    | '.'
                    | '!'
                    | '|'
                    | '~'
            ) {
                buf.push(next);
                i += 1 + next.len_utf8();
                continue;
            }
        }

        // Inline code (`...` or ``...``)
        if bytes[i] == b'`' {
            let tick_count = cleaned[i..].bytes().take_while(|&b| b == b'`').count();
            let delim = &cleaned[i..i + tick_count];
            if let Some(rel_end) = cleaned[i + tick_count..].find(delim) {
                flush(&mut buf, &mut spans);
                let code = cleaned[i + tick_count..i + tick_count + rel_end].trim();
                let code_style = TextStyle::new()
                    .fg(theme.palette_color)
                    .add_modifier(TextModifier::BOLD);
                spans.push((StyledSpan::styled(code.to_string(), code_style), None));
                i += tick_count + rel_end + tick_count;
                continue;
            }
        }

        // Image ![alt](url)
        if bytes[i] == b'!'
            && i + 1 < len
            && bytes[i + 1] == b'['
            && let Some(close_bracket) = cleaned[i + 2..].find(']')
        {
            let after_bracket = i + 2 + close_bracket + 1;
            if after_bracket < len
                && bytes[after_bracket] == b'('
                && let Some(close_paren) = cleaned[after_bracket + 1..].find(')')
            {
                flush(&mut buf, &mut spans);
                let alt = cleaned[i + 2..i + 2 + close_bracket].trim();
                let img_url = cleaned[after_bracket + 1..after_bracket + 1 + close_paren].trim();
                let label = if show_link_urls && !img_url.is_empty() {
                    format!("[img: {img_url}]")
                } else if alt.is_empty() {
                    "[img]".to_string()
                } else {
                    format!("[img: {alt}]")
                };
                let link_target = (!img_url.is_empty()).then(|| img_url.to_string());
                spans.push((
                    StyledSpan::styled(
                        label,
                        TextStyle::new()
                            .fg(theme.muted_color)
                            .add_modifier(TextModifier::ITALIC),
                    ),
                    link_target,
                ));
                i = after_bracket + 1 + close_paren + 1;
                continue;
            }
        }

        // Link [label](url) — also handles badge links [![alt](img)](url)
        if bytes[i] == b'[' {
            // Find matching ']' allowing nested [...] (for badge images)
            let mut depth = 0usize;
            let mut close_bracket = None;
            for (offset, ch) in cleaned[i..].char_indices() {
                match ch {
                    '[' => depth += 1,
                    ']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            close_bracket = Some(i + offset);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(cb) = close_bracket {
                let after_bracket = cb + 1;
                if after_bracket < len
                    && bytes[after_bracket] == b'('
                    && let Some(close_paren) = cleaned[after_bracket + 1..].find(')')
                {
                    flush(&mut buf, &mut spans);
                    let label_raw = &cleaned[i + 1..cb];
                    let url = cleaned[after_bracket + 1..after_bracket + 1 + close_paren].trim();
                    let link_style = TextStyle::new()
                        .fg(theme.palette_color)
                        .add_modifier(TextModifier::UNDERLINED);
                    let link_target = (!url.is_empty()).then(|| url.to_string());
                    if show_link_urls && !url.is_empty() {
                        spans.push((StyledSpan::styled(url.to_string(), link_style), link_target));
                    } else if label_raw.starts_with("![") {
                        let inner_spans =
                            md_parse_inline(label_raw, base_style, show_link_urls, theme);
                        for (sp, _) in inner_spans {
                            spans.push((sp, link_target.clone()));
                        }
                    } else {
                        let inner_spans =
                            md_parse_inline(label_raw, link_style, show_link_urls, theme);
                        for (sp, _) in inner_spans {
                            spans.push((sp, link_target.clone()));
                        }
                    }
                    i = after_bracket + 1 + close_paren + 1;
                    continue;
                }
            }
        }

        // Bold + Italic (***text*** or ___text___)
        if (cleaned[i..].starts_with("***") || cleaned[i..].starts_with("___")) && i + 3 < len {
            let delim = &cleaned[i..i + 3];
            if let Some(rel_end) = cleaned[i + 3..].find(delim)
                && rel_end > 0
            {
                flush(&mut buf, &mut spans);
                let inner = &cleaned[i + 3..i + 3 + rel_end];
                let style = base_style.add_modifier(TextModifier::BOLD | TextModifier::ITALIC);
                spans.extend(md_parse_inline(inner, style, show_link_urls, theme));
                i += 3 + rel_end + 3;
                continue;
            }
        }

        // Bold (**text** or __text__)
        if (cleaned[i..].starts_with("**") || cleaned[i..].starts_with("__")) && i + 2 < len {
            let delim = &cleaned[i..i + 2];
            if let Some(rel_end) = cleaned[i + 2..].find(delim)
                && rel_end > 0
            {
                flush(&mut buf, &mut spans);
                let inner = &cleaned[i + 2..i + 2 + rel_end];
                let style = base_style.add_modifier(TextModifier::BOLD);
                spans.extend(md_parse_inline(inner, style, show_link_urls, theme));
                i += 2 + rel_end + 2;
                continue;
            }
        }

        // Strikethrough (~~text~~)
        if cleaned[i..].starts_with("~~")
            && i + 2 < len
            && let Some(rel_end) = cleaned[i + 2..].find("~~")
            && rel_end > 0
        {
            flush(&mut buf, &mut spans);
            let inner = &cleaned[i + 2..i + 2 + rel_end];
            let style = TextStyle::new()
                .fg(theme.muted_color)
                .add_modifier(TextModifier::CROSSED_OUT);
            spans.extend(md_parse_inline(inner, style, show_link_urls, theme));
            i += 2 + rel_end + 2;
            continue;
        }

        // Italic (*text* or _text_)
        if (bytes[i] == b'*' || bytes[i] == b'_') && i + 1 < len {
            let delim_byte = bytes[i];
            let prev_is_word = i > 0
                && cleaned[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());
            let next_is_space = cleaned[i + 1..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace);
            if !(delim_byte == b'_' && prev_is_word) && !next_is_space {
                let delim_char = delim_byte as char;
                if let Some(rel_end) = cleaned[i + 1..].find(delim_char)
                    && rel_end > 0
                {
                    let before_end = &cleaned[i + 1..i + 1 + rel_end];
                    let after_pos = i + 1 + rel_end + 1;
                    let after_is_word = delim_byte == b'_'
                        && cleaned[after_pos..]
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_alphanumeric());
                    if !before_end.ends_with(char::is_whitespace) && !after_is_word {
                        flush(&mut buf, &mut spans);
                        let style = base_style.add_modifier(TextModifier::ITALIC);
                        spans.extend(md_parse_inline(before_end, style, show_link_urls, theme));
                        i = after_pos;
                        continue;
                    }
                }
            }
        }

        let ch = cleaned[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &mut spans);
    spans
}

pub fn md_wrap_styled_spans(
    first_prefix: Vec<StyledSpan>,
    cont_prefix: Vec<StyledSpan>,
    spans: Vec<(StyledSpan, Option<String>)>,
    max_width: usize,
) -> (Vec<StyledLine>, Vec<Vec<MarkdownLinkSpan>>) {
    let max_width = max_width.max(1);
    let first_prefix_w = md_spans_width(&first_prefix);
    let cont_prefix_w = md_spans_width(&cont_prefix);

    // Split spans into whitespace and non-whitespace tokens preserving style and link URL.
    let mut tokens: Vec<(String, TextStyle, bool, Option<String>)> = Vec::new();
    for (span, url) in spans {
        let style = span.style;
        let text = span.text;
        let mut cur = String::new();
        let mut cur_ws: Option<bool> = None;
        for ch in text.chars() {
            let is_ws = ch.is_whitespace();
            if cur_ws == Some(is_ws) {
                cur.push(ch);
            } else {
                if !cur.is_empty() {
                    tokens.push((
                        std::mem::take(&mut cur),
                        style,
                        cur_ws.unwrap_or(false),
                        url.clone(),
                    ));
                }
                cur.push(ch);
                cur_ws = Some(is_ws);
            }
        }
        if !cur.is_empty() {
            tokens.push((cur, style, cur_ws.unwrap_or(false), url));
        }
    }

    if tokens.is_empty() {
        return (vec![StyledLine::from_spans(first_prefix)], vec![Vec::new()]);
    }

    let mut lines: Vec<StyledLine> = Vec::new();
    let mut all_links: Vec<Vec<MarkdownLinkSpan>> = Vec::new();
    let mut current: Vec<StyledSpan> = first_prefix;
    let mut cur_links: Vec<MarkdownLinkSpan> = Vec::new();
    let mut cur_w = first_prefix_w;
    let mut line_has_content = false;

    for (tok, style, is_ws, url) in tokens {
        let tok_w = md_span_width(&tok);
        if is_ws {
            if !line_has_content {
                continue;
            }
            if cur_w + tok_w <= max_width {
                if let Some(ref u) = url {
                    md_push_link_span(&mut cur_links, cur_w, cur_w + tok_w, u);
                }
                current.push(StyledSpan::styled(tok, style));
                cur_w += tok_w;
            }
            continue;
        }

        if line_has_content && cur_w + tok_w > max_width {
            lines.push(StyledLine::from_spans(current));
            all_links.push(std::mem::take(&mut cur_links));
            current = cont_prefix.clone();
            cur_w = cont_prefix_w;
            line_has_content = false;
        }

        let avail = max_width.saturating_sub(cur_w).max(1);
        if tok_w > avail && !line_has_content && cur_w + tok_w > max_width {
            let mut chunk = String::new();
            let mut chunk_w = 0usize;
            for ch in tok.chars() {
                let cw = md_span_width(&ch.to_string()).max(1);
                let line_avail = max_width.saturating_sub(cur_w).max(1);
                if chunk_w + cw > line_avail && !chunk.is_empty() {
                    if let Some(ref u) = url {
                        md_push_link_span(&mut cur_links, cur_w, cur_w + chunk_w, u);
                    }
                    current.push(StyledSpan::styled(std::mem::take(&mut chunk), style));
                    lines.push(StyledLine::from_spans(current));
                    all_links.push(std::mem::take(&mut cur_links));
                    current = cont_prefix.clone();
                    cur_w = cont_prefix_w;
                    chunk_w = 0;
                }
                chunk.push(ch);
                chunk_w += cw;
            }
            if !chunk.is_empty() {
                if let Some(ref u) = url {
                    md_push_link_span(&mut cur_links, cur_w, cur_w + chunk_w, u);
                }
                cur_w += chunk_w;
                current.push(StyledSpan::styled(chunk, style));
                line_has_content = true;
            }
        } else {
            if let Some(ref u) = url {
                md_push_link_span(&mut cur_links, cur_w, cur_w + tok_w, u);
            }
            current.push(StyledSpan::styled(tok, style));
            cur_w += tok_w;
            line_has_content = true;
        }
    }

    if line_has_content || lines.is_empty() {
        lines.push(StyledLine::from_spans(current));
        all_links.push(cur_links);
    }
    (lines, all_links)
}

pub type MdRenderedCell = Vec<(StyledSpan, Option<String>)>;

#[allow(clippy::too_many_arguments)]
pub fn md_render_table_with_source(
    header: &[String],
    header_src_line: usize,
    aligns: &[MdTableAlign],
    rows: &[(usize, Vec<String>)],
    max_width: usize,
    wrap: bool,
    show_link_urls: bool,
    theme: &Theme,
) -> (
    Vec<StyledLine>,
    Vec<Option<usize>>,
    Vec<Vec<MarkdownLinkSpan>>,
) {
    let col_count = header
        .len()
        .max(aligns.len())
        .max(rows.iter().map(|(_, r)| r.len()).max().unwrap_or(0));
    if col_count == 0 {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    let header_style = TextStyle::new()
        .fg(theme.accent_color)
        .add_modifier(TextModifier::BOLD);
    let cell_style = TextStyle::new().fg(theme.fg_color);
    let border_style = TextStyle::new().fg(theme.divider_color);

    let parse_row = |cells: &[String], style: TextStyle| -> Vec<MdRenderedCell> {
        (0..col_count)
            .map(|c| {
                let raw = cells.get(c).map(String::as_str).unwrap_or("");
                md_parse_inline(raw, style, show_link_urls, theme)
            })
            .collect()
    };

    let header_spans = parse_row(header, header_style);
    let body_spans: Vec<(usize, Vec<MdRenderedCell>)> = rows
        .iter()
        .map(|(src_line, r)| (*src_line, parse_row(r, cell_style)))
        .collect();

    let mut natural_widths = vec![3usize; col_count];
    for (c, spans) in header_spans.iter().enumerate() {
        natural_widths[c] = natural_widths[c].max(md_inline_spans_width(spans));
    }
    for (_, row) in &body_spans {
        for (c, spans) in row.iter().enumerate() {
            natural_widths[c] = natural_widths[c].max(md_inline_spans_width(spans));
        }
    }

    let overhead = 1 + col_count * 3;
    let col_widths = if wrap {
        let avail = max_width.saturating_sub(overhead).max(col_count * 3);
        md_compute_table_col_widths(&natural_widths, avail)
    } else {
        natural_widths
    };

    let make_border = |left: &str, mid: &str, right: &str| -> StyledLine {
        let mut s = String::new();
        s.push_str(left);
        for (c, &w) in col_widths.iter().enumerate() {
            s.push_str(&"─".repeat(w + 2));
            if c + 1 < col_count {
                s.push_str(mid);
            }
        }
        s.push_str(right);
        StyledLine::styled(s, border_style)
    };

    let wrap_row = |cells: Vec<Vec<(StyledSpan, Option<String>)>>| -> (Vec<StyledLine>, Vec<Vec<MarkdownLinkSpan>>) {
        let wrapped_cols: Vec<(Vec<StyledLine>, Vec<Vec<MarkdownLinkSpan>>)> = cells
            .into_iter()
            .enumerate()
            .map(|(c, cell_spans)| {
                md_wrap_styled_spans(Vec::new(), Vec::new(), cell_spans, col_widths[c])
            })
            .collect();
        let row_h = wrapped_cols
            .iter()
            .map(|(ls, _)| ls.len())
            .max()
            .unwrap_or(1)
            .max(1);
        let mut lines = Vec::with_capacity(row_h);
        let mut row_links = Vec::with_capacity(row_h);
        for line_idx in 0..row_h {
            let mut spans: Vec<StyledSpan> = Vec::new();
            let mut line_links: Vec<MarkdownLinkSpan> = Vec::new();
            spans.push(StyledSpan::styled("│", border_style));
            let mut col_x = 1usize;
            for (c, (col_lines, col_link_rows)) in wrapped_cols.iter().enumerate() {
                let (cell_spans, w) = if let Some(l) = col_lines.get(line_idx) {
                    (l.spans.clone(), l.width())
                } else {
                    (Vec::new(), 0)
                };
                let pad = col_widths[c].saturating_sub(w);
                let align = aligns.get(c).copied().unwrap_or(MdTableAlign::Left);
                let (left_pad, right_pad) = match align {
                    MdTableAlign::Left => (1, pad + 1),
                    MdTableAlign::Right => (pad + 1, 1),
                    MdTableAlign::Center => {
                        let l = pad / 2;
                        (l + 1, pad - l + 1)
                    }
                };
                let cell_content_x = col_x + left_pad;
                if let Some(cell_links) = col_link_rows.get(line_idx) {
                    for lk in cell_links {
                        md_push_link_span(
                            &mut line_links,
                            cell_content_x + lk.start_col,
                            cell_content_x + lk.end_col,
                            &lk.url,
                        );
                    }
                }
                spans.push(StyledSpan::raw(" ".repeat(left_pad)));
                spans.extend(cell_spans);
                spans.push(StyledSpan::raw(" ".repeat(right_pad)));
                spans.push(StyledSpan::styled("│", border_style));
                col_x += left_pad + w + right_pad + 1;
            }
            lines.push(StyledLine::from_spans(spans));
            row_links.push(line_links);
        }
        (lines, row_links)
    };

    let mut out = Vec::new();
    let mut src_lines = Vec::new();
    let mut links = Vec::new();
    let push_row = |out: &mut Vec<StyledLine>,
                    src_lines: &mut Vec<Option<usize>>,
                    links: &mut Vec<Vec<MarkdownLinkSpan>>,
                    row_lines: Vec<StyledLine>,
                    row_links: Vec<Vec<MarkdownLinkSpan>>,
                    src_line: usize| {
        for (idx, (l, lks)) in row_lines.into_iter().zip(row_links).enumerate() {
            out.push(l);
            src_lines.push(if idx == 0 { Some(src_line) } else { None });
            links.push(lks);
        }
    };

    out.push(make_border("┌", "┬", "┐"));
    src_lines.push(None);
    links.push(Vec::new());
    let (h_lines, h_links) = wrap_row(header_spans);
    push_row(
        &mut out,
        &mut src_lines,
        &mut links,
        h_lines,
        h_links,
        header_src_line,
    );
    out.push(make_border("├", "┼", "┤"));
    src_lines.push(None);
    links.push(Vec::new());
    let rendered_rows: Vec<(usize, Vec<StyledLine>, Vec<Vec<MarkdownLinkSpan>>)> = body_spans
        .into_iter()
        .map(|(src_line, cells)| {
            let (rl, rlk) = wrap_row(cells);
            (src_line, rl, rlk)
        })
        .collect();
    let has_multiline = rendered_rows.iter().any(|(_, r, _)| r.len() > 1);
    let row_count = rendered_rows.len();
    for (idx, (src_line, row_lines, row_links)) in rendered_rows.into_iter().enumerate() {
        push_row(
            &mut out,
            &mut src_lines,
            &mut links,
            row_lines,
            row_links,
            src_line,
        );
        if has_multiline && idx + 1 < row_count {
            out.push(make_border("├", "┼", "┤"));
            src_lines.push(None);
            links.push(Vec::new());
        }
    }
    out.push(make_border("└", "┴", "┘"));
    src_lines.push(None);
    links.push(Vec::new());
    (out, src_lines, links)
}

pub fn md_format_spans(
    first_prefix: Vec<StyledSpan>,
    cont_prefix: Vec<StyledSpan>,
    spans: Vec<(StyledSpan, Option<String>)>,
    max_width: usize,
    wrap: bool,
) -> (Vec<StyledLine>, Vec<Vec<MarkdownLinkSpan>>) {
    if wrap {
        md_wrap_styled_spans(first_prefix, cont_prefix, spans, max_width)
    } else {
        let mut cur_w = md_spans_width(&first_prefix);
        let mut combined = first_prefix;
        let mut line_links = Vec::new();
        for (sp, url) in spans {
            let w = sp.width();
            if let Some(ref u) = url {
                md_push_link_span(&mut line_links, cur_w, cur_w + w, u);
            }
            combined.push(sp);
            cur_w += w;
        }
        (vec![StyledLine::from_spans(combined)], vec![line_links])
    }
}

pub fn md_highlight_code_line(line: &str, lang: &str, theme: &Theme) -> Vec<StyledSpan> {
    let lang_lower = lang.to_ascii_lowercase();
    let is_json_like = matches!(
        lang_lower.as_str(),
        "json" | "jsonc" | "yaml" | "yml" | "toml"
    );
    let hash_comments = matches!(
        lang_lower.as_str(),
        "" | "sh"
            | "bash"
            | "zsh"
            | "shell"
            | "py"
            | "python"
            | "rb"
            | "ruby"
            | "yaml"
            | "yml"
            | "toml"
            | "dockerfile"
            | "makefile"
            | "ini"
            | "conf"
    );
    let slash_comments = !matches!(
        lang_lower.as_str(),
        "sh" | "bash" | "zsh" | "shell" | "py" | "python" | "yaml" | "yml" | "toml"
    );
    let dash_comments = matches!(lang_lower.as_str(), "sql" | "lua" | "haskell" | "hs");

    let base_style = TextStyle::new().fg(theme.fg_color);
    let comment_style = TextStyle::new()
        .fg(theme.muted_color)
        .add_modifier(TextModifier::ITALIC);
    let string_style = TextStyle::new().fg(theme.diff_add_color);
    let key_style = TextStyle::new()
        .fg(theme.palette_color)
        .add_modifier(TextModifier::BOLD);
    let keyword_style = TextStyle::new()
        .fg(theme.palette_color)
        .add_modifier(TextModifier::BOLD);
    let literal_style = TextStyle::new().fg(theme.accent_color);
    let bool_style = TextStyle::new()
        .fg(theme.accent_color)
        .add_modifier(TextModifier::BOLD);

    let mut spans: Vec<StyledSpan> = Vec::new();
    let mut buf = String::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let flush = |buf: &mut String, spans: &mut Vec<StyledSpan>| {
        if !buf.is_empty() {
            spans.push(StyledSpan::styled(std::mem::take(buf), base_style));
        }
    };

    while i < len {
        // Line comments
        if (slash_comments && line[i..].starts_with("//"))
            || (dash_comments && line[i..].starts_with("--"))
            || (hash_comments && bytes[i] == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()))
        {
            flush(&mut buf, &mut spans);
            spans.push(StyledSpan::styled(line[i..].to_string(), comment_style));
            return spans;
        }

        // Quoted strings ("..." or '...')
        if bytes[i] == b'"' || (bytes[i] == b'\'' && !matches!(lang_lower.as_str(), "rs" | "rust"))
        {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            flush(&mut buf, &mut spans);
            let after_ws = line[i..].trim_start();
            let style = if is_json_like && quote == b'"' && after_ws.starts_with(':') {
                key_style
            } else {
                string_style
            };
            spans.push(StyledSpan::styled(line[start..i].to_string(), style));
            continue;
        }

        // Standalone numbers
        if bytes[i].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i;
            while i < len
                && (bytes[i].is_ascii_hexdigit() || matches!(bytes[i], b'.' | b'_' | b'x' | b'X'))
            {
                i += 1;
            }
            flush(&mut buf, &mut spans);
            spans.push(StyledSpan::styled(line[start..i].to_string(), literal_style));
            continue;
        }

        // Identifiers / keywords / booleans
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let style = if matches!(
                word,
                "true"
                    | "false"
                    | "null"
                    | "None"
                    | "Some"
                    | "Ok"
                    | "Err"
                    | "nil"
                    | "undefined"
                    | "True"
                    | "False"
            ) {
                Some(bool_style)
            } else if matches!(
                word,
                "fn" | "let"
                    | "mut"
                    | "pub"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "trait"
                    | "for"
                    | "while"
                    | "loop"
                    | "if"
                    | "else"
                    | "match"
                    | "return"
                    | "use"
                    | "mod"
                    | "const"
                    | "static"
                    | "async"
                    | "await"
                    | "def"
                    | "class"
                    | "import"
                    | "from"
                    | "export"
                    | "default"
                    | "function"
                    | "var"
                    | "type"
                    | "interface"
                    | "package"
                    | "func"
                    | "go"
                    | "defer"
                    | "try"
                    | "catch"
                    | "throw"
                    | "new"
                    | "in"
                    | "as"
                    | "where"
                    | "self"
                    | "Self"
                    | "sudo"
                    | "echo"
                    | "cd"
                    | "curl"
                    | "git"
                    | "cargo"
                    | "npm"
                    | "npx"
                    | "brew"
            ) {
                Some(keyword_style)
            } else {
                None
            };
            if let Some(st) = style {
                flush(&mut buf, &mut spans);
                spans.push(StyledSpan::styled(word.to_string(), st));
            } else {
                buf.push_str(word);
            }
            continue;
        }

        let ch = line[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &mut spans);
    spans
}

pub fn md_wrap_code_spans(
    spans: Vec<StyledSpan>,
    max_code_w: usize,
    border_style: TextStyle,
    wrap: bool,
) -> Vec<StyledLine> {
    if !wrap || md_spans_width(&spans) <= max_code_w {
        let mut line_spans = vec![StyledSpan::styled("│ ", border_style)];
        line_spans.extend(spans);
        return vec![StyledLine::from_spans(line_spans)];
    }

    let mut out: Vec<StyledLine> = Vec::new();
    let mut cur_line: Vec<StyledSpan> = vec![StyledSpan::styled("│ ", border_style)];
    let mut cur_w = 0usize;

    for span in spans {
        let style = span.style;
        let mut chunk = String::new();
        for ch in span.text.chars() {
            let cw = md_span_width(&ch.to_string()).max(1);
            if cur_w + cw > max_code_w && cur_w > 0 {
                if !chunk.is_empty() {
                    cur_line.push(StyledSpan::styled(std::mem::take(&mut chunk), style));
                }
                out.push(StyledLine::from_spans(cur_line));
                cur_line = vec![StyledSpan::styled("│ ", border_style)];
                cur_w = 0;
            }
            chunk.push(ch);
            cur_w += cw;
        }
        if !chunk.is_empty() {
            cur_line.push(StyledSpan::styled(chunk, style));
        }
    }
    if cur_line.len() > 1 || out.is_empty() {
        out.push(StyledLine::from_spans(cur_line));
    }
    out
}

#[cfg(test)]
pub fn render_markdown_lines(
    content: &str,
    width: usize,
    wrap: bool,
    theme: &Theme,
) -> Vec<StyledLine> {
    render_markdown_with_headings_opts(content, width, wrap, false, theme).0
}

#[cfg(test)]
pub fn render_markdown_with_headings(
    content: &str,
    width: usize,
    wrap: bool,
    theme: &Theme,
) -> (Vec<StyledLine>, Vec<MarkdownHeading>) {
    render_markdown_with_headings_opts(content, width, wrap, false, theme)
}

#[cfg(test)]
pub fn render_markdown_with_headings_opts(
    content: &str,
    width: usize,
    wrap: bool,
    show_link_urls: bool,
    theme: &Theme,
) -> (Vec<StyledLine>, Vec<MarkdownHeading>) {
    let (lines, _, _, headings) = render_markdown_full(content, width, wrap, show_link_urls, theme);
    (lines, headings)
}

pub type RenderedMarkdownFull = (
    Vec<StyledLine>,
    Vec<Option<usize>>,
    Vec<Vec<MarkdownLinkSpan>>,
    Vec<MarkdownHeading>,
);

pub fn render_markdown_full(
    content: &str,
    width: usize,
    wrap: bool,
    show_link_urls: bool,
    theme: &Theme,
) -> RenderedMarkdownFull {
    let width = width.max(20);
    let raw_lines: Vec<&str> = content.lines().collect();
    let mut out: Vec<StyledLine> = Vec::new();
    let mut src_lines: Vec<Option<usize>> = Vec::new();
    let mut all_links: Vec<Vec<MarkdownLinkSpan>> = Vec::new();
    let mut headings: Vec<MarkdownHeading> = Vec::new();
    let mut i = 0usize;

    let push_line = |out: &mut Vec<StyledLine>,
                     src_lines: &mut Vec<Option<usize>>,
                     all_links: &mut Vec<Vec<MarkdownLinkSpan>>,
                     line: StyledLine,
                     src: Option<usize>| {
        out.push(line);
        src_lines.push(src);
        all_links.push(Vec::new());
    };

    let push_wrapped_with_links = |out: &mut Vec<StyledLine>,
                                   src_lines: &mut Vec<Option<usize>>,
                                   all_links: &mut Vec<Vec<MarkdownLinkSpan>>,
                                   lines: Vec<StyledLine>,
                                   line_links: Vec<Vec<MarkdownLinkSpan>>,
                                   src_1based: usize| {
        for (idx, (l, lks)) in lines.into_iter().zip(line_links).enumerate() {
            out.push(l);
            src_lines.push(if idx == 0 { Some(src_1based) } else { None });
            all_links.push(lks);
        }
    };

    // Optional YAML frontmatter at top of file (--- ... ---)
    if raw_lines.first().is_some_and(|l| l.trim() == "---")
        && let Some(end_rel) = raw_lines[1..].iter().position(|l| l.trim() == "---")
    {
        let end_idx = 1 + end_rel;
        let bar_style = TextStyle::new().fg(theme.divider_color);
        let meta_style = TextStyle::new().fg(theme.muted_color);
        push_line(
            &mut out,
            &mut src_lines,
            &mut all_links,
            StyledLine::styled("╭─ frontmatter", bar_style),
            Some(1),
        );
        for (offset, fm_line) in raw_lines[1..end_idx].iter().enumerate() {
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::from_spans(vec![
                    StyledSpan::styled("│ ", bar_style),
                    StyledSpan::styled((*fm_line).to_string(), meta_style),
                ]),
                Some(offset + 2),
            );
        }
        push_line(
            &mut out,
            &mut src_lines,
            &mut all_links,
            StyledLine::styled("╰─", bar_style),
            None,
        );
        push_line(
            &mut out,
            &mut src_lines,
            &mut all_links,
            StyledLine::raw(""),
            None,
        );
        i = end_idx + 1;
    }

    let push_blank_if_needed =
        |out: &mut Vec<StyledLine>,
         src_lines: &mut Vec<Option<usize>>,
         all_links: &mut Vec<Vec<MarkdownLinkSpan>>| {
            if let Some(last) = out.last()
                && last.width() > 0
            {
                out.push(StyledLine::raw(""));
                src_lines.push(None);
                all_links.push(Vec::new());
            }
        };

    while i < raw_lines.len() {
        let line = raw_lines[i];
        let trimmed = line.trim();

        // Blank line
        if trimmed.is_empty() {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            i += 1;
            continue;
        }

        // Skip standalone HTML comments <!-- ... -->
        if trimmed.starts_with("<!--") {
            if trimmed.contains("-->") {
                i += 1;
                continue;
            }
            i += 1;
            while i < raw_lines.len() && !raw_lines[i].contains("-->") {
                i += 1;
            }
            if i < raw_lines.len() {
                i += 1;
            }
            continue;
        }

        // Fenced code block (``` or ~~~)
        if let Some((fence_char, fence_len, info)) = md_parse_fence(trimmed) {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            let fence_src_line = i + 1;
            let lang = info.split_whitespace().next().unwrap_or("");
            let border_style = TextStyle::new().fg(theme.divider_color);

            i += 1;
            let mut raw_code_lines: Vec<(usize, String)> = Vec::new();
            while i < raw_lines.len()
                && !md_is_fence_close(raw_lines[i].trim(), fence_char, fence_len)
            {
                raw_code_lines.push((i + 1, raw_lines[i].replace('\t', "    ")));
                i += 1;
            }
            if i < raw_lines.len() {
                i += 1;
            }

            let max_code_w = width.saturating_sub(2).max(1);
            let mut body_lines: Vec<StyledLine> = Vec::new();
            let mut body_src_lines: Vec<Option<usize>> = Vec::new();
            let mut body_links: Vec<Vec<MarkdownLinkSpan>> = Vec::new();
            for (code_src_line, code_line) in raw_code_lines {
                let highlighted = md_highlight_code_line(&code_line, lang, theme);
                let wrapped = md_wrap_code_spans(highlighted, max_code_w, border_style, wrap);
                let empty_links = vec![Vec::new(); wrapped.len()];
                push_wrapped_with_links(
                    &mut body_lines,
                    &mut body_src_lines,
                    &mut body_links,
                    wrapped,
                    empty_links,
                    code_src_line,
                );
            }

            let header_prefix_w = if lang.is_empty() {
                2
            } else {
                2 + md_span_width(lang) + 2
            };
            let content_max_w = body_lines.iter().map(StyledLine::width).max().unwrap_or(0);
            let box_w = content_max_w.max(header_prefix_w + 2).min(width);

            let mut top_spans = vec![StyledSpan::styled("╭─", border_style)];
            if !lang.is_empty() {
                top_spans.push(StyledSpan::styled(
                    format!(" {lang} "),
                    TextStyle::new()
                        .fg(theme.palette_color)
                        .add_modifier(TextModifier::BOLD),
                ));
            }
            let top_fill = box_w.saturating_sub(header_prefix_w);
            if top_fill > 0 {
                top_spans.push(StyledSpan::styled("─".repeat(top_fill), border_style));
            }
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::from_spans(top_spans),
                Some(fence_src_line),
            );
            out.extend(body_lines);
            src_lines.extend(body_src_lines);
            all_links.extend(body_links);
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::styled(
                    format!("╰{}", "─".repeat(box_w.saturating_sub(1))),
                    border_style,
                ),
                None,
            );
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
            continue;
        }

        // ATX Heading (# .. ######)
        if let Some((level, title)) = md_parse_atx_heading(trimmed) {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            let heading_src_line = i + 1;
            let heading_style = match level {
                1 => TextStyle::new()
                    .fg(theme.accent_color)
                    .add_modifier(TextModifier::BOLD),
                2 => TextStyle::new()
                    .fg(theme.palette_color)
                    .add_modifier(TextModifier::BOLD),
                3 => TextStyle::new()
                    .fg(theme.accent_color)
                    .add_modifier(TextModifier::BOLD),
                4 => TextStyle::new()
                    .fg(theme.fg_color)
                    .add_modifier(TextModifier::BOLD | TextModifier::UNDERLINED),
                _ => TextStyle::new()
                    .fg(theme.muted_color)
                    .add_modifier(TextModifier::BOLD),
            };
            let prefix = match level {
                3 => vec![StyledSpan::styled(
                    "▸ ",
                    TextStyle::new()
                        .fg(theme.accent_color)
                        .add_modifier(TextModifier::BOLD),
                )],
                _ => Vec::new(),
            };
            let cont = if prefix.is_empty() {
                Vec::new()
            } else {
                vec![StyledSpan::raw("  ")]
            };
            let spans = md_parse_inline(title, heading_style, show_link_urls, theme);
            let plain_title: String = spans.iter().map(|(s, _)| s.text.as_str()).collect();
            let heading_line_index = out.len();
            if !plain_title.trim().is_empty() {
                headings.push(MarkdownHeading {
                    level,
                    title: plain_title.trim().to_string(),
                    line_index: heading_line_index,
                });
            }
            let (heading_lines, heading_links) = md_format_spans(prefix, cont, spans, width, wrap);
            let rule_w = heading_lines
                .iter()
                .map(StyledLine::width)
                .max()
                .unwrap_or(0)
                .min(width);
            push_wrapped_with_links(
                &mut out,
                &mut src_lines,
                &mut all_links,
                heading_lines,
                heading_links,
                heading_src_line,
            );
            if level == 1 && rule_w > 0 {
                push_line(
                    &mut out,
                    &mut src_lines,
                    &mut all_links,
                    StyledLine::styled(
                        "━".repeat(rule_w),
                        TextStyle::new().fg(theme.accent_color),
                    ),
                    None,
                );
            } else if level == 2 && rule_w > 0 {
                push_line(
                    &mut out,
                    &mut src_lines,
                    &mut all_links,
                    StyledLine::styled(
                        "─".repeat(rule_w),
                        TextStyle::new().fg(theme.divider_color),
                    ),
                    None,
                );
            }
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
            i += 1;
            continue;
        }

        // Horizontal rule
        if md_is_horizontal_rule(trimmed) {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::styled(
                    "─".repeat(width.min(24)),
                    TextStyle::new().fg(theme.divider_color),
                ),
                Some(i + 1),
            );
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
            i += 1;
            continue;
        }

        // GFM Table (header row + separator row)
        if i + 1 < raw_lines.len()
            && let (Some(header), Some(aligns)) = (
                md_split_table_row(line),
                md_parse_table_separator(raw_lines[i + 1]),
            )
        {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            let header_src_line = i + 1;
            let mut rows: Vec<(usize, Vec<String>)> = Vec::new();
            i += 2;
            while i < raw_lines.len() {
                let row_trimmed = raw_lines[i].trim();
                if row_trimmed.is_empty() || !row_trimmed.contains('|') {
                    break;
                }
                if let Some(cells) = md_split_table_row(raw_lines[i]) {
                    rows.push((i + 1, cells));
                    i += 1;
                } else {
                    break;
                }
            }
            let (table_lines, table_src, table_links) = md_render_table_with_source(
                &header,
                header_src_line,
                &aligns,
                &rows,
                width,
                wrap,
                show_link_urls,
                theme,
            );
            out.extend(table_lines);
            src_lines.extend(table_src);
            all_links.extend(table_links);
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
            continue;
        }

        // Blockquote (including GitHub alerts: > [!NOTE], > [!TIP], > [!IMPORTANT], > [!WARNING], > [!CAUTION])
        if trimmed.starts_with('>') {
            push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
            let quote_start_line = i + 1;
            let mut quote_lines: Vec<(usize, String)> = Vec::new();
            while i < raw_lines.len() && raw_lines[i].trim_start().starts_with('>') {
                let q = raw_lines[i].trim_start();
                let stripped = q
                    .strip_prefix("> ")
                    .or_else(|| q.strip_prefix('>'))
                    .unwrap_or(q);
                quote_lines.push((i + 1, stripped.to_string()));
                i += 1;
            }

            let mut alert_header: Option<(&'static str, DomainColor)> = None;
            if let Some((_, first)) = quote_lines.first() {
                let upper = first.trim().to_ascii_uppercase();
                alert_header = match upper.as_str() {
                    "[!NOTE]" => Some(("ℹ NOTE", theme.palette_color)),
                    "[!TIP]" => Some(("✦ TIP", theme.diff_add_color)),
                    "[!IMPORTANT]" => Some(("★ IMPORTANT", theme.accent_color)),
                    "[!WARNING]" => Some(("▲ WARNING", theme.accent_color)),
                    "[!CAUTION]" => Some(("✖ CAUTION", theme.stop_color)),
                    _ => None,
                };
                if alert_header.is_some() {
                    quote_lines.remove(0);
                }
            }

            let bar_color = alert_header
                .map(|(_, c)| c)
                .unwrap_or(theme.divider_color);
            let bar_span = StyledSpan::styled("┃ ", TextStyle::new().fg(bar_color));
            if let Some((label, color)) = alert_header {
                push_line(
                    &mut out,
                    &mut src_lines,
                    &mut all_links,
                    StyledLine::from_spans(vec![
                        bar_span.clone(),
                        StyledSpan::styled(
                            label,
                            TextStyle::new().fg(color).add_modifier(TextModifier::BOLD),
                        ),
                    ]),
                    Some(quote_start_line),
                );
            }

            let text_style = if alert_header.is_some() {
                TextStyle::new().fg(theme.fg_color)
            } else {
                TextStyle::new()
                    .fg(theme.fg_color)
                    .add_modifier(TextModifier::ITALIC)
            };

            let mut para_buf = String::new();
            let mut para_src: Option<usize> = None;
            let flush_quote_para =
                |para_buf: &mut String,
                 para_src: &mut Option<usize>,
                 out: &mut Vec<StyledLine>,
                 src_lines: &mut Vec<Option<usize>>,
                 all_links: &mut Vec<Vec<MarkdownLinkSpan>>| {
                    let text = para_buf.trim();
                    if !text.is_empty() {
                        let spans = md_parse_inline(text, text_style, show_link_urls, theme);
                        let (wrapped, w_links) = md_format_spans(
                            vec![bar_span.clone()],
                            vec![bar_span.clone()],
                            spans,
                            width,
                            wrap,
                        );
                        push_wrapped_with_links(
                            out,
                            src_lines,
                            all_links,
                            wrapped,
                            w_links,
                            para_src.unwrap_or(quote_start_line),
                        );
                    }
                    para_buf.clear();
                    *para_src = None;
                };

            for (ql_src, ql) in &quote_lines {
                let qt = ql.trim();
                if qt.is_empty() {
                    flush_quote_para(
                        &mut para_buf,
                        &mut para_src,
                        &mut out,
                        &mut src_lines,
                        &mut all_links,
                    );
                    push_line(
                        &mut out,
                        &mut src_lines,
                        &mut all_links,
                        StyledLine::from_spans(vec![bar_span.clone()]),
                        None,
                    );
                } else {
                    if para_src.is_none() {
                        para_src = Some(*ql_src);
                    }
                    if !para_buf.is_empty() {
                        para_buf.push(' ');
                    }
                    para_buf.push_str(qt);
                }
            }
            flush_quote_para(
                &mut para_buf,
                &mut para_src,
                &mut out,
                &mut src_lines,
                &mut all_links,
            );
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
            continue;
        }

        // List item (unordered, ordered, task list)
        if let Some((indent, marker, body)) = md_parse_list_item(line) {
            let item_src_line = i + 1;
            let level = (indent / 2).min(4);
            let pad = "  ".repeat(level);
            let marker_style = if marker == "☑ " {
                TextStyle::new()
                    .fg(theme.diff_add_color)
                    .add_modifier(TextModifier::BOLD)
            } else if marker == "☐ " {
                TextStyle::new().fg(theme.muted_color)
            } else {
                TextStyle::new()
                    .fg(theme.accent_color)
                    .add_modifier(TextModifier::BOLD)
            };
            let first_prefix = vec![
                StyledSpan::raw(pad.clone()),
                StyledSpan::styled(marker.clone(), marker_style),
            ];
            let cont_pad = " ".repeat(pad.len() + md_span_width(&marker));
            let cont_prefix = vec![StyledSpan::raw(cont_pad)];

            let mut item_text = body.to_string();
            i += 1;
            while i < raw_lines.len() {
                let next = raw_lines[i];
                let next_trimmed = next.trim();
                if next_trimmed.is_empty()
                    || md_parse_list_item(next).is_some()
                    || md_parse_atx_heading(next_trimmed).is_some()
                    || md_parse_fence(next_trimmed).is_some()
                    || next_trimmed.starts_with('>')
                    || md_is_horizontal_rule(next_trimmed)
                {
                    break;
                }
                item_text.push(' ');
                item_text.push_str(next_trimmed);
                i += 1;
            }

            let spans = md_parse_inline(
                &item_text,
                TextStyle::new().fg(theme.fg_color),
                show_link_urls,
                theme,
            );
            let (wrapped, w_links) = md_format_spans(first_prefix, cont_prefix, spans, width, wrap);
            push_wrapped_with_links(
                &mut out,
                &mut src_lines,
                &mut all_links,
                wrapped,
                w_links,
                item_src_line,
            );
            continue;
        }

        // Setext heading (text followed by === or ---)
        if i + 1 < raw_lines.len() {
            let next_trimmed = raw_lines[i + 1].trim();
            let is_h1 = next_trimmed.len() >= 3 && next_trimmed.chars().all(|c| c == '=');
            let is_h2 = next_trimmed.len() >= 3 && next_trimmed.chars().all(|c| c == '-');
            if is_h1 || is_h2 {
                push_blank_if_needed(&mut out, &mut src_lines, &mut all_links);
                let heading_src_line = i + 1;
                let style = TextStyle::new()
                    .fg(if is_h1 {
                        theme.accent_color
                    } else {
                        theme.palette_color
                    })
                    .add_modifier(TextModifier::BOLD);
                let spans = md_parse_inline(trimmed, style, show_link_urls, theme);
                let plain_title: String = spans.iter().map(|(s, _)| s.text.as_str()).collect();
                let heading_line_index = out.len();
                if !plain_title.trim().is_empty() {
                    headings.push(MarkdownHeading {
                        level: if is_h1 { 1 } else { 2 },
                        title: plain_title.trim().to_string(),
                        line_index: heading_line_index,
                    });
                }
                let (heading_lines, heading_links) =
                    md_format_spans(Vec::new(), Vec::new(), spans, width, wrap);
                let rule_w = heading_lines
                    .iter()
                    .map(StyledLine::width)
                    .max()
                    .unwrap_or(0)
                    .min(width);
                push_wrapped_with_links(
                    &mut out,
                    &mut src_lines,
                    &mut all_links,
                    heading_lines,
                    heading_links,
                    heading_src_line,
                );
                if rule_w > 0 {
                    push_line(
                        &mut out,
                        &mut src_lines,
                        &mut all_links,
                        StyledLine::styled(
                            (if is_h1 { "━" } else { "─" }).repeat(rule_w),
                            TextStyle::new().fg(if is_h1 {
                                theme.accent_color
                            } else {
                                theme.divider_color
                            }),
                        ),
                        None,
                    );
                }
                push_line(
                    &mut out,
                    &mut src_lines,
                    &mut all_links,
                    StyledLine::raw(""),
                    None,
                );
                i += 2;
                continue;
            }
        }

        // Regular paragraph (join consecutive prose lines)
        let para_src_line = i + 1;
        let mut para = String::new();
        while i < raw_lines.len() {
            let cur = raw_lines[i];
            let ct = cur.trim();
            if ct.is_empty()
                || md_parse_atx_heading(ct).is_some()
                || md_parse_fence(ct).is_some()
                || md_is_horizontal_rule(ct)
                || ct.starts_with('>')
                || ct.starts_with("<!--")
                || md_parse_list_item(cur).is_some()
            {
                break;
            }
            if i + 1 < raw_lines.len() && md_parse_table_separator(raw_lines[i + 1]).is_some() {
                break;
            }
            if !para.is_empty() {
                para.push(' ');
            }
            para.push_str(ct);
            i += 1;
        }
        let cleaned_para = md_strip_simple_html_tags(&para);
        if !cleaned_para.trim().is_empty() {
            let spans = md_parse_inline(
                &para,
                TextStyle::new().fg(theme.fg_color),
                show_link_urls,
                theme,
            );
            let (wrapped, w_links) = md_format_spans(Vec::new(), Vec::new(), spans, width, wrap);
            push_wrapped_with_links(
                &mut out,
                &mut src_lines,
                &mut all_links,
                wrapped,
                w_links,
                para_src_line,
            );
            push_line(
                &mut out,
                &mut src_lines,
                &mut all_links,
                StyledLine::raw(""),
                None,
            );
        }
    }

    // Trim trailing blank lines
    while out.last().is_some_and(|l| l.width() == 0) {
        out.pop();
        src_lines.pop();
        all_links.pop();
    }
    if out.is_empty() {
        out.push(StyledLine::styled(
            "(empty markdown file)",
            TextStyle::new()
                .fg(theme.muted_color)
                .add_modifier(TextModifier::ITALIC),
        ));
        src_lines.push(Some(1));
        all_links.push(Vec::new());
    }
    (out, src_lines, all_links, headings)
}

