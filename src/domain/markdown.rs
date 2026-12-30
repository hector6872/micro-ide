//! Presentation-agnostic Markdown file discovery, parsing, and link resolution.

use git2::Repository;
use std::{
    fs,
    path::{Path, PathBuf},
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

