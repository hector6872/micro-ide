//! Ratatui widget and line-formatting helpers for the terminal UI.

use crossterm::{execute, terminal::SetTitle};
use ratatui::{
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, ListItem, Padding, Paragraph},
};
use std::{io::Write, path::Path};

use crate::domain::{
    editor::{
        clamp_char_boundary, next_char_boundary, truncate_with_ellipsis, wrap_words_to_width,
        wrapped_text_height,
    },
    git::{CommitLocation, DiffStats, HistoryEntry, ParentDiffStats},
    modals::Focus,
    os::{format_osc7_sequence, format_terminal_title, is_apple_terminal},
    palette::{REVERT_ALL_SHORTCUT, format_palette_shortcut},
    settings::{AgentLauncher, AgentPanelPosition},
    shortcuts::ShortcutsConfig,
    theme::Theme,
};

pub fn apply_terminal_title(root: &Path, last_title: &mut String) {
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

pub fn format_palette_item_line_with_badge(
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
pub fn format_palette_item_line(
    label: &str,
    shortcut: &str,
    width: usize,
    muted_color: Color,
) -> Line<'static> {
    format_palette_item_line_with_badge(label, shortcut, false, width, Color::Cyan, muted_color)
}

pub fn format_status_bar_items(items: &[(&str, &str)], theme: &Theme) -> Line<'static> {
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
        spans.push(Span::styled(
            suffix,
            Style::default().fg(theme.muted_color.into()),
        ));
    }
    Line::from(spans)
}

#[allow(clippy::too_many_arguments)]
pub fn format_status_bar_right(
    shortcuts: &ShortcutsConfig,
    theme: &Theme,
    focus: Focus,
    agent_passthrough: bool,
    agent_running: bool,
    agent_queue_editing: bool,
    selected_is_markdown: bool,
    zoomed: bool,
    resize_mode: bool,
) -> Line<'static> {
    if resize_mode {
        return Line::from(vec![
            Span::styled(
                " RESIZE MODE ",
                Style::default()
                    .fg(theme.accent_color.into())
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED),
            ),
            Span::styled("  ·  ", Style::default().fg(theme.muted_color.into())),
            Span::styled(
                "←/→/↑/↓ Resize · Tab Panel · = Reset · Esc Exit ",
                Style::default().fg(theme.status_color.into()),
            ),
        ]);
    }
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
        let zoom = shortcuts.toggle_panel_zoom.primary_display();
        if !zoom.is_empty() {
            items.push((zoom, if zoomed { "Unzoom" } else { "Zoom" }));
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

pub fn diff_stat_spans(stats: DiffStats, theme: &Theme) -> Vec<Span<'static>> {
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

pub fn truncate_styled_segments(segments: Vec<(String, Style)>, max_chars: usize) -> Line<'static> {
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

pub fn build_agent_launcher_lines(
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

pub fn parent_summary_line(
    parent: &ParentDiffStats,
    max_width: u16,
    theme: &Theme,
) -> Line<'static> {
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

pub fn files_summary_line(file_count: usize, stats: DiffStats, theme: &Theme) -> Line<'static> {
    let noun = if file_count == 1 { "file" } else { "files" };
    let mut spans = vec![Span::styled(
        format!("  {file_count} {noun}"),
        Style::default().fg(theme.status_color.into()),
    )];
    spans.extend(diff_stat_spans(stats, theme));
    Line::from(spans)
}

pub fn files_panel_rows(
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

pub fn history_entry_badge(entry: &HistoryEntry, theme: &Theme) -> (&'static str, Color) {
    if !entry.on_current_branch {
        return ("  ", theme.status_color.into());
    }
    match entry.location {
        CommitLocation::LocalOnly => ("↑ ", theme.accent_color.into()),
        CommitLocation::RemoteOnly => ("↓ ", theme.diff_hunk_color.into()),
        CommitLocation::Both => ("✓ ", theme.diff_add_color.into()),
    }
}

pub fn format_history_selected_lines<'a>(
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

pub fn build_list_row_to_item_map(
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

pub fn format_history_line<'a>(entry: &'a HistoryEntry, theme: &Theme) -> Line<'a> {
    let (badge, badge_color) = history_entry_badge(entry, theme);
    let summary_color = if entry.on_current_branch {
        theme.fg_color
    } else {
        theme.status_color
    };
    let mut spans = vec![
        Span::styled(badge, Style::default().fg(badge_color)),
        Span::styled(
            entry.summary.as_str(),
            Style::default().fg(summary_color.into()),
        ),
    ];
    if entry.has_body {
        spans.push(Span::styled(
            " …",
            Style::default().fg(theme.accent_color.into()),
        ));
    }
    Line::from(spans)
}

pub fn compute_agent_panel_body_width(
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

pub fn split_panel_with_header(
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

pub fn render_terminal_header(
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
            Paragraph::new(Span::styled(
                text,
                Style::default().fg(theme.muted_color.into()),
            )),
            min_tab_rect,
        );
    }

    (body_rect, min_tab_rect, right_rect)
}

pub fn dim_background(f: &mut ratatui::Frame) {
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

pub fn popup_block<'a>(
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

pub fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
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

pub fn centered_fixed_rect(max_width: u16, height: u16, r: Rect) -> Rect {
    let w = max_width.min(r.width.saturating_sub(2).max(1)).min(r.width);
    let h = height.min(r.height.saturating_sub(2).max(1)).min(r.height);
    let x = r.x + r.width.saturating_sub(w) / 2;
    let y = r.y + r.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

pub fn wrapped_lines_height(lines: &[Line<'_>], max_width: u16) -> u16 {
    let joined = lines
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    wrapped_text_height(&joined, max_width)
}

pub struct AgentQueueListParams<'a> {
    pub sel: usize,
    pub is_adding: bool,
    pub editing_idx: Option<usize>,
    pub edit_input: &'a str,
    pub edit_cursor: usize,
    pub edit_selection: Option<(usize, usize)>,
    pub list_width: u16,
    pub list_height: u16,
    pub q_active: bool,
    pub theme: &'a Theme,
}

/// Builds `Local Queue` list items, wrapping only the selected item and truncating others.
pub fn build_agent_queue_list_items(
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
pub fn max_list_offset(items: &[ListItem], viewport_height: u16) -> usize {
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

pub fn build_queue_input_line(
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
pub fn highlight_editor_line(
    line: &str,
    query: &str,
    tab_size: usize,
    theme: &Theme,
) -> Line<'static> {
    highlight_editor_line_with_selection(line, query, None, tab_size, theme)
}

pub fn highlight_editor_line_with_selection(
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

pub fn highlight_editor_line_search_only(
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
