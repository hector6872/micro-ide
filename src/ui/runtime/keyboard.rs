//! Keyboard and bracketed-paste event handling.

#[allow(unused_imports)]
use super::*;

impl TuiState {
    /// Handles a key event. Returns `true` when the user requested quitting the application.
    #[allow(unused_variables, clippy::too_many_lines)]
    pub(super) fn handle_key_event(&mut self, key: crossterm::event::KeyEvent) -> bool {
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
                    if key.kind == KeyEventKind::Release {
                        return false;
                    }
                    *needs_redraw = true;
                    // 0a. If the command palette is open (works on top of any modal or panel)
                    if app.palette_open {
                        let is_palette_toggle = app.settings.shortcuts.palette.matches_crossterm(&key);
                        if is_palette_toggle || key.code == KeyCode::Esc {
                            app.palette_open = false;
                            app.palette_query.clear();
                            app.palette_selected = 0;
                            return false;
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
                                            (*editor_inner_area).into(),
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
                                        (*editor_inner_area).into(),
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
                            return true;
                        }
                        return false;
                    }
                    if !app.is_agent_passthrough_active()
                        && app.settings.shortcuts.palette.matches_crossterm(&key)
                    {
                        app.palette_open = true;
                        app.palette_query.clear();
                        app.palette_selected = 0;
                        return false;
                    }
                    // 0. If the worktree modal is open
                    if let Some(mode) = app.worktree_modal.as_ref().map(|m| m.mode.clone()) {
                        let is_worktree_toggle = app.settings.shortcuts.worktrees.matches_crossterm(&key);
                        match mode {
                            WorktreeModalMode::List => {
                                if is_worktree_toggle || key.code == KeyCode::Esc {
                                    app.worktree_modal = None;
                                    return false;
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
                                    return false;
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
                        return false;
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
                            return false;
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
                                return false;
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
                            return false;
                        }
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(last_selected_text);
                            return false;
                        }
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::GotoLine;
                                modal.prompt_input.clear();
                            }
                            return false;
                        }
                        if ctrl_or_super
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('f') | KeyCode::Char('F'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::Search;
                                modal.prompt_input.clear();
                            }
                            return false;
                        }
                        if key.code == KeyCode::F(3)
                            || (key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT)
                                && key.code == KeyCode::Char('n'))
                        {
                            app.markdown_preview_find_next(true);
                            return false;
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
                            return false;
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
                        return false;
                    }
                    // 0b2. If the commit detail modal is open
                    if app.commit_detail_modal.is_some() {
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(last_selected_text);
                            return false;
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
                            return false;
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
                        return false;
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
                                    app.copy_active_panel_selection(last_selected_text);
                                    return false;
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
                        return false;
                    }
                    // 0b. If the project modal is open
                    if let Some(mode) = app.project_modal.as_ref().map(|m| m.mode.clone()) {
                        match mode {
                            ProjectModalMode::List => {
                                if key.code == KeyCode::Esc {
                                    app.close_project_modal();
                                    return false;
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
                        return false;
                    }
                    // 0c. If the local terminal favorite commands modal is open
                    if let Some(mode) = app.terminal_commands_modal.as_ref().map(|m| m.mode.clone())
                    {
                        let is_toggle = app.settings.shortcuts.terminal_commands.matches_crossterm(&key);
                        match mode {
                            TerminalCommandsModalMode::List => {
                                if is_toggle || key.code == KeyCode::Esc {
                                    app.terminal_commands_modal = None;
                                    return false;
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
                        return false;
                    }
                    if !app.has_modal_open()
                        && app.panel_selection.is_some()
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                        && key.modifiers == KeyModifiers::ALT
                    {
                        app.copy_active_panel_selection(last_selected_text);
                        return false;
                    }
                    // 1. If the floating editor is open
                    if let Some(path) = app.editing_file.clone() {
                        app.handle_editor_key_ct(&key, &path, *editor_inner_area);
                        return false;
                    }

                    // 2. If the commit popup is open
                    if app.commit_popup {
                        app.handle_commit_popup_key_with_width_ct(
                            &key,
                            commit_input_area.width as usize,
                        );
                        return false;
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
                        return false;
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
                        return false;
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
                        return false;
                    }

                    // 2b-tag. If the add-tag modal is open
                    if app.tag_modal.is_some() {
                        app.handle_tag_modal_key_ct(&key);
                        return false;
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
                        return false;
                    }

                    if app.focus == Focus::AgentQueue && app.agent_queue_editing.is_some() {
                        app.handle_agent_queue_input_key_ct(&key);
                        return false;
                    }

                    if app.matches_agent_passthrough_shortcut_ct(&key) {
                        app.toggle_agent_passthrough();
                        return false;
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
                            return false;
                        }
                        if app.handle_global_focus_shortcut_ct(&key) {
                            return false;
                        }
                        if app.settings.shortcuts.focus_prev.matches_crossterm(&key) {
                            app.focus_prev();
                            return false;
                        }
                        if app.settings.shortcuts.focus_next.matches_crossterm(&key) {
                            app.focus_next();
                            return false;
                        }
                        if app.settings.shortcuts.quit.matches_crossterm(&key) {
                            return true;
                        }
                        if app.settings.shortcuts.commit.matches_crossterm(&key) {
                            app.commit_popup = true;
                            app.commit_cursor =
                                clamp_char_boundary(&app.commit_msg, app.commit_msg.len());
                            app.commit_selection_anchor = None;
                            return false;
                        }
                        if app.settings.shortcuts.push.matches_crossterm(&key) {
                            app.request_push();
                            return false;
                        }
                        if app.settings.shortcuts.pull.matches_crossterm(&key) {
                            app.run_git_cmd(&["pull"]);
                            return false;
                        }
                        if app.settings.shortcuts.toggle_mouse.matches_crossterm(&key) {
                            app.toggle_mouse();
                            return false;
                        }
                        if app.settings.shortcuts.toggle_agent.matches_crossterm(&key) {
                            app.toggle_agent_panel();
                            return false;
                        }
                        if app.agent_active_launcher.is_some()
                            && app.active_status_hint()
                                == Some(StatusHintAction::SetAgentAutoLaunch)
                            && app.settings.shortcuts.set_agent_auto_launch.matches_crossterm(&key)
                        {
                            app.set_active_agent_as_auto_launch();
                            return false;
                        }
                        if app.active_status_hint() == Some(StatusHintAction::AddProject)
                            && app.settings.shortcuts.add_project.matches_crossterm(&key)
                        {
                            app.add_current_project();
                            return false;
                        }
                        if app.settings.shortcuts.worktrees.matches_crossterm(&key) {
                            app.open_worktree_modal();
                            return false;
                        }
                        if app.settings.shortcuts.terminal_commands.matches_crossterm(&key) {
                            app.open_terminal_commands_modal();
                            return false;
                        }
                        if app.settings.shortcuts.toggle_term_maximize.matches_crossterm(&key) {
                            app.toggle_term_maximize();
                            return false;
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
                            if let Some(pty) = remote_pty {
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
                            if let Some(pty) = agent_pty {
                                if !app.is_agent_passthrough_active()
                                    && let Some(dir) = pty_scrollback_page_dir_ct(&key)
                                {
                                    let step =
                                        agent_body_area.height.saturating_sub(1).max(1) as usize;
                                    if pty.scroll_page(dir == PageDir::Up, step) {
                                        return false;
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

        false
    }

    #[allow(unused_variables)]
    pub(super) fn handle_paste_event(&mut self, text: String) {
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
                    *needs_redraw = true;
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
                                (*editor_inner_area).into(),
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
                        if let Some(pty) = agent_pty {
                            pty.write_paste(&text);
                            app.clear_agent_done_notify();
                        }
                    } else if app.focus == Focus::Term {
                        main_pty.write_paste(&text);
                    } else if app.focus == Focus::RemoteTerm
                        && let Some(pty) = remote_pty
                    {
                        pty.write_paste(&text);
                    }

    }
}
