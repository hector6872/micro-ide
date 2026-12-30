//! Mouse event handling (clicks, double-click word selection, drag selection, scrolling).

#[allow(unused_imports)]
use super::*;

impl TuiState {
    #[allow(unused_variables, clippy::too_many_lines)]
    pub(super) fn handle_mouse_event(&mut self, mouse: crossterm::event::MouseEvent) {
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
                    if !matches!(mouse.kind, MouseEventKind::Moved) {
                        *needs_redraw = true;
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
                                    last_left_click,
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
                                        *markdown_preview_body_area,
                                        SelectionTarget::MarkdownPreview,
                                        mouse.column,
                                        mouse.row,
                                        is_double_click,
                                        last_frame_buffer.as_ref(),
                                        last_selected_text,
                                        app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                *last_left_click = None;
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    modal.pending_link_click = None;
                                }
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    app,
                                    main_pty,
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
                                    app.finish_panel_selection(last_selected_text);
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
                                    app,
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
                                    app,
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
                                    app,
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
                                    app,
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
                                    last_left_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                let selection_rect = if commit_detail_body_area.contains(pos) {
                                    Some((*commit_detail_body_area, SelectionTarget::CommitDetail))
                                } else if commit_detail_meta_area.contains(pos) {
                                    Some((*commit_detail_meta_area, SelectionTarget::ScreenOnly))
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
                                        last_selected_text,
                                        app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                *last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    app,
                                    main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(last_selected_text);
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
                                    app,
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
                                    app,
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
                                    app,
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
                                    app,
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
                                        last_left_click,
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
                                                    *branch_diff_list_area,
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
                                                    *branch_diff_body_area,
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
                                            last_selected_text,
                                            app,
                                            &main_pty,
                                            remote_pty.as_ref(),
                                            agent_pty.as_ref(),
                                        );
                                    }
                                }
                                MouseEventKind::Drag(MouseButton::Left) => {
                                    *last_left_click = None;
                                    update_panel_selection_on_drag(
                                        mouse.column,
                                        mouse.row,
                                        app,
                                        main_pty,
                                        remote_pty.as_mut(),
                                        agent_pty.as_mut(),
                                    );
                                }
                                MouseEventKind::Up(MouseButton::Left) => {
                                    app.finish_panel_selection(last_selected_text);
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
                                            app,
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
                                            app,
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
                                        app,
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
                                        app,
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
                                *editor_double_click_active = false;
                                let is_double_click =
                                    !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                        && register_left_click(
                                            last_left_click,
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
                                            *editor_double_click_active = true;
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
                                        (*editor_inner_area).into(),
                                        app.settings.tab_size,
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                *last_left_click = None;
                                if !*editor_double_click_active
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
                                        (*editor_inner_area).into(),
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
                                *editor_double_click_active = false;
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
                                    app,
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
                                    app,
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
                                *commit_double_click_active = false;
                                if commit_push_checkbox_hit.contains(pos) {
                                    app.commit_and_push = !app.commit_and_push;
                                } else if commit_input_area.contains(pos) {
                                    let is_double_click =
                                        !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                            && register_left_click(
                                                last_left_click,
                                                mouse.column,
                                                mouse.row,
                                                Instant::now(),
                                            );
                                    let prev_cursor =
                                        clamp_char_boundary(&app.commit_msg, app.commit_cursor);
                                    let clicked_offset = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        (*commit_input_area).into(),
                                        *commit_input_scroll_y,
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
                                            *commit_double_click_active = true;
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
                                *last_left_click = None;
                                if !*commit_double_click_active
                                    && app.commit_selection_anchor.is_some()
                                    && commit_input_area.width > 0
                                    && commit_input_area.height > 0
                                {
                                    app.commit_cursor = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        (*commit_input_area).into(),
                                        *commit_input_scroll_y,
                                        mouse.column,
                                        mouse.row,
                                    );
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                *commit_double_click_active = false;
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
                                        (*tag_name_input_area).into(),
                                        *tag_name_scroll_x,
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
                                        (*tag_message_input_area).into(),
                                        *tag_message_scroll_x,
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
                                    last_left_click,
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
                                            *agent_queue_list_area,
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
                                        selection_rect = Some((*agent_body_area, target));
                                    }
                                } else if files_open_hit.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    app.open_repo_folder();
                                } else if files_area.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    if files_list_area.contains(pos) {
                                        selection_rect =
                                            Some((*files_list_area, SelectionTarget::ScreenOnly));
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
                                            Some((*history_list_area, SelectionTarget::ScreenOnly));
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
                                            Some((*diff_body_area, SelectionTarget::Diff));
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
                                            Some((*term_body_area, SelectionTarget::LocalPty));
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
                                        selection_rect = Some((*remote_body_area, target));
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
                                        last_selected_text,
                                        app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                *last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    app,
                                    main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(last_selected_text);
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
                                    if let Some(pty) = agent_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            *agent_body_area,
                                            mouse.column,
                                            mouse.row,
                                        );
                                    }
                                } else if term_body_area.contains(pos) {
                                    main_pty.scroll_mouse_rect(
                                        up,
                                        3,
                                        *term_body_area,
                                        mouse.column,
                                        mouse.row,
                                    );
                                } else if remote_body_area.contains(pos) {
                                    if let Some(pty) = remote_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            *remote_body_area,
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
                                    app,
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
}
