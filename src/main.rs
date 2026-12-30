mod domain;
mod ui;

use domain::{
    app::App,
    cli::{CliCommand, apply_startup_dir, help_output, parse_cli_args, version_output},
    diff::{BranchDiffModalState, wrap_diff_lines},
    editor::{
        EditorPrompt, PageDir, WordCharClass, clamp_char_boundary, classify_word_char, cycle_index,
        desired_agent_queue_height, editor_gutter_width, ensure_editor_cursor_visible,
        line_col_from_offset, max_vertical_scroll, next_char_boundary, offset_from_line_col,
        page_index, queue_item_index_at_row, sanitize_single_line_paste,
        single_line_byte_offset_at_col, single_line_insert_str, slice_str_by_cols,
        truncate_with_ellipsis, word_byte_bounds_at_offset, wrap_words_to_width,
        wrapped_line_count, wrapped_single_line_byte_offset, wrapped_text_height,
    },
    git::{
        CommitLocation, DiffPreviewSource, DiffStats, HistoryEntry, HistoryResetMode,
        ParentDiffStats, RevertTarget, diff_modal_title, diff_panel_title, start_git_watcher,
    },
    markdown::{highlight_markdown_line, is_markdown_path, md_span_width, resolve_markdown_link_path},
    modals::{
        AgentQueueDeleteTarget, BranchDiffFocus, BranchDiffModalMode, Focus, MarkdownPreviewFocus,
        MarkdownPreviewPrompt, MarkdownPreviewSource, ProjectModalMode, StatusHintAction,
        TagModalField, TerminalCommandsModalMode, WorktreeModalMode, filtered_project_entries,
        filtered_terminal_commands,
    },
    os::{
        copy_to_clipboard, default_shell, files_open_button_label, format_osc7_sequence,
        format_terminal_title, is_apple_terminal, read_from_clipboard, resolve_repo_root_from,
        shell_display_name,
    },
    palette::{PaletteAction, REVERT_ALL_SHORTCUT, format_palette_shortcut},
    pty::{PtySession, outer_supports_truecolor, process_cwd},
    selection::{
        PanelSelection, SelectionTarget, clamp_pos_to_rect, content_to_screen,
        copy_panel_selection_status, normalized_content_bounds, screen_to_content,
        selection_col_range_for_row,
    },
    settings::{
        AgentLauncher, AgentPanelPosition, AgentQueueEditMode, TerminalMaximized,
        resolve_agent_launch_command,
    },
    shortcuts::ShortcutsConfig,
    ssh::{RemoteHostHit, RemoteTermState, load_ssh_config_hosts},
    style::{DomainColor, StyledLine, TextStyle},
    theme::Theme,
};
#[cfg(test)]
use domain::{
    cli::StartupRecentsOverride,
    diff::{
        GitRefreshSnapshot, build_branch_diff_modal_state, build_commit_parent_diff_modal_state,
        build_commit_working_tree_diff_modal_state, wrapped_lines_row_count,
    },
    editor::{find_next_match, prev_char_boundary},
    git::{
        FileEntry, HistoryResetTarget, WorktreeDeleteOutcome, WorktreeEntry, WorktreeListUpdate,
        create_tag_in_repo, find_last_annotated_tag, format_git_spawn_error, format_history_status,
        is_worktree_dirty, paths_refer_to_same_dir, push_git_args, resolve_commit_web_url,
        resolve_repo_web_url,
    },
    markdown::{MarkdownPreviewModalState, collect_markdown_files_in_dir},
    modals::{CommitDetailModalState, ProjectModalState, WorktreeModalState},
    os::{
        build_external_terminal_spec, build_new_instance_spec, build_open_file_spec,
        build_open_folder_spec, normalize_path, resolve_repo_root, spawn_open_folder,
    },
    palette::{PALETTE_ITEMS, PaletteEntry},
    selection::COPY_FLASH_DURATION,
    settings::{
        Settings, TerminalCommand, check_agent_launchers_available, ensure_local_settings_file,
        escape_json_string, load_agent_queue_from_file, load_settings_with_global_projects,
        project_agent_queue_path, upsert_json_value,
    },
    ssh::SshHostEntry,
};
use ui::{
    mapper::{
        AppCrosstermExt, FileStatusUiExt, ShortcutMatchExt, handle_single_line_input_key_ct,
        is_text_input_char_ct, macos_option_meta_hint_ct, page_nav_direction_ct,
        pty_scrollback_page_dir_ct, sync_from_ratatui_list_state, to_ratatui_line,
        to_ratatui_lines, to_ratatui_list_state,
    },
    pty_view::{PtyCrosstermExt, quantize_buffer_rgb_to_256, render_pty_widget},
};

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEventKind,
    },
    execute,
    terminal::SetTitle,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Padding,
        Paragraph, Wrap,
    },
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vt100::Parser;

fn apply_terminal_title(root: &Path, last_title: &mut String) {
    let apple_terminal = is_apple_terminal();
    let next = if apple_terminal {
        let host = std::env::var("HOST")
            .ok()
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".to_string());
        format_osc7_sequence(root, &host)
    } else {
        format_terminal_title(root)
    };
    if next == *last_title {
        return;
    }
    *last_title = next;
    let mut stdout = std::io::stdout();
    if apple_terminal {
        let _ = execute!(stdout, SetTitle(""));
        let _ = stdout.write_all(last_title.as_bytes());
        let _ = stdout.flush();
    } else {
        let _ = execute!(stdout, SetTitle(last_title.as_str()));
    }
}

fn format_palette_item_line_with_badge(
    label: &str,
    shortcut: &str,
    is_last: bool,
    width: usize,
    palette_color: impl Into<Color>,
    muted_color: impl Into<Color>,
) -> Line<'static> {
    let palette_color = palette_color.into();
    let muted_color = muted_color.into();
    let badge = if is_last { "[LAST] " } else { "" };
    let mut spans = Vec::new();
    if is_last {
        spans.push(Span::styled(
            badge,
            Style::default()
                .fg(palette_color)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if shortcut.is_empty() {
        spans.push(Span::raw(label.to_string()));
        return Line::from(spans);
    }
    let shortcut_display = format_palette_shortcut(shortcut);
    let shortcut_text = format!("[{shortcut_display}]");
    let prefix_len = badge.chars().count() + label.chars().count();
    let shortcut_len = shortcut_text.chars().count();
    let gap = width.saturating_sub(prefix_len + shortcut_len).max(1);
    spans.push(Span::raw(format!("{label}{}", " ".repeat(gap))));
    spans.push(Span::styled(
        shortcut_text,
        Style::default().fg(muted_color),
    ));
    Line::from(spans)
}

#[cfg(test)]
fn format_palette_item_line(
    label: &str,
    shortcut: &str,
    width: usize,
    muted_color: Color,
) -> Line<'static> {
    format_palette_item_line_with_badge(label, shortcut, false, width, Color::Cyan, muted_color)
}

fn format_status_bar_items(items: &[(&str, &str)], theme: &Theme) -> Line<'static> {
    let mut spans = Vec::with_capacity(items.len() * 3);
    for (idx, (key, label)) in items.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(
                "  ·  ",
                Style::default().fg(theme.muted_color.into()),
            ));
        }
        spans.push(Span::styled(
            (*key).to_string(),
            Style::default().fg(theme.status_color.into()),
        ));
        let suffix = if idx + 1 == items.len() {
            format!(" {label} ")
        } else {
            format!(" {label}")
        };
        spans.push(Span::styled(suffix, Style::default().fg(theme.muted_color.into())));
    }
    Line::from(spans)
}

fn format_status_bar_right(
    shortcuts: &ShortcutsConfig,
    theme: &Theme,
    focus: Focus,
    agent_passthrough: bool,
    agent_running: bool,
    agent_queue_editing: bool,
    selected_is_markdown: bool,
) -> Line<'static> {
    if !(agent_passthrough && focus == Focus::Agent) {
        let mut items: Vec<(&str, &str)> = Vec::new();
        match focus {
            Focus::Files => {
                items.push(("Enter", "Edit"));
                if selected_is_markdown {
                    items.push(("p", "Preview"));
                }
                items.push(("r", "Revert"));
                items.push((REVERT_ALL_SHORTCUT, "Revert All"));
            }
            Focus::History => {
                items.push(("i", "Msg"));
                items.push(("c", "Copy"));
                items.push(("o", "Open"));
                items.push(("b", "Branch"));
            }
            Focus::Diff => {
                if selected_is_markdown {
                    items.push(("p", "Preview"));
                }
                items.push(("w", "Wrap"));
            }
            Focus::Term | Focus::RemoteTerm => {
                let cmds = shortcuts.terminal_commands.primary_display();
                if !cmds.is_empty() {
                    items.push((cmds, "Cmds"));
                }
                let max = shortcuts.toggle_term_maximize.primary_display();
                if !max.is_empty() {
                    items.push((max, "Max"));
                }
            }
            Focus::Agent => {
                if agent_running {
                    let pass = shortcuts.toggle_agent_passthrough.primary_display();
                    if !pass.is_empty() {
                        items.push((pass, "Passthrough"));
                    }
                } else {
                    items.push(("Enter", "Launch"));
                    items.push(("n", "New"));
                    items.push(("r", "Resume"));
                }
                let queue = shortcuts.focus_agent_queue.primary_display();
                if !queue.is_empty() {
                    items.push((queue, "Queue"));
                }
            }
            Focus::AgentQueue => {
                if agent_queue_editing {
                    items.push(("Enter", "Save"));
                    items.push(("Esc", "Cancel"));
                } else {
                    items.push(("a", "Add"));
                    items.push(("e", "Edit"));
                    items.push(("s", "Send"));
                    items.push(("d", "Del"));
                }
            }
        }
        let palette = shortcuts.palette.primary_display();
        if !palette.is_empty() {
            items.push((palette, "Palette"));
        }
        return format_status_bar_items(&items, theme);
    }
    let key = shortcuts.toggle_agent_passthrough.primary_display();
    let exit_hint = if key.is_empty() {
        "Click Passthrough to exit".to_string()
    } else {
        format!("{key} Exit")
    };
    Line::from(vec![
        Span::styled(
            " PASSTHROUGH ON ",
            Style::default()
                .fg(theme.accent_color.into())
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
        Span::styled("  ·  ", Style::default().fg(theme.muted_color.into())),
        Span::styled(exit_hint, Style::default().fg(theme.status_color.into())),
        Span::raw(" "),
    ])
}

fn diff_stat_spans(stats: DiffStats, theme: &Theme) -> Vec<Span<'static>> {
    let add_color = if stats.insertions == 0 {
        theme.muted_color
    } else {
        theme.diff_add_color
    };
    let del_color = if stats.deletions == 0 {
        theme.muted_color
    } else {
        theme.diff_del_color
    };
    vec![
        Span::styled(" · ", Style::default().fg(theme.muted_color.into())),
        Span::styled(
            format!("+{}", stats.insertions),
            Style::default().fg(add_color.into()),
        ),
        Span::raw(" "),
        Span::styled(
            format!("-{}", stats.deletions),
            Style::default().fg(del_color.into()),
        ),
    ]
}

fn truncate_styled_segments(segments: Vec<(String, Style)>, max_chars: usize) -> Line<'static> {
    if max_chars == 0 {
        return Line::default();
    }
    let total_chars: usize = segments.iter().map(|(s, _)| s.chars().count()).sum();
    if total_chars <= max_chars {
        return Line::from(
            segments
                .into_iter()
                .map(|(s, style)| Span::styled(s, style))
                .collect::<Vec<_>>(),
        );
    }
    let mut budget = max_chars - 1;
    let mut spans = Vec::new();
    for (text, style) in segments {
        let len = text.chars().count();
        if len < budget {
            spans.push(Span::styled(text, style));
            budget -= len;
        } else {
            let mut out: String = text.chars().take(budget).collect();
            out.push('…');
            spans.push(Span::styled(out, style));
            break;
        }
    }
    Line::from(spans)
}

fn build_agent_launcher_lines(
    vis_idx: usize,
    launcher: &AgentLauncher,
    available: bool,
    is_selected_focused: bool,
    max_width: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let idx_prefix = format!("[{}] ", vis_idx + 1);
    let cmd_indent = " ".repeat(idx_prefix.chars().count());
    let resume_tag = if launcher.auto_resume {
        ""
    } else {
        "  [no-resume]"
    };
    let avail_tag = if available { "" } else { "  [not found]" };

    if is_selected_focused {
        let title_raw = format!("{}{}{}{}", idx_prefix, launcher.name, resume_tag, avail_tag);
        let cmd_raw = format!("{}{}", cmd_indent, launcher.command);
        vec![
            Line::from(truncate_with_ellipsis(&title_raw, max_width)),
            Line::from(truncate_with_ellipsis(&cmd_raw, max_width)),
        ]
    } else {
        let mut title_segments = vec![
            (idx_prefix, Style::default().fg(theme.accent_color.into())),
            (launcher.name.clone(), Style::default()),
        ];
        if !resume_tag.is_empty() {
            title_segments.push((
                resume_tag.to_string(),
                Style::default().fg(theme.muted_color.into()),
            ));
        }
        if !avail_tag.is_empty() {
            title_segments.push((
                avail_tag.to_string(),
                Style::default().fg(theme.muted_color.into()),
            ));
        }
        let title_line = truncate_styled_segments(title_segments, max_width);
        let cmd_raw = format!("{}{}", cmd_indent, launcher.command);
        let cmd_line = Line::from(Span::styled(
            truncate_with_ellipsis(&cmd_raw, max_width),
            Style::default().fg(theme.muted_color.into()),
        ));
        vec![title_line, cmd_line]
    }
}

fn parent_summary_line(parent: &ParentDiffStats, max_width: u16, theme: &Theme) -> Line<'static> {
    let count_suffix = format!(" ({})", parent.files_changed);
    let stats_text_len = format!(
        " · +{} -{}",
        parent.stats.insertions, parent.stats.deletions
    )
    .chars()
    .count();
    let fixed_chars = "  vs ".chars().count() + count_suffix.chars().count() + stats_text_len;
    let avail = (max_width as usize).saturating_sub(fixed_chars);
    let branch = truncate_with_ellipsis(&parent.base_branch, avail);
    let mut spans = vec![Span::styled(
        format!("  vs {branch}{count_suffix}"),
        Style::default().fg(theme.status_color.into()),
    )];
    spans.extend(diff_stat_spans(parent.stats, theme));
    Line::from(spans)
}

fn files_summary_line(file_count: usize, stats: DiffStats, theme: &Theme) -> Line<'static> {
    let noun = if file_count == 1 { "file" } else { "files" };
    let mut spans = vec![Span::styled(
        format!("  {file_count} {noun}"),
        Style::default().fg(theme.status_color.into()),
    )];
    spans.extend(diff_stat_spans(stats, theme));
    Line::from(spans)
}

fn files_panel_rows(
    area: Rect,
    show_parent_summary: bool,
) -> (Rect, Option<Rect>, Option<Rect>, Rect) {
    if show_parent_summary && area.height >= 4 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(area);
        (rows[0], Some(rows[1]), Some(rows[2]), rows[3])
    } else if area.height >= 3 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(area);
        (rows[0], None, Some(rows[1]), rows[2])
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Fill(1)])
            .split(area);
        (rows[0], None, None, rows[1])
    }
}

const DOUBLE_CLICK_TIMEOUT: Duration = Duration::from_millis(400);
#[derive(Clone, Copy, Debug)]
struct ClickTracker {
    last_time: Instant,
    last_col: u16,
    last_row: u16,
}

fn register_left_click(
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

fn word_col_bounds_in_buffer(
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

fn highlight_panel_selection(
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

fn extract_panel_selection_text(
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

fn extract_line_range_selection_text<I, S>(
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

fn extract_editor_selection_text(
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

fn extract_diff_selection_text(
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

fn extract_paragraph_selection_text(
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

fn extract_pty_selection_text(parser: &Arc<Mutex<Parser>>, sel: &PanelSelection) -> String {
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

fn selection_scroll_offset(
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

fn scroll_selection_target_vertically(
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

fn update_panel_selection_on_drag(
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

fn update_dragging_selection_cursor(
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
fn start_panel_selection(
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

fn build_char_wrapped_lines(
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

fn build_selected_line_slice(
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

fn extract_panel_selection_text_with_sources(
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

fn history_entry_badge(entry: &HistoryEntry, theme: &Theme) -> (&'static str, Color) {
    if !entry.on_current_branch {
        return ("  ", theme.status_color.into());
    }
    match entry.location {
        CommitLocation::LocalOnly => ("↑ ", theme.accent_color.into()),
        CommitLocation::RemoteOnly => ("↓ ", theme.diff_hunk_color.into()),
        CommitLocation::Both => ("✓ ", theme.diff_add_color.into()),
    }
}

fn format_history_selected_lines<'a>(
    entry: &'a HistoryEntry,
    theme: &Theme,
    content_width: u16,
    focused: bool,
) -> Vec<Line<'a>> {
    let (badge, badge_color) = history_entry_badge(entry, theme);
    let summary_color = if entry.on_current_branch {
        theme.fg_color
    } else {
        theme.status_color
    };
    let text_width = usize::from(content_width.saturating_sub(2)).max(1);
    let display_summary: std::borrow::Cow<'a, str> = if entry.has_body {
        std::borrow::Cow::Owned(format!("{} …", entry.summary))
    } else {
        std::borrow::Cow::Borrowed(entry.summary.as_str())
    };
    let wrapped = wrap_words_to_width(&display_summary, text_width);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(idx, chunk)| {
            if focused {
                let prefix = if idx == 0 { badge } else { "  " };
                Line::from(format!("{prefix}{chunk}"))
            } else if idx == 0 {
                Line::from(vec![
                    Span::styled(badge, Style::default().fg(badge_color)),
                    Span::styled(chunk, Style::default().fg(summary_color.into())),
                ])
            } else {
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(chunk, Style::default().fg(summary_color.into())),
                ])
            }
        })
        .collect()
}

fn build_list_row_to_item_map(
    item_heights: &[usize],
    offset: usize,
    viewport_height: u16,
) -> Vec<usize> {
    let cap = usize::from(viewport_height);
    let mut row_items = Vec::with_capacity(cap);
    for (idx, &h) in item_heights.iter().enumerate().skip(offset) {
        for _ in 0..h.max(1) {
            if row_items.len() >= cap {
                return row_items;
            }
            row_items.push(idx);
        }
    }
    row_items
}

fn format_history_line<'a>(entry: &'a HistoryEntry, theme: &Theme) -> Line<'a> {
    let (badge, badge_color) = history_entry_badge(entry, theme);
    let summary_color = if entry.on_current_branch {
        theme.fg_color
    } else {
        theme.status_color
    };
    let mut spans = vec![
        Span::styled(badge, Style::default().fg(badge_color)),
        Span::styled(entry.summary.as_str(), Style::default().fg(summary_color.into())),
    ];
    if entry.has_body {
        spans.push(Span::styled(" …", Style::default().fg(theme.accent_color.into())));
    }
    Line::from(spans)
}

fn compute_agent_panel_body_width(
    term_width: u16,
    width_percent: u16,
    position: AgentPanelPosition,
) -> u16 {
    let area = Rect::new(0, 0, term_width, 1);
    let constraints = match position {
        AgentPanelPosition::Left => [Constraint::Percentage(width_percent), Constraint::Fill(1)],
        AgentPanelPosition::Right => [Constraint::Fill(1), Constraint::Percentage(width_percent)],
    };
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints(constraints)
        .split(area);
    let panel_w = match position {
        AgentPanelPosition::Left => chunks[0].width,
        AgentPanelPosition::Right => chunks[1].width,
    };
    // 1 side border + 2 horizontal padding columns
    panel_w.saturating_sub(3).max(1)
}

fn split_panel_with_header(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    hint: Option<&str>,
    active: bool,
    theme: &Theme,
) -> Rect {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Fill(1)])
        .split(area);

    let mut spans = if active {
        vec![
            Span::styled(
                "▶ ",
                Style::default()
                    .fg(theme.accent_color.into())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(theme.accent_color.into())
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ),
        ]
    } else {
        vec![
            Span::raw("  "),
            Span::styled(title, Style::default().fg(theme.muted_color.into())),
        ]
    };

    if let Some(h) = hint {
        spans.push(Span::styled(
            format!("  {h}"),
            Style::default().fg(theme.muted_color.into()),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);
    chunks[1]
}

fn render_terminal_header(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    active: bool,
    right_action: Option<(&str, Color)>,
    min_tab_label: Option<&str>,
    theme: &Theme,
) -> (Rect, Rect, Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Fill(1)])
        .split(area);
    let header_rect = chunks[0];
    let body_rect = chunks[1];

    let title_w = if active {
        title.chars().count() as u16 + 4
    } else {
        title.chars().count() as u16 + 2
    };

    let min_text = min_tab_label.map(|l| format!("▾ {l}"));
    let min_w = min_text
        .as_ref()
        .map(|t| t.chars().count() as u16)
        .unwrap_or(0);

    let mut right_cursor = header_rect.x + header_rect.width;
    let mut min_tab_rect = Rect::default();
    if min_w > 0 && header_rect.width > title_w + min_w + 3 {
        right_cursor -= min_w;
        min_tab_rect = Rect::new(right_cursor, header_rect.y, min_w, 1);
    }

    let mut right_rect = Rect::default();
    if let Some((label, _)) = right_action {
        let rw = label.chars().count() as u16;
        let gap = if min_tab_rect.width > 0 { 2 } else { 0 };
        let used_right = (header_rect.x + header_rect.width) - right_cursor;
        if header_rect.width > title_w + used_right + gap + rw + 3 {
            right_cursor -= gap + rw;
            right_rect = Rect::new(right_cursor, header_rect.y, rw, 1);
        }
    }

    let left_reserved = (header_rect.x + header_rect.width) - right_cursor;
    let left_w = header_rect.width.saturating_sub(if left_reserved > 0 {
        left_reserved + 2
    } else {
        0
    });

    let spans = if active {
        vec![
            Span::styled(
                "▶ ",
                Style::default()
                    .fg(theme.accent_color.into())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(theme.accent_color.into())
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ),
        ]
    } else {
        vec![
            Span::raw("  "),
            Span::styled(title, Style::default().fg(theme.muted_color.into())),
        ]
    };

    if left_w > 0 {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(header_rect.x, header_rect.y, left_w, 1),
        );
    }
    if let Some((label, color)) = right_action
        && right_rect.width > 0
    {
        f.render_widget(
            Paragraph::new(Span::styled(label, Style::default().fg(color))),
            right_rect,
        );
    }
    if let Some(text) = min_text
        && min_tab_rect.width > 0
    {
        f.render_widget(
            Paragraph::new(Span::styled(text, Style::default().fg(theme.muted_color.into()))),
            min_tab_rect,
        );
    }

    (body_rect, min_tab_rect, right_rect)
}

fn dim_background(f: &mut ratatui::Frame) {
    let area = f.area();
    let buf = f.buffer_mut();
    let dim = Style::default().add_modifier(Modifier::DIM);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                cell.set_style(dim);
            }
        }
    }
}

fn popup_block<'a>(
    title: &'a str,
    hint: Option<&'a str>,
    accent: impl Into<Color>,
    muted: impl Into<Color>,
) -> Block<'a> {
    let accent = accent.into();
    let muted = muted.into();
    let spans = vec![
        Span::styled(
            "▶ ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::REVERSED | Modifier::BOLD),
        ),
    ];
    let mut block = Block::default()
        .title(Line::from(spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .padding(Padding::new(2, 2, 1, 1));
    if let Some(h) = hint {
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {h} "),
            Style::default().fg(muted),
        )));
    }
    block
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

fn centered_fixed_rect(max_width: u16, height: u16, r: Rect) -> Rect {
    let w = max_width.min(r.width.saturating_sub(2).max(1)).min(r.width);
    let h = height.min(r.height.saturating_sub(2).max(1)).min(r.height);
    let x = r.x + r.width.saturating_sub(w) / 2;
    let y = r.y + r.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

fn wrapped_lines_height(lines: &[Line<'_>], max_width: u16) -> u16 {
    let joined = lines
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    wrapped_text_height(&joined, max_width)
}

struct AgentQueueListParams<'a> {
    sel: usize,
    is_adding: bool,
    editing_idx: Option<usize>,
    edit_input: &'a str,
    edit_cursor: usize,
    edit_selection: Option<(usize, usize)>,
    list_width: u16,
    list_height: u16,
    q_active: bool,
    theme: &'a Theme,
}

/// Builds `Local Queue` list items, wrapping only the selected item and truncating others.
fn build_agent_queue_list_items(
    queue: &[String],
    params: &AgentQueueListParams<'_>,
) -> Vec<ListItem<'static>> {
    let AgentQueueListParams {
        sel,
        is_adding,
        editing_idx,
        edit_input,
        edit_cursor,
        edit_selection,
        list_width,
        list_height,
        q_active,
        theme,
    } = *params;
    let content_width = usize::from(list_width.saturating_sub(2)).max(1);
    let max_lines = usize::from(list_height.max(1));
    queue
        .iter()
        .enumerate()
        .map(|(i, msg)| {
            let prefix = format!("[{}] ", i + 1);
            let prefix_w = prefix.chars().count();
            if editing_idx == Some(i) {
                ListItem::new(build_queue_input_line(
                    &format!("[{}] ✎ ", i + 1),
                    edit_input,
                    edit_cursor,
                    edit_selection,
                    list_width.saturating_sub(2),
                    q_active,
                    theme.accent_color.into(),
                ))
            } else if i == sel && !is_adding && editing_idx.is_none() {
                let body_width = content_width.saturating_sub(prefix_w).max(1);
                let mut wrapped = wrap_words_to_width(msg, body_width);
                if wrapped.len() > max_lines {
                    let tail = wrapped.split_off(max_lines - 1).join(" ");
                    wrapped.push(truncate_with_ellipsis(&tail, body_width));
                }
                let indent = " ".repeat(prefix_w);
                let lines: Vec<Line<'static>> = wrapped
                    .into_iter()
                    .enumerate()
                    .map(|(line_idx, part)| {
                        if line_idx == 0 {
                            if q_active {
                                Line::from(format!("{prefix}{part}"))
                            } else {
                                Line::from(vec![
                                    Span::styled(
                                        prefix.clone(),
                                        Style::default().fg(theme.accent_color.into()),
                                    ),
                                    Span::raw(part),
                                ])
                            }
                        } else {
                            Line::from(format!("{indent}{part}"))
                        }
                    })
                    .collect();
                ListItem::new(lines)
            } else {
                let body_width = content_width.saturating_sub(prefix_w);
                let truncated = truncate_with_ellipsis(msg, body_width);
                ListItem::new(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(theme.muted_color.into())),
                    Span::raw(truncated),
                ]))
            }
        })
        .collect()
}

/// Maximum `ListState` item offset that still fills `viewport_height` from the bottom.
fn max_list_offset(items: &[ListItem], viewport_height: u16) -> usize {
    let avail = viewport_height as usize;
    if items.is_empty() || avail == 0 {
        return 0;
    }
    let mut used = 0usize;
    let mut first_fit = items.len();
    for (i, item) in items.iter().enumerate().rev() {
        let h = item.height();
        if used + h > avail && first_fit < items.len() {
            break;
        }
        used += h;
        first_fit = i;
        if used >= avail {
            break;
        }
    }
    first_fit
}

fn build_queue_input_line(
    prefix: &str,
    input: &str,
    cursor: usize,
    selection: Option<(usize, usize)>,
    width: u16,
    active: bool,
    accent_color: Color,
) -> Line<'static> {
    let prefix_w = prefix.chars().count();
    let avail_w = (width as usize).saturating_sub(prefix_w + 1);
    let cursor_byte = clamp_char_boundary(input, cursor);
    let chars_with_bytes: Vec<(usize, char)> = input.char_indices().collect();
    let cursor_char_idx = chars_with_bytes
        .iter()
        .position(|&(b, _)| b >= cursor_byte)
        .unwrap_or(chars_with_bytes.len());
    let scroll_chars = if avail_w == 0 {
        cursor_char_idx
    } else {
        cursor_char_idx.saturating_sub(avail_w.saturating_sub(1))
    };

    let mut spans = vec![Span::styled(
        prefix.to_string(),
        Style::default()
            .fg(accent_color)
            .add_modifier(Modifier::BOLD),
    )];

    let sel_style = Style::default().bg(accent_color).fg(Color::Black);
    let cursor_style = if active {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
    };

    let visible_end = (scroll_chars + avail_w).min(chars_with_bytes.len());
    for (idx, &(byte_pos, ch)) in chars_with_bytes
        .iter()
        .enumerate()
        .take(visible_end)
        .skip(scroll_chars)
    {
        let is_cursor = idx == cursor_char_idx;
        let is_selected = selection.is_some_and(|(s, e)| byte_pos >= s && byte_pos < e);
        let style = if is_cursor {
            cursor_style
        } else if is_selected {
            sel_style
        } else {
            Style::default()
        };
        if spans.len() > 1
            && let Some(Span {
                content,
                style: last_style,
            }) = spans.last_mut()
            && *last_style == style
        {
            content.to_mut().push(ch);
        } else {
            spans.push(Span::styled(ch.to_string(), style));
        }
    }

    if cursor_char_idx == chars_with_bytes.len() {
        spans.push(Span::styled(" ".to_string(), cursor_style));
    }

    Line::from(spans)
}

#[cfg(test)]
fn highlight_editor_line(line: &str, query: &str, tab_size: usize, theme: &Theme) -> Line<'static> {
    highlight_editor_line_with_selection(line, query, None, tab_size, theme)
}

fn highlight_editor_line_with_selection(
    line: &str,
    query: &str,
    selection: Option<(usize, usize)>,
    tab_size: usize,
    theme: &Theme,
) -> Line<'static> {
    let tab_spaces = " ".repeat(tab_size);
    let has_query = !query.is_empty() && line.len() >= query.len();
    let Some((sel_start, sel_end)) = selection else {
        if !has_query {
            return Line::from(line.replace('\t', &tab_spaces));
        }
        return highlight_editor_line_search_only(line, query, &tab_spaces, theme);
    };

    let b = line.as_bytes();
    let q = query.as_bytes();
    let mut in_match = vec![false; line.len()];
    if has_query {
        let mut pos = 0;
        while pos + q.len() <= line.len() {
            if line.is_char_boundary(pos) && b[pos..pos + q.len()].eq_ignore_ascii_case(q) {
                for flag in &mut in_match[pos..pos + q.len()] {
                    *flag = true;
                }
                pos += q.len();
            } else {
                pos = next_char_boundary(line, pos);
            }
        }
    }

    let sel_style = Style::default().add_modifier(Modifier::REVERSED);
    let match_style = Style::default()
        .bg(theme.accent_color.into())
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut pos = 0;
    while pos < line.len() {
        let next = next_char_boundary(line, pos);
        let is_sel = pos >= sel_start && pos < sel_end;
        let style = if is_sel {
            sel_style
        } else if in_match[pos] {
            match_style
        } else {
            Style::default()
        };
        let ch = &line[pos..next];
        let rendered = if ch == "\t" { tab_spaces.as_str() } else { ch };
        if let Some(Span {
            content,
            style: last_style,
        }) = spans.last_mut()
            && *last_style == style
        {
            content.to_mut().push_str(rendered);
        } else {
            spans.push(Span::styled(rendered.to_string(), style));
        }
        pos = next;
    }

    // Highlight trailing newline selection indicator (especially helpful on blank lines).
    if sel_end > line.len() {
        if let Some(Span {
            content,
            style: last_style,
        }) = spans.last_mut()
            && *last_style == sel_style
        {
            content.to_mut().push(' ');
        } else {
            spans.push(Span::styled(" ".to_string(), sel_style));
        }
    }

    Line::from(spans)
}

fn highlight_editor_line_search_only(
    line: &str,
    query: &str,
    tab_spaces: &str,
    theme: &Theme,
) -> Line<'static> {
    let b = line.as_bytes();
    let q = query.as_bytes();
    let mut spans = Vec::new();
    let mut pos = 0;
    while pos + q.len() <= line.len() {
        if line.is_char_boundary(pos) && b[pos..pos + q.len()].eq_ignore_ascii_case(q) {
            let matched = &line[pos..pos + q.len()];
            spans.push(Span::styled(
                matched.replace('\t', tab_spaces),
                Style::default()
                    .bg(theme.accent_color.into())
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            ));
            pos += q.len();
        } else {
            let next = next_char_boundary(line, pos);
            if let Some(Span { content, style }) = spans.last_mut()
                && *style == Style::default()
            {
                let ch = &line[pos..next];
                if ch == "\t" {
                    content.to_mut().push_str(tab_spaces);
                } else {
                    content.to_mut().push_str(ch);
                }
                pos = next;
                continue;
            }
            let ch = &line[pos..next];
            spans.push(Span::raw(if ch == "\t" {
                tab_spaces.to_string()
            } else {
                ch.to_string()
            }));
            pos = next;
        }
    }
    if pos < line.len() {
        spans.push(Span::raw(line[pos..].replace('\t', tab_spaces)));
    }
    Line::from(spans)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("{err}\nTry 'micro-ide --help' for more information.");
            std::process::exit(2);
        }
    };

    match cli.command {
        CliCommand::PrintHelp => {
            println!("{}", help_output());
            return Ok(());
        }
        CliCommand::PrintVersion => {
            println!("{}", version_output());
            return Ok(());
        }
        CliCommand::Run => {}
    }

    let has_explicit_startup_dir = apply_startup_dir(cli.startup_dir);
    let mut app = App::new();
    let recents_opened =
        app.maybe_open_startup_recents_modal(has_explicit_startup_dir, cli.recents_override);
    if !recents_opened {
        app.maybe_hint_add_current_project();
        app.maybe_queue_auto_launch_agent(std::env::current_dir().ok(), false);
    }

    // Start PTY with the system's default shell
    let shell_cmd = default_shell();
    let shell_name = shell_display_name(&shell_cmd);
    let mut main_pty = PtySession::spawn(None, (12, 120))?;
    let mut remote_pty: Option<PtySession> = None;
    let mut remote_last_size = (12u16, 60u16);
    let mut agent_pty: Option<PtySession> = None;
    let mut agent_last_size = (24u16, 40u16);

    let mut git_watcher = start_git_watcher();
    let mut pending_git_refresh: Option<Instant> = None;
    let mut pending_worktree_sync: Option<PathBuf> = None;

    let mut terminal = ratatui::init();
    struct TerminalCleanupGuard;
    impl Drop for TerminalCleanupGuard {
        fn drop(&mut self) {
            let mut stdout = std::io::stdout();
            let _ = execute!(
                stdout,
                DisableMouseCapture,
                DisableFocusChange,
                DisableBracketedPaste,
                SetTitle("")
            );
            ratatui::restore();
            let _ = stdout.flush();
        }
    }
    let _cleanup_guard = TerminalCleanupGuard;
    let term_signal = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        for sig in [
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
        ] {
            let _ = signal_hook::flag::register(sig, Arc::clone(&term_signal));
        }
    }
    execute!(std::io::stdout(), EnableFocusChange, EnableBracketedPaste)?;
    let mut last_title_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut last_terminal_title = String::new();
    let mut last_mouse_enabled = app.mouse_enabled;
    apply_terminal_title(
        &resolve_repo_root_from(&last_title_dir),
        &mut last_terminal_title,
    );
    if app.mouse_enabled {
        execute!(std::io::stdout(), EnableMouseCapture)?;
    }
    let mut files_area = Rect::default();
    let mut files_list_area = Rect::default();
    let mut branch_diff_files_area = Rect::default();
    let mut branch_diff_list_area = Rect::default();
    let mut branch_diff_pane_area = Rect::default();
    let mut branch_diff_body_area = Rect::default();
    let mut commit_detail_meta_area = Rect::default();
    let mut commit_detail_body_area = Rect::default();
    let mut markdown_preview_body_area = Rect::default();
    let mut markdown_preview_files_list_area = Rect::default();
    let mut markdown_preview_summary_list_area = Rect::default();
    let mut files_open_hit = Rect::default();
    let mut history_area = Rect::default();
    let mut history_list_area = Rect::default();
    let mut history_row_items: Vec<usize> = Vec::new();
    let mut history_open_hit = Rect::default();
    let mut diff_area = Rect::default();
    let mut diff_body_area = Rect::default();
    let mut term_area = Rect::default();
    let mut term_body_area = Rect::default();
    let mut local_term_external_hit = Rect::default();
    let mut remote_term_area = Rect::default();
    let mut remote_body_area = Rect::default();
    let mut minimized_term_tab_area = Rect::default();
    let mut remote_exit_hit = Rect::default();
    let mut remote_host_hits: Vec<(Rect, RemoteHostHit)> = Vec::new();
    let mut agent_area = Rect::default();
    let mut agent_body_area = Rect::default();
    let mut agent_passthrough_hit = Rect::default();
    let mut status_passthrough_hit = Rect::default();
    let mut commit_push_checkbox_hit = Rect::default();
    let mut commit_input_area = Rect::default();
    let mut commit_input_scroll_y: usize = 0;
    let mut push_force_checkbox_hit = Rect::default();
    let mut tag_push_checkbox_hit = Rect::default();
    let mut tag_name_field_hit = Rect::default();
    let mut tag_name_input_area = Rect::default();
    let mut tag_name_scroll_x: usize = 0;
    let mut tag_message_field_hit = Rect::default();
    let mut tag_message_input_area = Rect::default();
    let mut tag_message_scroll_x: usize = 0;
    let mut agent_quick_hits: Vec<(Rect, Option<usize>)> = Vec::new();
    let mut agent_queue_area = Rect::default();
    let mut agent_queue_list_area = Rect::default();
    let mut agent_queue_item_heights: Vec<u16> = Vec::new();
    let mut editor_inner_area = Rect::default();
    let mut last_selected_text: Option<String> = None;
    let mut last_frame_buffer: Option<ratatui::buffer::Buffer> = None;
    let mut last_left_click: Option<ClickTracker> = None;
    let mut editor_double_click_active = false;
    let mut commit_double_click_active = false;
    let mut last_main_seq = main_pty.output_seq();
    let mut last_cwd_check = Instant::now();
    let mut pending_cwd_check: Option<std::sync::mpsc::Receiver<Option<PathBuf>>> = None;
    let mut needs_redraw = true;
    let mut last_draw_main_seq = last_main_seq;
    let mut last_draw_remote_seq = 0u64;
    let mut last_draw_agent_seq = 0u64;
    let mut last_editor_cursor_visible: Option<bool> = None;
    let mut last_agent_done_blink = false;
    loop {
        if term_signal.load(Ordering::Relaxed) || main_pty.has_exited() {
            break;
        }
        let main_seq = main_pty.output_seq();
        if app.poll_pending_git_cmd() {
            needs_redraw = true;
        }
        if app.poll_pending_git_commit() {
            needs_redraw = true;
        }
        if app.poll_pending_git_revert() {
            needs_redraw = true;
        }
        if app.poll_pending_git_reset() {
            needs_redraw = true;
        }
        if app.poll_pending_git_tag() {
            needs_redraw = true;
        }
        if app.poll_pending_worktree_delete() {
            needs_redraw = true;
        }
        if app.poll_pending_worktree_list() {
            needs_redraw = true;
        }
        if app.poll_pending_git_refresh() {
            needs_redraw = true;
        }
        if app.poll_pending_history_load() {
            needs_redraw = true;
        }
        if app.poll_pending_diff_load() {
            needs_redraw = true;
        }
        if main_seq != last_draw_main_seq {
            needs_redraw = true;
        }
        if let Some(rx) = pending_cwd_check.take() {
            match rx.try_recv() {
                Ok(Some(cwd)) => {
                    if app.sync_terminal_cwd(cwd) {
                        drop(git_watcher.take());
                        git_watcher = start_git_watcher();
                        pending_git_refresh = None;
                        needs_redraw = true;
                    }
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    pending_cwd_check = Some(rx);
                }
            }
        }
        if pending_cwd_check.is_none()
            && main_seq != last_main_seq
            && last_cwd_check.elapsed() >= Duration::from_millis(400)
        {
            last_main_seq = main_seq;
            last_cwd_check = Instant::now();
            if let Some(pid) = main_pty.child.process_id() {
                let (tx, rx) = std::sync::mpsc::channel();
                pending_cwd_check = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(process_cwd(pid));
                });
            }
        }
        if let Some(ref mut pty) = remote_pty {
            if pty.output_seq() != last_draw_remote_seq {
                needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                let code = status.exit_code();
                if app.remote_term_state == RemoteTermState::Local {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.status_msg = format!("Auxiliary local terminal exited (exit {code})");
                } else {
                    let host = match &app.remote_term_state {
                        RemoteTermState::Connected { host } => host.clone(),
                        _ => "remote".to_string(),
                    };
                    app.remote_term_state = RemoteTermState::Exited {
                        host: host.clone(),
                        code,
                    };
                    app.status_msg = format!("SSH {host} disconnected (exit {code})");
                }
                remote_pty = None;
                needs_redraw = true;
            }
        }
        if app.remote_pending_disconnect {
            app.remote_pending_disconnect = false;
            let was_local = app.remote_term_state == RemoteTermState::Local;
            if let Some(mut pty) = remote_pty.take() {
                pty.kill();
                app.status_msg = if was_local {
                    "Returned to remote host selector".into()
                } else {
                    "Remote terminal disconnected".into()
                };
            }
            app.remote_term_state = RemoteTermState::Selecting;
            app.remote_error = None;
            needs_redraw = true;
        }
        if app.remote_pending_local {
            app.remote_pending_local = false;
            needs_redraw = true;
            if let Some(mut old) = remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_in_dir(None, remote_last_size, app.local_term_cwd.as_deref()) {
                Ok(pty) => {
                    remote_pty = Some(pty);
                    app.remote_term_state = RemoteTermState::Local;
                    app.remote_error = None;
                    app.status_msg = format!("Auxiliary local terminal started ({shell_name})");
                }
                Err(err) => {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.remote_error = Some(format!("Failed to launch local shell: {err}"));
                    app.status_msg = format!("Failed to launch local shell: {err}");
                }
            }
        }
        if let Some(host) = app.remote_pending_connect.take() {
            needs_redraw = true;
            if let Some(mut old) = remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_ssh(&host, remote_last_size) {
                Ok(pty) => {
                    remote_pty = Some(pty);
                    app.remote_term_state = RemoteTermState::Connected { host: host.clone() };
                    app.remote_error = None;
                    app.status_msg = format!("Connected SSH: {host}");
                }
                Err(err) => {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.remote_error = Some(format!("Failed to launch ssh {host}: {err}"));
                    app.status_msg = format!("Failed to launch ssh {host}: {err}");
                }
            }
        }
        if let Some(cmd) = app.terminal_pending_command.take() {
            needs_redraw = true;
            match app.focus {
                Focus::Term => {
                    main_pty.write_command(&cmd);
                    app.status_msg = format!("Ran in local terminal: {cmd}");
                }
                Focus::RemoteTerm => {
                    if let Some(ref mut pty) = remote_pty {
                        pty.write_command(&cmd);
                        app.status_msg = format!("Ran in remote terminal: {cmd}");
                    } else {
                        app.status_msg = "Remote terminal is not connected".into();
                    }
                }
                _ => {
                    app.status_msg = "Focus a terminal to run terminal commands".into();
                }
            }
        }
        if let Some(ref mut pty) = agent_pty {
            if pty.output_seq() != last_draw_agent_seq {
                needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                needs_redraw = true;
                let launcher_label = app
                    .agent_active_launcher
                    .and_then(|i| app.settings.agent_launchers.get(i))
                    .map(|l| format!("{} ({})", l.name, l.command))
                    .unwrap_or_else(|| "Agent command".to_string());
                if status.success() {
                    app.agent_error = None;
                    app.status_msg = format!("{launcher_label} exited");
                } else {
                    let output = pty.collect_output_summary();
                    let code = status.exit_code();
                    let detail = if output.is_empty() {
                        format!("{launcher_label} failed (exit code {code})")
                    } else {
                        format!("{launcher_label} failed (exit code {code}):\n{output}")
                    };
                    let first_line = output
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .map(str::trim)
                        .unwrap_or("");
                    app.status_msg = if first_line.is_empty() {
                        format!("{launcher_label} failed (exit code {code})")
                    } else {
                        format!("Error: {first_line}")
                    };
                    app.agent_error = Some(detail);
                }
                agent_pty = None;
                app.agent_active_launcher = None;
                app.agent_launch_cwd = None;
                app.agent_passthrough = false;
                app.clear_agent_turn_pending();
                if !app.window_focused {
                    app.agent_done_notify = true;
                    app.agent_done_at = Some(Instant::now());
                    let _ = std::io::stdout().write_all(b"\x07");
                    let _ = std::io::stdout().flush();
                }
            }
        }
        if app.agent_pending_stop {
            app.agent_pending_stop = false;
            needs_redraw = true;
            if let Some(mut pty) = agent_pty.take() {
                pty.kill();
                app.agent_active_launcher = None;
                app.agent_launch_cwd = None;
                app.agent_passthrough = false;
                app.clear_agent_done_notify();
                app.clear_agent_turn_pending();
                if app.agent_error.is_none() {
                    app.status_msg = "Agent command stopped".into();
                }
            }
        }
        if let Some((idx, resume_override)) = app.agent_pending_launch.take() {
            let pending_cwd = app.agent_pending_launch_cwd.take();
            needs_redraw = true;
            if let Some(launcher) = app.settings.agent_launchers.get(idx).cloned() {
                if let Some(mut old) = agent_pty.take() {
                    old.kill();
                }
                let launch_cwd = pending_cwd
                    .or_else(|| main_pty.current_cwd())
                    .or_else(|| std::env::current_dir().ok());
                if let Some(ref cwd) = launch_cwd {
                    app.local_term_cwd = Some(cwd.clone());
                }
                let resume_last = resume_override.unwrap_or(launcher.auto_resume);
                let launch_cmd = resolve_agent_launch_command(&launcher.command, resume_last);
                let spawn_size = if let Ok(term_size) = terminal.size() {
                    let w_pct = launcher
                        .width_percent
                        .unwrap_or(app.settings.agent_panel_width_percent);
                    let cols = compute_agent_panel_body_width(
                        term_size.width,
                        w_pct,
                        app.settings.agent_panel_position,
                    );
                    let rows = term_size.height.saturating_sub(2).max(1);
                    (rows, cols)
                } else {
                    agent_last_size
                };
                match PtySession::spawn_in_dir(Some(&launch_cmd), spawn_size, launch_cwd.as_deref())
                {
                    Ok(pty) => {
                        agent_pty = Some(pty);
                        app.agent_active_launcher = Some(idx);
                        app.agent_launch_cwd = launch_cwd;
                        app.agent_error = None;
                        app.clear_agent_done_notify();
                        app.clear_agent_turn_pending();
                        app.set_agent_launch_status(&launcher.name, &launch_cmd);
                    }
                    Err(err) => {
                        app.agent_active_launcher = None;
                        app.agent_launch_cwd = None;
                        app.clear_agent_done_notify();
                        app.clear_agent_turn_pending();
                        app.agent_error = Some(format!(
                            "Failed to launch {} ({}):\n{err}",
                            launcher.name, launch_cmd
                        ));
                        app.status_msg = format!("Failed to launch {}: {err}", launcher.name);
                    }
                }
            }
        }
        if let Some(pending) = app.agent_queue_pending_send.take() {
            needs_redraw = true;
            if let Some(ref mut pty) = agent_pty {
                if pending.submit {
                    pty.write_command(&pending.text);
                    app.clear_agent_done_notify();
                    app.note_agent_turn_submitted(Instant::now(), pty.output_seq());
                } else {
                    pty.write_paste(&pending.text);
                    app.clear_agent_done_notify();
                }
                let preview: String = pending.text.chars().take(40).collect();
                let ellipsis = if pending.text.chars().count() > 40 {
                    "…"
                } else {
                    ""
                };
                app.status_msg = if pending.submit {
                    format!("Sent to agent: {preview}{ellipsis}")
                } else {
                    format!("Inserted into agent: {preview}{ellipsis}")
                };
            } else {
                app.agent_queue.insert(0, pending.text);
                app.agent_queue_selected = 0;
                app.persist_agent_queue();
                app.status_msg = "No active agent running (start an agent first)".into();
            }
        }
        if let Some(ref pty) = agent_pty {
            let bel = pty.take_bel_seen();
            let (finished, notified) =
                app.poll_agent_turn_finished(bel, pty.output_seq(), Instant::now());
            if finished {
                let agent_name = app
                    .agent_active_launcher
                    .and_then(|i| app.settings.agent_launchers.get(i))
                    .map(|l| l.name.as_str())
                    .unwrap_or("Agent");
                app.status_msg = format!("{agent_name} finished");
                needs_redraw = true;
            }
            if notified {
                let _ = std::io::stdout().write_all(b"\x07");
                let _ = std::io::stdout().flush();
                needs_redraw = true;
            }
        }
        if let Some(_switched_root) = pending_worktree_sync.take() {
            drop(git_watcher.take());
            git_watcher = start_git_watcher();
            pending_git_refresh = None;
            if let Some(status_msg) = app.pending_worktree_refresh.take() {
                app.start_git_refresh_async(true, Some(status_msg));
            }
            needs_redraw = true;
        }
        if let Some(new_root) = app.pending_worktree_cd.take() {
            main_pty.send_cd(&new_root);
            app.local_term_cwd = Some(new_root.clone());
            pending_worktree_sync = Some(new_root);
            needs_redraw = true;
        }
        if let Some((_, ref dirty)) = git_watcher {
            if dirty.swap(false, Ordering::Relaxed) {
                pending_git_refresh = Some(Instant::now());
            }
            if let Some(since) = pending_git_refresh
                && since.elapsed() >= Duration::from_millis(200)
            {
                pending_git_refresh = None;
                app.start_git_refresh_async(false, None);
            }
        }

        let editor_cursor_visible = if app.editing_file.is_some() {
            Some(app.editor_cursor_blink.elapsed().as_millis() % 1000 < 530)
        } else {
            None
        };
        if editor_cursor_visible != last_editor_cursor_visible {
            needs_redraw = true;
        }
        let agent_done_blink = app.should_blink_agent_done(Instant::now());
        if agent_done_blink != last_agent_done_blink {
            needs_redraw = true;
        }
        if app.clear_expired_copy_flash(Instant::now()) {
            needs_redraw = true;
        }

        if needs_redraw {
            needs_redraw = false;
            last_draw_main_seq = main_pty.output_seq();
            last_draw_remote_seq = remote_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
            last_draw_agent_seq = agent_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
            last_editor_cursor_visible = editor_cursor_visible;
            last_agent_done_blink = agent_done_blink;
            let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if current_dir != last_title_dir {
                last_title_dir = current_dir;
                apply_terminal_title(
                    &resolve_repo_root_from(&last_title_dir),
                    &mut last_terminal_title,
                );
            }
            if app.mouse_enabled != last_mouse_enabled {
                last_mouse_enabled = app.mouse_enabled;
                if last_mouse_enabled {
                    let _ = execute!(std::io::stdout(), EnableMouseCapture);
                } else {
                    let _ = execute!(std::io::stdout(), DisableMouseCapture);
                }
            }
            terminal.draw(|f| {
            let base_style = Style::default()
                .bg(app.settings.theme.bg_color.into())
                .fg(app.settings.theme.fg_color.into());
            if app.settings.theme.bg_color != DomainColor::Reset
                || app.settings.theme.fg_color != DomainColor::Reset
            {
                f.render_widget(Block::default().style(base_style), f.area());
            }

            let root_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Fill(1),   // Main workspace (+ optional agent side panel)
                    Constraint::Length(1), // Bottom status & shortcuts bar
                ])
                .split(f.area());

            let (ide_area, opt_agent_area) = if app.agent_panel_open {
                let w = app.effective_agent_panel_width_percent();
                match app.settings.agent_panel_position {
                    AgentPanelPosition::Left => {
                        let h = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Percentage(w), Constraint::Fill(1)])
                            .split(root_rows[0]);
                        (h[1], Some(h[0]))
                    }
                    AgentPanelPosition::Right => {
                        let h = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Fill(1), Constraint::Percentage(w)])
                            .split(root_rows[0]);
                        (h[0], Some(h[1]))
                    }
                }
            } else {
                (root_rows[0], None)
            };

            let main_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(app.settings.top_height_percent), // Top area: Files + History + Diff
                    Constraint::Fill(1),                                     // Bottom terminal
                ])
                .split(ide_area);

            // 1. Top columns
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(app.settings.sidebar_width_percent), // Left: Files + History
                    Constraint::Fill(1),                                        // Right: Git Diff
                ])
                .split(main_rows[0]);

            // Single vertical divider between left sidebar and diff
            let left_block = Block::default()
                .borders(Borders::RIGHT)
                .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                .padding(Padding::horizontal(1));
            let left_inner = left_block.inner(cols[0]);
            f.render_widget(left_block, cols[0]);

            let left_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(app.settings.files_height_percent), // Modified files
                    Constraint::Length(1),                                     // Breathing room
                    Constraint::Fill(1),                                       // History
                ])
                .split(left_inner);

            let diff_block = Block::default().padding(Padding::horizontal(1));
            let diff_inner = diff_block.inner(cols[1]);

            files_area = left_rows[0];
            history_area = left_rows[2];
            diff_area = cols[1];

            // Modified files panel
            let (files_header_row, files_parent_row, files_local_row, files_body) =
                files_panel_rows(left_rows[0], app.parent_diff_stats.is_some());

            let open_label = files_open_button_label(app.settings.open_folder_command.as_deref());
            let open_w = open_label.chars().count() as u16;
            if files_header_row.width >= open_w + 10 {
                let header_cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Fill(1), Constraint::Length(open_w)])
                    .split(files_header_row);
                split_panel_with_header(
                    f,
                    header_cols[0],
                    "FILES",
                    None,
                    app.focus == Focus::Files,
                    &app.settings.theme,
                );
                f.render_widget(
                    Paragraph::new(Span::styled(
                        open_label,
                        Style::default().fg(app.settings.theme.accent_color.into()),
                    )),
                    header_cols[1],
                );
                files_open_hit = header_cols[1];
            } else {
                split_panel_with_header(
                    f,
                    files_header_row,
                    "FILES",
                    None,
                    app.focus == Focus::Files,
                    &app.settings.theme,
                );
                files_open_hit = Rect::default();
            }
            if let Some(parent_row) = files_parent_row
                && let Some(ref parent_stats) = app.parent_diff_stats {
                    f.render_widget(
                        Paragraph::new(parent_summary_line(
                            parent_stats,
                            parent_row.width,
                            &app.settings.theme,
                        )),
                        parent_row,
                    );
                }
            if let Some(local_row) = files_local_row {
                f.render_widget(
                    Paragraph::new(files_summary_line(
                        app.files.len(),
                        app.files_diff_stats,
                        &app.settings.theme,
                    )),
                    local_row,
                );
            }
            let file_items: Vec<ListItem> = if app.files.is_empty() {
                vec![ListItem::new(Span::styled(
                    "  No changes",
                    Style::default().fg(app.settings.theme.muted_color.into()),
                ))]
            } else {
                app.files
                    .iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        let is_active_sel = app.focus == Focus::Files && idx == app.selected_file;
                        if is_active_sel {
                            ListItem::new(Line::from(format!(
                                "{} {} · +{} -{}",
                                entry.status.badge(),
                                entry.path,
                                entry.stats.insertions,
                                entry.stats.deletions
                            )))
                        } else {
                            let mut spans = vec![
                                Span::styled(
                                    entry.status.badge(),
                                    Style::default()
                                        .fg(entry.status.color(&app.settings.theme))
                                        .add_modifier(Modifier::BOLD),
                                ),
                                Span::raw(" "),
                                Span::raw(entry.path.as_str()),
                            ];
                            spans.extend(diff_stat_spans(entry.stats, &app.settings.theme));
                            ListItem::new(Line::from(spans))
                        }
                    })
                    .collect()
            };
            let files_widget = List::new(file_items)
                .highlight_style(if app.focus == Focus::Files {
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                })
                .highlight_symbol("› ");
            files_list_area = files_body;
            if app.files.is_empty() {
                app.files_list_state.select(None);
                *app.files_list_state.offset_mut() = 0;
            } else {
                app.files_list_state.select(Some(app.selected_file));
            }
            let mut files_state = to_ratatui_list_state(&app.files_list_state);
            f.render_stateful_widget(files_widget, files_body, &mut files_state);
            sync_from_ratatui_list_state(&mut app.files_list_state, &files_state);

            // History panel
            let history_title = if app.history_branch_only {
                "HISTORY (branch)"
            } else {
                "HISTORY"
            };
            let (history_header_row, history_body_full) = if left_rows[2].height >= 2 {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Fill(1)])
                    .split(left_rows[2]);
                (Some(rows[0]), rows[1])
            } else {
                (None, left_rows[2])
            };
            let history_open_label = "↗ Open";
            let history_open_w = history_open_label.chars().count() as u16;
            if let Some(header_row) = history_header_row {
                if header_row.width >= history_open_w + 10 {
                    let header_cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Fill(1), Constraint::Length(history_open_w)])
                        .split(header_row);
                    split_panel_with_header(
                        f,
                        header_cols[0],
                        history_title,
                        None,
                        app.focus == Focus::History,
                        &app.settings.theme,
                    );
                    f.render_widget(
                        Paragraph::new(Span::styled(
                            history_open_label,
                            Style::default().fg(app.settings.theme.accent_color.into()),
                        )),
                        header_cols[1],
                    );
                    history_open_hit = header_cols[1];
                } else {
                    split_panel_with_header(
                        f,
                        header_row,
                        history_title,
                        None,
                        app.focus == Focus::History,
                        &app.settings.theme,
                    );
                    history_open_hit = Rect::default();
                }
            } else {
                history_open_hit = Rect::default();
            }
            let (history_summary_row, history_body) = if history_body_full.height >= 2 {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Fill(1)])
                    .split(history_body_full);
                (Some(rows[0]), rows[1])
            } else {
                (None, history_body_full)
            };
            if let Some(summary_row) = history_summary_row {
                let noun = if app.history_branch_commit_count == 1 {
                    "commit"
                } else {
                    "commits"
                };
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        format!("  {} {noun}", app.history_branch_commit_count),
                        Style::default().fg(app.settings.theme.status_color.into()),
                    ))),
                    summary_row,
                );
            }
            app.history_viewport_height = history_body.height;
            history_list_area = history_body;
            let history_content_width = history_body.width.saturating_sub(2).max(1);
            let history_focused = app.focus == Focus::History;
            let mut history_item_heights = Vec::with_capacity(app.history.len());
            let history_items: Vec<ListItem> = app
                .history
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let item = if i == app.selected_history {
                        ListItem::new(format_history_selected_lines(
                            h,
                            &app.settings.theme,
                            history_content_width,
                            history_focused,
                        ))
                    } else {
                        ListItem::new(format_history_line(h, &app.settings.theme))
                    };
                    history_item_heights.push(item.height());
                    item
                })
                .collect();
            let history_widget = if history_focused {
                List::new(history_items)
                    .highlight_style(
                        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                    )
                    .highlight_symbol("› ")
            } else {
                List::new(history_items).highlight_symbol("  ")
            };
            if app.history.is_empty() {
                app.history_list_state.select(None);
                *app.history_list_state.offset_mut() = 0;
            } else {
                app.history_list_state.select(Some(app.selected_history));
            }
            let mut history_state = to_ratatui_list_state(&app.history_list_state);
            f.render_stateful_widget(history_widget, history_body, &mut history_state);
            sync_from_ratatui_list_state(&mut app.history_list_state, &history_state);
            history_row_items = build_list_row_to_item_map(
                &history_item_heights,
                app.history_list_state.offset(),
                history_body.height,
            );

            // Git Diff panel
            let diff_title = diff_panel_title(app.settings.diff_ignore_whitespace, app.diff_wrap);
            let diff_body = split_panel_with_header(
                f,
                diff_inner,
                diff_title,
                None,
                app.focus == Focus::Diff,
                &app.settings.theme,
            );
            diff_body_area = diff_body;
            app.diff_viewport_height = diff_body.height;
            app.diff_viewport_width = diff_body.width;
            app.clamp_diff_scroll();
            let rendered_diff_lines = if app.diff_wrap {
                wrap_diff_lines(&app.diff_lines, diff_body.width)
            } else {
                app.diff_lines.clone()
            };
            let diff_widget = Paragraph::new(to_ratatui_lines(&rendered_diff_lines)).scroll((
                app.diff_scroll,
                if app.diff_wrap { 0 } else { app.diff_h_scroll },
            ));
            f.render_widget(diff_widget, diff_body);

            // 2. Integrated terminals (Local + Remote split 50/50, or maximized with bottom tab)
            let term_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                .padding(Padding::horizontal(1));
            let term_inner = term_block.inner(main_rows[1]);
            f.render_widget(term_block, main_rows[1]);

            remote_host_hits.clear();
            remote_exit_hit = Rect::default();
            local_term_external_hit = Rect::default();
            minimized_term_tab_area = Rect::default();
            let (opt_local_rect, opt_remote_rect) = match app.terminal_maximized {
                TerminalMaximized::None => {
                    let cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .split(term_inner);
                    term_area = cols[0];
                    remote_term_area = cols[1];
                    (Some(cols[0]), Some(cols[1]))
                }
                TerminalMaximized::Local => {
                    term_area = term_inner;
                    remote_term_area = Rect::default();
                    (Some(term_inner), None)
                }
                TerminalMaximized::Remote => {
                    term_area = Rect::default();
                    remote_term_area = term_inner;
                    (None, Some(term_inner))
                }
            };

            let remote_tab_title = match &app.remote_term_state {
                RemoteTermState::Connected { host } => format!("REMOTE · {host}"),
                RemoteTermState::Local => format!("AUX · {shell_name}"),
                RemoteTermState::Exited { host, .. } => format!("REMOTE · {host} (disconnected)"),
                RemoteTermState::Selecting | RemoteTermState::EnteringHost => {
                    "REMOTE · SSH".to_string()
                }
            };

            if let Some(local_rect) = opt_local_rect {
                let local_title = format!("LOCAL · {shell_name}");
                let min_tab = (app.terminal_maximized == TerminalMaximized::Local)
                    .then_some(remote_tab_title.as_str());
                let (term_body, min_hit, ext_hit) = render_terminal_header(
                    f,
                    local_rect,
                    &local_title,
                    app.focus == Focus::Term,
                    Some(("↗ External", app.settings.theme.accent_color.into())),
                    min_tab,
                    &app.settings.theme,
                );
                if min_hit.width > 0 {
                    minimized_term_tab_area = min_hit;
                }
                local_term_external_hit = ext_hit;
                term_body_area = term_body;
                render_pty_widget(
                    f,
                    term_body,
                    &mut main_pty,
                    app.focus == Focus::Term,
                    !app.has_modal_open(),
                    app.settings.theme.muted_color.into(),
                );
            } else {
                term_body_area = Rect::default();
            }

            remote_body_area = Rect::default();
            if let Some(remote_rect) = opt_remote_rect {
                let remote_inner = if app.terminal_maximized == TerminalMaximized::None {
                    let r_block = Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                        .padding(Padding::left(1));
                    let inner = r_block.inner(remote_rect);
                    f.render_widget(r_block, remote_rect);
                    inner
                } else {
                    remote_rect
                };

                let local_title = format!("LOCAL · {shell_name}");
                let min_tab = (app.terminal_maximized == TerminalMaximized::Remote)
                    .then_some(local_title.as_str());
                let right_action = (app.remote_term_state == RemoteTermState::Local)
                    .then_some(("exit to return", app.settings.theme.muted_color.into()));
                let (remote_body, min_hit, exit_hit) = render_terminal_header(
                    f,
                    remote_inner,
                    &remote_tab_title,
                    app.focus == Focus::RemoteTerm,
                    right_action,
                    min_tab,
                    &app.settings.theme,
                );
                if min_hit.width > 0 {
                    minimized_term_tab_area = min_hit;
                }
                remote_exit_hit = exit_hit;
                remote_body_area = remote_body;
                remote_last_size = (remote_body.height.max(1), remote_body.width.max(1));

                if let Some(ref mut pty) = remote_pty {
                    render_pty_widget(
                        f,
                        remote_body,
                        pty,
                        app.focus == Focus::RemoteTerm,
                        !app.has_modal_open(),
                        app.settings.theme.muted_color.into(),
                    );
                } else {
                    match &app.remote_term_state {
                        RemoteTermState::Exited { host, code } => {
                            let lines = vec![
                                Line::from(Span::styled(
                                    format!("[Disconnected] {host} (exit {code})"),
                                    Style::default()
                                        .fg(app.settings.theme.stop_color.into())
                                        .add_modifier(Modifier::BOLD),
                                )),
                                Line::from(Span::styled(
                                    "Press Enter to reconnect or Esc to close",
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                )),
                            ];
                            f.render_widget(
                                Paragraph::new(lines).wrap(Wrap { trim: false }),
                                remote_body,
                            );
                        }
                        RemoteTermState::EnteringHost => {
                            let host_focused =
                                app.focus == Focus::RemoteTerm && !app.has_modal_open();
                            let prefix = "SSH host (user@host): ";
                            let mut host_spans = vec![
                                Span::styled(
                                    prefix,
                                    Style::default().fg(app.settings.theme.accent_color.into()),
                                ),
                                Span::styled(
                                    app.remote_custom_host.as_str(),
                                    Style::default().add_modifier(Modifier::BOLD),
                                ),
                            ];
                            if !host_focused {
                                host_spans.push(Span::styled(
                                    " ",
                                    Style::default().bg(app.settings.theme.muted_color.into()),
                                ));
                            }
                            let lines = vec![
                                Line::from(host_spans),
                                Line::from(Span::styled(
                                    "Enter to connect · Esc to go back",
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                )),
                            ];
                            f.render_widget(
                                Paragraph::new(lines).wrap(Wrap { trim: false }),
                                remote_body,
                            );
                            if host_focused && remote_body.width > 0 {
                                let host_cursor = clamp_char_boundary(
                                    &app.remote_custom_host,
                                    app.remote_custom_host_cursor,
                                );
                                let total_chars = prefix.chars().count()
                                    + app.remote_custom_host[..host_cursor].chars().count();
                                let w = remote_body.width as usize;
                                let cx = remote_body.x + (total_chars % w) as u16;
                                let cy = remote_body.y + (total_chars / w) as u16;
                                if cy < remote_body.bottom() {
                                    f.set_cursor_position(Position::new(cx, cy));
                                }
                            }
                        }
                        RemoteTermState::Selecting => {
                            let list_area = if let Some(ref err) = app.remote_error {
                                let chunks = Layout::default()
                                    .direction(Direction::Vertical)
                                    .constraints([Constraint::Length(2), Constraint::Fill(1)])
                                    .split(remote_body);
                                f.render_widget(
                                    Paragraph::new(vec![
                                        Line::from(Span::styled(
                                            err.as_str(),
                                            Style::default().fg(app.settings.theme.stop_color.into()),
                                        )),
                                        Line::from(Span::styled(
                                            "Esc to dismiss",
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        )),
                                    ])
                                    .wrap(Wrap { trim: false }),
                                    chunks[0],
                                );
                                chunks[1]
                            } else {
                                remote_body
                            };

                            let total_items = app.remote_hosts.len() + 2;
                            let sel = app.remote_selected_host.min(total_items.saturating_sub(1));
                            let focused = app.focus == Focus::RemoteTerm;

                            let items_rect = list_area;
                            let visible_h = items_rect.height as usize;
                            let scroll = if sel >= visible_h && visible_h > 0 {
                                sel + 1 - visible_h
                            } else {
                                0
                            };

                            let mut hits_order: Vec<RemoteHostHit> = Vec::with_capacity(total_items);
                            let mut items: Vec<ListItem> = Vec::with_capacity(total_items);

                            for (idx, entry) in app.remote_hosts.iter().enumerate() {
                                hits_order.push(RemoteHostHit::Host(idx));
                                if focused && idx == sel {
                                    let text = match &entry.detail {
                                        Some(detail) => format!("{}  ({detail})", entry.alias),
                                        None => entry.alias.clone(),
                                    };
                                    items.push(ListItem::new(text));
                                } else {
                                    let mut spans = vec![Span::raw(entry.alias.as_str())];
                                    if let Some(ref detail) = entry.detail {
                                        spans.push(Span::styled(
                                            format!("  ({detail})"),
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    items.push(ListItem::new(Line::from(spans)));
                                }
                            }

                            let custom_idx = app.remote_hosts.len();
                            hits_order.push(RemoteHostHit::Custom);
                            if focused && sel == custom_idx {
                                items.push(ListItem::new("+ Custom user@host..."));
                            } else {
                                items.push(ListItem::new(Line::from(Span::styled(
                                    "+ Custom user@host...",
                                    Style::default().fg(app.settings.theme.status_color.into()),
                                ))));
                            }

                            let local_idx = app.remote_hosts.len() + 1;
                            hits_order.push(RemoteHostHit::Local);
                            if focused && sel == local_idx {
                                items.push(ListItem::new("+ Aux terminal"));
                            } else {
                                items.push(ListItem::new(Line::from(Span::styled(
                                    "+ Aux terminal",
                                    Style::default().fg(app.settings.theme.status_color.into()),
                                ))));
                            }

                            for (row_offset, hit_idx) in hits_order
                                .into_iter()
                                .skip(scroll)
                                .take(visible_h)
                                .enumerate()
                            {
                                let r = Rect {
                                    x: items_rect.x,
                                    y: items_rect.y + row_offset as u16,
                                    width: items_rect.width,
                                    height: 1,
                                };
                                remote_host_hits.push((r, hit_idx));
                            }

                            let list = if focused {
                                List::new(items)
                                    .highlight_style(
                                        Style::default()
                                            .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                    )
                                    .highlight_symbol("› ")
                            } else {
                                List::new(items).highlight_symbol("  ")
                            };
                            let mut state = ListState::default();
                            *state.offset_mut() = scroll;
                            state.select(Some(sel));
                            f.render_stateful_widget(list, items_rect, &mut state);
                        }
                        RemoteTermState::Connected { .. } | RemoteTermState::Local => {}
                    }
                }
            }

            // 2b. Optional collapsible Agent side panel
            agent_quick_hits.clear();
            agent_passthrough_hit = Rect::default();
            status_passthrough_hit = Rect::default();
            commit_push_checkbox_hit = Rect::default();
            commit_input_area = Rect::default();
            commit_input_scroll_y = 0;
            push_force_checkbox_hit = Rect::default();
            tag_push_checkbox_hit = Rect::default();
            tag_name_field_hit = Rect::default();
            tag_name_input_area = Rect::default();
            tag_name_scroll_x = 0;
            tag_message_field_hit = Rect::default();
            tag_message_input_area = Rect::default();
            tag_message_scroll_x = 0;
            agent_queue_area = Rect::default();
            agent_queue_list_area = Rect::default();
            agent_queue_item_heights.clear();
            if let Some(a_area) = opt_agent_area {
                agent_area = a_area;
                let side_border = match app.settings.agent_panel_position {
                    AgentPanelPosition::Left => Borders::RIGHT,
                    AgentPanelPosition::Right => Borders::LEFT,
                };
                let agent_block = Block::default()
                    .borders(side_border)
                    .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                    .padding(Padding::horizontal(1));
                let agent_inner = agent_block.inner(a_area);
                f.render_widget(agent_block, a_area);

                let active_title = if agent_pty.is_some() {
                    app.agent_active_launcher
                        .and_then(|i| app.settings.agent_launchers.get(i))
                        .map(|l| format!("AGENT · {}", l.name))
                        .unwrap_or_else(|| "AGENT".to_string())
                } else {
                    "AGENT".to_string()
                };

                let queue_h = desired_agent_queue_height(
                    &app.agent_queue,
                    app.agent_queue_selected,
                    app.agent_queue_editing.as_ref(),
                    agent_inner.width,
                    agent_inner.height,
                );

                let folder_diff = app.agent_folder_diff_label();
                let diff_h: u16 = if folder_diff.is_some() && agent_inner.height >= 6 {
                    1
                } else {
                    0
                };
                let agent_rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(1),
                        Constraint::Fill(1),
                        Constraint::Length(diff_h),
                        Constraint::Length(queue_h),
                    ])
                    .split(agent_inner);
                let header_row = agent_rows[0];
                let agent_body = agent_rows[1];
                agent_body_area = agent_body;
                let folder_diff_row = agent_rows[2];
                let queue_area = agent_rows[3];

                if agent_pty.is_some() {
                    let pass_label = " Passthrough ";
                    let pass_w = pass_label.chars().count() as u16;
                    let stop_label = "× Stop";
                    let stop_w = stop_label.chars().count() as u16;
                    let header_cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([
                            Constraint::Fill(1),
                            Constraint::Length(pass_w),
                            Constraint::Length(1),
                            Constraint::Length(stop_w),
                        ])
                        .split(header_row);
                    split_panel_with_header(
                        f,
                        header_cols[0],
                        &active_title,
                        None,
                        app.focus == Focus::Agent,
                        &app.settings.theme,
                    );
                    let pass_style = if app.agent_passthrough {
                        Style::default()
                            .fg(app.settings.theme.accent_color.into())
                            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color.into())
                    };
                    f.render_widget(
                        Paragraph::new(Span::styled(pass_label, pass_style)),
                        header_cols[1],
                    );
                    agent_passthrough_hit = header_cols[1];
                    f.render_widget(
                        Paragraph::new(Span::styled(
                            stop_label,
                            Style::default().fg(app.settings.theme.stop_color.into()),
                        )),
                        header_cols[3],
                    );
                    agent_quick_hits.push((header_cols[3], None));

                    agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));
                    if let Some(ref mut pty) = agent_pty {
                        render_pty_widget(
                            f,
                            agent_body,
                            pty,
                            app.focus == Focus::Agent,
                            !app.has_modal_open(),
                            app.settings.theme.muted_color.into(),
                        );
                    }
                } else {
                    split_panel_with_header(
                        f,
                        header_row,
                        &active_title,
                        None,
                        app.focus == Focus::Agent,
                        &app.settings.theme,
                    );
                    agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));

                    let list_area = if let Some(ref err_msg) = app.agent_error {
                        let inner_w = agent_body.width.saturating_sub(2).max(1);
                        let err_h = (wrapped_line_count(err_msg, inner_w) + 2)
                            .min(agent_body.height.saturating_sub(2).max(3))
                            .min(agent_body.height);
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Length(err_h), Constraint::Fill(1)])
                            .split(agent_body);
                        let err_block = Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(app.settings.theme.stop_color.into()))
                            .title(Span::styled(
                                " Error (Esc to dismiss) ",
                                Style::default()
                                    .fg(app.settings.theme.stop_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ));
                        let err_para = Paragraph::new(err_msg.as_str())
                            .block(err_block)
                            .style(Style::default().fg(app.settings.theme.stop_color.into()))
                            .wrap(Wrap { trim: false });
                        f.render_widget(err_para, chunks[0]);
                        chunks[1]
                    } else {
                        agent_body
                    };

                    let active_launchers = app.settings.active_agent_launchers();
                    if app.settings.agent_launchers.is_empty() {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                "  No agent_launchers configured in settings.json",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                            list_area,
                        );
                    } else if active_launchers.is_empty() {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                "  No active agent_launchers (set \"active\": true in settings.json)",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                            list_area,
                        );
                    } else {
                        let selected = app
                            .agent_selected_launcher
                            .min(active_launchers.len() - 1);
                        let content_width = list_area.width.saturating_sub(2) as usize;
                        let items: Vec<ListItem> = active_launchers
                            .iter()
                            .enumerate()
                            .map(|(vis_idx, (real_idx, launcher))| {
                                let available = app
                                    .agent_launcher_available
                                    .get(*real_idx)
                                    .copied()
                                    .unwrap_or(true);
                                let lines = build_agent_launcher_lines(
                                    vis_idx,
                                    launcher,
                                    available,
                                    vis_idx == selected && app.focus == Focus::Agent,
                                    content_width,
                                    &app.settings.theme,
                                );
                                ListItem::new(lines)
                            })
                            .collect();
                        let list = if app.focus == Focus::Agent {
                            List::new(items)
                                .highlight_style(
                                    Style::default()
                                        .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                )
                                .highlight_symbol("› ")
                        } else {
                            List::new(items).highlight_symbol("  ")
                        };
                        let mut state = ListState::default();
                        state.select(Some(selected));
                        f.render_stateful_widget(list, list_area, &mut state);
                        let offset = state.offset();
                        for (slot, (real_idx, _)) in
                            active_launchers.iter().enumerate().skip(offset)
                        {
                            let row_y = list_area.y.saturating_add(((slot - offset) * 2) as u16);
                            if row_y >= list_area.bottom() {
                                break;
                            }
                            let row_h = (list_area.bottom() - row_y).min(2);
                            agent_quick_hits.push((
                                Rect::new(list_area.x, row_y, list_area.width, row_h),
                                Some(*real_idx),
                            ));
                        }
                    }
                }

                if diff_h > 0
                    && let Some(ref diff_text) = folder_diff {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                diff_text.as_str(),
                                Style::default().fg(app.settings.theme.accent_color.into()),
                            )),
                            folder_diff_row,
                        );
                    }

                // 2c. Bottom Agent Message Queue panel
                if queue_area.height > 0 {
                    agent_queue_area = queue_area;
                    let q_active = app.focus == Focus::AgentQueue;
                    let q_border_color = if q_active {
                        app.settings.theme.accent_color
                    } else {
                        app.settings.theme.divider_color
                    };
                    let q_block = Block::default()
                        .borders(Borders::TOP)
                        .border_style(Style::default().fg(q_border_color.into()));
                    let q_inner = q_block.inner(queue_area);
                    f.render_widget(q_block, queue_area);

                    if q_inner.height > 0 {
                        let show_bottom_input =
                            matches!(app.agent_queue_editing, Some(AgentQueueEditMode::Adding));
                        let q_rows = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints(if show_bottom_input {
                                vec![
                                    Constraint::Length(1),
                                    Constraint::Fill(1),
                                    Constraint::Length(1),
                                ]
                            } else {
                                vec![
                                    Constraint::Length(1),
                                    Constraint::Fill(1),
                                    Constraint::Length(0),
                                ]
                            })
                            .split(q_inner);
                        let q_header = q_rows[0];
                        let q_list_area = q_rows[1];
                        let q_input_area = q_rows[2];

                        // Clean Queue header without extra info
                        split_panel_with_header(
                            f,
                            q_header,
                            "LOCAL QUEUE",
                            None,
                            q_active,
                            &app.settings.theme,
                        );

                        // Queue items list or empty hint
                        if q_list_area.height > 0 {
                            agent_queue_list_area = q_list_area;
                            app.agent_queue_viewport_height = q_list_area.height;
                            if app.agent_queue.is_empty() {
                                f.render_widget(
                                    Paragraph::new(Span::styled(
                                        "  Empty",
                                        Style::default().fg(app.settings.theme.muted_color.into()),
                                    )),
                                    q_list_area,
                                );
                            } else {
                                let is_adding = show_bottom_input;
                                let editing_idx = match app.agent_queue_editing {
                                    Some(AgentQueueEditMode::Editing(idx)) => Some(idx),
                                    _ => None,
                                };
                                let sel = app.agent_queue_selected.min(app.agent_queue.len() - 1);
                                let q_items = build_agent_queue_list_items(
                                    &app.agent_queue,
                                    &AgentQueueListParams {
                                        sel,
                                        is_adding,
                                        editing_idx,
                                        edit_input: &app.agent_queue_input,
                                        edit_cursor: app.agent_queue_cursor,
                                        edit_selection: app.agent_queue_selection_range(),
                                        list_width: q_list_area.width,
                                        list_height: q_list_area.height,
                                        q_active,
                                        theme: &app.settings.theme,
                                    },
                                );
                                agent_queue_item_heights =
                                    q_items.iter().map(|item| item.height() as u16).collect();
                                let max_offset = max_list_offset(&q_items, q_list_area.height);
                                let q_list = if q_active && !is_adding && editing_idx.is_none() {
                                    List::new(q_items)
                                        .highlight_style(
                                            Style::default()
                                                .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                        )
                                        .highlight_symbol("› ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                } else if q_active && editing_idx.is_some() {
                                    List::new(q_items)
                                        .highlight_symbol("› ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                } else {
                                    List::new(q_items)
                                        .highlight_symbol("  ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                };
                                if is_adding {
                                    app.agent_queue_list_state.select(None);
                                    *app.agent_queue_list_state.offset_mut() = max_offset;
                                } else if let Some(idx) = editing_idx {
                                    app.agent_queue_list_state
                                        .select(Some(idx.min(app.agent_queue.len() - 1)));
                                    *app.agent_queue_list_state.offset_mut() =
                                        app.agent_queue_list_state.offset().min(max_offset);
                                } else {
                                    app.agent_queue_list_state.select(Some(sel));
                                    *app.agent_queue_list_state.offset_mut() =
                                        app.agent_queue_list_state.offset().min(max_offset);
                                }
                                let mut q_state =
                                    to_ratatui_list_state(&app.agent_queue_list_state);
                                f.render_stateful_widget(q_list, q_list_area, &mut q_state);
                                sync_from_ratatui_list_state(
                                    &mut app.agent_queue_list_state,
                                    &q_state,
                                );
                            }
                        }

                        // Inline input bar at the bottom when adding
                        if show_bottom_input && q_input_area.height > 0 {
                            let input_line = build_queue_input_line(
                                "+ ",
                                &app.agent_queue_input,
                                app.agent_queue_cursor,
                                app.agent_queue_selection_range(),
                                q_input_area.width,
                                q_active,
                                app.settings.theme.accent_color.into(),
                            );
                            f.render_widget(Paragraph::new(input_line), q_input_area);
                        }
                    }
                }
            } else {
                agent_area = Rect::default();
                agent_body_area = Rect::default();
            }

            // 3. Borderless bottom status & shortcuts bar
            let status_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(app.settings.status_left_width_percent),
                    Constraint::Fill(1),
                ])
                .split(root_rows[1]);

            let status_blink = app.should_blink_agent_done(Instant::now());
            let status_style = if status_blink {
                Style::default()
                    .fg(app.settings.theme.accent_color.into())
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else if app.agent_done_notify {
                Style::default()
                    .fg(app.settings.theme.accent_color.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.settings.theme.status_color.into())
            };
            let status_left = Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(app.status_msg.as_str(), status_style),
            ]));
            f.render_widget(status_left, status_cols[0]);

            let shortcuts = Paragraph::new(format_status_bar_right(
                &app.settings.shortcuts,
                &app.settings.theme,
                app.focus,
                app.agent_passthrough,
                app.agent_active_launcher.is_some(),
                app.agent_queue_editing.is_some(),
                app.selected_file_is_markdown(),
            ))
            .alignment(Alignment::Right);
            f.render_widget(shortcuts, status_cols[1]);
            if app.is_agent_passthrough_active() {
                status_passthrough_hit = status_cols[1];
            }

            if app.editing_file.is_some()
                || app.commit_popup
                || app.confirm_revert.is_some()
                || app.confirm_push.is_some()
                || app.confirm_history_reset.is_some()
                || app.tag_modal.is_some()
                || app.confirm_agent_queue_delete.is_some()
                || app.worktree_modal.is_some()
                || app.project_modal.is_some()
                || app.terminal_commands_modal.is_some()
                || app.branch_diff_modal.is_some()
                || app.commit_detail_modal.is_some()
                || app.markdown_preview_modal.is_some()
                || app.palette_open
            {
                dim_background(f);
            }

            // Floating quick editor popup
            if let Some(ref path) = app.editing_file {
                let area = centered_rect(
                    app.settings.editor_width_percent,
                    app.settings.editor_height_percent,
                    f.area(),
                );
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let tab_size = app.settings.tab_size;
                let (cur_row, cur_col) =
                    line_col_from_offset(&app.editor_buf, app.editor_cursor, tab_size);
                let total_lines = app.editor_buf.split('\n').count();
                let indent_label = if app.settings.insert_spaces {
                    format!("Spaces: {tab_size}")
                } else {
                    format!("Tab: {tab_size}")
                };
                let is_dirty = app.editor_buf != app.editor_orig_buf;
                let title = if is_dirty {
                    format!("EDITING · {path} *")
                } else {
                    format!("EDITING · {path}")
                };
                let sel_range = app.editor_selection_range();
                let sel_info = sel_range
                    .map(|(s, e)| format!("  ·  {} sel", app.editor_buf[s..e].chars().count()))
                    .unwrap_or_default();
                let bottom_info = format!(
                    " Ln {}/{total_lines}, Col {}{sel_info}  ·  {indent_label} ",
                    cur_row + 1,
                    cur_col + 1
                );
                let is_settings_file = app.is_settings_file_path(Path::new(path));
                let active_err = app
                    .editor_validation_errors
                    .iter()
                    .find(|e| e.line == cur_row + 1)
                    .or_else(|| app.editor_validation_errors.first());
                let (bottom_left_text, bottom_left_style) = if let Some(err) = active_err {
                    let extra = app.editor_validation_errors.len().saturating_sub(1);
                    let suffix = if extra > 0 {
                        format!(" (+{extra} more)")
                    } else {
                        String::new()
                    };
                    (
                        format!(" L{}: {}{} ", err.line, err.message, suffix),
                        Style::default()
                            .fg(app.settings.theme.stop_color.into())
                            .add_modifier(Modifier::BOLD),
                    )
                } else if is_settings_file {
                    (
                        " Settings OK · Ctrl+S: save | Ctrl+F: find | Ctrl+G: line ".to_string(),
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    )
                } else {
                    (
                        " Ctrl+F: find | F3: next | Ctrl+G: line ".to_string(),
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    )
                };
                let block = popup_block(
                    &title,
                    None,
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                )
                .title_bottom(
                    Line::from(Span::styled(bottom_left_text, bottom_left_style))
                        .alignment(Alignment::Left),
                )
                .title_bottom(
                    Line::from(Span::styled(
                        bottom_info,
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    ))
                    .alignment(Alignment::Right),
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                let (body_area, prompt_area) =
                    if app.editor_prompt != EditorPrompt::None && inner.height > 1 {
                        let rows = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Min(1), Constraint::Length(1)])
                            .split(inner);
                        (rows[0], Some(rows[1]))
                    } else {
                        (inner, None)
                    };

                let digits = total_lines.max(1).to_string().len();
                let gutter_w = editor_gutter_width(total_lines).min(body_area.width);
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Length(gutter_w), Constraint::Min(0)])
                    .split(body_area);
                let gutter_area = cols[0];
                editor_inner_area = cols[1];

                app.editor_scroll.0 = app
                    .editor_scroll
                    .0
                    .min(max_vertical_scroll(total_lines, editor_inner_area.height));

                let gutter_lines: Vec<Line> = (0..total_lines)
                    .map(|idx| {
                        let has_error = app
                            .editor_validation_errors
                            .iter()
                            .any(|e| e.line == idx + 1);
                        let style = if has_error {
                            Style::default()
                                .fg(app.settings.theme.stop_color.into())
                                .add_modifier(Modifier::BOLD)
                        } else if idx == cur_row {
                            Style::default()
                                .fg(app.settings.theme.accent_color.into())
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(app.settings.theme.muted_color.into())
                        };
                        Line::from(Span::styled(
                            format!(" {:>width$} ", idx + 1, width = digits),
                            style,
                        ))
                    })
                    .collect();
                let gutter = Paragraph::new(gutter_lines).scroll((app.editor_scroll.0, 0));
                f.render_widget(gutter, gutter_area);

                let mut line_start_offset = 0usize;
                let editor_lines: Vec<Line> = app
                    .editor_buf
                    .split('\n')
                    .enumerate()
                    .map(|(idx, line)| {
                        let line_end_offset = line_start_offset + line.len();
                        let line_sel = sel_range.and_then(|(s, e)| {
                            if e <= line_start_offset || s > line_end_offset {
                                None
                            } else if s == line_end_offset && e > line_end_offset {
                                Some((line.len(), line.len() + 1))
                            } else {
                                let ls = s.saturating_sub(line_start_offset).min(line.len());
                                let le = if e > line_end_offset {
                                    line.len() + 1
                                } else {
                                    (e - line_start_offset).min(line.len())
                                };
                                if ls < le { Some((ls, le)) } else { None }
                            }
                        });
                        line_start_offset = line_end_offset + 1;
                        let has_error = app
                            .editor_validation_errors
                            .iter()
                            .any(|e| e.line == idx + 1);
                        let rendered = highlight_editor_line_with_selection(
                            line,
                            &app.editor_search_query,
                            line_sel,
                            tab_size,
                            &app.settings.theme,
                        );
                        if has_error {
                            rendered.style(Style::default().fg(app.settings.theme.stop_color.into()))
                        } else {
                            rendered
                        }
                    })
                    .collect();
                let editor = Paragraph::new(editor_lines).scroll(app.editor_scroll);
                f.render_widget(editor, editor_inner_area);

                let cursor_visible = app.editor_cursor_blink.elapsed().as_millis() % 1000 < 530;
                if let Some(p_area) = prompt_area {
                    let prefix = match app.editor_prompt {
                        EditorPrompt::GotoLine => "Go to line: ",
                        EditorPrompt::Search => "Find: ",
                        EditorPrompt::ConfirmSave => {
                            "Save changes? (y/Enter: yes | n: no | Esc: cancel) "
                        }
                        EditorPrompt::None => "",
                    };
                    let prefix_w = (prefix.chars().count() as u16).min(p_area.width);
                    let label_rect = Rect::new(p_area.x, p_area.y, prefix_w, p_area.height);
                    let val_rect = Rect::new(
                        p_area.x + prefix_w,
                        p_area.y,
                        p_area.width.saturating_sub(prefix_w),
                        p_area.height,
                    );
                    let cursor_byte = clamp_char_boundary(
                        &app.editor_prompt_input,
                        app.editor_prompt_cursor,
                    );
                    let cursor_chars = app.editor_prompt_input[..cursor_byte].chars().count();
                    let max_w = val_rect.width.max(1) as usize;
                    let scroll_x = cursor_chars.saturating_sub(max_w.saturating_sub(1));
                    f.render_widget(
                        Paragraph::new(Line::from(Span::styled(
                            prefix,
                            Style::default()
                                .fg(app.settings.theme.accent_color.into())
                                .add_modifier(Modifier::BOLD),
                        ))),
                        label_rect,
                    );
                    f.render_widget(
                        Paragraph::new(Line::from(app.editor_prompt_input.as_str()))
                            .scroll((0, scroll_x as u16)),
                        val_rect,
                    );
                    let px = val_rect.x + (cursor_chars.saturating_sub(scroll_x)) as u16;
                    if cursor_visible && px < val_rect.right() {
                        f.set_cursor_position(Position::new(px, val_rect.y));
                    }
                } else if editor_inner_area.width > 0 && editor_inner_area.height > 0 {
                    let scroll_y = app.editor_scroll.0 as usize;
                    let scroll_x = app.editor_scroll.1 as usize;
                    let vh = editor_inner_area.height as usize;
                    let vw = editor_inner_area.width as usize;
                    if cursor_visible
                        && cur_row >= scroll_y
                        && cur_row < scroll_y + vh
                        && cur_col >= scroll_x
                        && cur_col < scroll_x + vw
                    {
                        let cx = editor_inner_area.x + (cur_col - scroll_x) as u16;
                        let cy = editor_inner_area.y + (cur_row - scroll_y) as u16;
                        f.set_cursor_position(Position::new(cx, cy));
                    }
                }
            } else {
                editor_inner_area = Rect::default();
            }

            // Commit popup
            if app.commit_popup {
                let mut area = centered_rect(
                    app.settings.commit_width_percent,
                    app.settings.commit_height_percent,
                    f.area(),
                );
                area.height = area.height.max(5).min(f.area().height);
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let block = popup_block(
                    "COMMIT MESSAGE",
                    Some("F8: push after commit | Enter: commit | Esc: cancel"),
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                if inner.width > 0 && inner.height > 0 {
                    let (input_area, opt_checkbox_area) = if inner.height >= 2 {
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Min(1), Constraint::Length(1)])
                            .split(inner);
                        (chunks[0], Some(chunks[1]))
                    } else {
                        (inner, None)
                    };

                    let w = input_area.width.max(1) as usize;
                    let h = input_area.height.max(1) as usize;
                    let cursor_byte = clamp_char_boundary(&app.commit_msg, app.commit_cursor);
                    let char_count = app.commit_msg[..cursor_byte].chars().count();
                    let cur_row = char_count / w;
                    let cur_col = char_count % w;
                    let scroll_y = cur_row.saturating_sub(h.saturating_sub(1));
                    commit_input_area = input_area;
                    commit_input_scroll_y = scroll_y;

                    let commit_lines =
                        build_char_wrapped_lines(&app.commit_msg, w, app.commit_selection_range());
                    let input = Paragraph::new(commit_lines).scroll((scroll_y as u16, 0));
                    f.render_widget(input, input_area);

                    if !app.palette_open {
                        let cx = input_area.x + cur_col as u16;
                        let cy = input_area.y + (cur_row - scroll_y) as u16;
                        if cx < input_area.right() && cy < input_area.bottom() {
                            f.set_cursor_position(Position::new(cx, cy));
                        }
                    }

                    if let Some(cb_area) = opt_checkbox_area {
                        commit_push_checkbox_hit = cb_area;
                        let (mark, style) = if app.commit_and_push {
                            (
                                "[x] Push after commit",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Push after commit",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )
                        };
                        f.render_widget(Paragraph::new(Line::from(Span::styled(mark, style))), cb_area);
                    }
                }
            }

            // Revert confirmation popup
            if let Some(ref target) = app.confirm_revert {
                let prompt_text = match target {
                    RevertTarget::File(path) => format!("Discard changes to \"{path}\"?"),
                    RevertTarget::All => format!(
                        "Discard ALL changes ({} {})?",
                        app.files.len(),
                        if app.files.len() == 1 {
                            "file"
                        } else {
                            "files"
                        }
                    ),
                };
                let h = 4 + wrapped_text_height(&prompt_text, 56);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(56, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let confirm_box = confirm_p.block(popup_block(
                    "REVERT CHANGES",
                    Some("y / Enter: confirm | n / Esc: cancel"),
                    app.settings.theme.stop_color,
                    app.settings.theme.muted_color,
                ));
                f.render_widget(confirm_box, area);
            }

            // History reset confirmation popup
            if let Some(ref target) = app.confirm_history_reset {
                let short = &target.hash[..target.hash.len().min(7)];
                let (title, border_color, prompt_text) = match target.mode {
                    HistoryResetMode::Soft => (
                        "GIT SOFT RESET",
                        app.settings.theme.accent_color,
                        format!(
                            "Soft reset HEAD to {short} (\"{}\")?\nKeeps working tree and staged changes.",
                            target.summary
                        ),
                    ),
                    HistoryResetMode::Hard => (
                        "GIT HARD RESET",
                        app.settings.theme.stop_color,
                        format!(
                            "Hard reset HEAD to {short} (\"{}\")?\nDiscards all staged and tracked changes!",
                            target.summary
                        ),
                    ),
                };
                let h = 4 + wrapped_text_height(&prompt_text, 60);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(60, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let confirm_box = confirm_p.block(popup_block(
                    title,
                    Some("y / Enter: confirm | n / Esc: cancel"),
                    border_color,
                    app.settings.theme.muted_color,
                ));
                f.render_widget(confirm_box, area);
            }

            // Add tag popup
            if let Some(ref modal) = app.tag_modal {
                let short = &modal.hash[..modal.hash.len().min(7)];
                let commit_info = format!("Commit: {short} {}", modal.summary);
                let commit_h = wrapped_text_height(&commit_info, 64).clamp(1, 2);
                let commit_p = Paragraph::new(Line::from(Span::styled(
                    commit_info,
                    Style::default().fg(app.settings.theme.muted_color.into()),
                )))
                .wrap(Wrap { trim: false });
                let last_tag_h: u16 = if modal.last_annotated_tag.is_some() { 1 } else { 0 };
                let area = centered_fixed_rect(64, 10 + commit_h + last_tag_h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let block = popup_block(
                    "ADD TAG",
                    Some("Tab: field | F8: push tag | Enter: create | Esc: cancel"),
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                if inner.width > 0 && inner.height > 0 {
                    let mut constraints = vec![Constraint::Length(commit_h)];
                    if modal.last_annotated_tag.is_some() {
                        constraints.push(Constraint::Length(1));
                    }
                    constraints.extend([
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Length(1),
                    ]);
                    let chunks = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints(constraints)
                        .split(inner);

                    f.render_widget(commit_p, chunks[0]);
                    let base_idx = if let Some(ref last_tag) = modal.last_annotated_tag {
                        f.render_widget(
                            Paragraph::new(Line::from(vec![
                                Span::styled(
                                    "Last annotated tag: ",
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                ),
                                Span::styled(
                                    last_tag.as_str(),
                                    Style::default().fg(app.settings.theme.accent_color.into()),
                                ),
                            ])),
                            chunks[1],
                        );
                        2
                    } else {
                        1
                    };

                    // chunks[base_idx] is spacer
                    let name_area = chunks[base_idx + 1];
                    let msg_area = chunks[base_idx + 3];
                    let cb_area = chunks[base_idx + 5];

                    tag_name_field_hit = name_area;
                    tag_message_field_hit = msg_area;

                    let name_prefix = "Tag: ";
                    let name_prefix_style = if modal.active_field == TagModalField::Name {
                        Style::default()
                            .fg(app.settings.theme.accent_color.into())
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color.into())
                    };
                    let name_prefix_w = (name_prefix.chars().count() as u16).min(name_area.width);
                    let name_label_rect =
                        Rect::new(name_area.x, name_area.y, name_prefix_w, name_area.height);
                    let name_val_rect = Rect::new(
                        name_area.x + name_prefix_w,
                        name_area.y,
                        name_area.width.saturating_sub(name_prefix_w),
                        name_area.height,
                    );
                    let max_name_w = name_val_rect.width.max(1) as usize;
                    let name_cursor_byte =
                        clamp_char_boundary(&modal.tag_name, modal.name_cursor);
                    let name_cursor_chars = modal.tag_name[..name_cursor_byte].chars().count();
                    let name_scroll = name_cursor_chars.saturating_sub(max_name_w.saturating_sub(1));
                    tag_name_input_area = name_val_rect;
                    tag_name_scroll_x = name_scroll;
                    f.render_widget(
                        Paragraph::new(Line::from(Span::styled(name_prefix, name_prefix_style))),
                        name_label_rect,
                    );
                    let name_sel = if modal.active_field == TagModalField::Name {
                        modal.field_selection_range(TagModalField::Name)
                    } else {
                        None
                    };
                    let name_val_line = build_selected_line_slice(
                        &modal.tag_name,
                        0,
                        modal.tag_name.len(),
                        name_sel,
                    );
                    f.render_widget(
                        Paragraph::new(name_val_line).scroll((0, name_scroll as u16)),
                        name_val_rect,
                    );

                    let msg_prefix = "Message (optional): ";
                    let msg_prefix_style = if modal.active_field == TagModalField::Message {
                        Style::default()
                            .fg(app.settings.theme.accent_color.into())
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color.into())
                    };
                    let msg_prefix_w = (msg_prefix.chars().count() as u16).min(msg_area.width);
                    let msg_label_rect =
                        Rect::new(msg_area.x, msg_area.y, msg_prefix_w, msg_area.height);
                    let msg_val_rect = Rect::new(
                        msg_area.x + msg_prefix_w,
                        msg_area.y,
                        msg_area.width.saturating_sub(msg_prefix_w),
                        msg_area.height,
                    );
                    let max_msg_w = msg_val_rect.width.max(1) as usize;
                    let msg_cursor_byte =
                        clamp_char_boundary(&modal.tag_message, modal.message_cursor);
                    let msg_cursor_chars = modal.tag_message[..msg_cursor_byte].chars().count();
                    let msg_scroll = msg_cursor_chars.saturating_sub(max_msg_w.saturating_sub(1));
                    tag_message_input_area = msg_val_rect;
                    tag_message_scroll_x = msg_scroll;
                    f.render_widget(
                        Paragraph::new(Line::from(Span::styled(msg_prefix, msg_prefix_style))),
                        msg_label_rect,
                    );
                    let msg_sel = if modal.active_field == TagModalField::Message {
                        modal.field_selection_range(TagModalField::Message)
                    } else {
                        None
                    };
                    let msg_val_line = build_selected_line_slice(
                        &modal.tag_message,
                        0,
                        modal.tag_message.len(),
                        msg_sel,
                    );
                    f.render_widget(
                        Paragraph::new(msg_val_line).scroll((0, msg_scroll as u16)),
                        msg_val_rect,
                    );

                    if !app.palette_open {
                        let (cx, cy, rect) = match modal.active_field {
                            TagModalField::Name => (
                                name_val_rect.x
                                    + (name_cursor_chars.saturating_sub(name_scroll)) as u16,
                                name_val_rect.y,
                                name_val_rect,
                            ),
                            TagModalField::Message => (
                                msg_val_rect.x
                                    + (msg_cursor_chars.saturating_sub(msg_scroll)) as u16,
                                msg_val_rect.y,
                                msg_val_rect,
                            ),
                        };
                        if cx < rect.right() && cy < rect.bottom() {
                            f.set_cursor_position(Position::new(cx, cy));
                        }
                    }

                    if cb_area.height > 0 {
                        tag_push_checkbox_hit = cb_area;
                        let (mark, style) = if modal.push_tag {
                            (
                                "[x] Push tag to remote",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Push tag to remote",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )
                        };
                        f.render_widget(
                            Paragraph::new(Line::from(Span::styled(mark, style))),
                            cb_area,
                        );
                    }
                }
            }

            // Push confirmation popup
            if let Some(ref prompt_text) = app.confirm_push {
                let prompt_h = wrapped_text_height(prompt_text.as_str(), 64).max(1);
                let prompt_p = Paragraph::new(prompt_text.as_str()).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(64, 4 + prompt_h + 2, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let border_color = if app.push_force_with_lease {
                    app.settings.theme.stop_color
                } else {
                    app.settings.theme.accent_color
                };
                let block = popup_block(
                    "GIT PUSH",
                    Some("F8: force-with-lease | y / Enter: confirm | n / Esc: cancel"),
                    border_color,
                    app.settings.theme.muted_color,
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                if inner.width > 0 && inner.height > 0 {
                    let (prompt_area, opt_checkbox_area) = if inner.height >= 3 {
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([
                                Constraint::Min(1),
                                Constraint::Length(1),
                                Constraint::Length(1),
                            ])
                            .split(inner);
                        (chunks[0], Some(chunks[2]))
                    } else if inner.height >= 2 {
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Min(1), Constraint::Length(1)])
                            .split(inner);
                        (chunks[0], Some(chunks[1]))
                    } else {
                        (inner, None)
                    };

                    f.render_widget(prompt_p, prompt_area);

                    if let Some(cb_area) = opt_checkbox_area {
                        push_force_checkbox_hit = cb_area;
                        let (mark, style) = if app.push_force_with_lease {
                            (
                                "[x] Force push (--force-with-lease)",
                                Style::default()
                                    .fg(app.settings.theme.stop_color.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Force push (--force-with-lease)",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )
                        };
                        f.render_widget(
                            Paragraph::new(Line::from(Span::styled(mark, style))),
                            cb_area,
                        );
                    }
                }
            }

            // Agent queue delete/clear confirmation popup
            if let Some(ref target) = app.confirm_agent_queue_delete {
                let (title, prompt_text) = match target {
                    AgentQueueDeleteTarget::Selected { preview, .. } => {
                        let snippet: String = if preview.chars().count() > 100 {
                            let mut s: String = preview.chars().take(97).collect();
                            s.push_str("...");
                            s
                        } else {
                            preview.clone()
                        };
                        (
                            "REMOVE QUEUED MESSAGE",
                            format!("Remove queued message \"{snippet}\"?"),
                        )
                    }
                    AgentQueueDeleteTarget::All(count) => (
                        "CLEAR AGENT QUEUE",
                        format!(
                            "Clear ALL queued messages ({count} {})?",
                            if *count == 1 { "message" } else { "messages" }
                        ),
                    ),
                };
                let h = 4 + wrapped_text_height(&prompt_text, 56);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(56, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let confirm_box = confirm_p.block(popup_block(
                    title,
                    Some("y / Enter: confirm | n / Esc: cancel"),
                    app.settings.theme.stop_color,
                    app.settings.theme.muted_color,
                ));
                f.render_widget(confirm_box, area);
            }

            // Worktrees modal popup
            if let Some(ref modal) = app.worktree_modal {
                match &modal.mode {
                    WorktreeModalMode::List => {
                        let area = centered_rect(72, 60, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let title = if app.pending_worktree_list.is_some() {
                            if modal.entries.is_empty() {
                                "GIT WORKTREES (loading...)"
                            } else {
                                "GIT WORKTREES (checking status...)"
                            }
                        } else {
                            "GIT WORKTREES"
                        };
                        let block = popup_block(
                            title,
                            Some("Ctrl+O: new window | Ctrl+D / Del: delete | Ctrl+R: refresh"),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        let has_err = modal.error.is_some();
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints(if has_err {
                                vec![
                                    Constraint::Length(2),
                                    Constraint::Fill(1),
                                    Constraint::Length(2),
                                ]
                            } else {
                                vec![Constraint::Length(2), Constraint::Fill(1)]
                            })
                            .split(inner);

                        let query_widget = Paragraph::new(Line::from(vec![
                            Span::styled(
                                "› ",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color.into()),
                            ),
                        );
                        f.render_widget(query_widget, chunks[0]);

                        let filtered = modal.filtered_entries();
                        let items: Vec<ListItem> = if filtered.is_empty() {
                            let empty_label =
                                if modal.entries.is_empty() && app.pending_worktree_list.is_some() {
                                    "  Loading worktrees..."
                                } else {
                                    "  No matching worktrees"
                                };
                            vec![ListItem::new(Span::styled(
                                empty_label,
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ))]
                        } else {
                            filtered
                                .iter()
                                .map(|entry| {
                                    let mut spans = Vec::new();
                                    if entry.is_current {
                                        spans.push(Span::styled(
                                            "[CURRENT] ",
                                            Style::default()
                                                .fg(app.settings.theme.accent_color.into())
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    } else if entry.is_main {
                                        spans.push(Span::styled(
                                            "[MAIN] ",
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        entry.branch.clone(),
                                        Style::default().add_modifier(Modifier::BOLD),
                                    ));
                                    if entry.is_dirty {
                                        spans.push(Span::styled(
                                            " [dirty]",
                                            Style::default().fg(app.settings.theme.stop_color.into()),
                                        ));
                                    }
                                    if entry.is_locked {
                                        spans.push(Span::styled(
                                            " [locked]",
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    if entry.is_prunable {
                                        spans.push(Span::styled(
                                            " [prunable]",
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        format!("  {}", entry.path.display()),
                                        Style::default().fg(app.settings.theme.muted_color.into()),
                                    ));
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg.into())
                                    .fg(app.settings.theme.palette_select_fg.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                            .highlight_symbol("› ");
                        let mut state = ListState::default();
                        if !filtered.is_empty() {
                            state.select(Some(modal.selected.min(filtered.len() - 1)));
                        }
                        f.render_stateful_widget(list, chunks[1], &mut state);

                        if let Some(ref err) = modal.error {
                            let err_line = Paragraph::new(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        }
                    }
                    WorktreeModalMode::ConfirmUnsavedSwitch { target_path } => {
                        let area = centered_rect(60, 22, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let file_name = app.editing_file.as_deref().unwrap_or("current file");
                        let mut lines = vec![
                            Line::from(format!(
                                "Unsaved changes in \"{file_name}\" before switching to:"
                            )),
                            Line::from(Span::styled(
                                target_path.display().to_string(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                        ];
                        if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            )));
                        }
                        let confirm_box =
                            Paragraph::new(lines)
                                .wrap(Wrap { trim: false })
                                .block(popup_block(
                                    "UNSAVED CHANGES",
                                    Some("s: save & switch | d: discard & switch | Esc: cancel"),
                                    app.settings.theme.accent_color,
                                    app.settings.theme.muted_color,
                                ));
                        f.render_widget(confirm_box, area);
                    }
                    WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } => {
                        let is_deleting = app.pending_worktree_delete.is_some();
                        let mut lines = vec![
                            Line::from(format!("Remove worktree \"{}\"?", target.branch)),
                            Line::from(Span::styled(
                                target.path.display().to_string(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                        ];
                        if target.is_dirty {
                            lines.push(Line::from(Span::styled(
                                "Warning: worktree has uncommitted changes!",
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            )));
                        }
                        lines.push(Line::from(format!(
                            "[f] Force remove (--force): {}",
                            if *force { "ON" } else { "OFF" }
                        )));
                        if let Some(ref b) = target.branch_ref {
                            lines.push(Line::from(format!(
                                "[b] Also delete branch '{b}': {}",
                                if *delete_branch { "ON" } else { "OFF" }
                            )));
                        }
                        if is_deleting {
                            lines.push(Line::from(Span::styled(
                                "Removing worktree...",
                                Style::default().fg(app.settings.theme.accent_color.into()),
                            )));
                        } else if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            )));
                        }
                        let h = 4 + wrapped_lines_height(&lines, 64);
                        let area = centered_fixed_rect(64, h, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let footer = if is_deleting {
                            "Removing worktree... | Esc: close"
                        } else {
                            "y / Enter: confirm | n / Esc: cancel"
                        };
                        let confirm_box =
                            Paragraph::new(lines)
                                .wrap(Wrap { trim: false })
                                .block(popup_block(
                                    "DELETE WORKTREE",
                                    Some(footer),
                                    app.settings.theme.stop_color,
                                    app.settings.theme.muted_color,
                                ));
                        f.render_widget(confirm_box, area);
                    }
                }
            }

            // Branch diff (PR preview) modal popup
            branch_diff_files_area = Rect::default();
            branch_diff_list_area = Rect::default();
            branch_diff_pane_area = Rect::default();
            branch_diff_body_area = Rect::default();
            if let Some(ref mut modal) = app.branch_diff_modal {
                match &modal.mode {
                    BranchDiffModalMode::View => {
                        let area = centered_rect(90, 82, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let title = diff_modal_title(
                            &modal.source,
                            &modal.current_branch,
                            &modal.target_branch,
                            app.settings.diff_ignore_whitespace,
                        );
                        let wrap_hint = if modal.diff_wrap {
                            "w: wrap [on]"
                        } else {
                            "w: wrap [off]"
                        };
                        let md_hint = if modal
                            .selected_entry()
                            .is_some_and(|e| is_markdown_path(&e.path))
                        {
                            " | p: preview .md"
                        } else {
                            ""
                        };
                        let (hints, empty_msg) = match modal.source {
                            DiffPreviewSource::BranchVsTarget => (
                                format!(
                                    "Tab: pane | t: target branch | r: refresh | {wrap_hint}{md_hint}"
                                ),
                                "  No changes vs target branch",
                            ),
                            DiffPreviewSource::CommitVsParent { .. } => (
                                format!("Tab: pane | r: refresh | {wrap_hint}{md_hint}"),
                                "  No changes in commit",
                            ),
                            DiffPreviewSource::CommitVsWorkingTree { .. } => (
                                format!("Tab: pane | r: refresh | {wrap_hint}{md_hint}"),
                                "  No changes vs working tree",
                            ),
                        };
                        let block = popup_block(
                            &title,
                            Some(&hints),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        let body_area = if let Some(ref err) = modal.error {
                            let vchunks = Layout::default()
                                .direction(Direction::Vertical)
                                .constraints([Constraint::Fill(1), Constraint::Length(2)])
                                .split(inner);
                            f.render_widget(
                                Paragraph::new(Span::styled(
                                    err.as_str(),
                                    Style::default().fg(app.settings.theme.stop_color.into()),
                                ))
                                .wrap(Wrap { trim: false }),
                                vchunks[1],
                            );
                            vchunks[0]
                        } else {
                            inner
                        };

                        let panes = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
                            .split(body_area);
                        branch_diff_files_area = panes[0];
                        branch_diff_pane_area = panes[1];

                        // Left pane: changed files list (minimalist, right divider only)
                        let left_container = Block::default()
                            .borders(Borders::RIGHT)
                            .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                            .padding(Padding::new(0, 1, 0, 0));
                        let left_inner = left_container.inner(panes[0]);
                        f.render_widget(left_container, panes[0]);

                        let left_chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Length(1), Constraint::Fill(1)])
                            .split(left_inner);
                        branch_diff_list_area = left_chunks[1];

                        f.render_widget(
                            Paragraph::new(files_summary_line(
                                modal.files.len(),
                                DiffStats {
                                    insertions: modal.total_insertions,
                                    deletions: modal.total_deletions,
                                },
                                &app.settings.theme,
                            )),
                            left_chunks[0],
                        );

                        let file_items: Vec<ListItem> = if modal.files.is_empty() {
                            vec![ListItem::new(Span::styled(
                                empty_msg,
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ))]
                        } else {
                            modal
                                .files
                                .iter()
                                .enumerate()
                                .map(|(idx, entry)| {
                                    let is_active_sel = modal.focus == BranchDiffFocus::Files
                                        && idx == modal.selected_file.min(modal.files.len() - 1);
                                    if is_active_sel {
                                        ListItem::new(Line::from(format!(
                                            "{} {} · +{} -{}",
                                            entry.badge,
                                            entry.path,
                                            entry.insertions,
                                            entry.deletions
                                        )))
                                    } else {
                                        let badge_color = match entry.badge {
                                            'A' => app.settings.theme.diff_add_color,
                                            'D' => app.settings.theme.diff_del_color,
                                            'M' => app.settings.theme.accent_color,
                                            _ => app.settings.theme.diff_hunk_color,
                                        };
                                        let mut spans = vec![
                                            Span::styled(
                                                format!("{} ", entry.badge),
                                                Style::default()
                                                    .fg(badge_color.into())
                                                    .add_modifier(Modifier::BOLD),
                                            ),
                                            Span::raw(entry.path.clone()),
                                        ];
                                        spans.extend(diff_stat_spans(
                                            DiffStats {
                                                insertions: entry.insertions,
                                                deletions: entry.deletions,
                                            },
                                            &app.settings.theme,
                                        ));
                                        ListItem::new(Line::from(spans))
                                    }
                                })
                                .collect()
                        };
                        let files_list = List::new(file_items)
                            .highlight_style(if modal.focus == BranchDiffFocus::Files {
                                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                            } else {
                                Style::default().add_modifier(Modifier::BOLD)
                            })
                            .highlight_symbol("› ");
                        if !modal.files.is_empty() {
                            modal
                                .files_list_state
                                .select(Some(modal.selected_file.min(modal.files.len() - 1)));
                        } else {
                            modal.files_list_state.select(None);
                        }
                        let mut files_state = to_ratatui_list_state(&modal.files_list_state);
                        f.render_stateful_widget(files_list, left_chunks[1], &mut files_state);
                        sync_from_ratatui_list_state(&mut modal.files_list_state, &files_state);

                        // Right pane: selected file diff (minimalist, no box border or duplicate header)
                        let right_container = Block::default().padding(Padding::new(1, 0, 0, 0));
                        let right_inner = right_container.inner(panes[1]);
                        branch_diff_body_area = right_inner;
                        f.render_widget(right_container, panes[1]);
                        modal.diff_viewport_height = right_inner.height;
                        modal.diff_viewport_width = right_inner.width;
                        modal.clamp_diff_scroll();

                        let diff_lines = modal
                            .selected_entry()
                            .map(|e| {
                                if modal.diff_wrap {
                                    wrap_diff_lines(&e.diff_lines, right_inner.width)
                                } else {
                                    e.diff_lines.clone()
                                }
                            })
                            .unwrap_or_else(|| {
                                vec![StyledLine::styled(
                                    "Select a file to inspect its diff",
                                    TextStyle::new().fg(app.settings.theme.muted_color),
                                )]
                            });
                        let diff_para = Paragraph::new(to_ratatui_lines(&diff_lines)).scroll((
                            modal.diff_scroll_y,
                            if modal.diff_wrap {
                                0
                            } else {
                                modal.diff_scroll_x
                            },
                        ));
                        f.render_widget(diff_para, right_inner);
                    }
                    BranchDiffModalMode::SelectTarget {
                        query,
                        branches,
                        selected,
                    } => {
                        let area = centered_rect(60, 55, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let title = format!(
                            "SELECT TARGET BRANCH (current: {})",
                            modal.current_branch
                        );
                        let block = popup_block(
                            &title,
                            Some("Enter: compare against branch | Esc: back"),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Length(2), Constraint::Fill(1)])
                            .split(inner);

                        let query_widget = Paragraph::new(Line::from(vec![
                            Span::styled(
                                "› ",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color.into()),
                            ),
                        );
                        f.render_widget(query_widget, chunks[0]);

                        let filtered =
                            BranchDiffModalState::filtered_target_branches(query, branches);
                        let items: Vec<ListItem> = if filtered.is_empty() {
                            vec![ListItem::new(Span::styled(
                                "  No matching branches",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ))]
                        } else {
                            filtered
                                .iter()
                                .map(|b| {
                                    let mut spans = vec![Span::raw((*b).clone())];
                                    if *b == &modal.target_branch {
                                        spans.push(Span::styled(
                                            "  [ACTIVE]",
                                            Style::default()
                                                .fg(app.settings.theme.accent_color.into())
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    }
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };
                        let list = List::new(items).highlight_style(
                            Style::default()
                                .bg(app.settings.theme.palette_select_bg.into())
                                .fg(app.settings.theme.palette_select_fg.into())
                                .add_modifier(Modifier::BOLD),
                        );
                        let mut state = ListState::default();
                        if !filtered.is_empty() {
                            state.select(Some((*selected).min(filtered.len() - 1)));
                        }
                        f.render_stateful_widget(list, chunks[1], &mut state);
                    }
                }
            }

            // Commit detail modal popup
            commit_detail_meta_area = Rect::default();
            commit_detail_body_area = Rect::default();
            if let Some(ref mut modal) = app.commit_detail_modal {
                let area = centered_rect(72, 65, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let short_hash = &modal.hash[..modal.hash.len().min(7)];
                let title = format!("COMMIT {short_hash}");
                let hint = if modal.wrap {
                    "c: copy hash | w: wrap [on]"
                } else {
                    "c: copy hash | w: wrap [off]"
                };
                let block = popup_block(
                    &title,
                    Some(hint),
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(3), Constraint::Fill(1)])
                    .split(inner);
                commit_detail_meta_area = Rect::new(
                    chunks[0].x,
                    chunks[0].y,
                    chunks[0].width,
                    chunks[0].height.saturating_sub(1),
                );
                commit_detail_body_area = chunks[1];

                let meta_lines = vec![
                    Line::from(vec![
                        Span::styled(
                            "Author: ",
                            Style::default().fg(app.settings.theme.status_color.into()),
                        ),
                        Span::styled(
                            modal.author.as_str(),
                            Style::default().fg(app.settings.theme.fg_color.into()),
                        ),
                        Span::styled(
                            "   Date: ",
                            Style::default().fg(app.settings.theme.status_color.into()),
                        ),
                        Span::styled(
                            modal.date.as_str(),
                            Style::default().fg(app.settings.theme.fg_color.into()),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled(
                            "Branch: ",
                            Style::default().fg(app.settings.theme.status_color.into()),
                        ),
                        Span::styled(
                            modal.branch.as_str(),
                            Style::default().fg(app.settings.theme.accent_color.into()),
                        ),
                        Span::styled(
                            "   Hash: ",
                            Style::default().fg(app.settings.theme.status_color.into()),
                        ),
                        Span::styled(
                            modal.hash.as_str(),
                            Style::default().fg(app.settings.theme.fg_color.into()),
                        ),
                    ]),
                ];
                let meta_widget = Paragraph::new(meta_lines).block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into())),
                );
                f.render_widget(meta_widget, chunks[0]);

                if modal.wrap {
                    let total_lines = wrapped_line_count(&modal.message, chunks[1].width);
                    modal.max_scroll_y = total_lines.saturating_sub(chunks[1].height);
                    modal.max_scroll_x = 0;
                    modal.scroll_x = 0;
                    modal.scroll_y = modal.scroll_y.min(modal.max_scroll_y);
                } else {
                    let total_lines =
                        u16::try_from(modal.message.lines().count().max(1)).unwrap_or(u16::MAX);
                    let max_line_width = u16::try_from(
                        modal
                            .message
                            .lines()
                            .map(|l| l.chars().count())
                            .max()
                            .unwrap_or(0),
                    )
                    .unwrap_or(u16::MAX);
                    modal.max_scroll_y = total_lines.saturating_sub(chunks[1].height);
                    modal.max_scroll_x = max_line_width.saturating_sub(chunks[1].width);
                    modal.scroll_y = modal.scroll_y.min(modal.max_scroll_y);
                    modal.scroll_x = modal.scroll_x.min(modal.max_scroll_x);
                }
                let mut msg_widget = Paragraph::new(modal.message.as_str())
                    .style(Style::default().fg(app.settings.theme.fg_color.into()))
                    .scroll((modal.scroll_y, modal.scroll_x));
                if modal.wrap {
                    msg_widget = msg_widget.wrap(Wrap { trim: false });
                }
                f.render_widget(msg_widget, chunks[1]);
            }

            // Markdown preview modal popup (renders on top of branch/commit diff modals too)
            markdown_preview_body_area = Rect::default();
            markdown_preview_files_list_area = Rect::default();
            markdown_preview_summary_list_area = Rect::default();
            if let Some(ref mut modal) = app.markdown_preview_modal {
                let area = if modal.has_files_pane() {
                    centered_rect(92, 84, f.area())
                } else {
                    centered_rect(82, 82, f.area())
                };
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
                let inner_probe = popup_block(
                    "",
                    None,
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                )
                .inner(area);
                let prompt_open = modal.prompt != MarkdownPreviewPrompt::None;
                let body_h = if prompt_open && inner_probe.height > 1 {
                    inner_probe.height.saturating_sub(1).max(1)
                } else {
                    inner_probe.height.max(1)
                };
                modal.viewport_height = body_h;

                let files_visible = modal.has_files_pane() && inner_probe.width >= 56;
                let summary_visible = modal.show_summary
                    && inner_probe.width >= if files_visible { 72 } else { 48 };
                let right_probe_w = match (files_visible, summary_visible) {
                    (true, true) => {
                        let panes = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([
                                Constraint::Percentage(22),
                                Constraint::Percentage(22),
                                Constraint::Percentage(56),
                            ])
                            .split(inner_probe);
                        panes[2].width
                    }
                    (true, false) | (false, true) => {
                        let panes = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Percentage(26), Constraint::Percentage(74)])
                            .split(inner_probe);
                        panes[1].width
                    }
                    (false, false) => inner_probe.width,
                };

                let src_line_count = modal.raw_content.lines().count().max(1);
                let gutter_w = editor_gutter_width(src_line_count).min(right_probe_w);
                let content_w = right_probe_w.saturating_sub(gutter_w).max(20);
                modal.ensure_rendered(content_w, &app.settings.theme);

                let total_lines = u16::try_from(modal.rendered_lines.len()).unwrap_or(u16::MAX);
                let max_line_width = u16::try_from(
                    modal
                        .rendered_lines
                        .iter()
                        .map(StyledLine::width)
                        .max()
                        .unwrap_or(0),
                )
                .unwrap_or(u16::MAX);
                modal.max_scroll_y = total_lines.saturating_sub(body_h);
                if modal.wrap {
                    modal.max_scroll_x = 0;
                    modal.scroll_x = 0;
                } else {
                    modal.max_scroll_x = max_line_width.saturating_sub(content_w);
                    modal.scroll_x = modal.scroll_x.min(modal.max_scroll_x);
                }
                modal.scroll_y = modal.scroll_y.min(modal.max_scroll_y);

                let title = match &modal.source {
                    MarkdownPreviewSource::WorkingTree => {
                        format!("PREVIEW {}", modal.path)
                    }
                    MarkdownPreviewSource::Commit { hash } => {
                        let short = &hash[..hash.len().min(7)];
                        format!("PREVIEW {} @ {short}", modal.path)
                    }
                };
                let wrap_hint = if modal.wrap {
                    "w: wrap [on]"
                } else {
                    "w: wrap [off]"
                };
                let summary_hint = if modal.show_summary {
                    "s: summary [on]"
                } else {
                    "s: summary [off]"
                };
                let bottom_left = format!(
                    " Ctrl+F: find | F3: next | Ctrl+G: line | {summary_hint} | {wrap_hint} "
                );
                let total_source = modal.total_source_lines.max(1);
                let current_line = modal.current_source_line(body_h);
                let bottom_right = format!(" Ln {current_line}/{total_source} ");
                let block = popup_block(
                    &title,
                    None,
                    app.settings.theme.accent_color,
                    app.settings.theme.muted_color,
                )
                .title_bottom(
                    Line::from(Span::styled(
                        bottom_left,
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    ))
                    .alignment(Alignment::Left),
                )
                .title_bottom(
                    Line::from(Span::styled(
                        bottom_right,
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    ))
                    .alignment(Alignment::Right),
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                let (body_rect, prompt_rect) = if prompt_open && inner.height > 1 {
                    (
                        Rect::new(inner.x, inner.y, inner.width, inner.height - 1),
                        Some(Rect::new(
                            inner.x,
                            inner.y + inner.height - 1,
                            inner.width,
                            1,
                        )),
                    )
                } else {
                    (inner, None)
                };

                let (files_pane_opt, summary_pane_opt, right_pane_rect) =
                    match (files_visible, summary_visible) {
                        (true, true) => {
                            let panes = Layout::default()
                                .direction(Direction::Horizontal)
                                .constraints([
                                    Constraint::Percentage(22),
                                    Constraint::Percentage(22),
                                    Constraint::Percentage(56),
                                ])
                                .split(body_rect);
                            (Some(panes[0]), Some(panes[1]), panes[2])
                        }
                        (true, false) => {
                            let panes = Layout::default()
                                .direction(Direction::Horizontal)
                                .constraints([
                                    Constraint::Percentage(26),
                                    Constraint::Percentage(74),
                                ])
                                .split(body_rect);
                            (Some(panes[0]), None, panes[1])
                        }
                        (false, true) => {
                            let panes = Layout::default()
                                .direction(Direction::Horizontal)
                                .constraints([
                                    Constraint::Percentage(26),
                                    Constraint::Percentage(74),
                                ])
                                .split(body_rect);
                            (None, Some(panes[0]), panes[1])
                        }
                        (false, false) => (None, None, body_rect),
                    };

                if let Some(files_pane) = files_pane_opt {
                    let files_active = modal.focus == MarkdownPreviewFocus::Files;
                    let files_block = Block::default()
                        .borders(Borders::RIGHT)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                        .padding(Padding::new(0, 1, 0, 0));
                    let files_inner = files_block.inner(files_pane);
                    f.render_widget(files_block, files_pane);

                    markdown_preview_files_list_area = files_inner;
                    let list_w = files_inner.width.saturating_sub(2) as usize;
                    let items: Vec<ListItem> = modal
                        .browse_files
                        .iter()
                        .map(|p| {
                            let truncated = if list_w > 1 && md_span_width(p) > list_w {
                                let mut s = String::new();
                                let mut w = 0usize;
                                for ch in p.chars() {
                                    let cw = md_span_width(&ch.to_string()).max(1);
                                    if w + cw + 1 > list_w {
                                        break;
                                    }
                                    s.push(ch);
                                    w += cw;
                                }
                                s.push('…');
                                s
                            } else {
                                p.clone()
                            };
                            ListItem::new(Line::from(Span::styled(
                                truncated,
                                Style::default().fg(app.settings.theme.fg_color.into()),
                            )))
                        })
                        .collect();
                    let highlight_style = if files_active {
                        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                    } else {
                        Style::default().add_modifier(Modifier::BOLD)
                    };
                    if modal.browse_files.is_empty() {
                        modal.files_list_state.select(None);
                    } else {
                        modal
                            .files_list_state
                            .select(Some(modal.selected_file.min(modal.browse_files.len() - 1)));
                    }
                    let files_list = List::new(items)
                        .highlight_style(highlight_style)
                        .highlight_symbol("› ");
                    let mut files_state = to_ratatui_list_state(&modal.files_list_state);
                    f.render_stateful_widget(files_list, files_inner, &mut files_state);
                    sync_from_ratatui_list_state(&mut modal.files_list_state, &files_state);
                }

                if let Some(summary_pane) = summary_pane_opt {
                    let summary_active = modal.focus == MarkdownPreviewFocus::Summary;
                    let summary_block = Block::default()
                        .borders(Borders::RIGHT)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                        .padding(Padding::new(0, 1, 0, 0));
                    let summary_inner = summary_block.inner(summary_pane);
                    f.render_widget(summary_block, summary_pane);

                    markdown_preview_summary_list_area = summary_inner;
                    let list_w = summary_inner.width.saturating_sub(2) as usize;
                    let items: Vec<ListItem> = if modal.headings.is_empty() {
                        vec![ListItem::new(Span::styled(
                            "No headings",
                            Style::default()
                                .fg(app.settings.theme.muted_color.into())
                                .add_modifier(Modifier::ITALIC),
                        ))]
                    } else {
                        modal
                            .headings
                            .iter()
                            .map(|h| {
                                let indent = "  ".repeat(h.level.saturating_sub(1).min(4));
                                let full = format!("{indent}{}", h.title);
                                let truncated = if list_w > 1 && md_span_width(&full) > list_w {
                                    let mut s = String::new();
                                    let mut w = 0usize;
                                    for ch in full.chars() {
                                        let cw = md_span_width(&ch.to_string()).max(1);
                                        if w + cw + 1 > list_w {
                                            break;
                                        }
                                        s.push(ch);
                                        w += cw;
                                    }
                                    s.push('…');
                                    s
                                } else {
                                    full
                                };
                                let style = Style::default().fg(app.settings.theme.fg_color.into());
                                ListItem::new(Line::from(Span::styled(truncated, style)))
                            })
                            .collect()
                    };
                    let highlight_style = if summary_active {
                        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                    } else {
                        Style::default().add_modifier(Modifier::BOLD)
                    };
                    if modal.headings.is_empty() {
                        modal.summary_list_state.select(None);
                    } else {
                        modal
                            .summary_list_state
                            .select(Some(modal.selected_heading.min(modal.headings.len() - 1)));
                    }
                    let summary_list = List::new(items)
                        .highlight_style(highlight_style)
                        .highlight_symbol("› ");
                    let mut summary_state = to_ratatui_list_state(&modal.summary_list_state);
                    f.render_stateful_widget(summary_list, summary_inner, &mut summary_state);
                    sync_from_ratatui_list_state(&mut modal.summary_list_state, &summary_state);
                }

                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Length(gutter_w), Constraint::Min(0)])
                    .split(right_pane_rect);
                let gutter_rect = cols[0];
                let content_rect = cols[1];
                markdown_preview_body_area = content_rect;

                let active_match_line = modal
                    .search_match_idx
                    .and_then(|i| modal.search_matches.get(i).copied());
                let digits = total_source.to_string().len();
                let gutter_lines: Vec<Line> = (0..modal.rendered_lines.len().max(1))
                    .map(|idx| {
                        let style = if active_match_line == Some(idx) {
                            Style::default()
                                .fg(app.settings.theme.accent_color.into())
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(app.settings.theme.muted_color.into())
                        };
                        let label = match modal.rendered_source_lines.get(idx).copied().flatten() {
                            Some(src_ln) => format!(" {:>width$} ", src_ln, width = digits),
                            None => " ".repeat(digits + 2),
                        };
                        Line::from(Span::styled(label, style))
                    })
                    .collect();
                f.render_widget(
                    Paragraph::new(gutter_lines).scroll((modal.scroll_y, 0)),
                    gutter_rect,
                );

                let display_lines: Vec<Line<'static>> = if modal.search_query.is_empty() {
                    to_ratatui_lines(&modal.rendered_lines)
                } else {
                    modal
                        .rendered_lines
                        .iter()
                        .enumerate()
                        .map(|(idx, l)| {
                            to_ratatui_line(&highlight_markdown_line(
                                l,
                                &modal.search_query,
                                active_match_line == Some(idx),
                                &app.settings.theme,
                            ))
                        })
                        .collect()
                };

                let preview_widget = Paragraph::new(display_lines)
                    .style(Style::default().fg(app.settings.theme.fg_color.into()))
                    .scroll((modal.scroll_y, modal.scroll_x));
                f.render_widget(preview_widget, content_rect);

                if let Some(p_area) = prompt_rect {
                    match &modal.prompt {
                        MarkdownPreviewPrompt::OpenLink { url, local_md_path } => {
                            let label = local_md_path.as_deref().unwrap_or(url.as_str());
                            let actions = if local_md_path.is_some() {
                                " (y/Enter: preview | o: app | c: copy | Esc: cancel)"
                            } else {
                                " (y/Enter: open | c: copy | Esc: cancel)"
                            };
                            let prompt_line = Line::from(vec![
                                Span::styled(
                                    "Open ",
                                    Style::default()
                                        .fg(app.settings.theme.accent_color.into())
                                        .add_modifier(Modifier::BOLD),
                                ),
                                Span::styled(
                                    label,
                                    Style::default()
                                        .fg(app.settings.theme.palette_color.into())
                                        .add_modifier(Modifier::UNDERLINED),
                                ),
                                Span::styled(
                                    format!("?{actions}"),
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                ),
                            ]);
                            f.render_widget(Paragraph::new(prompt_line), p_area);
                        }
                        MarkdownPreviewPrompt::Search | MarkdownPreviewPrompt::GotoLine => {
                            let prefix = match modal.prompt {
                                MarkdownPreviewPrompt::Search => "Find: ",
                                MarkdownPreviewPrompt::GotoLine => "Go to line: ",
                                _ => "",
                            };
                            let prefix_w = (prefix.chars().count() as u16).min(p_area.width);
                            let label_rect =
                                Rect::new(p_area.x, p_area.y, prefix_w, p_area.height);
                            let val_rect = Rect::new(
                                p_area.x + prefix_w,
                                p_area.y,
                                p_area.width.saturating_sub(prefix_w),
                                p_area.height,
                            );
                            let cursor_byte =
                                clamp_char_boundary(&modal.prompt_input, modal.prompt_cursor);
                            let cursor_chars = modal.prompt_input[..cursor_byte].chars().count();
                            let max_w = val_rect.width.max(1) as usize;
                            let scroll_x = cursor_chars.saturating_sub(max_w.saturating_sub(1));
                            f.render_widget(
                                Paragraph::new(Line::from(Span::styled(
                                    prefix,
                                    Style::default()
                                        .fg(app.settings.theme.accent_color.into())
                                        .add_modifier(Modifier::BOLD),
                                ))),
                                label_rect,
                            );
                            f.render_widget(
                                Paragraph::new(Line::from(modal.prompt_input.as_str()))
                                    .scroll((0, scroll_x as u16)),
                                val_rect,
                            );
                            let cursor_visible =
                                app.editor_cursor_blink.elapsed().as_millis() % 1000 < 530;
                            let px = val_rect.x + (cursor_chars.saturating_sub(scroll_x)) as u16;
                            if cursor_visible && px < val_rect.right() {
                                f.set_cursor_position(Position::new(px, val_rect.y));
                            }
                        }
                        MarkdownPreviewPrompt::None => {}
                    }
                }
            }

            // Projects modal popup
            if let Some(ref modal) = app.project_modal {
                match &modal.mode {
                    ProjectModalMode::List => {
                        let area = centered_rect(72, 60, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let title = if modal.is_recents {
                            "RECENTS"
                        } else {
                            "PROJECTS"
                        };
                        let block = popup_block(
                            title,
                            Some("Ctrl+A: add current | Del/Backspace/Ctrl+D: remove"),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        let has_footer = modal.error.is_some() || modal.status.is_some();
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints(if has_footer {
                                vec![
                                    Constraint::Length(2),
                                    Constraint::Fill(1),
                                    Constraint::Length(1),
                                ]
                            } else {
                                vec![Constraint::Length(2), Constraint::Fill(1)]
                            })
                            .split(inner);

                        let query_widget = Paragraph::new(Line::from(vec![
                            Span::styled(
                                "› ",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color.into()),
                            ),
                        );
                        f.render_widget(query_widget, chunks[0]);

                        let filtered = filtered_project_entries(modal);
                        let items: Vec<ListItem> = if filtered.is_empty() {
                            let empty_msg = if modal.entries.is_empty() {
                                "  No projects saved yet — press Ctrl+A to add current path"
                            } else {
                                "  No matching projects"
                            };
                            vec![ListItem::new(Span::styled(
                                empty_msg,
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ))]
                        } else {
                            filtered
                                .iter()
                                .map(|entry| {
                                    let mut spans = Vec::new();
                                    if entry.is_last {
                                        spans.push(Span::styled(
                                            "[LAST] ",
                                            Style::default()
                                                .fg(app.settings.theme.palette_color.into())
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    }
                                    if entry.is_current {
                                        spans.push(Span::styled(
                                            "[CURRENT] ",
                                            Style::default()
                                                .fg(app.settings.theme.accent_color.into())
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        entry.name.clone(),
                                        Style::default().add_modifier(Modifier::BOLD),
                                    ));
                                    if !entry.exists {
                                        spans.push(Span::styled(
                                            " [missing]",
                                            Style::default().fg(app.settings.theme.stop_color.into()),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        format!("  {}", entry.path.display()),
                                        Style::default().fg(app.settings.theme.muted_color.into()),
                                    ));
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg.into())
                                    .fg(app.settings.theme.palette_select_fg.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                            .highlight_symbol("› ");
                        let mut state = ListState::default();
                        if !filtered.is_empty() {
                            state.select(Some(modal.selected.min(filtered.len() - 1)));
                        }
                        f.render_stateful_widget(list, chunks[1], &mut state);

                        if let Some(ref err) = modal.error {
                            let err_line = Paragraph::new(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        } else if let Some(ref status) = modal.status {
                            let status_line = Paragraph::new(Span::styled(
                                status.as_str(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ));
                            f.render_widget(status_line, chunks[2]);
                        }
                    }
                    ProjectModalMode::ConfirmUnsavedSwitch { target_path } => {
                        let area = centered_rect(60, 22, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let file_name = app.editing_file.as_deref().unwrap_or("current file");
                        let mut lines = vec![
                            Line::from(format!(
                                "Unsaved changes in \"{file_name}\" before switching to:"
                            )),
                            Line::from(Span::styled(
                                target_path.display().to_string(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                        ];
                        if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            )));
                        }
                        let confirm_box =
                            Paragraph::new(lines)
                                .wrap(Wrap { trim: false })
                                .block(popup_block(
                                    "UNSAVED CHANGES",
                                    Some("s: save & switch | d: discard & switch | Esc: cancel"),
                                    app.settings.theme.accent_color,
                                    app.settings.theme.muted_color,
                                ));
                        f.render_widget(confirm_box, area);
                    }
                    ProjectModalMode::ConfirmDelete { entry } => {
                        let lines = vec![
                            Line::from(format!("Remove project \"{}\" from list?", entry.name)),
                            Line::from(Span::styled(
                                entry.path.display().to_string(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                        ];
                        let h = 4 + wrapped_lines_height(&lines, 58);
                        let confirm_p = Paragraph::new(lines).wrap(Wrap { trim: false });
                        let area = centered_fixed_rect(58, h, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let confirm_box = confirm_p.block(popup_block(
                            "DELETE PROJECT",
                            Some("y / Enter: confirm | n / Esc: cancel"),
                            app.settings.theme.stop_color,
                            app.settings.theme.muted_color,
                        ));
                        f.render_widget(confirm_box, area);
                    }
                }
            }

            // Local terminal favorite commands modal popup
            if let Some(ref modal) = app.terminal_commands_modal {
                match &modal.mode {
                    TerminalCommandsModalMode::List => {
                        let area = centered_rect(70, 58, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let block = popup_block(
                            "LOCAL TERMINAL FAVORITE COMMANDS",
                            Some("Ctrl+A: add | Ctrl+E: edit | Del/Ctrl+D: remove | Shift+↑/↓: move"),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        let has_footer = modal.error.is_some() || modal.status.is_some();
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints(if has_footer {
                                vec![
                                    Constraint::Length(2),
                                    Constraint::Fill(1),
                                    Constraint::Length(1),
                                ]
                            } else {
                                vec![Constraint::Length(2), Constraint::Fill(1)]
                            })
                            .split(inner);

                        let query_widget = Paragraph::new(Line::from(vec![
                            Span::styled(
                                "› ",
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color.into()),
                            ),
                        );
                        f.render_widget(query_widget, chunks[0]);

                        let filtered = filtered_terminal_commands(
                            &app.settings.terminal_commands,
                            &modal.query,
                        );
                        let items: Vec<ListItem> = if filtered.is_empty() {
                            let empty_msg = if app.settings.terminal_commands.is_empty() {
                                "  No favorite commands yet — press Ctrl+A to add one"
                            } else {
                                "  No matching commands"
                            };
                            vec![ListItem::new(Span::styled(
                                empty_msg,
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ))]
                        } else {
                            filtered
                                .iter()
                                .map(|(idx, cmd)| {
                                    let mut spans = vec![
                                        Span::styled(
                                            format!("[{idx}] "),
                                            Style::default().fg(app.settings.theme.palette_color.into()),
                                        ),
                                        Span::styled(
                                            cmd.name.clone(),
                                            Style::default().add_modifier(Modifier::BOLD),
                                        ),
                                    ];
                                    if cmd.name != cmd.command {
                                        spans.push(Span::styled(
                                            format!("  {}", cmd.command),
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg.into())
                                    .fg(app.settings.theme.palette_select_fg.into())
                                    .add_modifier(Modifier::BOLD),
                            )
                            .highlight_symbol("› ");
                        let mut state = ListState::default();
                        if !filtered.is_empty() {
                            state.select(Some(modal.selected.min(filtered.len() - 1)));
                        }
                        f.render_stateful_widget(list, chunks[1], &mut state);

                        if let Some(ref err) = modal.error {
                            let err_line = Paragraph::new(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color.into()),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        } else if let Some(ref status) = modal.status {
                            let status_line = Paragraph::new(Span::styled(
                                status.as_str(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            ));
                            f.render_widget(status_line, chunks[2]);
                        }
                    }
                    TerminalCommandsModalMode::Form {
                        editing_index,
                        command,
                        command_cursor,
                        alias,
                        alias_cursor,
                        focus_alias,
                    } => {
                        let area = centered_rect(64, 28, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let title = if editing_index.is_some() {
                            "EDIT FAVORITE COMMAND"
                        } else {
                            "ADD FAVORITE COMMAND"
                        };
                        let block = popup_block(
                            title,
                            Some("Tab: switch field | Enter: save | Esc: cancel"),
                            app.settings.theme.accent_color,
                            app.settings.theme.muted_color,
                        );
                        let inner = block.inner(area);
                        f.render_widget(block, area);

                        if inner.width > 0 && inner.height > 0 {
                            let chunks = Layout::default()
                                .direction(Direction::Vertical)
                                .constraints([
                                    Constraint::Length(1),
                                    Constraint::Length(1),
                                    Constraint::Length(1),
                                    Constraint::Length(1),
                                    Constraint::Min(0),
                                ])
                                .split(inner);

                            let cmd_label = "Command:          ";
                            let alias_label = "Alias (optional): ";
                            let cmd_label_style = if !*focus_alias {
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(app.settings.theme.muted_color.into())
                            };
                            let alias_label_style = if *focus_alias {
                                Style::default()
                                    .fg(app.settings.theme.accent_color.into())
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(app.settings.theme.muted_color.into())
                            };

                            let cmd_area = chunks[0];
                            let cmd_prefix_w =
                                (cmd_label.chars().count() as u16).min(cmd_area.width);
                            let cmd_label_rect =
                                Rect::new(cmd_area.x, cmd_area.y, cmd_prefix_w, cmd_area.height);
                            let cmd_val_rect = Rect::new(
                                cmd_area.x + cmd_prefix_w,
                                cmd_area.y,
                                cmd_area.width.saturating_sub(cmd_prefix_w),
                                cmd_area.height,
                            );
                            let cmd_cursor_byte = clamp_char_boundary(command, *command_cursor);
                            let cmd_cursor_chars = command[..cmd_cursor_byte].chars().count();
                            let cmd_max_w = cmd_val_rect.width.max(1) as usize;
                            let cmd_scroll =
                                cmd_cursor_chars.saturating_sub(cmd_max_w.saturating_sub(1));
                            f.render_widget(
                                Paragraph::new(Line::from(Span::styled(
                                    cmd_label,
                                    cmd_label_style,
                                ))),
                                cmd_label_rect,
                            );
                            f.render_widget(
                                Paragraph::new(Line::from(command.as_str()))
                                    .scroll((0, cmd_scroll as u16)),
                                cmd_val_rect,
                            );

                            let alias_area = chunks[2];
                            let alias_prefix_w =
                                (alias_label.chars().count() as u16).min(alias_area.width);
                            let alias_label_rect = Rect::new(
                                alias_area.x,
                                alias_area.y,
                                alias_prefix_w,
                                alias_area.height,
                            );
                            let alias_val_rect = Rect::new(
                                alias_area.x + alias_prefix_w,
                                alias_area.y,
                                alias_area.width.saturating_sub(alias_prefix_w),
                                alias_area.height,
                            );
                            let alias_cursor_byte = clamp_char_boundary(alias, *alias_cursor);
                            let alias_cursor_chars = alias[..alias_cursor_byte].chars().count();
                            let alias_max_w = alias_val_rect.width.max(1) as usize;
                            let alias_scroll =
                                alias_cursor_chars.saturating_sub(alias_max_w.saturating_sub(1));
                            f.render_widget(
                                Paragraph::new(Line::from(Span::styled(
                                    alias_label,
                                    alias_label_style,
                                ))),
                                alias_label_rect,
                            );
                            f.render_widget(
                                Paragraph::new(Line::from(alias.as_str()))
                                    .scroll((0, alias_scroll as u16)),
                                alias_val_rect,
                            );

                            if let Some(ref err) = modal.error
                                && chunks[4].height > 0
                            {
                                f.render_widget(
                                    Paragraph::new(Line::from(Span::styled(
                                        err.as_str(),
                                        Style::default().fg(app.settings.theme.stop_color.into()),
                                    )))
                                    .wrap(Wrap { trim: false }),
                                    chunks[4],
                                );
                            }

                            if !app.palette_open {
                                let (cx, cy, rect) = if *focus_alias {
                                    (
                                        alias_val_rect.x
                                            + (alias_cursor_chars.saturating_sub(alias_scroll))
                                                as u16,
                                        alias_val_rect.y,
                                        alias_val_rect,
                                    )
                                } else {
                                    (
                                        cmd_val_rect.x
                                            + (cmd_cursor_chars.saturating_sub(cmd_scroll)) as u16,
                                        cmd_val_rect.y,
                                        cmd_val_rect,
                                    )
                                };
                                if cx < rect.right() && cy < rect.bottom() {
                                    f.set_cursor_position(Position::new(cx, cy));
                                }
                            }
                        }
                    }
                    TerminalCommandsModalMode::ConfirmDelete { name, command, .. } => {
                        let mut lines = vec![Line::from(format!(
                            "Delete favorite command \"{name}\"?"
                        ))];
                        if command != name {
                            lines.push(Line::from(Span::styled(
                                command.as_str(),
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )));
                        }
                        let h = 4 + wrapped_lines_height(&lines, 58);
                        let confirm_p = Paragraph::new(lines).wrap(Wrap { trim: false });
                        let area = centered_fixed_rect(58, h, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != DomainColor::Reset
                            || app.settings.theme.fg_color != DomainColor::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let confirm_box = confirm_p.block(popup_block(
                            "DELETE FAVORITE COMMAND",
                            Some("y / Enter: confirm | n / Esc: cancel"),
                            app.settings.theme.stop_color,
                            app.settings.theme.muted_color,
                        ));
                        f.render_widget(confirm_box, area);
                    }
                }
            }

            // Command palette popup (rendered last so it overlays any open modal)
            if app.palette_open {
                let area = centered_rect(
                    app.settings.palette_width_percent,
                    app.settings.palette_height_percent,
                    f.area(),
                );
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != DomainColor::Reset
                    || app.settings.theme.fg_color != DomainColor::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }

                let block = popup_block(
                    "COMMAND PALETTE",
                    None,
                    app.settings.theme.palette_color,
                    app.settings.theme.muted_color,
                );
                let inner = block.inner(area);
                f.render_widget(block, area);

                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(2), Constraint::Fill(1)])
                    .split(inner);

                let query_widget = Paragraph::new(Line::from(vec![
                    Span::styled(
                        "› ",
                        Style::default()
                            .fg(app.settings.theme.palette_color.into())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(app.palette_query.as_str()),
                ]))
                .block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into())),
                );
                f.render_widget(query_widget, chunks[0]);

                let item_width = usize::from(chunks[1].width.saturating_sub(2));
                let matches = app.filtered_context_palette_entries();
                let items: Vec<ListItem> = if matches.is_empty() {
                    vec![ListItem::new(Span::styled(
                        "  No matching commands",
                        Style::default().fg(app.settings.theme.muted_color.into()),
                    ))]
                } else {
                    matches
                        .iter()
                        .map(|item| {
                            ListItem::new(format_palette_item_line_with_badge(
                                &item.label,
                                &item.shortcut,
                                item.is_last,
                                item_width,
                                app.settings.theme.palette_color,
                                app.settings.theme.muted_color,
                            ))
                        })
                        .collect()
                };
                let list = List::new(items)
                    .highlight_style(
                        Style::default()
                            .bg(app.settings.theme.palette_select_bg.into())
                            .fg(app.settings.theme.palette_select_fg.into())
                            .add_modifier(Modifier::BOLD),
                    )
                    .highlight_symbol("› ");
                let mut state = ListState::default();
                if !matches.is_empty() {
                    state.select(Some(app.palette_selected.min(matches.len() - 1)));
                }
                f.render_stateful_widget(list, chunks[1], &mut state);
            }
            last_frame_buffer = Some(f.buffer_mut().clone());
            if app.supports_panel_selection() {
                if let Some(ref sel) = app.panel_selection {
                    let scroll = selection_scroll_offset(
                        sel.target,
                        &app,
                        &main_pty,
                        remote_pty.as_ref(),
                        agent_pty.as_ref(),
                    );
                    last_selected_text = Some(extract_panel_selection_text_with_sources(
                        f.buffer_mut(),
                        sel,
                        scroll,
                        &app,
                        &main_pty,
                        remote_pty.as_ref(),
                        agent_pty.as_ref(),
                    ));
                    highlight_panel_selection(f.buffer_mut(), sel, scroll);
                } else {
                    last_selected_text = None;
                    if let Some((ref flash_sel, _)) = app.panel_copy_flash {
                        let scroll = selection_scroll_offset(
                            flash_sel.target,
                            &app,
                            &main_pty,
                            remote_pty.as_ref(),
                            agent_pty.as_ref(),
                        );
                        highlight_panel_selection(f.buffer_mut(), flash_sel, scroll);
                    }
                }
            } else {
                last_selected_text = None;
                app.panel_copy_flash = None;
            }
                if !outer_supports_truecolor() {
                    quantize_buffer_rgb_to_256(f.buffer_mut());
                }
            })?;
        }

        let poll_timeout = if pending_worktree_sync.is_some() {
            Duration::from_millis(0)
        } else {
            Duration::from_millis(30)
        };
        let polled = match event::poll(poll_timeout) {
            Ok(ready) => ready,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                if term_signal.load(Ordering::Relaxed) {
                    break;
                }
                false
            }
            Err(err) => return Err(err.into()),
        };
        if polled {
            match event::read()? {
                Event::Mouse(mouse) => {
                    if !matches!(mouse.kind, MouseEventKind::Moved) {
                        needs_redraw = true;
                    }
                    if app.markdown_preview_modal.is_some()
                        && !app.commit_popup
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.clear_panel_selection();
                                let is_double_click = register_left_click(
                                    &mut last_left_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                if markdown_preview_files_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.focus = MarkdownPreviewFocus::Files;
                                        let rel_y = mouse
                                            .row
                                            .saturating_sub(markdown_preview_files_list_area.y)
                                            as usize;
                                        let idx = modal.files_list_state.offset() + rel_y;
                                        if idx < modal.browse_files.len() {
                                            modal.select_browse_file(idx);
                                        }
                                    }
                                } else if markdown_preview_summary_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.focus = MarkdownPreviewFocus::Summary;
                                        let rel_y = mouse
                                            .row
                                            .saturating_sub(markdown_preview_summary_list_area.y)
                                            as usize;
                                        let idx = modal.summary_list_state.offset() + rel_y;
                                        if idx < modal.headings.len() {
                                            modal.jump_to_heading(idx);
                                        }
                                    }
                                } else if markdown_preview_body_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.focus = MarkdownPreviewFocus::Content;
                                        modal.pending_link_click = None;
                                        if !is_double_click {
                                            let row = modal.scroll_y as usize
                                                + mouse
                                                    .row
                                                    .saturating_sub(markdown_preview_body_area.y)
                                                    as usize;
                                            let col = modal.scroll_x as usize
                                                + mouse
                                                    .column
                                                    .saturating_sub(markdown_preview_body_area.x)
                                                    as usize;
                                            if let Some(url) = modal.link_at(row, col) {
                                                modal.pending_link_click = Some((
                                                    mouse.column,
                                                    mouse.row,
                                                    url.to_string(),
                                                ));
                                            }
                                        }
                                    }
                                    start_panel_selection(
                                        markdown_preview_body_area,
                                        SelectionTarget::MarkdownPreview,
                                        mouse.column,
                                        mouse.row,
                                        is_double_click,
                                        last_frame_buffer.as_ref(),
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    modal.pending_link_click = None;
                                }
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                let clicked_link =
                                    app.markdown_preview_modal.as_mut().and_then(|m| {
                                        m.pending_link_click.take().and_then(|(cx, cy, url)| {
                                            (cx == mouse.column && cy == mouse.row)
                                                .then_some((url, m.path.clone()))
                                        })
                                    });
                                if let Some((url, cur_path)) = clicked_link {
                                    app.clear_panel_selection();
                                    let local_md_path = resolve_markdown_link_path(&cur_path, &url);
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt =
                                            MarkdownPreviewPrompt::OpenLink { url, local_md_path };
                                    }
                                } else {
                                    app.finish_panel_selection(&mut last_selected_text);
                                }
                            }
                            MouseEventKind::ScrollUp => {
                                if markdown_preview_files_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal
                                        && !modal.browse_files.is_empty()
                                    {
                                        let next = modal.selected_file.saturating_sub(1);
                                        modal.select_browse_file(next);
                                    }
                                } else if markdown_preview_summary_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal
                                        && !modal.headings.is_empty()
                                    {
                                        let next = modal.selected_heading.saturating_sub(1);
                                        modal.jump_to_heading(next);
                                    }
                                } else if let Some(ref mut modal) = app.markdown_preview_modal {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if !modal.wrap {
                                            modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                        }
                                    } else {
                                        modal.scroll_y = modal.scroll_y.saturating_sub(3);
                                        modal.sync_selected_heading_to_scroll();
                                    }
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollDown => {
                                if markdown_preview_files_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal
                                        && !modal.browse_files.is_empty()
                                    {
                                        let next = (modal.selected_file + 1)
                                            .min(modal.browse_files.len() - 1);
                                        modal.select_browse_file(next);
                                    }
                                } else if markdown_preview_summary_list_area.contains(pos) {
                                    if let Some(ref mut modal) = app.markdown_preview_modal
                                        && !modal.headings.is_empty()
                                    {
                                        let next = (modal.selected_heading + 1)
                                            .min(modal.headings.len() - 1);
                                        modal.jump_to_heading(next);
                                    }
                                } else if let Some(ref mut modal) = app.markdown_preview_modal {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if !modal.wrap {
                                            modal.scroll_x = modal
                                                .scroll_x
                                                .saturating_add(4)
                                                .min(modal.max_scroll_x);
                                        }
                                    } else {
                                        modal.scroll_y = modal
                                            .scroll_y
                                            .saturating_add(3)
                                            .min(modal.max_scroll_y);
                                        modal.sync_selected_heading_to_scroll();
                                    }
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollLeft => {
                                if let Some(ref mut modal) = app.markdown_preview_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollRight => {
                                if let Some(ref mut modal) = app.markdown_preview_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x =
                                        modal.scroll_x.saturating_add(4).min(modal.max_scroll_x);
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            _ => {}
                        }
                    } else if app.commit_detail_modal.is_some()
                        && !app.commit_popup
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                        && app.branch_diff_modal.is_none()
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.clear_panel_selection();
                                let is_double_click = register_left_click(
                                    &mut last_left_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                let selection_rect = if commit_detail_body_area.contains(pos) {
                                    Some((commit_detail_body_area, SelectionTarget::CommitDetail))
                                } else if commit_detail_meta_area.contains(pos) {
                                    Some((commit_detail_meta_area, SelectionTarget::ScreenOnly))
                                } else {
                                    None
                                };
                                if let Some((rect, target)) = selection_rect {
                                    start_panel_selection(
                                        rect,
                                        target,
                                        mouse.column,
                                        mouse.row,
                                        is_double_click,
                                        last_frame_buffer.as_ref(),
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(&mut last_selected_text);
                            }
                            MouseEventKind::ScrollUp => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if !modal.wrap {
                                            modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                        }
                                    } else {
                                        modal.scroll_y = modal.scroll_y.saturating_sub(3);
                                    }
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollDown => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if !modal.wrap {
                                            modal.scroll_x = modal
                                                .scroll_x
                                                .saturating_add(4)
                                                .min(modal.max_scroll_x);
                                        }
                                    } else {
                                        modal.scroll_y = modal
                                            .scroll_y
                                            .saturating_add(3)
                                            .min(modal.max_scroll_y);
                                    }
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollLeft => {
                                if let Some(ref mut modal) = app.commit_detail_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollRight => {
                                if let Some(ref mut modal) = app.commit_detail_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x =
                                        modal.scroll_x.saturating_add(4).min(modal.max_scroll_x);
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            _ => {}
                        }
                    } else if app.branch_diff_modal.is_some()
                        && !app.commit_popup
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        let is_view_mode = app
                            .branch_diff_modal
                            .as_ref()
                            .is_some_and(|m| matches!(m.mode, BranchDiffModalMode::View));
                        if is_view_mode {
                            match mouse.kind {
                                MouseEventKind::Down(MouseButton::Left) => {
                                    app.clear_panel_selection();
                                    let is_double_click = register_left_click(
                                        &mut last_left_click,
                                        mouse.column,
                                        mouse.row,
                                        Instant::now(),
                                    );
                                    let mut selection_rect: Option<(Rect, SelectionTarget)> = None;
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        if branch_diff_files_area.contains(pos) {
                                            modal.focus = BranchDiffFocus::Files;
                                            if branch_diff_list_area.contains(pos) {
                                                selection_rect = Some((
                                                    branch_diff_list_area,
                                                    SelectionTarget::ScreenOnly,
                                                ));
                                                let clicked = modal.files_list_state.offset()
                                                    + (mouse.row - branch_diff_list_area.y)
                                                        as usize;
                                                if clicked < modal.files.len()
                                                    && clicked != modal.selected_file
                                                {
                                                    modal.selected_file = clicked;
                                                    modal.diff_scroll_y = 0;
                                                    modal.diff_scroll_x = 0;
                                                }
                                            }
                                        } else if branch_diff_pane_area.contains(pos) {
                                            modal.focus = BranchDiffFocus::Diff;
                                            if branch_diff_body_area.contains(pos) {
                                                selection_rect = Some((
                                                    branch_diff_body_area,
                                                    SelectionTarget::BranchDiff,
                                                ));
                                            }
                                        }
                                    }
                                    if let Some((rect, target)) = selection_rect {
                                        start_panel_selection(
                                            rect,
                                            target,
                                            mouse.column,
                                            mouse.row,
                                            is_double_click,
                                            last_frame_buffer.as_ref(),
                                            &mut last_selected_text,
                                            &mut app,
                                            &main_pty,
                                            remote_pty.as_ref(),
                                            agent_pty.as_ref(),
                                        );
                                    }
                                }
                                MouseEventKind::Drag(MouseButton::Left) => {
                                    last_left_click = None;
                                    update_panel_selection_on_drag(
                                        mouse.column,
                                        mouse.row,
                                        &mut app,
                                        &mut main_pty,
                                        remote_pty.as_mut(),
                                        agent_pty.as_mut(),
                                    );
                                }
                                MouseEventKind::Up(MouseButton::Left) => {
                                    app.finish_panel_selection(&mut last_selected_text);
                                }
                                MouseEventKind::ScrollUp => {
                                    let mut file_changed = false;
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        if branch_diff_pane_area.contains(pos) {
                                            if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                                if !modal.diff_wrap {
                                                    modal.diff_scroll_x =
                                                        modal.diff_scroll_x.saturating_sub(4);
                                                }
                                            } else {
                                                modal.diff_scroll_y =
                                                    modal.diff_scroll_y.saturating_sub(3);
                                            }
                                        } else if branch_diff_files_area.contains(pos)
                                            && !modal.files.is_empty()
                                        {
                                            let next = modal.selected_file.saturating_sub(1);
                                            if next != modal.selected_file {
                                                modal.selected_file = next;
                                                modal.diff_scroll_y = 0;
                                                modal.diff_scroll_x = 0;
                                                file_changed = true;
                                            }
                                        }
                                    }
                                    if file_changed {
                                        app.clear_panel_selection();
                                    } else {
                                        update_dragging_selection_cursor(
                                            mouse.column,
                                            mouse.row,
                                            &mut app,
                                            &main_pty,
                                            remote_pty.as_ref(),
                                            agent_pty.as_ref(),
                                        );
                                    }
                                }
                                MouseEventKind::ScrollDown => {
                                    let mut file_changed = false;
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        if branch_diff_pane_area.contains(pos) {
                                            if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                                if !modal.diff_wrap {
                                                    let max_x = modal.max_diff_horizontal_scroll();
                                                    modal.diff_scroll_x = modal
                                                        .diff_scroll_x
                                                        .saturating_add(4)
                                                        .min(max_x);
                                                }
                                            } else {
                                                let max_y = modal.max_diff_vertical_scroll();
                                                modal.diff_scroll_y = modal
                                                    .diff_scroll_y
                                                    .saturating_add(3)
                                                    .min(max_y);
                                            }
                                        } else if branch_diff_files_area.contains(pos)
                                            && !modal.files.is_empty()
                                        {
                                            let next = (modal.selected_file + 1)
                                                .min(modal.files.len().saturating_sub(1));
                                            if next != modal.selected_file {
                                                modal.selected_file = next;
                                                modal.diff_scroll_y = 0;
                                                modal.diff_scroll_x = 0;
                                                file_changed = true;
                                            }
                                        }
                                    }
                                    if file_changed {
                                        app.clear_panel_selection();
                                    } else {
                                        update_dragging_selection_cursor(
                                            mouse.column,
                                            mouse.row,
                                            &mut app,
                                            &main_pty,
                                            remote_pty.as_ref(),
                                            agent_pty.as_ref(),
                                        );
                                    }
                                }
                                MouseEventKind::ScrollLeft
                                    if branch_diff_pane_area.contains(pos) =>
                                {
                                    if let Some(ref mut modal) = app.branch_diff_modal
                                        && !modal.diff_wrap
                                    {
                                        modal.diff_scroll_x = modal.diff_scroll_x.saturating_sub(4);
                                    }
                                    update_dragging_selection_cursor(
                                        mouse.column,
                                        mouse.row,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                                MouseEventKind::ScrollRight
                                    if branch_diff_pane_area.contains(pos) =>
                                {
                                    if let Some(ref mut modal) = app.branch_diff_modal
                                        && !modal.diff_wrap
                                    {
                                        let max_x = modal.max_diff_horizontal_scroll();
                                        modal.diff_scroll_x =
                                            modal.diff_scroll_x.saturating_add(4).min(max_x);
                                    }
                                    update_dragging_selection_cursor(
                                        mouse.column,
                                        mouse.row,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                                _ => {}
                            }
                        }
                    } else if app.editing_file.is_some()
                        && !app.commit_popup
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                        && app.branch_diff_modal.is_none()
                        && app.commit_detail_modal.is_none()
                        && app.markdown_preview_modal.is_none()
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.panel_selection = None;
                                editor_double_click_active = false;
                                let is_double_click =
                                    !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                        && register_left_click(
                                            &mut last_left_click,
                                            mouse.column,
                                            mouse.row,
                                            Instant::now(),
                                        );
                                if editor_inner_area.contains(pos) {
                                    let prev_cursor = app.editor_cursor;
                                    let clicked_row = app.editor_scroll.0 as usize
                                        + (mouse.row - editor_inner_area.y) as usize;
                                    let clicked_col = app.editor_scroll.1 as usize
                                        + (mouse.column - editor_inner_area.x) as usize;
                                    let clicked_offset = offset_from_line_col(
                                        &app.editor_buf,
                                        clicked_row,
                                        clicked_col,
                                        app.settings.tab_size,
                                    );
                                    if is_double_click {
                                        if let Some((start, end)) = word_byte_bounds_at_offset(
                                            &app.editor_buf,
                                            clicked_offset,
                                        ) {
                                            app.editor_selection_anchor = Some(start);
                                            app.editor_cursor = end;
                                            editor_double_click_active = true;
                                        } else {
                                            app.editor_cursor = clicked_offset;
                                            app.editor_selection_anchor = None;
                                        }
                                    } else {
                                        app.editor_cursor = clicked_offset;
                                        if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                            if app.editor_selection_anchor.is_none() {
                                                app.editor_selection_anchor = Some(prev_cursor);
                                            }
                                        } else {
                                            app.editor_selection_anchor = Some(app.editor_cursor);
                                        }
                                    }
                                    app.editor_cursor_blink = std::time::Instant::now();
                                    ensure_editor_cursor_visible(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        &mut app.editor_scroll,
                                        editor_inner_area.into(),
                                        app.settings.tab_size,
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                if !editor_double_click_active
                                    && app.editor_selection_anchor.is_some()
                                    && editor_inner_area.width > 0
                                    && editor_inner_area.height > 0
                                {
                                    if mouse.row < editor_inner_area.y {
                                        app.editor_scroll.0 = app.editor_scroll.0.saturating_sub(1);
                                    } else if mouse.row >= editor_inner_area.bottom() {
                                        app.scroll_editor_down(1, editor_inner_area.height);
                                    }
                                    let clamped = clamp_pos_to_rect(
                                        mouse.column,
                                        mouse.row,
                                        editor_inner_area.into(),
                                    );
                                    let drag_row = app.editor_scroll.0 as usize
                                        + (clamped.1 - editor_inner_area.y) as usize;
                                    let drag_col = app.editor_scroll.1 as usize
                                        + (clamped.0 - editor_inner_area.x) as usize;
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        drag_row,
                                        drag_col,
                                        app.settings.tab_size,
                                    );
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                editor_double_click_active = false;
                                if app.editor_selection_anchor == Some(app.editor_cursor) {
                                    app.editor_selection_anchor = None;
                                } else if let Some(text) =
                                    app.editor_selected_text().map(str::to_string)
                                    && app.settings.auto_copy_selection
                                {
                                    app.status_msg = copy_panel_selection_status(&text);
                                }
                            }
                            MouseEventKind::ScrollUp => {
                                app.editor_scroll.0 = app.editor_scroll.0.saturating_sub(3);
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollDown => {
                                app.scroll_editor_down(3, editor_inner_area.height);
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            _ => {}
                        }
                    } else if app.commit_popup && !app.palette_open {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                commit_double_click_active = false;
                                if commit_push_checkbox_hit.contains(pos) {
                                    app.commit_and_push = !app.commit_and_push;
                                } else if commit_input_area.contains(pos) {
                                    let is_double_click =
                                        !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                            && register_left_click(
                                                &mut last_left_click,
                                                mouse.column,
                                                mouse.row,
                                                Instant::now(),
                                            );
                                    let prev_cursor =
                                        clamp_char_boundary(&app.commit_msg, app.commit_cursor);
                                    let clicked_offset = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        commit_input_area.into(),
                                        commit_input_scroll_y,
                                        mouse.column,
                                        mouse.row,
                                    );
                                    if is_double_click {
                                        if let Some((start, end)) = word_byte_bounds_at_offset(
                                            &app.commit_msg,
                                            clicked_offset,
                                        ) {
                                            app.commit_selection_anchor = Some(start);
                                            app.commit_cursor = end;
                                            commit_double_click_active = true;
                                        } else {
                                            app.commit_cursor = clicked_offset;
                                            app.commit_selection_anchor = None;
                                        }
                                    } else {
                                        app.commit_cursor = clicked_offset;
                                        if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                            if app.commit_selection_anchor.is_none() {
                                                app.commit_selection_anchor = Some(prev_cursor);
                                            }
                                        } else {
                                            app.commit_selection_anchor = Some(app.commit_cursor);
                                        }
                                    }
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                if !commit_double_click_active
                                    && app.commit_selection_anchor.is_some()
                                    && commit_input_area.width > 0
                                    && commit_input_area.height > 0
                                {
                                    app.commit_cursor = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        commit_input_area.into(),
                                        commit_input_scroll_y,
                                        mouse.column,
                                        mouse.row,
                                    );
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                commit_double_click_active = false;
                                if app.commit_selection_anchor == Some(app.commit_cursor) {
                                    app.commit_selection_anchor = None;
                                } else if let Some((s, e)) = app.commit_selection_range()
                                    && app.settings.auto_copy_selection
                                {
                                    let text = app.commit_msg[s..e].to_string();
                                    app.status_msg = copy_panel_selection_status(&text);
                                }
                            }
                            _ => {}
                        }
                    } else if app.confirm_push.is_some() && !app.palette_open {
                        let pos = Position::new(mouse.column, mouse.row);
                        if let MouseEventKind::Down(MouseButton::Left) = mouse.kind
                            && push_force_checkbox_hit.contains(pos)
                        {
                            app.push_force_with_lease = !app.push_force_with_lease;
                        }
                    } else if app.tag_modal.is_some() && !app.palette_open {
                        let pos = Position::new(mouse.column, mouse.row);
                        if let MouseEventKind::Down(MouseButton::Left) = mouse.kind
                            && let Some(ref mut modal) = app.tag_modal
                        {
                            if tag_push_checkbox_hit.contains(pos) {
                                modal.push_tag = !modal.push_tag;
                            } else if tag_name_field_hit.contains(pos) {
                                modal.active_field = TagModalField::Name;
                                modal.name_cursor = if mouse.column >= tag_name_input_area.x {
                                    single_line_byte_offset_at_col(
                                        &modal.tag_name,
                                        tag_name_input_area.into(),
                                        tag_name_scroll_x,
                                        mouse.column,
                                    )
                                } else {
                                    0
                                };
                                modal.name_selection_anchor = None;
                                app.editor_cursor_blink = std::time::Instant::now();
                            } else if tag_message_field_hit.contains(pos) {
                                modal.active_field = TagModalField::Message;
                                modal.message_cursor = if mouse.column >= tag_message_input_area.x {
                                    single_line_byte_offset_at_col(
                                        &modal.tag_message,
                                        tag_message_input_area.into(),
                                        tag_message_scroll_x,
                                        mouse.column,
                                    )
                                } else {
                                    0
                                };
                                modal.message_selection_anchor = None;
                                app.editor_cursor_blink = std::time::Instant::now();
                            }
                        }
                    } else if app.editing_file.is_none()
                        && !app.commit_popup
                        && app.confirm_push.is_none()
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                        && app.branch_diff_modal.is_none()
                        && app.commit_detail_modal.is_none()
                        && app.markdown_preview_modal.is_none()
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.panel_selection = None;
                                app.panel_copy_flash = None;
                                let is_double_click = register_left_click(
                                    &mut last_left_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                let mut selection_rect: Option<(Rect, SelectionTarget)> = None;
                                if agent_passthrough_hit.contains(pos)
                                    || status_passthrough_hit.contains(pos)
                                {
                                    app.toggle_agent_passthrough();
                                } else if agent_queue_area.contains(pos) {
                                    app.set_focus(Focus::AgentQueue);
                                    if agent_queue_list_area.contains(pos) {
                                        selection_rect = Some((
                                            agent_queue_list_area,
                                            SelectionTarget::ScreenOnly,
                                        ));
                                        let rel_row = mouse.row - agent_queue_list_area.y;
                                        if let Some(idx) = queue_item_index_at_row(
                                            app.agent_queue_list_state.offset(),
                                            &agent_queue_item_heights,
                                            rel_row,
                                        ) {
                                            app.select_agent_queue(idx);
                                        }
                                    }
                                } else if let Some((_, action)) =
                                    agent_quick_hits.iter().find(|(r, _)| r.contains(pos))
                                {
                                    app.set_focus(Focus::Agent);
                                    match action {
                                        Some(idx) => app.request_launch_agent(*idx),
                                        None => app.agent_pending_stop = true,
                                    }
                                } else if agent_area.contains(pos) {
                                    app.set_focus(Focus::Agent);
                                    if agent_body_area.contains(pos) {
                                        let target = if agent_pty.is_some() {
                                            SelectionTarget::AgentPty
                                        } else {
                                            SelectionTarget::ScreenOnly
                                        };
                                        selection_rect = Some((agent_body_area, target));
                                    }
                                } else if files_open_hit.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    app.open_repo_folder();
                                } else if files_area.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    if files_list_area.contains(pos) {
                                        selection_rect =
                                            Some((files_list_area, SelectionTarget::ScreenOnly));
                                        let idx = app.files_list_state.offset()
                                            + (mouse.row - files_list_area.y) as usize;
                                        if idx < app.files.len() {
                                            app.select_file(idx);
                                        }
                                    }
                                } else if history_open_hit.contains(pos) {
                                    app.set_focus(Focus::History);
                                    app.open_repo_in_browser();
                                } else if history_area.contains(pos) {
                                    app.set_focus(Focus::History);
                                    if history_list_area.contains(pos) {
                                        selection_rect =
                                            Some((history_list_area, SelectionTarget::ScreenOnly));
                                        let rel_row = (mouse.row - history_list_area.y) as usize;
                                        if let Some(&idx) = history_row_items.get(rel_row)
                                            && idx < app.history.len()
                                        {
                                            app.select_history(idx);
                                        }
                                    } else {
                                        app.update_history_status();
                                    }
                                } else if diff_area.contains(pos) {
                                    app.set_focus(Focus::Diff);
                                    if diff_body_area.contains(pos) {
                                        selection_rect =
                                            Some((diff_body_area, SelectionTarget::Diff));
                                    }
                                } else if minimized_term_tab_area.contains(pos) {
                                    match app.terminal_maximized {
                                        TerminalMaximized::Local => app.focus_remote_term(),
                                        TerminalMaximized::Remote => app.focus_local_term(),
                                        TerminalMaximized::None => {}
                                    }
                                } else if term_area.contains(pos) {
                                    app.set_focus(Focus::Term);
                                    if local_term_external_hit.contains(pos) {
                                        app.open_external_terminal();
                                    } else if term_body_area.contains(pos) {
                                        selection_rect =
                                            Some((term_body_area, SelectionTarget::LocalPty));
                                    }
                                } else if remote_term_area.contains(pos) {
                                    app.set_focus(Focus::RemoteTerm);
                                    let mut triggered_hit = false;
                                    if app.remote_term_state == RemoteTermState::Local
                                        && remote_exit_hit.contains(pos)
                                    {
                                        app.remote_pending_disconnect = true;
                                        triggered_hit = true;
                                    } else if remote_pty.is_none()
                                        && app.remote_term_state == RemoteTermState::Selecting
                                        && let Some((_, hit)) =
                                            remote_host_hits.iter().find(|(r, _)| r.contains(pos))
                                    {
                                        triggered_hit = true;
                                        match hit {
                                            RemoteHostHit::Host(idx) => {
                                                app.remote_selected_host = *idx;
                                                if let Some(entry) = app.remote_hosts.get(*idx) {
                                                    app.remote_pending_connect =
                                                        Some(entry.alias.clone());
                                                }
                                            }
                                            RemoteHostHit::Custom => {
                                                app.remote_selected_host = app.remote_hosts.len();
                                                app.remote_custom_host.clear();
                                                app.remote_term_state =
                                                    RemoteTermState::EnteringHost;
                                            }
                                            RemoteHostHit::Local => {
                                                app.remote_selected_host =
                                                    app.remote_hosts.len() + 1;
                                                app.remote_pending_local = true;
                                            }
                                        }
                                    }
                                    if !triggered_hit && remote_body_area.contains(pos) {
                                        let target = if remote_pty.is_some() {
                                            SelectionTarget::RemotePty
                                        } else {
                                            SelectionTarget::ScreenOnly
                                        };
                                        selection_rect = Some((remote_body_area, target));
                                    }
                                }
                                if let Some((rect, target)) = selection_rect {
                                    start_panel_selection(
                                        rect,
                                        target,
                                        mouse.column,
                                        mouse.row,
                                        is_double_click,
                                        last_frame_buffer.as_ref(),
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(&mut last_selected_text);
                            }
                            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                                let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                                if agent_queue_area.contains(pos) && !app.agent_queue.is_empty() {
                                    let next = if up {
                                        app.agent_queue_selected.saturating_sub(1)
                                    } else {
                                        app.agent_queue_selected + 1
                                    };
                                    app.select_agent_queue(next);
                                } else if agent_body_area.contains(pos) {
                                    if let Some(ref mut pty) = agent_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            agent_body_area,
                                            mouse.column,
                                            mouse.row,
                                        );
                                    }
                                } else if term_body_area.contains(pos) {
                                    main_pty.scroll_mouse_rect(
                                        up,
                                        3,
                                        term_body_area,
                                        mouse.column,
                                        mouse.row,
                                    );
                                } else if remote_body_area.contains(pos) {
                                    if let Some(ref mut pty) = remote_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            remote_body_area,
                                            mouse.column,
                                            mouse.row,
                                        );
                                    }
                                } else if diff_area.contains(pos) {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if up {
                                            app.scroll_diff_left(4);
                                        } else {
                                            app.scroll_diff_right(4);
                                        }
                                    } else if up {
                                        app.diff_scroll = app.diff_scroll.saturating_sub(3);
                                    } else {
                                        app.scroll_diff_down(3);
                                    }
                                } else if history_area.contains(pos) && !app.history.is_empty() {
                                    let next = if up {
                                        app.selected_history.saturating_sub(1)
                                    } else {
                                        app.selected_history + 1
                                    };
                                    app.select_history(next);
                                } else if files_area.contains(pos) && !app.files.is_empty() {
                                    let next = if up {
                                        app.selected_file.saturating_sub(1)
                                    } else {
                                        app.selected_file + 1
                                    };
                                    app.select_file(next);
                                }
                                update_dragging_selection_cursor(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &main_pty,
                                    remote_pty.as_ref(),
                                    agent_pty.as_ref(),
                                );
                            }
                            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
                                if diff_area.contains(pos) =>
                            {
                                if matches!(mouse.kind, MouseEventKind::ScrollLeft) {
                                    app.scroll_diff_left(4);
                                } else {
                                    app.scroll_diff_right(4);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Event::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    needs_redraw = true;
                    // 0a. If the command palette is open (works on top of any modal or panel)
                    if app.palette_open {
                        let is_palette_toggle = app.settings.shortcuts.palette.matches_crossterm(&key);
                        if is_palette_toggle || key.code == KeyCode::Esc {
                            app.palette_open = false;
                            app.palette_query.clear();
                            app.palette_selected = 0;
                            continue;
                        }

                        let matches = app.filtered_context_palette_entries();
                        if let Some(dir) = page_nav_direction_ct(&key, true) {
                            app.palette_selected = page_index(
                                app.palette_selected,
                                matches.len(),
                                10,
                                dir == PageDir::Down,
                            );
                        } else {
                            match key.code {
                                KeyCode::Down => {
                                    app.palette_selected =
                                        cycle_index(app.palette_selected, matches.len(), true);
                                }
                                KeyCode::Up => {
                                    app.palette_selected =
                                        cycle_index(app.palette_selected, matches.len(), false);
                                }
                                KeyCode::Enter => {
                                    if let Some(item) = matches.get(
                                        app.palette_selected.min(matches.len().saturating_sub(1)),
                                    ) {
                                        let action = item.action;
                                        app.palette_open = false;
                                        app.palette_query.clear();
                                        app.palette_selected = 0;
                                        app.execute_palette_action_with_viewport(
                                            action,
                                            editor_inner_area.into(),
                                        );
                                    }
                                }
                                KeyCode::Backspace => {
                                    app.palette_query.pop();
                                    app.palette_selected = 0;
                                }
                                KeyCode::Char(c @ '0'..='9')
                                    if app.palette_query.is_empty()
                                        && app.worktree_modal.is_none()
                                        && app.project_modal.is_none()
                                        && app.terminal_commands_modal.is_none()
                                        && app.branch_diff_modal.is_none()
                                        && app.commit_detail_modal.is_none()
                                        && app.markdown_preview_modal.is_none()
                                        && app.editing_file.is_none()
                                        && !app.commit_popup
                                        && app.confirm_revert.is_none()
                                        && app.confirm_push.is_none()
                                        && app.confirm_history_reset.is_none()
                                        && app.tag_modal.is_none()
                                        && app.confirm_agent_queue_delete.is_none()
                                        && matches!(app.focus, Focus::Term | Focus::RemoteTerm)
                                        && !key.modifiers.intersects(
                                            KeyModifiers::CONTROL
                                                | KeyModifiers::SUPER
                                                | KeyModifiers::ALT,
                                        )
                                        && ((c as usize) - ('0' as usize))
                                            < app.settings.terminal_commands.len().min(10) =>
                                {
                                    let idx = (c as usize) - ('0' as usize);
                                    app.palette_open = false;
                                    app.palette_query.clear();
                                    app.palette_selected = 0;
                                    app.execute_palette_action_with_viewport(
                                        PaletteAction::RunTerminalCommand(idx),
                                        editor_inner_area.into(),
                                    );
                                }
                                KeyCode::Char(c) if is_text_input_char_ct(&key, c) => {
                                    app.palette_query.push(c);
                                    app.palette_selected = 0;
                                }
                                _ => {}
                            }
                        }
                        if app.should_quit {
                            break;
                        }
                        continue;
                    }
                    if !app.is_agent_passthrough_active()
                        && app.settings.shortcuts.palette.matches_crossterm(&key)
                    {
                        app.palette_open = true;
                        app.palette_query.clear();
                        app.palette_selected = 0;
                        continue;
                    }
                    // 0. If the worktree modal is open
                    if let Some(mode) = app.worktree_modal.as_ref().map(|m| m.mode.clone()) {
                        let is_worktree_toggle = app.settings.shortcuts.worktrees.matches_crossterm(&key);
                        match mode {
                            WorktreeModalMode::List => {
                                if is_worktree_toggle || key.code == KeyCode::Esc {
                                    app.worktree_modal = None;
                                    continue;
                                }
                                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                                if let Some(dir) = page_nav_direction_ct(&key, true) {
                                    if let Some(ref mut modal) = app.worktree_modal {
                                        let len = modal.filtered_entries().len();
                                        modal.selected = page_index(
                                            modal.selected,
                                            len,
                                            10,
                                            dir == PageDir::Down,
                                        );
                                        modal.error = None;
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Down => {
                                            if let Some(ref mut modal) = app.worktree_modal {
                                                let len = modal.filtered_entries().len();
                                                modal.selected =
                                                    cycle_index(modal.selected, len, true);
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Up => {
                                            if let Some(ref mut modal) = app.worktree_modal {
                                                let len = modal.filtered_entries().len();
                                                modal.selected =
                                                    cycle_index(modal.selected, len, false);
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Enter => {
                                            let target =
                                                app.worktree_modal.as_ref().and_then(|m| {
                                                    m.selected_entry().map(|e| e.path.clone())
                                                });
                                            if let Some(path) = target {
                                                app.request_switch_worktree(path);
                                            }
                                        }
                                        KeyCode::Char('o') | KeyCode::Char('O') if ctrl => {
                                            let target =
                                                app.worktree_modal.as_ref().and_then(|m| {
                                                    m.selected_entry().map(|e| e.path.clone())
                                                });
                                            if let Some(path) = target {
                                                app.worktree_modal = None;
                                                app.launch_new_instance_at(&path);
                                            }
                                        }
                                        KeyCode::Char('d') | KeyCode::Char('D') if ctrl => {
                                            let target = app
                                                .worktree_modal
                                                .as_ref()
                                                .and_then(|m| m.selected_entry().cloned());
                                            if let Some(entry) = target {
                                                app.request_delete_worktree(entry);
                                            }
                                        }
                                        KeyCode::Delete => {
                                            let target = app
                                                .worktree_modal
                                                .as_ref()
                                                .and_then(|m| m.selected_entry().cloned());
                                            if let Some(entry) = target {
                                                app.request_delete_worktree(entry);
                                            }
                                        }
                                        KeyCode::Char('r') | KeyCode::Char('R') if ctrl => {
                                            app.refresh_worktree_modal();
                                        }
                                        KeyCode::Backspace => {
                                            if let Some(ref mut modal) = app.worktree_modal {
                                                modal.query.pop();
                                                modal.selected = 0;
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Char(c)
                                            if !key.modifiers.intersects(
                                                KeyModifiers::CONTROL
                                                    | KeyModifiers::SUPER
                                                    | KeyModifiers::ALT,
                                            ) =>
                                        {
                                            if let Some(ref mut modal) = app.worktree_modal {
                                                modal.query.push(c);
                                                modal.selected = 0;
                                                modal.error = None;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            WorktreeModalMode::ConfirmUnsavedSwitch { target_path } => {
                                match key.code {
                                    KeyCode::Char('s') | KeyCode::Char('S') => {
                                        app.save_editor_and_switch_worktree(&target_path);
                                    }
                                    KeyCode::Char('d') | KeyCode::Char('D') => {
                                        app.switch_to_worktree(&target_path);
                                    }
                                    KeyCode::Esc | KeyCode::Char('c') | KeyCode::Char('n') => {
                                        if let Some(ref mut modal) = app.worktree_modal {
                                            modal.mode = WorktreeModalMode::List;
                                            modal.error = None;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            WorktreeModalMode::ConfirmDelete {
                                target,
                                force,
                                delete_branch,
                            } => {
                                if app.pending_worktree_delete.is_some() {
                                    if matches!(key.code, KeyCode::Esc) {
                                        app.worktree_modal = None;
                                    }
                                    continue;
                                }
                                match key.code {
                                    KeyCode::Char('f') | KeyCode::Char('F') => {
                                        if let Some(ref mut modal) = app.worktree_modal {
                                            modal.mode = WorktreeModalMode::ConfirmDelete {
                                                target,
                                                force: !force,
                                                delete_branch,
                                            };
                                            modal.error = None;
                                        }
                                    }
                                    KeyCode::Char('b') | KeyCode::Char('B') => {
                                        if target.branch_ref.is_some()
                                            && let Some(ref mut modal) = app.worktree_modal
                                        {
                                            modal.mode = WorktreeModalMode::ConfirmDelete {
                                                target,
                                                force,
                                                delete_branch: !delete_branch,
                                            };
                                            modal.error = None;
                                        }
                                    }
                                    KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                        app.execute_delete_worktree(target, force, delete_branch);
                                    }
                                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                        if let Some(ref mut modal) = app.worktree_modal {
                                            modal.mode = WorktreeModalMode::List;
                                            modal.error = None;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        continue;
                    }
                    // 0b1. If the Markdown preview modal is open (can sit on top of branch diff modal)
                    if app.markdown_preview_modal.is_some() {
                        let ctrl_or_super = key
                            .modifiers
                            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
                        let active_prompt = app
                            .markdown_preview_modal
                            .as_ref()
                            .map(|m| m.prompt.clone())
                            .unwrap_or(MarkdownPreviewPrompt::None);
                        if let MarkdownPreviewPrompt::OpenLink { url, local_md_path } =
                            active_prompt
                        {
                            match key.code {
                                KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                    }
                                }
                                KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                    }
                                    app.execute_markdown_preview_open_link(
                                        url,
                                        local_md_path,
                                        false,
                                    );
                                }
                                KeyCode::Char('o') | KeyCode::Char('O')
                                    if local_md_path.is_some() =>
                                {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                    }
                                    app.execute_markdown_preview_open_link(
                                        url,
                                        local_md_path,
                                        true,
                                    );
                                }
                                KeyCode::Char('c') | KeyCode::Char('C') => {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                    }
                                    match copy_to_clipboard(&url) {
                                        Ok(()) => {
                                            app.status_msg = format!("Copied {url}");
                                        }
                                        Err(err) => {
                                            app.status_msg = format!("Copy failed: {err}");
                                        }
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if active_prompt != MarkdownPreviewPrompt::None {
                            if ctrl_or_super
                                && !key.modifiers.contains(KeyModifiers::ALT)
                                && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
                            {
                                if let Ok(text) = read_from_clipboard()
                                    && let Some(ref mut modal) = app.markdown_preview_modal
                                {
                                    let sanitized = sanitize_single_line_paste(&text);
                                    if active_prompt == MarkdownPreviewPrompt::GotoLine {
                                        let digits: String = sanitized
                                            .chars()
                                            .filter(char::is_ascii_digit)
                                            .collect();
                                        single_line_insert_str(
                                            &mut modal.prompt_input,
                                            &mut modal.prompt_cursor,
                                            &digits,
                                        );
                                    } else {
                                        single_line_insert_str(
                                            &mut modal.prompt_input,
                                            &mut modal.prompt_cursor,
                                            &sanitized,
                                        );
                                    }
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                                continue;
                            }
                            match key.code {
                                KeyCode::Esc => {
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                        modal.prompt_input.clear();
                                        modal.prompt_cursor = 0;
                                    }
                                }
                                KeyCode::Enter => {
                                    let mut run_search = false;
                                    let mut invalid_line: Option<String> = None;
                                    if let Some(ref mut modal) = app.markdown_preview_modal {
                                        let input = modal.prompt_input.trim().to_string();
                                        match modal.prompt {
                                            MarkdownPreviewPrompt::GotoLine => {
                                                if let Ok(line_num) = input.parse::<usize>() {
                                                    modal.goto_line(line_num);
                                                } else if !input.is_empty() {
                                                    invalid_line = Some(input);
                                                }
                                            }
                                            MarkdownPreviewPrompt::Search => {
                                                modal.search_query = modal.prompt_input.clone();
                                                modal.search_match_idx = None;
                                                modal.recompute_search_matches();
                                                run_search = !modal.search_query.is_empty();
                                            }
                                            MarkdownPreviewPrompt::None
                                            | MarkdownPreviewPrompt::OpenLink { .. } => {}
                                        }
                                        modal.prompt = MarkdownPreviewPrompt::None;
                                        modal.prompt_input.clear();
                                        modal.prompt_cursor = 0;
                                    }
                                    if let Some(bad) = invalid_line {
                                        app.status_msg = format!("Invalid line number: {bad}");
                                    } else if run_search {
                                        app.markdown_preview_find_next(false);
                                    }
                                }
                                _ => {
                                    let digits_only =
                                        active_prompt == MarkdownPreviewPrompt::GotoLine;
                                    let handled =
                                        if let Some(ref mut modal) = app.markdown_preview_modal {
                                            handle_single_line_input_key_ct(
                                                &mut modal.prompt_input,
                                                &mut modal.prompt_cursor,
                                                &key,
                                                digits_only,
                                            )
                                        } else {
                                            false
                                        };
                                    if handled {
                                        app.editor_cursor_blink = std::time::Instant::now();
                                    } else if let Some(hint) = macos_option_meta_hint_ct(&key) {
                                        app.status_msg = hint;
                                    }
                                }
                            }
                            continue;
                        }
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(&mut last_selected_text);
                            continue;
                        }
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::GotoLine;
                                modal.prompt_input.clear();
                            }
                            continue;
                        }
                        if ctrl_or_super
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('f') | KeyCode::Char('F'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::Search;
                                modal.prompt_input.clear();
                            }
                            continue;
                        }
                        if key.code == KeyCode::F(3)
                            || (key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT)
                                && key.code == KeyCode::Char('n'))
                        {
                            app.markdown_preview_find_next(true);
                            continue;
                        }
                        if let Some(dir) = page_nav_direction_ct(&key, true) {
                            let step = markdown_preview_body_area.height.saturating_sub(2).max(10);
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                if modal.has_files_pane()
                                    && modal.focus == MarkdownPreviewFocus::Files
                                {
                                    let list_step = if markdown_preview_files_list_area.height > 0 {
                                        markdown_preview_files_list_area.height as usize
                                    } else {
                                        10
                                    };
                                    let next = page_index(
                                        modal.selected_file,
                                        modal.browse_files.len(),
                                        list_step,
                                        dir == PageDir::Down,
                                    );
                                    modal.select_browse_file(next);
                                } else if modal.show_summary
                                    && modal.focus == MarkdownPreviewFocus::Summary
                                    && !modal.headings.is_empty()
                                {
                                    let list_step = if markdown_preview_summary_list_area.height > 0
                                    {
                                        markdown_preview_summary_list_area.height as usize
                                    } else {
                                        10
                                    };
                                    let next = page_index(
                                        modal.selected_heading,
                                        modal.headings.len(),
                                        list_step,
                                        dir == PageDir::Down,
                                    );
                                    modal.jump_to_heading(next);
                                } else {
                                    match dir {
                                        PageDir::Up => {
                                            modal.scroll_y = modal.scroll_y.saturating_sub(step);
                                        }
                                        PageDir::Down => {
                                            modal.scroll_y = modal
                                                .scroll_y
                                                .saturating_add(step)
                                                .min(modal.max_scroll_y);
                                        }
                                    }
                                    modal.sync_selected_heading_to_scroll();
                                }
                            }
                            continue;
                        }
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                app.markdown_preview_modal = None;
                                app.clear_panel_selection();
                            }
                            KeyCode::Tab => {
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    modal.cycle_focus(true);
                                }
                            }
                            KeyCode::BackTab => {
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    modal.cycle_focus(false);
                                }
                            }
                            KeyCode::Enter => {
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    match modal.focus {
                                        MarkdownPreviewFocus::Files => {
                                            modal.focus = if modal.show_summary
                                                && !modal.headings.is_empty()
                                            {
                                                MarkdownPreviewFocus::Summary
                                            } else {
                                                MarkdownPreviewFocus::Content
                                            };
                                        }
                                        MarkdownPreviewFocus::Summary if modal.show_summary => {
                                            let idx = modal.selected_heading;
                                            modal.jump_to_heading(idx);
                                            modal.focus = MarkdownPreviewFocus::Content;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    if modal.has_files_pane()
                                        && modal.focus == MarkdownPreviewFocus::Files
                                    {
                                        let next = cycle_index(
                                            modal.selected_file,
                                            modal.browse_files.len(),
                                            false,
                                        );
                                        modal.select_browse_file(next);
                                    } else if modal.show_summary
                                        && modal.focus == MarkdownPreviewFocus::Summary
                                        && !modal.headings.is_empty()
                                    {
                                        let next = cycle_index(
                                            modal.selected_heading,
                                            modal.headings.len(),
                                            false,
                                        );
                                        modal.jump_to_heading(next);
                                    } else {
                                        modal.scroll_y = modal.scroll_y.saturating_sub(1);
                                        modal.sync_selected_heading_to_scroll();
                                    }
                                }
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    if modal.has_files_pane()
                                        && modal.focus == MarkdownPreviewFocus::Files
                                    {
                                        let next = cycle_index(
                                            modal.selected_file,
                                            modal.browse_files.len(),
                                            true,
                                        );
                                        modal.select_browse_file(next);
                                    } else if modal.show_summary
                                        && modal.focus == MarkdownPreviewFocus::Summary
                                        && !modal.headings.is_empty()
                                    {
                                        let next = cycle_index(
                                            modal.selected_heading,
                                            modal.headings.len(),
                                            true,
                                        );
                                        modal.jump_to_heading(next);
                                    } else {
                                        modal.scroll_y = modal
                                            .scroll_y
                                            .saturating_add(1)
                                            .min(modal.max_scroll_y);
                                        modal.sync_selected_heading_to_scroll();
                                    }
                                }
                            }
                            KeyCode::Left | KeyCode::Char('h') => {
                                if let Some(ref mut modal) = app.markdown_preview_modal
                                    && modal.focus == MarkdownPreviewFocus::Content
                                    && !modal.wrap
                                {
                                    modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                }
                            }
                            KeyCode::Right | KeyCode::Char('l') => {
                                if let Some(ref mut modal) = app.markdown_preview_modal
                                    && modal.focus == MarkdownPreviewFocus::Content
                                    && !modal.wrap
                                {
                                    modal.scroll_x =
                                        modal.scroll_x.saturating_add(4).min(modal.max_scroll_x);
                                }
                            }
                            KeyCode::Char('s') | KeyCode::Char('S') => {
                                app.toggle_markdown_preview_summary();
                            }
                            KeyCode::Char('u') | KeyCode::Char('U') => {
                                app.toggle_markdown_preview_link_urls();
                            }
                            KeyCode::Char('w') | KeyCode::Char('W') => {
                                app.toggle_markdown_preview_wrap();
                            }
                            KeyCode::Char('e') | KeyCode::Char('E') => {
                                app.edit_markdown_preview_file();
                            }
                            KeyCode::Char('o') | KeyCode::Char('O') => {
                                app.open_markdown_preview_file_in_app();
                            }
                            _ => {}
                        }
                        continue;
                    }
                    // 0b2. If the commit detail modal is open
                    if app.commit_detail_modal.is_some() {
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(&mut last_selected_text);
                            continue;
                        }
                        if let Some(dir) = page_nav_direction_ct(&key, true) {
                            if let Some(ref mut modal) = app.commit_detail_modal {
                                match dir {
                                    PageDir::Up => {
                                        modal.scroll_y = modal.scroll_y.saturating_sub(10);
                                    }
                                    PageDir::Down => {
                                        modal.scroll_y = modal
                                            .scroll_y
                                            .saturating_add(10)
                                            .min(modal.max_scroll_y);
                                    }
                                }
                            }
                            continue;
                        }
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                app.commit_detail_modal = None;
                                app.clear_panel_selection();
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.scroll_y = modal.scroll_y.saturating_sub(1);
                                }
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.scroll_y =
                                        modal.scroll_y.saturating_add(1).min(modal.max_scroll_y);
                                }
                            }
                            KeyCode::Left | KeyCode::Char('h') => {
                                if let Some(ref mut modal) = app.commit_detail_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                }
                            }
                            KeyCode::Right | KeyCode::Char('l') => {
                                if let Some(ref mut modal) = app.commit_detail_modal
                                    && !modal.wrap
                                {
                                    modal.scroll_x =
                                        modal.scroll_x.saturating_add(4).min(modal.max_scroll_x);
                                }
                            }
                            KeyCode::Char('w') | KeyCode::Char('W') => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.wrap = !modal.wrap;
                                    if modal.wrap {
                                        modal.scroll_x = 0;
                                    }
                                }
                                app.clear_panel_selection();
                            }
                            KeyCode::Char('c') | KeyCode::Char('C') => {
                                if let Some(ref modal) = app.commit_detail_modal {
                                    let short = &modal.hash[..modal.hash.len().min(7)];
                                    match copy_to_clipboard(&modal.hash) {
                                        Ok(()) => {
                                            app.status_msg = format!("Copied {short}");
                                        }
                                        Err(err) => {
                                            app.status_msg = format!("Copy failed: {err}");
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                        continue;
                    }
                    // 0c. If the branch diff modal is open
                    if let Some(mode) = app.branch_diff_modal.as_ref().map(|m| m.mode.clone()) {
                        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                        match mode {
                            BranchDiffModalMode::View => {
                                if app.panel_selection.is_some()
                                    && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                                    && matches!(
                                        key.modifiers,
                                        KeyModifiers::ALT | KeyModifiers::CONTROL
                                    )
                                {
                                    app.copy_active_panel_selection(&mut last_selected_text);
                                    continue;
                                }
                                if let Some(dir) = page_nav_direction_ct(&key, true) {
                                    let mut file_changed = false;
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        match modal.focus {
                                            BranchDiffFocus::Files => {
                                                let len = modal.files.len();
                                                if len > 0 {
                                                    let step = if branch_diff_list_area.height > 0 {
                                                        branch_diff_list_area.height as usize
                                                    } else {
                                                        10
                                                    };
                                                    let next = page_index(
                                                        modal.selected_file,
                                                        len,
                                                        step,
                                                        dir == PageDir::Down,
                                                    );
                                                    if next != modal.selected_file {
                                                        modal.selected_file = next;
                                                        modal.diff_scroll_y = 0;
                                                        modal.diff_scroll_x = 0;
                                                        file_changed = true;
                                                    }
                                                }
                                            }
                                            BranchDiffFocus::Diff => {
                                                let step = if modal.diff_viewport_height > 1 {
                                                    modal.diff_viewport_height - 1
                                                } else {
                                                    10
                                                };
                                                match dir {
                                                    PageDir::Down => {
                                                        let max_y =
                                                            modal.max_diff_vertical_scroll();
                                                        modal.diff_scroll_y = modal
                                                            .diff_scroll_y
                                                            .saturating_add(step)
                                                            .min(max_y);
                                                    }
                                                    PageDir::Up => {
                                                        modal.diff_scroll_y = modal
                                                            .diff_scroll_y
                                                            .saturating_sub(step);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if file_changed {
                                        app.clear_panel_selection();
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                            app.branch_diff_modal = None;
                                            app.clear_panel_selection();
                                        }
                                        KeyCode::Tab | KeyCode::BackTab => {
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                modal.focus = match modal.focus {
                                                    BranchDiffFocus::Files => BranchDiffFocus::Diff,
                                                    BranchDiffFocus::Diff => BranchDiffFocus::Files,
                                                };
                                            }
                                        }
                                        KeyCode::Char('t') | KeyCode::Char('T') => {
                                            if app.branch_diff_modal.as_ref().is_some_and(|m| {
                                                m.source == DiffPreviewSource::BranchVsTarget
                                            }) {
                                                app.open_branch_diff_target_picker();
                                            }
                                        }
                                        KeyCode::Char('r') | KeyCode::Char('R') => {
                                            app.refresh_branch_diff_modal();
                                        }
                                        KeyCode::Char('w') | KeyCode::Char('W') => {
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                modal.diff_wrap = !modal.diff_wrap;
                                                modal.diff_scroll_x = 0;
                                            }
                                            app.clear_panel_selection();
                                        }
                                        KeyCode::Char('p') | KeyCode::Char('P') => {
                                            app.open_branch_diff_selected_markdown_preview();
                                        }
                                        KeyCode::Left => {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && modal.focus == BranchDiffFocus::Diff
                                            {
                                                modal.diff_scroll_x =
                                                    modal.diff_scroll_x.saturating_sub(4);
                                            }
                                        }
                                        KeyCode::Right => {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && modal.focus == BranchDiffFocus::Diff
                                            {
                                                let max_x = modal.max_diff_horizontal_scroll();
                                                modal.diff_scroll_x = modal
                                                    .diff_scroll_x
                                                    .saturating_add(4)
                                                    .min(max_x);
                                            }
                                        }
                                        KeyCode::Enter => {
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                modal.focus = BranchDiffFocus::Diff;
                                            }
                                        }
                                        KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                                            let mut file_changed = false;
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                match modal.focus {
                                                    BranchDiffFocus::Files => {
                                                        let len = modal.files.len();
                                                        if len > 0 {
                                                            modal.selected_file = cycle_index(
                                                                modal.selected_file,
                                                                len,
                                                                true,
                                                            );
                                                            modal.diff_scroll_y = 0;
                                                            modal.diff_scroll_x = 0;
                                                            file_changed = true;
                                                        }
                                                    }
                                                    BranchDiffFocus::Diff => {
                                                        let max_y =
                                                            modal.max_diff_vertical_scroll();
                                                        modal.diff_scroll_y = modal
                                                            .diff_scroll_y
                                                            .saturating_add(1)
                                                            .min(max_y);
                                                    }
                                                }
                                            }
                                            if file_changed {
                                                app.clear_panel_selection();
                                            }
                                        }
                                        KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                                            let mut file_changed = false;
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                match modal.focus {
                                                    BranchDiffFocus::Files => {
                                                        let len = modal.files.len();
                                                        if len > 0 {
                                                            modal.selected_file = cycle_index(
                                                                modal.selected_file,
                                                                len,
                                                                false,
                                                            );
                                                            modal.diff_scroll_y = 0;
                                                            modal.diff_scroll_x = 0;
                                                            file_changed = true;
                                                        }
                                                    }
                                                    BranchDiffFocus::Diff => {
                                                        modal.diff_scroll_y =
                                                            modal.diff_scroll_y.saturating_sub(1);
                                                    }
                                                }
                                            }
                                            if file_changed {
                                                app.clear_panel_selection();
                                            }
                                        }
                                        _ if ctrl => {}
                                        _ => {}
                                    }
                                }
                            }
                            BranchDiffModalMode::SelectTarget { .. } => {
                                if let Some(dir) = page_nav_direction_ct(&key, true) {
                                    if let Some(ref mut modal) = app.branch_diff_modal
                                        && let BranchDiffModalMode::SelectTarget {
                                            ref query,
                                            ref branches,
                                            ref mut selected,
                                        } = modal.mode
                                    {
                                        let len = BranchDiffModalState::filtered_target_branches(
                                            query, branches,
                                        )
                                        .len();
                                        *selected =
                                            page_index(*selected, len, 10, dir == PageDir::Down);
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Esc => {
                                            if let Some(ref mut modal) = app.branch_diff_modal {
                                                modal.mode = BranchDiffModalMode::View;
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Down => {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && let BranchDiffModalMode::SelectTarget {
                                                    ref query,
                                                    ref branches,
                                                    ref mut selected,
                                                } = modal.mode
                                            {
                                                let len =
                                                    BranchDiffModalState::filtered_target_branches(
                                                        query, branches,
                                                    )
                                                    .len();
                                                *selected = cycle_index(*selected, len, true);
                                            }
                                        }
                                        KeyCode::Up => {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && let BranchDiffModalMode::SelectTarget {
                                                    ref query,
                                                    ref branches,
                                                    ref mut selected,
                                                } = modal.mode
                                            {
                                                let len =
                                                    BranchDiffModalState::filtered_target_branches(
                                                        query, branches,
                                                    )
                                                    .len();
                                                *selected = cycle_index(*selected, len, false);
                                            }
                                        }
                                        KeyCode::Enter => {
                                            let chosen =
                                                app.branch_diff_modal.as_ref().and_then(|m| {
                                                    if let BranchDiffModalMode::SelectTarget {
                                                        query,
                                                        branches,
                                                        selected,
                                                    } = &m.mode
                                                    {
                                                        let filtered =
                                                BranchDiffModalState::filtered_target_branches(
                                                    query, branches,
                                                );
                                                        filtered
                                                            .get((*selected).min(
                                                                filtered.len().saturating_sub(1),
                                                            ))
                                                            .map(|s| (*s).clone())
                                                    } else {
                                                        None
                                                    }
                                                });
                                            if let Some(target) = chosen {
                                                app.set_branch_diff_target(target);
                                            }
                                        }
                                        KeyCode::Backspace => {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && let BranchDiffModalMode::SelectTarget {
                                                    ref mut query,
                                                    ref mut selected,
                                                    ..
                                                } = modal.mode
                                            {
                                                query.pop();
                                                *selected = 0;
                                            }
                                        }
                                        KeyCode::Char(c)
                                            if !key.modifiers.intersects(
                                                KeyModifiers::CONTROL
                                                    | KeyModifiers::SUPER
                                                    | KeyModifiers::ALT,
                                            ) =>
                                        {
                                            if let Some(ref mut modal) = app.branch_diff_modal
                                                && let BranchDiffModalMode::SelectTarget {
                                                    ref mut query,
                                                    ref mut selected,
                                                    ..
                                                } = modal.mode
                                            {
                                                query.push(c);
                                                *selected = 0;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    // 0b. If the project modal is open
                    if let Some(mode) = app.project_modal.as_ref().map(|m| m.mode.clone()) {
                        match mode {
                            ProjectModalMode::List => {
                                if key.code == KeyCode::Esc {
                                    app.close_project_modal();
                                    continue;
                                }
                                let filtered_len = app
                                    .project_modal
                                    .as_ref()
                                    .map(|m| filtered_project_entries(m).len())
                                    .unwrap_or(0);
                                if let Some(dir) = page_nav_direction_ct(&key, true) {
                                    if let Some(ref mut modal) = app.project_modal {
                                        modal.selected = page_index(
                                            modal.selected,
                                            filtered_len,
                                            10,
                                            dir == PageDir::Down,
                                        );
                                        modal.error = None;
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Down => {
                                            if let Some(ref mut modal) = app.project_modal {
                                                modal.selected =
                                                    cycle_index(modal.selected, filtered_len, true);
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Up => {
                                            if let Some(ref mut modal) = app.project_modal {
                                                modal.selected = cycle_index(
                                                    modal.selected,
                                                    filtered_len,
                                                    false,
                                                );
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Enter => {
                                            let target = app.project_modal.as_ref().and_then(|m| {
                                                let filtered = filtered_project_entries(m);
                                                filtered
                                                    .get(
                                                        m.selected
                                                            .min(filtered.len().saturating_sub(1)),
                                                    )
                                                    .map(|e| e.path.clone())
                                            });
                                            if let Some(path) = target {
                                                app.request_switch_project(path);
                                            }
                                        }
                                        KeyCode::Char('a') | KeyCode::Char('A')
                                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                        {
                                            app.add_current_project();
                                        }
                                        KeyCode::Insert => {
                                            app.add_current_project();
                                        }
                                        KeyCode::Delete => {
                                            app.request_delete_selected_project();
                                        }
                                        KeyCode::Char('d') | KeyCode::Char('D')
                                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                        {
                                            app.request_delete_selected_project();
                                        }
                                        KeyCode::Backspace => {
                                            let should_delete =
                                                key.modifiers.contains(KeyModifiers::CONTROL)
                                                    || app
                                                        .project_modal
                                                        .as_ref()
                                                        .is_some_and(|m| m.query.is_empty());
                                            if should_delete {
                                                app.request_delete_selected_project();
                                            } else if let Some(ref mut modal) = app.project_modal {
                                                modal.query.pop();
                                                modal.selected = 0;
                                                modal.error = None;
                                                modal.status = None;
                                            }
                                        }
                                        KeyCode::Char(c)
                                            if !key.modifiers.intersects(
                                                KeyModifiers::CONTROL
                                                    | KeyModifiers::SUPER
                                                    | KeyModifiers::ALT,
                                            ) =>
                                        {
                                            if let Some(ref mut modal) = app.project_modal {
                                                modal.query.push(c);
                                                modal.selected = 0;
                                                modal.error = None;
                                                modal.status = None;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            ProjectModalMode::ConfirmUnsavedSwitch { target_path } => {
                                match key.code {
                                    KeyCode::Char('s') | KeyCode::Char('S') => {
                                        app.save_editor_and_switch_project(&target_path);
                                    }
                                    KeyCode::Char('d') | KeyCode::Char('D') => {
                                        app.switch_to_project(&target_path);
                                    }
                                    KeyCode::Esc => {
                                        if let Some(ref mut modal) = app.project_modal {
                                            modal.mode = ProjectModalMode::List;
                                            modal.error = None;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            ProjectModalMode::ConfirmDelete { entry } => match key.code {
                                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                    app.execute_delete_project(entry);
                                }
                                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                    if let Some(ref mut modal) = app.project_modal {
                                        modal.mode = ProjectModalMode::List;
                                        modal.error = None;
                                    }
                                }
                                _ => {}
                            },
                        }
                        continue;
                    }
                    // 0c. If the local terminal favorite commands modal is open
                    if let Some(mode) = app.terminal_commands_modal.as_ref().map(|m| m.mode.clone())
                    {
                        let is_toggle = app.settings.shortcuts.terminal_commands.matches_crossterm(&key);
                        match mode {
                            TerminalCommandsModalMode::List => {
                                if is_toggle || key.code == KeyCode::Esc {
                                    app.terminal_commands_modal = None;
                                    continue;
                                }
                                let filtered_len = app
                                    .terminal_commands_modal
                                    .as_ref()
                                    .map(|m| {
                                        filtered_terminal_commands(
                                            &app.settings.terminal_commands,
                                            &m.query,
                                        )
                                        .len()
                                    })
                                    .unwrap_or(0);
                                if let Some(dir) = page_nav_direction_ct(&key, false) {
                                    if let Some(ref mut modal) = app.terminal_commands_modal {
                                        modal.selected = page_index(
                                            modal.selected,
                                            filtered_len,
                                            10,
                                            dir == PageDir::Down,
                                        );
                                        modal.error = None;
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Down => {
                                            if key
                                                .modifiers
                                                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
                                            {
                                                app.move_selected_terminal_command(false);
                                            } else if let Some(ref mut modal) =
                                                app.terminal_commands_modal
                                            {
                                                modal.selected =
                                                    cycle_index(modal.selected, filtered_len, true);
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Up => {
                                            if key
                                                .modifiers
                                                .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
                                            {
                                                app.move_selected_terminal_command(true);
                                            } else if let Some(ref mut modal) =
                                                app.terminal_commands_modal
                                            {
                                                modal.selected = cycle_index(
                                                    modal.selected,
                                                    filtered_len,
                                                    false,
                                                );
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Enter => {
                                            app.run_selected_terminal_command();
                                        }
                                        KeyCode::Char('a') | KeyCode::Char('A')
                                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                        {
                                            app.start_add_terminal_command();
                                        }
                                        KeyCode::Insert => {
                                            app.start_add_terminal_command();
                                        }
                                        KeyCode::Char('e') | KeyCode::Char('E')
                                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                        {
                                            app.start_edit_selected_terminal_command();
                                        }
                                        KeyCode::Delete => {
                                            app.request_delete_selected_terminal_command();
                                        }
                                        KeyCode::Char('d') | KeyCode::Char('D')
                                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                                        {
                                            app.request_delete_selected_terminal_command();
                                        }
                                        KeyCode::Backspace => {
                                            if let Some(ref mut modal) = app.terminal_commands_modal
                                            {
                                                modal.query.pop();
                                                modal.selected = 0;
                                                modal.error = None;
                                                modal.status = None;
                                            }
                                        }
                                        KeyCode::Char(c)
                                            if !key.modifiers.intersects(
                                                KeyModifiers::CONTROL
                                                    | KeyModifiers::SUPER
                                                    | KeyModifiers::ALT,
                                            ) =>
                                        {
                                            if let Some(ref mut modal) = app.terminal_commands_modal
                                            {
                                                modal.query.push(c);
                                                modal.selected = 0;
                                                modal.error = None;
                                                modal.status = None;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            TerminalCommandsModalMode::Form { .. } => {
                                let ctrl_or_super = key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
                                if ctrl_or_super
                                    && !key.modifiers.contains(KeyModifiers::ALT)
                                    && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
                                {
                                    if let Ok(text) = read_from_clipboard()
                                        && let Some(ref mut modal) = app.terminal_commands_modal
                                        && let TerminalCommandsModalMode::Form {
                                            ref mut command,
                                            ref mut command_cursor,
                                            ref mut alias,
                                            ref mut alias_cursor,
                                            focus_alias,
                                            ..
                                        } = modal.mode
                                    {
                                        let sanitized = sanitize_single_line_paste(&text);
                                        if focus_alias {
                                            single_line_insert_str(alias, alias_cursor, &sanitized);
                                        } else {
                                            single_line_insert_str(
                                                command,
                                                command_cursor,
                                                &sanitized,
                                            );
                                        }
                                        modal.error = None;
                                    }
                                } else {
                                    match key.code {
                                        KeyCode::Esc => {
                                            if let Some(ref mut modal) = app.terminal_commands_modal
                                            {
                                                modal.mode = TerminalCommandsModalMode::List;
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Tab
                                        | KeyCode::BackTab
                                        | KeyCode::Up
                                        | KeyCode::Down => {
                                            if let Some(ref mut modal) = app.terminal_commands_modal
                                                && let TerminalCommandsModalMode::Form {
                                                    ref mut focus_alias,
                                                    ..
                                                } = modal.mode
                                            {
                                                *focus_alias = !*focus_alias;
                                                modal.error = None;
                                            }
                                        }
                                        KeyCode::Enter => {
                                            app.submit_terminal_command_form();
                                        }
                                        _ => {
                                            if let Some(ref mut modal) = app.terminal_commands_modal
                                                && let TerminalCommandsModalMode::Form {
                                                    ref mut command,
                                                    ref mut command_cursor,
                                                    ref mut alias,
                                                    ref mut alias_cursor,
                                                    focus_alias,
                                                    ..
                                                } = modal.mode
                                            {
                                                let handled = if focus_alias {
                                                    handle_single_line_input_key_ct(
                                                        alias,
                                                        alias_cursor,
                                                        &key,
                                                        false,
                                                    )
                                                } else {
                                                    handle_single_line_input_key_ct(
                                                        command,
                                                        command_cursor,
                                                        &key,
                                                        false,
                                                    )
                                                };
                                                if handled {
                                                    modal.error = None;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            TerminalCommandsModalMode::ConfirmDelete { index, .. } => {
                                match key.code {
                                    KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                        app.execute_delete_terminal_command(index);
                                    }
                                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                        if let Some(ref mut modal) = app.terminal_commands_modal {
                                            modal.mode = TerminalCommandsModalMode::List;
                                            modal.error = None;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        continue;
                    }
                    if !app.has_modal_open()
                        && app.panel_selection.is_some()
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                        && key.modifiers == KeyModifiers::ALT
                    {
                        app.copy_active_panel_selection(&mut last_selected_text);
                        continue;
                    }
                    // 1. If the floating editor is open
                    if let Some(path) = app.editing_file.clone() {
                        app.handle_editor_key_ct(&key, &path, editor_inner_area);
                        continue;
                    }

                    // 2. If the commit popup is open
                    if app.commit_popup {
                        app.handle_commit_popup_key_with_width_ct(
                            &key,
                            commit_input_area.width as usize,
                        );
                        continue;
                    }

                    // 2b. If the revert confirmation popup is open
                    if let Some(target) = app.confirm_revert.clone() {
                        match key.code {
                            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                app.confirm_revert = None;
                                app.execute_revert(target);
                            }
                            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                app.confirm_revert = None;
                                app.status_msg = "Revert canceled".into();
                            }
                            _ => {}
                        }
                        continue;
                    }

                    // 2b-push. If the push confirmation popup is open
                    if app.confirm_push.is_some() {
                        match key.code {
                            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                app.execute_confirm_push();
                            }
                            KeyCode::F(8) => {
                                app.push_force_with_lease = !app.push_force_with_lease;
                            }
                            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                app.cancel_confirm_push();
                            }
                            _ => {}
                        }
                        continue;
                    }

                    // 2b-reset. If the history reset confirmation popup is open
                    if let Some(target) = app.confirm_history_reset.clone() {
                        match key.code {
                            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                app.confirm_history_reset = None;
                                app.execute_history_reset(target);
                            }
                            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                app.confirm_history_reset = None;
                                app.status_msg = "Reset canceled".into();
                            }
                            _ => {}
                        }
                        continue;
                    }

                    // 2b-tag. If the add-tag modal is open
                    if app.tag_modal.is_some() {
                        app.handle_tag_modal_key_ct(&key);
                        continue;
                    }

                    // 2c. If the agent queue delete/clear confirmation popup is open
                    if let Some(target) = app.confirm_agent_queue_delete.clone() {
                        match key.code {
                            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                app.confirm_agent_queue_delete = None;
                                app.execute_agent_queue_delete(target);
                            }
                            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                                app.confirm_agent_queue_delete = None;
                                app.status_msg = "Queue delete canceled".into();
                            }
                            _ => {}
                        }
                        continue;
                    }

                    if app.focus == Focus::AgentQueue && app.agent_queue_editing.is_some() {
                        app.handle_agent_queue_input_key_ct(&key);
                        continue;
                    }

                    if app.matches_agent_passthrough_shortcut_ct(&key) {
                        app.toggle_agent_passthrough();
                        continue;
                    }

                    // 4. Global shortcuts (disabled while agent passthrough is active on the Agent panel)
                    if !app.is_agent_passthrough_active() {
                        if app.focus == Focus::AgentQueue
                            && matches!(key.code, KeyCode::Up | KeyCode::Down)
                            && key.modifiers.intersects(
                                KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL,
                            )
                        {
                            app.handle_agent_queue_key_ct(&key);
                            continue;
                        }
                        if app.handle_global_focus_shortcut_ct(&key) {
                            continue;
                        }
                        if app.settings.shortcuts.focus_prev.matches_crossterm(&key) {
                            app.focus_prev();
                            continue;
                        }
                        if app.settings.shortcuts.focus_next.matches_crossterm(&key) {
                            app.focus_next();
                            continue;
                        }
                        if app.settings.shortcuts.quit.matches_crossterm(&key) {
                            break;
                        }
                        if app.settings.shortcuts.commit.matches_crossterm(&key) {
                            app.commit_popup = true;
                            app.commit_cursor =
                                clamp_char_boundary(&app.commit_msg, app.commit_msg.len());
                            app.commit_selection_anchor = None;
                            continue;
                        }
                        if app.settings.shortcuts.push.matches_crossterm(&key) {
                            app.request_push();
                            continue;
                        }
                        if app.settings.shortcuts.pull.matches_crossterm(&key) {
                            app.run_git_cmd(&["pull"]);
                            continue;
                        }
                        if app.settings.shortcuts.toggle_mouse.matches_crossterm(&key) {
                            app.toggle_mouse();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_agent.matches_crossterm(&key) {
                            app.toggle_agent_panel();
                            continue;
                        }
                        if app.agent_active_launcher.is_some()
                            && app.active_status_hint()
                                == Some(StatusHintAction::SetAgentAutoLaunch)
                            && app.settings.shortcuts.set_agent_auto_launch.matches_crossterm(&key)
                        {
                            app.set_active_agent_as_auto_launch();
                            continue;
                        }
                        if app.active_status_hint() == Some(StatusHintAction::AddProject)
                            && app.settings.shortcuts.add_project.matches_crossterm(&key)
                        {
                            app.add_current_project();
                            continue;
                        }
                        if app.settings.shortcuts.worktrees.matches_crossterm(&key) {
                            app.open_worktree_modal();
                            continue;
                        }
                        if app.settings.shortcuts.terminal_commands.matches_crossterm(&key) {
                            app.open_terminal_commands_modal();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_term_maximize.matches_crossterm(&key) {
                            app.toggle_term_maximize();
                            continue;
                        }
                    }

                    // 4. Controls for the active panel
                    match app.focus {
                        Focus::Files => {
                            if app.settings.shortcuts.open_folder.matches_crossterm(&key) {
                                app.open_repo_folder();
                            } else if let Some(dir) = page_nav_direction_ct(&key, true) {
                                let step = if files_list_area.height > 0 {
                                    files_list_area.height as usize
                                } else {
                                    10
                                };
                                app.select_file(page_index(
                                    app.selected_file,
                                    app.files.len(),
                                    step,
                                    dir == PageDir::Down,
                                ));
                            } else {
                                match key.code {
                                    KeyCode::Down | KeyCode::Char('k') => {
                                        app.select_file(cycle_index(
                                            app.selected_file,
                                            app.files.len(),
                                            true,
                                        ));
                                    }
                                    KeyCode::Up | KeyCode::Char('j') => {
                                        app.select_file(cycle_index(
                                            app.selected_file,
                                            app.files.len(),
                                            false,
                                        ));
                                    }
                                    KeyCode::Enter => app.open_selected_file(),
                                    KeyCode::Char('e')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_file();
                                    }
                                    KeyCode::Char('p')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_markdown_preview();
                                    }
                                    KeyCode::Char('o')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_file_in_app();
                                    }
                                    KeyCode::Char('r') | KeyCode::Char('R')
                                        if key.modifiers.contains(KeyModifiers::ALT) =>
                                    {
                                        app.request_revert_all();
                                    }
                                    KeyCode::Char('r')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.request_revert_selected();
                                    }
                                    _ => app.maybe_hint_macos_option_as_meta_ct(&key),
                                }
                            }
                        }
                        Focus::Diff => {
                            if app.settings.shortcuts.open_folder.matches_crossterm(&key) {
                                app.open_repo_folder();
                            } else if let Some(dir) = page_nav_direction_ct(&key, true) {
                                let step = app.diff_viewport_height.saturating_sub(1).max(1);
                                match dir {
                                    PageDir::Down => app.scroll_diff_down(step),
                                    PageDir::Up => {
                                        app.diff_scroll = app.diff_scroll.saturating_sub(step);
                                    }
                                }
                            } else {
                                match key.code {
                                    KeyCode::Down | KeyCode::Char('k') => app.scroll_diff_down(1),
                                    KeyCode::Up | KeyCode::Char('j') => {
                                        app.diff_scroll = app.diff_scroll.saturating_sub(1);
                                    }
                                    KeyCode::Right | KeyCode::Char('l') => app.scroll_diff_right(4),
                                    KeyCode::Left | KeyCode::Char('h') => app.scroll_diff_left(4),
                                    KeyCode::Enter => app.open_selected_file(),
                                    KeyCode::Char('e')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_file();
                                    }
                                    KeyCode::Char('p')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_markdown_preview();
                                    }
                                    KeyCode::Char('o')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_file_in_app();
                                    }
                                    KeyCode::Char('w') => app.toggle_diff_wrap(),
                                    _ => app.maybe_hint_macos_option_as_meta_ct(&key),
                                }
                            }
                        }
                        Focus::Term => {
                            if let Some(dir) = pty_scrollback_page_dir_ct(&key) {
                                let step = term_body_area.height.saturating_sub(1).max(1) as usize;
                                if !main_pty.scroll_page(dir == PageDir::Up, step) {
                                    main_pty.write_crossterm_key(&key);
                                }
                            } else {
                                main_pty.write_crossterm_key(&key);
                            }
                        }
                        Focus::RemoteTerm => {
                            if let Some(ref mut pty) = remote_pty {
                                if let Some(dir) = pty_scrollback_page_dir_ct(&key) {
                                    let step =
                                        remote_body_area.height.saturating_sub(1).max(1) as usize;
                                    if !pty.scroll_page(dir == PageDir::Up, step) {
                                        pty.write_crossterm_key(&key);
                                    }
                                } else {
                                    pty.write_crossterm_key(&key);
                                }
                            } else {
                                match app.remote_term_state.clone() {
                                    RemoteTermState::Exited { host, .. } => match key.code {
                                        KeyCode::Enter => {
                                            app.remote_pending_connect = Some(host);
                                        }
                                        KeyCode::Esc => {
                                            app.remote_term_state = RemoteTermState::Selecting;
                                            app.remote_error = None;
                                        }
                                        _ => {}
                                    },
                                    RemoteTermState::EnteringHost => {
                                        let ctrl_or_super = key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::SUPER,
                                        );
                                        if ctrl_or_super
                                            && !key.modifiers.contains(KeyModifiers::ALT)
                                            && matches!(
                                                key.code,
                                                KeyCode::Char('v') | KeyCode::Char('V')
                                            )
                                        {
                                            if let Ok(text) = read_from_clipboard() {
                                                let sanitized = sanitize_single_line_paste(&text);
                                                single_line_insert_str(
                                                    &mut app.remote_custom_host,
                                                    &mut app.remote_custom_host_cursor,
                                                    sanitized.trim(),
                                                );
                                            }
                                        } else {
                                            match key.code {
                                                KeyCode::Esc => {
                                                    app.remote_term_state =
                                                        RemoteTermState::Selecting;
                                                }
                                                KeyCode::Enter => {
                                                    let target =
                                                        app.remote_custom_host.trim().to_string();
                                                    if !target.is_empty() {
                                                        app.remote_pending_connect = Some(target);
                                                    }
                                                }
                                                _ => {
                                                    handle_single_line_input_key_ct(
                                                        &mut app.remote_custom_host,
                                                        &mut app.remote_custom_host_cursor,
                                                        &key,
                                                        false,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    RemoteTermState::Selecting => {
                                        if key.code == KeyCode::Esc && app.remote_error.is_some() {
                                            app.remote_error = None;
                                        } else {
                                            let total = app.remote_hosts.len() + 2;
                                            if let Some(dir) = page_nav_direction_ct(&key, true) {
                                                let step = remote_body_area
                                                    .height
                                                    .saturating_sub(2)
                                                    .max(1)
                                                    as usize;
                                                app.remote_selected_host = page_index(
                                                    app.remote_selected_host,
                                                    total,
                                                    step,
                                                    dir == PageDir::Down,
                                                );
                                            } else {
                                                match key.code {
                                                    KeyCode::Down | KeyCode::Char('k') => {
                                                        app.remote_selected_host = cycle_index(
                                                            app.remote_selected_host,
                                                            total,
                                                            true,
                                                        );
                                                    }
                                                    KeyCode::Up | KeyCode::Char('j') => {
                                                        app.remote_selected_host = cycle_index(
                                                            app.remote_selected_host,
                                                            total,
                                                            false,
                                                        );
                                                    }
                                                    KeyCode::Char('r') => {
                                                        app.remote_hosts = load_ssh_config_hosts();
                                                        app.remote_selected_host = 0;
                                                        app.status_msg = format!(
                                                            "Reloaded ~/.ssh/config ({} hosts)",
                                                            app.remote_hosts.len()
                                                        );
                                                    }
                                                    KeyCode::Enter => {
                                                        let idx = app
                                                            .remote_selected_host
                                                            .min(total.saturating_sub(1));
                                                        if idx < app.remote_hosts.len() {
                                                            if let Some(entry) =
                                                                app.remote_hosts.get(idx)
                                                            {
                                                                app.remote_pending_connect =
                                                                    Some(entry.alias.clone());
                                                            }
                                                        } else if idx == app.remote_hosts.len() {
                                                            app.remote_custom_host.clear();
                                                            app.remote_term_state =
                                                                RemoteTermState::EnteringHost;
                                                        } else {
                                                            app.remote_pending_local = true;
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    }
                                    RemoteTermState::Connected { .. } | RemoteTermState::Local => {}
                                }
                            }
                        }
                        Focus::Agent => {
                            if let Some(ref mut pty) = agent_pty {
                                if !app.is_agent_passthrough_active()
                                    && let Some(dir) = pty_scrollback_page_dir_ct(&key)
                                {
                                    let step =
                                        agent_body_area.height.saturating_sub(1).max(1) as usize;
                                    if pty.scroll_page(dir == PageDir::Up, step) {
                                        continue;
                                    }
                                }
                                pty.write_crossterm_key(&key);
                                app.clear_agent_done_notify();
                                if app.status_msg.ends_with(" finished") {
                                    app.status_msg.clear();
                                }
                                if key.code == KeyCode::Enter && key.modifiers == KeyModifiers::NONE
                                {
                                    app.note_agent_turn_submitted(Instant::now(), pty.output_seq());
                                } else {
                                    app.clear_agent_turn_pending();
                                }
                            } else if key.code == KeyCode::Esc && app.agent_error.is_some() {
                                app.agent_error = None;
                            } else {
                                let active = app.settings.active_agent_launchers();
                                if !active.is_empty() {
                                    let len = active.len();
                                    if let Some(dir) = page_nav_direction_ct(&key, true) {
                                        let step = agent_body_area.height.saturating_sub(2).max(1)
                                            as usize;
                                        app.agent_selected_launcher = page_index(
                                            app.agent_selected_launcher,
                                            len,
                                            step,
                                            dir == PageDir::Down,
                                        );
                                    } else {
                                        match key.code {
                                            KeyCode::Down | KeyCode::Char('k') => {
                                                app.agent_selected_launcher = cycle_index(
                                                    app.agent_selected_launcher,
                                                    len,
                                                    true,
                                                );
                                            }
                                            KeyCode::Up | KeyCode::Char('j') => {
                                                app.agent_selected_launcher = cycle_index(
                                                    app.agent_selected_launcher,
                                                    len,
                                                    false,
                                                );
                                            }
                                            KeyCode::Enter => {
                                                let vis_idx =
                                                    app.agent_selected_launcher.min(len - 1);
                                                let real_idx = active[vis_idx].0;
                                                app.request_launch_agent(real_idx);
                                            }
                                            KeyCode::Char('n') => {
                                                let vis_idx =
                                                    app.agent_selected_launcher.min(len - 1);
                                                let real_idx = active[vis_idx].0;
                                                app.request_launch_agent_with_resume(
                                                    real_idx,
                                                    Some(false),
                                                );
                                            }
                                            KeyCode::Char('r') => {
                                                let vis_idx =
                                                    app.agent_selected_launcher.min(len - 1);
                                                let real_idx = active[vis_idx].0;
                                                app.request_launch_agent_with_resume(
                                                    real_idx,
                                                    Some(true),
                                                );
                                            }
                                            KeyCode::Char(c @ '1'..='9') => {
                                                let vis_idx = (c as usize) - ('1' as usize);
                                                if let Some(&(real_idx, _)) = active.get(vis_idx) {
                                                    app.request_launch_agent(real_idx);
                                                }
                                            }
                                            _ => app.maybe_hint_macos_option_as_meta_ct(&key),
                                        }
                                    }
                                }
                            }
                        }
                        Focus::AgentQueue => app.handle_agent_queue_key_ct(&key),
                        Focus::History => {
                            if let Some(dir) = page_nav_direction_ct(&key, true) {
                                let step = (app.history_viewport_height as usize).max(1);
                                match dir {
                                    PageDir::Up => {
                                        app.select_history(
                                            app.selected_history.saturating_sub(step),
                                        );
                                    }
                                    PageDir::Down => {
                                        app.select_history(app.selected_history + step);
                                    }
                                }
                            } else {
                                match key.code {
                                    KeyCode::Char('b') => app.toggle_history_branch_only(),
                                    KeyCode::Char('i') => app.open_commit_detail_modal(),
                                    KeyCode::Char('d') => app.open_commit_diff_modal(),
                                    KeyCode::Char('w') => app.open_commit_working_tree_diff_modal(),
                                    KeyCode::Char('t') => app.request_tag_commit(),
                                    KeyCode::Char('c') => {
                                        app.copy_selected_history_hash();
                                    }
                                    KeyCode::Char('o') | KeyCode::Enter => {
                                        app.open_selected_history_commit();
                                    }
                                    KeyCode::F(9) if key.modifiers.is_empty() => {
                                        app.open_repo_in_browser();
                                    }
                                    KeyCode::Up | KeyCode::Char('j') => {
                                        app.select_history(app.selected_history.saturating_sub(1));
                                    }
                                    KeyCode::Down | KeyCode::Char('k') => {
                                        app.select_history(app.selected_history + 1);
                                    }
                                    _ => app.maybe_hint_macos_option_as_meta_ct(&key),
                                }
                            }
                        }
                    }
                }
                Event::Paste(text) => {
                    needs_redraw = true;
                    if app.palette_open {
                        app.palette_query
                            .push_str(&sanitize_single_line_paste(&text));
                        app.palette_selected = 0;
                    } else if let Some(ref mut modal) = app.markdown_preview_modal
                        && matches!(
                            modal.prompt,
                            MarkdownPreviewPrompt::Search | MarkdownPreviewPrompt::GotoLine
                        )
                    {
                        let sanitized = sanitize_single_line_paste(&text);
                        if modal.prompt == MarkdownPreviewPrompt::GotoLine {
                            let digits: String =
                                sanitized.chars().filter(char::is_ascii_digit).collect();
                            single_line_insert_str(
                                &mut modal.prompt_input,
                                &mut modal.prompt_cursor,
                                &digits,
                            );
                        } else {
                            single_line_insert_str(
                                &mut modal.prompt_input,
                                &mut modal.prompt_cursor,
                                &sanitized,
                            );
                        }
                        app.editor_cursor_blink = std::time::Instant::now();
                    } else if let Some(ref mut modal) = app.worktree_modal {
                        if matches!(modal.mode, WorktreeModalMode::List) {
                            modal.query.push_str(&sanitize_single_line_paste(&text));
                            modal.selected = 0;
                        }
                    } else if let Some(ref mut modal) = app.project_modal {
                        if matches!(modal.mode, ProjectModalMode::List) {
                            modal.query.push_str(&sanitize_single_line_paste(&text));
                            modal.selected = 0;
                        }
                    } else if let Some(ref mut modal) = app.terminal_commands_modal {
                        let sanitized = sanitize_single_line_paste(&text);
                        match modal.mode {
                            TerminalCommandsModalMode::List => {
                                modal.query.push_str(&sanitized);
                                modal.selected = 0;
                                modal.error = None;
                                modal.status = None;
                            }
                            TerminalCommandsModalMode::Form {
                                ref mut command,
                                ref mut command_cursor,
                                ref mut alias,
                                ref mut alias_cursor,
                                focus_alias,
                                ..
                            } => {
                                if focus_alias {
                                    single_line_insert_str(alias, alias_cursor, &sanitized);
                                } else {
                                    single_line_insert_str(command, command_cursor, &sanitized);
                                }
                                modal.error = None;
                            }
                            TerminalCommandsModalMode::ConfirmDelete { .. } => {}
                        }
                    } else if app.editing_file.is_some() {
                        app.editor_cursor_blink = std::time::Instant::now();
                        if app.editor_prompt != EditorPrompt::None {
                            app.editor_paste_into_prompt(&text);
                        } else {
                            app.editor_paste_str(&text);
                            ensure_editor_cursor_visible(
                                &app.editor_buf,
                                app.editor_cursor,
                                &mut app.editor_scroll,
                                editor_inner_area.into(),
                                app.settings.tab_size,
                            );
                        }
                    } else if app.commit_popup {
                        app.commit_paste_str(&text);
                    } else if app.tag_modal.is_some() {
                        app.tag_modal_paste_str(&text);
                    } else if app.focus == Focus::AgentQueue && app.agent_queue_editing.is_some() {
                        app.agent_queue_paste_str(&text);
                    } else if app.focus == Focus::RemoteTerm
                        && app.remote_term_state == RemoteTermState::EnteringHost
                    {
                        let sanitized = sanitize_single_line_paste(&text);
                        single_line_insert_str(
                            &mut app.remote_custom_host,
                            &mut app.remote_custom_host_cursor,
                            sanitized.trim(),
                        );
                    } else if app.focus == Focus::Agent {
                        if let Some(ref mut pty) = agent_pty {
                            pty.write_paste(&text);
                            app.clear_agent_done_notify();
                        }
                    } else if app.focus == Focus::Term {
                        main_pty.write_paste(&text);
                    } else if app.focus == Focus::RemoteTerm
                        && let Some(ref mut pty) = remote_pty
                    {
                        pty.write_paste(&text);
                    }
                }
                Event::FocusGained => {
                    app.window_focused = true;
                    app.clear_agent_done_notify();
                    needs_redraw = true;
                }
                Event::FocusLost => {
                    app.window_focused = false;
                    needs_redraw = true;
                }
                Event::Resize(_, _) => {
                    needs_redraw = true;
                }
            }
        }
    }

    app.persist_current_folder_as_last_on_exit();
    drop(_cleanup_guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::domain::cli::CliArgs;
    use super::domain::diff::{BranchDiffFileEntry, compute_git_diff, format_diff_line, format_diff_lines};
    use super::domain::git::{
        FileStatus, commit_web_url_from_remote, commit_web_url_from_remote_with_resolver,
        compute_parent_diff_stats, compute_repo_diff_stats, format_git_time,
        get_git_history_from_repo, is_relevant_git_event, is_relevant_path,
        parse_worktree_list_porcelain, reset_to_commit_in_repo, revert_all_in_repo,
        revert_file_in_repo,
    };
    use super::domain::input::{ALT_MOD_LABEL, ShortcutBinding};
    use super::domain::markdown::{
        md_highlight_code_line, render_markdown_full, render_markdown_lines,
        render_markdown_with_headings,
    };
    use super::domain::os::{FolderOpenSpec, expand_folder_command_template};
    use super::domain::palette::{OPEN_FOLDER_PALETTE_LABEL, filtered_palette_items};
    use super::domain::settings::{
        extract_agent_executable, merge_missing_default_settings, migrate_settings_json,
        upsert_json_bool,
    };
    use super::domain::pty::{
        StandaloneBelDetector, SyncOutputBuffer, Vt100StreamState, new_vt100_parser,
        normalize_vt100_sequences, process_vt100_bytes, process_vt100_bytes_with_state,
        scroll_pty_mouse, scroll_pty_page, write_key_to_writer, write_key_to_writer_with_mode,
    };
    use super::domain::ssh::parse_ssh_config_str;
    use super::domain::style::{ListSelection, StyledLine, TextModifier, parse_color};
    use super::domain::selection::format_copied_selection_status;
    use super::ui::mapper::{
        AppCrosstermExt, FileStatusUiExt, from_crossterm_key_event,
        handle_single_line_input_key_ct, option_as_meta_panel_hint_ct, option_meta_symbol_hint_ct,
        page_nav_direction_ct, pty_scrollback_page_dir_ct,
    };
    use super::ui::pty_view::{render_pty_screen, rgb_to_xterm256};
    use super::{
        AgentLauncher, AgentPanelPosition, App, CommitLocation, DiffStats, DomainColor,
        EditorPrompt, FileEntry, Focus, PALETTE_ITEMS, PaletteAction, ParentDiffStats, Settings,
        ShortcutMatchExt, ShortcutsConfig, Theme, WorktreeEntry, WorktreeModalMode,
        WorktreeModalState, build_external_terminal_spec, build_new_instance_spec,
        build_open_file_spec, build_open_folder_spec, editor_gutter_width,
        ensure_editor_cursor_visible, files_open_button_label, files_panel_rows,
        files_summary_line, find_next_match, format_history_line, format_history_status, format_palette_item_line,
        highlight_editor_line, is_worktree_dirty, line_col_from_offset, max_vertical_scroll,
        next_char_boundary, normalize_path, offset_from_line_col, parent_summary_line,
        prev_char_boundary, resolve_commit_web_url, resolve_repo_root, resolve_repo_web_url,
        spawn_open_folder,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use git2::{IndexAddOption, Repository, Signature, Status};
    use notify::Event;
    use notify::event::{AccessKind, CreateKind, EventKind};
    use ratatui::layout::Rect;
    use ratatui::style::Color;
    use std::path::{Path, PathBuf};

    fn test_app() -> App {
        App {
            in_git_repo: true,
            files: Vec::new(),
            files_diff_stats: DiffStats::default(),
            parent_diff_stats: None,
            selected_file: 0,
            files_list_state: ListSelection::default(),
            diff_lines: Vec::new(),
            history: Vec::new(),
            selected_history: 0,
            history_list_state: ListSelection::default(),
            history_limit: 25,
            history_has_more: false,
            history_branch_only: false,
            history_branch_commit_count: 0,
            focus: Focus::Term,
            status_msg: String::new(),
            status_hint: None,
            commit_popup: false,
            commit_msg: String::new(),
            commit_cursor: 0,
            commit_selection_anchor: None,
            commit_and_push: false,
            pending_commit_push: false,
            confirm_revert: None,
            confirm_push: None,
            push_force_with_lease: false,
            confirm_history_reset: None,
            tag_modal: None,
            confirm_agent_queue_delete: None,
            pending_git_cmd: None,
            pending_worktree_delete: None,
            pending_worktree_list: None,
            pending_git_refresh: None,
            git_refresh_gen: 0,
            pending_history_load: None,
            history_load_gen: 0,
            pending_diff_load: None,
            diff_load_gen: 0,
            pending_git_commit: None,
            pending_git_revert: None,
            pending_git_reset: None,
            pending_git_tag: None,
            worktree_modal: None,
            project_modal: None,
            terminal_commands_modal: None,
            branch_diff_modal: None,
            commit_detail_modal: None,
            markdown_preview_modal: None,
            pending_worktree_cd: None,
            pending_worktree_refresh: None,
            editing_file: None,
            editor_buf: String::new(),
            editor_orig_buf: String::new(),
            editor_validation_errors: Vec::new(),
            editor_cursor: 0,
            editor_selection_anchor: None,
            editor_undo_stack: Vec::new(),
            editor_redo_stack: Vec::new(),
            editor_scroll: (0, 0),
            editor_prompt: EditorPrompt::None,
            editor_prompt_input: String::new(),
            editor_prompt_cursor: 0,
            editor_search_query: String::new(),
            editor_cursor_blink: std::time::Instant::now(),
            diff_scroll: 0,
            diff_h_scroll: 0,
            diff_wrap: false,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            history_viewport_height: 0,
            agent_queue_viewport_height: 0,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            palette_last_by_context: std::collections::HashMap::new(),
            mouse_enabled: true,
            panel_selection: None,
            panel_copy_flash: None,
            window_focused: true,
            should_quit: false,
            agent_panel_open: false,
            agent_passthrough: false,
            agent_selected_launcher: 0,
            agent_active_launcher: None,
            agent_launcher_available: Vec::new(),
            agent_launch_cwd: None,
            local_term_cwd: std::env::current_dir().ok(),
            agent_pending_launch: None,
            agent_pending_launch_cwd: None,
            agent_pending_stop: false,
            agent_error: None,
            agent_done_notify: false,
            agent_done_at: None,
            agent_turn_pending: false,
            agent_turn_started_at: None,
            agent_turn_last_output_at: None,
            agent_turn_output_updates: 0,
            agent_turn_last_seq: 0,
            agent_queue: Vec::new(),
            agent_queue_path: PathBuf::new(),
            agent_queue_selected: 0,
            agent_queue_list_state: ListSelection::default(),
            agent_queue_editing: None,
            agent_queue_input: String::new(),
            agent_queue_cursor: 0,
            agent_queue_selection_anchor: None,
            agent_queue_pending_send: None,
            terminal_maximized: super::TerminalMaximized::None,
            remote_hosts: Vec::new(),
            remote_selected_host: 0,
            remote_custom_host: String::new(),
            remote_custom_host_cursor: 0,
            remote_term_state: super::RemoteTermState::Selecting,
            remote_pending_connect: None,
            remote_pending_local: false,
            remote_pending_disconnect: false,
            remote_error: None,
            terminal_pending_command: None,
            settings: Settings::default(),
            settings_path: PathBuf::new(),
            global_settings_path: PathBuf::new(),
        }
    }

    #[test]
    fn filters_noisy_and_accepts_relevant_paths() {
        assert!(is_relevant_path(Path::new("src/main.rs")));
        assert!(is_relevant_path(Path::new(".git/index")));
        assert!(is_relevant_path(Path::new(".git/HEAD")));
        assert!(is_relevant_path(Path::new(".git/refs/heads/main")));

        assert!(!is_relevant_path(Path::new(".git/index.lock")));
        assert!(!is_relevant_path(Path::new(".git/objects/ab/cdef")));
        assert!(!is_relevant_path(Path::new("target/debug/micro-ide")));
        assert!(!is_relevant_path(Path::new("node_modules/pkg/index.js")));
        assert!(!is_relevant_path(Path::new(".DS_Store")));
    }

    #[test]
    fn palette_filtering_matches_case_insensitively() {
        assert_eq!(filtered_palette_items("").len(), PALETTE_ITEMS.len());
        let git_matches = filtered_palette_items("push");
        assert_eq!(git_matches.len(), 1);
        assert_eq!(git_matches[0].label, "Git: Push");
        assert!(filtered_palette_items("nonexistent").is_empty());
    }

    #[test]
    fn parses_named_and_hex_colors() {
        assert_eq!(parse_color("yellow").unwrap(), DomainColor::Yellow);
        assert_eq!(parse_color("DarkGray").unwrap(), DomainColor::DarkGray);
        assert_eq!(parse_color("#ff8800").unwrap(), DomainColor::Rgb(255, 136, 0));
        assert_eq!(parse_color("42").unwrap(), DomainColor::Indexed(42));
        assert!(parse_color("notacolor").is_err());
    }

    #[test]
    fn parses_theme_json_and_preserves_terminal_defaults() {
        let json = r##"{
            "accent_color": "#00d7ff",
            "divider_color": "blue"
        }"##;
        let t = Theme::from_json_str(json).unwrap();
        assert_eq!(t.bg_color, DomainColor::Reset);
        assert_eq!(t.fg_color, DomainColor::Reset);
        assert_eq!(t.accent_color, DomainColor::Rgb(0, 215, 255));
        assert_eq!(t.divider_color, DomainColor::Blue);
        assert_eq!(t.palette_color, DomainColor::Cyan);

        let full_json = r##"{
            "bg_color": "#1e1e2e",
            "fg_color": "#cdd6f4"
        }"##;
        let ft = Theme::from_json_str(full_json).unwrap();
        assert_eq!(ft.bg_color, DomainColor::Rgb(30, 30, 46));
        assert_eq!(ft.fg_color, DomainColor::Rgb(205, 214, 244));
    }

    #[test]
    fn parses_settings_json_and_clamps_percentages() {
        let json = r#"{
            "theme": "themes/dark.json",
            "top_height_percent": 95,
            "sidebar_width_percent": 10
        }"#;
        let s = Settings::from_json_str(json).unwrap();
        assert_eq!(s.theme_path.as_deref(), Some("themes/dark.json"));
        assert_eq!(s.theme, Theme::default());
        assert_eq!(s.top_height_percent, 80);
        assert_eq!(s.sidebar_width_percent, 20);
        assert_eq!(s.tab_size, 2);
        assert!(s.insert_spaces);

        let tab_json = r#"{ "tab_size": 4, "insert_spaces": false }"#;
        let ts = Settings::from_json_str(tab_json).unwrap();
        assert_eq!(ts.theme_path, None);
        assert_eq!(ts.tab_size, 4);
        assert!(!ts.insert_spaces);
    }

    #[test]
    fn loads_theme_file_and_falls_back_on_missing_or_invalid() {
        let dir = std::env::temp_dir().join(format!("micro-ide-theme-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let settings_path = dir.join("settings.json");
        let theme_path = dir.join("my-theme.json");
        std::fs::write(
            &theme_path,
            r##"{ "bg_color": "#11111b", "accent_color": "#f38ba8" }"##,
        )
        .unwrap();
        std::fs::write(&settings_path, r#"{ "theme": "my-theme.json" }"#).unwrap();

        let (loaded, warn) = Settings::load_from_file(&settings_path).unwrap();
        assert!(warn.is_none());
        assert_eq!(loaded.theme.bg_color, DomainColor::Rgb(17, 17, 27));
        assert_eq!(loaded.theme.fg_color, DomainColor::Reset);
        assert_eq!(loaded.theme.accent_color, DomainColor::Rgb(243, 139, 168));

        // Missing theme falls back to defaults with warning
        std::fs::write(&settings_path, r#"{ "theme": "missing.json" }"#).unwrap();
        let (fallback, warn) = Settings::load_from_file(&settings_path).unwrap();
        assert!(warn.is_some());
        assert_eq!(fallback.theme, Theme::default());

        // Invalid theme falls back to defaults with warning
        std::fs::write(&theme_path, r#"{ "accent_color": "notacolor" }"#).unwrap();
        std::fs::write(&settings_path, r#"{ "theme": "my-theme.json" }"#).unwrap();
        let (fallback2, warn2) = Settings::load_from_file(&settings_path).unwrap();
        assert!(warn2.is_some());
        assert_eq!(fallback2.theme, Theme::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn editor_cursor_line_col_and_utf8_boundaries() {
        let buf = "hola\nmundo 🌍\n\tfin";
        assert_eq!(line_col_from_offset(buf, 0, 4), (0, 0));
        assert_eq!(line_col_from_offset(buf, 4, 4), (0, 4));
        assert_eq!(line_col_from_offset(buf, 5, 4), (1, 0));
        // "mundo " is 6 bytes, 🌍 is 4 bytes
        assert_eq!(line_col_from_offset(buf, 11, 4), (1, 6));
        assert_eq!(line_col_from_offset(buf, 15, 4), (1, 7));
        // "\t" on line 2 expands to tab_size (4) visual columns
        assert_eq!(line_col_from_offset(buf, 17, 4), (2, 4));

        assert_eq!(offset_from_line_col(buf, 0, 2, 4), 2);
        assert_eq!(offset_from_line_col(buf, 1, 99, 4), 15);
        assert_eq!(offset_from_line_col(buf, 2, 2, 4), 16);
        assert_eq!(offset_from_line_col(buf, 2, 4, 4), 17);
        assert_eq!(offset_from_line_col(buf, 99, 99, 4), buf.len());

        assert_eq!(prev_char_boundary(buf, 15), 11);
        assert_eq!(next_char_boundary(buf, 11), 15);
    }

    #[test]
    fn editor_scroll_keeps_cursor_in_viewport() {
        let buf = "0\n1\n2\n3\n4\n5";
        let viewport = Rect::new(0, 0, 10, 3);
        let mut scroll = (0, 0);
        let cursor_line5 = offset_from_line_col(buf, 5, 0, 4);
        ensure_editor_cursor_visible(buf, cursor_line5, &mut scroll, viewport.into(), 4);
        assert_eq!(scroll, (3, 0));

        let cursor_line1 = offset_from_line_col(buf, 1, 0, 4);
        ensure_editor_cursor_visible(buf, cursor_line1, &mut scroll, viewport.into(), 4);
        assert_eq!(scroll, (1, 0));
    }

    #[test]
    fn settings_default_json_parses_cleanly_and_rejects_invalid_inputs() {
        let parsed = Settings::from_json_str(Settings::default_json()).unwrap();
        let defaults = Settings::default();
        assert_eq!(parsed.theme_path.as_deref(), Some("themes/default.json"));
        assert_eq!(parsed.theme, defaults.theme);

        let parsed_theme = Theme::from_json_str(Theme::default_json()).unwrap();
        assert_eq!(parsed_theme, Theme::default());
        assert_eq!(parsed.top_height_percent, defaults.top_height_percent);
        assert_eq!(parsed.sidebar_width_percent, defaults.sidebar_width_percent);
        assert_eq!(parsed.files_height_percent, defaults.files_height_percent);
        assert_eq!(
            parsed.status_left_width_percent,
            defaults.status_left_width_percent
        );
        assert_eq!(parsed.editor_width_percent, defaults.editor_width_percent);
        assert_eq!(parsed.editor_height_percent, defaults.editor_height_percent);
        assert_eq!(parsed.commit_width_percent, defaults.commit_width_percent);
        assert_eq!(parsed.commit_height_percent, defaults.commit_height_percent);
        assert_eq!(parsed.palette_width_percent, defaults.palette_width_percent);
        assert_eq!(
            parsed.palette_height_percent,
            defaults.palette_height_percent
        );
        assert_eq!(parsed.agent_panel_open, defaults.agent_panel_open);
        assert!(parsed.agent_panel_open);
        assert_eq!(
            parsed.agent_panel_width_percent,
            defaults.agent_panel_width_percent
        );
        assert_eq!(parsed.agent_panel_position, defaults.agent_panel_position);
        assert_eq!(parsed.agent_launchers, defaults.agent_launchers);
        assert_eq!(parsed.open_folder_command, defaults.open_folder_command);
        assert_eq!(parsed.open_folder_command, None);
        assert_eq!(parsed.tab_size, defaults.tab_size);
        assert_eq!(parsed.insert_spaces, defaults.insert_spaces);
        assert_eq!(
            parsed.diff_ignore_whitespace,
            defaults.diff_ignore_whitespace
        );
        assert_eq!(parsed.diff_context_lines, defaults.diff_context_lines);
        assert_eq!(parsed.auto_copy_selection, defaults.auto_copy_selection);
        assert!(defaults.auto_copy_selection);

        let clamped = Settings::from_json_str(r#"{ "tab_size": 0 }"#).unwrap();
        assert_eq!(clamped.tab_size, 1);
        let clamped_max = Settings::from_json_str(r#"{ "tab_size": 99 }"#).unwrap();
        assert_eq!(clamped_max.tab_size, 16);

        let diff_opts = Settings::from_json_str(
            r#"{ "diff_ignore_whitespace": false, "diff_context_lines": 250, "auto_copy_selection": false }"#,
        )
        .unwrap();
        assert!(!diff_opts.diff_ignore_whitespace);
        assert_eq!(diff_opts.diff_context_lines, 100);
        assert!(!diff_opts.auto_copy_selection);

        assert!(Settings::from_json_str("[]").is_err());
        assert!(Settings::from_json_str(r#"{ "insert_spaces": "yes" }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "tab_size": "two" }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "diff_ignore_whitespace": 1 }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "diff_context_lines": -1 }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "auto_copy_selection": "yes" }"#).is_err());
        assert!(Settings::from_json_str(r#"{ broken }"#).is_err());
    }

    #[test]
    fn git_watcher_ignores_access_events() {
        let access_event = Event {
            kind: EventKind::Access(AccessKind::Any),
            paths: vec![PathBuf::from("src/main.rs")],
            attrs: Default::default(),
        };
        assert!(!is_relevant_git_event(&access_event));

        let create_relevant = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![PathBuf::from("src/main.rs")],
            attrs: Default::default(),
        };
        assert!(is_relevant_git_event(&create_relevant));

        let create_noisy = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![PathBuf::from("target/debug/micro-ide")],
            attrs: Default::default(),
        };
        assert!(!is_relevant_git_event(&create_noisy));
    }

    #[test]
    fn git_watcher_handles_linked_worktree_git_paths() {
        assert!(is_relevant_path(Path::new(
            "/repo/.git/worktrees/feat/HEAD"
        )));
        assert!(is_relevant_path(Path::new(
            "/repo/.git/worktrees/feat/index"
        )));
        assert!(is_relevant_path(Path::new(
            "/repo/.git/worktrees/feat/refs/heads/feat"
        )));
        assert!(is_relevant_path(Path::new("/repo/.git/packed-refs")));
        assert!(!is_relevant_path(Path::new(
            "/repo/.git/worktrees/feat/logs/HEAD"
        )));
        assert!(!is_relevant_path(Path::new("/repo/.git/objects/ab/cdef")));
    }

    #[test]
    fn app_focus_cycles_editor_normalizes_crlf_and_palette_actions_work() {
        let mut app = test_app();
        assert!(app.focus == Focus::Term);
        app.focus_next();
        assert!(app.focus == Focus::RemoteTerm);
        app.focus_next();
        assert!(app.focus == Focus::Files);
        app.focus_next();
        assert!(app.focus == Focus::History);
        app.focus_next();
        assert!(app.focus == Focus::Diff);
        app.focus_next();
        assert!(app.focus == Focus::Term);
        app.focus_prev();
        assert!(app.focus == Focus::Diff);
        app.focus_prev();
        assert!(app.focus == Focus::History);

        app.editor_cursor = 5;
        app.editor_scroll = (3, 4);
        app.open_editor("a.txt".into(), "line1\r\nline2\r\n".into());
        assert_eq!(app.editing_file.as_deref(), Some("a.txt"));
        assert_eq!(app.editor_buf, "line1\nline2\n");
        assert_eq!(app.editor_cursor, 0);
        assert_eq!(app.editor_scroll, (0, 0));

        app.execute_palette_action(PaletteAction::EditSelected);
        assert_eq!(app.status_msg, "No modified file selected");
        app.execute_palette_action(PaletteAction::CommitAll);
        assert!(app.commit_popup);
        app.execute_palette_action(PaletteAction::Quit);
        assert!(app.should_quit);
    }

    #[test]
    fn open_selected_file_refuses_directories() {
        let mut app = test_app();
        app.files = vec![
            FileEntry {
                path: "target/".into(),
                status: FileStatus::New,
                stats: DiffStats::default(),
            },
            FileEntry {
                path: "src".into(),
                status: FileStatus::Modified,
                stats: DiffStats::default(),
            },
        ];

        app.selected_file = 0;
        app.open_selected_file();
        assert!(app.editing_file.is_none());
        assert_eq!(app.status_msg, "Cannot edit directory: target/");

        app.selected_file = 1;
        app.open_selected_file();
        assert!(app.editing_file.is_none());
        assert_eq!(app.status_msg, "Cannot edit directory: src");
    }

    #[test]
    fn select_file_updates_selection_and_resets_diff_scroll() {
        let mut app = test_app();
        app.files = vec![
            FileEntry {
                path: "src/main.rs".into(),
                status: FileStatus::Modified,
                stats: DiffStats::default(),
            },
            FileEntry {
                path: "README.md".into(),
                status: FileStatus::Modified,
                stats: DiffStats::default(),
            },
        ];
        app.diff_scroll = 12;

        app.select_file(1);
        assert_eq!(app.selected_file, 1);
        assert_eq!(app.diff_scroll, 0);

        app.diff_scroll = 5;
        app.select_file(1);
        assert_eq!(app.diff_scroll, 5);

        app.select_file(99);
        assert_eq!(app.selected_file, 1);
    }

    #[test]
    fn parses_agent_panel_settings_and_launchers() {
        let json = r#"{
            "agent_panel_width_percent": 40,
            "agent_panel_position": "left",
            "agent_launchers": [
                { "name": "Claude", "command": "claude --continue" },
                { "name": "Antigravity", "command": "agy", "active": false, "auto_resume": false, "width_percent": 55 },
                { "name": "Wide", "command": "wide", "width_percent": 99 },
                { "name": "NullWidth", "command": "nw", "width_percent": null }
            ]
        }"#;
        let s = Settings::from_json_str(json).unwrap();
        assert_eq!(s.agent_panel_width_percent, 40);
        assert_eq!(s.agent_panel_position, AgentPanelPosition::Left);
        assert_eq!(
            s.agent_launchers,
            vec![
                AgentLauncher {
                    name: "Claude".into(),
                    command: "claude --continue".into(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "Antigravity".into(),
                    command: "agy".into(),
                    active: false,
                    auto_resume: false,
                    width_percent: Some(55),
                },
                AgentLauncher {
                    name: "Wide".into(),
                    command: "wide".into(),
                    active: true,
                    auto_resume: true,
                    width_percent: Some(80),
                },
                AgentLauncher {
                    name: "NullWidth".into(),
                    command: "nw".into(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
            ]
        );
        assert_eq!(s.active_agent_launchers().len(), 3);
        assert_eq!(s.active_agent_launchers()[0].0, 0);

        assert!(Settings::from_json_str(r#"{ "agent_panel_position": "top" }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "agent_launchers": "claude" }"#).is_err());
        assert!(
            Settings::from_json_str(r#"{ "agent_launchers": [{ "name": "OnlyName" }] }"#).is_err()
        );
        assert!(
            Settings::from_json_str(
                r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "active": "yes" }] }"#
            )
            .is_err()
        );
        assert!(
            Settings::from_json_str(
                r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "auto_resume": "yes" }] }"#
            )
            .is_err()
        );
        assert!(
            Settings::from_json_str(
                r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "width_percent": "wide" }] }"#
            )
            .is_err()
        );
        assert!(Settings::from_json_str(r#"{ "agent_panel_open": "yes" }"#).is_err());

        let updated =
            upsert_json_bool(Settings::default_json(), "agent_panel_open", false).unwrap();
        assert!(!Settings::from_json_str(&updated).unwrap().agent_panel_open);

        let added =
            upsert_json_bool(r#"{ "tab_size": 4 }"#, "agent_panel_open", false).unwrap();
        let parsed_added = Settings::from_json_str(&added).unwrap();
        assert_eq!(parsed_added.tab_size, 4);
        assert!(!parsed_added.agent_panel_open);
    }

    #[test]
    fn agent_panel_toggles_focus_cycles_and_position_switches() {
        let mut app = test_app();
        assert!(!app.agent_panel_open);
        assert_eq!(app.settings.agent_panel_position, AgentPanelPosition::Right);

        app.execute_palette_action(PaletteAction::ToggleAgentPanel);
        assert!(app.agent_panel_open);
        assert!(app.focus == Focus::Agent);

        app.focus_next();
        assert!(app.focus == Focus::AgentQueue);
        app.focus_next();
        assert!(app.focus == Focus::Files);
        app.focus_prev();
        assert!(app.focus == Focus::AgentQueue);
        app.focus_prev();
        assert!(app.focus == Focus::Agent);
        app.focus_prev();
        assert!(app.focus == Focus::RemoteTerm);
        app.focus_prev();
        assert!(app.focus == Focus::Term);

        app.execute_palette_action(PaletteAction::ToggleAgentPosition);
        assert_eq!(app.settings.agent_panel_position, AgentPanelPosition::Left);

        app.execute_palette_action(PaletteAction::FocusAgent);
        assert!(app.focus == Focus::Agent);
        app.execute_palette_action(PaletteAction::ToggleAgentPanel);
        assert!(!app.agent_panel_open);
        assert!(app.focus == Focus::Files);
    }

    #[test]
    fn agent_queue_add_edit_reorder_remove_and_send() {
        let mut app = test_app();

        // Add two messages via inline input
        app.start_agent_queue_add();
        assert_eq!(app.focus, Focus::AgentQueue);
        for c in "first task".chars() {
            app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.start_agent_queue_add();
        for c in "second task".chars() {
            app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second task"]);
        assert_eq!(app.agent_queue_selected, 1);

        // Cancel add does not modify queue
        app.start_agent_queue_add();
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second task"]);

        // Edit selected item
        app.start_agent_queue_edit();
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);

        // Move up
        app.move_agent_queue_selected(true);
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        // Reorder via keyboard shortcuts (Shift+Up/Down, Opt/Alt+Up/Down, K/J)
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        // Sending without active agent keeps queue intact
        app.send_agent_queue_selected();
        assert!(app.agent_queue_pending_send.is_none());

        // Switching away from AgentQueue with empty input cancels editing
        app.start_agent_queue_add();
        assert!(app.agent_queue_editing.is_some());
        app.set_focus(Focus::Files);
        assert!(app.agent_queue_editing.is_none());

        // Switching away with non-empty input preserves the draft
        app.start_agent_queue_add();
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        app.set_focus(Focus::Files);
        assert!(app.agent_queue_editing.is_some());
        assert_eq!(app.agent_queue.len(), 2);

        // Sending with active agent dequeues, queues pending send (with submit = true), and focuses Agent
        app.agent_active_launcher = Some(0);
        app.set_focus(Focus::AgentQueue);
        app.send_agent_queue_selected();
        let pending = app.agent_queue_pending_send.take().expect("pending send");
        assert_eq!(pending.text, "second tass");
        assert!(pending.submit);
        assert_eq!(app.focus, Focus::Agent);
        assert_eq!(app.agent_queue, vec!["first task"]);

        // Inserting with active agent dequeues, queues pending send without submit, and focuses Agent
        app.set_focus(Focus::AgentQueue);
        app.insert_agent_queue_selected();
        let pending_insert = app.agent_queue_pending_send.take().expect("pending insert");
        assert_eq!(pending_insert.text, "first task");
        assert!(!pending_insert.submit);
        assert_eq!(app.focus, Focus::Agent);
        assert!(app.agent_queue.is_empty());

        // Remove and clear require confirmation
        app.agent_queue = vec!["only".into()];
        app.agent_queue_selected = 0;
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.confirm_agent_queue_delete.is_some());
        assert_eq!(app.agent_queue, vec!["only"]);
        app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
        assert!(app.confirm_agent_queue_delete.is_none());
        assert_eq!(app.agent_queue, vec!["only"]);
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        assert!(app.confirm_agent_queue_delete.is_some());
        app.execute_palette_action(PaletteAction::AgentQueueDeleteConfirm);
        assert!(app.confirm_agent_queue_delete.is_none());
        assert!(app.agent_queue.is_empty());

        app.agent_queue = vec!["a".into(), "b".into()];
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        assert!(app.confirm_agent_queue_delete.is_none());
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        assert!(matches!(
            app.confirm_agent_queue_delete,
            Some(super::AgentQueueDeleteTarget::All(2))
        ));
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        app.execute_palette_action(PaletteAction::AgentQueueClear);
        assert!(matches!(
            app.confirm_agent_queue_delete,
            Some(super::AgentQueueDeleteTarget::All(2))
        ));
        app.execute_palette_action(PaletteAction::AgentQueueDeleteConfirm);
        assert!(app.confirm_agent_queue_delete.is_none());
        assert!(app.agent_queue.is_empty());

        // Dispatching an item in the middle selects the previous item rather than advancing to the next
        app.agent_queue = (1..=7).map(|i| format!("item {i}")).collect();
        app.agent_queue_selected = 5; // item 6
        app.agent_active_launcher = Some(0);
        app.send_agent_queue_selected();
        let pending_mid = app.agent_queue_pending_send.take().expect("pending mid");
        assert_eq!(pending_mid.text, "item 6");
        assert_eq!(app.agent_queue_selected, 4); // item 5
        assert_eq!(app.agent_queue[app.agent_queue_selected], "item 5");
    }

    #[test]
    fn agent_queue_persists_per_project_and_switches_cleanly() {
        let base = std::env::temp_dir().join(format!(
            "micro-ide-queue-persist-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let proj_a = base.join("proj_a");
        let proj_b = base.join("proj_b");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();

        let mut app = test_app();
        app.agent_queue_path = super::project_agent_queue_path(&proj_a);

        // Add items including special characters & duplicates
        app.start_agent_queue_add();
        app.agent_queue_input = "fix \"quoted\" \\ path\nnext line".into();
        app.commit_agent_queue_input();

        app.start_agent_queue_add();
        app.agent_queue_input = "second item".into();
        app.commit_agent_queue_input();

        let queue_a_file = proj_a.join(".micro-ide/queue.json");
        assert!(queue_a_file.exists());
        assert_eq!(
            super::load_agent_queue_from_file(&queue_a_file),
            vec!["fix \"quoted\" \\ path\nnext line", "second item"]
        );

        // Reorder persists
        app.move_agent_queue_selected(true);
        assert_eq!(
            super::load_agent_queue_from_file(&queue_a_file),
            vec!["second item", "fix \"quoted\" \\ path\nnext line"]
        );

        // Switch to proj_b (starts empty, does not create queue.json until items are added)
        app.switch_agent_queue_project(&proj_b);
        assert!(app.agent_queue.is_empty());
        assert!(!proj_b.join(".micro-ide/queue.json").exists());

        app.start_agent_queue_add();
        app.agent_queue_input = "project b task".into();
        app.commit_agent_queue_input();
        assert!(proj_b.join(".micro-ide/queue.json").exists());

        // Switch back to proj_a -> restores proj_a's queue
        app.switch_agent_queue_project(&proj_a);
        assert_eq!(
            app.agent_queue,
            vec!["second item", "fix \"quoted\" \\ path\nnext line"]
        );

        // Clearing removes the queue file
        app.clear_agent_queue();
        assert!(!queue_a_file.exists());

        // Invalid JSON falls back to empty cleanly
        std::fs::write(&queue_a_file, "not json").unwrap();
        assert!(super::load_agent_queue_from_file(&queue_a_file).is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agent_queue_word_navigation() {
        let mut app = test_app();
        app.start_agent_queue_add();
        app.agent_queue_input = "fix src/main.rs now".to_string();
        app.agent_queue_cursor = app.agent_queue_input.len();

        // Alt+Left moves backward by word
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 16); // "now"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 13); // "rs"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 8); // "main"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 4); // "src"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 0); // "fix"

        // Alt+Right / Ctrl+Right / Alt+f moves forward by word
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 3); // after "fix"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 7); // after "src"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 12); // after "main"

        // Ctrl+E / End / Super+Right go to end; Ctrl+A / Home / Super+Left go to start
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 0);
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::SUPER));
        assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::SUPER));
        assert_eq!(app.agent_queue_cursor, 0);

        // Word and line deletions (Alt+d, Ctrl+w, Ctrl+k, Ctrl+u)
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_input, " src/main.rs now");
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, " src/main.rs ");
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, " src");
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, "");
    }

    #[test]
    fn wrapped_line_count_accounts_for_newlines_and_wrapping() {
        assert_eq!(super::wrapped_line_count("short", 20), 1);
        assert_eq!(super::wrapped_line_count("1234567890", 4), 3);
        assert_eq!(super::wrapped_line_count("line1\n\nline3", 10), 3);
    }

    #[cfg(not(windows))]
    #[test]
    fn nonexistent_agent_command_reports_failure_and_output() {
        let mut pty = super::PtySession::spawn(Some("micro_ide_nonexistent_cmd_99999"), (24, 80))
            .expect("shell should spawn");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let status = loop {
            if let Some(st) = pty.try_wait_exit() {
                break st;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for nonexistent command to exit; output: {:?}",
                pty.collect_output_summary()
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };

        assert!(!status.success());
        assert_ne!(status.exit_code(), 0);
        let output_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut output = pty.collect_output_summary();
        while !output.contains("micro_ide_nonexistent_cmd_99999")
            && std::time::Instant::now() < output_deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
            output = pty.collect_output_summary();
        }
        assert!(
            output.contains("micro_ide_nonexistent_cmd_99999"),
            "expected command name in PTY error output, got: {output:?}"
        );
    }

    #[test]
    fn merge_missing_default_settings_adds_new_keys_and_preserves_existing() {
        let old = r#"{
  "theme": "themes/custom.json",
  "tab_size": 4
}
"#;
        let merged = merge_missing_default_settings(old, Settings::default_json())
            .expect("missing keys should be added");
        let parsed = Settings::from_json_str(&merged).expect("merged JSON should be valid");
        assert_eq!(parsed.theme_path.as_deref(), Some("themes/custom.json"));
        assert_eq!(parsed.tab_size, 4);
        assert_eq!(parsed.agent_launchers, Settings::default().agent_launchers);
        assert!(merge_missing_default_settings(&merged, Settings::default_json()).is_none());
    }

    #[test]
    fn cycle_index_wraps_around_in_both_directions() {
        assert_eq!(super::cycle_index(0, 0, true), 0);
        assert_eq!(super::cycle_index(0, 0, false), 0);
        assert_eq!(super::cycle_index(0, 1, true), 0);
        assert_eq!(super::cycle_index(0, 1, false), 0);
        assert_eq!(super::cycle_index(0, 3, true), 1);
        assert_eq!(super::cycle_index(2, 3, true), 0);
        assert_eq!(super::cycle_index(0, 3, false), 2);
        assert_eq!(super::cycle_index(2, 3, false), 1);
    }

    #[test]
    fn page_index_clamps_without_wrapping() {
        assert_eq!(super::page_index(0, 0, 10, true), 0);
        assert_eq!(super::page_index(0, 0, 10, false), 0);
        assert_eq!(super::page_index(0, 25, 10, true), 10);
        assert_eq!(super::page_index(20, 25, 10, true), 24);
        assert_eq!(super::page_index(24, 25, 10, false), 14);
        assert_eq!(super::page_index(5, 25, 10, false), 0);
        assert_eq!(super::page_index(0, 5, 0, true), 1);
    }

    #[test]
    fn page_nav_direction_supports_standard_and_macos_keys() {
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), true),
            Some(super::PageDir::Up)
        );
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), true),
            Some(super::PageDir::Down)
        );
        // macOS Terminal.app Shift+Fn+Up/Down sends Shift+PageUp/PageDown
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT), false),
            Some(super::PageDir::Up)
        );
        assert_eq!(
            page_nav_direction_ct(
                &KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT),
                false
            ),
            Some(super::PageDir::Down)
        );
        // macOS Opt+Up/Down (Alt+Up/Down)
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), true),
            Some(super::PageDir::Up)
        );
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), true),
            Some(super::PageDir::Down)
        );
        // Disabled where Alt+Up/Down is used for reordering (AgentQueue, TerminalCommands)
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), false),
            None
        );
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), false),
            None
        );
        // Ctrl+PageUp/Down ignored
        assert_eq!(
            page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL), true),
            None
        );
    }

    #[test]
    fn pty_scrollback_page_dir_matches_shift_and_alt_page_keys_only() {
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT)),
            Some(super::PageDir::Up)
        );
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT)),
            Some(super::PageDir::Down)
        );
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::ALT)),
            Some(super::PageDir::Up)
        );
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::ALT)),
            Some(super::PageDir::Down)
        );
        // Plain PageUp/PageDown pass straight to the PTY app
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
            None
        );
        assert_eq!(
            pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
            None
        );
    }

    #[test]
    fn scroll_pty_page_adjusts_normal_scrollback_and_skips_alt_screen() {
        let parser =
            std::sync::Arc::new(std::sync::Mutex::new(new_vt100_parser(4, 20, 100)));
        {
            let mut p = parser.lock().unwrap();
            for i in 0..20 {
                p.process(format!("line {i}\r\n").as_bytes());
            }
        }
        assert!(scroll_pty_page(&parser, true, 5));
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 5);
        assert!(scroll_pty_page(&parser, false, 3));
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 2);
        assert!(scroll_pty_page(&parser, false, 10));
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);

        // Alternate screen should NOT be intercepted so pagers/editors handle it
        parser.lock().unwrap().process(b"\x1b[?1049h");
        assert!(!scroll_pty_page(&parser, true, 5));
    }

    #[test]
    fn csi_3j_clears_pty_scrollback() {
        let parser =
            std::sync::Arc::new(std::sync::Mutex::new(new_vt100_parser(4, 20, 100)));
        {
            let mut p = parser.lock().unwrap();
            for i in 0..20 {
                process_vt100_bytes(&mut p, format!("line {i}\r\n").as_bytes());
            }
        }
        assert!(scroll_pty_page(&parser, true, 5));
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 5);

        {
            let mut p = parser.lock().unwrap();
            process_vt100_bytes(&mut p, b"\x1b[2J\x1b[3J\x1b[H");
        }
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);
        // After CSI 3 J, scrollback is empty so scrolling up stays at 0.
        assert!(scroll_pty_page(&parser, true, 5));
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);
    }

    #[test]
    fn agent_queue_supports_page_up_and_page_down_without_breaking_alt_reorder() {
        let mut app = test_app();
        app.agent_queue = (0..15).map(|i| format!("item {i}")).collect();
        app.agent_queue_viewport_height = 5;
        app.agent_queue_selected = 0;

        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(app.agent_queue_selected, 5);
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue_selected, 10);
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.agent_queue_selected, 5);

        // Alt+Up still reorders instead of paging
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_selected, 4);
        assert_eq!(app.agent_queue[4], "item 5");
    }

    #[test]
    fn file_status_maps_git2_flags_to_badges_and_colors() {
        let theme = Theme::default();

        assert_eq!(FileStatus::from_git2(Status::WT_NEW), FileStatus::New);
        assert_eq!(FileStatus::from_git2(Status::INDEX_NEW), FileStatus::New);
        assert_eq!(FileStatus::New.badge(), "A");
        assert_eq!(FileStatus::New.color(&theme), theme.diff_add_color.into());

        assert_eq!(
            FileStatus::from_git2(Status::WT_MODIFIED),
            FileStatus::Modified
        );
        assert_eq!(
            FileStatus::from_git2(Status::INDEX_MODIFIED),
            FileStatus::Modified
        );
        assert_eq!(FileStatus::Modified.badge(), "M");
        assert_eq!(FileStatus::Modified.color(&theme), theme.accent_color.into());

        assert_eq!(
            FileStatus::from_git2(Status::WT_DELETED),
            FileStatus::Deleted
        );
        assert_eq!(
            FileStatus::from_git2(Status::INDEX_DELETED),
            FileStatus::Deleted
        );
        assert_eq!(FileStatus::Deleted.badge(), "D");
        assert_eq!(FileStatus::Deleted.color(&theme), theme.diff_del_color.into());

        assert_eq!(
            FileStatus::from_git2(Status::INDEX_DELETED | Status::WT_NEW),
            FileStatus::New
        );
    }

    #[test]
    fn editor_gutter_width_scales_with_line_count() {
        assert_eq!(editor_gutter_width(1), 3);
        assert_eq!(editor_gutter_width(9), 3);
        assert_eq!(editor_gutter_width(10), 4);
        assert_eq!(editor_gutter_width(999), 5);
    }

    #[test]
    fn editor_goto_line_and_search_next_work_with_wrap_around() {
        let mut app = test_app();
        app.open_editor(
            "test.rs".into(),
            "alpha\nbeta Alpha\ngamma\nALPHA delta".into(),
        );
        let viewport = Rect::new(0, 0, 40, 2);

        app.editor_goto_line(3, viewport.into());
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (2, 0)
        );
        app.editor_goto_line(99, viewport.into());
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (3, 0)
        );

        app.editor_cursor = 0;
        app.editor_search_query = "alpha".into();
        assert!(app.editor_find_next(false, viewport.into()));
        assert_eq!(app.editor_cursor, 0);

        assert!(app.editor_find_next(true, viewport.into()));
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (1, 5)
        );

        assert!(app.editor_find_next(true, viewport.into()));
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (3, 0)
        );

        assert!(app.editor_find_next(true, viewport.into()));
        assert_eq!(app.editor_cursor, 0);

        assert_eq!(find_next_match("hello", "missing", 0), None);
        let line = highlight_editor_line("\talpha", "alpha", 4, &Theme::default());
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].content.as_ref(), "    ");
        assert_eq!(line.spans[1].content.as_ref(), "alpha");
    }

    #[test]
    fn parses_open_folder_command_settings() {
        let null_cfg = Settings::from_json_str(r#"{ "open_folder_command": null }"#).unwrap();
        assert_eq!(null_cfg.open_folder_command, None);

        let empty_cfg = Settings::from_json_str(r#"{ "open_folder_command": "   " }"#).unwrap();
        assert_eq!(empty_cfg.open_folder_command, None);

        let vscode_cfg = Settings::from_json_str(r#"{ "open_folder_command": "code ." }"#).unwrap();
        assert_eq!(vscode_cfg.open_folder_command.as_deref(), Some("code ."));

        let escaped_cfg = Settings::from_json_str(
            r#"{ "open_folder_command": "open -a \"Visual Studio Code\" ." }"#,
        )
        .unwrap();
        assert_eq!(
            escaped_cfg.open_folder_command.as_deref(),
            Some("open -a \"Visual Studio Code\" .")
        );

        assert!(Settings::from_json_str(r#"{ "open_folder_command": 42 }"#).is_err());
    }

    #[test]
    fn builds_default_and_custom_open_folder_specs() {
        let root = Path::new("/tmp/my repo/");
        let default_spec = build_open_folder_spec(None, root);
        assert_eq!(default_spec.cwd, normalize_path(root));
        #[cfg(target_os = "macos")]
        assert_eq!(default_spec.program, "open");
        #[cfg(windows)]
        assert_eq!(default_spec.program, "explorer");
        #[cfg(not(any(target_os = "macos", windows)))]
        assert_eq!(default_spec.program, "xdg-open");
        assert_eq!(
            default_spec.args,
            vec![normalize_path(root).to_string_lossy().to_string()]
        );

        let custom_spec = build_open_folder_spec(Some("code ."), root);
        assert_eq!(custom_spec.cwd, normalize_path(root));
        #[cfg(windows)]
        assert_eq!(custom_spec.args, vec!["/C", "code ."]);
        #[cfg(not(windows))]
        assert_eq!(custom_spec.args, vec!["-lc", "code ."]);

        let expanded_unquoted =
            expand_folder_command_template("code {path}", Path::new("/tmp/my repo"));
        #[cfg(windows)]
        assert_eq!(expanded_unquoted, "code \"/tmp/my repo\"");
        #[cfg(not(windows))]
        assert_eq!(expanded_unquoted, "code '/tmp/my repo'");

        let expanded_quoted =
            expand_folder_command_template("code \"{path}\"", Path::new("/tmp/my repo"));
        assert_eq!(expanded_quoted, "code \"/tmp/my repo\"");

        assert_eq!(files_open_button_label(Some("code .")), "↗ Open");
        #[cfg(target_os = "macos")]
        assert_eq!(files_open_button_label(None), "↗ Finder");
        #[cfg(windows)]
        assert_eq!(files_open_button_label(None), "↗ Explorer");
        #[cfg(not(any(target_os = "macos", windows)))]
        assert_eq!(files_open_button_label(None), "↗ Open");

        let palette_matches = filtered_palette_items("open folder");
        assert_eq!(palette_matches.len(), 1);
        assert_eq!(palette_matches[0].label, OPEN_FOLDER_PALETTE_LABEL);
        assert_eq!(
            ShortcutsConfig::default()
                .palette_shortcut(palette_matches[0].action, palette_matches[0].shortcut),
            "F9"
        );

        let file_spec_default = build_open_file_spec(None, root, Path::new("src/main.rs"));
        assert_eq!(file_spec_default.cwd, normalize_path(root));
        assert!(
            file_spec_default.args[0].ends_with("src/main.rs")
                || file_spec_default.args[0].ends_with("src\\main.rs")
        );

        #[cfg(not(windows))]
        {
            let file_spec_custom =
                build_open_file_spec(Some("code ."), root, Path::new("src/main.rs"));
            assert!(
                file_spec_custom.args[1].contains("code . ")
                    && file_spec_custom.args[1].contains("src/main.rs")
            );

            let file_spec_templated =
                build_open_file_spec(Some("code {path}"), root, Path::new("src/main.rs"));
            assert!(
                file_spec_templated.args[1].starts_with("code '")
                    && file_spec_templated.args[1].contains("src/main.rs")
            );
        }

        let repo_root = resolve_repo_root();
        assert!(repo_root.is_dir());

        let bad_spec = FolderOpenSpec {
            program: "micro_ide_nonexistent_opener_99999".to_string(),
            args: vec![],
            cwd: repo_root,
        };
        assert!(spawn_open_folder(&bad_spec).is_err());
    }

    #[test]
    fn builds_new_instance_spec_for_current_platform() {
        let exe = Path::new("/usr/local/bin/micro-ide");
        let root = Path::new("/tmp/my repo/");
        let spec = build_new_instance_spec(exe, root);
        assert_eq!(spec.cwd, normalize_path(root));

        #[cfg(target_os = "macos")]
        {
            assert_eq!(spec.program, "open");
            assert_eq!(
                spec.args,
                vec![
                    "-na",
                    "Terminal",
                    "--env",
                    "MICRO_IDE_CWD=/tmp/my repo",
                    "/usr/local/bin/micro-ide",
                ]
            );
        }

        #[cfg(windows)]
        {
            assert_eq!(spec.program, "cmd.exe");
            assert_eq!(spec.args[0], "/C");
            assert_eq!(spec.args[1], "start");
        }

        #[cfg(not(any(target_os = "macos", windows)))]
        {
            assert_eq!(spec.args[0], "-lc");
            assert!(spec.args[1].contains("/usr/local/bin/micro-ide"));
        }

        let matches = filtered_palette_items("new instance");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].label, "App: New Instance");
    }

    #[test]
    fn builds_external_terminal_spec_and_palette_entry() {
        let dir = Path::new("/tmp/my repo/");
        let spec = build_external_terminal_spec(dir);
        assert_eq!(spec.cwd, normalize_path(dir));

        #[cfg(target_os = "macos")]
        {
            assert_eq!(spec.program, "open");
            assert_eq!(spec.args, vec!["-a", "Terminal", "/tmp/my repo"]);
        }

        #[cfg(windows)]
        {
            assert_eq!(spec.program, "cmd.exe");
            assert_eq!(spec.args[0], "/C");
            assert_eq!(spec.args[1], "start");
            assert_eq!(spec.args[5], "cmd.exe");
        }

        #[cfg(not(any(target_os = "macos", windows)))]
        {
            assert_eq!(spec.args[0], "-lc");
            assert!(spec.args[1].contains("/tmp/my repo"));
        }

        let matches = filtered_palette_items("open external");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].label, "Terminal: Open External");
        assert_eq!(matches[0].action, PaletteAction::OpenExternalTerminal);

        let mut app = test_app();
        app.focus = Focus::Term;
        let term_entries = app.context_palette_entries();
        assert!(
            term_entries
                .iter()
                .take(4)
                .any(|e| e.action == PaletteAction::OpenExternalTerminal)
        );
    }

    #[test]
    fn files_summary_line_formats_counts_and_styles() {
        let theme = Theme::default();

        let empty = files_summary_line(0, DiffStats::default(), &theme);
        assert_eq!(empty.to_string(), "  0 files · +0 -0");
        assert_eq!(empty.spans[0].style.fg, Some(theme.status_color.into()));
        assert_eq!(empty.spans[2].style.fg, Some(theme.muted_color.into()));
        assert_eq!(empty.spans[4].style.fg, Some(theme.muted_color.into()));

        let single_add = files_summary_line(
            1,
            DiffStats {
                insertions: 7,
                deletions: 0,
            },
            &theme,
        );
        assert_eq!(single_add.to_string(), "  1 file · +7 -0");
        assert_eq!(single_add.spans[0].style.fg, Some(theme.status_color.into()));
        assert_eq!(single_add.spans[2].style.fg, Some(theme.diff_add_color.into()));
        assert_eq!(single_add.spans[4].style.fg, Some(theme.muted_color.into()));

        let mixed = files_summary_line(
            3,
            DiffStats {
                insertions: 120,
                deletions: 45,
            },
            &theme,
        );
        assert_eq!(mixed.to_string(), "  3 files · +120 -45");
        assert_eq!(mixed.spans[0].style.fg, Some(theme.status_color.into()));
        assert_eq!(mixed.spans[2].style.fg, Some(theme.diff_add_color.into()));
        assert_eq!(mixed.spans[4].style.fg, Some(theme.diff_del_color.into()));
    }

    #[test]
    fn files_panel_rows_reserves_summary_row_when_tall_enough() {
        let (header, parent, local, body) = files_panel_rows(Rect::new(2, 4, 30, 8), false);
        assert_eq!(header, Rect::new(2, 4, 30, 1));
        assert_eq!(parent, None);
        assert_eq!(local, Some(Rect::new(2, 5, 30, 1)));
        assert_eq!(body, Rect::new(2, 6, 30, 6));

        let (header_pr, parent_pr, local_pr, body_pr) =
            files_panel_rows(Rect::new(2, 4, 30, 8), true);
        assert_eq!(header_pr, Rect::new(2, 4, 30, 1));
        assert_eq!(parent_pr, Some(Rect::new(2, 5, 30, 1)));
        assert_eq!(local_pr, Some(Rect::new(2, 6, 30, 1)));
        assert_eq!(body_pr, Rect::new(2, 7, 30, 5));

        let (header_tight, parent_tight, local_tight, body_tight) =
            files_panel_rows(Rect::new(2, 4, 30, 3), true);
        assert_eq!(header_tight, Rect::new(2, 4, 30, 1));
        assert_eq!(parent_tight, None);
        assert_eq!(local_tight, Some(Rect::new(2, 5, 30, 1)));
        assert_eq!(body_tight, Rect::new(2, 6, 30, 1));

        let (header_small, parent_small, local_small, body_small) =
            files_panel_rows(Rect::new(2, 4, 30, 2), true);
        assert_eq!(header_small, Rect::new(2, 4, 30, 1));
        assert_eq!(parent_small, None);
        assert_eq!(local_small, None);
        assert_eq!(body_small, Rect::new(2, 5, 30, 1));
    }

    #[test]
    fn parent_summary_line_formats_branch_and_stats() {
        let theme = Theme::default();

        let empty_pr = ParentDiffStats {
            base_branch: "main".into(),
            files_changed: 0,
            stats: DiffStats::default(),
        };
        let line_empty = parent_summary_line(&empty_pr, 40, &theme);
        assert_eq!(line_empty.to_string(), "  vs main (0) · +0 -0");
        assert_eq!(line_empty.spans[0].style.fg, Some(theme.status_color.into()));
        assert_eq!(line_empty.spans[2].style.fg, Some(theme.muted_color.into()));
        assert_eq!(line_empty.spans[4].style.fg, Some(theme.muted_color.into()));

        let active_pr = ParentDiffStats {
            base_branch: "main".into(),
            files_changed: 7,
            stats: DiffStats {
                insertions: 1299,
                deletions: 445,
            },
        };
        let line_active = parent_summary_line(&active_pr, 40, &theme);
        assert_eq!(line_active.to_string(), "  vs main (7) · +1299 -445");
        assert_eq!(line_active.spans[0].style.fg, Some(theme.status_color.into()));
        assert_eq!(line_active.spans[2].style.fg, Some(theme.diff_add_color.into()));
        assert_eq!(line_active.spans[4].style.fg, Some(theme.diff_del_color.into()));

        let long_branch_pr = ParentDiffStats {
            base_branch: "feature/very-long-parent-branch-name".into(),
            files_changed: 7,
            stats: DiffStats {
                insertions: 120,
                deletions: 45,
            },
        };
        let line_truncated = parent_summary_line(&long_branch_pr, 32, &theme);
        assert_eq!(
            line_truncated.to_string(),
            "  vs feature/ver… (7) · +120 -45"
        );
        assert_eq!(line_truncated.to_string().chars().count(), 32);
    }

    #[test]
    fn compute_repo_diff_stats_counts_staged_unstaged_deleted_and_untracked() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-diff-stats-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.autocrlf", false)
            .unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();

        // Unborn HEAD: staged + untracked files both count as insertions
        std::fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(dir.join("keep.txt"), "a\nb\nc\n").unwrap();
        std::fs::write(dir.join("del_wt.txt"), "d1\nd2\n").unwrap();
        std::fs::write(dir.join("del_idx.txt"), "e1\ne2\ne3\n").unwrap();
        std::fs::write(dir.join("staged_mod.txt"), "s1\ns2\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .unwrap();
            idx.write().unwrap();
        }
        std::fs::write(dir.join("untracked_pre.txt"), "u1\nu2\n").unwrap();
        std::fs::write(dir.join("ignored.txt"), "x\ny\nz\n").unwrap();
        // .gitignore (1) + keep (3) + del_wt (2) + del_idx (3) + staged_mod (2) + untracked_pre (2) = 13
        assert_eq!(
            compute_repo_diff_stats(&repo),
            DiffStats {
                insertions: 13,
                deletions: 0,
            }
        );

        // Commit base files (removing untracked_pre first so working tree becomes clean)
        std::fs::remove_file(dir.join("untracked_pre.txt")).unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .unwrap();
            idx.write().unwrap();
            let tree_id = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
                .unwrap();
        }

        // Clean working tree (ignored.txt still exists and must not be counted)
        assert_eq!(
            compute_repo_diff_stats(&repo),
            DiffStats {
                insertions: 0,
                deletions: 0,
            }
        );

        // 1. Unstaged modification: keep.txt ("a\nb\nc\n" -> "a\nB\nc\nd\n") => +2 -1
        std::fs::write(dir.join("keep.txt"), "a\nB\nc\nd\n").unwrap();

        // 2. Staged modification: staged_mod.txt ("s1\ns2\n" -> "S1\ns2\ns3\n") => +2 -1
        std::fs::write(dir.join("staged_mod.txt"), "S1\ns2\ns3\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("staged_mod.txt")).unwrap();
            idx.write().unwrap();
        }

        // 3. Unstaged deletion: del_wt.txt (2 lines) => +0 -2
        std::fs::remove_file(dir.join("del_wt.txt")).unwrap();

        // 4. Staged deletion: del_idx.txt (3 lines) => +0 -3
        std::fs::remove_file(dir.join("del_idx.txt")).unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.remove_path(Path::new("del_idx.txt")).unwrap();
            idx.write().unwrap();
        }

        // 5. Staged new file then edited further in workdir: staged_new.txt (3 lines total) => +3 -0
        std::fs::write(dir.join("staged_new.txt"), "n1\nn2\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("staged_new.txt")).unwrap();
            idx.write().unwrap();
        }
        std::fs::write(dir.join("staged_new.txt"), "n1\nn2\nn3\n").unwrap();

        // Also edit staged_mod.txt again in workdir ("s1\ns2\n" -> "S1\ns2\ns3\ns4\n") => +3 -1 net vs HEAD
        std::fs::write(dir.join("staged_mod.txt"), "S1\ns2\ns3\ns4\n").unwrap();

        // 6. Untracked file inside a nested untracked directory (3 lines) => +3 -0
        std::fs::create_dir_all(dir.join("nested/sub")).unwrap();
        std::fs::write(dir.join("nested/sub/new.txt"), "x1\nx2\nx3\n").unwrap();

        // 7. Binary untracked file => +0 -0
        std::fs::write(dir.join("blob.bin"), [0u8, 1, 2, 255, 0, 42]).unwrap();

        // Totals: insertions = 2 (keep) + 3 (staged_mod) + 3 (staged_new) + 3 (nested) = 11
        //         deletions  = 1 (keep) + 1 (staged_mod) + 2 (del_wt) + 3 (del_idx) = 7
        assert_eq!(
            compute_repo_diff_stats(&repo),
            DiffStats {
                insertions: 11,
                deletions: 7,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compute_git_diff_includes_staged_unstaged_and_untracked() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-git-diff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.autocrlf", false)
            .unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();
        std::fs::write(dir.join("file.txt"), "line1\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .unwrap();
            idx.write().unwrap();
            let tree_id = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
                .unwrap();
        }

        let settings = Settings::default();
        let line_text = |lines: &[StyledLine]| -> String {
            lines
                .iter()
                .map(StyledLine::plain_text)
                .collect::<Vec<_>>()
                .join("\n")
        };

        // Unstaged modification
        std::fs::write(dir.join("file.txt"), "line1\nunstaged\n").unwrap();
        let unstaged = line_text(&compute_git_diff(&repo, &settings, Some("file.txt")));
        assert!(unstaged.contains("+unstaged"), "got: {unstaged}");

        // Staged modification (index == workdir, HEAD != index)
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("file.txt")).unwrap();
            idx.write().unwrap();
        }
        let staged = line_text(&compute_git_diff(&repo, &settings, Some("file.txt")));
        assert!(staged.contains("+unstaged"), "got: {staged}");

        // Untracked file
        std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
        let untracked = line_text(&compute_git_diff(&repo, &settings, Some("new.txt")));
        assert!(untracked.contains("+hello"), "got: {untracked}");

        // Untracked file inside a new (untracked) subdirectory
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        std::fs::write(dir.join("tools/export_vsr_to_onnx.py"), "print('ok')\n").unwrap();
        let nested_untracked = line_text(&compute_git_diff(
            &repo,
            &settings,
            Some("tools/export_vsr_to_onnx.py"),
        ));
        assert!(
            nested_untracked.contains("+print('ok')"),
            "got: {nested_untracked}"
        );

        // Staged new file in root
        std::fs::write(dir.join("staged_new.txt"), "staged_line\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("staged_new.txt"))
                .unwrap();
            idx.write().unwrap();
        }
        let staged_new = line_text(&compute_git_diff(
            &repo,
            &settings,
            Some("staged_new.txt"),
        ));
        assert!(
            staged_new.contains("+staged_line"),
            "staged_new got: {staged_new}"
        );

        // Uppercase untracked file in root with core.ignorecase = true (macOS default)
        repo.config()
            .unwrap()
            .set_bool("core.ignorecase", true)
            .unwrap();
        std::fs::write(dir.join("UpperCase.py"), "x = 1\n").unwrap();
        let upper_untracked = line_text(&compute_git_diff(
            &repo,
            &settings,
            Some("UpperCase.py"),
        ));
        assert!(
            upper_untracked.contains("+x = 1"),
            "upper_untracked got: {upper_untracked}"
        );

        // Untracked file without trailing newline
        std::fs::write(dir.join("no_nl.py"), "hello").unwrap();
        let no_nl = line_text(&compute_git_diff(&repo, &settings, Some("no_nl.py")));
        assert!(no_nl.contains("+hello"), "no_nl got: {no_nl}");
        assert!(
            no_nl.contains("\\ No newline at end of file"),
            "no_nl got: {no_nl}"
        );
        assert!(
            !no_nl.contains("<\\") && !no_nl.contains(">\\") && !no_nl.contains("=\\"),
            "unexpected eofnl origin prefix in: {no_nl}"
        );

        // Unborn HEAD (repo with no commits yet) + untracked file in root
        let unborn_dir =
            std::env::temp_dir().join(format!("micro-ide-git-diff-unborn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&unborn_dir);
        std::fs::create_dir_all(&unborn_dir).unwrap();
        let unborn_repo = Repository::init(&unborn_dir).unwrap();
        std::fs::write(unborn_dir.join("first.py"), "a = 1\n").unwrap();
        let unborn_diff = line_text(&compute_git_diff(
            &unborn_repo,
            &settings,
            Some("first.py"),
        ));
        let _ = std::fs::remove_dir_all(&unborn_dir);
        assert!(
            unborn_diff.contains("+a = 1"),
            "unborn_diff got: {unborn_diff}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compute_git_diff_shows_whitespace_only_notice_when_ignore_ws_enabled() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro-ide-git-diff-ws-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();

        std::fs::write(dir.join("ws.txt"), "hello world\n").unwrap();
        let tree_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("ws.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree = repo.find_tree(tree_oid).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();

        let line_text = |lines: &[StyledLine]| -> String {
            lines.iter().map(StyledLine::plain_text).collect::<Vec<_>>().join("\n")
        };

        let mut settings = Settings {
            diff_ignore_whitespace: true,
            ..Settings::default()
        };

        // Clean file should still say "No diff for ..." / "Clean working tree"
        let clean_file = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
        assert_eq!(clean_file, "No diff for ws.txt");
        let clean_repo = line_text(&compute_git_diff(&repo, &settings, None));
        assert_eq!(clean_repo, "Clean working tree");

        // Whitespace-only edit with ignore-ws enabled shows explicit notice
        std::fs::write(dir.join("ws.txt"), "hello    world\n").unwrap();
        let ws_file = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
        assert_eq!(ws_file, "Whitespace-only changes (hidden by ignore-ws)");
        let ws_repo = line_text(&compute_git_diff(&repo, &settings, None));
        assert_eq!(ws_repo, "Whitespace-only changes (hidden by ignore-ws)");

        // With ignore-ws disabled, the actual diff is shown
        settings.diff_ignore_whitespace = false;
        let shown = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
        assert!(shown.contains("-hello world"), "shown got: {shown}");
        assert!(shown.contains("+hello    world"), "shown got: {shown}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compute_parent_diff_stats_uses_merge_base_to_workdir_and_detects_stacked_branches() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-parent-diff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.autocrlf", false)
            .unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();

        let commit_all = |repo: &Repository, msg: &str| {
            let mut idx = repo.index().unwrap();
            idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .unwrap();
            idx.write().unwrap();
            let tree_id = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
            let parents: Vec<&git2::Commit> = parent.iter().collect();
            repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &parents)
                .unwrap()
        };

        // Initial commit on default branch, ensure branch is named "main"
        std::fs::write(dir.join("base.txt"), "1\n2\n3\n").unwrap();
        let main_c0 = commit_all(&repo, "init");
        let head_branch = repo.head().unwrap().shorthand().unwrap().to_string();
        if head_branch != "main" {
            repo.find_branch(&head_branch, git2::BranchType::Local)
                .unwrap()
                .rename("main", true)
                .unwrap();
        }

        // On main itself: no parent comparison
        assert_eq!(compute_parent_diff_stats(&repo), None);

        // Create feature branch "feat-1" from main
        let main_commit = repo.find_commit(main_c0).unwrap();
        repo.branch("feat-1", &main_commit, false).unwrap();
        repo.set_head("refs/heads/feat-1").unwrap();

        // Commit on feat-1: modify base.txt (+1 -1) and add f1.txt (+2 -0)
        std::fs::write(dir.join("base.txt"), "1\n2b\n3\n").unwrap();
        std::fs::write(dir.join("f1.txt"), "a\nb\n").unwrap();
        let feat1_c1 = commit_all(&repo, "feat-1 commit");

        // Advance main with an unrelated commit (must NOT affect feat-1's merge-base diff!)
        repo.set_head("refs/heads/main").unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        std::fs::write(dir.join("other_on_main.txt"), "m1\nm2\nm3\nm4\n").unwrap();
        commit_all(&repo, "unrelated main commit");

        // Switch back to feat-1 and add uncommitted local workdir changes (+2 -0 in untracked)
        repo.set_head("refs/heads/feat-1").unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
            .unwrap();
        std::fs::write(dir.join("wip.txt"), "w1\nw2\n").unwrap();

        // Expected vs main: base.txt (+1 -1), f1.txt (+2 -0), wip.txt (+2 -0) => 3 files, +5 -1
        assert_eq!(
            compute_parent_diff_stats(&repo),
            Some(ParentDiffStats {
                base_branch: "main".into(),
                files_changed: 3,
                stats: DiffStats {
                    insertions: 5,
                    deletions: 1,
                },
            })
        );

        // Create stacked branch "feat-2" from feat-1 (after committing wip.txt on feat-1 first)
        commit_all(&repo, "feat-1 wip");
        let feat1_tip = repo.head().unwrap().peel_to_commit().unwrap();
        repo.branch("feat-2", &feat1_tip, false).unwrap();
        repo.set_head("refs/heads/feat-2").unwrap();
        std::fs::write(dir.join("f2.txt"), "z1\nz2\nz3\n").unwrap();
        commit_all(&repo, "feat-2 commit");
        let _ = feat1_c1;

        assert_eq!(
            compute_parent_diff_stats(&repo),
            Some(ParentDiffStats {
                base_branch: "feat-1".into(),
                files_changed: 1,
                stats: DiffStats {
                    insertions: 3,
                    deletions: 0,
                },
            })
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_diff_line_renders_old_and_new_line_numbers() {
        let theme = Theme::default();

        assert_eq!(
            format_diff_line('F', None, None, "diff --git a/f b/f", 2, &theme),
            None
        );

        let ctx = format_diff_line(' ', Some(10), Some(12), "unchanged", 2, &theme).unwrap();
        assert_eq!(ctx.spans.len(), 2);
        assert_eq!(ctx.spans[0].text.as_str(), "  10   12 │ ");
        assert_eq!(ctx.spans[0].style.fg, Some(theme.muted_color));
        assert_eq!(ctx.spans[1].text.as_str(), " unchanged");
        assert_eq!(ctx.spans[1].style.fg, Some(DomainColor::Reset));

        let add = format_diff_line('+', None, Some(13), "\tadded", 4, &theme).unwrap();
        assert_eq!(add.spans[0].text.as_str(), "       13 │ ");
        assert_eq!(add.spans[1].text.as_str(), "+    added");
        assert_eq!(add.spans[1].style.fg, Some(theme.diff_add_color));

        let del = format_diff_line('-', Some(11), None, "removed", 2, &theme).unwrap();
        assert_eq!(del.spans[0].text.as_str(), "  11      │ ");
        assert_eq!(del.spans[1].text.as_str(), "-removed");
        assert_eq!(del.spans[1].style.fg, Some(theme.diff_del_color));

        let hdr = format_diff_line(
            'H',
            None,
            None,
            "@@ -10,3 +12,3 @@ #[derive(Clone, PartialEq, Eq, Debug)]
enum RevertTarget {
    File(String),
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HistoryResetMode {
    Soft,
    Hard,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct HistoryResetTarget {
    hash: String,
    summary: String,
    mode: HistoryResetMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagModalField {
    Name,
    Message,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TagModalState {
    hash: String,
    summary: String,
    tag_name: String,
    tag_message: String,
    active_field: TagModalField,
    last_annotated_tag: Option<String>,
    push_tag: bool,
}

struct PendingAgentQueueSend {
    text: String,
    submit: bool,
}

struct App {",
            2,
            &theme,
        )
        .unwrap();
        assert_eq!(hdr.spans.len(), 1);
        assert_eq!(
            hdr.spans[0].text.as_str(),
            "───────── │ #[derive(Clone, PartialEq, Eq, Debug)]
enum RevertTarget {
    File(String),
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HistoryResetMode {
    Soft,
    Hard,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct HistoryResetTarget {
    hash: String,
    summary: String,
    mode: HistoryResetMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagModalField {
    Name,
    Message,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TagModalState {
    hash: String,
    summary: String,
    tag_name: String,
    tag_message: String,
    active_field: TagModalField,
    last_annotated_tag: Option<String>,
    push_tag: bool,
}

struct PendingAgentQueueSend {
    text: String,
    submit: bool,
}

struct App {"
        );
        assert_eq!(hdr.spans[0].style.fg, Some(theme.diff_hunk_color));

        let hdr_no_ctx = format_diff_line('H', None, None, "@@ -1,3 +1,3 @@", 2, &theme).unwrap();
        assert_eq!(hdr_no_ctx.spans[0].text.as_str(), "─────────");

        for origin in ['<', '>', '='] {
            let eofnl = format_diff_line(
                origin,
                None,
                None,
                "\n\\ No newline at end of file",
                2,
                &theme,
            )
            .unwrap();
            assert_eq!(
                eofnl.spans[0].text.as_str(),
                "\\ No newline at end of file"
            );
            assert_eq!(eofnl.spans[0].style.fg, Some(theme.muted_color));
        }
    }

    #[test]
    fn format_diff_lines_aligns_gutter_across_digit_boundaries() {
        let theme = Theme::default();
        let raw = vec![
            (
                'H',
                None,
                None,
                "@@ -9998,4 +9998,5 @@ fn big_file()".to_string(),
            ),
            (' ', Some(9999), Some(9999), "ctx".to_string()),
            ('-', Some(10000), None, "old".to_string()),
            ('+', None, Some(10000), "new".to_string()),
            ('+', None, Some(10001), "new2".to_string()),
        ];

        let lines = format_diff_lines(&raw, 2, &theme);
        assert_eq!(lines.len(), 5);
        assert_eq!(
            lines[0].spans[0].text.as_str(),
            "─────────── │ fn big_file()"
        );
        assert_eq!(lines[1].spans[0].text.as_str(), " 9999  9999 │ ");
        assert_eq!(lines[2].spans[0].text.as_str(), "10000       │ ");
        assert_eq!(lines[3].spans[0].text.as_str(), "      10000 │ ");
        assert_eq!(lines[4].spans[0].text.as_str(), "      10001 │ ");
    }

    #[test]
    fn diff_scroll_clamps_to_last_visible_line() {
        assert_eq!(max_vertical_scroll(0, 10), 0);
        assert_eq!(max_vertical_scroll(8, 10), 0);
        assert_eq!(max_vertical_scroll(10, 10), 0);
        assert_eq!(max_vertical_scroll(25, 10), 15);

        let mut app = test_app();
        app.diff_lines = (0..20)
            .map(|i| StyledLine::raw(format!("line {i}")))
            .collect();
        app.diff_viewport_height = 8;

        app.scroll_diff_down(5);
        assert_eq!(app.diff_scroll, 5);

        app.scroll_diff_down(50);
        assert_eq!(app.diff_scroll, 12);
    }

    #[test]
    fn diff_horizontal_scroll_clamps_to_longest_line() {
        let mut app = test_app();
        app.diff_lines = vec![
            StyledLine::raw("short"),
            StyledLine::raw("012345678901234567890123456789"), // 30 chars
        ];
        app.diff_viewport_width = 10;

        app.scroll_diff_right(8);
        assert_eq!(app.diff_h_scroll, 8);

        app.scroll_diff_right(50);
        assert_eq!(app.diff_h_scroll, 20);

        app.scroll_diff_left(6);
        assert_eq!(app.diff_h_scroll, 14);

        app.scroll_diff_left(50);
        assert_eq!(app.diff_h_scroll, 0);
    }

    #[test]
    fn diff_wrap_defaults_false_and_toggles_cleanly() {
        let mut app = test_app();
        assert!(!app.diff_wrap);
        app.focus = Focus::Diff;
        app.diff_lines = vec![StyledLine::raw("01234567890123456789")];
        app.diff_viewport_width = 10;
        app.scroll_diff_right(5);
        assert_eq!(app.diff_h_scroll, 5);

        let diff_entries = app.filtered_context_palette_entries();
        let wrap_entry = diff_entries
            .iter()
            .find(|e| e.action == PaletteAction::ToggleDiffWrap)
            .expect("ToggleDiffWrap should be in Diff contextual palette");
        assert_eq!(wrap_entry.shortcut, "w");

        app.execute_palette_action(PaletteAction::ToggleDiffWrap);
        assert!(app.diff_wrap);
        assert_eq!(app.diff_h_scroll, 0);
        app.scroll_diff_right(5);
        assert_eq!(app.diff_h_scroll, 0);

        app.execute_palette_action(PaletteAction::ToggleDiffWrap);
        assert!(!app.diff_wrap);
    }

    #[test]
    fn diff_panel_title_formats_whitespace_and_wrap_flags() {
        assert_eq!(super::diff_panel_title(false, false), "GIT DIFF");
        assert_eq!(super::diff_panel_title(false, true), "GIT DIFF [wrap]");
        assert_eq!(super::diff_panel_title(true, false), "GIT DIFF [ignore-ws]");
        assert_eq!(
            super::diff_panel_title(true, true),
            "GIT DIFF [ignore-ws, wrap]"
        );
    }

    #[test]
    fn wrap_diff_lines_preserves_gutter_and_aligns_continuation() {
        let theme = Theme::default();
        let raw = vec![
            (
                'H',
                None,
                None,
                "@@ -10,2 +10,2 @@ fn very_long_function_name(a, b)".to_string(),
            ),
            (' ', Some(10), Some(10), "short".to_string()),
            (
                '+',
                None,
                Some(11),
                "let value = compute(first_arg, second_arg);".to_string(),
            ),
            ('-', Some(11), None, "old_line_text".to_string()),
        ];
        let lines = format_diff_lines(&raw, 2, &theme);
        // Gutter is "  10   10 │ " (width 12). With viewport width 24:
        // - line 1 content width = 12 (includes '+'/'-'/' ' sign)
        // - continuation gutter is "          │  " (width 13), content width = 11
        let wrapped = super::wrap_diff_lines(&lines, 24);
        let texts: Vec<String> = wrapped.iter().map(StyledLine::plain_text).collect();

        assert_eq!(
            texts,
            vec![
                "───────── │ fn very_long",
                "          │ _function_na",
                "          │ me(a, b)",
                "  10   10 │  short",
                "       11 │ +let value =",
                "          │   compute(fi",
                "          │  rst_arg, se",
                "          │  cond_arg);",
                "  11      │ -old_line_te",
                "          │  xt",
            ]
        );
        // Continuation lines preserve gutter muted style and content diff color.
        assert_eq!(wrapped[5].spans[0].style.fg, Some(theme.muted_color));
        assert_eq!(wrapped[5].spans[1].style.fg, Some(theme.diff_add_color));
        assert_eq!(wrapped[9].spans[0].style.fg, Some(theme.muted_color));
        assert_eq!(wrapped[9].spans[1].style.fg, Some(theme.diff_del_color));
        assert_eq!(super::wrapped_lines_row_count(&lines, 24), wrapped.len());
    }

    #[test]
    fn wrap_diff_lines_handles_narrow_viewports_and_wide_chars() {
        let theme = Theme::default();
        let line = format_diff_line('+', None, Some(1), "你好世界abc", 2, &theme).unwrap();
        // Gutter width = 12. Viewport width 17 => first_content_w = 5 ("+你好"),
        // cont_gutter width = 13, cont_content_w = 4 ("世界", "abc").
        let wrapped = super::wrap_diff_lines(std::slice::from_ref(&line), 17);
        let texts: Vec<String> = wrapped.iter().map(StyledLine::plain_text).collect();
        assert_eq!(
            texts,
            vec!["        1 │ +你好", "          │  世界", "          │  abc",]
        );
        for l in &wrapped {
            assert!(l.width() <= 17);
        }

        // Narrow viewport smaller than gutter falls back without panicking.
        let narrow = super::wrap_diff_lines(std::slice::from_ref(&line), 6);
        assert!(narrow.len() >= 3);
        assert_eq!(
            super::wrapped_lines_row_count(std::slice::from_ref(&line), 6),
            narrow.len()
        );
    }

    #[test]
    fn editor_scroll_clamps_to_last_visible_line() {
        let mut app = test_app();
        app.editor_buf = (0..20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");

        app.scroll_editor_down(5, 8);
        assert_eq!(app.editor_scroll.0, 5);

        app.scroll_editor_down(50, 8);
        assert_eq!(app.editor_scroll.0, 12);

        app.editor_scroll.0 = 0;
        app.scroll_editor_down(5, 25);
        assert_eq!(app.editor_scroll.0, 0);
    }

    #[test]
    fn palette_item_line_right_aligns_shortcuts() {
        let line = format_palette_item_line("Git: Push", "F3", 30, Color::DarkGray);
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered.chars().count(), 30);
        assert!(rendered.starts_with("Git: Push"));
        assert!(rendered.ends_with("[F3]"));

        let combo =
            format_palette_item_line("Editor: Find Next", "F3, Ctrl+N", 40, Color::DarkGray);
        let rendered_combo: String = combo.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered_combo.ends_with("[F3, ctrl+n]"));

        let no_shortcut = format_palette_item_line("Settings: Reload", "", 30, Color::DarkGray);
        let rendered_no_shortcut: String = no_shortcut
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(rendered_no_shortcut, "Settings: Reload");

        let narrow = format_palette_item_line("Very Long Command", "Ctrl+Q", 10, Color::DarkGray);
        let rendered_narrow: String = narrow.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered_narrow, "Very Long Command [ctrl+q]");
    }

    #[test]
    fn parses_and_matches_configurable_shortcuts_with_mod_and_platform_overrides() {
        let cfg = ShortcutsConfig::from_json_val_for_platform(
            r#"{
                "palette": "Mod+P",
                "commit": "Alt+C, F10",
                "quit": "",
                "mac": { "commit": "Ctrl+M" },
                "linux": { "push": "F11" }
            }"#,
            "mac",
        )
        .unwrap();

        assert_eq!(cfg.palette.display, "Ctrl+P");
        assert_eq!(cfg.commit.display, "Ctrl+M");
        assert_eq!(cfg.push.display, format!("{}+P", ALT_MOD_LABEL));
        assert_eq!(cfg.pull.display, format!("{}+L", ALT_MOD_LABEL));
        assert_eq!(cfg.focus_files.display, "F3");
        assert_eq!(cfg.quit.display, "");

        // Mod+P matches both Ctrl+P and Super+P.
        assert!(
            cfg.palette
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL))
        );
        assert!(
            cfg.palette
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SUPER))
        );
        assert!(
            !cfg.palette
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT))
        );

        // Unbound shortcut never matches.
        assert!(
            !cfg.quit
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL))
        );

        // Linux platform override applies on linux and not mac.
        let linux_cfg = ShortcutsConfig::from_json_val_for_platform(
            r#"{
                "commit": "Alt+C, F10",
                "mac": { "commit": "Ctrl+M" },
                "linux": { "push": "F11" }
            }"#,
            "linux",
        )
        .unwrap();
        assert_eq!(
            linux_cfg.commit.display,
            format!("{}+C, F10", ALT_MOD_LABEL)
        );
        assert_eq!(linux_cfg.push.display, "F11");
        assert!(
            linux_cfg
                .commit
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT))
        );
        assert!(
            linux_cfg
                .commit
                .matches_crossterm(&KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE))
        );

        // Invalid shortcut in any platform block fails validation.
        assert!(
            ShortcutsConfig::from_json_val_for_platform(
                r#"{ "windows": { "commit": "BogusMod+X" } }"#,
                "mac",
            )
            .is_err()
        );
    }

    #[test]
    fn f1_to_f7_focus_each_panel_globally() {
        let mut app = test_app();
        assert_eq!(app.focus, Focus::Term);
        assert!(!app.agent_panel_open);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::RemoteTerm);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Files);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::History);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Diff);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Agent);
        assert!(app.agent_panel_open);

        app.agent_panel_open = false;
        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::AgentQueue);
        assert!(app.agent_panel_open);

        assert!(
            app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Term);
    }

    #[test]
    fn directional_and_alt_jk_focus_navigation_and_palette_actions() {
        let mut app = test_app();
        assert_eq!(
            app.settings.shortcuts.focus_prev.display,
            format!("{}+J", ALT_MOD_LABEL)
        );
        assert_eq!(
            app.settings.shortcuts.focus_next.display,
            format!("{}+K", ALT_MOD_LABEL)
        );
        assert_eq!(app.settings.shortcuts.focus_agent_queue.display, "F7");
        assert_eq!(app.settings.shortcuts.toggle_mouse.display, "");

        // Alt+arrow keys are never bound to global focus so PTY apps receive Option/Alt+arrow word motions.
        assert!(
            !app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT))
        );
        assert!(
            !app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT))
        );
        assert!(!app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)));
        assert!(
            !app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT))
        );

        // Palette actions for FocusNext / FocusPrev / FocusAgentQueue
        app.agent_panel_open = true;
        app.execute_palette_action(PaletteAction::FocusAgentQueue);
        assert_eq!(app.focus, Focus::AgentQueue);
        app.execute_palette_action(PaletteAction::FocusPrev);
        assert_eq!(app.focus, Focus::Agent);
        app.execute_palette_action(PaletteAction::FocusNext);
        assert_eq!(app.focus, Focus::AgentQueue);
    }

    #[test]
    fn loads_keybindings_file_and_ui_helpers_reflect_custom_shortcuts() {
        let parsed_default =
            ShortcutsConfig::from_json_val(ShortcutsConfig::default_json()).unwrap();
        assert_eq!(parsed_default, ShortcutsConfig::default());

        let dir =
            std::env::temp_dir().join(format!("micro-ide-keybindings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        let kb_path = dir.join("custom-keys.json");
        std::fs::write(
            &kb_path,
            r#"{
                "palette": "Alt+Space",
                "commit": "Ctrl+G",
                "quit": "none"
            }"#,
        )
        .unwrap();
        std::fs::write(
            &settings_path,
            r#"{ "theme": null, "keybindings": "custom-keys.json" }"#,
        )
        .unwrap();

        let (settings, warn) = Settings::load_from_file(&settings_path).unwrap();
        assert!(warn.is_none());
        assert_eq!(
            settings.keybindings_path.as_deref(),
            Some("custom-keys.json")
        );
        assert_eq!(
            settings
                .shortcuts
                .palette_shortcut(PaletteAction::CommitAll, ""),
            "Ctrl+G"
        );
        assert_eq!(
            settings.shortcuts.palette_shortcut(PaletteAction::Quit, ""),
            ""
        );

        let bar = super::format_status_bar_right(
            &settings.shortcuts,
            &settings.theme,
            Focus::Diff,
            false,
            false,
            false,
            false,
        );
        let rendered: String = bar.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered.contains(&format!("{}+Space Palette", ALT_MOD_LABEL)));
        assert!(!rendered.contains("Quit"));

        // Missing or invalid keybindings file falls back to defaults with a warning.
        std::fs::write(&kb_path, r#"{ "commit": "InvalidMod+X" }"#).unwrap();
        let (fallback, warn) = Settings::load_from_file(&settings_path).unwrap();
        assert!(warn.unwrap().contains("Keybindings error"));
        assert_eq!(fallback.shortcuts, ShortcutsConfig::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_history_omits_hash_and_marks_local_remote_commits() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        let sig = Signature::new("Test User", "test@example.com", &git2::Time::new(0, 0)).unwrap();

        let make_commit = |message: &str, parents: &[&git2::Commit]| -> git2::Oid {
            let mut idx = repo.index().unwrap();
            let tree_oid = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_oid).unwrap();
            repo.commit(None, &sig, &sig, message, &tree, parents)
                .unwrap()
        };

        let base_oid = make_commit("base commit", &[]);
        let base_commit = repo.find_commit(base_oid).unwrap();
        let local_oid = make_commit("local only commit", &[&base_commit]);
        let remote_oid = make_commit("remote only commit", &[&base_commit]);

        repo.reference("refs/heads/main", local_oid, true, "init main")
            .unwrap();
        repo.reference(
            "refs/remotes/origin/main",
            remote_oid,
            true,
            "init origin/main",
        )
        .unwrap();
        repo.remote("origin", "https://example.com/repo.git")
            .unwrap();
        repo.set_head("refs/heads/main").unwrap();
        let mut branch = repo.find_branch("main", git2::BranchType::Local).unwrap();
        branch.set_upstream(Some("origin/main")).unwrap();

        let (paged_entries, has_more, branch_count) = get_git_history_from_repo(&repo, 2, false);
        assert_eq!(paged_entries.len(), 2);
        assert!(has_more);
        assert_eq!(branch_count, 2);

        let (entries, has_more, branch_count) = get_git_history_from_repo(&repo, 25, false);
        assert!(!has_more);
        assert_eq!(entries.len(), 3);
        assert_eq!(branch_count, 2);

        let local_entry = entries
            .iter()
            .find(|e| e.summary == "local only commit")
            .unwrap();
        assert_eq!(local_entry.location, CommitLocation::LocalOnly);
        assert!(local_entry.on_current_branch);
        assert_eq!(local_entry.hash, local_oid.to_string());
        assert_eq!(local_entry.branch, "main");
        assert_eq!(local_entry.author, "Test User");
        assert_eq!(local_entry.date, "1970-01-01 00:00");
        assert_eq!(
            format_history_status(local_entry),
            "main · 1970-01-01 00:00 · Test User"
        );

        let remote_entry = entries
            .iter()
            .find(|e| e.summary == "remote only commit")
            .unwrap();
        assert_eq!(remote_entry.location, CommitLocation::RemoteOnly);
        assert_eq!(remote_entry.hash, remote_oid.to_string());
        assert_eq!(remote_entry.branch, "origin/main");

        let both_entry = entries.iter().find(|e| e.summary == "base commit").unwrap();
        assert_eq!(both_entry.location, CommitLocation::Both);
        assert_eq!(both_entry.hash, base_oid.to_string());

        // Feature branch differentiates branch commits from inherited main commits.
        let feat_oid = make_commit("feature commit", &[&base_commit]);
        repo.reference("refs/heads/feat/test", feat_oid, true, "init feat")
            .unwrap();
        repo.set_head("refs/heads/feat/test").unwrap();

        let (all_feat_entries, _, feat_branch_count) = get_git_history_from_repo(&repo, 25, false);
        assert_eq!(all_feat_entries.len(), 2);
        assert_eq!(feat_branch_count, 1);
        let feat_commit = all_feat_entries
            .iter()
            .find(|e| e.summary == "feature commit")
            .unwrap();
        assert!(feat_commit.on_current_branch);
        assert_eq!(feat_commit.branch, "feat/test");

        let shared_base = all_feat_entries
            .iter()
            .find(|e| e.summary == "base commit")
            .unwrap();
        assert!(!shared_base.on_current_branch);
        assert_eq!(shared_base.branch, "main, feat/test");

        let (only_feat_entries, _, _) = get_git_history_from_repo(&repo, 25, true);
        assert_eq!(only_feat_entries.len(), 1);
        assert_eq!(only_feat_entries[0].summary, "feature commit");

        let theme = Theme::default();
        let local_line = format_history_line(local_entry, &theme);
        assert_eq!(local_line.spans[0].content.as_ref(), "↑ ");
        assert_eq!(local_line.spans[0].style.fg, Some(theme.accent_color.into()));
        assert_eq!(local_line.spans[1].content.as_ref(), "local only commit");
        assert_eq!(local_line.spans[1].style.fg, Some(theme.fg_color.into()));

        let inherited_entry = all_feat_entries
            .iter()
            .find(|e| e.summary == "base commit")
            .unwrap();
        let inherited_line = format_history_line(inherited_entry, &theme);
        assert_eq!(inherited_line.spans[0].content.as_ref(), "  ");
        assert_eq!(inherited_line.spans[1].style.fg, Some(theme.status_color.into()));

        let remote_line = format_history_line(remote_entry, &theme);
        assert_eq!(remote_line.spans[0].content.as_ref(), "↓ ");
        assert_eq!(remote_line.spans[0].style.fg, Some(theme.diff_hunk_color.into()));
        assert_eq!(remote_line.spans[1].content.as_ref(), "remote only commit");

        let both_line = format_history_line(both_entry, &theme);
        assert_eq!(both_line.spans[0].content.as_ref(), "✓ ");
        assert_eq!(both_line.spans[0].style.fg, Some(theme.diff_add_color.into()));
        assert_eq!(both_line.spans[1].content.as_ref(), "base commit");

        assert_eq!(format_git_time(&git2::Time::new(0, 60)), "1970-01-01 01:00");
        assert_eq!(
            commit_web_url_from_remote("git@github.com:user/repo.git", "abc1234").as_deref(),
            Some("https://github.com/user/repo/commit/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote("https://github.com/user/repo.git/", "abc1234").as_deref(),
            Some("https://github.com/user/repo/commit/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote("ssh://git@gitlab.com:2222/group/repo.git", "abc1234")
                .as_deref(),
            Some("https://gitlab.com/group/repo/-/commit/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote("git@bitbucket.org:team/repo.git", "abc1234").as_deref(),
            Some("https://bitbucket.org/team/repo/commits/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote(
                "git@ssh.bitbucket.org:gigigo/mcdonalds-brasil-android.git",
                "abc1234"
            )
            .as_deref(),
            Some("https://bitbucket.org/gigigo/mcdonalds-brasil-android/commits/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote(
                "ssh://git@altssh.bitbucket.org:443/team/repo.git",
                "abc1234"
            )
            .as_deref(),
            Some("https://bitbucket.org/team/repo/commits/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote("ssh://git@ssh.github.com:443/user/repo.git", "abc1234")
                .as_deref(),
            Some("https://github.com/user/repo/commit/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote("https://username@bitbucket.org/team/repo.git", "abc1234")
                .as_deref(),
            Some("https://bitbucket.org/team/repo/commits/abc1234")
        );
        assert_eq!(
            commit_web_url_from_remote_with_resolver(
                "git@work-bb:team/repo.git",
                "abc1234",
                |host| (host == "work-bb").then(|| "bitbucket.org".to_string())
            )
            .as_deref(),
            Some("https://bitbucket.org/team/repo/commits/abc1234")
        );

        assert_eq!(
            resolve_repo_web_url(Some("https://git.empresa.com/proj/repo/"), || {
                Err("should not fallback".into())
            })
            .as_deref(),
            Ok("https://git.empresa.com/proj/repo")
        );
        assert_eq!(
            resolve_commit_web_url(
                Some("https://git.empresa.com/proj/repo"),
                Some("https://git.empresa.com/proj/repo/-/commit/{hash}"),
                "abc1234",
                |_| Err("should not fallback".into()),
            )
            .as_deref(),
            Ok("https://git.empresa.com/proj/repo/-/commit/abc1234")
        );
        assert_eq!(
            resolve_commit_web_url(
                None,
                Some("https://git.empresa.com/proj/repo/-/commit/"),
                "abc1234",
                |_| Err("should not fallback".into()),
            )
            .as_deref(),
            Ok("https://git.empresa.com/proj/repo/-/commit/abc1234")
        );
        assert_eq!(
            resolve_commit_web_url(
                Some("https://bitbucket.org/team/repo"),
                None,
                "abc1234",
                |_| Err("should not fallback".into()),
            )
            .as_deref(),
            Ok("https://bitbucket.org/team/repo/commits/abc1234")
        );
        let parsed_urls = Settings::from_json_str(
            r#"{
                "git_repo_url": "https://git.empresa.com/proj/repo",
                "git_commit_url": "https://git.empresa.com/proj/repo/-/commit/{hash}"
            }"#,
        )
        .unwrap();
        assert_eq!(
            parsed_urls.git_repo_url.as_deref(),
            Some("https://git.empresa.com/proj/repo")
        );
        assert_eq!(
            parsed_urls.git_commit_url.as_deref(),
            Some("https://git.empresa.com/proj/repo/-/commit/{hash}")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_selected_commit_wraps_and_maps_rows_for_scroll() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::widgets::{List, ListItem, ListState};

        let theme = Theme::default();
        let entry = super::HistoryEntry {
            hash: "abc1234".into(),
            summary: "Implement async git refresh and expandable commit message wrapping".into(),
            has_body: false,
            author: "Test".into(),
            date: "2026-12-14 10:00".into(),
            branch: "main".into(),
            on_current_branch: true,
            location: CommitLocation::Both,
        };

        // content_width = 22 -> text_width = 20 (2 cols for badge/indent)
        let lines = super::format_history_selected_lines(&entry, &theme, 22, true);
        assert!(lines.len() >= 3);
        assert!(lines[0].to_string().starts_with("✓ "));
        assert!(lines[1].to_string().starts_with("  "));
        assert!(lines.iter().all(|l| l.width() <= 22));

        // Verify Ratatui List advances offset when selected bottom item expands,
        // and build_list_row_to_item_map maps each screen row to the right commit.
        let mut heights = vec![1, 1, 1, 1, 1];
        heights[4] = lines.len();
        let items: Vec<ListItem> = (0..5)
            .map(|i| {
                if i == 4 {
                    ListItem::new(lines.clone())
                } else {
                    ListItem::new(format!("✓ item {i}"))
                }
            })
            .collect();

        let mut state = ListState::default();
        state.select(Some(4));
        let mut terminal = Terminal::new(TestBackend::new(24, 5)).unwrap();
        terminal
            .draw(|f| {
                let list = List::new(items).highlight_symbol("› ");
                f.render_stateful_widget(list, f.area(), &mut state);
            })
            .unwrap();

        let row_map = super::build_list_row_to_item_map(&heights, state.offset(), 5);
        assert_eq!(row_map.len(), 5);
        assert_eq!(row_map.last().copied(), Some(4));
        assert!(state.offset() > 0);
    }

    #[test]
    fn revert_file_and_revert_all_discard_tracked_staged_and_untracked_changes() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-revert-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.autocrlf", false)
            .unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();
        std::fs::write(dir.join("a.txt"), "original a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "original b\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
                .unwrap();
            idx.write().unwrap();
            let tree_oid = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_oid).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
                .unwrap();
        }

        // Modify a.txt (staged), b.txt (unstaged), and create untracked c.txt.
        std::fs::write(dir.join("a.txt"), "changed a\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("a.txt")).unwrap();
            idx.write().unwrap();
        }
        std::fs::write(dir.join("b.txt"), "changed b\n").unwrap();
        std::fs::write(dir.join("c.txt"), "untracked c\n").unwrap();

        // Revert single tracked+staged file a.txt
        revert_file_in_repo(&repo, "a.txt").unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "original a\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "changed b\n"
        );
        assert!(dir.join("c.txt").exists());

        // Revert single untracked file c.txt
        revert_file_in_repo(&repo, "c.txt").unwrap();
        assert!(!dir.join("c.txt").exists());

        // Modify a.txt again + add another untracked file, then revert all
        std::fs::write(dir.join("a.txt"), "changed a again\n").unwrap();
        std::fs::write(dir.join("d.txt"), "untracked d\n").unwrap();
        revert_all_in_repo(&repo).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("a.txt")).unwrap(),
            "original a\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("b.txt")).unwrap(),
            "original b\n"
        );
        assert!(!dir.join("d.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reset_to_commit_soft_and_hard_behave_as_expected() {
        let dir = std::env::temp_dir().join(format!("micro-ide-reset-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.autocrlf", false)
            .unwrap();
        let sig = Signature::now("Test User", "test@example.com").unwrap();

        std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
        let c1 = {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("a.txt")).unwrap();
            idx.write().unwrap();
            let tree_oid = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_oid).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
                .unwrap()
        };

        std::fs::write(dir.join("a.txt"), "v2\n").unwrap();
        let c2 = {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("a.txt")).unwrap();
            idx.write().unwrap();
            let tree_oid = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_oid).unwrap();
            let parent = repo.find_commit(c1).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "second", &tree, &[&parent])
                .unwrap()
        };
        assert_eq!(repo.head().unwrap().target().unwrap(), c2);

        // Soft reset to c1: HEAD moves to c1, working tree & index retain v2
        reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Soft).unwrap();
        assert_eq!(repo.head().unwrap().target().unwrap(), c1);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v2\n");
        let status = repo.status_file(Path::new("a.txt")).unwrap();
        assert!(status.contains(Status::INDEX_MODIFIED));

        // Hard reset to c1: working tree & index are restored to v1
        reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Hard).unwrap();
        assert_eq!(repo.head().unwrap().target().unwrap(), c1);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v1\n");
        assert!(repo.statuses(None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_reset_palette_and_confirm_state() {
        let mut app = test_app();
        app.focus = Focus::History;

        app.request_history_reset(super::HistoryResetMode::Soft);
        assert!(app.confirm_history_reset.is_none());
        assert_eq!(app.status_msg, "No commit selected");

        app.history.push(super::HistoryEntry {
            hash: "1234567890abcdef".to_string(),
            summary: "test commit".to_string(),
            has_body: false,
            branch: "main".to_string(),
            date: "today".to_string(),
            author: "dev".to_string(),
            location: CommitLocation::LocalOnly,
            on_current_branch: true,
        });

        app.execute_palette_action(PaletteAction::SoftResetCommit);
        assert_eq!(
            app.confirm_history_reset,
            Some(super::HistoryResetTarget {
                hash: "1234567890abcdef".to_string(),
                summary: "test commit".to_string(),
                mode: super::HistoryResetMode::Soft,
            })
        );
        let confirm_entries = app.context_palette_entries();
        assert_eq!(confirm_entries.len(), 2);
        assert_eq!(
            confirm_entries[0].action,
            PaletteAction::HistoryResetConfirm
        );
        assert_eq!(confirm_entries[1].action, PaletteAction::HistoryResetCancel);

        app.execute_palette_action(PaletteAction::HistoryResetCancel);
        assert!(app.confirm_history_reset.is_none());
        assert_eq!(app.status_msg, "Reset canceled");

        app.execute_palette_action(PaletteAction::HardResetCommit);
        assert_eq!(
            app.confirm_history_reset.as_ref().map(|t| t.mode),
            Some(super::HistoryResetMode::Hard)
        );
    }

    #[test]
    fn parses_git_worktree_list_porcelain() {
        let porcelain = "\
worktree /repo/main
HEAD 1234567890abcdef1234567890abcdef12345678
branch refs/heads/main

worktree /repo/wt-feature
HEAD abcdef1234567890abcdef1234567890abcdef12
branch refs/heads/feature/test
locked reason here

worktree /repo/wt-detached
HEAD 9999999000000000000000000000000000000000
detached
prunable gitdir file points to non-existent location
";
        let entries = parse_worktree_list_porcelain(porcelain, Path::new("/repo/wt-feature"));
        assert_eq!(entries.len(), 3);

        assert_eq!(entries[0].path, PathBuf::from("/repo/main"));
        assert_eq!(entries[0].branch, "main");
        assert_eq!(entries[0].branch_ref.as_deref(), Some("main"));
        assert!(entries[0].is_main);
        assert!(!entries[0].is_current);

        assert_eq!(entries[1].path, PathBuf::from("/repo/wt-feature"));
        assert_eq!(entries[1].branch, "feature/test");
        assert_eq!(entries[1].branch_ref.as_deref(), Some("feature/test"));
        assert!(!entries[1].is_main);
        assert!(entries[1].is_current);
        assert!(entries[1].is_locked);

        assert_eq!(entries[2].path, PathBuf::from("/repo/wt-detached"));
        assert_eq!(entries[2].branch, "detached (9999999)");
        assert!(entries[2].branch_ref.is_none());
        assert!(entries[2].is_prunable);
    }

    #[test]
    fn worktree_delete_guards_main_and_current() {
        let main_wt = WorktreeEntry {
            path: PathBuf::from("/repo/main"),
            branch: "main".into(),
            branch_ref: Some("main".into()),
            head_short: "1234567".into(),
            is_main: true,
            is_current: false,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };
        let current_wt = WorktreeEntry {
            path: PathBuf::from("/repo/wt-1"),
            branch: "wt-1".into(),
            branch_ref: Some("wt-1".into()),
            head_short: "2345678".into(),
            is_main: false,
            is_current: true,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };
        let other_wt = WorktreeEntry {
            path: PathBuf::from("/repo/wt-2"),
            branch: "wt-2".into(),
            branch_ref: Some("wt-2".into()),
            head_short: "3456789".into(),
            is_main: false,
            is_current: false,
            is_dirty: true,
            is_locked: false,
            is_prunable: false,
        };

        let mut app = test_app();
        app.worktree_modal = Some(WorktreeModalState {
            entries: vec![main_wt.clone(), current_wt.clone(), other_wt.clone()],
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });

        app.request_delete_worktree(main_wt);
        let modal = app.worktree_modal.as_ref().unwrap();
        assert_eq!(modal.mode, WorktreeModalMode::List);
        assert!(modal.error.as_deref().unwrap().contains("main"));

        app.request_delete_worktree(current_wt);
        let modal = app.worktree_modal.as_ref().unwrap();
        assert_eq!(modal.mode, WorktreeModalMode::List);
        assert!(modal.error.as_deref().unwrap().contains("active"));

        app.request_delete_worktree(other_wt.clone());
        let modal = app.worktree_modal.as_ref().unwrap();
        assert_eq!(
            modal.mode,
            WorktreeModalMode::ConfirmDelete {
                target: other_wt,
                force: false,
                delete_branch: false,
            }
        );
        assert!(modal.error.is_none());
    }

    #[test]
    fn worktree_delete_outcome_transitions_cleanly() {
        let other_wt = WorktreeEntry {
            path: PathBuf::from("/repo/wt-other"),
            branch: "other".into(),
            branch_ref: Some("other".into()),
            head_short: "3333333".into(),
            is_main: false,
            is_current: false,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };

        // Failed outcome keeps ConfirmDelete open and surfaces the error.
        let mut app = test_app();
        app.worktree_modal = Some(WorktreeModalState {
            entries: vec![other_wt.clone()],
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::ConfirmDelete {
                target: other_wt.clone(),
                force: false,
                delete_branch: false,
            },
            error: None,
        });
        app.apply_worktree_delete_outcome(super::WorktreeDeleteOutcome::Failed {
            error: "dirty worktree".into(),
        });
        let modal = app.worktree_modal.as_ref().unwrap();
        assert!(matches!(
            modal.mode,
            WorktreeModalMode::ConfirmDelete { .. }
        ));
        assert_eq!(modal.error.as_deref(), Some("dirty worktree"));

        // RemovedBranchFailed exits ConfirmDelete (so dialog is not stuck) and preserves status_msg.
        let mut app = test_app();
        app.worktree_modal = Some(WorktreeModalState {
            entries: vec![other_wt.clone()],
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::ConfirmDelete {
                target: other_wt.clone(),
                force: false,
                delete_branch: true,
            },
            error: None,
        });
        app.apply_worktree_delete_outcome(super::WorktreeDeleteOutcome::RemovedBranchFailed {
            message: "Worktree removed, but branch 'other' not deleted".into(),
        });
        assert!(!matches!(
            app.worktree_modal.as_ref().map(|m| &m.mode),
            Some(WorktreeModalMode::ConfirmDelete { .. })
        ));
        assert_eq!(
            app.status_msg,
            "Worktree removed, but branch 'other' not deleted"
        );

        // Removed outcome exits ConfirmDelete and sets status_msg to the removal note.
        let mut app = test_app();
        app.worktree_modal = Some(WorktreeModalState {
            entries: vec![other_wt.clone()],
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::ConfirmDelete {
                target: other_wt,
                force: false,
                delete_branch: false,
            },
            error: None,
        });
        let (tx, rx) = std::sync::mpsc::channel();
        app.pending_worktree_delete = Some(rx);
        tx.send(super::WorktreeDeleteOutcome::Removed {
            note: "Removed worktree /repo/wt-other".into(),
        })
        .unwrap();
        assert!(app.poll_pending_worktree_delete());
        assert!(app.pending_worktree_delete.is_none());
        assert!(!matches!(
            app.worktree_modal.as_ref().map(|m| &m.mode),
            Some(WorktreeModalMode::ConfirmDelete { .. })
        ));
        assert_eq!(app.status_msg, "Removed worktree /repo/wt-other");
    }

    #[test]
    fn worktree_list_async_updates_entries_and_dirty_flags() {
        let wt1 = WorktreeEntry {
            path: PathBuf::from("/repo/main"),
            branch: "main".into(),
            branch_ref: Some("main".into()),
            head_short: "1111111".into(),
            is_main: true,
            is_current: false,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };
        let wt2 = WorktreeEntry {
            path: PathBuf::from("/repo/wt-feat"),
            branch: "feat".into(),
            branch_ref: Some("feat".into()),
            head_short: "2222222".into(),
            is_main: false,
            is_current: true,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };

        let mut app = test_app();
        app.worktree_modal = Some(WorktreeModalState {
            entries: Vec::new(),
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });
        let (tx, rx) = std::sync::mpsc::channel();
        app.pending_worktree_list = Some(rx);
        tx.send(super::WorktreeListUpdate::Entries(Ok(vec![
            wt1.clone(),
            wt2.clone(),
        ])))
        .unwrap();
        tx.send(super::WorktreeListUpdate::DirtyFlags(vec![(
            wt2.path.clone(),
            true,
        )]))
        .unwrap();
        drop(tx);

        assert!(app.poll_pending_worktree_list());
        assert!(app.pending_worktree_list.is_none());
        let modal = app.worktree_modal.as_ref().unwrap();
        assert_eq!(modal.entries.len(), 2);
        assert_eq!(modal.selected, 1); // Selects is_current entry on initial load.
        assert!(!modal.entries[0].is_dirty);
        assert!(modal.entries[1].is_dirty);
    }

    #[test]
    fn worktree_switch_prompts_when_editor_has_unsaved_changes() {
        let mut app = test_app();
        app.open_editor("src/main.rs".into(), "original".into());
        app.editor_buf = "modified".into();
        app.worktree_modal = Some(WorktreeModalState {
            entries: Vec::new(),
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });

        let target = PathBuf::from("/tmp/some-other-worktree");
        app.request_switch_worktree(target.clone());
        let modal = app.worktree_modal.as_ref().unwrap();
        assert_eq!(
            modal.mode,
            WorktreeModalMode::ConfirmUnsavedSwitch {
                target_path: target
            }
        );
    }

    #[test]
    fn worktree_dirty_detection_in_real_git_repo() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base_dir = std::env::temp_dir().join(format!("micro_ide_wt_test_{unique}"));
        let main_dir = base_dir.join("main");
        let wt_dir = base_dir.join("wt-feat");
        let _ = std::fs::remove_dir_all(&base_dir);
        std::fs::create_dir_all(&main_dir).unwrap();

        let repo = git2::Repository::init(&main_dir).unwrap();
        let sig = git2::Signature::now("Test User", "test@example.com").unwrap();
        std::fs::write(main_dir.join("file.txt"), "hello\n").unwrap();
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(Path::new("file.txt")).unwrap();
            idx.write().unwrap();
            let tree_id = idx.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
                .unwrap();
        }

        let out = std::process::Command::new("git")
            .args(["worktree", "add", "-b", "feat-wt", wt_dir.to_str().unwrap()])
            .current_dir(&main_dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        assert!(!is_worktree_dirty(&main_dir));
        assert!(!is_worktree_dirty(&wt_dir));

        std::fs::write(wt_dir.join("file.txt"), "dirty\n").unwrap();
        assert!(is_worktree_dirty(&wt_dir));

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn palette_prioritizes_active_panel_actions_at_top() {
        let mut app = test_app();

        app.focus = Focus::Files;
        // When there are no modified files, file-specific actions are hidden
        let empty_files_entries = app.context_palette_entries();
        assert_eq!(empty_files_entries[0].action, PaletteAction::OpenFolder);
        assert!(!empty_files_entries.iter().any(|e| matches!(
            e.action,
            PaletteAction::EditSelected
                | PaletteAction::OpenSelectedInApp
                | PaletteAction::RevertSelectedFile
                | PaletteAction::RevertAllChanges
                | PaletteAction::PreviewMarkdown
        )));

        // When a non-markdown modified file exists, file actions appear but not PreviewMarkdown
        app.files = vec![super::FileEntry {
            path: "src/main.rs".into(),
            status: FileStatus::Modified,
            stats: super::DiffStats::default(),
        }];
        let files_entries = app.context_palette_entries();
        assert_eq!(files_entries[0].action, PaletteAction::EditSelected);
        assert_eq!(files_entries[1].action, PaletteAction::OpenSelectedInApp);
        assert_eq!(files_entries[2].action, PaletteAction::OpenFolder);
        assert_eq!(files_entries[3].action, PaletteAction::RevertSelectedFile);
        assert_eq!(files_entries[4].action, PaletteAction::RevertAllChanges);
        assert!(files_entries.len() < PALETTE_ITEMS.len());

        app.focus = Focus::History;
        // With empty history, commit-specific actions are hidden
        let empty_history_entries = app.context_palette_entries();
        assert_eq!(
            empty_history_entries[0].action,
            PaletteAction::ToggleHistoryBranchOnly
        );
        assert!(!empty_history_entries.iter().any(|e| matches!(
            e.action,
            PaletteAction::CopyCommitHash
                | PaletteAction::OpenCommitInBrowser
                | PaletteAction::CommitDiffPreview
                | PaletteAction::CommitCompareWorkingTree
                | PaletteAction::ViewCommitMessage
                | PaletteAction::SoftResetCommit
                | PaletteAction::HardResetCommit
                | PaletteAction::TagCommit
        )));

        app.history = vec![super::HistoryEntry {
            hash: "abcdef1234567".into(),
            summary: "init".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        }];
        let history_entries = app.context_palette_entries();
        assert_eq!(history_entries[0].action, PaletteAction::CopyCommitHash);
        assert_eq!(
            history_entries[1].action,
            PaletteAction::OpenCommitInBrowser
        );
        assert_eq!(
            history_entries[2].action,
            PaletteAction::ToggleHistoryBranchOnly
        );
        assert_eq!(history_entries[3].action, PaletteAction::OpenRepoInBrowser);

        app.focus = Focus::Agent;
        let agent_entries = app.context_palette_entries();
        assert_eq!(agent_entries[0].action, PaletteAction::LaunchSelectedAgent);
        assert_eq!(
            agent_entries[1].action,
            PaletteAction::LaunchSelectedAgentNew
        );
        assert_eq!(
            agent_entries[2].action,
            PaletteAction::LaunchSelectedAgentResume
        );
        // When no agent is running and queue is empty, active-agent and queue-item actions are hidden (Add stays)
        assert!(
            agent_entries
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueAdd)
        );
        assert!(!agent_entries.iter().any(|e| matches!(
            e.action,
            PaletteAction::StopAgent
                | PaletteAction::SetAgentAutoLaunch
                | PaletteAction::ToggleAgentPassthrough
                | PaletteAction::AgentQueueEdit
                | PaletteAction::AgentQueueInsert
                | PaletteAction::AgentQueueSend
                | PaletteAction::AgentQueueCopy
                | PaletteAction::AgentQueueRemove
                | PaletteAction::AgentQueueMoveUp
                | PaletteAction::AgentQueueMoveDown
                | PaletteAction::AgentQueueClear
        )));

        // When an agent is running with empty queue, Stop/AutoLaunch/Passthrough appear, but Insert/Send stay hidden
        app.agent_active_launcher = Some(0);
        let running_empty_q = app.context_palette_entries();
        assert_eq!(running_empty_q[0].action, PaletteAction::StopAgent);
        assert!(
            running_empty_q
                .iter()
                .any(|e| e.action == PaletteAction::SetAgentAutoLaunch)
        );
        assert!(
            running_empty_q
                .iter()
                .any(|e| e.action == PaletteAction::ToggleAgentPassthrough)
        );
        assert!(!running_empty_q.iter().any(|e| matches!(
            e.action,
            PaletteAction::AgentQueueInsert | PaletteAction::AgentQueueSend
        )));

        // With 1 queued message: Edit/Insert/Send/Copy/Remove/Clear appear, MoveUp/Down stay hidden
        app.agent_queue = vec!["first".into()];
        let running_one_q = app.context_palette_entries();
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueInsert)
        );
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueSend)
        );
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueEdit)
        );
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueCopy)
        );
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueRemove)
        );
        assert!(
            running_one_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueClear)
        );
        assert!(!running_one_q.iter().any(|e| matches!(
            e.action,
            PaletteAction::AgentQueueMoveUp | PaletteAction::AgentQueueMoveDown
        )));

        // With 2 queued messages: MoveUp/MoveDown also appear
        app.agent_queue.push("second".into());
        let running_two_q = app.context_palette_entries();
        assert!(
            running_two_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueMoveUp)
        );
        assert!(
            running_two_q
                .iter()
                .any(|e| e.action == PaletteAction::AgentQueueMoveDown)
        );
        assert!(!running_two_q.iter().any(|e| matches!(
            e.action,
            PaletteAction::LaunchSelectedAgent
                | PaletteAction::LaunchSelectedAgentNew
                | PaletteAction::LaunchSelectedAgentResume
        )));
        app.focus = Focus::Files;
        let running_files_entries = app.context_palette_entries();
        assert!(!running_files_entries.iter().any(|e| matches!(
            e.action,
            PaletteAction::LaunchSelectedAgent
                | PaletteAction::LaunchSelectedAgentNew
                | PaletteAction::LaunchSelectedAgentResume
        )));

        // PreviewMarkdown only appears when selected file is markdown
        assert!(
            !running_files_entries
                .iter()
                .any(|e| e.action == PaletteAction::PreviewMarkdown)
        );
        app.files = vec![super::FileEntry {
            path: "README.md".into(),
            status: FileStatus::Modified,
            stats: super::DiffStats::default(),
        }];
        app.selected_file = 0;
        let md_files_entries = app.context_palette_entries();
        assert!(
            md_files_entries
                .iter()
                .any(|e| e.action == PaletteAction::PreviewMarkdown)
        );

        // Remote terminal actions match remote_term_state
        app.remote_term_state = super::RemoteTermState::Selecting;
        let selecting_entries = app.context_palette_entries();
        assert!(!selecting_entries.iter().any(|e| matches!(
            e.action,
            PaletteAction::DisconnectRemoteTerm | PaletteAction::BackToRemoteList
        )));
        app.remote_term_state = super::RemoteTermState::Connected {
            host: "prod".into(),
        };
        let connected_entries = app.context_palette_entries();
        assert!(
            connected_entries
                .iter()
                .any(|e| e.action == PaletteAction::DisconnectRemoteTerm)
        );
        assert!(
            !connected_entries
                .iter()
                .any(|e| e.action == PaletteAction::BackToRemoteList)
        );
        app.remote_term_state = super::RemoteTermState::Local;
        let local_entries = app.context_palette_entries();
        assert!(
            !local_entries
                .iter()
                .any(|e| e.action == PaletteAction::DisconnectRemoteTerm)
        );
        assert!(
            local_entries
                .iter()
                .any(|e| e.action == PaletteAction::BackToRemoteList)
        );

        // ProjectAddCurrent is hidden when current path is already in projects (global + modal)
        let cur_root = app.current_project_root();
        app.settings.projects.clear();
        assert!(
            app.context_palette_entries()
                .iter()
                .any(|e| e.action == PaletteAction::ProjectAddCurrent)
        );
        app.settings
            .projects
            .push(cur_root.to_string_lossy().to_string());
        assert!(
            !app.context_palette_entries()
                .iter()
                .any(|e| e.action == PaletteAction::ProjectAddCurrent)
        );
        app.open_project_modal();
        assert!(
            !app.context_palette_entries()
                .iter()
                .any(|e| e.action == PaletteAction::ProjectAddCurrent)
        );
        app.project_modal = None;

        // Outside a Git repository: no Git:* or Diff:* actions appear at all
        app.in_git_repo = false;
        app.focus = Focus::Files;
        let no_git_entries = app.context_palette_entries();
        assert!(
            !no_git_entries
                .iter()
                .any(|e| { e.label.starts_with("Git:") || e.label.starts_with("Diff:") })
        );
        assert!(
            no_git_entries
                .iter()
                .any(|e| e.action == PaletteAction::Projects)
        );
        assert!(
            no_git_entries
                .iter()
                .any(|e| e.action == PaletteAction::Quit)
        );
    }

    #[test]
    fn palette_hides_non_contextual_panel_shortcuts() {
        let mut app = test_app();
        app.files = vec![super::FileEntry {
            path: "src/main.rs".into(),
            status: FileStatus::Modified,
            stats: super::DiffStats::default(),
        }];
        app.history = vec![super::HistoryEntry {
            hash: "abcdef1234567".into(),
            summary: "init".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        }];
        let shortcut_for = |entries: &[super::PaletteEntry], action: PaletteAction| -> String {
            entries
                .iter()
                .find(|e| e.action == action)
                .map(|e| e.shortcut.clone())
                .unwrap_or_default()
        };

        // In Terminal: global shortcuts remain, panel-local shortcuts are hidden
        app.focus = Focus::Term;
        let term_entries = app.context_palette_entries();
        assert!(!shortcut_for(&term_entries, PaletteAction::CommitAll).is_empty());
        assert!(!shortcut_for(&term_entries, PaletteAction::GitPush).is_empty());
        assert!(!shortcut_for(&term_entries, PaletteAction::GitPull).is_empty());
        assert_eq!(shortcut_for(&term_entries, PaletteAction::GitRefresh), "");
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::RevertSelectedFile),
            ""
        );
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::RevertAllChanges),
            ""
        );
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::CopyCommitHash),
            ""
        );
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::OpenCommitInBrowser),
            ""
        );
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::OpenRepoInBrowser),
            ""
        );
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::ToggleHistoryBranchOnly),
            ""
        );
        assert_eq!(shortcut_for(&term_entries, PaletteAction::EditSelected), "");
        assert_eq!(
            shortcut_for(&term_entries, PaletteAction::AgentQueueAdd),
            ""
        );
        assert_eq!(shortcut_for(&term_entries, PaletteAction::OpenFolder), "");

        // In Files: Files-local shortcuts appear, History/Diff-local ones do not
        app.focus = Focus::Files;
        let files_entries = app.context_palette_entries();
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::EditSelected),
            "Enter, e"
        );
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::OpenSelectedInApp),
            "o"
        );
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::RevertSelectedFile),
            "r"
        );
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::RevertAllChanges),
            "Alt+R"
        );
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::OpenFolder),
            "F9"
        );
        assert_eq!(shortcut_for(&files_entries, PaletteAction::GitRefresh), "");
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::CopyCommitHash),
            ""
        );
        assert_eq!(
            shortcut_for(&files_entries, PaletteAction::OpenRepoInBrowser),
            ""
        );

        // In Diff: Diff-local shortcuts and shared Files/Diff shortcuts appear
        app.focus = Focus::Diff;
        let diff_entries = app.context_palette_entries();
        assert_eq!(diff_entries[0].action, PaletteAction::EditSelected);
        assert_eq!(diff_entries[1].action, PaletteAction::OpenSelectedInApp);
        assert_eq!(
            shortcut_for(&diff_entries, PaletteAction::EditSelected),
            "Enter, e"
        );
        assert_eq!(
            shortcut_for(&diff_entries, PaletteAction::OpenSelectedInApp),
            "o"
        );
        assert_eq!(shortcut_for(&diff_entries, PaletteAction::OpenFolder), "F9");
        assert_eq!(shortcut_for(&diff_entries, PaletteAction::GitRefresh), "");

        // In History: History-local shortcuts appear, Files-local ones do not
        app.focus = Focus::History;
        let history_entries = app.context_palette_entries();
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::CopyCommitHash),
            "c"
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::OpenCommitInBrowser),
            "o"
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::OpenRepoInBrowser),
            "F9"
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::OpenFolder),
            ""
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::ToggleHistoryBranchOnly),
            "b"
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::GitRefresh),
            ""
        );
        assert_eq!(
            shortcut_for(&history_entries, PaletteAction::RevertSelectedFile),
            ""
        );
    }

    #[test]
    fn palette_shows_only_modal_actions_when_modal_is_open() {
        let mut app = test_app();

        // Worktree modal
        app.worktree_modal = Some(WorktreeModalState {
            entries: Vec::new(),
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });
        let wt_entries = app.context_palette_entries();
        assert_eq!(wt_entries.len(), 5);
        assert!(wt_entries.iter().all(|e| e.label.starts_with("Worktree: ")));
        app.worktree_modal = None;

        // Floating editor modal
        app.open_editor("src/main.rs".into(), "hello".into());
        let ed_entries = app.context_palette_entries();
        assert_eq!(ed_entries.len(), 5);
        assert!(ed_entries.iter().all(|e| e.label.starts_with("Editor: ")));
        app.editing_file = None;

        // Commit popup modal
        app.commit_popup = true;
        let commit_entries = app.context_palette_entries();
        assert_eq!(commit_entries.len(), 3);
        assert!(
            commit_entries
                .iter()
                .all(|e| e.label.starts_with("Commit: "))
        );
        app.commit_popup = false;
    }

    #[test]
    fn git_push_opens_confirmation_modal_and_cancels_cleanly() {
        let mut app = test_app();
        assert!(!app.has_modal_open());

        app.execute_palette_action(PaletteAction::GitPush);
        assert!(app.confirm_push.is_some());
        assert!(app.has_modal_open());

        let push_entries = app.context_palette_entries();
        assert_eq!(push_entries.len(), 3);
        assert_eq!(push_entries[0].action, PaletteAction::PushConfirm);
        assert_eq!(push_entries[1].action, PaletteAction::PushToggleForce);
        assert_eq!(push_entries[2].action, PaletteAction::PushCancel);

        assert!(!app.push_force_with_lease);
        app.execute_palette_action(PaletteAction::PushToggleForce);
        assert!(app.push_force_with_lease);
        assert_eq!(super::push_git_args(false), &["push"]);
        assert_eq!(super::push_git_args(true), &["push", "--force-with-lease"]);

        app.execute_palette_action(PaletteAction::PushCancel);
        assert!(app.confirm_push.is_none());
        assert!(!app.push_force_with_lease);
        assert!(!app.has_modal_open());
        assert_eq!(app.status_msg, "Push canceled");

        app.push_force_with_lease = true;
        app.execute_palette_action(PaletteAction::GitPush);
        assert!(app.confirm_push.is_some());
        assert!(!app.push_force_with_lease);
    }

    #[test]
    fn parses_ssh_config_hosts_and_skips_wildcards() {
        let cfg = r#"
# Global defaults
Host *
    ServerAliveInterval 60

Host prod-api
    HostName 10.0.0.5
    User deploy

Host staging bastion
    HostName bast.example.com

Host *.internal !excluded
    User nobody
"#;
        let hosts = parse_ssh_config_str(cfg);
        assert_eq!(
            hosts,
            vec![
                super::SshHostEntry {
                    alias: "prod-api".into(),
                    detail: Some("deploy@10.0.0.5".into()),
                },
                super::SshHostEntry {
                    alias: "staging".into(),
                    detail: Some("bast.example.com".into()),
                },
                super::SshHostEntry {
                    alias: "bastion".into(),
                    detail: Some("bast.example.com".into()),
                },
            ]
        );
    }

    #[test]
    fn terminal_maximize_toggles_and_restores_on_focus() {
        let mut app = test_app();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Maximizing when focused on Term maximizes Local (minimizing Remote)
        app.focus = Focus::Term;
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);

        // Alt+K / Alt+J (focus_next / focus_prev) skip minimized RemoteTerm
        app.focus_next();
        assert_eq!(app.focus, Focus::Files);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);
        app.focus_prev();
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);

        // With agent panel open, focus_next / focus_prev also skip minimized RemoteTerm
        app.agent_panel_open = true;
        app.focus_next();
        assert_eq!(app.focus, Focus::Agent);
        app.focus_prev();
        assert_eq!(app.focus, Focus::Term);
        app.agent_panel_open = false;

        // Focusing RemoteTerm directly auto-restores split
        app.focus_remote_term();
        assert_eq!(app.focus, Focus::RemoteTerm);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Maximizing when focused on RemoteTerm maximizes Remote
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);

        // Alt+J / Alt+K (focus_prev / focus_next) skip minimized Local Term
        app.focus_prev();
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);
        app.focus_next();
        assert_eq!(app.focus, Focus::RemoteTerm);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);

        // With agent panel open, focus_next / focus_prev also preserve Remote maximized
        app.agent_panel_open = true;
        app.focus_next();
        assert_eq!(app.focus, Focus::Agent);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);
        app.focus_prev();
        assert_eq!(app.focus, Focus::RemoteTerm);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);
        app.agent_panel_open = false;

        // Focusing Local Term directly auto-restores split
        app.focus_local_term();
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Maximizing Remote again and toggling restores 50/50 split
        app.focus_remote_term();
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Initial focus matches persisted maximized terminal
        assert_eq!(
            App::initial_focus_for_terminal_maximized(super::TerminalMaximized::None),
            Focus::Term
        );
        assert_eq!(
            App::initial_focus_for_terminal_maximized(super::TerminalMaximized::Local),
            Focus::Term
        );
        assert_eq!(
            App::initial_focus_for_terminal_maximized(super::TerminalMaximized::Remote),
            Focus::RemoteTerm
        );

        // Maximizing Local from AgentQueue cancels empty queue draft via set_focus
        app.agent_panel_open = true;
        app.focus = Focus::AgentQueue;
        app.agent_queue_editing = Some(super::AgentQueueEditMode::Adding);
        app.agent_queue_input.clear();
        app.toggle_term_maximize();
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);
        assert!(app.agent_queue_editing.is_none());
        assert_eq!(app.status_msg, "Local terminal maximized");
    }

    #[test]
    fn persists_and_loads_terminal_maximized_and_agent_panel_position() {
        assert_eq!(
            Settings::from_json_str(Settings::default_json())
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::None
        );
        assert_eq!(
            Settings::from_json_str(r#"{ "terminal_maximized": "local" }"#)
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::Local
        );
        assert_eq!(
            Settings::from_json_str(r#"{ "terminal_maximized": "remote" }"#)
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::Remote
        );
        assert!(Settings::from_json_str(r#"{ "terminal_maximized": "both" }"#).is_err());

        let tmp =
            std::env::temp_dir().join(format!("micro_ide_layout_persist_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let settings_path = tmp.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();

        app.focus = Focus::Term;
        app.toggle_term_maximize();
        app.toggle_agent_position();

        let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(reloaded.terminal_maximized, super::TerminalMaximized::Local);
        assert_eq!(reloaded.agent_panel_position, AgentPanelPosition::Left);

        app.focus_remote_term();
        let (reloaded_after_focus, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(
            reloaded_after_focus.terminal_maximized,
            super::TerminalMaximized::None
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn persist_settings_value_creates_local_file_without_touching_global() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_local_persist_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let global_path = base.join("global").join("settings.json");
        let project_dir = base.join("project");
        let local_path = project_dir.join(".micro-ide").join("settings.json");
        std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(&global_path, Settings::default_json()).unwrap();
        let global_before = std::fs::read_to_string(&global_path).unwrap();

        let (loaded, _) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert!(!local_path.exists());
        assert_eq!(loaded.terminal_maximized, super::TerminalMaximized::None);

        let mut app = test_app();
        app.settings = loaded;
        app.settings_path = local_path.clone();
        app.global_settings_path = global_path.clone();
        app.focus = Focus::Term;

        app.toggle_term_maximize();
        app.toggle_diff_wrap();

        assert!(local_path.exists());
        let local_raw = std::fs::read_to_string(&local_path).unwrap();
        assert!(local_raw.contains("\"terminal_maximized\": \"local\""));
        assert!(local_raw.contains("\"diff_wrap\": true"));
        assert_eq!(
            std::fs::read_to_string(&global_path).unwrap(),
            global_before
        );

        let (reloaded, _) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(reloaded.terminal_maximized, super::TerminalMaximized::Local);
        assert!(reloaded.diff_wrap);

        let _ = std::fs::remove_dir_all(&base);
    }

    static CWD_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn switching_project_worktree_or_cwd_reloads_and_persists_local_settings() {
        let _cwd_guard = CWD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        struct RestoreCwd(PathBuf);
        impl Drop for RestoreCwd {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
            }
        }

        let orig_cwd = std::env::current_dir().unwrap();
        let _restore = RestoreCwd(orig_cwd);

        let base = std::env::temp_dir().join(format!(
            "micro_ide_switch_settings_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let global_path = base.join("global").join("settings.json");
        let repo_a = base.join("repo_a");
        let repo_b = base.join("repo_b");
        let repo_c = base.join("repo_c");
        std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(repo_a.join(".micro-ide")).unwrap();
        std::fs::create_dir_all(repo_b.join(".micro-ide")).unwrap();
        std::fs::create_dir_all(&repo_c).unwrap();
        git2::Repository::init(&repo_a).unwrap();
        git2::Repository::init(&repo_b).unwrap();
        git2::Repository::init(&repo_c).unwrap();

        std::fs::write(&global_path, Settings::default_json()).unwrap();
        std::fs::write(
            repo_a.join(".micro-ide/settings.json"),
            "{\n  \"terminal_maximized\": \"local\",\n  \"diff_wrap\": true\n}\n",
        )
        .unwrap();
        std::fs::write(
            repo_b.join(".micro-ide/settings.json"),
            "{\n  \"terminal_maximized\": \"remote\",\n  \"agent_panel_open\": false\n}\n",
        )
        .unwrap();

        std::env::set_current_dir(&repo_a).unwrap();
        let mut app = test_app();
        app.global_settings_path = global_path.clone();
        app.reload_settings();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);
        assert!(app.diff_wrap);
        assert!(app.agent_panel_open);

        // Switching project loads repo_b local settings
        app.switch_to_project(&repo_b);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);
        assert!(!app.diff_wrap);
        assert!(!app.agent_panel_open);
        assert!(super::paths_refer_to_same_dir(
            &app.settings_path,
            &repo_b.join(".micro-ide/settings.json")
        ));

        // Switching via terminal cwd to repo_c (no local file) falls back to global defaults
        app.local_term_cwd = Some(repo_b.clone());
        assert!(app.sync_terminal_cwd(repo_c.clone()));
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);
        assert!(app.agent_panel_open);
        assert!(app.settings_path.ends_with(".micro-ide/settings.json"));
        assert!(super::paths_refer_to_same_dir(
            app.settings_path.parent().unwrap().parent().unwrap(),
            &repo_c
        ));
        assert!(!repo_c.join(".micro-ide/settings.json").exists());

        // Maximizing terminal in repo_c creates repo_c's local settings without modifying global
        app.focus = Focus::Term;
        app.toggle_term_maximize();
        assert!(repo_c.join(".micro-ide/settings.json").exists());
        let (reloaded_c, _) = super::load_settings_with_global_projects(
            &repo_c.join(".micro-ide/settings.json"),
            &global_path,
        )
        .unwrap();
        assert_eq!(
            reloaded_c.terminal_maximized,
            super::TerminalMaximized::Local
        );
        let (global_after, _) = Settings::load_from_file(&global_path).unwrap();
        assert_eq!(
            global_after.terminal_maximized,
            super::TerminalMaximized::None
        );

        // Switching worktree reloads target settings
        app.switch_to_worktree(&repo_a);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);
        assert!(app.diff_wrap);
        assert!(super::paths_refer_to_same_dir(
            &app.settings_path,
            &repo_a.join(".micro-ide/settings.json")
        ));

        drop(_restore);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_terminal_commands_and_caps_at_ten() {
        let json = r#"{
          "terminal_commands": [
            { "name": "Status", "command": "git status" },
            { "name": "Tests", "command": "cargo test" },
            { "name": "C2", "command": "echo 2" },
            { "name": "C3", "command": "echo 3" },
            { "name": "C4", "command": "echo 4" },
            { "name": "C5", "command": "echo 5" },
            { "name": "C6", "command": "echo 6" },
            { "name": "C7", "command": "echo 7" },
            { "name": "C8", "command": "echo 8" },
            { "name": "C9", "command": "echo 9" },
            { "name": "Extra", "command": "echo 10" }
          ]
        }"#;
        let s = Settings::from_json_str(json).unwrap();
        assert_eq!(s.terminal_commands.len(), 10);
        assert_eq!(s.terminal_commands[0].name, "Status");
        assert_eq!(s.terminal_commands[0].command, "git status");
        assert_eq!(s.terminal_commands[9].name, "C9");
    }

    #[test]
    fn palette_shows_terminal_commands_only_when_focused_on_terminal() {
        let mut app = test_app();
        app.settings.terminal_commands = vec![
            super::TerminalCommand {
                name: "Status".into(),
                command: "git status".into(),
            },
            super::TerminalCommand {
                name: "Build".into(),
                command: "cargo build".into(),
            },
        ];

        // Hidden when focused on Files/History/Diff/Agent
        app.focus = Focus::Files;
        let files_items = app.filtered_context_palette_entries();
        assert!(
            !files_items
                .iter()
                .any(|i| matches!(i.action, PaletteAction::RunTerminalCommand(_)))
        );

        // Visible with 0..9 shortcuts when focused on Local or Remote terminal
        for term_focus in [Focus::Term, Focus::RemoteTerm] {
            app.focus = term_focus;
            let items = app.filtered_context_palette_entries();
            assert_eq!(items[0].label, "Terminal: Status");
            assert_eq!(items[0].shortcut, "0");
            assert!(matches!(
                items[0].action,
                PaletteAction::RunTerminalCommand(0)
            ));
            assert_eq!(items[1].label, "Terminal: Build");
            assert_eq!(items[1].shortcut, "1");
            assert!(matches!(
                items[1].action,
                PaletteAction::RunTerminalCommand(1)
            ));
        }

        // Executing queues the command
        app.execute_palette_action(PaletteAction::RunTerminalCommand(1));
        assert_eq!(app.terminal_pending_command.as_deref(), Some("cargo build"));
    }

    #[test]
    fn terminal_commands_modal_opens_from_palette_filters_and_runs_in_local_terminal() {
        let mut app = test_app();
        app.focus = Focus::Files;
        app.settings.terminal_commands = vec![
            super::TerminalCommand {
                name: "Status".into(),
                command: "git status".into(),
            },
            super::TerminalCommand {
                name: "Tests".into(),
                command: "cargo test".into(),
            },
        ];

        let palette_entry = app
            .filtered_context_palette_entries()
            .into_iter()
            .find(|i| i.action == PaletteAction::TerminalCommands)
            .expect("Terminal: Favorite Commands should be in palette");
        assert_eq!(palette_entry.label, "Terminal: Favorite Commands");
        assert_eq!(palette_entry.shortcut, "");

        app.execute_palette_action(PaletteAction::TerminalCommands);
        assert!(app.terminal_commands_modal.is_some());
        assert!(app.has_modal_open());

        // When modal is open, palette shows modal-specific actions
        let modal_palette = app.filtered_context_palette_entries();
        assert!(
            modal_palette
                .iter()
                .any(|i| i.action == PaletteAction::TerminalCommandRunSelected)
        );

        // Filter by command text and run selected
        app.terminal_commands_modal.as_mut().unwrap().query = "cargo".into();
        app.run_selected_terminal_command();

        assert!(app.terminal_commands_modal.is_none());
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.terminal_pending_command.as_deref(), Some("cargo test"));
    }

    #[test]
    fn terminal_commands_modal_add_edit_delete_persists_and_validates() {
        let tmp = std::env::temp_dir().join(format!(
            "micro_ide_term_cmds_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let settings_path = tmp.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        app.open_terminal_commands_modal();

        // Empty name/command is rejected
        app.start_add_terminal_command();
        app.submit_terminal_command_form();
        assert!(
            app.terminal_commands_modal
                .as_ref()
                .unwrap()
                .error
                .is_some()
        );

        // Add valid command without alias (defaults name to command)
        if let Some(ref mut modal) = app.terminal_commands_modal {
            modal.mode = super::TerminalCommandsModalMode::Form {
                editing_index: None,
                command: "npm run dev".into(),
                command_cursor: "npm run dev".len(),
                alias: String::new(),
                alias_cursor: 0,
                focus_alias: false,
            };
        }
        app.submit_terminal_command_form();
        assert_eq!(app.settings.terminal_commands.len(), 1);
        assert_eq!(app.settings.terminal_commands[0].name, "npm run dev");
        assert_eq!(app.settings.terminal_commands[0].command, "npm run dev");

        // Reload from disk to verify persistence
        let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(reloaded.terminal_commands.len(), 1);
        assert_eq!(reloaded.terminal_commands[0].name, "npm run dev");

        // Edit selected command (starts with empty alias since name == command, then set alias)
        app.start_edit_selected_terminal_command();
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::Form {
                editing_index: Some(0),
                ref alias,
                ..
            } if alias.is_empty()
        ));
        if let Some(ref mut modal) = app.terminal_commands_modal {
            modal.mode = super::TerminalCommandsModalMode::Form {
                editing_index: Some(0),
                command: "cargo build --release".into(),
                command_cursor: "cargo build --release".len(),
                alias: "Build".into(),
                alias_cursor: "Build".len(),
                focus_alias: true,
            };
        }
        app.submit_terminal_command_form();
        assert_eq!(app.settings.terminal_commands[0].name, "Build");
        assert_eq!(
            app.settings.terminal_commands[0].command,
            "cargo build --release"
        );

        // Delete selected command requires confirmation
        app.request_delete_selected_terminal_command();
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
        ));
        assert_eq!(app.settings.terminal_commands.len(), 1);
        app.execute_palette_action(PaletteAction::TerminalCommandCancelSubmode);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::List
        ));
        assert_eq!(app.settings.terminal_commands.len(), 1);

        app.execute_palette_action(PaletteAction::TerminalCommandDeleteSelected);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
        ));
        app.execute_palette_action(PaletteAction::TerminalCommandConfirmDelete);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::List
        ));
        assert!(app.settings.terminal_commands.is_empty());
        let (reloaded_after_del, _) = Settings::load_from_file(&settings_path).unwrap();
        assert!(reloaded_after_del.terminal_commands.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn terminal_commands_modal_reorder_persists() {
        let tmp = std::env::temp_dir().join(format!(
            "micro_ide_term_cmds_reorder_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        let settings_path = tmp.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        app.settings.terminal_commands = vec![
            super::TerminalCommand {
                name: "First".into(),
                command: "echo 1".into(),
            },
            super::TerminalCommand {
                name: "Second".into(),
                command: "echo 2".into(),
            },
            super::TerminalCommand {
                name: "Third".into(),
                command: "echo 3".into(),
            },
        ];
        app.open_terminal_commands_modal();
        app.terminal_commands_modal.as_mut().unwrap().selected = 1;

        app.move_selected_terminal_command(true);
        assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 0);
        assert_eq!(app.settings.terminal_commands[0].name, "Second");
        assert_eq!(app.settings.terminal_commands[1].name, "First");

        // Moving past top is a no-op
        app.move_selected_terminal_command(true);
        assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 0);
        assert_eq!(app.settings.terminal_commands[0].name, "Second");

        app.move_selected_terminal_command(false);
        assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 1);
        assert_eq!(app.settings.terminal_commands[0].name, "First");
        assert_eq!(app.settings.terminal_commands[1].name, "Second");

        let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(reloaded.terminal_commands[0].name, "First");
        assert_eq!(reloaded.terminal_commands[1].name, "Second");
        assert_eq!(reloaded.terminal_commands[2].name, "Third");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_and_persists_projects_and_last_project_in_settings() {
        let raw = r#"{
  "projects": [
    "/tmp/alpha",
    "/tmp/beta",
    "/tmp/alpha"
  ],
  "last_project": "/tmp/gamma"
}"#;
        let parsed = Settings::from_json_str(raw).unwrap();
        assert_eq!(parsed.projects, vec!["/tmp/alpha", "/tmp/beta"]);
        assert_eq!(parsed.last_project.as_deref(), Some("/tmp/gamma"));

        let updated = super::upsert_json_value(
            raw,
            "projects",
            "[\n    \"/tmp/alpha\",\n    \"/tmp/delta\"\n  ]",
        )
        .unwrap();
        let reparsed = Settings::from_json_str(&updated).unwrap();
        assert_eq!(reparsed.projects, vec!["/tmp/alpha", "/tmp/delta"]);
        assert_eq!(reparsed.last_project.as_deref(), Some("/tmp/gamma"));

        let updated_last = super::upsert_json_value(&updated, "last_project", "null").unwrap();
        let reparsed2 = Settings::from_json_str(&updated_last).unwrap();
        assert_eq!(reparsed2.last_project, None);
        assert!(reparsed2.open_recents_on_startup);

        let disabled = Settings::from_json_str(r#"{ "open_recents_on_startup": false }"#).unwrap();
        assert!(!disabled.open_recents_on_startup);
        assert!(Settings::from_json_str(r#"{ "open_recents_on_startup": "yes" }"#).is_err());
    }

    #[test]
    fn startup_recents_modal_respects_setting_explicit_path_entries_and_dir_rules() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_startup_recents_modal_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let projects_root = base.join("Developer");
        let proj_a = projects_root.join("proj-a");
        let proj_b = projects_root.join("proj-b");
        let other_dir = base.join("other");
        std::fs::create_dir_all(proj_a.join(".micro-ide")).unwrap();
        std::fs::create_dir_all(proj_b.join(".micro-ide")).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();

        let mut app = test_app();
        assert!(app.settings.open_recents_on_startup);

        // No projects and no last_project -> never opens in Auto mode
        assert!(!app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // ForceOpen opens even with no projects, no last_project, explicit path, and setting disabled
        app.settings.open_recents_on_startup = false;
        assert!(app.maybe_open_startup_recents_modal_for(
            &other_dir,
            true,
            super::StartupRecentsOverride::ForceOpen
        ));
        assert!(app.project_modal.as_ref().unwrap().is_recents);
        app.project_modal = None;
        app.settings.open_recents_on_startup = true;

        // Only last_project equal to current_root -> no entries to show -> does not open
        app.settings.last_project = Some(other_dir.to_string_lossy().to_string());
        assert!(!app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // Only last_project pointing elsewhere -> opens as Recents with [LAST] entry
        app.settings.last_project = Some(proj_a.to_string_lossy().to_string());
        assert!(app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::Auto
        ));
        let modal = app.project_modal.as_ref().unwrap();
        assert!(modal.is_recents);
        assert_eq!(modal.entries.len(), 1);
        assert!(modal.entries[0].is_last);
        app.project_modal = None;

        // ForceSkip prevents opening even when Auto mode would open it
        assert!(!app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::ForceSkip
        ));
        assert!(app.project_modal.is_none());

        // Configure projects list
        app.settings.projects = vec![
            proj_a.to_string_lossy().to_string(),
            proj_b.to_string_lossy().to_string(),
        ];
        app.settings.last_project = Some(proj_a.to_string_lossy().to_string());

        // Explicit startup path given -> never opens in Auto mode
        assert!(!app.maybe_open_startup_recents_modal_for(
            &other_dir,
            true,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // Setting disabled -> never opens in Auto mode
        app.settings.open_recents_on_startup = false;
        assert!(!app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());
        app.settings.open_recents_on_startup = true;

        // In configured project (last_project) with .micro-ide and not a parent -> does not open
        assert!(!app.maybe_open_startup_recents_modal_for(
            &proj_a,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // In another configured project (even if not last_project) -> does not open
        assert!(!app.maybe_open_startup_recents_modal_for(
            &proj_b,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // In a configured project WITHOUT .micro-ide -> still does not open
        std::fs::remove_dir_all(proj_a.join(".micro-ide")).unwrap();
        assert!(!app.maybe_open_startup_recents_modal_for(
            &proj_a,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // In a non-configured directory WITH .micro-ide -> does not open
        let local_proj = base.join("local-proj");
        std::fs::create_dir_all(local_proj.join(".micro-ide")).unwrap();
        assert!(!app.maybe_open_startup_recents_modal_for(
            &local_proj,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_none());

        // In a non-configured directory WITHOUT .micro-ide -> opens
        assert!(app.maybe_open_startup_recents_modal_for(
            &other_dir,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_some());
        app.project_modal = None;

        // In parent folder of projects (even if it is last_project and has .micro-ide) -> opens
        std::fs::create_dir_all(projects_root.join(".micro-ide")).unwrap();
        app.settings.last_project = Some(projects_root.to_string_lossy().to_string());
        assert!(app.maybe_open_startup_recents_modal_for(
            &projects_root,
            false,
            super::StartupRecentsOverride::Auto
        ));
        assert!(app.project_modal.is_some());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn persist_current_folder_as_last_on_exit_saves_any_folder_unless_modal_open() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_last_folder_exit_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let plain_folder = base.join("plain-notes");
        let other_folder = base.join("other-folder");
        let global_settings = base.join("global_settings.json");
        std::fs::create_dir_all(&plain_folder).unwrap();
        std::fs::create_dir_all(&other_folder).unwrap();
        std::fs::write(&global_settings, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = global_settings.clone();
        app.global_settings_path = global_settings.clone();

        // Exiting in a plain non-project folder saves it as last_project
        app.persist_current_folder_as_last_on_exit_for(&plain_folder);
        let saved = Settings::load_from_file(&global_settings).unwrap().0;
        assert_eq!(
            saved.last_project.as_deref(),
            Some(plain_folder.to_string_lossy().as_ref())
        );

        // If the project modal is still open (e.g., user quit immediately on startup modal),
        // do NOT overwrite last_project
        app.open_project_modal();
        app.persist_current_folder_as_last_on_exit_for(&other_folder);
        let unchanged = Settings::load_from_file(&global_settings).unwrap().0;
        assert_eq!(
            unchanged.last_project.as_deref(),
            Some(plain_folder.to_string_lossy().as_ref())
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn projects_palette_entry_has_no_shortcut_and_opens_modal() {
        let item = PALETTE_ITEMS
            .iter()
            .find(|i| i.action == PaletteAction::Projects)
            .expect("Projects item should exist in PALETTE_ITEMS");
        assert_eq!(item.shortcut, "");

        let mut app = test_app();
        assert!(app.project_modal.is_none());
        app.execute_palette_action(PaletteAction::Projects);
        assert!(app.project_modal.is_some());

        // When project_modal is open, command palette shows modal actions
        let modal_entries = app.filtered_context_palette_entries();
        assert!(
            modal_entries
                .iter()
                .all(|e| e.label.starts_with("Project: "))
        );
    }

    #[test]
    fn project_modal_sorts_by_mtime_filters_and_handles_last_project() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_proj_sort_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let dir_old = base.join("alpha-old");
        let dir_new = base.join("zeta-new");
        let dir_last = base.join("prev-last");
        std::fs::create_dir_all(&dir_old).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::create_dir_all(&dir_new).unwrap();
        std::fs::create_dir_all(&dir_last).unwrap();

        let mut app = test_app();
        app.settings.projects = vec![
            dir_old.to_string_lossy().to_string(),
            dir_new.to_string_lossy().to_string(),
        ];
        app.settings.last_project = Some(dir_last.to_string_lossy().to_string());

        app.open_project_modal();
        let modal = app.project_modal.as_ref().unwrap();
        // Special last_project comes first, then newer mtime before older mtime
        assert_eq!(modal.entries.len(), 3);
        assert!(modal.entries[0].is_last);
        assert_eq!(modal.entries[0].path, super::normalize_path(&dir_last));
        assert_eq!(modal.entries[1].path, super::normalize_path(&dir_new));
        assert_eq!(modal.entries[2].path, super::normalize_path(&dir_old));

        // Text filtering matches name or path case-insensitively
        let mut filtered_modal = modal.clone();
        filtered_modal.query = "ZETA".to_string();
        let filtered = super::filtered_project_entries(&filtered_modal);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].path, super::normalize_path(&dir_new));

        // If last_project equals current root, it is NOT shown as special project
        let current_root = resolve_repo_root();
        app.settings.last_project = Some(current_root.to_string_lossy().to_string());
        app.open_project_modal();
        let modal2 = app.project_modal.as_ref().unwrap();
        assert_eq!(modal2.entries.len(), 2);
        assert!(modal2.entries.iter().all(|e| !e.is_last));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn projects_always_load_from_and_persist_to_global_settings() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_proj_global_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let local_settings = base.join("local_settings.json");
        let global_settings = base.join("global_settings.json");
        let project_a = base.join("project_a");
        let project_b = base.join("project_b");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();

        std::fs::write(
            &local_settings,
            format!(
                r#"{{ "tab_size": 4, "projects": [{}], "last_project": {} }}"#,
                super::escape_json_string(&project_a.to_string_lossy()),
                super::escape_json_string(&project_a.to_string_lossy()),
            ),
        )
        .unwrap();
        std::fs::write(
            &global_settings,
            format!(
                r#"{{ "tab_size": 2, "projects": [{}], "last_project": null }}"#,
                super::escape_json_string(&project_b.to_string_lossy()),
            ),
        )
        .unwrap();

        let (loaded, _) =
            super::load_settings_with_global_projects(&local_settings, &global_settings).unwrap();
        assert_eq!(loaded.tab_size, 4);
        assert_eq!(
            loaded.projects,
            vec![project_b.to_string_lossy().to_string()]
        );
        assert_eq!(loaded.last_project, None);

        let mut app = test_app();
        app.settings = loaded;
        app.settings_path = local_settings.clone();
        app.global_settings_path = global_settings.clone();
        app.local_term_cwd = Some(project_a.clone());
        app.add_current_project();
        app.settings.last_project = Some(project_b.to_string_lossy().to_string());
        app.persist_last_project();

        let global_after = Settings::load_from_file(&global_settings).unwrap().0;
        assert_eq!(global_after.projects.len(), 2);
        assert!(
            global_after
                .projects
                .iter()
                .any(|p| super::paths_refer_to_same_dir(Path::new(p), &project_a))
        );
        assert_eq!(
            global_after.last_project.as_deref(),
            Some(project_b.to_string_lossy().as_ref())
        );

        let local_after = Settings::load_from_file(&local_settings).unwrap().0;
        assert_eq!(
            local_after.projects,
            vec![project_a.to_string_lossy().to_string()]
        );
        assert_eq!(
            local_after.last_project.as_deref(),
            Some(project_a.to_string_lossy().as_ref())
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn project_modal_add_current_dedupes_and_delete_persists() {
        let base = std::env::temp_dir().join(format!(
            "micro_ide_proj_persist_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let settings_path = base.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        app.open_project_modal();

        // Add current path
        app.add_current_project();
        assert_eq!(app.settings.projects.len(), 1);
        let saved = Settings::load_from_file(&settings_path).unwrap().0;
        assert_eq!(saved.projects.len(), 1);

        // Adding again should not duplicate
        app.add_current_project();
        assert_eq!(app.settings.projects.len(), 1);
        assert_eq!(
            app.project_modal.as_ref().unwrap().status.as_deref(),
            Some("Current path is already in projects")
        );

        // Delete selected project requires confirmation
        app.request_delete_selected_project();
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::ConfirmDelete { .. }
        ));
        assert_eq!(app.settings.projects.len(), 1);
        app.execute_palette_action(PaletteAction::ProjectCancelSubmode);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::List
        ));
        assert_eq!(app.settings.projects.len(), 1);

        app.execute_palette_action(PaletteAction::ProjectDeleteSelected);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::ConfirmDelete { .. }
        ));
        app.execute_palette_action(PaletteAction::ProjectConfirmDelete);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::List
        ));
        assert!(app.settings.projects.is_empty());
        let saved_after = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(saved_after.projects.is_empty());

        // When terminal cwd changes to another folder, add_current_project uses it
        let term_dir = base.join("other_terminal_folder");
        std::fs::create_dir_all(&term_dir).unwrap();
        app.local_term_cwd = Some(term_dir.clone());
        app.add_current_project();
        assert_eq!(app.settings.projects.len(), 1);
        assert!(super::paths_refer_to_same_dir(
            Path::new(&app.settings.projects[0]),
            &term_dir
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_palette_offers_global_and_local_editors() {
        assert!(
            super::PALETTE_ITEMS
                .iter()
                .any(|i| i.action == PaletteAction::EditSettingsGlobal)
        );
        assert!(
            super::PALETTE_ITEMS
                .iter()
                .any(|i| i.action == PaletteAction::EditSettingsLocal)
        );

        let base = std::env::temp_dir().join(format!(
            "micro_ide_edit_settings_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let global_settings = base.join("global_settings.json");
        let local_settings = base.join(".micro-ide/settings.json");

        let mut app = test_app();
        app.global_settings_path = global_settings.clone();
        app.settings_path = local_settings.clone();

        app.execute_palette_action(PaletteAction::EditSettingsGlobal);
        assert_eq!(
            app.editing_file.as_deref(),
            Some(global_settings.to_string_lossy().as_ref())
        );
        assert!(global_settings.exists());
        assert!(app.is_settings_file_path(&global_settings));
        assert!(app.is_settings_file_path(&local_settings));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn worktree_modal_filters_by_branch_and_path() {
        let make = |branch: &str, path: &str| WorktreeEntry {
            path: PathBuf::from(path),
            branch: branch.into(),
            branch_ref: Some(branch.into()),
            head_short: "1234567".into(),
            is_main: false,
            is_current: false,
            is_dirty: false,
            is_locked: false,
            is_prunable: false,
        };
        let mut modal = WorktreeModalState {
            entries: vec![
                make("main", "/repos/app"),
                make("feat/auth", "/repos/app-auth"),
                make("fix/bug", "/tmp/hotfix"),
            ],
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        };

        assert_eq!(modal.filtered_entries().len(), 3);

        modal.query = "AUTH".into();
        let filtered = modal.filtered_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].branch, "feat/auth");
        assert_eq!(modal.selected_entry().unwrap().branch, "feat/auth");

        modal.query = "hotfix".into();
        let filtered = modal.filtered_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].branch, "fix/bug");
    }

    #[test]
    fn format_git_spawn_error_distinguishes_missing_git_cli() {
        let not_found = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        assert_eq!(
            super::format_git_spawn_error("Error", &not_found),
            "git CLI is not installed"
        );

        let perm = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            super::format_git_spawn_error("Error", &perm),
            "Error: denied"
        );
    }

    #[test]
    fn write_key_forwards_shift_tab_as_backtab_escape() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut buf = Vec::new();
        write_key_to_writer(
            &mut buf,
            &from_crossterm_key_event(&KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))
                .unwrap(),
        );
        assert_eq!(buf, b"\x1b[Z");

        buf.clear();
        write_key_to_writer(
            &mut buf,
            &from_crossterm_key_event(&KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)).unwrap(),
        );
        assert_eq!(buf, b"\x1b[Z");

        buf.clear();
        write_key_to_writer(
            &mut buf,
            &from_crossterm_key_event(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap(),
        );
        assert_eq!(buf, b"\t");
    }

    #[test]
    fn write_key_forwards_ctrl_alt_and_modified_navigation_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let encode = |code, mods| {
            let mut buf = Vec::new();
            write_key_to_writer(
                &mut buf,
                &from_crossterm_key_event(&KeyEvent::new(code, mods)).unwrap(),
            );
            buf
        };

        assert_eq!(encode(KeyCode::Char('c'), KeyModifiers::CONTROL), b"\x03");
        assert_eq!(encode(KeyCode::Char('d'), KeyModifiers::CONTROL), b"\x04");
        assert_eq!(encode(KeyCode::Char('l'), KeyModifiers::CONTROL), b"\x0c");
        assert_eq!(encode(KeyCode::Char('w'), KeyModifiers::CONTROL), b"\x17");
        assert_eq!(encode(KeyCode::Char(' '), KeyModifiers::CONTROL), b"\x00");
        assert_eq!(encode(KeyCode::Char('b'), KeyModifiers::ALT), b"\x1bb");
        assert_eq!(
            encode(
                KeyCode::Char('r'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            ),
            b"\x1b\x12"
        );
        assert_eq!(encode(KeyCode::Enter, KeyModifiers::ALT), b"\x1b\r");
        assert_eq!(encode(KeyCode::Backspace, KeyModifiers::ALT), b"\x1b\x7f");
        assert_eq!(encode(KeyCode::Backspace, KeyModifiers::CONTROL), b"\x08");
        assert_eq!(encode(KeyCode::Left, KeyModifiers::CONTROL), b"\x1b[1;5D");
        assert_eq!(encode(KeyCode::Right, KeyModifiers::SHIFT), b"\x1b[1;2C");
        assert_eq!(encode(KeyCode::Home, KeyModifiers::CONTROL), b"\x1b[1;5H");
        assert_eq!(encode(KeyCode::Delete, KeyModifiers::CONTROL), b"\x1b[3;5~");
        assert_eq!(encode(KeyCode::PageUp, KeyModifiers::NONE), b"\x1b[5~");
        assert_eq!(encode(KeyCode::PageDown, KeyModifiers::SHIFT), b"\x1b[6;2~");
        assert_eq!(encode(KeyCode::F(8), KeyModifiers::NONE), b"\x1b[19~");
        assert_eq!(encode(KeyCode::F(1), KeyModifiers::SHIFT), b"\x1b[1;2P");
    }

    #[test]
    fn write_key_respects_application_cursor_mode() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let encode_app = |code, mods| {
            let mut buf = Vec::new();
            write_key_to_writer_with_mode(
                &mut buf,
                &from_crossterm_key_event(&KeyEvent::new(code, mods)).unwrap(),
                true,
            );
            buf
        };

        assert_eq!(encode_app(KeyCode::Up, KeyModifiers::NONE), b"\x1bOA");
        assert_eq!(encode_app(KeyCode::Down, KeyModifiers::NONE), b"\x1bOB");
        assert_eq!(encode_app(KeyCode::Right, KeyModifiers::NONE), b"\x1bOC");
        assert_eq!(encode_app(KeyCode::Left, KeyModifiers::NONE), b"\x1bOD");
        assert_eq!(encode_app(KeyCode::Home, KeyModifiers::NONE), b"\x1bOH");
        assert_eq!(encode_app(KeyCode::End, KeyModifiers::NONE), b"\x1bOF");
        // Modified keys still use CSI format even in application cursor mode.
        assert_eq!(
            encode_app(KeyCode::Left, KeyModifiers::CONTROL),
            b"\x1b[1;5D"
        );
        assert_eq!(encode_app(KeyCode::Left, KeyModifiers::ALT), b"\x1b[1;3D");
    }

    #[test]
    fn agent_turn_completion_and_unfocused_blink() {
        let mut app = test_app();

        // No BEL -> does not trigger
        assert!(!app.check_agent_turn_finished(false));
        assert!(!app.agent_done_notify);

        // BEL while focused -> does not notify or blink later when switching windows
        assert!(!app.check_agent_turn_finished(true));
        assert!(!app.agent_done_notify);
        app.window_focused = false;
        assert!(!app.should_blink_agent_done(std::time::Instant::now()));

        // BEL while unfocused -> notifies and blinks every 500ms
        assert!(app.check_agent_turn_finished(true));
        assert!(app.agent_done_notify);
        let done_at = app.agent_done_at.unwrap();
        assert!(app.should_blink_agent_done(done_at + std::time::Duration::from_millis(100)));
        assert!(!app.should_blink_agent_done(done_at + std::time::Duration::from_millis(600)));
        assert!(app.should_blink_agent_done(done_at + std::time::Duration::from_millis(1100)));

        // FocusGained / clear stops notification & blink
        app.window_focused = true;
        app.clear_agent_done_notify();
        assert!(!app.agent_done_notify);
        assert!(!app.should_blink_agent_done(done_at + std::time::Duration::from_millis(1100)));
    }

    #[test]
    fn agent_turn_completion_falls_back_to_output_quiescence_without_bel() {
        let mut app = test_app();
        let t0 = std::time::Instant::now();

        // Without submitting a turn, output quiescence does not trigger finished.
        assert_eq!(app.poll_agent_turn_finished(false, 1, t0), (false, false));
        assert_eq!(
            app.poll_agent_turn_finished(false, 1, t0 + std::time::Duration::from_secs(5)),
            (false, false)
        );

        // Brief output burst after Enter (< min active duration) does not false-trigger.
        app.note_agent_turn_submitted(t0, 10);
        assert_eq!(
            app.poll_agent_turn_finished(false, 11, t0 + std::time::Duration::from_millis(50)),
            (false, false)
        );
        assert_eq!(
            app.poll_agent_turn_finished(false, 11, t0 + std::time::Duration::from_millis(2100)),
            (false, false)
        );
        assert!(!app.agent_turn_pending);

        // Sustained output followed by 2s of quiescence triggers finished (and notifies when unfocused).
        app.window_focused = false;
        let t1 = t0 + std::time::Duration::from_secs(10);
        app.note_agent_turn_submitted(t1, 20);
        assert_eq!(
            app.poll_agent_turn_finished(false, 21, t1 + std::time::Duration::from_millis(200)),
            (false, false)
        );
        assert_eq!(
            app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(900)),
            (false, false)
        );
        assert_eq!(
            app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(2500)),
            (false, false)
        );
        assert_eq!(
            app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(2950)),
            (true, true)
        );
        assert!(!app.agent_turn_pending);

        // BEL still triggers immediately and clears pending idle tracking.
        let t2 = t1 + std::time::Duration::from_secs(10);
        app.note_agent_turn_submitted(t2, 30);
        assert_eq!(
            app.poll_agent_turn_finished(true, 31, t2 + std::time::Duration::from_millis(100)),
            (true, true)
        );
        assert!(!app.agent_turn_pending);
    }

    #[test]
    fn standalone_bel_detector_ignores_osc_and_string_terminators() {
        let mut detector = StandaloneBelDetector::default();

        // OSC title updates (e.g. Claude spinner) terminated with BEL must not trigger.
        assert!(!detector.feed(b"\x1b]0;\xe2\xa0\x8b Thinking...\x07"));
        assert!(
            !detector.feed(b"\x1b]2;Working\x07\x1b]8;;https://example.com\x07link\x1b]8;;\x07")
        );

        // Other string control sequences (DCS, PM, APC, SOS) terminated with BEL must not trigger.
        assert!(!detector.feed(b"\x1bP1$q\x07\x1b^pm\x07\x1b_apc\x07\x1bXsos\x07"));

        // Chunked OSC across read boundaries must not trigger.
        assert!(!detector.feed(b"\x1b"));
        assert!(!detector.feed(b"]0;Spinner"));
        assert!(!detector.feed(b"\x07"));

        // Standalone BEL outside OSC/string sequences must trigger.
        assert!(detector.feed(b"done\x07"));

        // OSC terminated with ST (\x1b\\) split across chunks, followed by standalone BEL.
        assert!(!detector.feed(b"\x1b]0;Title\x1b"));
        assert!(!detector.feed(b"\\"));
        assert!(detector.feed(b"\x07"));

        // OSC terminated by BEL immediately followed by standalone BEL.
        assert!(detector.feed(b"\x1b]0;Title\x07\x07"));
    }

    #[test]
    fn agent_folder_diff_label_detects_mismatch() {
        let mut app = test_app();
        let base =
            std::env::temp_dir().join(format!("micro_ide_folder_diff_{}", std::process::id()));
        let dir_a = base.join("folder_diff_a");
        let dir_b = base.join("folder_diff_b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        // No active agent -> no diff label
        app.local_term_cwd = Some(dir_a.clone());
        assert_eq!(app.agent_folder_diff_label(), None);

        // Agent in same directory -> no diff label
        app.agent_launch_cwd = Some(dir_a.clone());
        assert_eq!(app.agent_folder_diff_label(), None);

        // Local terminal / project changed -> shows folder diff
        app.local_term_cwd = Some(dir_b.clone());
        let label = app.agent_folder_diff_label().expect("expected folder diff");
        assert!(label.starts_with("⚠ folder diff: "), "got: {label}");
        assert!(label.contains("->"), "got: {label}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn pty_session_spawn_in_dir_and_current_cwd() {
        let dir = std::env::temp_dir().join(format!("micro_ide_pty_cwd_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut pty = super::PtySession::spawn_in_dir(Some("sleep 5"), (24, 80), Some(&dir))
            .expect("spawn_in_dir should succeed");
        let observed = pty.current_cwd().expect("current_cwd should resolve");
        assert!(
            super::paths_refer_to_same_dir(&observed, &dir),
            "expected {}, got {}",
            dir.display(),
            observed.display()
        );
        pty.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_terminal_cwd_refreshes_panels_on_repo_change() {
        let _cwd_guard = CWD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        struct RestoreCwd(PathBuf);
        impl Drop for RestoreCwd {
            fn drop(&mut self) {
                let _ = std::env::set_current_dir(&self.0);
            }
        }

        let orig_cwd = std::env::current_dir().unwrap();
        let _restore = RestoreCwd(orig_cwd.clone());

        let base = std::env::temp_dir().join(format!(
            "micro_ide_sync_cwd_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo_a = base.join("repo_a");
        let repo_b = base.join("repo_b");
        std::fs::create_dir_all(repo_a.join("sub")).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();
        git2::Repository::init(&repo_a).unwrap();
        git2::Repository::init(&repo_b).unwrap();
        std::fs::write(repo_b.join("new_file.txt"), "hello\n").unwrap();

        std::env::set_current_dir(&repo_a).unwrap();
        let mut app = test_app();
        app.local_term_cwd = Some(repo_a.clone());
        app.refresh_git();
        assert!(app.files.is_empty());

        // Moving to a subdir of the same repo updates local_term_cwd without changing root
        assert!(!app.sync_terminal_cwd(repo_a.join("sub")));
        assert!(super::paths_refer_to_same_dir(
            app.local_term_cwd.as_deref().unwrap(),
            &repo_a.join("sub")
        ));

        // Moving to a different repo updates cwd and refreshes files/panels
        assert!(app.sync_terminal_cwd(repo_b.clone()));
        assert!(super::paths_refer_to_same_dir(
            &std::env::current_dir().unwrap(),
            &repo_b
        ));
        let start = std::time::Instant::now();
        while app.pending_git_refresh.is_some()
            && start.elapsed() < std::time::Duration::from_secs(5)
        {
            app.poll_pending_git_refresh();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.pending_git_refresh.is_none());
        assert_eq!(app.files.len(), 1);
        assert_eq!(app.files[0].path, "new_file.txt");

        drop(_restore);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn apply_git_refresh_snapshot_updates_diff_when_history_focused() {
        let mut app = test_app();
        app.focus = Focus::History;
        app.files = vec![FileEntry {
            path: "external.txt".into(),
            status: FileStatus::New,
            stats: DiffStats {
                insertions: 1,
                deletions: 0,
            },
        }];
        app.diff_lines = vec![StyledLine::raw("+hello from external")];
        app.git_refresh_gen = 42;

        let applied = app.apply_git_refresh_snapshot(super::GitRefreshSnapshot {
            generation: 42,
            in_git_repo: true,
            files: Vec::new(),
            files_diff_stats: DiffStats::default(),
            parent_diff_stats: None,
            history: Vec::new(),
            history_has_more: false,
            history_branch_commit_count: 0,
            diff_lines: vec![StyledLine::raw("Clean working tree")],
            reset_scroll: false,
            status_override: None,
        });

        assert!(applied);
        assert!(app.files.is_empty());
        assert_eq!(
            app.diff_lines
                .iter()
                .map(|l| l.to_string())
                .collect::<Vec<_>>(),
            vec!["Clean working tree".to_string()]
        );
    }

    #[test]
    fn sync_output_buffer_batches_frames_across_split_chunks() {
        let mut sync = SyncOutputBuffer::new();
        let mut emitted: Vec<Vec<u8>> = Vec::new();

        // Normal text followed by partial SYNC_BEGIN ("\x1b[?20")
        sync.push(b"hello\x1b[?20", |c| emitted.push(c.to_vec()));
        assert_eq!(emitted, vec![b"hello".to_vec()]);

        // Rest of SYNC_BEGIN ("26h") + frame part 1 + partial SYNC_END ("\x1b[?202")
        sync.push(b"26hframe1-\x1b[?202", |c| emitted.push(c.to_vec()));
        assert_eq!(emitted.len(), 1);

        // Rest of SYNC_END ("6l") + trailing normal output
        sync.push(b"6l-after", |c| emitted.push(c.to_vec()));
        assert_eq!(
            emitted,
            vec![b"hello".to_vec(), b"frame1-".to_vec(), b"-after".to_vec(),]
        );
    }

    #[test]
    fn normalize_vt100_sequences_maps_csi_save_restore_cursor() {
        let mut parser = new_vt100_parser(5, 20, 0);
        let raw = b"> /\x1b[s\r\n  /help\r\n  /clear\x1b[uc";
        let norm = normalize_vt100_sequences(raw);
        parser.process(&norm);
        assert_eq!(parser.screen().contents().lines().next(), Some("> /c"));
        assert_eq!(parser.screen().cursor_position(), (0, 4));
    }

    #[test]
    fn normalize_vt100_sequences_handles_colon_truecolor_underline_and_underline_color() {
        let mut parser = new_vt100_parser(3, 30, 0);
        // Colon-separated truecolor fg+bg + curly underline, then underline color 58;2;0;128;255
        // (which without normalization would trigger dim=2 and reset=0 in vt100 0.16), then 4:0.
        let raw = b"\x1b[38:2::100:150:200;48:2::20:30:40;4:3mA\x1b[58;2;0;128;255mB\x1b[4:0;59mC";
        let norm = normalize_vt100_sequences(raw);
        parser.process(&norm);
        let screen = parser.screen();

        let cell_a = screen.cell(0, 0).unwrap();
        assert_eq!(cell_a.fgcolor(), vt100::Color::Rgb(100, 150, 200));
        assert_eq!(cell_a.bgcolor(), vt100::Color::Rgb(20, 30, 40));
        assert!(cell_a.underline());

        let cell_b = screen.cell(0, 1).unwrap();
        assert_eq!(cell_b.fgcolor(), vt100::Color::Rgb(100, 150, 200));
        assert_eq!(cell_b.bgcolor(), vt100::Color::Rgb(20, 30, 40));
        assert!(!cell_b.dim());

        let cell_c = screen.cell(0, 2).unwrap();
        assert!(!cell_c.underline());

        // Fast path borrows unchanged sequences.
        let plain = b"\x1b[38;2;1;2;3mhello\x1b[0m";
        assert!(matches!(
            normalize_vt100_sequences(plain),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn rgb_to_xterm256_quantizes_colors_and_buffer() {
        assert_eq!(rgb_to_xterm256(0, 0, 0), 16);
        assert_eq!(rgb_to_xterm256(255, 255, 255), 231);
        assert_eq!(rgb_to_xterm256(255, 0, 0), 196);
        assert_eq!(rgb_to_xterm256(128, 128, 128), 244);

        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
        buf[(0, 0)].fg = Color::Rgb(255, 0, 0);
        buf[(0, 0)].bg = Color::Rgb(0, 0, 0);
        buf[(1, 0)].fg = Color::Indexed(33);
        super::quantize_buffer_rgb_to_256(&mut buf);
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
        assert_eq!(buf[(0, 0)].bg, Color::Indexed(16));
        assert_eq!(buf[(1, 0)].fg, Color::Indexed(33));
    }

    #[test]
    fn normalize_vt100_sequences_maps_ecma48_cursor_aliases() {
        let mut parser = new_vt100_parser(4, 30, 0);
        // Write "auto mode", then use HPA (`) + EL (K) to replace the line, and HVP (f) to move.
        let raw = b"auto mode\x1b[1`\x1b[2Kplan mode\x1b[2;3fhi\x1b[2e\x1b[1k\x1b[4a\x1b[2j!";
        let norm = normalize_vt100_sequences(raw);
        parser.process(&norm);
        let contents = parser.screen().contents();
        let lines: Vec<&str> = contents.lines().collect();
        assert_eq!(lines.first().copied(), Some("plan mode"));
        assert_eq!(lines.get(1).copied(), Some("  hi"));
        // Row 2 (1-based) + 2 down (e) - 1 up (k) = row 3 (2 in 0-based), col 4 + 4 right (a) - 2 left (j) = col 6.
        assert_eq!(lines.get(2).copied(), Some("      !"));
    }

    #[test]
    fn process_vt100_bytes_handles_cbt_and_cht_tab_stops() {
        let mut parser = new_vt100_parser(4, 30, 0);
        // Write 23 chars (cursor at col 23), then CBT 3 (\x1b[3Z) -> 23 -> 16 -> 8 -> 0.
        process_vt100_bytes(&mut parser, b"> ok esto es una preuba\x1b[3Z");
        assert_eq!(parser.screen().cursor_position(), (0, 0));

        // CHT 2 (\x1b[2I) from col 0 -> col 16, then CBT 1 (\x1b[Z) -> col 8.
        process_vt100_bytes(&mut parser, b"\x1b[2I");
        assert_eq!(parser.screen().cursor_position(), (0, 16));
        process_vt100_bytes(&mut parser, b"\x1b[Z");
        assert_eq!(parser.screen().cursor_position(), (0, 8));

        // CHT from col 20 clamps at last column (29).
        process_vt100_bytes(&mut parser, b"\x1b[21G\x1b[5I");
        assert_eq!(parser.screen().cursor_position(), (0, 29));
    }

    #[test]
    fn process_vt100_bytes_emulates_irm_insert_mode_for_nano() {
        let mut parser = new_vt100_parser(4, 30, 0);
        let mut state = Vt100StreamState::default();

        // Initial text on row 0: "hola mundo"
        process_vt100_bytes_with_state(&mut parser, &mut state, b"hola mundo");
        // Move cursor to col 5 ("m") and insert "gran " using IRM (\x1b[4h ... \x1b[4l) like nano.
        process_vt100_bytes_with_state(
            &mut parser,
            &mut state,
            b"\x1b[1;6H\x1b[4hg\x1b[4l\x1b[1;7H\x1b[4hr\x1b[4l\x1b[1;8H\x1b[4ha\x1b[4l\x1b[1;9H\x1b[4hn\x1b[4l\x1b[1;10H\x1b[4h \x1b[4l",
        );
        assert_eq!(
            parser.screen().contents().lines().next(),
            Some("hola gran mundo")
        );
        assert!(!state.insert_mode);

        // Insert mode persists across chunks and handles multi-byte UTF-8 characters.
        process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[1;1H\x1b[4h");
        assert!(state.insert_mode);
        process_vt100_bytes_with_state(&mut parser, &mut state, "¡".as_bytes());
        process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4l");
        assert!(!state.insert_mode);
        assert_eq!(
            parser.screen().contents().lines().next(),
            Some("¡hola gran mundo")
        );

        // RIS (\x1bc) resets insert mode.
        process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4h\x1bc");
        assert!(!state.insert_mode);
    }

    #[test]
    fn sync_output_buffer_holds_split_csi_sequences_for_normalization() {
        let mut sync = SyncOutputBuffer::new();
        let mut parser = new_vt100_parser(4, 20, 0);

        // Split "\x1b[s" and "\x1b[u" across read chunks.
        for chunk in [
            b"abc\x1b[".as_slice(),
            b"s\r\nstream\x1b[".as_slice(),
            b"ud".as_slice(),
        ] {
            sync.push(chunk, |c| {
                let norm = normalize_vt100_sequences(c);
                parser.process(&norm);
            });
        }
        assert_eq!(parser.screen().contents().lines().next(), Some("abcd"));
        assert_eq!(parser.screen().cursor_position(), (0, 4));
    }

    #[test]
    fn panel_selection_clamps_to_panel_and_extracts_only_panel_text() {
        use super::{
            PanelSelection, clamp_pos_to_rect, extract_panel_selection_text,
            highlight_panel_selection,
        };
        use ratatui::style::{Modifier, Style};

        let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 4));
        buf.set_string(0, 0, "LEFT_0   |AGENT_0   ", Style::default());
        buf.set_string(0, 1, "LEFT_1   |AGENT_1   ", Style::default());
        buf.set_string(0, 2, "LEFT_2   |AGENT_2   ", Style::default());
        buf.set_string(0, 3, "LEFT_3   |AGENT_3   ", Style::default());

        let agent_rect = Rect::new(10, 0, 10, 4);
        // Drag starts inside agent_rect at (12, 0) and goes outside to the left (2, 2).
        let clamped_end = clamp_pos_to_rect(2, 2, agent_rect.into());
        assert_eq!(clamped_end, (10, 2));

        let sel = PanelSelection::screen_only(agent_rect, (12, 0), clamped_end);
        assert_eq!(
            extract_panel_selection_text(&buf, &sel, (0, 0)),
            "ENT_0\nAGENT_1\nA"
        );

        highlight_panel_selection(&mut buf, &sel, (0, 0));
        // Neighboring left panel must never be highlighted.
        assert!(!buf[(2, 1)].modifier.contains(Modifier::REVERSED));
        // Inside agent panel selection is highlighted.
        assert!(buf[(12, 0)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(15, 1)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(10, 2)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(11, 2)].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn panel_selection_single_click_produces_empty_text() {
        use super::{PanelSelection, clamp_pos_to_rect, extract_panel_selection_text};

        let buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 10, 2));
        let sel = PanelSelection::screen_only(Rect::new(0, 0, 10, 2), (3, 1), (3, 1));
        assert_eq!(extract_panel_selection_text(&buf, &sel, (0, 0)), "");
        assert_eq!(clamp_pos_to_rect(5, 5, Rect::default().into()), (0, 0));
    }

    #[test]
    fn double_click_tracker_detects_same_cell_within_timeout_only() {
        use super::{ClickTracker, DOUBLE_CLICK_TIMEOUT, register_left_click};
        use std::time::{Duration, Instant};

        let t0 = Instant::now();
        let mut tracker: Option<ClickTracker> = None;

        // First click is never a double click.
        assert!(!register_left_click(&mut tracker, 5, 2, t0));
        // Second click on same cell within timeout triggers double click and resets tracker.
        assert!(register_left_click(
            &mut tracker,
            5,
            2,
            t0 + Duration::from_millis(200)
        ));
        // Third immediate click starts a new sequence rather than re-triggering.
        assert!(!register_left_click(
            &mut tracker,
            5,
            2,
            t0 + Duration::from_millis(250)
        ));
        // Clicking a different cell does not trigger double click.
        assert!(!register_left_click(
            &mut tracker,
            6,
            2,
            t0 + Duration::from_millis(300)
        ));
        // Exceeding timeout does not trigger double click.
        assert!(!register_left_click(
            &mut tracker,
            6,
            2,
            t0 + Duration::from_millis(300) + DOUBLE_CLICK_TIMEOUT + Duration::from_millis(1)
        ));
    }

    #[test]
    fn double_click_word_selection_in_panel_and_editor_respects_bounds_and_auto_copy() {
        use super::{
            PanelSelection, SelectionTarget, extract_panel_selection_text,
            highlight_panel_selection, word_byte_bounds_at_offset, word_col_bounds_in_buffer,
        };
        use ratatui::style::{Modifier, Style};

        let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 24, 2));
        buf.set_string(0, 0, "LEFT|let x = foo_bar::z", Style::default());
        let panel_rect = Rect::new(5, 0, 19, 2);

        // Word inside panel ("foo_bar")
        let (s, e) = word_col_bounds_in_buffer(&buf, panel_rect, 15, 0).unwrap();
        let sel = PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, s, e, 0, (0, 0));
        assert_eq!(extract_panel_selection_text(&buf, &sel, (0, 0)), "foo_bar");

        // Single-character word ("x") is highlighted and extracted
        let (sx, ex) = word_col_bounds_in_buffer(&buf, panel_rect, 9, 0).unwrap();
        assert_eq!((sx, ex), (9, 9));
        let sel_x =
            PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, sx, ex, 0, (0, 0));
        assert_eq!(extract_panel_selection_text(&buf, &sel_x, (0, 0)), "x");
        highlight_panel_selection(&mut buf, &sel_x, (0, 0));
        assert!(buf[(9, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(8, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(10, 0)].modifier.contains(Modifier::REVERSED));

        // Punctuation run ("::")
        let (sp, ep) = word_col_bounds_in_buffer(&buf, panel_rect, 20, 0).unwrap();
        let sel_p =
            PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, sp, ep, 0, (0, 0));
        assert_eq!(extract_panel_selection_text(&buf, &sel_p, (0, 0)), "::");

        // Whitespace returns None
        assert_eq!(word_col_bounds_in_buffer(&buf, panel_rect, 8, 0), None);

        // Word selection stops at panel boundary ("let" does not include "|")
        let (sl, el) = word_col_bounds_in_buffer(&buf, panel_rect, 5, 0).unwrap();
        assert_eq!((sl, el), (5, 7));

        // Respects auto_copy_selection = false (keeps 1-char word selection visible)
        let mut app = test_app();
        app.settings.auto_copy_selection = false;
        app.panel_selection = Some(sel_x);
        let mut selected = Some("x".to_string());
        app.finish_panel_selection(&mut selected);
        assert!(app.panel_selection.is_some());
        assert_eq!(selected.as_deref(), Some("x"));

        // Editor byte bounds: ASCII, single-char, UTF-8, punctuation, whitespace/newline
        let text = "let x = señal::ok\n";
        assert_eq!(word_byte_bounds_at_offset(text, 1), Some((0, 3))); // "let"
        assert_eq!(word_byte_bounds_at_offset(text, 4), Some((4, 5))); // "x"
        let senal_pos = text.find("señal").unwrap();
        assert_eq!(
            word_byte_bounds_at_offset(text, senal_pos + 2).map(|(a, b)| &text[a..b]),
            Some("señal")
        );
        let colons_pos = text.find("::").unwrap();
        assert_eq!(
            word_byte_bounds_at_offset(text, colons_pos).map(|(a, b)| &text[a..b]),
            Some("::")
        );
        assert_eq!(word_byte_bounds_at_offset(text, 3), None); // space
        assert_eq!(word_byte_bounds_at_offset(text, text.len() - 1), None); // newline

        // Status message uses char count for single-line selections and line count for multi-line.
        assert_eq!(format_copied_selection_status("x"), "Copied 1 char");
        assert_eq!(
            format_copied_selection_status("foo_bar"),
            "Copied 7 chars"
        );
        assert_eq!(
            format_copied_selection_status("a\nb\nc"),
            "Copied 3 lines"
        );

        // Highlighting toggles REVERSED so it remains visible even on already-reversed rows
        // (such as focused Files / History / Agent Queue items).
        let mut rev_buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 10, 1));
        rev_buf.set_string(
            0,
            0,
            "hello rust",
            Style::default().add_modifier(Modifier::REVERSED),
        );
        let rev_sel = PanelSelection::word(
            Rect::new(0, 0, 10, 1),
            SelectionTarget::ScreenOnly,
            6,
            9,
            0,
            (0, 0),
        );
        highlight_panel_selection(&mut rev_buf, &rev_sel, (0, 0));
        assert!(rev_buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!rev_buf[(6, 0)].modifier.contains(Modifier::REVERSED));
        assert!(!rev_buf[(9, 0)].modifier.contains(Modifier::REVERSED));

        // Copy flash persists briefly after copy and expires cleanly.
        let flash_start = std::time::Instant::now();
        app.panel_copy_flash = Some((rev_sel, flash_start));
        assert!(!app.clear_expired_copy_flash(flash_start + std::time::Duration::from_millis(50)));
        assert!(app.panel_copy_flash.is_some());
        assert!(app.clear_expired_copy_flash(
            flash_start + super::COPY_FLASH_DURATION + std::time::Duration::from_millis(1)
        ));
        assert!(app.panel_copy_flash.is_none());
    }

    #[test]
    fn unfocused_pty_render_uses_underline_without_cursor_glyph() {
        use super::{PanelSelection, extract_panel_selection_text};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::style::{Color, Modifier};

        let mut parser = new_vt100_parser(4, 20, 0);
        parser.process(b"$ ls");
        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_pty_screen(f, f.area(), parser.screen(), false, true, Color::DarkGray);
            })
            .unwrap();

        let buf = terminal.backend().buffer();
        // Cursor is at col 4, row 0 (right after "$ ls"): it must stay a space
        // with a muted underline rather than writing a block cursor glyph like '█'.
        assert_eq!(buf[(4, 0)].symbol(), " ");
        assert_eq!(buf[(4, 0)].fg, Color::DarkGray);
        assert!(buf[(4, 0)].modifier.contains(Modifier::UNDERLINED));

        let sel = PanelSelection::screen_only(Rect::new(0, 0, 20, 4), (0, 0), (10, 0));
        assert_eq!(extract_panel_selection_text(buf, &sel, (0, 0)), "$ ls");
    }

    #[test]
    fn auto_copy_selection_setting_toggles_persists_and_controls_mouse_up_copy() {
        use super::PanelSelection;

        let dir =
            std::env::temp_dir().join(format!("micro-ide-autocopy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        assert!(app.settings.auto_copy_selection);

        app.execute_palette_action(PaletteAction::ToggleAutoCopySelection);
        assert!(!app.settings.auto_copy_selection);
        assert_eq!(app.status_msg, "Auto-copy selection: OFF");
        let persisted = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(!persisted.auto_copy_selection);

        // When auto_copy_selection is OFF, releasing a drag selection keeps it visible
        // so the user can copy it manually with Option+C / Alt+C.
        app.panel_selection = Some(PanelSelection::screen_only(
            Rect::new(0, 0, 20, 4),
            (0, 0),
            (5, 0),
        ));
        let mut selected = Some("hello".to_string());
        app.finish_panel_selection(&mut selected);
        assert!(app.panel_selection.is_some());
        assert_eq!(selected.as_deref(), Some("hello"));
        assert_eq!(app.status_msg, "Auto-copy selection: OFF");

        // Manual copy clears the kept selection and consumes the selected text.
        assert!(app.copy_active_panel_selection(&mut selected));
        assert!(app.panel_selection.is_none());
        assert!(selected.is_none());

        // A single click (anchor == cursor) still clears the selection even when OFF.
        app.panel_selection = Some(PanelSelection::screen_only(
            Rect::new(0, 0, 20, 4),
            (2, 1),
            (2, 1),
        ));
        let mut empty_selected = Some(String::new());
        app.finish_panel_selection(&mut empty_selected);
        assert!(app.panel_selection.is_none());
        assert!(empty_selected.is_none());

        app.execute_palette_action(PaletteAction::ToggleAutoCopySelection);
        assert!(app.settings.auto_copy_selection);
        assert_eq!(app.status_msg, "Auto-copy selection: ON");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn panel_selection_scrolls_highlight_and_extracts_offscreen_editor_and_diff() {
        use super::{
            PanelSelection, SelectionTarget, extract_diff_selection_text,
            extract_editor_selection_text, highlight_panel_selection,
        };
        use ratatui::style::Modifier;

        let rect = Rect::new(0, 0, 20, 3);
        let mut sel = PanelSelection::start(rect, SelectionTarget::Editor, 2, 1, (0, 0));
        // Scroll down to row 4 and extend selection to (4, 2) -> content (4, 6).
        sel.cursor = (4, 6);

        // At scroll_y = 4, visible rows are content 4..7.
        // Content row 1 is above viewport; rows 4, 5 are full width; row 6 is 0..=4.
        let mut buf = ratatui::buffer::Buffer::empty(rect);
        highlight_panel_selection(&mut buf, &sel, (0, 4));
        assert!(buf[(0, 0)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(19, 0)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(0, 1)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(19, 1)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(0, 2)].modifier.contains(Modifier::REVERSED));
        assert!(buf[(4, 2)].modifier.contains(Modifier::REVERSED));
        assert!(!buf[(5, 2)].modifier.contains(Modifier::REVERSED));

        let editor_buf = "line0\nline1_abc\nline2\nline3\nline4\nline5\nline6_xyz\nline7";
        assert_eq!(
            extract_editor_selection_text(editor_buf, 4, &sel),
            "ne1_abc\nline2\nline3\nline4\nline5\nline6"
        );

        let diff_lines: Vec<StyledLine> = (0..8)
            .map(|i| StyledLine::raw(format!("diff_line_{i}")))
            .collect();
        let diff_sel = PanelSelection {
            panel_rect: rect.into(),
            target: SelectionTarget::Diff,
            anchor: (5, 1),
            cursor: (8, 5),
            is_dragging: false,
            include_single_cell: false,
        };
        assert_eq!(
            extract_diff_selection_text(&diff_lines, false, &diff_sel),
            "line_1\ndiff_line_2\ndiff_line_3\ndiff_line_4\ndiff_line"
        );
    }

    #[test]
    fn panel_selection_extracts_across_pty_scrollback_and_restores_scrollback() {
        use super::{PanelSelection, SelectionTarget, extract_pty_selection_text};
        use std::sync::{Arc, Mutex};

        let mut parser = new_vt100_parser(3, 20, 50);
        for i in 0..8 {
            parser.process(format!("row_{i}\r\n").as_bytes());
        }
        // Scroll back 3 lines; visible screen is rows 3..6, while row_0..row_2 are in scrollback.
        parser.screen_mut().set_scrollback(3);
        let parser = Arc::new(Mutex::new(parser));

        // Select from scrollback (virtual row -4) to live area (virtual row 0).
        let sel = PanelSelection {
            panel_rect: Rect::new(0, 0, 20, 3).into(),
            target: SelectionTarget::LocalPty,
            anchor: (0, -4),
            cursor: (4, 0),
            is_dragging: false,
            include_single_cell: false,
        };
        let extracted = extract_pty_selection_text(&parser, &sel);
        assert_eq!(extracted, "row_2\nrow_3\nrow_4\nrow_5\nrow_6");
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
    }

    #[test]
    fn preview_modals_support_panel_selection_and_wrapped_commit_offset() {
        use super::{
            BranchDiffFocus, BranchDiffModalMode, BranchDiffModalState,
            CommitDetailModalState, DiffPreviewSource, PanelSelection,
            SelectionTarget, extract_diff_selection_text, wrapped_single_line_byte_offset,
        };

        let mut app = test_app();
        assert!(app.supports_panel_selection());

        app.branch_diff_modal = Some(BranchDiffModalState {
            source: DiffPreviewSource::BranchVsTarget,
            current_branch: "feat".to_string(),
            target_branch: "main".to_string(),
            files: vec![BranchDiffFileEntry {
                path: "src/lib.rs".to_string(),
                badge: 'M',
                insertions: 2,
                deletions: 0,
                diff_lines: vec![
                    StyledLine::raw("@@ -1,2 +1,4 @@"),
                    StyledLine::raw("+let alpha = 1;"),
                    StyledLine::raw("+let beta = 2;"),
                    StyledLine::raw(" let gamma = 3;"),
                ],
            }],
            selected_file: 0,
            focus: BranchDiffFocus::Diff,
            diff_scroll_y: 1,
            diff_scroll_x: 0,
            diff_wrap: false,
            total_insertions: 2,
            total_deletions: 0,
            diff_viewport_height: 2,
            diff_viewport_width: 30,
            files_list_state: ListSelection::default(),
            error: None,
            mode: BranchDiffModalMode::View,
        });
        assert!(app.supports_panel_selection());

        let branch_sel = PanelSelection {
            panel_rect: Rect::new(0, 0, 30, 2).into(),
            target: SelectionTarget::BranchDiff,
            anchor: (1, 1),
            cursor: (13, 2),
            is_dragging: false,
            include_single_cell: false,
        };
        let entry = app
            .branch_diff_modal
            .as_ref()
            .unwrap()
            .selected_entry()
            .unwrap();
        assert_eq!(
            extract_diff_selection_text(&entry.diff_lines, false, &branch_sel),
            "let alpha = 1;\n+let beta = 2;"
        );

        app.branch_diff_modal.as_mut().unwrap().mode = BranchDiffModalMode::SelectTarget {
            query: String::new(),
            branches: vec!["main".to_string()],
            selected: 0,
        };
        assert!(!app.supports_panel_selection());

        app.branch_diff_modal = None;
        app.commit_detail_modal = Some(CommitDetailModalState {
            hash: "abcdef1234567890".to_string(),
            author: "Dev".to_string(),
            date: "2026-01-01".to_string(),
            branch: "main".to_string(),
            message: "feat: title\n\nDetailed body line".to_string(),
            wrap: false,
            scroll_y: 0,
            scroll_x: 0,
            max_scroll_y: 1,
            max_scroll_x: 0,
        });
        assert!(app.supports_panel_selection());

        app.palette_open = true;
        assert!(!app.supports_panel_selection());
        app.palette_open = false;

        let area = Rect::new(10, 5, 5, 3);
        let msg = "abcde12345ñxy";
        assert_eq!(wrapped_single_line_byte_offset(msg, area.into(), 0, 10, 5), 0);
        assert_eq!(wrapped_single_line_byte_offset(msg, area.into(), 0, 12, 6), 7);
        assert_eq!(
            wrapped_single_line_byte_offset(msg, area.into(), 0, 11, 7),
            "abcde12345ñ".len()
        );
        assert_eq!(
            wrapped_single_line_byte_offset(msg, area.into(), 0, 14, 7),
            msg.len()
        );
    }

    #[test]
    fn mouse_capture_setting_parses_toggles_and_persists() {
        let defaults = Settings::default();
        assert!(defaults.mouse_capture);
        assert!(
            Settings::from_json_str(Settings::default_json())
                .unwrap()
                .mouse_capture
        );

        let disabled = Settings::from_json_str(r#"{ "mouse_capture": false }"#).unwrap();
        assert!(!disabled.mouse_capture);
        assert!(Settings::from_json_str(r#"{ "mouse_capture": "yes" }"#).is_err());

        let dir = std::env::temp_dir().join(format!(
            "micro-ide-mouse-capture-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        assert!(app.mouse_enabled);
        assert!(app.settings.mouse_capture);

        app.execute_palette_action(PaletteAction::ToggleMouse);
        assert!(!app.mouse_enabled);
        assert!(!app.settings.mouse_capture);
        let persisted = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(!persisted.mouse_capture);

        app.execute_palette_action(PaletteAction::ToggleMouse);
        assert!(app.mouse_enabled);
        assert!(app.settings.mouse_capture);
        let persisted = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(persisted.mouse_capture);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_wrap_setting_parses_toggles_and_persists() {
        let defaults = Settings::default();
        assert!(!defaults.diff_wrap);
        assert!(
            !Settings::from_json_str(Settings::default_json())
                .unwrap()
                .diff_wrap
        );

        let enabled = Settings::from_json_str(r#"{ "diff_wrap": true }"#).unwrap();
        assert!(enabled.diff_wrap);
        assert!(Settings::from_json_str(r#"{ "diff_wrap": "yes" }"#).is_err());

        let dir =
            std::env::temp_dir().join(format!("micro-ide-diff-wrap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        assert!(!app.diff_wrap);
        assert!(!app.settings.diff_wrap);

        app.execute_palette_action(PaletteAction::ToggleDiffWrap);
        assert!(app.diff_wrap);
        assert!(app.settings.diff_wrap);
        let persisted = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(persisted.diff_wrap);

        app.execute_palette_action(PaletteAction::ToggleDiffWrap);
        assert!(!app.diff_wrap);
        assert!(!app.settings.diff_wrap);
        let persisted = Settings::load_from_file(&settings_path).unwrap().0;
        assert!(!persisted.diff_wrap);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_passthrough_toggles_focuses_agent_and_resets_when_panel_hidden() {
        let mut app = test_app();
        app.agent_panel_open = false;
        app.focus = Focus::Files;
        assert!(!app.agent_passthrough);

        // Toggling ON opens the Agent panel if hidden and focuses Focus::Agent.
        app.execute_palette_action(PaletteAction::ToggleAgentPassthrough);
        assert!(app.agent_passthrough);
        assert!(app.agent_panel_open);
        assert_eq!(app.focus, Focus::Agent);
        assert!(app.status_msg.contains("Agent passthrough: ON"));

        // Toggling OFF restores IDE shortcuts.
        app.execute_palette_action(PaletteAction::ToggleAgentPassthrough);
        assert!(!app.agent_passthrough);
        assert!(app.status_msg.contains("Agent passthrough: OFF"));

        // Hiding the Agent panel while passthrough is ON disables passthrough.
        app.toggle_agent_passthrough();
        assert!(app.agent_passthrough);
        app.toggle_agent_panel();
        assert!(!app.agent_panel_open);
        assert!(!app.agent_passthrough);
    }

    #[test]
    fn agent_passthrough_shortcut_parses_and_status_bar_reflects_mode() {
        let defaults = ShortcutsConfig::from_json_val(ShortcutsConfig::default_json()).unwrap();
        assert_eq!(
            defaults.toggle_agent_passthrough.primary_display(),
            format!("{}+A", ALT_MOD_LABEL)
        );
        assert!(
            defaults
                .toggle_agent_passthrough
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT))
        );

        let custom =
            ShortcutsConfig::from_json_val(r#"{"toggle_agent_passthrough": "F11"}"#).unwrap();
        assert_eq!(custom.toggle_agent_passthrough.primary_display(), "F11");

        let theme = Theme::default();
        let line_text = |focus: Focus, pass: bool, running: bool, editing: bool| -> String {
            super::format_status_bar_right(&defaults, &theme, focus, pass, running, editing, false)
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };

        let normal_text = line_text(Focus::Files, false, false, false);
        assert!(normal_text.contains("Enter Edit"));
        assert!(normal_text.contains("r Revert"));
        assert!(normal_text.contains(&format!("{} Revert All", super::REVERT_ALL_SHORTCUT)));
        assert!(normal_text.contains("Palette"));
        assert!(!normal_text.contains("Quit"));
        assert!(!normal_text.contains("PASSTHROUGH ON"));

        let agent_idle = line_text(Focus::Agent, false, false, false);
        assert!(agent_idle.contains("Enter Launch"));
        assert!(agent_idle.contains("n New"));
        assert!(agent_idle.contains("r Resume"));
        assert!(agent_idle.contains("Queue"));
        assert!(agent_idle.contains("Palette"));

        let agent_running = line_text(Focus::Agent, false, true, false);
        assert!(agent_running.contains(&format!("{}+A Passthrough", ALT_MOD_LABEL)));
        assert!(agent_running.contains("Palette"));

        let queue_list = line_text(Focus::AgentQueue, false, false, false);
        assert!(queue_list.contains("a Add"));
        assert!(queue_list.contains("d Del"));
        assert!(queue_list.contains("Palette"));

        let queue_edit = line_text(Focus::AgentQueue, false, false, true);
        assert!(queue_edit.contains("Enter Save"));
        assert!(queue_edit.contains("Esc Cancel"));

        let pass_text = line_text(Focus::Agent, true, true, false);
        assert!(pass_text.contains("PASSTHROUGH ON"));
        assert!(pass_text.contains(&format!("{}+A Exit", ALT_MOD_LABEL)));

        // When passthrough is enabled but another panel has focus, IDE shortcuts & status bar remain active.
        let unfocused_pass = line_text(Focus::Files, true, true, false);
        assert!(!unfocused_pass.contains("PASSTHROUGH ON"));
        assert!(unfocused_pass.contains("Palette"));

        let mut app = test_app();
        app.agent_passthrough = true;
        app.focus = Focus::Agent;
        assert!(app.is_agent_passthrough_active());
        app.set_focus(Focus::Files);
        assert!(!app.is_agent_passthrough_active());
        assert!(app.agent_passthrough);

        // Shortcut is contextual to Focus::Agent (regardless of whether an agent is running).
        let alt_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT);
        app.agent_active_launcher = None;
        for focus in [
            Focus::Files,
            Focus::History,
            Focus::Diff,
            Focus::Term,
            Focus::RemoteTerm,
            Focus::AgentQueue,
        ] {
            app.focus = focus;
            assert!(!app.matches_agent_passthrough_shortcut_ct(&alt_a));
            assert_eq!(
                app.contextual_palette_shortcut(PaletteAction::ToggleAgentPassthrough, ""),
                ""
            );
        }
        app.focus = Focus::Agent;
        assert!(app.matches_agent_passthrough_shortcut_ct(&alt_a));
        assert!(
            !app.contextual_palette_shortcut(PaletteAction::ToggleAgentPassthrough, "")
                .is_empty()
        );
    }

    #[test]
    fn pty_scrollback_and_mouse_scroll_modes() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);
        impl Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let shared = SharedBuf::default();
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(Box::new(shared.clone())));
        let parser = Arc::new(Mutex::new(new_vt100_parser(4, 20, 100)));
        {
            let mut p = parser.lock().unwrap();
            for i in 1..=10 {
                p.process(format!("line {i}\r\n").as_bytes());
            }
        }

        let area = Rect::new(10, 5, 20, 4);
        // 1. Normal screen: scrolling up adjusts vt100 scrollback and hides cursor.
        scroll_pty_mouse(&parser, &writer, true, 3, (area).into(), 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
        {
            let backend = TestBackend::new(20, 4);
            let mut terminal = Terminal::new(backend).unwrap();
            let p = parser.lock().unwrap();
            terminal
                .draw(|f| {
                    render_pty_screen(
                        f,
                        f.area(),
                        p.screen(),
                        false,
                        true,
                        ratatui::style::Color::DarkGray,
                    );
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            // When scrolled back, live cursor must not be drawn.
            assert_ne!(buf[(0, 3)].bg, ratatui::style::Color::DarkGray);
        }

        scroll_pty_mouse(&parser, &writer, false, 2, (area).into(), 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 1);
        scroll_pty_mouse(&parser, &writer, false, 5, (area).into(), 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);

        // 2. Alternate screen without mouse protocol sends Up/Down arrow keys.
        parser.lock().unwrap().process(b"\x1b[?1049h");
        scroll_pty_mouse(&parser, &writer, true, 2, (area).into(), 12, 6);
        assert_eq!(shared.0.lock().unwrap().as_slice(), b"\x1b[A\x1b[A");
        shared.0.lock().unwrap().clear();

        // 3. Mouse protocol enabled (SGR): forwards SGR wheel sequence with relative coords.
        parser.lock().unwrap().process(b"\x1b[?1000h\x1b[?1006h");
        scroll_pty_mouse(&parser, &writer, false, 3, (area).into(), 12, 6);
        assert_eq!(shared.0.lock().unwrap().as_slice(), b"\x1b[<65;3;2M");
    }

    #[test]
    fn agent_resume_last_conversation_setting_and_command_resolution() {
        let defaults = Settings::default();
        assert_eq!(defaults.agent_launchers.len(), 5);
        assert!(
            defaults
                .agent_launchers
                .iter()
                .all(|l| l.active && l.auto_resume)
        );
        let parsed_defaults = Settings::from_json_str(Settings::default_json()).unwrap();
        assert_eq!(parsed_defaults.agent_launchers, defaults.agent_launchers);

        assert_eq!(
            super::resolve_agent_launch_command("claude", true),
            "claude --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("/usr/local/bin/agy --model pro", true),
            "/usr/local/bin/agy --model pro --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("opencode", true),
            "opencode --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("opencode -s abc", true),
            "opencode -s abc"
        );
        assert_eq!(
            super::resolve_agent_launch_command("pi", true),
            "pi --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("pi --no-session", true),
            "pi --no-session"
        );
        assert_eq!(
            super::resolve_agent_launch_command("claude --resume abc", true),
            "claude --resume abc"
        );
        assert_eq!(
            super::resolve_agent_launch_command("codex", true),
            "codex resume --last"
        );
        assert_eq!(
            super::resolve_agent_launch_command("codex resume --all", true),
            "codex resume --all"
        );
        assert_eq!(
            super::resolve_agent_launch_command("my-custom-agent", true),
            "my-custom-agent"
        );
        assert_eq!(
            super::resolve_agent_launch_command("claude", false),
            "claude"
        );
        assert_eq!(super::resolve_agent_launch_command("codex", false), "codex");
        assert_eq!(
            super::resolve_agent_launch_command("opencode", false),
            "opencode"
        );
        assert_eq!(super::resolve_agent_launch_command("pi", false), "pi");

        let mut app = App::new();
        app.request_launch_agent(0);
        assert_eq!(app.agent_pending_launch, Some((0, None)));
        app.request_launch_agent_with_resume(0, Some(false));
        assert_eq!(app.agent_pending_launch, Some((0, Some(false))));
        app.request_launch_agent_with_resume(0, Some(true));
        assert_eq!(app.agent_pending_launch, Some((0, Some(true))));

        // Inactive launchers cannot be launched.
        app.settings.agent_launchers[0].active = false;
        app.agent_pending_launch = None;
        app.request_launch_agent(0);
        assert_eq!(app.agent_pending_launch, None);
    }

    #[test]
    fn migrate_settings_json_removes_deprecated_and_adds_launcher_fields() {
        let legacy = r#"{
  "tab_size": 4,
  "agent_resume_last_conversation": false,
  "agent_launchers": [
    { "name": "Claude", "command": "claude" },
    { "name": "Codex", "command": "codex", "auto_resume": true }
  ]
}"#;
        let migrated =
            migrate_settings_json(legacy, Settings::default_json(), true).unwrap();
        let parsed = Settings::from_json_str(&migrated).unwrap();
        assert_eq!(parsed.tab_size, 4);
        assert_eq!(
            parsed.agent_launchers,
            vec![
                AgentLauncher {
                    name: "Claude".into(),
                    command: "claude".into(),
                    active: true,
                    auto_resume: false,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "Codex".into(),
                    command: "codex".into(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
            ]
        );
        assert!(!migrated.contains("agent_resume_last_conversation"));
        assert!(migrate_settings_json(&migrated, Settings::default_json(), true).is_none());
    }

    #[test]
    fn agent_launcher_availability_checks_paths_and_commands() {
        assert_eq!(
            extract_agent_executable("FOO=1 BAR=baz \"/tmp/my agent\" --flag").as_deref(),
            Some("/tmp/my agent")
        );
        assert_eq!(
            extract_agent_executable("claude --model sonnet").as_deref(),
            Some("claude")
        );
        assert_eq!(extract_agent_executable("   "), None);

        let dir =
            std::env::temp_dir().join(format!("micro-ide-agent-avail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let exec_path = dir.join("fake agent");
        std::fs::write(&exec_path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&exec_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&exec_path, perms).unwrap();
        }

        let non_exec_path = dir.join("not-exec");
        std::fs::write(&non_exec_path, "text").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&non_exec_path).unwrap().permissions();
            perms.set_mode(0o644);
            std::fs::set_permissions(&non_exec_path, perms).unwrap();
        }

        let missing_path = dir.join("does-not-exist");
        let launchers = vec![
            AgentLauncher {
                name: "ExecPath".into(),
                command: format!("\"{}\" --flag", exec_path.display()),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
            AgentLauncher {
                name: "MissingPath".into(),
                command: missing_path.display().to_string(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
            AgentLauncher {
                name: "MissingCmd".into(),
                command: "definitely_nonexistent_agent_binary_xyz_123".into(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
            AgentLauncher {
                name: "NonExec".into(),
                command: non_exec_path.display().to_string(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
        ];

        let avail = super::check_agent_launchers_available(&launchers);
        assert!(avail[0]);
        assert!(!avail[1]);
        assert!(!avail[2]);
        #[cfg(unix)]
        assert!(!avail[3]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_panel_width_override_uses_launcher_width_when_active() {
        let mut app = test_app();
        app.settings.agent_panel_width_percent = 32;
        app.settings.agent_launchers[0].width_percent = None;
        app.settings.agent_launchers[1].width_percent = Some(55);

        // No active agent -> default width
        assert_eq!(app.effective_agent_panel_width_percent(), 32);

        // Active launcher without override -> default width
        app.agent_active_launcher = Some(0);
        assert_eq!(app.effective_agent_panel_width_percent(), 32);

        // Active launcher with override -> overridden width
        app.agent_active_launcher = Some(1);
        assert_eq!(app.effective_agent_panel_width_percent(), 55);

        // Stopped agent -> back to default width
        app.agent_active_launcher = None;
        assert_eq!(app.effective_agent_panel_width_percent(), 32);

        // Body width helper reflects override width
        let w_default = super::compute_agent_panel_body_width(200, 32, AgentPanelPosition::Right);
        let w_override = super::compute_agent_panel_body_width(200, 55, AgentPanelPosition::Right);
        assert!(w_override > w_default);
        assert_eq!(w_default, 61);
        assert_eq!(w_override, 107);
    }

    #[test]
    fn agent_launcher_two_line_layout_and_truncation() {
        let theme = Settings::default().theme;
        let launcher = AgentLauncher {
            name: "Claude Code".into(),
            command: "claude --dangerously-skip-permissions".into(),
            active: true,
            auto_resume: false,
            width_percent: None,
        };

        let line_text = |line: &ratatui::text::Line<'_>| -> String {
            line.spans.iter().map(|s| s.content.as_ref()).collect()
        };

        // Full width: title + tags on line 1, indented command without parentheses on line 2
        let full_unselected =
            super::build_agent_launcher_lines(0, &launcher, false, false, 80, &theme);
        assert_eq!(full_unselected.len(), 2);
        assert_eq!(
            line_text(&full_unselected[0]),
            "[1] Claude Code  [no-resume]  [not found]"
        );
        assert_eq!(
            line_text(&full_unselected[1]),
            "    claude --dangerously-skip-permissions"
        );

        let full_selected =
            super::build_agent_launcher_lines(0, &launcher, false, true, 80, &theme);
        assert_eq!(line_text(&full_selected[0]), line_text(&full_unselected[0]));
        assert_eq!(line_text(&full_selected[1]), line_text(&full_unselected[1]));

        // Narrow width: both lines truncated at the end with ellipsis, matching between selected and unselected
        let narrow_unselected =
            super::build_agent_launcher_lines(0, &launcher, false, false, 20, &theme);
        let narrow_selected =
            super::build_agent_launcher_lines(0, &launcher, false, true, 20, &theme);
        assert_eq!(line_text(&narrow_unselected[0]), "[1] Claude Code  [n…");
        assert_eq!(line_text(&narrow_unselected[1]), "    claude --danger…");
        assert_eq!(
            line_text(&narrow_selected[0]),
            line_text(&narrow_unselected[0])
        );
        assert_eq!(
            line_text(&narrow_selected[1]),
            line_text(&narrow_unselected[1])
        );
    }

    #[test]
    fn agent_queue_scroll_offset_clamps_after_removing_items() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::widgets::{List, ListItem};

        let items: Vec<ListItem> = (1..=6)
            .map(|i| ListItem::new(format!("{i}. item")))
            .collect();
        assert_eq!(super::max_list_offset(&items, 4), 2);
        assert_eq!(super::max_list_offset(&items[..3], 4), 0);

        let multi_line = vec![
            ListItem::new("1. a"),
            ListItem::new("2. b"),
            ListItem::new("3. c\nd\ne"),
        ];
        assert_eq!(super::max_list_offset(&multi_line, 4), 1);

        // Simulate a 4-row queue scrolled to offset=3, then removing the bottom item so 5 remain.
        let mut state = ratatui::widgets::ListState::default();
        *state.offset_mut() = 3;
        state.select(Some(4));
        let remaining: Vec<ListItem> = (1..=5)
            .map(|i| ListItem::new(format!("{i}. item")))
            .collect();
        let max_offset = super::max_list_offset(&remaining, 4);
        assert_eq!(max_offset, 1);
        *state.offset_mut() = state.offset().min(max_offset);

        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                f.render_stateful_widget(List::new(remaining), f.area(), &mut state);
            })
            .unwrap();

        assert_eq!(state.offset(), 1);
        let buf = terminal.backend().buffer();
        let row3: String = (0..20).map(|x| buf[(x, 3)].symbol()).collect();
        assert!(
            row3.starts_with("5. item"),
            "expected no blank bottom row, got: {row3:?}"
        );
    }

    #[test]
    fn remote_local_terminal_palette_prioritizes_back_to_remote_list() {
        let mut app = test_app();
        app.focus = Focus::RemoteTerm;
        app.remote_term_state = super::RemoteTermState::Selecting;

        let selecting_entries = app.context_palette_entries();
        assert_eq!(selecting_entries[0].action, PaletteAction::ReloadSshHosts);
        assert_eq!(selecting_entries[0].shortcut, "r");
        assert_eq!(
            selecting_entries[1].action,
            PaletteAction::ToggleTermMaximize
        );

        app.remote_term_state = super::RemoteTermState::Connected {
            host: "prod".into(),
        };
        let connected_entries = app.context_palette_entries();
        assert_eq!(
            connected_entries[0].action,
            PaletteAction::ToggleTermMaximize
        );
        assert_eq!(
            connected_entries[1].action,
            PaletteAction::DisconnectRemoteTerm
        );

        app.remote_term_state = super::RemoteTermState::Local;
        let local_entries = app.context_palette_entries();
        assert_eq!(local_entries[0].action, PaletteAction::BackToRemoteList);
        assert_eq!(local_entries[0].label, "Terminal: Back to Remote List");

        app.execute_palette_action(PaletteAction::BackToRemoteList);
        assert!(app.remote_pending_disconnect);
    }

    #[test]
    fn agent_queue_expands_only_selected_item_and_maps_rows() {
        let theme = Theme::default();
        let queue = vec![
            "alpha beta gamma delta epsilon".to_string(),
            "second long message that should stay truncated".to_string(),
            "third item".to_string(),
        ];
        // list_width=18 => content_width=16, prefix="[1] " (4 chars) => body_width=12
        let items = super::build_agent_queue_list_items(
            &queue,
            &super::AgentQueueListParams {
                sel: 0,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
                edit_selection: None,
                list_width: 18,
                list_height: 5,
                q_active: true,
                theme: &theme,
            },
        );
        assert!(items[0].height() >= 2);
        assert_eq!(items[1].height(), 1);
        assert_eq!(items[2].height(), 1);

        let heights: Vec<u16> = items.iter().map(|it| it.height() as u16).collect();
        // Item 0 occupies rows 0..heights[0], item 1 is at heights[0], item 2 is at heights[0]+1.
        assert_eq!(super::queue_item_index_at_row(0, &heights, 0), Some(0));
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] - 1),
            Some(0)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0]),
            Some(1)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] + 1),
            Some(2)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] + 2),
            None
        );

        // max_list_offset accounts for the expanded selected item's height.
        let items_sel_last = super::build_agent_queue_list_items(
            &queue,
            &super::AgentQueueListParams {
                sel: 2,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
                edit_selection: None,
                list_width: 18,
                list_height: 5,
                q_active: true,
                theme: &theme,
            },
        );
        assert_eq!(items_sel_last[0].height(), 1);
        assert_eq!(items_sel_last[2].height(), 1);
        assert_eq!(super::max_list_offset(&items, 3), 1);

        // A selected item longer than list_height is capped to list_height so Ratatui List never drops it.
        let long_queue = vec![
            "short".to_string(),
            "one two three four five six seven eight nine ten eleven twelve".to_string(),
        ];
        let capped_items = super::build_agent_queue_list_items(
            &long_queue,
            &super::AgentQueueListParams {
                sel: 1,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
                edit_selection: None,
                list_width: 18,
                list_height: 2,
                q_active: true,
                theme: &theme,
            },
        );
        assert_eq!(capped_items[1].height(), 2);
        let backend = ratatui::backend::TestBackend::new(18, 2);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mut state = ratatui::widgets::ListState::default();
        state.select(Some(1));
        terminal
            .draw(|f| {
                f.render_stateful_widget(
                    ratatui::widgets::List::new(capped_items).highlight_symbol("› "),
                    f.area(),
                    &mut state,
                );
            })
            .unwrap();
        let row0: String = (0..18)
            .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
            .collect();
        assert!(row0.starts_with("› [2] one"), "got: {row0:?}");

        // desired_agent_queue_height grows when the selected item wraps, and clamps to max_queue_h.
        let single_short = vec!["short".to_string()];
        assert_eq!(
            super::desired_agent_queue_height(&single_short, 0, None, 18, 20),
            3 // 2 (border+header) + 1 line
        );
        let single_long = vec!["alpha beta gamma delta epsilon zeta".to_string()];
        // width=18 -> body_width=12 -> wraps to 3 lines => 2 + 3 = 5
        assert_eq!(
            super::desired_agent_queue_height(&single_long, 0, None, 18, 20),
            5
        );
        // Clamps to agent_inner_height.saturating_sub(4).max(3) when panel is short.
        assert_eq!(
            super::desired_agent_queue_height(&single_long, 0, None, 18, 7),
            3
        );

        // Pressing '2' in AgentQueue selects and inserts item #2 into the agent input.
        let mut app = test_app();
        app.focus = Focus::AgentQueue;
        app.agent_active_launcher = Some(0);
        app.agent_queue = vec!["first".to_string(), "second".to_string()];
        app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        let pending = app.agent_queue_pending_send.as_ref().unwrap();
        assert_eq!(pending.text, "second");
        assert!(!pending.submit);
        assert_eq!(app.agent_queue, vec!["first".to_string()]);
        assert_eq!(app.focus, Focus::Agent);
    }

    #[test]
    fn branch_diff_preview_in_files_and_history_context_palette() {
        use super::{
            BranchDiffFocus, BranchDiffModalMode, BranchDiffModalState, DiffPreviewSource,
        };
        let mut app = test_app();

        app.focus = Focus::Files;
        let files_entries = app.context_palette_entries();
        assert!(
            files_entries
                .iter()
                .take(8)
                .any(|e| e.action == PaletteAction::BranchDiffPreview),
            "BranchDiffPreview should be prioritized in Files context palette"
        );

        app.focus = Focus::History;
        let history_entries = app.context_palette_entries();
        assert!(
            history_entries
                .iter()
                .take(8)
                .any(|e| e.action == PaletteAction::BranchDiffPreview),
            "BranchDiffPreview should be prioritized in History context palette"
        );

        app.focus = Focus::Diff;
        let diff_entries = app.context_palette_entries();
        assert!(
            diff_entries
                .iter()
                .take(8)
                .any(|e| e.action == PaletteAction::BranchDiffPreview),
            "BranchDiffPreview should be prioritized in Diff context palette"
        );

        app.branch_diff_modal = Some(BranchDiffModalState {
            source: DiffPreviewSource::BranchVsTarget,
            current_branch: "feature".to_string(),
            target_branch: "main".to_string(),
            files: Vec::new(),
            selected_file: 0,
            focus: BranchDiffFocus::Files,
            diff_scroll_y: 0,
            diff_scroll_x: 0,
            diff_wrap: false,
            total_insertions: 0,
            total_deletions: 0,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            files_list_state: ListSelection::default(),
            error: None,
            mode: BranchDiffModalMode::View,
        });
        let modal_entries = app.context_palette_entries();
        assert!(
            modal_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffChangeTarget)
        );
        assert!(
            modal_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffClose)
        );

        if let Some(ref mut modal) = app.branch_diff_modal {
            modal.mode = BranchDiffModalMode::SelectTarget {
                query: "ma".to_string(),
                branches: vec!["main".to_string(), "dev".to_string()],
                selected: 0,
            };
        }
        let target_entries = app.context_palette_entries();
        assert!(
            target_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffTargetConfirm)
        );
        assert_eq!(
            BranchDiffModalState::filtered_target_branches(
                "ma",
                &["main".to_string(), "dev".to_string()]
            ),
            vec![&"main".to_string()]
        );
    }

    #[test]
    fn build_branch_diff_modal_state_groups_commits_and_switches_target() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-branch-diff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

        // Commit 1 on main
        std::fs::write(dir.join("base.txt"), "line1\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("base.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();
        repo.branch("main", &c1, true).unwrap();
        repo.set_head("refs/heads/main").unwrap();

        // Create branch 'dev' at c1 + one extra file 'dev.txt'
        repo.branch("dev", &c1, false).unwrap();
        repo.set_head("refs/heads/dev").unwrap();
        std::fs::write(dir.join("dev.txt"), "dev\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("dev.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let c_dev_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "dev commit", &tree, &[&c1])
            .unwrap();
        let c_dev = repo.find_commit(c_dev_oid).unwrap();

        // Create 'feature' from 'dev' with 2 commits
        repo.branch("feature", &c_dev, false).unwrap();
        repo.set_head("refs/heads/feature").unwrap();
        std::fs::write(dir.join("feat.txt"), "hello\nworld\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("feat.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let c_f1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "feat 1", &tree, &[&c_dev])
            .unwrap();
        let c_f1 = repo.find_commit(c_f1_oid).unwrap();

        std::fs::write(dir.join("base.txt"), "line1\nline2\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("base.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "feat 2", &tree, &[&c_f1])
            .unwrap();

        let settings = Settings::default();

        // Compare feature vs main: should include base.txt (M), dev.txt (A), feat.txt (A)
        let vs_main = super::build_branch_diff_modal_state(&repo, "main", &settings);
        assert!(vs_main.error.is_none());
        assert_eq!(vs_main.current_branch, "feature");
        assert_eq!(vs_main.target_branch, "main");
        assert_eq!(vs_main.files.len(), 3);
        assert!(
            vs_main
                .files
                .iter()
                .any(|f| f.path == "base.txt" && f.badge == 'M')
        );
        assert!(
            vs_main
                .files
                .iter()
                .any(|f| f.path == "dev.txt" && f.badge == 'A')
        );
        assert!(
            vs_main
                .files
                .iter()
                .any(|f| f.path == "feat.txt" && f.badge == 'A')
        );
        assert!(vs_main.total_insertions >= 4);

        // Switch target to dev: should only include base.txt (M) and feat.txt (A)
        // Add a whitespace-only change to verify parity with compute_parent_diff_stats.
        std::fs::write(dir.join("base.txt"), "line1 \nline2\n").unwrap();
        let parent_stats = compute_parent_diff_stats(&repo).unwrap();
        let vs_dev =
            super::build_branch_diff_modal_state(&repo, &parent_stats.base_branch, &settings);
        assert!(vs_dev.error.is_none());
        assert_eq!(vs_dev.target_branch, "dev");
        assert_eq!(vs_dev.files.len(), parent_stats.files_changed);
        assert_eq!(vs_dev.total_insertions, parent_stats.stats.insertions);
        assert_eq!(vs_dev.total_deletions, parent_stats.stats.deletions);
        assert!(
            vs_dev
                .files
                .iter()
                .any(|f| f.path == "base.txt" && f.badge == 'M')
        );
        assert!(
            vs_dev
                .files
                .iter()
                .any(|f| f.path == "feat.txt" && f.badge == 'A')
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_branch_diff_modal_skips_modal_and_sets_status_when_no_changes() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro_ide_branch_diff_empty_{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let repo = Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();
        std::fs::write(dir.join("base.txt"), "line1\n").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("base.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();
        repo.branch("main", &c1, true).unwrap();
        repo.set_head("refs/heads/main").unwrap();

        let mut app = test_app();
        app.open_branch_diff_modal_for_repo(&repo);
        assert!(app.branch_diff_modal.is_none());
        assert_eq!(app.status_msg, "No changes vs main");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changing_panel_clears_status_msg() {
        let mut app = test_app();
        app.focus = Focus::Files;
        app.status_msg = "Copied something".into();

        // Focusing the same panel preserves status_msg.
        app.set_focus(Focus::Files);
        assert_eq!(app.status_msg, "Copied something");

        // Changing panel clears status_msg.
        app.set_focus(Focus::Diff);
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!(app.status_msg, "");

        // focus_next / focus_prev clear status_msg on panel change.
        app.status_msg = "Diff wrap: ON".into();
        app.focus_next();
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.status_msg, "");

        app.status_msg = "Ran in local terminal".into();
        app.focus_prev();
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!(app.status_msg, "");

        // Global focus shortcut clears status_msg when switching panels.
        app.status_msg = "Stale message".into();
        let f1 = KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE);
        assert!(app.handle_global_focus_shortcut_ct(&f1));
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.status_msg, "");

        // Switching to History shows commit status, and leaving History clears it.
        app.history.push(super::HistoryEntry {
            hash: "1234567890abcdef".into(),
            summary: "feat: test commit".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        });
        app.selected_history = 0;
        app.status_msg = "Old terminal message".into();
        let f4 = KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE);
        assert!(app.handle_global_focus_shortcut_ct(&f4));
        assert_eq!(app.focus, Focus::History);
        assert_eq!(app.status_msg, "main · 2026-01-01 · Tester");

        app.focus_next();
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!(app.status_msg, "");
    }

    #[test]
    fn format_terminal_title_uses_folder_or_root() {
        assert_eq!(
            super::format_terminal_title(Path::new("/tmp/my-repo")),
            "micro-ide — my-repo"
        );
        assert_eq!(
            super::format_terminal_title(Path::new("/")),
            "micro-ide — /"
        );
    }

    #[test]
    fn format_osc7_sequence_percent_encodes_path() {
        assert_eq!(
            super::format_osc7_sequence(Path::new("/Users/test/my repo"), "localhost"),
            "\x1b]7;file://localhost/Users/test/my%20repo\x07"
        );
    }

    #[test]
    fn settings_validation_reports_line_numbers_and_unknown_keys() {
        let json =
            "{\n  \"tab_size\": 4,\n  \"agent_panel_opn\": true,\n  \"insert_spaces\": \"yes\"\n}";
        let errs = Settings::validate_json_str(json);
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].line, 3);
        assert!(errs[0].is_unknown_key);
        assert!(errs[0].message.contains("agent_panel_open"));
        assert_eq!(errs[1].line, 4);
        assert!(!errs[1].is_unknown_key);

        let parse_err = Settings::from_json_str(json).err().unwrap();
        assert!(parse_err.starts_with("L4:"), "got: {parse_err}");
    }

    #[test]
    fn settings_load_from_file_warns_with_line_number_for_unknown_key() {
        let dir = std::env::temp_dir().join(format!(
            "micro-ide-settings-warn-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("settings.json");
        std::fs::write(&path, "{\n  \"tab_size\": 2,\n  \"unknown_opt\": 1\n}").unwrap();
        let (settings, warn) = Settings::load_from_file(&path).unwrap();
        assert_eq!(settings.tab_size, 2);
        let warn_msg = warn.expect("expected warning for unknown key");
        assert!(warn_msg.contains("L3:"), "got: {warn_msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_editor_validates_live_and_blocks_invalid_save() {
        let dir = std::env::temp_dir().join(format!(
            "micro-ide-settings-editor-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let settings_path = dir.join("settings.json");
        let original = "{\n  \"tab_size\": 2\n}\n";
        std::fs::write(&settings_path, original).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        app.open_editor(
            settings_path.to_string_lossy().to_string(),
            "{\n  \"tab_size\": 2,\n  \"tab_sze\": 4\n}\n".to_string(),
        );
        assert_eq!(app.editor_validation_errors.len(), 1);
        assert_eq!(app.editor_validation_errors[0].line, 3);

        app.save_and_close_editor(&settings_path.to_string_lossy());
        assert!(app.editing_file.is_some(), "should stay open on error");
        assert!(app.status_msg.contains("L3:"), "got: {}", app.status_msg);
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), original);

        app.editor_buf = "{\n  \"tab_size\": 4\n}\n".to_string();
        app.refresh_editor_validation();
        assert!(app.editor_validation_errors.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layered_settings_reads_local_then_global_then_default_and_tags_errors() {
        let dir = std::env::temp_dir().join(format!(
            "micro-ide-layered-settings-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let global_path = dir.join("global.json");
        let local_path = dir.join("local.json");

        // Global sets tab_size=6 and diff_wrap=true; local overrides only tab_size=8.
        // diff_context_lines is absent in both -> uses Settings::default() (3).
        std::fs::write(
            &global_path,
            "{\n  \"tab_size\": 6,\n  \"diff_wrap\": true,\n  \"unknown_g\": 1\n}\n",
        )
        .unwrap();
        std::fs::write(
            &local_path,
            "{\n  \"tab_size\": 8,\n  \"unknown_l\": 2\n}\n",
        )
        .unwrap();

        let (loaded, warn) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(loaded.tab_size, 8);
        assert!(loaded.diff_wrap);
        assert_eq!(
            loaded.diff_context_lines,
            Settings::default().diff_context_lines
        );
        let warn_msg = warn.expect("expected warnings from both global and local");
        assert!(warn_msg.contains("[global]"), "got: {warn_msg}");
        assert!(warn_msg.contains("[local]"), "got: {warn_msg}");
        assert!(warn_msg.contains("L4:"), "got: {warn_msg}");
        assert!(warn_msg.contains("L3:"), "got: {warn_msg}");

        // Invalid value in global still loads local & reports [global] error with line number
        std::fs::write(&global_path, "{\n  \"tab_size\": \"bad\"\n}\n").unwrap();
        std::fs::write(&local_path, "{\n  \"diff_wrap\": true\n}\n").unwrap();
        let (loaded2, warn2) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert!(loaded2.diff_wrap);
        let w2 = warn2.expect("expected global error warning");
        assert!(w2.contains("[global]"), "got: {w2}");
        assert!(w2.contains("L2:"), "got: {w2}");

        // Invalid value in local returns Err tagged with [local]
        std::fs::write(&local_path, "{\n  \"diff_wrap\": \"nope\"\n}\n").unwrap();
        let err = super::load_settings_with_global_projects(&local_path, &global_path)
            .err()
            .unwrap();
        assert!(err.contains("[local]"), "got: {err}");
        assert!(err.contains("L2:"), "got: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_local_settings_file_creates_minimal_empty_object() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-local-empty-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let local_path = dir.join(".micro-ide/settings.json");
        super::ensure_local_settings_file(&local_path);
        let content = std::fs::read_to_string(&local_path).unwrap();
        assert_eq!(content, "{\n}\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_commit_body_indicator_and_modal_load_on_demand() {
        let dir = std::env::temp_dir().join(format!(
            "micro_ide_commit_msg_modal_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();
        let tree_oid = {
            let mut idx = repo.index().unwrap();
            idx.write_tree().unwrap()
        };
        let tree = repo.find_tree(tree_oid).unwrap();

        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "feat: single line", &tree, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();
        let full_msg = "fix: multi-line commit\n\nFirst body paragraph.\nSecond body line.";
        repo.commit(Some("HEAD"), &sig, &sig, full_msg, &tree, &[&c1])
            .unwrap();

        let (entries, _, _) = get_git_history_from_repo(&repo, 10, false);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].summary, "fix: multi-line commit");
        assert!(entries[0].has_body);
        assert_eq!(entries[1].summary, "feat: single line");
        assert!(!entries[1].has_body);

        let theme = Theme::default();
        assert!(
            super::format_history_line(&entries[0], &theme)
                .to_string()
                .ends_with(" …")
        );
        assert!(
            !super::format_history_line(&entries[1], &theme)
                .to_string()
                .ends_with(" …")
        );
        let selected_lines = super::format_history_selected_lines(&entries[0], &theme, 40, true);
        assert!(
            selected_lines
                .last()
                .is_some_and(|l| l.to_string().ends_with(" …"))
        );

        let mut app = App::new();
        app.history = entries;
        app.selected_history = 0;
        assert!(app.commit_detail_modal.is_none());

        app.open_commit_detail_modal_from_repo(&repo);
        let modal = app.commit_detail_modal.as_ref().expect("modal opened");
        assert_eq!(modal.message, full_msg);
        assert_eq!(modal.author, "Tester");
        assert!(modal.wrap);
        assert_eq!(modal.scroll_y, 0);
        assert_eq!(modal.scroll_x, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_diff_vs_parent_and_root_commit() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro_ide_commit_parent_diff_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let tree1_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("a.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree1 = repo.find_tree(tree1_oid).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "init", &tree1, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();

        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new file\n").unwrap();
        let tree2_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("a.txt")).unwrap();
            idx.add_path(std::path::Path::new("b.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree2 = repo.find_tree(tree2_oid).unwrap();
        let c2_oid = repo
            .commit(
                Some("HEAD"),
                &sig,
                &sig,
                "update a and add b",
                &tree2,
                &[&c1],
            )
            .unwrap();

        let settings = Settings::default();

        // Second commit vs its parent
        let c2_modal =
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(c2_modal.error.is_none());
        assert_eq!(
            c2_modal.source,
            super::DiffPreviewSource::CommitVsParent {
                hash: c2_oid.to_string()
            }
        );
        assert_eq!(c2_modal.files.len(), 2);
        assert!(
            c2_modal
                .files
                .iter()
                .any(|f| f.path == "a.txt" && f.badge == 'M')
        );
        assert!(
            c2_modal
                .files
                .iter()
                .any(|f| f.path == "b.txt" && f.badge == 'A')
        );

        // Root commit (no parent)
        let c1_modal =
            super::build_commit_parent_diff_modal_state(&repo, &c1_oid.to_string(), &settings);
        assert!(c1_modal.error.is_none());
        assert_eq!(c1_modal.files.len(), 1);
        assert_eq!(c1_modal.files[0].path, "a.txt");
        assert_eq!(c1_modal.files[0].badge, 'A');

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_compare_with_working_tree_includes_later_commits_and_uncommitted_edits() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro_ide_commit_wt_diff_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

        std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
        let tree1_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("a.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree1 = repo.find_tree(tree1_oid).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "c1", &tree1, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();

        std::fs::write(dir.join("b.txt"), "from c2\n").unwrap();
        let tree2_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("b.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree2 = repo.find_tree(tree2_oid).unwrap();
        let c2_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "c2", &tree2, &[&c1])
            .unwrap();

        // Clean working tree vs HEAD (c2) has no changes
        let mut app = App::new();
        app.history = vec![
            super::HistoryEntry {
                hash: c2_oid.to_string(),
                summary: "c2".into(),
                has_body: false,
                branch: "main".into(),
                date: "2026-01-01 00:00".into(),
                author: "Tester".into(),
                location: super::CommitLocation::LocalOnly,
                on_current_branch: true,
            },
            super::HistoryEntry {
                hash: c1_oid.to_string(),
                summary: "c1".into(),
                has_body: false,
                branch: "main".into(),
                date: "2026-01-01 00:00".into(),
                author: "Tester".into(),
                location: super::CommitLocation::LocalOnly,
                on_current_branch: true,
            },
        ];
        app.selected_history = 0;
        app.open_commit_working_tree_diff_modal_for_repo(&repo);
        assert!(app.branch_diff_modal.is_none());
        assert!(app.status_msg.contains("No changes vs working tree"));

        // Add uncommitted modification to a.txt and untracked c.txt, then compare c1 vs working tree
        std::fs::write(dir.join("a.txt"), "v1\nedited\n").unwrap();
        std::fs::write(dir.join("c.txt"), "untracked\n").unwrap();

        app.selected_history = 1;
        app.open_commit_working_tree_diff_modal_for_repo(&repo);
        let modal = app.branch_diff_modal.as_ref().expect("modal opened");
        assert!(modal.error.is_none());
        assert_eq!(
            modal.source,
            super::DiffPreviewSource::CommitVsWorkingTree {
                hash: c1_oid.to_string()
            }
        );
        assert_eq!(modal.files.len(), 3);
        assert!(
            modal
                .files
                .iter()
                .any(|f| f.path == "a.txt" && f.badge == 'M')
        );
        assert!(
            modal
                .files
                .iter()
                .any(|f| f.path == "b.txt" && f.badge == 'A')
        );
        assert!(
            modal
                .files
                .iter()
                .any(|f| f.path == "c.txt" && f.badge == 'A')
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_context_palette_includes_commit_diff_actions_and_hides_target_picker() {
        use super::{
            BranchDiffFocus, BranchDiffModalMode, BranchDiffModalState, DiffPreviewSource,
        };

        let mut app = App::new();
        app.in_git_repo = true;
        app.history = vec![super::HistoryEntry {
            hash: "abcdef1234567".into(),
            summary: "init".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        }];
        app.focus = Focus::History;
        let history_entries = app.context_palette_entries();
        assert!(
            history_entries
                .iter()
                .take(10)
                .any(|e| e.action == PaletteAction::CommitDiffPreview)
        );
        assert!(
            history_entries
                .iter()
                .take(10)
                .any(|e| e.action == PaletteAction::CommitCompareWorkingTree)
        );

        app.branch_diff_modal = Some(BranchDiffModalState {
            source: DiffPreviewSource::CommitVsParent {
                hash: "abcdef1234567".to_string(),
            },
            current_branch: "abcdef1".to_string(),
            target_branch: "parent".to_string(),
            files: Vec::new(),
            selected_file: 0,
            focus: BranchDiffFocus::Files,
            diff_scroll_y: 0,
            diff_scroll_x: 0,
            diff_wrap: false,
            total_insertions: 0,
            total_deletions: 0,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            files_list_state: ListSelection::default(),
            error: None,
            mode: BranchDiffModalMode::View,
        });
        let modal_entries = app.context_palette_entries();
        assert!(
            !modal_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffChangeTarget)
        );
        assert!(
            modal_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffRefresh)
        );
    }

    #[test]
    fn commit_diff_and_compare_inherit_ignore_whitespace_and_title_indicator() {
        assert_eq!(
            super::diff_modal_title(
                &super::DiffPreviewSource::CommitVsParent {
                    hash: "1234567".into(),
                },
                "1234567",
                "parent",
                true,
            ),
            "COMMIT DIFF: 1234567 vs parent [ignore-ws]"
        );
        assert_eq!(
            super::diff_modal_title(
                &super::DiffPreviewSource::CommitVsWorkingTree {
                    hash: "1234567".into(),
                },
                "1234567",
                "working tree",
                false,
            ),
            "COMMIT DIFF: 1234567 vs working tree"
        );

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro_ide_commit_ws_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

        std::fs::write(dir.join("ws.txt"), "hello world\n").unwrap();
        let tree1_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("ws.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree1 = repo.find_tree(tree1_oid).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "c1", &tree1, &[])
            .unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();

        // Whitespace-only change in c2
        std::fs::write(dir.join("ws.txt"), "hello   world\n").unwrap();
        let tree2_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("ws.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree2 = repo.find_tree(tree2_oid).unwrap();
        let c2_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "ws only", &tree2, &[&c1])
            .unwrap();

        let mut settings = Settings {
            diff_ignore_whitespace: true,
            ..Settings::default()
        };
        let parent_ignored =
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(parent_ignored.error.is_none());
        assert_eq!(parent_ignored.total_insertions, 0);
        assert_eq!(parent_ignored.total_deletions, 0);
        let parent_ws_text = parent_ignored.files[0].diff_lines[0].plain_text();
        assert_eq!(
            parent_ws_text,
            "Whitespace-only changes (hidden by ignore-ws)"
        );

        let wt_ignored = super::build_commit_working_tree_diff_modal_state(
            &repo,
            &c1_oid.to_string(),
            &settings,
        );
        assert!(wt_ignored.error.is_none());
        assert_eq!(wt_ignored.total_insertions, 0);
        assert_eq!(wt_ignored.total_deletions, 0);
        let wt_ws_text = wt_ignored.files[0].diff_lines[0].plain_text();
        assert_eq!(wt_ws_text, "Whitespace-only changes (hidden by ignore-ws)");

        settings.diff_ignore_whitespace = false;
        let parent_shown =
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(parent_shown.total_insertions > 0 || parent_shown.total_deletions > 0);

        let wt_shown = super::build_commit_working_tree_diff_modal_state(
            &repo,
            &c1_oid.to_string(),
            &settings,
        );
        assert!(wt_shown.total_insertions > 0 || wt_shown.total_deletions > 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_commit_all_rejects_empty_commit_and_commits_changes() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("micro_ide_empty_commit_guard_{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let repo = git2::Repository::init(&dir).unwrap();
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Test").unwrap();
        cfg.set_str("user.email", "test@example.com").unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();

        std::fs::write(dir.join("file.txt"), "initial\n").unwrap();
        let tree_oid = {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("file.txt")).unwrap();
            idx.write_tree().unwrap()
        };
        let tree = repo.find_tree(tree_oid).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();

        // No pending changes: must fail without creating a new commit
        let err = App::create_commit_all_in_repo(&dir, "empty").unwrap_err();
        assert_eq!(err, "Nothing to commit");
        assert_eq!(repo.head().unwrap().target().unwrap(), c1_oid);

        // With a change: must create a new commit
        std::fs::write(dir.join("file.txt"), "updated\n").unwrap();
        let short_hash = App::create_commit_all_in_repo(&dir, "update file").unwrap();
        assert_eq!(short_hash.len(), 7);
        let head_oid = repo.head().unwrap().target().unwrap();
        assert_ne!(head_oid, c1_oid);
        assert!(head_oid.to_string().starts_with(&short_hash));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_popup_blocks_empty_submit_and_pushes_only_on_success() {
        let mut app = test_app();
        app.commit_popup = true;
        app.commit_msg = "   ".into();
        app.submit_commit_popup();
        assert!(!app.commit_popup);
        assert!(app.commit_msg.is_empty());
        assert_eq!(app.status_msg, "Commit message cannot be empty");
        assert!(app.pending_git_commit.is_none());

        assert!(!app.commit_and_push);
        app.execute_palette_action(PaletteAction::CommitTogglePush);
        assert!(app.commit_and_push);

        // Failed commit must not trigger push
        let (tx_err, rx_err) = std::sync::mpsc::channel();
        app.pending_git_commit = Some(rx_err);
        app.pending_commit_push = true;
        tx_err.send(Err("Nothing to commit".into())).unwrap();
        assert!(app.poll_pending_git_commit());
        assert!(!app.pending_commit_push);
        assert!(app.pending_git_cmd.is_none());
        assert_eq!(app.status_msg, "Commit error: Nothing to commit");

        // Successful commit with pending_commit_push=true must trigger git push
        let (tx_ok, rx_ok) = std::sync::mpsc::channel();
        app.pending_git_commit = Some(rx_ok);
        app.pending_commit_push = true;
        app.commit_msg = "feat: test".into();
        tx_ok.send(Ok("abc1234".into())).unwrap();
        assert!(app.poll_pending_git_commit());
        assert!(!app.pending_commit_push);
        assert!(app.commit_msg.is_empty());
        assert_eq!(
            app.pending_git_cmd
                .as_ref()
                .map(|(label, _)| label.as_str()),
            Some("push")
        );
    }

    #[test]
    fn history_tag_modal_palette_toggle_cancel_and_empty_submit() {
        let mut app = test_app();
        app.focus = Focus::History;
        app.history = vec![super::HistoryEntry {
            hash: "1234567890abcdef".into(),
            summary: "feat: initial".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        }];
        app.selected_history = 0;

        let history_entries = app.context_palette_entries();
        assert!(
            history_entries
                .iter()
                .any(|e| e.action == PaletteAction::TagCommit)
        );

        app.execute_palette_action(PaletteAction::TagCommit);
        let modal = app.tag_modal.as_ref().expect("tag modal opened");
        assert_eq!(modal.hash, "1234567890abcdef");
        assert_eq!(modal.summary, "feat: initial");
        assert!(modal.tag_name.is_empty());
        assert!(!modal.push_tag);

        let modal_entries = app.context_palette_entries();
        assert_eq!(
            modal_entries.iter().map(|e| e.action).collect::<Vec<_>>(),
            vec![
                PaletteAction::TagConfirm,
                PaletteAction::TagTogglePush,
                PaletteAction::TagCancel,
            ]
        );

        app.execute_palette_action(PaletteAction::TagTogglePush);
        assert!(app.tag_modal.as_ref().unwrap().push_tag);

        app.tag_modal.as_mut().unwrap().tag_name = "   ".into();
        app.execute_palette_action(PaletteAction::TagConfirm);
        assert!(app.tag_modal.is_none());
        assert_eq!(app.status_msg, "Tag name cannot be empty");
        assert!(app.pending_git_tag.is_none());

        app.execute_palette_action(PaletteAction::TagCommit);
        assert!(app.tag_modal.is_some());
        app.execute_palette_action(PaletteAction::TagCancel);
        assert!(app.tag_modal.is_none());
        assert_eq!(app.status_msg, "Tag canceled");
    }

    #[test]
    fn create_tag_in_repo_creates_lightweight_tag_and_rejects_duplicates() {
        let dir = std::env::temp_dir().join(format!(
            "micro_ide_create_tag_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let repo = git2::Repository::init(&dir).unwrap();
        let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("a.txt")).unwrap();
        let tree_oid = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_oid).unwrap();
        let c1_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
            .unwrap();

        std::fs::write(dir.join("b.txt"), "world\n").unwrap();
        idx.add_path(Path::new("b.txt")).unwrap();
        let tree2_oid = idx.write_tree().unwrap();
        let tree2 = repo.find_tree(tree2_oid).unwrap();
        let c1 = repo.find_commit(c1_oid).unwrap();
        let mut cfg = repo.config().unwrap();
        cfg.set_str("user.name", "Tester").unwrap();
        cfg.set_str("user.email", "tester@example.com").unwrap();

        let _c2_oid = repo
            .commit(Some("HEAD"), &sig, &sig, "second", &tree2, &[&c1])
            .unwrap();

        assert_eq!(super::find_last_annotated_tag(&dir), None);

        // Lightweight tag (empty/None message)
        super::create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", Some("   ")).unwrap();
        let tag_ref = repo.find_reference("refs/tags/v1.0.0").unwrap();
        assert_eq!(tag_ref.target(), Some(c1_oid));
        // Lightweight tag is not reported as an annotated tag
        assert_eq!(super::find_last_annotated_tag(&dir), None);

        // Annotated tag (non-empty message)
        super::create_tag_in_repo(&dir, &_c2_oid.to_string(), "v1.1.0", Some("Release v1.1.0"))
            .unwrap();
        let ann_ref = repo.find_reference("refs/tags/v1.1.0").unwrap();
        let ann_obj = ann_ref.peel(git2::ObjectType::Tag).unwrap();
        let ann_tag = ann_obj.as_tag().expect("annotated tag object");
        assert_eq!(ann_tag.message(), Ok(Some("Release v1.1.0")));
        assert_eq!(
            super::find_last_annotated_tag(&dir),
            Some("v1.1.0".to_string())
        );

        assert!(super::create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", None).is_err());
        assert!(super::create_tag_in_repo(&dir, &c1_oid.to_string(), "bad tag", None).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_pending_git_tag_pushes_only_when_checkbox_enabled() {
        let mut app = test_app();

        // Local tag only (push_tag = false)
        let (tx_local, rx_local) = std::sync::mpsc::channel();
        app.pending_git_tag = Some(rx_local);
        tx_local.send(Ok(("v1.0.0".into(), None))).unwrap();
        assert!(app.poll_pending_git_tag());
        assert!(app.pending_git_cmd.is_none());
        assert_eq!(app.status_msg, "Tag v1.0.0 created");

        // Tag + push (push_tag = true)
        let (tx_push, rx_push) = std::sync::mpsc::channel();
        app.pending_git_tag = Some(rx_push);
        tx_push
            .send(Ok(("v1.0.1".into(), Some("v1.0.1".into()))))
            .unwrap();
        assert!(app.poll_pending_git_tag());
        let label = app
            .pending_git_cmd
            .as_ref()
            .map(|(l, _)| l.as_str())
            .expect("push command queued");
        assert!(label.starts_with("push ") && label.ends_with(" refs/tags/v1.0.1"));
    }

    #[test]
    fn cli_args_parse_flags_paths_and_errors() {
        use super::{CliCommand, StartupRecentsOverride, parse_cli_args};
        use std::path::PathBuf;

        assert_eq!(
            parse_cli_args(Vec::<&str>::new()),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["."]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: Some(PathBuf::from(".")),
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["--recents"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
                recents_override: StartupRecentsOverride::ForceOpen,
            })
        );
        assert_eq!(
            parse_cli_args(["-r", "/tmp/repo"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: Some(PathBuf::from("/tmp/repo")),
                recents_override: StartupRecentsOverride::ForceOpen,
            })
        );
        assert_eq!(
            parse_cli_args(["--no-recents"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
                recents_override: StartupRecentsOverride::ForceSkip,
            })
        );
        assert_eq!(
            parse_cli_args(["-R"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
                recents_override: StartupRecentsOverride::ForceSkip,
            })
        );
        assert_eq!(
            parse_cli_args(["--no-recents", "--recents"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
                recents_override: StartupRecentsOverride::ForceOpen,
            })
        );
        assert_eq!(
            parse_cli_args(["--help"]),
            Ok(CliArgs {
                command: CliCommand::PrintHelp,
                startup_dir: None,
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["-h"]),
            Ok(CliArgs {
                command: CliCommand::PrintHelp,
                startup_dir: None,
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["--version"]),
            Ok(CliArgs {
                command: CliCommand::PrintVersion,
                startup_dir: None,
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["-V"]),
            Ok(CliArgs {
                command: CliCommand::PrintVersion,
                startup_dir: None,
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert_eq!(
            parse_cli_args(["--", "-weird-dir"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: Some(PathBuf::from("-weird-dir")),
                recents_override: StartupRecentsOverride::Auto,
            })
        );
        assert!(parse_cli_args(["--unknown"]).is_err());
        assert!(parse_cli_args(["-v"]).is_err());
        assert!(parse_cli_args(["dir1", "dir2"]).is_err());
        assert_eq!(
            super::version_output(),
            format!("micro-ide {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(super::help_output().contains("--recents"));
        assert!(super::help_output().contains("--no-recents"));
        assert!(super::help_output().contains("--help"));
        assert!(super::help_output().contains("--version"));
    }

    #[test]
    fn editor_selection_word_nav_replace_paste_and_undo_redo() {
        let mut app = test_app();
        let vp = Rect::new(0, 0, 40, 10);
        app.open_editor("test.txt".into(), "hello world\nsecond line".into());

        // Shift+Alt+Right selects first word ("hello")
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Right, KeyModifiers::ALT | KeyModifiers::SHIFT),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_selected_text(), Some("hello"));

        // Typing replaces selection
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_buf, "H world\nsecond line");
        assert_eq!(app.editor_selection_range(), None);

        // Undo restores original buffer
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_buf, "hello world\nsecond line");

        // Redo reapplies edit
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_buf, "H world\nsecond line");

        // Ctrl+A selects all; Left collapses to start
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_selected_text(), Some("H world\nsecond line"));
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_cursor, 0);
        assert_eq!(app.editor_selection_range(), None);

        // Paste normalizes CRLF and replaces selection
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            "test.txt",
            vp,
        );
        app.editor_paste_str("one\r\ntwo\rthree");
        assert_eq!(app.editor_buf, "one\ntwo\nthree");
        assert_eq!(app.editor_selection_range(), None);

        // Esc clears active selection first before prompting/closing
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
            "test.txt",
            vp,
        );
        assert!(app.editor_selection_range().is_some());
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            "test.txt",
            vp,
        );
        assert_eq!(app.editor_selection_range(), None);

        // macOS Option+key (ALT) and AltGr (CONTROL | ALT) composed symbols (e.g. '#' via Option+3)
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('#'), KeyModifiers::ALT),
            "test.txt",
            vp,
        );
        app.handle_editor_key_ct(
            &KeyEvent::new(
                KeyCode::Char('@'),
                KeyModifiers::CONTROL | KeyModifiers::ALT,
            ),
            "test.txt",
            vp,
        );
        // ASCII letter with ALT (shortcut) is NOT inserted as text
        app.handle_editor_key_ct(
            &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
            "test.txt",
            vp,
        );
        assert!(app.editor_buf.contains("#@"));
        assert!(!app.editor_buf.contains("#@c"));

        // Option-as-Meta diagnostic hint when Option as Meta is disabled in non-text panels
        let panel_hint = option_as_meta_panel_hint_ct(&KeyEvent::new(
            KeyCode::Char('π'),
            KeyModifiers::NONE,
        ));
        assert!(
            panel_hint
                .as_deref()
                .is_some_and(|m| m.contains("Option as Meta"))
        );
        assert_eq!(
            option_as_meta_panel_hint_ct(&KeyEvent::new(
                KeyCode::Char('x'),
                KeyModifiers::NONE,
            )),
            None
        );

        // Alt+digit produces an Option-as-Meta hint without inserting text
        let alt3 = KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT);
        assert!(
            option_meta_symbol_hint_ct(&alt3)
                .is_some_and(|m| m.contains("Opt+3 captured as Meta"))
        );
        assert!(
            option_meta_symbol_hint_ct(&KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE))
                .is_none()
        );
        let before = app.editor_buf.clone();
        app.handle_editor_key_ct(&alt3, "test.txt", vp);
        assert_eq!(app.editor_buf, before);
        if cfg!(target_os = "macos") {
            assert!(app.status_msg.contains("Opt+3 captured as Meta"));
        }
        assert!(app.editing_file.is_some());
        assert_eq!(app.editor_prompt, EditorPrompt::None);

        // Prompt paste sanitizes Search and filters digits for GotoLine
        app.editor_prompt = EditorPrompt::Search;
        app.editor_prompt_input.clear();
        app.editor_paste_into_prompt("foo\nbar");
        assert_eq!(app.editor_prompt_input, "foo bar");

        app.editor_prompt = EditorPrompt::GotoLine;
        app.editor_prompt_input.clear();
        app.editor_paste_into_prompt("L42\n");
        assert_eq!(app.editor_prompt_input, "42");
    }

    #[test]
    fn editor_selection_highlighting_renders_reversed_spans() {
        use ratatui::style::Modifier;
        let theme = Theme::default();
        let line =
            super::highlight_editor_line_with_selection("hello world", "", Some((0, 5)), 4, &theme);
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].content.as_ref(), "hello");
        assert!(
            line.spans[0]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert_eq!(line.spans[1].content.as_ref(), " world");
        assert!(
            !line.spans[1]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );

        // Blank line with newline selected gets a single reversed space indicator
        let blank = super::highlight_editor_line_with_selection("", "", Some((0, 1)), 4, &theme);
        assert_eq!(blank.spans.len(), 1);
        assert_eq!(blank.spans[0].content.as_ref(), " ");
        assert!(
            blank.spans[0]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }

    #[test]
    fn agent_queue_editor_selection_replace_and_paste() {
        let mut app = test_app();
        app.start_agent_queue_add();
        app.agent_queue_input = "fix bug now".to_string();
        app.agent_queue_cursor = app.agent_queue_input.len();

        // Alt+Shift+Left selects "now"
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert_eq!(app.agent_queue_selection_range(), Some((8, 11)));

        // Paste replaces selected "now" and flattens newlines
        app.agent_queue_paste_str("right\naway");
        assert_eq!(app.agent_queue_input, "fix bug right away");
        assert_eq!(app.agent_queue_selection_range(), None);

        // Super+A selects all and Backspace clears it
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER));
        assert_eq!(
            app.agent_queue_selection_range(),
            Some((0, app.agent_queue_input.len()))
        );
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(app.agent_queue_input, "");
        assert_eq!(app.agent_queue_cursor, 0);
    }

    #[test]
    fn commit_popup_cursor_selection_word_ops_and_paste() {
        let mut app = test_app();
        app.commit_popup = true;
        app.commit_paste_str("feat: add\nclipboard");
        assert_eq!(app.commit_msg, "feat: add clipboard");
        assert_eq!(app.commit_cursor, app.commit_msg.len());

        // Alt+Shift+Left selects "clipboard", typing replaces it
        app.handle_commit_popup_key_ct(&KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert_eq!(app.commit_selection_range(), Some((10, 19)));
        app.commit_paste_str("selection");
        assert_eq!(app.commit_msg, "feat: add selection");

        // Ctrl+A selects all; Esc clears selection without closing popup
        app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(app.commit_selection_range().is_some());
        app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.commit_selection_range(), None);
        assert!(app.commit_popup);

        // Second Esc closes and clears commit popup
        app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.commit_popup);
        assert!(app.commit_msg.is_empty());
    }

    #[test]
    fn commit_popup_up_down_and_char_wrapped_lines() {
        let mut app = test_app();
        app.commit_popup = true;
        app.commit_paste_str("abcdefghijkl");
        assert_eq!(app.commit_cursor, 12);

        // Width 5 => rows: "abcde" (0..5), "fghij" (5..10), "kl" (10..12)
        // Up from col 2 on row 2 (index 12) -> index 7 ("h")
        app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
        assert_eq!(app.commit_cursor, 7);

        // Up again -> index 2 ("c")
        app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
        assert_eq!(app.commit_cursor, 2);

        // Up from first row clamps to 0
        app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
        assert_eq!(app.commit_cursor, 0);

        // Shift+Down selects from 0 to 5
        app.handle_commit_popup_key_with_width_ct(
            &KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT),
            5,
        );
        assert_eq!(app.commit_cursor, 5);
        assert_eq!(app.commit_selection_range(), Some((0, 5)));

        // Down again without shift clears selection and moves to 10
        app.handle_commit_popup_key_with_width_ct(
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            5,
        );
        assert_eq!(app.commit_cursor, 10);
        assert_eq!(app.commit_selection_range(), None);

        // Down past end clamps to len
        app.handle_commit_popup_key_with_width_ct(
            &KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
            5,
        );
        assert_eq!(app.commit_cursor, 12);

        let lines = super::build_char_wrapped_lines("abcde fghij", 5, Some((3, 8)));
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].to_string(), "abcde");
        assert_eq!(lines[1].to_string(), " fghi");
        assert_eq!(lines[2].to_string(), "j");
    }

    #[test]
    fn tag_modal_cursor_navigation_editing_selection_and_paste() {
        let mut app = test_app();
        app.history.push(super::HistoryEntry {
            hash: "abcdef1234567890".into(),
            summary: "feat: release".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "dev".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        });
        app.request_tag_commit();

        // Type into tag name, move left, insert in the middle, delete forward
        for c in "v1.0".chars() {
            app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE));
        assert_eq!(app.tag_modal.as_ref().unwrap().tag_name, "v1.5");

        // Home/End and paste at cursor
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        app.tag_modal_paste_str("  rel- \n");
        assert_eq!(app.tag_modal.as_ref().unwrap().tag_name, "rel-v1.5");
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(
            app.tag_modal.as_ref().unwrap().name_cursor,
            "rel-v1.5".len()
        );

        // Switch to message field with Tab and test cursor + selection + Esc
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(
            app.tag_modal.as_ref().unwrap().active_field,
            super::TagModalField::Message
        );
        app.tag_modal_paste_str("hello world");
        app.handle_tag_modal_key_ct(&KeyEvent::new(
            KeyCode::Left,
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert_eq!(
            app.tag_modal.as_ref().unwrap().active_selection_range(),
            Some((6, 11))
        );
        app.tag_modal_paste_str("tags");
        assert_eq!(app.tag_modal.as_ref().unwrap().tag_message, "hello tags");

        // Ctrl+A selects all; first Esc clears selection, second Esc closes modal
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(
            app.tag_modal
                .as_ref()
                .unwrap()
                .active_selection_range()
                .is_some()
        );
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.tag_modal.is_some());
        assert_eq!(
            app.tag_modal.as_ref().unwrap().active_selection_range(),
            None
        );
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.tag_modal.is_none());
    }

    #[test]
    fn single_line_input_helper_and_editor_prompt_support_cursor_editing() {
        let mut buf = String::from("user@prod-host");
        let mut cursor = buf.len();
        assert!(handle_single_line_input_key_ct(
            &mut buf,
            &mut cursor,
            &KeyEvent::new(KeyCode::Left, KeyModifiers::ALT),
            false,
        ));
        assert!(handle_single_line_input_key_ct(
            &mut buf,
            &mut cursor,
            &KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
            false,
        ));
        assert_eq!(buf, "user@prod-2host");
        assert!(handle_single_line_input_key_ct(
            &mut buf,
            &mut cursor,
            &KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
            false,
        ));
        assert_eq!(buf, "user@prod-2ost");
        assert!(handle_single_line_input_key_ct(
            &mut buf,
            &mut cursor,
            &KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
            false,
        ));
        super::single_line_insert_str(&mut buf, &mut cursor, "ssh ");
        assert_eq!(buf, "ssh user@prod-2ost");
        assert!(handle_single_line_input_key_ct(
            &mut buf,
            &mut cursor,
            &KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
            false,
        ));
        assert_eq!(buf, "user@prod-2ost");

        // Digits-only mode ignores non-digits while allowing cursor moves
        let mut line_num = String::from("120");
        let mut line_cursor = line_num.len();
        assert!(!handle_single_line_input_key_ct(
            &mut line_num,
            &mut line_cursor,
            &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            true,
        ));
        assert!(handle_single_line_input_key_ct(
            &mut line_num,
            &mut line_cursor,
            &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
            true,
        ));
        assert!(handle_single_line_input_key_ct(
            &mut line_num,
            &mut line_cursor,
            &KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE),
            true,
        ));
        assert_eq!(line_num, "1250");
    }

    #[test]
    fn is_markdown_path_detects_markdown_extensions() {
        assert!(super::is_markdown_path("README.md"));
        assert!(super::is_markdown_path("docs/GUIDE.MD"));
        assert!(super::is_markdown_path("notes.markdown"));
        assert!(super::is_markdown_path("page.mdx"));
        assert!(!super::is_markdown_path("src/main.rs"));
        assert!(!super::is_markdown_path("README"));
        assert!(!super::is_markdown_path("docs/"));
    }

    #[test]
    fn render_markdown_lines_formats_blocks_tables_alerts_and_inline_styles() {
        let md = "\
---
title: Demo
---

# Main Heading

## Section

Paragraph with **bold**, *italic*, ~~strike~~, `inline()`, and [Docs](https://example.com).

> [!NOTE]
> Important callout message.

- [x] Done task
- [ ] Pending task
- Regular bullet
  - Nested bullet
1. First item

| Name | Value |
| --- | ---: |
| `alpha` | 42 |

```rust
fn main() {}
```

---
";
        let theme = Theme::default();
        let lines = render_markdown_lines(md, 100, true, &theme);
        let plain: Vec<String> = lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<String>()
            })
            .collect();
        let joined = plain.join("\n");

        assert!(joined.contains("╭─ frontmatter"));
        assert!(joined.contains("Main Heading"));
        assert!(joined.contains("━━━"));
        assert!(joined.contains("Section"));
        assert!(joined.contains("inline()"));
        assert!(joined.contains("Docs"));
        assert!(!joined.contains("https://example.com"));
        // With show_link_urls=true, renders the URL instead of the link text (including badge links)
        let (url_lines, _, url_links, _) = render_markdown_full(
            "[Docs](https://example.com) [![CI](https://img.example/ci.svg)](https://ci.example.com)",
            120,
            true,
            true,
            &theme,
        );
        let url_plain: String = url_lines[0]
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(url_plain, "https://example.com https://ci.example.com");
        assert_eq!(url_links[0].len(), 2);
        assert_eq!(url_links[0][0].url, "https://example.com");
        assert_eq!(url_links[0][1].url, "https://ci.example.com");

        // Click hitboxes work in Text mode as well
        let (_, _, text_links, _) = render_markdown_full(
            "See [Docs](https://example.com) now",
            80,
            true,
            false,
            &theme,
        );
        assert_eq!(text_links[0].len(), 1);
        assert_eq!(text_links[0][0].start_col, 4);
        assert_eq!(text_links[0][0].end_col, 8);
        assert_eq!(text_links[0][0].url, "https://example.com");

        // Relative .md link resolution works from nested docs/
        assert_eq!(
            super::resolve_markdown_link_path("README.md", "docs/SHORTCUTS.md"),
            Some("docs/SHORTCUTS.md".to_string())
        );
        assert_eq!(
            super::resolve_markdown_link_path("docs/SHORTCUTS.md", "SETTINGS.md"),
            Some("docs/SETTINGS.md".to_string())
        );
        assert_eq!(
            super::resolve_markdown_link_path("README.md", "https://example.com"),
            None
        );

        // Code block syntax highlighting styles keywords and strings distinctly
        let rust_spans =
            md_highlight_code_line("fn main() { let s = \"hi\"; // ok", "rust", &theme);
        assert!(
            rust_spans
                .iter()
                .any(|s| s.text == "fn" && s.style.fg == Some(theme.palette_color))
        );
        assert!(
            rust_spans
                .iter()
                .any(|s| s.text == "\"hi\"" && s.style.fg == Some(theme.diff_add_color))
        );
        assert!(
            rust_spans
                .iter()
                .any(|s| s.text == "// ok" && s.style.fg == Some(theme.muted_color))
        );
        assert!(joined.contains("ℹ NOTE"));
        assert!(joined.contains("Important callout message."));
        assert!(joined.contains("☑ Done task"));
        assert!(joined.contains("☐ Pending task"));
        assert!(joined.contains("• Regular bullet"));
        assert!(joined.contains("◦ Nested bullet"));
        assert!(joined.contains("1. First item"));
        assert!(joined.contains("┌"));
        assert!(joined.contains("Name"));
        assert!(joined.contains("42"));
        assert!(joined.contains("╰"));
        assert!(joined.contains("╭─ rust "));
        assert!(joined.contains("│ fn main() {}"));

        // Code block top/bottom borders match in width and preserve indentation
        let code_md = "```json\n{\n  \"key\": \"val\"\n}\n```";
        let code_lines = render_markdown_lines(code_md, 80, true, &theme);
        assert_eq!(code_lines[0].width(), code_lines.last().unwrap().width());
        let code_body: String = code_lines[2]
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect();
        assert_eq!(code_body, "│   \"key\": \"val\"");

        // Narrow width wraps long paragraphs cleanly
        let wrapped = render_markdown_lines(
            "One two three four five six seven eight nine ten eleven twelve.",
            24,
            true,
            &theme,
        );
        assert!(wrapped.len() >= 3);
        assert!(wrapped.iter().all(|l| l.width() <= 24));

        // With wrap=false, paragraph stays on a single unwrapped line
        let unwrapped = render_markdown_lines(
            "One two three four five six seven eight nine ten eleven twelve.",
            24,
            false,
            &theme,
        );
        assert_eq!(unwrapped.len(), 1);
        assert!(unwrapped[0].width() > 24);

        // Real docs/SHORTCUTS.md: wide table fits within modal width and keeps the final lines
        if let Ok(shortcuts_md) = std::fs::read_to_string("docs/SHORTCUTS.md") {
            let rendered = render_markdown_lines(&shortcuts_md, 80, true, &theme);
            let all_text: String = rendered
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(all_text.contains("\"open_folder\": \"F11\""));
            assert!(all_text.contains("Shortcut / Action"));
            assert!(all_text.contains("Description"));
            // All table border/cell lines must fit within width 80
            for line in &rendered {
                let s: String = line.spans.iter().map(|sp| sp.text.as_str()).collect();
                if s.starts_with('┌')
                    || s.starts_with('│')
                    || s.starts_with('├')
                    || s.starts_with('└')
                {
                    assert!(
                        line.width() <= 80,
                        "table line exceeded width 80 ({}): {s}",
                        line.width()
                    );
                }
            }
        }
    }

    #[test]
    fn markdown_preview_opens_from_files_and_branch_diff_and_exposes_palette_actions() {
        let mut app = test_app();
        app.focus = Focus::Files;
        app.files = vec![
            FileEntry {
                path: "src/main.rs".into(),
                status: FileStatus::Modified,
                stats: DiffStats::default(),
            },
            FileEntry {
                path: "README.md".into(),
                status: FileStatus::Modified,
                stats: DiffStats::default(),
            },
        ];

        // Non-markdown file is rejected cleanly
        app.selected_file = 0;
        assert!(!app.selected_file_is_markdown());
        app.open_selected_markdown_preview();
        assert!(app.markdown_preview_modal.is_none());
        assert!(app.status_msg.contains("only supports Markdown"));

        // Status bar shows Preview hint only when a Markdown file is selected
        app.selected_file = 1;
        assert!(app.selected_file_is_markdown());
        let bar_md: String = super::format_status_bar_right(
            &app.settings.shortcuts,
            &app.settings.theme,
            Focus::Files,
            false,
            false,
            false,
            app.selected_file_is_markdown(),
        )
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
        assert!(bar_md.contains("p Preview"));

        // Files context palette prioritizes PreviewReadme and opens README.md directly
        let files_entries = app.context_palette_entries();
        assert!(
            files_entries
                .iter()
                .take(8)
                .any(|e| e.action == PaletteAction::PreviewReadme)
        );
        app.execute_palette_action(PaletteAction::PreviewReadme);
        assert!(
            app.markdown_preview_modal
                .as_ref()
                .is_some_and(|m| m.path.eq_ignore_ascii_case("README.md"))
        );
        app.markdown_preview_modal = None;

        // BranchDiffModal exposes Markdown preview action when a .md file is selected
        app.branch_diff_modal = Some(super::BranchDiffModalState {
            source: super::DiffPreviewSource::BranchVsTarget,
            current_branch: "feat".into(),
            target_branch: "main".into(),
            files: vec![BranchDiffFileEntry {
                path: "README.md".into(),
                badge: 'M',
                insertions: 1,
                deletions: 0,
                diff_lines: Vec::new(),
            }],
            selected_file: 0,
            focus: super::BranchDiffFocus::Files,
            diff_scroll_y: 0,
            diff_scroll_x: 0,
            diff_wrap: false,
            total_insertions: 1,
            total_deletions: 0,
            diff_viewport_height: 20,
            diff_viewport_width: 80,
            files_list_state: ListSelection::default(),
            error: None,
            mode: super::BranchDiffModalMode::View,
        });
        let branch_entries = app.context_palette_entries();
        assert!(
            branch_entries
                .iter()
                .any(|e| e.action == PaletteAction::BranchDiffPreviewMarkdown)
        );

        // Opening preview modal on top of branch_diff_modal prioritizes Markdown Preview palette entries
        app.open_markdown_preview(
            "README.md".into(),
            super::MarkdownPreviewSource::WorkingTree,
            "# Hello".into(),
        );
        assert!(app.has_modal_open());
        let preview_entries = app.context_palette_entries();
        assert!(
            preview_entries
                .iter()
                .any(|e| e.action == PaletteAction::MarkdownPreviewEdit)
        );
        assert!(
            preview_entries
                .iter()
                .any(|e| e.action == PaletteAction::MarkdownPreviewOpenInApp)
        );
        assert!(
            preview_entries
                .iter()
                .any(|e| e.action == PaletteAction::MarkdownPreviewClose)
        );

        // Closing preview returns to branch_diff_modal
        app.execute_palette_action(PaletteAction::MarkdownPreviewClose);
        assert!(app.markdown_preview_modal.is_none());
        assert!(app.branch_diff_modal.is_some());
    }

    #[test]
    fn markdown_preview_search_find_next_wraps_and_highlights() {
        let mut app = test_app();
        app.open_markdown_preview(
            "README.md".into(),
            super::MarkdownPreviewSource::WorkingTree,
            "# Alpha\n\nFirst beta line\n\nSecond BETA line".into(),
        );
        let theme = app.settings.theme.clone();
        if let Some(ref mut modal) = app.markdown_preview_modal {
            modal.viewport_height = 2;
            modal.ensure_rendered(80, &theme);
            modal.max_scroll_y = (modal.rendered_lines.len() as u16).saturating_sub(2);
            modal.search_query = "beta".into();
            modal.recompute_search_matches();
            assert_eq!(modal.search_matches.len(), 2);
        }

        // First search jumps to match 1/2
        app.markdown_preview_find_next(false);
        assert_eq!(app.status_msg, "Found \"beta\" (1/2)");

        // Find Next advances to 2/2 and wraps back to 1/2
        app.markdown_preview_find_next(true);
        assert_eq!(app.status_msg, "Found \"beta\" (2/2)");
        app.markdown_preview_find_next(true);
        assert_eq!(app.status_msg, "Found \"beta\" (1/2)");

        // Highlight helper marks matched substring with REVERSED
        let line = StyledLine::raw("First beta line");
        let highlighted = super::highlight_markdown_line(&line, "BETA", true, &theme);
        assert!(highlighted.spans.iter().any(|s| {
            s.text == "beta" && s.style.modifiers.contains(TextModifier::REVERSED)
        }));

        // Go to line jumps by source line number and clamps cleanly
        if let Some(ref mut modal) = app.markdown_preview_modal {
            // Source line 3 is "First beta line"
            modal.goto_line(3);
            let landed = modal.rendered_lines[modal.scroll_y as usize].plain_text();
            assert!(landed.contains("First beta line"));
            modal.goto_line(999);
            assert_eq!(modal.scroll_y, modal.max_scroll_y);
            modal.goto_line(0);
            assert_eq!(modal.scroll_y, 0);
        }
    }

    #[test]
    fn markdown_preview_summary_extracts_headings_jumps_and_persists_setting() {
        let md = "# Top Title\n\nIntro\n\n## Section **One**\n\nBody\n\n### Subsection `A`\n\nEnd";
        let theme = Theme::default();
        let (lines, headings) = render_markdown_with_headings(md, 80, true, &theme);
        assert_eq!(headings.len(), 3);
        assert_eq!(headings[0].level, 1);
        assert_eq!(headings[0].title, "Top Title");
        assert_eq!(headings[1].level, 2);
        assert_eq!(headings[1].title, "Section One");
        assert_eq!(headings[2].level, 3);
        assert_eq!(headings[2].title, "Subsection A");
        assert!(headings[0].line_index < headings[1].line_index);
        assert!(headings[1].line_index < headings[2].line_index);
        assert!(headings[2].line_index < lines.len());

        // Setting parses cleanly and persists on toggle
        let parsed = Settings::from_json_str(r#"{ "markdown_preview_summary": false }"#).unwrap();
        assert!(!parsed.markdown_preview_summary);

        let dir =
            std::env::temp_dir().join(format!("micro-ide-md-summary-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let settings_path = dir.join("settings.json");
        std::fs::write(&settings_path, "{}\n").unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();
        app.open_markdown_preview(
            "README.md".into(),
            super::MarkdownPreviewSource::WorkingTree,
            md.into(),
        );
        if let Some(ref mut modal) = app.markdown_preview_modal {
            assert!(modal.show_summary);
            modal.ensure_rendered(80, &theme);
            modal.max_scroll_y = modal.rendered_lines.len() as u16;
            modal.jump_to_heading(2);
            assert_eq!(modal.selected_heading, 2);
            assert_eq!(modal.scroll_y as usize, modal.headings[2].line_index);

            // Scrolling to the bottom highlights the final heading even when it is below scroll_y
            modal.viewport_height = 6;
            modal.max_scroll_y = modal.rendered_lines.len().saturating_sub(6) as u16;
            modal.scroll_y = modal.max_scroll_y;
            modal.sync_selected_heading_to_scroll();
            assert_eq!(modal.selected_heading, modal.headings.len() - 1);
            modal.scroll_y = 0;
            modal.sync_selected_heading_to_scroll();
            assert_eq!(modal.selected_heading, 0);
        }

        app.toggle_markdown_preview_summary();
        assert!(!app.settings.markdown_preview_summary);
        assert!(
            app.markdown_preview_modal
                .as_ref()
                .is_some_and(|m| !m.show_summary)
        );

        app.toggle_markdown_preview_wrap();
        assert!(!app.settings.markdown_preview_wrap);
        assert!(app.markdown_preview_modal.as_ref().is_some_and(|m| !m.wrap));

        app.toggle_markdown_preview_link_urls();
        assert!(app.settings.markdown_preview_link_urls);
        assert!(
            app.markdown_preview_modal
                .as_ref()
                .is_some_and(|m| m.show_link_urls)
        );

        let saved = std::fs::read_to_string(&settings_path).unwrap();
        assert!(saved.contains("\"markdown_preview_summary\": false"));
        assert!(saved.contains("\"markdown_preview_wrap\": false"));
        assert!(saved.contains("\"markdown_preview_link_urls\": true"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn browse_markdown_files_collects_recursively_and_cycles_three_panes() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-md-browse-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs/sub")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("README.md"), "# Root").unwrap();
        std::fs::write(dir.join("docs/GUIDE.md"), "# Guide").unwrap();
        std::fs::write(dir.join("docs/sub/notes.mdx"), "# Notes").unwrap();
        std::fs::write(dir.join("src_code.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.join("target/ignored.md"), "# Ignored").unwrap();
        std::fs::write(dir.join("node_modules/ignored.md"), "# Ignored").unwrap();

        let files = super::collect_markdown_files_in_dir(&dir);
        assert_eq!(
            files,
            vec!["docs/GUIDE.md", "docs/sub/notes.mdx", "README.md"]
        );

        let mut modal = super::MarkdownPreviewModalState::new_browser(
            files,
            "# Root".into(),
            true,
            true,
            false,
        );
        assert!(modal.has_files_pane());
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Files);
        modal.cycle_focus(true);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Summary);
        modal.cycle_focus(true);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Content);
        modal.cycle_focus(true);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Files);
        modal.cycle_focus(false);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Content);

        // With summary hidden, cycles only between Files and Content
        modal.show_summary = false;
        modal.focus = super::MarkdownPreviewFocus::Files;
        modal.cycle_focus(true);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Content);
        modal.cycle_focus(true);
        assert_eq!(modal.focus, super::MarkdownPreviewFocus::Files);

        // Files context palette prioritizes BrowseMarkdownFiles
        let mut app = test_app();
        app.focus = Focus::Files;
        let entries = app.context_palette_entries();
        assert!(
            entries
                .iter()
                .take(10)
                .any(|e| e.action == PaletteAction::BrowseMarkdownFiles)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn palette_tracks_last_used_action_in_memory_and_pins_it_first() {
        let mut app = test_app();
        app.focus = Focus::Files;

        // Initially no entry is marked as last
        let initial = app.context_palette_entries();
        assert!(initial.iter().all(|e| !e.is_last));

        // Executing a command in the global palette pins it first with [LAST] across panels
        app.execute_palette_action(PaletteAction::ToggleDiffWrap);
        let entries = app.context_palette_entries();
        assert_eq!(entries[0].action, PaletteAction::ToggleDiffWrap);
        assert!(entries[0].is_last);
        assert!(entries[1..].iter().all(|e| !e.is_last));

        app.focus = Focus::History;
        let history_entries = app.context_palette_entries();
        assert_eq!(history_entries[0].action, PaletteAction::ToggleDiffWrap);
        assert!(history_entries[0].is_last);
        assert!(history_entries[1..].iter().all(|e| !e.is_last));

        // Filtering preserves the is_last flag when matching
        app.palette_query = "wrap".into();
        let filtered = app.filtered_context_palette_entries();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].action, PaletteAction::ToggleDiffWrap);
        assert!(filtered[0].is_last);
        app.palette_query.clear();

        // Modal contextual palettes do NOT show the global last and track their own last independently
        app.commit_popup = true;
        let modal_before = app.context_palette_entries();
        assert!(modal_before.iter().all(|e| !e.is_last));
        app.execute_palette_action(PaletteAction::CommitTogglePush);
        let modal_after = app.context_palette_entries();
        assert_eq!(modal_after[0].action, PaletteAction::CommitTogglePush);
        assert!(modal_after[0].is_last);
        assert!(modal_after[1..].iter().all(|e| !e.is_last));

        // Closing the modal preserves the global palette's last (modal action did not overwrite it)
        app.commit_popup = false;
        let global_restored = app.context_palette_entries();
        assert_eq!(global_restored[0].action, PaletteAction::ToggleDiffWrap);
        assert!(global_restored[0].is_last);
        assert!(global_restored[1..].iter().all(|e| !e.is_last));
    }

    #[test]
    fn palette_item_line_with_last_badge_styles_and_aligns_shortcut() {
        let line = super::format_palette_item_line_with_badge(
            "Diff: Toggle Line Wrap",
            "Ctrl+W",
            true,
            40,
            Color::Cyan,
            Color::DarkGray,
        );
        assert_eq!(line.spans[0].content.as_ref(), "[LAST] ");
        assert_eq!(line.spans[0].style.fg, Some(Color::Cyan));
        assert!(
            line.spans[0]
                .style
                .add_modifier
                .contains(super::Modifier::BOLD)
        );

        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered.chars().count(), 40);
        assert!(rendered.starts_with("[LAST] Diff: Toggle Line Wrap"));
        assert!(rendered.ends_with("[ctrl+w]"));

        let no_shortcut = super::format_palette_item_line_with_badge(
            "Settings: Reload",
            "",
            true,
            30,
            Color::Cyan,
            Color::DarkGray,
        );
        let rendered_no_shortcut: String = no_shortcut
            .spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect();
        assert_eq!(rendered_no_shortcut, "[LAST] Settings: Reload");
    }

    #[test]
    fn agent_auto_launch_is_local_only_in_validation_and_loading() {
        assert!(!Settings::default_json().contains("agent_auto_launch"));

        let local_errs =
            Settings::validate_json_str_for_scope(r#"{ "agent_auto_launch": "Claude" }"#, true);
        assert!(
            local_errs.is_empty(),
            "expected valid local setting, got {local_errs:?}"
        );

        let global_errs =
            Settings::validate_json_str_for_scope(r#"{ "agent_auto_launch": "Claude" }"#, false);
        assert_eq!(global_errs.len(), 1);
        assert!(global_errs[0].message.contains("local"));

        let dir = std::env::temp_dir().join(format!(
            "micro_ide_auto_launch_scope_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let global_path = dir.join("global_settings.json");
        let local_path = dir.join("repo").join(".micro-ide").join("settings.json");
        std::fs::create_dir_all(local_path.parent().unwrap()).unwrap();
        std::fs::write(
            &global_path,
            r#"{ "agent_panel_open": true, "agent_auto_launch": "Claude" }"#,
        )
        .unwrap();
        std::fs::write(&local_path, "{}").unwrap();

        let (loaded_global_only, warn) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(loaded_global_only.agent_auto_launch, None);
        assert!(
            warn.as_deref()
                .is_some_and(|w| w.contains("agent_auto_launch") && w.contains("[global]")),
            "expected global warning, got {warn:?}"
        );

        std::fs::write(&local_path, r#"{ "agent_auto_launch": "Codex" }"#).unwrap();
        let (loaded_with_local, _) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(
            loaded_with_local.agent_auto_launch.as_deref(),
            Some("Codex")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_auto_launch_respects_panel_visibility_name_lookup_and_project_switch() {
        let mut app = test_app();
        app.focus = Focus::Term;
        app.agent_panel_open = false;
        app.settings.agent_auto_launch = Some("codex".to_string());

        // Panel hidden -> must NOT launch or open the panel
        assert!(!app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj")), false));
        assert!(!app.agent_panel_open);
        assert_eq!(app.agent_pending_launch, None);
        assert_eq!(app.focus, Focus::Term);

        // Panel open -> queues matching active launcher (case-insensitive) and preserves focus
        app.agent_panel_open = true;
        assert!(app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj")), false));
        assert_eq!(app.agent_pending_launch, Some((2, None)));
        assert_eq!(
            app.agent_pending_launch_cwd,
            Some(PathBuf::from("/tmp/proj"))
        );
        assert_eq!(app.agent_selected_launcher, 2);
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.agent_error, None);

        // Unknown name -> reports error and stops running agent when switching projects
        app.agent_pending_launch = None;
        app.agent_active_launcher = Some(0);
        app.settings.agent_auto_launch = Some("DoesNotExist".to_string());
        assert!(!app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj2")), true));
        assert_eq!(app.agent_pending_launch, None);
        assert!(app.agent_pending_stop);
        assert!(
            app.agent_error
                .as_deref()
                .is_some_and(|e| e.contains("DoesNotExist") && e.contains("not found"))
        );

        // Inactive launcher -> reports inactive error
        app.agent_pending_stop = false;
        app.agent_error = None;
        app.settings.agent_launchers[0].active = false;
        app.settings.agent_auto_launch = Some("Claude".to_string());
        assert!(!app.maybe_queue_auto_launch_agent(None, false));
        assert!(
            app.agent_error
                .as_deref()
                .is_some_and(|e| e.contains("Claude") && e.contains("inactive"))
        );

        // Project switch integration: project with auto_launch vs project without auto_launch
        let dir = std::env::temp_dir().join(format!(
            "micro_ide_auto_launch_switch_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let global_path = dir.join("global_settings.json");
        let proj_a = dir.join("proj_a");
        let proj_b = dir.join("proj_b");
        std::fs::create_dir_all(proj_a.join(".micro-ide")).unwrap();
        std::fs::create_dir_all(proj_b.join(".micro-ide")).unwrap();
        std::fs::write(&global_path, r#"{ "agent_panel_open": true }"#).unwrap();
        std::fs::write(
            proj_a.join(".micro-ide").join("settings.json"),
            r#"{ "agent_auto_launch": "Antigravity" }"#,
        )
        .unwrap();
        std::fs::write(proj_b.join(".micro-ide").join("settings.json"), "{}").unwrap();

        let mut switch_app = test_app();
        switch_app.global_settings_path = global_path;
        switch_app.settings_path = proj_b.join(".micro-ide").join("settings.json");

        switch_app.switch_settings_project(&proj_a);
        assert_eq!(switch_app.agent_pending_launch, Some((1, None)));
        assert_eq!(switch_app.agent_pending_launch_cwd, Some(proj_a.clone()));

        // Switching to a project without agent_auto_launch does nothing
        switch_app.agent_pending_launch = None;
        switch_app.agent_pending_launch_cwd = None;
        switch_app.agent_pending_stop = false;
        switch_app.switch_settings_project(&proj_b);
        assert_eq!(switch_app.agent_pending_launch, None);
        assert!(!switch_app.agent_pending_stop);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_auto_launch_status_hint_and_shortcut_persist_locally() {
        let dir = std::env::temp_dir().join(format!(
            "micro_ide_set_auto_launch_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let global_path = dir.join("global_settings.json");
        let local_path = dir.join("repo").join(".micro-ide").join("settings.json");
        std::fs::create_dir_all(dir.join("repo")).unwrap();
        std::fs::write(&global_path, r#"{ "agent_panel_open": true }"#).unwrap();

        let mut app = test_app();
        app.global_settings_path = global_path.clone();
        app.settings_path = local_path.clone();
        app.settings.agent_auto_launch = None;

        let key = app
            .settings
            .shortcuts
            .set_agent_auto_launch
            .primary_display();
        assert!(!key.is_empty());

        // No auto-launch configured -> launch message hints shortcut
        let msg_unset = app.agent_launch_status_msg("Claude", "claude --continue");
        assert!(msg_unset.contains("Launched Claude (claude --continue)"));
        assert!(msg_unset.contains(&format!("{key} to auto-launch next time")));

        // Different agent configured -> launch message hints shortcut
        app.settings.agent_auto_launch = Some("Codex".to_string());
        let msg_diff = app.agent_launch_status_msg("Claude", "claude --continue");
        assert!(msg_diff.contains(&format!("{key} to auto-launch next time")));

        // Same agent configured (case-insensitive) -> hints disabling auto-launch
        app.settings.agent_auto_launch = Some("claude".to_string());
        let msg_same = app.agent_launch_status_msg("Claude", "claude --continue");
        assert!(msg_same.contains("Launched Claude (claude --continue)"));
        assert!(msg_same.contains(&format!("{key} to disable auto-launch")));

        // Saving active agent via shortcut/action writes to local settings only
        app.agent_active_launcher = Some(2); // Codex
        app.set_active_agent_as_auto_launch();
        assert_eq!(app.settings.agent_auto_launch.as_deref(), Some("Codex"));
        assert!(app.status_msg.contains("Codex"));

        let local_raw = std::fs::read_to_string(&local_path).unwrap();
        assert!(local_raw.contains("\"agent_auto_launch\": \"Codex\""));
        let global_raw = std::fs::read_to_string(&global_path).unwrap();
        assert!(!global_raw.contains("agent_auto_launch"));

        // Pressing again on the already auto-launched agent disables auto-launch locally
        app.set_active_agent_as_auto_launch();
        assert_eq!(app.settings.agent_auto_launch, None);
        assert!(app.status_msg.contains("disabled"));
        let local_raw_cleared = std::fs::read_to_string(&local_path).unwrap();
        assert!(local_raw_cleared.contains("\"agent_auto_launch\": null"));

        // Unbound shortcut -> no hint even if different
        app.settings.shortcuts.set_agent_auto_launch =
            ShortcutBinding::parse("none").expect("valid none");
        let msg_unbound = app.agent_launch_status_msg("Claude", "claude --continue");
        assert_eq!(msg_unbound, "Launched Claude (claude --continue)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_add_project_hint_and_shortcut_persist_globally() {
        let dir = std::env::temp_dir().join(format!(
            "micro_ide_add_project_hint_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo_a = dir.join("repo-a");
        let repo_b = dir.join("repo-b");
        let global_path = dir.join("global_settings.json");
        std::fs::create_dir_all(&repo_a).unwrap();
        std::fs::create_dir_all(&repo_b).unwrap();
        std::fs::write(&global_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.global_settings_path = global_path.clone();
        app.settings_path = global_path.clone();
        app.settings.projects = vec![repo_a.to_string_lossy().to_string()];
        app.local_term_cwd = Some(repo_b.clone());

        let key = app
            .settings
            .shortcuts
            .add_project
            .primary_display()
            .to_string();
        assert_eq!(key, format!("{}+B", ALT_MOD_LABEL));
        assert!(
            app.settings
                .shortcuts
                .add_project
                .matches_crossterm(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT))
        );

        // Already configured project -> no hint
        app.status_msg = "Ready".into();
        assert!(!app.maybe_hint_add_project_for(&repo_a));
        assert_eq!(app.status_msg, "Ready");

        // Unconfigured project with warning/error -> does not clobber existing warning
        app.status_msg = "Settings error: bad json".into();
        assert!(!app.maybe_hint_add_project_for(&repo_b));
        assert_eq!(app.status_msg, "Settings error: bad json");

        // Unconfigured project with Ready status -> shows shortcut hint and activates it
        app.status_msg = "Ready".into();
        assert!(app.maybe_hint_add_project_for(&repo_b));
        assert!(app.status_msg.contains("Not in projects"));
        assert!(app.status_msg.contains(&key));
        assert_eq!(
            app.active_status_hint(),
            Some(super::StatusHintAction::AddProject)
        );

        // Once status_msg changes/clears, the status hint shortcut is no longer active
        app.status_msg.clear();
        assert_eq!(app.active_status_hint(), None);

        // Agent launch status activates SetAgentAutoLaunch hint only while shown
        app.set_agent_launch_status("Claude", "claude --continue");
        assert_eq!(
            app.active_status_hint(),
            Some(super::StatusHintAction::SetAgentAutoLaunch)
        );
        app.status_msg = "Something else".into();
        assert_eq!(app.active_status_hint(), None);

        // Closing startup Recents modal shows hint when current path is not in projects
        app.status_msg = "Ready".into();
        app.project_modal = Some(super::ProjectModalState {
            entries: Vec::new(),
            query: String::new(),
            selected: 0,
            mode: super::ProjectModalMode::List,
            error: None,
            status: None,
            is_recents: true,
        });
        app.close_project_modal();
        assert!(app.project_modal.is_none());
        assert!(app.status_msg.contains(&key));

        // Closing regular (non-recents) Projects modal does not trigger startup hint
        app.status_msg = "Ready".into();
        app.open_project_modal();
        app.close_project_modal();
        assert_eq!(app.status_msg, "Ready");

        // Adding current project persists globally and clears future hints for that path
        app.add_current_project();
        assert!(app.status_msg.contains("Added project"));
        assert!(app.add_project_hint_msg(&repo_b).is_none());
        let global_raw = std::fs::read_to_string(&global_path).unwrap();
        assert!(global_raw.contains("repo-b"));

        // Unbound shortcut -> no hint even for an unconfigured path
        let repo_c = dir.join("repo-c");
        std::fs::create_dir_all(&repo_c).unwrap();
        app.settings.shortcuts.add_project =
            ShortcutBinding::parse("none").expect("valid none");
        assert!(app.add_project_hint_msg(&repo_c).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
