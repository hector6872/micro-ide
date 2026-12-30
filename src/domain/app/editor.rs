//! Inline file editor operations on `App`.

#[allow(unused_imports)]
use super::*;

impl App {
    pub fn editor_selected_text(&self) -> Option<&str> {
        let (start, end) = self.editor_selection_range()?;
        Some(&self.editor_buf[start..end])
    }

    pub fn editor_current_line_range(&self) -> (usize, usize) {
        let cursor = clamp_char_boundary(&self.editor_buf, self.editor_cursor);
        let start = self.editor_buf[..cursor]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let end = self.editor_buf[cursor..]
            .find('\n')
            .map(|rel| cursor + rel)
            .unwrap_or(self.editor_buf.len());
        (start, end)
    }

    pub fn editor_push_undo(&mut self) {
        const MAX_UNDO: usize = 200;
        if self.editor_undo_stack.len() >= MAX_UNDO {
            self.editor_undo_stack.remove(0);
        }
        self.editor_undo_stack
            .push((self.editor_buf.clone(), self.editor_cursor));
        self.editor_redo_stack.clear();
    }

    pub fn editor_delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.editor_selection_range() else {
            self.editor_selection_anchor = None;
            return false;
        };
        self.editor_buf.drain(start..end);
        self.editor_cursor = start;
        self.editor_selection_anchor = None;
        true
    }

    pub fn editor_paste_str(&mut self, text: &str) {
        let normalized = normalize_newlines(text);
        if normalized.is_empty() && self.editor_selection_range().is_none() {
            return;
        }
        self.editor_push_undo();
        self.editor_delete_selection();
        let cursor = clamp_char_boundary(&self.editor_buf, self.editor_cursor);
        self.editor_buf.insert_str(cursor, &normalized);
        self.editor_cursor = cursor + normalized.len();
        self.editor_selection_anchor = None;
        self.refresh_editor_validation();
    }

    pub fn editor_copy_to_clipboard(&mut self) -> bool {
        let (text, is_line) = if let Some(sel) = self.editor_selected_text() {
            (sel.to_string(), false)
        } else {
            let (ls, le) = self.editor_current_line_range();
            if ls == le {
                return false;
            }
            (self.editor_buf[ls..le].to_string(), true)
        };
        match copy_to_clipboard(&text) {
            Ok(()) => {
                let chars = text.chars().count();
                self.status_msg = if is_line {
                    format!("Copied line ({chars} chars)")
                } else {
                    format!("Copied {chars} chars")
                };
                true
            }
            Err(err) => {
                self.status_msg = format!("Copy failed: {err}");
                false
            }
        }
    }

    pub fn editor_cut_to_clipboard(&mut self) -> bool {
        if let Some((start, end)) = self.editor_selection_range() {
            let text = self.editor_buf[start..end].to_string();
            let copy_res = copy_to_clipboard(&text);
            self.editor_push_undo();
            self.editor_buf.drain(start..end);
            self.editor_cursor = start;
            self.editor_selection_anchor = None;
            self.refresh_editor_validation();
            let chars = text.chars().count();
            self.status_msg = match copy_res {
                Ok(()) => format!("Cut {chars} chars"),
                Err(err) => format!("Cut ({chars} chars; clipboard error: {err})"),
            };
            true
        } else {
            let (ls, le) = self.editor_current_line_range();
            let delete_end = if le < self.editor_buf.len() {
                le + 1
            } else {
                le
            };
            if ls == delete_end {
                return false;
            }
            let text = self.editor_buf[ls..le].to_string();
            let copy_res = copy_to_clipboard(&text);
            self.editor_push_undo();
            self.editor_buf.drain(ls..delete_end);
            self.editor_cursor = ls.min(self.editor_buf.len());
            self.editor_selection_anchor = None;
            self.refresh_editor_validation();
            let chars = text.chars().count();
            self.status_msg = match copy_res {
                Ok(()) => format!("Cut line ({chars} chars)"),
                Err(err) => format!("Cut line (clipboard error: {err})"),
            };
            true
        }
    }

    pub fn editor_paste_from_clipboard(&mut self) -> bool {
        match read_from_clipboard() {
            Ok(text) => {
                let chars = text.chars().count();
                self.editor_paste_str(&text);
                self.status_msg = format!("Pasted {chars} chars");
                true
            }
            Err(err) => {
                self.status_msg = format!("Paste failed: {err}");
                false
            }
        }
    }

    pub fn editor_undo(&mut self) -> bool {
        let Some((prev_buf, prev_cursor)) = self.editor_undo_stack.pop() else {
            self.status_msg = "Nothing to undo".to_string();
            return false;
        };
        self.editor_redo_stack
            .push((self.editor_buf.clone(), self.editor_cursor));
        self.editor_buf = prev_buf;
        self.editor_cursor = clamp_char_boundary(&self.editor_buf, prev_cursor);
        self.editor_selection_anchor = None;
        self.refresh_editor_validation();
        self.status_msg = "Undo".to_string();
        true
    }

    pub fn editor_redo(&mut self) -> bool {
        let Some((next_buf, next_cursor)) = self.editor_redo_stack.pop() else {
            self.status_msg = "Nothing to redo".to_string();
            return false;
        };
        self.editor_undo_stack
            .push((self.editor_buf.clone(), self.editor_cursor));
        self.editor_buf = next_buf;
        self.editor_cursor = clamp_char_boundary(&self.editor_buf, next_cursor);
        self.editor_selection_anchor = None;
        self.refresh_editor_validation();
        self.status_msg = "Redo".to_string();
        true
    }

    pub fn handle_editor_key(
        &mut self,
        key: &KeyEvent,
        path: &str,
        editor_inner_area: ViewportRect,
    ) {
        self.editor_cursor_blink = std::time::Instant::now();
        let ctrl_or_super = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
        if self.editor_prompt == EditorPrompt::ConfirmSave {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    self.save_and_close_editor(path);
                }
                KeyCode::Char('n') | KeyCode::Char('N') => {
                    self.editing_file = None;
                    self.editor_selection_anchor = None;
                    self.editor_undo_stack.clear();
                    self.editor_redo_stack.clear();
                    self.editor_prompt = EditorPrompt::None;
                    self.editor_prompt_input.clear();
                    self.editor_validation_errors.clear();
                    self.status_msg = "Edit canceled".into();
                }
                KeyCode::Esc => {
                    self.editor_prompt = EditorPrompt::None;
                    self.editor_prompt_input.clear();
                }
                _ => {}
            }
            return;
        }
        if self.editor_prompt != EditorPrompt::None {
            if ctrl_or_super
                && !key.modifiers.contains(KeyModifiers::ALT)
                && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
            {
                if let Ok(text) = read_from_clipboard() {
                    self.editor_paste_into_prompt(&text);
                }
                return;
            }
            match key.code {
                KeyCode::Esc => {
                    self.editor_prompt = EditorPrompt::None;
                    self.editor_prompt_input.clear();
                    self.editor_prompt_cursor = 0;
                }
                KeyCode::Enter => {
                    let input = self.editor_prompt_input.trim().to_string();
                    match self.editor_prompt {
                        EditorPrompt::GotoLine => {
                            if let Ok(line_num) = input.parse::<usize>() {
                                self.editor_goto_line(line_num, editor_inner_area);
                            } else if !input.is_empty() {
                                self.status_msg = format!("Invalid line number: {input}");
                            }
                        }
                        EditorPrompt::Search => {
                            self.editor_search_query = self.editor_prompt_input.clone();
                            if !self.editor_search_query.is_empty() {
                                self.editor_find_next(false, editor_inner_area);
                            }
                        }
                        EditorPrompt::None | EditorPrompt::ConfirmSave => {}
                    }
                    self.editor_prompt = EditorPrompt::None;
                    self.editor_prompt_input.clear();
                    self.editor_prompt_cursor = 0;
                }
                _ => {
                    let digits_only = self.editor_prompt == EditorPrompt::GotoLine;
                    if !handle_single_line_input_key(
                        &mut self.editor_prompt_input,
                        &mut self.editor_prompt_cursor,
                        key,
                        digits_only,
                    ) && let Some(hint) = macos_option_meta_hint(key)
                    {
                        self.status_msg = hint;
                    }
                }
            }
            return;
        }

        let tab_size = self.settings.tab_size;
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
        {
            self.save_and_close_editor(path);
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && key.code == KeyCode::Char('g')
        {
            self.editor_prompt = EditorPrompt::GotoLine;
            self.editor_prompt_input.clear();
            return;
        }
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('f') | KeyCode::Char('F'))
        {
            self.editor_prompt = EditorPrompt::Search;
            self.editor_prompt_input.clear();
            return;
        }
        if key.code == KeyCode::F(3)
            || (key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT)
                && key.code == KeyCode::Char('n'))
        {
            if self.editor_search_query.is_empty() {
                self.editor_prompt = EditorPrompt::Search;
                self.editor_prompt_input.clear();
            } else {
                self.editor_find_next(true, editor_inner_area);
            }
            return;
        }
        // Select All: Ctrl+A / Super+A
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
        {
            if !self.editor_buf.is_empty() {
                self.editor_selection_anchor = Some(0);
                self.editor_cursor = self.editor_buf.len();
            }
            return;
        }
        // Copy: Ctrl+C / Super+C / Alt+C
        if (ctrl_or_super || key.modifiers == KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.editor_copy_to_clipboard();
            return;
        }
        // Cut: Ctrl+X / Super+X
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X'))
        {
            if self.editor_cut_to_clipboard() {
                ensure_editor_cursor_visible(
                    &self.editor_buf,
                    self.editor_cursor,
                    &mut self.editor_scroll,
                    editor_inner_area,
                    tab_size,
                );
            }
            return;
        }
        // Paste: Ctrl+V / Super+V
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
        {
            if self.editor_paste_from_clipboard() {
                ensure_editor_cursor_visible(
                    &self.editor_buf,
                    self.editor_cursor,
                    &mut self.editor_scroll,
                    editor_inner_area,
                    tab_size,
                );
            }
            return;
        }
        // Undo / Redo: Ctrl+Z / Super+Z / Ctrl+Y / Ctrl+Shift+Z / Super+Shift+Z
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('z') | KeyCode::Char('Z'))
        {
            let changed = if key.modifiers.contains(KeyModifiers::SHIFT) {
                self.editor_redo()
            } else {
                self.editor_undo()
            };
            if changed {
                ensure_editor_cursor_visible(
                    &self.editor_buf,
                    self.editor_cursor,
                    &mut self.editor_scroll,
                    editor_inner_area,
                    tab_size,
                );
            }
            return;
        }
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y'))
        {
            if self.editor_redo() {
                ensure_editor_cursor_visible(
                    &self.editor_buf,
                    self.editor_cursor,
                    &mut self.editor_scroll,
                    editor_inner_area,
                    tab_size,
                );
            }
            return;
        }
        // Delete previous word: Ctrl+W
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W'))
        {
            if self.editor_selection_range().is_some() {
                self.editor_push_undo();
                self.editor_delete_selection();
            } else if self.editor_cursor > 0 {
                let prev = prev_word_boundary(&self.editor_buf, self.editor_cursor);
                if prev < self.editor_cursor {
                    self.editor_push_undo();
                    self.editor_buf.drain(prev..self.editor_cursor);
                    self.editor_cursor = prev;
                }
            }
            self.refresh_editor_validation();
            ensure_editor_cursor_visible(
                &self.editor_buf,
                self.editor_cursor,
                &mut self.editor_scroll,
                editor_inner_area,
                tab_size,
            );
            return;
        }

        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let word_mod = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL);
        let super_mod = key.modifiers.contains(KeyModifiers::SUPER);
        let mut moved_or_edited = true;

        if let Some(dir) = page_nav_direction(key, true) {
            if shift {
                if self.editor_selection_anchor.is_none() {
                    self.editor_selection_anchor = Some(self.editor_cursor);
                }
            } else {
                self.editor_selection_anchor = None;
            }
            let (row, col) = line_col_from_offset(&self.editor_buf, self.editor_cursor, tab_size);
            let step = editor_inner_area.height.saturating_sub(1).max(1) as usize;
            let target_row = match dir {
                PageDir::Up => row.saturating_sub(step),
                PageDir::Down => row.saturating_add(step),
            };
            self.editor_cursor = offset_from_line_col(&self.editor_buf, target_row, col, tab_size);
        } else {
            match key.code {
                KeyCode::Esc => {
                    if self.editor_selection_range().is_some() {
                        self.editor_selection_anchor = None;
                    } else if self.editor_buf != self.editor_orig_buf {
                        self.editor_prompt = EditorPrompt::ConfirmSave;
                        self.editor_prompt_input.clear();
                    } else {
                        self.editing_file = None;
                        self.editor_selection_anchor = None;
                        self.editor_undo_stack.clear();
                        self.editor_redo_stack.clear();
                        self.editor_prompt = EditorPrompt::None;
                        self.editor_prompt_input.clear();
                        self.status_msg = "Editor closed".into();
                    }
                    moved_or_edited = false;
                }
                KeyCode::Left => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                        self.editor_cursor = if super_mod {
                            let (row, _) = line_col_from_offset(
                                &self.editor_buf,
                                self.editor_cursor,
                                tab_size,
                            );
                            offset_from_line_col(&self.editor_buf, row, 0, tab_size)
                        } else if word_mod {
                            prev_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            prev_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                    } else if let Some((start, _)) = self.editor_selection_range()
                        && !word_mod
                        && !super_mod
                    {
                        self.editor_cursor = start;
                        self.editor_selection_anchor = None;
                    } else {
                        self.editor_selection_anchor = None;
                        self.editor_cursor = if super_mod {
                            let (row, _) = line_col_from_offset(
                                &self.editor_buf,
                                self.editor_cursor,
                                tab_size,
                            );
                            offset_from_line_col(&self.editor_buf, row, 0, tab_size)
                        } else if word_mod {
                            prev_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            prev_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                    }
                }
                KeyCode::Right => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                        self.editor_cursor = if super_mod {
                            let (row, _) = line_col_from_offset(
                                &self.editor_buf,
                                self.editor_cursor,
                                tab_size,
                            );
                            offset_from_line_col(&self.editor_buf, row, usize::MAX, tab_size)
                        } else if word_mod {
                            next_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            next_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                    } else if let Some((_, end)) = self.editor_selection_range()
                        && !word_mod
                        && !super_mod
                    {
                        self.editor_cursor = end;
                        self.editor_selection_anchor = None;
                    } else {
                        self.editor_selection_anchor = None;
                        self.editor_cursor = if super_mod {
                            let (row, _) = line_col_from_offset(
                                &self.editor_buf,
                                self.editor_cursor,
                                tab_size,
                            );
                            offset_from_line_col(&self.editor_buf, row, usize::MAX, tab_size)
                        } else if word_mod {
                            next_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            next_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                    }
                }
                KeyCode::Up => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                    } else {
                        self.editor_selection_anchor = None;
                    }
                    let (row, col) =
                        line_col_from_offset(&self.editor_buf, self.editor_cursor, tab_size);
                    self.editor_cursor = offset_from_line_col(
                        &self.editor_buf,
                        row.saturating_sub(1),
                        col,
                        tab_size,
                    );
                }
                KeyCode::Down => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                    } else {
                        self.editor_selection_anchor = None;
                    }
                    let (row, col) =
                        line_col_from_offset(&self.editor_buf, self.editor_cursor, tab_size);
                    self.editor_cursor =
                        offset_from_line_col(&self.editor_buf, row + 1, col, tab_size);
                }
                KeyCode::Home => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                    } else {
                        self.editor_selection_anchor = None;
                    }
                    if ctrl_or_super {
                        self.editor_cursor = 0;
                    } else {
                        let (row, _) =
                            line_col_from_offset(&self.editor_buf, self.editor_cursor, tab_size);
                        self.editor_cursor =
                            offset_from_line_col(&self.editor_buf, row, 0, tab_size);
                    }
                }
                KeyCode::End => {
                    if shift {
                        if self.editor_selection_anchor.is_none() {
                            self.editor_selection_anchor = Some(self.editor_cursor);
                        }
                    } else {
                        self.editor_selection_anchor = None;
                    }
                    if ctrl_or_super {
                        self.editor_cursor = self.editor_buf.len();
                    } else {
                        let (row, _) =
                            line_col_from_offset(&self.editor_buf, self.editor_cursor, tab_size);
                        self.editor_cursor =
                            offset_from_line_col(&self.editor_buf, row, usize::MAX, tab_size);
                    }
                }
                KeyCode::Char(c) if is_text_input_char(key, c) => {
                    self.editor_push_undo();
                    self.editor_delete_selection();
                    self.editor_buf.insert(self.editor_cursor, c);
                    self.editor_cursor += c.len_utf8();
                }
                KeyCode::Enter => {
                    self.editor_push_undo();
                    self.editor_delete_selection();
                    self.editor_buf.insert(self.editor_cursor, '\n');
                    self.editor_cursor += 1;
                }
                KeyCode::Tab => {
                    self.editor_push_undo();
                    self.editor_delete_selection();
                    if self.settings.insert_spaces {
                        let spaces = " ".repeat(tab_size);
                        self.editor_buf.insert_str(self.editor_cursor, &spaces);
                        self.editor_cursor += spaces.len();
                    } else {
                        self.editor_buf.insert(self.editor_cursor, '\t');
                        self.editor_cursor += 1;
                    }
                }
                KeyCode::Backspace => {
                    if self.editor_selection_range().is_some() {
                        self.editor_push_undo();
                        self.editor_delete_selection();
                    } else if self.editor_cursor > 0 {
                        let prev = if super_mod {
                            let (ls, _) = self.editor_current_line_range();
                            ls
                        } else if word_mod {
                            prev_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            prev_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                        if prev < self.editor_cursor {
                            self.editor_push_undo();
                            self.editor_buf.drain(prev..self.editor_cursor);
                            self.editor_cursor = prev;
                        }
                    }
                }
                KeyCode::Delete => {
                    if self.editor_selection_range().is_some() {
                        self.editor_push_undo();
                        self.editor_delete_selection();
                    } else if self.editor_cursor < self.editor_buf.len() {
                        let next = if word_mod {
                            next_word_boundary(&self.editor_buf, self.editor_cursor)
                        } else {
                            next_char_boundary(&self.editor_buf, self.editor_cursor)
                        };
                        if next > self.editor_cursor {
                            self.editor_push_undo();
                            self.editor_buf.drain(self.editor_cursor..next);
                        }
                    }
                }
                _ => {
                    moved_or_edited = false;
                    if let Some(hint) = macos_option_meta_hint(key) {
                        self.status_msg = hint;
                    }
                }
            }
        }
        if moved_or_edited {
            if self.editor_selection_anchor == Some(self.editor_cursor) {
                self.editor_selection_anchor = None;
            }
            self.refresh_editor_validation();
            ensure_editor_cursor_visible(
                &self.editor_buf,
                self.editor_cursor,
                &mut self.editor_scroll,
                editor_inner_area,
                tab_size,
            );
        }
    }

    pub fn editor_paste_into_prompt(&mut self, text: &str) {
        match self.editor_prompt {
            EditorPrompt::GotoLine => {
                let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                single_line_insert_str(
                    &mut self.editor_prompt_input,
                    &mut self.editor_prompt_cursor,
                    &digits,
                );
            }
            EditorPrompt::Search => {
                let sanitized = sanitize_single_line_paste(text);
                single_line_insert_str(
                    &mut self.editor_prompt_input,
                    &mut self.editor_prompt_cursor,
                    &sanitized,
                );
            }
            EditorPrompt::None | EditorPrompt::ConfirmSave => {}
        }
    }

    pub fn save_and_close_editor(&mut self, path: &str) {
        if self.is_settings_file_path(Path::new(path)) {
            let is_local = !self.is_global_settings_file_path(Path::new(path));
            self.editor_validation_errors =
                Settings::validate_json_str_for_scope(&self.editor_buf, is_local);
            if let Some(first) = self.editor_validation_errors.first() {
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
                self.status_msg = format!("Settings error: L{}: {}", first.line, first.message);
                return;
            }
        }
        if let Err(err) = fs::write(path, &self.editor_buf) {
            self.status_msg = format!("Failed to save {path}: {err}");
        } else {
            self.editing_file = None;
            self.editor_selection_anchor = None;
            self.editor_undo_stack.clear();
            self.editor_redo_stack.clear();
            self.editor_prompt = EditorPrompt::None;
            self.editor_prompt_input.clear();
            self.editor_validation_errors.clear();
            if self.is_settings_file_path(Path::new(path)) {
                self.reload_settings();
            } else {
                self.refresh_git();
                self.status_msg = format!("{path} saved");
            }
        }
    }

    pub fn editor_goto_line(&mut self, line_num_1based: usize, viewport: ViewportRect) {
        let total_lines = self.editor_buf.split('\n').count();
        let target_row = line_num_1based.clamp(1, total_lines) - 1;
        self.editor_cursor =
            offset_from_line_col(&self.editor_buf, target_row, 0, self.settings.tab_size);
        self.editor_selection_anchor = None;
        ensure_editor_cursor_visible(
            &self.editor_buf,
            self.editor_cursor,
            &mut self.editor_scroll,
            viewport,
            self.settings.tab_size,
        );
    }

    pub fn editor_find_next(&mut self, from_next_char: bool, viewport: ViewportRect) -> bool {
        if self.editor_search_query.is_empty() {
            return false;
        }
        let start = if from_next_char {
            if self.editor_cursor >= self.editor_buf.len() {
                0
            } else {
                next_char_boundary(&self.editor_buf, self.editor_cursor)
            }
        } else {
            self.editor_cursor
        };
        if let Some(pos) = find_next_match(&self.editor_buf, &self.editor_search_query, start) {
            self.editor_cursor = pos;
            self.editor_selection_anchor = None;
            ensure_editor_cursor_visible(
                &self.editor_buf,
                self.editor_cursor,
                &mut self.editor_scroll,
                viewport,
                self.settings.tab_size,
            );
            let (row, col) =
                line_col_from_offset(&self.editor_buf, self.editor_cursor, self.settings.tab_size);
            self.status_msg = format!(
                "Match \"{}\" at Ln {}, Col {}",
                self.editor_search_query,
                row + 1,
                col + 1
            );
            true
        } else {
            self.status_msg = format!("Not found: {}", self.editor_search_query);
            false
        }
    }

    pub fn local_settings_file_path(&self) -> PathBuf {
        project_settings_path(&resolve_repo_root())
    }

    pub fn is_settings_file_path(&self, path: &Path) -> bool {
        let normalized = absolutize_settings_path(path.to_path_buf());
        (!self.settings_path.as_os_str().is_empty() && normalized == self.settings_path)
            || (!self.global_settings_path.as_os_str().is_empty()
                && normalized == self.global_settings_path)
            || normalized == self.local_settings_file_path()
    }

    pub fn is_global_settings_file_path(&self, path: &Path) -> bool {
        let normalized = absolutize_settings_path(path.to_path_buf());
        !self.global_settings_path.as_os_str().is_empty()
            && normalized == self.global_settings_path
            && normalized != self.local_settings_file_path()
    }

    pub fn open_settings_editor_for(&mut self, path: PathBuf) {
        ensure_settings_file(&path);
        let path_str = path.to_string_lossy().to_string();
        let content =
            fs::read_to_string(&path).unwrap_or_else(|_| Settings::default_json().to_string());
        self.open_editor(path_str, content);
    }

    pub fn open_global_settings_editor(&mut self) {
        let path = if !self.global_settings_path.as_os_str().is_empty() {
            self.global_settings_path.clone()
        } else {
            global_settings_file_path()
                .map(absolutize_settings_path)
                .unwrap_or_else(|| self.settings_path.clone())
        };
        self.open_settings_editor_for(path);
    }

    pub fn open_local_settings_editor(&mut self) {
        let path = self.local_settings_file_path();
        ensure_local_settings_file(&path);
        let path_str = path.to_string_lossy().to_string();
        let content = fs::read_to_string(&path).unwrap_or_else(|_| "{\n}\n".to_string());
        self.open_editor(path_str, content);
    }

    pub fn toggle_mouse(&mut self) {
        self.mouse_enabled = !self.mouse_enabled;
        self.settings.mouse_capture = self.mouse_enabled;
        let val_json = if self.mouse_enabled { "true" } else { "false" };
        self.persist_settings_value("mouse_capture", val_json);
        let key = self.settings.shortcuts.toggle_mouse.primary_display();
        let key_hint = if key.is_empty() { "palette" } else { key };
        if self.mouse_enabled {
            self.status_msg =
                format!("Mouse capture: ON ({key_hint} to disable for text selection)");
        } else {
            self.status_msg = format!(
                "Mouse capture: OFF (native text selection enabled, {key_hint} to re-enable)"
            );
        }
    }

    pub fn toggle_auto_copy_selection(&mut self) {
        self.settings.auto_copy_selection = !self.settings.auto_copy_selection;
        let val_json = if self.settings.auto_copy_selection {
            "true"
        } else {
            "false"
        };
        self.persist_settings_value("auto_copy_selection", val_json);
        self.status_msg = if self.settings.auto_copy_selection {
            "Auto-copy selection: ON".to_string()
        } else {
            "Auto-copy selection: OFF".to_string()
        };
    }

    pub fn clear_expired_copy_flash(&mut self, now: Instant) -> bool {
        if let Some((_, started)) = self.panel_copy_flash
            && now.saturating_duration_since(started) >= COPY_FLASH_DURATION
        {
            self.panel_copy_flash = None;
            return true;
        }
        false
    }

    pub fn finish_panel_selection(&mut self, last_selected_text: &mut Option<String>) {
        let Some(sel) = self.panel_selection.as_ref() else {
            *last_selected_text = None;
            return;
        };
        if sel.is_empty() {
            self.panel_selection = None;
            *last_selected_text = None;
            return;
        }
        if self.settings.auto_copy_selection {
            let copied_sel = self.panel_selection.take();
            if let Some(text) = last_selected_text.take() {
                self.status_msg = copy_panel_selection_status(&text);
                if !text.is_empty() {
                    self.panel_copy_flash = copied_sel.map(|s| (s, Instant::now()));
                }
            }
        } else if let Some(ref mut sel) = self.panel_selection {
            sel.is_dragging = false;
        }
    }

    pub fn copy_active_panel_selection(&mut self, last_selected_text: &mut Option<String>) -> bool {
        let Some(copied_sel) = self.panel_selection.take() else {
            return false;
        };
        if let Some(text) = last_selected_text.take()
            && !text.is_empty()
        {
            self.status_msg = copy_panel_selection_status(&text);
            self.panel_copy_flash = Some((copied_sel, Instant::now()));
            return true;
        }
        false
    }

    pub fn persist_settings_value(&self, key: &str, value_json: &str) {
        if self.settings_path.as_os_str().is_empty() {
            return;
        }
        let raw = match fs::read_to_string(&self.settings_path) {
            Ok(existing) => existing,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => "{\n}\n".to_string(),
            Err(_) => return,
        };
        if let Some(updated) = upsert_json_value(&raw, key, value_json) {
            if let Some(parent) = self.settings_path.parent()
                && !parent.as_os_str().is_empty()
                && fs::create_dir_all(parent).is_err()
            {
                return;
            }
            let _ = fs::write(&self.settings_path, updated);
        }
    }

    pub fn persist_agent_panel_open(&mut self) {
        self.settings.agent_panel_open = self.agent_panel_open;
        let val_json = if self.agent_panel_open {
            "true"
        } else {
            "false"
        };
        self.persist_settings_value("agent_panel_open", val_json);
    }

    pub fn persist_agent_panel_position(&self) {
        let val_json = match self.settings.agent_panel_position {
            AgentPanelPosition::Left => "\"left\"",
            AgentPanelPosition::Right => "\"right\"",
        };
        self.persist_settings_value("agent_panel_position", val_json);
    }

    pub fn persist_agent_auto_launch(&mut self, name: Option<&str>) {
        let target_path = if !self.settings_path.as_os_str().is_empty()
            && !self.is_global_settings_file_path(&self.settings_path)
        {
            self.settings_path.clone()
        } else {
            self.local_settings_file_path()
        };
        if target_path.as_os_str().is_empty() || self.is_global_settings_file_path(&target_path) {
            return;
        }
        let val_json = match name {
            Some(n) => escape_json_string(n),
            None => "null".to_string(),
        };
        let raw = match fs::read_to_string(&target_path) {
            Ok(existing) => existing,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => "{\n}\n".to_string(),
            Err(_) => return,
        };
        if let Some(updated) = upsert_json_value(&raw, "agent_auto_launch", &val_json) {
            if let Some(parent) = target_path.parent()
                && !parent.as_os_str().is_empty()
                && fs::create_dir_all(parent).is_err()
            {
                return;
            }
            let _ = fs::write(&target_path, updated);
        }
        self.settings.agent_auto_launch = name.map(str::to_string);
    }

    pub fn agent_launch_status_msg(&self, launcher_name: &str, launch_cmd: &str) -> String {
        let key = self
            .settings
            .shortcuts
            .set_agent_auto_launch
            .primary_display();
        if key.is_empty() {
            return format!("Launched {launcher_name} ({launch_cmd})");
        }
        let is_current_auto_launch = self
            .settings
            .agent_auto_launch
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(launcher_name));
        if is_current_auto_launch {
            format!("Launched {launcher_name} ({launch_cmd}) · {key} to disable auto-launch")
        } else {
            format!("Launched {launcher_name} ({launch_cmd}) · {key} to auto-launch next time")
        }
    }

    pub fn active_status_hint(&self) -> Option<StatusHintAction> {
        self.status_hint
            .as_ref()
            .filter(|(_, msg)| self.status_msg == *msg)
            .map(|(action, _)| *action)
    }
}
