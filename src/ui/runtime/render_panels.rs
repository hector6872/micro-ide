//! Main workspace panel rendering (files, history, diff, terminals, agent, status bar).

#[allow(unused_imports)]
use super::*;

impl TuiState {
    #[allow(unused_variables, clippy::too_many_lines)]
    pub(super) fn draw_main_panels(&mut self, f: &mut ratatui::Frame) -> Style {
        let Self {
            app,
            shell_name,
            main_pty,
            remote_pty,
            remote_last_size,
            agent_pty,
            agent_last_size,
            files_area,
            files_list_area,
            branch_diff_files_area,
            branch_diff_list_area,
            branch_diff_pane_area,
            branch_diff_body_area,
            commit_detail_meta_area,
            commit_detail_body_area,
            markdown_preview_body_area,
            markdown_preview_files_list_area,
            markdown_preview_summary_list_area,
            files_open_hit,
            history_area,
            history_list_area,
            history_row_items,
            history_open_hit,
            diff_area,
            diff_body_area,
            term_area,
            term_body_area,
            local_term_external_hit,
            remote_term_area,
            remote_body_area,
            minimized_term_tab_area,
            remote_exit_hit,
            remote_host_hits,
            agent_area,
            agent_body_area,
            agent_passthrough_hit,
            status_passthrough_hit,
            status_update_hit,
            commit_push_checkbox_hit,
            commit_input_area,
            commit_input_scroll_y,
            push_force_checkbox_hit,
            tag_push_checkbox_hit,
            tag_name_field_hit,
            tag_name_input_area,
            tag_name_scroll_x,
            tag_message_field_hit,
            tag_message_input_area,
            tag_message_scroll_x,
            agent_quick_hits,
            agent_queue_area,
            agent_queue_list_area,
            agent_queue_item_heights,
            editor_inner_area,
            last_selected_text,
            last_frame_buffer,
            last_left_click,
            editor_double_click_active,
            commit_double_click_active,
            needs_redraw,
        } = self;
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

        *files_area = Rect::default();
        *files_list_area = Rect::default();
        *files_open_hit = Rect::default();
        *history_area = Rect::default();
        *history_list_area = Rect::default();
        history_row_items.clear();
        *history_open_hit = Rect::default();
        *diff_area = Rect::default();
        *diff_body_area = Rect::default();
        *term_area = Rect::default();
        *term_body_area = Rect::default();
        *local_term_external_hit = Rect::default();
        *remote_term_area = Rect::default();
        *remote_body_area = Rect::default();
        *minimized_term_tab_area = Rect::default();
        *remote_exit_hit = Rect::default();
        remote_host_hits.clear();
        *agent_area = Rect::default();
        *agent_body_area = Rect::default();
        *agent_passthrough_hit = Rect::default();
        *status_passthrough_hit = Rect::default();
        *status_update_hit = Rect::default();
        *commit_push_checkbox_hit = Rect::default();
        *commit_input_area = Rect::default();
        *commit_input_scroll_y = 0;
        *push_force_checkbox_hit = Rect::default();
        *tag_push_checkbox_hit = Rect::default();
        *tag_name_field_hit = Rect::default();
        *tag_name_input_area = Rect::default();
        *tag_name_scroll_x = 0;
        *tag_message_field_hit = Rect::default();
        *tag_message_input_area = Rect::default();
        *tag_message_scroll_x = 0;
        agent_quick_hits.clear();
        *agent_queue_area = Rect::default();
        *agent_queue_list_area = Rect::default();
        agent_queue_item_heights.clear();

        let zoomed_panel = app.zoomed_panel;
        let (
            opt_files_rect,
            opt_history_rect,
            opt_diff_rect,
            opt_local_rect,
            opt_remote_rect,
            remote_has_left_border,
            opt_agent_rect,
            agent_has_side_border,
            opt_zoomed_queue_rect,
        ) = if let Some(zoomed) = zoomed_panel {
            let zoom_inner = Block::default()
                .padding(Padding::horizontal(1))
                .inner(root_rows[0]);
            match zoomed {
                Focus::Files => {
                    *files_area = root_rows[0];
                    (
                        Some(zoom_inner),
                        None,
                        None,
                        None,
                        None,
                        false,
                        None,
                        false,
                        None,
                    )
                }
                Focus::History => {
                    *history_area = root_rows[0];
                    (
                        None,
                        Some(zoom_inner),
                        None,
                        None,
                        None,
                        false,
                        None,
                        false,
                        None,
                    )
                }
                Focus::Diff => {
                    *diff_area = root_rows[0];
                    (
                        None,
                        None,
                        Some(zoom_inner),
                        None,
                        None,
                        false,
                        None,
                        false,
                        None,
                    )
                }
                Focus::Term => {
                    *term_area = root_rows[0];
                    (
                        None,
                        None,
                        None,
                        Some(zoom_inner),
                        None,
                        false,
                        None,
                        false,
                        None,
                    )
                }
                Focus::RemoteTerm => {
                    *remote_term_area = root_rows[0];
                    (
                        None,
                        None,
                        None,
                        None,
                        Some(zoom_inner),
                        false,
                        None,
                        false,
                        None,
                    )
                }
                Focus::Agent => {
                    *agent_area = root_rows[0];
                    (
                        None,
                        None,
                        None,
                        None,
                        None,
                        false,
                        Some(zoom_inner),
                        false,
                        None,
                    )
                }
                Focus::AgentQueue => {
                    *agent_queue_area = root_rows[0];
                    (
                        None,
                        None,
                        None,
                        None,
                        None,
                        false,
                        None,
                        false,
                        Some(zoom_inner),
                    )
                }
            }
        } else {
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

            *files_area = left_rows[0];
            *history_area = left_rows[2];
            *diff_area = cols[1];

            // 2. Integrated terminals (Local + Remote split 50/50, or maximized with bottom tab)
            let term_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                .padding(Padding::horizontal(1));
            let term_inner = term_block.inner(main_rows[1]);
            f.render_widget(term_block, main_rows[1]);

            let (opt_local_rect, opt_remote_rect) = match app.terminal_maximized {
                TerminalMaximized::None => {
                    let term_cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .split(term_inner);
                    *term_area = term_cols[0];
                    *remote_term_area = term_cols[1];
                    (Some(term_cols[0]), Some(term_cols[1]))
                }
                TerminalMaximized::Local => {
                    *term_area = term_inner;
                    *remote_term_area = Rect::default();
                    (Some(term_inner), None)
                }
                TerminalMaximized::Remote => {
                    *term_area = Rect::default();
                    *remote_term_area = term_inner;
                    (None, Some(term_inner))
                }
            };

            (
                Some(left_rows[0]),
                Some(left_rows[2]),
                Some(diff_inner),
                opt_local_rect,
                opt_remote_rect,
                app.terminal_maximized == TerminalMaximized::None,
                opt_agent_area,
                true,
                None,
            )
        };

        // Modified files panel
        if let Some(files_rect) = opt_files_rect {
            let (files_header_row, files_parent_row, files_local_row, files_body) =
                files_panel_rows(files_rect, app.parent_diff_stats.is_some());
            let files_title = if zoomed_panel == Some(Focus::Files) {
                "FILES [ZOOM]"
            } else {
                "FILES"
            };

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
                    files_title,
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
                *files_open_hit = header_cols[1];
            } else {
                split_panel_with_header(
                    f,
                    files_header_row,
                    files_title,
                    None,
                    app.focus == Focus::Files,
                    &app.settings.theme,
                );
                *files_open_hit = Rect::default();
            }
            if let Some(parent_row) = files_parent_row
                && let Some(ref parent_stats) = app.parent_diff_stats
            {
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
            *files_list_area = files_body;
            if app.files.is_empty() {
                app.files_list_state.select(None);
                *app.files_list_state.offset_mut() = 0;
            } else {
                app.files_list_state.select(Some(app.selected_file));
            }
            let mut files_state = to_ratatui_list_state(&app.files_list_state);
            f.render_stateful_widget(files_widget, files_body, &mut files_state);
            sync_from_ratatui_list_state(&mut app.files_list_state, &files_state);
        }

        // History panel
        if let Some(history_rect) = opt_history_rect {
            let history_title = match (
                app.history_branch_only,
                zoomed_panel == Some(Focus::History),
            ) {
                (true, true) => "HISTORY (branch) [ZOOM]",
                (true, false) => "HISTORY (branch)",
                (false, true) => "HISTORY [ZOOM]",
                (false, false) => "HISTORY",
            };
            let (history_header_row, history_body_full) = if history_rect.height >= 2 {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Fill(1)])
                    .split(history_rect);
                (Some(rows[0]), rows[1])
            } else {
                (None, history_rect)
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
                    *history_open_hit = header_cols[1];
                } else {
                    split_panel_with_header(
                        f,
                        header_row,
                        history_title,
                        None,
                        app.focus == Focus::History,
                        &app.settings.theme,
                    );
                    *history_open_hit = Rect::default();
                }
            } else {
                *history_open_hit = Rect::default();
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
            *history_list_area = history_body;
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
            *history_row_items = build_list_row_to_item_map(
                &history_item_heights,
                app.history_list_state.offset(),
                history_body.height,
            );
        }

        // Git Diff panel
        if let Some(diff_inner) = opt_diff_rect {
            let base_diff_title =
                diff_panel_title(app.settings.diff_ignore_whitespace, app.diff_wrap);
            let diff_title = if zoomed_panel == Some(Focus::Diff) {
                format!("{base_diff_title} [ZOOM]")
            } else {
                base_diff_title.to_string()
            };
            let diff_body = split_panel_with_header(
                f,
                diff_inner,
                &diff_title,
                None,
                app.focus == Focus::Diff,
                &app.settings.theme,
            );
            *diff_body_area = diff_body;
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
        }

        let remote_tab_title = match &app.remote_term_state {
            RemoteTermState::Connected { host } => format!("REMOTE · {host}"),
            RemoteTermState::Local => format!("AUX · {shell_name}"),
            RemoteTermState::Exited { host, .. } => format!("REMOTE · {host} (disconnected)"),
            RemoteTermState::Selecting | RemoteTermState::EnteringHost => {
                "REMOTE · SSH".to_string()
            }
        };

        if let Some(local_rect) = opt_local_rect {
            let local_title = if zoomed_panel == Some(Focus::Term) {
                format!("LOCAL · {shell_name} [ZOOM]")
            } else {
                format!("LOCAL · {shell_name}")
            };
            let min_tab = (zoomed_panel.is_none()
                && app.terminal_maximized == TerminalMaximized::Local)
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
                *minimized_term_tab_area = min_hit;
            }
            *local_term_external_hit = ext_hit;
            *term_body_area = term_body;
            render_pty_widget(
                f,
                term_body,
                main_pty,
                app.focus == Focus::Term,
                !app.has_modal_open(),
                app.settings.theme.muted_color.into(),
            );
        }

        if let Some(remote_rect) = opt_remote_rect {
            let remote_inner = if remote_has_left_border {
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
            let min_tab = (zoomed_panel.is_none()
                && app.terminal_maximized == TerminalMaximized::Remote)
                .then_some(local_title.as_str());
            let remote_title = if zoomed_panel == Some(Focus::RemoteTerm) {
                format!("{remote_tab_title} [ZOOM]")
            } else {
                remote_tab_title.clone()
            };
            let right_action = (app.remote_term_state == RemoteTermState::Local)
                .then_some(("exit to return", app.settings.theme.muted_color.into()));
            let (remote_body, min_hit, exit_hit) = render_terminal_header(
                f,
                remote_inner,
                &remote_title,
                app.focus == Focus::RemoteTerm,
                right_action,
                min_tab,
                &app.settings.theme,
            );
            if min_hit.width > 0 {
                *minimized_term_tab_area = min_hit;
            }
            *remote_exit_hit = exit_hit;
            *remote_body_area = remote_body;
            *remote_last_size = (remote_body.height.max(1), remote_body.width.max(1));

            if let Some(pty) = remote_pty {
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
                        let host_focused = app.focus == Focus::RemoteTerm && !app.has_modal_open();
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
        let mut queue_render_area: Option<(Rect, bool)> = opt_zoomed_queue_rect.map(|r| (r, false));
        if let Some(a_area) = opt_agent_rect {
            *agent_area = a_area;
            let agent_inner = if agent_has_side_border {
                let side_border = match app.settings.agent_panel_position {
                    AgentPanelPosition::Left => Borders::RIGHT,
                    AgentPanelPosition::Right => Borders::LEFT,
                };
                let agent_block = Block::default()
                    .borders(side_border)
                    .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                    .padding(Padding::horizontal(1));
                let inner = agent_block.inner(a_area);
                f.render_widget(agent_block, a_area);
                inner
            } else {
                a_area
            };

            let base_agent_title = if agent_pty.is_some() {
                app.agent_active_launcher
                    .and_then(|i| app.settings.agent_launchers.get(i))
                    .map(|l| format!("AGENT · {}", l.name))
                    .unwrap_or_else(|| "AGENT".to_string())
            } else {
                "AGENT".to_string()
            };
            let active_title = if zoomed_panel == Some(Focus::Agent) {
                format!("{base_agent_title} [ZOOM]")
            } else {
                base_agent_title
            };

            let queue_h = if zoomed_panel == Some(Focus::Agent) {
                0
            } else {
                desired_agent_queue_height(
                    &app.agent_queue,
                    app.agent_queue_selected,
                    app.agent_queue_editing.as_ref(),
                    agent_inner.width,
                    agent_inner.height,
                )
            };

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
            *agent_body_area = agent_body;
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
                *agent_passthrough_hit = header_cols[1];
                f.render_widget(
                    Paragraph::new(Span::styled(
                        stop_label,
                        Style::default().fg(app.settings.theme.stop_color.into()),
                    )),
                    header_cols[3],
                );
                agent_quick_hits.push((header_cols[3], None));

                *agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));
                if let Some(pty) = agent_pty {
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
                *agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));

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
                    let selected = app.agent_selected_launcher.min(active_launchers.len() - 1);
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
                                Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                            )
                            .highlight_symbol("› ")
                    } else {
                        List::new(items).highlight_symbol("  ")
                    };
                    let mut state = ListState::default();
                    state.select(Some(selected));
                    f.render_stateful_widget(list, list_area, &mut state);
                    let offset = state.offset();
                    for (slot, (real_idx, _)) in active_launchers.iter().enumerate().skip(offset) {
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
                && let Some(ref diff_text) = folder_diff
            {
                f.render_widget(
                    Paragraph::new(Span::styled(
                        diff_text.as_str(),
                        Style::default().fg(app.settings.theme.accent_color.into()),
                    )),
                    folder_diff_row,
                );
            }

            if queue_area.height > 0 {
                queue_render_area = Some((queue_area, true));
            }
        }

        // 2c. Bottom Agent Message Queue panel (or 100% zoomed Agent Queue)
        if let Some((queue_area, with_top_border)) = queue_render_area {
            *agent_queue_area = queue_area;
            let q_active = app.focus == Focus::AgentQueue;
            let q_inner = if with_top_border {
                let q_border_color = if q_active {
                    app.settings.theme.accent_color
                } else {
                    app.settings.theme.divider_color
                };
                let q_block = Block::default()
                    .borders(Borders::TOP)
                    .border_style(Style::default().fg(q_border_color.into()));
                let inner = q_block.inner(queue_area);
                f.render_widget(q_block, queue_area);
                inner
            } else {
                queue_area
            };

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

                let q_title = if zoomed_panel == Some(Focus::AgentQueue) {
                    "LOCAL QUEUE [ZOOM]"
                } else {
                    "LOCAL QUEUE"
                };
                split_panel_with_header(f, q_header, q_title, None, q_active, &app.settings.theme);

                // Queue items list or empty hint
                if q_list_area.height > 0 {
                    *agent_queue_list_area = q_list_area;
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
                        *agent_queue_item_heights =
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
                        let mut q_state = to_ratatui_list_state(&app.agent_queue_list_state);
                        f.render_stateful_widget(q_list, q_list_area, &mut q_state);
                        sync_from_ratatui_list_state(&mut app.agent_queue_list_state, &q_state);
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
        } else if app.agent_done_notify || app.resize_mode {
            Style::default()
                .fg(app.settings.theme.accent_color.into())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(app.settings.theme.status_color.into())
        };
        let mut status_spans = vec![Span::raw(" ")];
        if let Some(ref latest) = app.available_update {
            let badge = format!("[↑ v{latest}]");
            let badge_w = badge.chars().count() as u16;
            if status_cols[0].width > badge_w + 2 {
                *status_update_hit = Rect::new(status_cols[0].x + 1, status_cols[0].y, badge_w, 1);
                status_spans.push(Span::styled(
                    badge,
                    Style::default()
                        .fg(app.settings.theme.accent_color.into())
                        .add_modifier(Modifier::BOLD),
                ));
                status_spans.push(Span::raw(" "));
            }
        }
        status_spans.push(Span::styled(app.status_msg.as_str(), status_style));
        let status_left = Paragraph::new(Line::from(status_spans));
        f.render_widget(status_left, status_cols[0]);

        let shortcuts = Paragraph::new(format_status_bar_right(
            &app.settings.shortcuts,
            &app.settings.theme,
            app.focus,
            app.agent_passthrough,
            app.agent_active_launcher.is_some(),
            app.agent_queue_editing.is_some(),
            app.selected_file_is_markdown(),
            app.zoomed_panel.is_some(),
            app.resize_mode,
        ))
        .alignment(Alignment::Right);
        f.render_widget(shortcuts, status_cols[1]);
        if !app.resize_mode && app.is_agent_passthrough_active() {
            *status_passthrough_hit = status_cols[1];
        }

        if app.editing_file.is_some()
            || app.commit_popup
            || app.confirm_revert.is_some()
            || app.confirm_push.is_some()
            || app.confirm_history_reset.is_some()
            || app.tag_modal.is_some()
            || app.confirm_agent_queue_delete.is_some()
            || app.resize_persist_prompt
            || app.worktree_modal.is_some()
            || app.project_modal.is_some()
            || app.terminal_commands_modal.is_some()
            || app.branch_diff_modal.is_some()
            || app.commit_detail_modal.is_some()
            || app.markdown_preview_modal.is_some()
            || app.update_modal.is_some()
            || app.palette_open
        {
            dim_background(f);
        }

        base_style
    }
}
