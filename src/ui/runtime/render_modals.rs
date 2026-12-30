//! Floating modal and popup rendering (editor, commit, worktrees, diffs, markdown, palette).

#[allow(unused_imports)]
use super::*;

impl TuiState {
    #[allow(unused_variables, clippy::too_many_lines)]
    pub(super) fn draw_modals(&mut self, f: &mut ratatui::Frame, base_style: Style) {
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
                *editor_inner_area = cols[1];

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
                f.render_widget(editor, *editor_inner_area);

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
                *editor_inner_area = Rect::default();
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
                    *commit_input_area = input_area;
                    *commit_input_scroll_y = scroll_y;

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
                        *commit_push_checkbox_hit = cb_area;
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

                    *tag_name_field_hit = name_area;
                    *tag_message_field_hit = msg_area;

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
                    *tag_name_input_area = name_val_rect;
                    *tag_name_scroll_x = name_scroll;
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
                    *tag_message_input_area = msg_val_rect;
                    *tag_message_scroll_x = msg_scroll;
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
                        *tag_push_checkbox_hit = cb_area;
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
                        *push_force_checkbox_hit = cb_area;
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
            *branch_diff_files_area = Rect::default();
            *branch_diff_list_area = Rect::default();
            *branch_diff_pane_area = Rect::default();
            *branch_diff_body_area = Rect::default();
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
                        *branch_diff_files_area = panes[0];
                        *branch_diff_pane_area = panes[1];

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
                        *branch_diff_list_area = left_chunks[1];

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
                        *branch_diff_body_area = right_inner;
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
            *commit_detail_meta_area = Rect::default();
            *commit_detail_body_area = Rect::default();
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
                *commit_detail_meta_area = Rect::new(
                    chunks[0].x,
                    chunks[0].y,
                    chunks[0].width,
                    chunks[0].height.saturating_sub(1),
                );
                *commit_detail_body_area = chunks[1];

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
            *markdown_preview_body_area = Rect::default();
            *markdown_preview_files_list_area = Rect::default();
            *markdown_preview_summary_list_area = Rect::default();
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

                    *markdown_preview_files_list_area = files_inner;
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

                    *markdown_preview_summary_list_area = summary_inner;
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
                *markdown_preview_body_area = content_rect;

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
            *last_frame_buffer = Some(f.buffer_mut().clone());
            if app.supports_panel_selection() {
                if let Some(ref sel) = app.panel_selection {
                    let scroll = selection_scroll_offset(
                        sel.target,
                        &app,
                        &main_pty,
                        remote_pty.as_ref(),
                        agent_pty.as_ref(),
                    );
                    *last_selected_text = Some(extract_panel_selection_text_with_sources(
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
                    *last_selected_text = None;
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
                *last_selected_text = None;
                app.panel_copy_flash = None;
            }
                if !outer_supports_truecolor() {
                    quantize_buffer_rgb_to_256(f.buffer_mut());
                }

    }
}
