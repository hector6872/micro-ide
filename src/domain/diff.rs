//! Presentation-agnostic Git diff formatting, line wrapping, and branch/commit diff modal builders.

use git2::{DiffFormat, DiffOptions, Repository};

use crate::domain::{
    editor::{char_display_width, max_vertical_scroll, split_str_by_display_width},
    git::{
        DiffPreviewSource, DiffStats, FileEntry, HistoryEntry, ParentDiffStats,
        diff_lineno_col_width, has_unignored_diff_lines, resolve_branch_target_oid,
        simplify_hunk_header,
    },
    modals::{BranchDiffFocus, BranchDiffModalMode},
    settings::Settings,
    style::{DomainColor, ListSelection, StyledLine, StyledSpan, TextStyle, str_display_width},
    theme::Theme,
};

pub fn max_horizontal_scroll_styled(lines: &[StyledLine], viewport_width: u16) -> u16 {
    let max_width = lines.iter().map(StyledLine::width).max().unwrap_or(0);
    let visible = usize::from(viewport_width.max(1));
    u16::try_from(max_width.saturating_sub(visible)).unwrap_or(u16::MAX)
}

pub struct GitRefreshSnapshot {
    pub generation: u64,
    pub in_git_repo: bool,
    pub files: Vec<FileEntry>,
    pub files_diff_stats: DiffStats,
    pub parent_diff_stats: Option<ParentDiffStats>,
    pub history: Vec<HistoryEntry>,
    pub history_has_more: bool,
    pub history_branch_commit_count: usize,
    pub diff_lines: Vec<StyledLine>,
    pub reset_scroll: bool,
    pub status_override: Option<String>,
}

pub struct DiffLoadSnapshot {
    pub generation: u64,
    pub lines: Vec<StyledLine>,
    pub reset_scroll: bool,
    pub clear_loading_status: bool,
}

#[derive(Clone, Debug)]
pub struct BranchDiffFileEntry {
    pub path: String,
    pub badge: char,
    pub insertions: usize,
    pub deletions: usize,
    pub diff_lines: Vec<StyledLine>,
}

#[derive(Clone, Debug)]
pub struct BranchDiffModalState {
    pub source: DiffPreviewSource,
    pub current_branch: String,
    pub target_branch: String,
    pub files: Vec<BranchDiffFileEntry>,
    pub selected_file: usize,
    pub focus: BranchDiffFocus,
    pub diff_scroll_y: u16,
    pub diff_scroll_x: u16,
    pub diff_wrap: bool,
    pub total_insertions: usize,
    pub total_deletions: usize,
    pub diff_viewport_height: u16,
    pub diff_viewport_width: u16,
    pub files_list_state: ListSelection,
    pub error: Option<String>,
    pub mode: BranchDiffModalMode,
}

impl BranchDiffModalState {
    pub fn with_error(
        source: DiffPreviewSource,
        current_branch: impl Into<String>,
        target_branch: impl Into<String>,
        diff_wrap: bool,
        error: impl Into<String>,
    ) -> Self {
        Self {
            source,
            current_branch: current_branch.into(),
            target_branch: target_branch.into(),
            files: Vec::new(),
            selected_file: 0,
            focus: BranchDiffFocus::Files,
            diff_scroll_y: 0,
            diff_scroll_x: 0,
            diff_wrap,
            total_insertions: 0,
            total_deletions: 0,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            files_list_state: ListSelection::default(),
            error: Some(error.into()),
            mode: BranchDiffModalMode::View,
        }
    }

    pub fn selected_entry(&self) -> Option<&BranchDiffFileEntry> {
        self.files.get(self.selected_file)
    }

    pub fn rendered_diff_line_count(&self) -> usize {
        let Some(entry) = self.selected_entry() else {
            return 0;
        };
        if self.diff_wrap && self.diff_viewport_width > 0 {
            wrapped_lines_row_count(&entry.diff_lines, self.diff_viewport_width)
        } else {
            entry.diff_lines.len()
        }
    }

    pub fn max_diff_vertical_scroll(&self) -> u16 {
        max_vertical_scroll(self.rendered_diff_line_count(), self.diff_viewport_height)
    }

    pub fn max_diff_horizontal_scroll(&self) -> u16 {
        if self.diff_wrap {
            return 0;
        }
        let Some(entry) = self.selected_entry() else {
            return 0;
        };
        max_horizontal_scroll_styled(&entry.diff_lines, self.diff_viewport_width)
    }

    pub fn clamp_diff_scroll(&mut self) {
        self.diff_scroll_y = self.diff_scroll_y.min(self.max_diff_vertical_scroll());
        self.diff_scroll_x = self.diff_scroll_x.min(self.max_diff_horizontal_scroll());
    }

    pub fn filtered_target_branches<'a>(query: &str, branches: &'a [String]) -> Vec<&'a String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            branches.iter().collect()
        } else {
            branches
                .iter()
                .filter(|b| b.to_lowercase().contains(&q))
                .collect()
        }
    }
}

pub fn wrap_plain_line(line: &StyledLine, max_w: usize) -> Vec<StyledLine> {
    let max_w = max_w.max(1);
    if line.spans.is_empty() || line.width() <= max_w {
        return vec![line.clone()];
    }
    let mut out: Vec<StyledLine> = Vec::new();
    let mut cur_spans: Vec<StyledSpan> = Vec::new();
    let mut cur_w = 0usize;

    for span in &line.spans {
        let style = span.style;
        let text = span.text.as_str();
        let mut seg_start = 0usize;
        for (byte_idx, ch) in text.char_indices() {
            let ch_w = char_display_width(ch);
            if cur_w > 0 && cur_w + ch_w > max_w {
                if byte_idx > seg_start {
                    cur_spans.push(StyledSpan::styled(
                        text[seg_start..byte_idx].to_string(),
                        style,
                    ));
                }
                out.push(StyledLine::from_spans(std::mem::take(&mut cur_spans)));
                seg_start = byte_idx;
                cur_w = ch_w;
            } else {
                cur_w += ch_w;
            }
        }
        if seg_start < text.len() {
            cur_spans.push(StyledSpan::styled(text[seg_start..].to_string(), style));
        }
    }
    if !cur_spans.is_empty() || out.is_empty() {
        out.push(StyledLine::from_spans(cur_spans));
    }
    out
}

pub fn wrap_diff_line(line: &StyledLine, viewport_width: u16) -> Vec<StyledLine> {
    let max_w = usize::from(viewport_width.max(1));
    if line.width() <= max_w {
        return vec![line.clone()];
    }

    // Standard diff line: [gutter ("{old} {new} │ "), content ("{origin}{code}")]
    if line.spans.len() == 2 && line.spans[0].text.ends_with(" │ ") {
        let gutter = &line.spans[0];
        let content = &line.spans[1];
        let gutter_w = gutter.width();
        if max_w > gutter_w {
            let first_content_w = max_w - gutter_w;
            let use_sign_indent = max_w > gutter_w + 1;
            let cont_content_w = if use_sign_indent {
                max_w - gutter_w - 1
            } else {
                first_content_w
            };
            let pad = " ".repeat(gutter_w.saturating_sub(3));
            let cont_gutter = if use_sign_indent {
                format!("{pad} │  ")
            } else {
                format!("{pad} │ ")
            };
            let chunks =
                split_str_by_display_width(content.text.as_str(), first_content_w, cont_content_w);
            return chunks
                .into_iter()
                .enumerate()
                .map(|(idx, chunk)| {
                    let prefix = if idx == 0 {
                        gutter.clone()
                    } else {
                        StyledSpan::styled(cont_gutter.clone(), gutter.style)
                    };
                    StyledLine::from_spans(vec![
                        prefix,
                        StyledSpan::styled(chunk.to_string(), content.style),
                    ])
                })
                .collect();
        }
    }

    // Hunk header: "───────── │ context..."
    if line.spans.len() == 1 {
        let span = &line.spans[0];
        let text = span.text.as_str();
        if text.starts_with('─')
            && let Some(sep_idx) = text.find(" │ ")
        {
            let prefix_end = sep_idx + " │ ".len();
            let prefix_str = &text[..prefix_end];
            let rest_str = &text[prefix_end..];
            let prefix_w = str_display_width(prefix_str);
            if max_w > prefix_w {
                let content_w = max_w - prefix_w;
                let cont_prefix = format!("{} │ ", " ".repeat(prefix_w.saturating_sub(3)));
                let chunks = split_str_by_display_width(rest_str, content_w, content_w);
                return chunks
                    .into_iter()
                    .enumerate()
                    .map(|(idx, chunk)| {
                        let prefix = if idx == 0 {
                            prefix_str
                        } else {
                            cont_prefix.as_str()
                        };
                        StyledLine::styled(format!("{prefix}{chunk}"), span.style)
                    })
                    .collect();
            }
        }
    }

    wrap_plain_line(line, max_w)
}

pub fn wrap_diff_lines(lines: &[StyledLine], viewport_width: u16) -> Vec<StyledLine> {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        out.extend(wrap_diff_line(line, viewport_width));
    }
    out
}

pub fn wrapped_lines_row_count(lines: &[StyledLine], viewport_width: u16) -> usize {
    lines
        .iter()
        .map(|line| wrap_diff_line(line, viewport_width).len())
        .sum()
}

pub fn format_diff_line_with_width(
    origin: char,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    text: &str,
    tab_size: usize,
    theme: &Theme,
    col_width: usize,
) -> Option<StyledLine> {
    match origin {
        'F' => return None,
        'H' | '@' => {
            return Some(StyledLine::styled(
                simplify_hunk_header(text, col_width),
                TextStyle::new().fg(theme.diff_hunk_color),
            ));
        }
        'B' | '=' | '>' | '<' => {
            return Some(StyledLine::styled(
                text.trim_start_matches('\n').to_string(),
                TextStyle::new().fg(theme.muted_color),
            ));
        }
        _ => {}
    }

    let color = match origin {
        '+' => theme.diff_add_color,
        '-' => theme.diff_del_color,
        _ => DomainColor::Reset,
    };
    let expanded = text.replace('\t', &" ".repeat(tab_size));
    let content_span =
        StyledSpan::styled(format!("{origin}{expanded}"), TextStyle::new().fg(color));
    if old_lineno.is_none() && new_lineno.is_none() {
        return Some(StyledLine::from_spans(vec![content_span]));
    }
    let old_col = old_lineno.map_or_else(
        || " ".repeat(col_width),
        |n| format!("{n:>width$}", width = col_width),
    );
    let new_col = new_lineno.map_or_else(
        || " ".repeat(col_width),
        |n| format!("{n:>width$}", width = col_width),
    );
    let gutter_span = StyledSpan::styled(
        format!("{old_col} {new_col} │ "),
        TextStyle::new().fg(theme.muted_color),
    );
    Some(StyledLine::from_spans(vec![gutter_span, content_span]))
}

#[cfg(test)]
pub fn format_diff_line(
    origin: char,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    text: &str,
    tab_size: usize,
    theme: &Theme,
) -> Option<StyledLine> {
    let max_lineno = old_lineno.unwrap_or(0).max(new_lineno.unwrap_or(0));
    format_diff_line_with_width(
        origin,
        old_lineno,
        new_lineno,
        text,
        tab_size,
        theme,
        diff_lineno_col_width(max_lineno),
    )
}

pub fn format_diff_lines(
    raw_lines: &[(char, Option<u32>, Option<u32>, String)],
    tab_size: usize,
    theme: &Theme,
) -> Vec<StyledLine> {
    let max_lineno = raw_lines
        .iter()
        .filter_map(|(_, old_l, new_l, _)| (*old_l).max(*new_l))
        .max()
        .unwrap_or(0);
    let col_width = diff_lineno_col_width(max_lineno);
    raw_lines
        .iter()
        .filter_map(|(origin, old_l, new_l, text)| {
            format_diff_line_with_width(*origin, *old_l, *new_l, text, tab_size, theme, col_width)
        })
        .collect()
}

pub fn compute_git_diff(
    repo: &Repository,
    settings: &Settings,
    selected_path: Option<&str>,
) -> Vec<StyledLine> {
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .context_lines(settings.diff_context_lines)
        .ignore_whitespace(settings.diff_ignore_whitespace);
    if let Some(path) = selected_path {
        let _ = opts.disable_pathspec_match(true).pathspec(path);
    }
    let Ok(diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts)) else {
        return vec![StyledLine::raw("No changes")];
    };
    let mut raw_lines = Vec::new();
    let _ = diff.print(DiffFormat::Patch, |_, _, line| {
        let text = String::from_utf8_lossy(line.content())
            .trim_end()
            .to_string();
        raw_lines.push((line.origin(), line.old_lineno(), line.new_lineno(), text));
        true
    });
    let mut lines = format_diff_lines(&raw_lines, settings.tab_size, &settings.theme);
    if lines.is_empty() {
        let whitespace_only = settings.diff_ignore_whitespace
            && diff.deltas().len() > 0
            && has_unignored_diff_lines(
                repo,
                head_tree.as_ref(),
                selected_path,
                settings.diff_context_lines,
            );
        if whitespace_only {
            lines.push(StyledLine::styled(
                "Whitespace-only changes (hidden by ignore-ws)",
                TextStyle::new().fg(settings.theme.muted_color),
            ));
        } else if let Some(path) = selected_path {
            lines.push(StyledLine::styled(
                format!("No diff for {path}"),
                TextStyle::new().fg(settings.theme.muted_color),
            ));
        } else {
            lines.push(StyledLine::styled(
                "Clean working tree",
                TextStyle::new().fg(settings.theme.muted_color),
            ));
        }
    }
    lines
}

pub fn get_git_diff(settings: &Settings, selected_path: Option<&str>) -> Vec<StyledLine> {
    let Ok(repo) = Repository::open(".") else {
        return vec![StyledLine::raw("Not a Git repository")];
    };
    compute_git_diff(&repo, settings, selected_path)
}

pub fn collect_branch_diff_files(
    diff: &git2::Diff,
    settings: &Settings,
    ignore_whitespace: bool,
) -> (Vec<BranchDiffFileEntry>, usize, usize) {
    let mut files = Vec::new();
    let mut total_insertions = 0usize;
    let mut total_deletions = 0usize;

    for (idx, delta) in diff.deltas().enumerate() {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let badge = match delta.status() {
            git2::Delta::Added | git2::Delta::Untracked => 'A',
            git2::Delta::Deleted => 'D',
            git2::Delta::Modified => 'M',
            git2::Delta::Renamed => 'R',
            git2::Delta::Copied => 'C',
            git2::Delta::Typechange => 'T',
            _ => '?',
        };

        let mut insertions = 0usize;
        let mut deletions = 0usize;
        let mut raw_lines = Vec::new();
        if let Ok(Some(mut patch)) = git2::Patch::from_diff(diff, idx) {
            if let Ok((_, ins, del)) = patch.line_stats() {
                insertions = ins;
                deletions = del;
            }
            let _ = patch.print(&mut |_, _, line| {
                let text = String::from_utf8_lossy(line.content())
                    .trim_end()
                    .to_string();
                raw_lines.push((line.origin(), line.old_lineno(), line.new_lineno(), text));
                true
            });
        }
        total_insertions += insertions;
        total_deletions += deletions;

        let mut diff_lines = format_diff_lines(&raw_lines, settings.tab_size, &settings.theme);
        if diff_lines.is_empty() {
            let whitespace_only = ignore_whitespace
                && !delta.flags().is_binary()
                && matches!(
                    delta.status(),
                    git2::Delta::Modified | git2::Delta::Renamed | git2::Delta::Copied
                )
                && delta.old_file().id() != delta.new_file().id();
            let empty_msg = if whitespace_only {
                "Whitespace-only changes (hidden by ignore-ws)"
            } else {
                "Binary file or no text diff"
            };
            diff_lines.push(StyledLine::styled(
                empty_msg,
                TextStyle::new().fg(settings.theme.muted_color),
            ));
        }

        files.push(BranchDiffFileEntry {
            path,
            badge,
            insertions,
            deletions,
            diff_lines,
        });
    }

    (files, total_insertions, total_deletions)
}

pub fn build_diff_modal_from_diff(
    source: DiffPreviewSource,
    current_branch: impl Into<String>,
    target_branch: impl Into<String>,
    diff: &mut git2::Diff,
    settings: &Settings,
) -> BranchDiffModalState {
    let _ = diff.find_similar(None);
    let ignore_whitespace =
        !matches!(source, DiffPreviewSource::BranchVsTarget) && settings.diff_ignore_whitespace;
    let (files, total_insertions, total_deletions) =
        collect_branch_diff_files(diff, settings, ignore_whitespace);
    BranchDiffModalState {
        source,
        current_branch: current_branch.into(),
        target_branch: target_branch.into(),
        files,
        selected_file: 0,
        focus: BranchDiffFocus::Files,
        diff_scroll_y: 0,
        diff_scroll_x: 0,
        diff_wrap: settings.diff_wrap,
        total_insertions,
        total_deletions,
        diff_viewport_height: 0,
        diff_viewport_width: 0,
        files_list_state: ListSelection::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    }
}

pub fn build_branch_diff_modal_state(
    repo: &Repository,
    target_branch: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let head = match repo.head() {
        Ok(h) => h,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                "HEAD",
                target_branch,
                settings.diff_wrap,
                format!("No HEAD commit: {}", e.message()),
            );
        }
    };
    let head_commit = match head.peel_to_commit() {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                "HEAD",
                target_branch,
                settings.diff_wrap,
                format!("Could not read HEAD: {}", e.message()),
            );
        }
    };
    let head_oid = head_commit.id();
    let current_branch = if head.is_branch() {
        head.shorthand().unwrap_or("HEAD").to_string()
    } else {
        format!("{:.7}", head_oid)
    };

    let target_oid = match resolve_branch_target_oid(repo, target_branch) {
        Ok(oid) => oid,
        Err(err) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                err,
            );
        }
    };

    let base_oid = repo.merge_base(head_oid, target_oid).unwrap_or(target_oid);
    let base_tree = match repo.find_commit(base_oid).and_then(|c| c.tree()) {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                format!("Could not read base tree: {}", e.message()),
            );
        }
    };

    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true)
        .context_lines(settings.diff_context_lines);

    let mut diff = match repo.diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut opts)) {
        Ok(d) => d,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                format!("Diff failed: {}", e.message()),
            );
        }
    };

    build_diff_modal_from_diff(
        DiffPreviewSource::BranchVsTarget,
        current_branch,
        target_branch,
        &mut diff,
        settings,
    )
}

pub fn build_commit_parent_diff_modal_state(
    repo: &Repository,
    hash: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let source = DiffPreviewSource::CommitVsParent {
        hash: hash.to_string(),
    };
    let short_hash: String = hash.chars().take(7).collect();
    let oid = match git2::Oid::from_str(hash) {
        Ok(oid) => oid,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Invalid commit hash: {}", e.message()),
            );
        }
    };
    let commit = match repo.find_commit(oid) {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Could not load commit: {}", e.message()),
            );
        }
    };
    let commit_tree = match commit.tree() {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Could not read commit tree: {}", e.message()),
            );
        }
    };
    let parent_tree = match commit.parent(0) {
        Ok(parent) => match parent.tree() {
            Ok(t) => Some(t),
            Err(e) => {
                return BranchDiffModalState::with_error(
                    source,
                    short_hash,
                    "parent",
                    settings.diff_wrap,
                    format!("Could not read parent tree: {}", e.message()),
                );
            }
        },
        Err(_) => None,
    };

    let mut opts = DiffOptions::new();
    opts.ignore_submodules(true)
        .ignore_whitespace(settings.diff_ignore_whitespace)
        .context_lines(settings.diff_context_lines);

    let mut diff =
        match repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), Some(&mut opts)) {
            Ok(d) => d,
            Err(e) => {
                return BranchDiffModalState::with_error(
                    source,
                    short_hash,
                    "parent",
                    settings.diff_wrap,
                    format!("Diff failed: {}", e.message()),
                );
            }
        };

    build_diff_modal_from_diff(source, short_hash, "parent", &mut diff, settings)
}

pub fn build_commit_working_tree_diff_modal_state(
    repo: &Repository,
    hash: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let source = DiffPreviewSource::CommitVsWorkingTree {
        hash: hash.to_string(),
    };
    let short_hash: String = hash.chars().take(7).collect();
    let oid = match git2::Oid::from_str(hash) {
        Ok(oid) => oid,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Invalid commit hash: {}", e.message()),
            );
        }
    };
    let commit = match repo.find_commit(oid) {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Could not load commit: {}", e.message()),
            );
        }
    };
    let commit_tree = match commit.tree() {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Could not read commit tree: {}", e.message()),
            );
        }
    };

    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true)
        .ignore_whitespace(settings.diff_ignore_whitespace)
        .context_lines(settings.diff_context_lines);

    let mut diff = match repo.diff_tree_to_workdir_with_index(Some(&commit_tree), Some(&mut opts)) {
        Ok(d) => d,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Diff failed: {}", e.message()),
            );
        }
    };

    build_diff_modal_from_diff(source, short_hash, "working tree", &mut diff, settings)
}

pub const HISTORY_PAGE_SIZE: usize = 25;
