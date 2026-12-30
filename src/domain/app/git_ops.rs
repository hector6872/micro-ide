//! Git operations, async refresh, history, diff scroll, and Markdown preview on `App`.

#[allow(unused_imports)]
use super::*;

impl App {
    pub fn open_repo_folder(&mut self) {
        let root = resolve_repo_root();
        let custom = self.settings.open_folder_command.as_deref();
        let spec = build_open_folder_spec(custom, &root);
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg = match custom {
                    Some(cmd) => format!("Opened {} ({cmd})", spec.cwd.display()),
                    None => format!(
                        "Opened {} in {}",
                        spec.cwd.display(),
                        default_file_manager_name()
                    ),
                };
            }
            Err(err) => {
                self.status_msg = format!("Failed to open folder: {err}");
            }
        }
    }

    pub fn open_selected_file_in_app(&mut self) {
        let Some(path) = self.files.get(self.selected_file).map(|f| f.path.clone()) else {
            self.status_msg = "No modified file selected".into();
            return;
        };
        let root = resolve_repo_root();
        let custom = self.settings.open_folder_command.as_deref();
        let spec = build_open_file_spec(custom, &root, Path::new(&path));
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg = match custom {
                    Some(cmd) => format!("Opened {path} ({cmd})"),
                    None => format!("Opened {path} in default app"),
                };
            }
            Err(err) => {
                self.status_msg = format!("Failed to open {path}: {err}");
            }
        }
    }

    pub fn request_push(&mut self) {
        let branch = Repository::open(".").ok().and_then(|repo| {
            repo.head()
                .ok()
                .and_then(|h| h.shorthand().ok().map(str::to_string))
        });
        let prompt = match branch {
            Some(b) if !b.is_empty() && b != "HEAD" => {
                format!("Push branch \"{b}\" to remote?")
            }
            _ => "Push commits to remote?".to_string(),
        };
        self.push_force_with_lease = false;
        self.confirm_push = Some(prompt);
    }

    pub fn execute_confirm_push(&mut self) {
        self.confirm_push = None;
        let force = self.push_force_with_lease;
        self.push_force_with_lease = false;
        self.run_git_cmd(push_git_args(force));
    }

    pub fn cancel_confirm_push(&mut self) {
        self.confirm_push = None;
        self.push_force_with_lease = false;
        self.status_msg = "Push canceled".into();
    }

    pub fn request_revert_selected(&mut self) {
        let Some(entry) = self.files.get(self.selected_file) else {
            self.status_msg = "No modified file selected".into();
            return;
        };
        self.confirm_revert = Some(RevertTarget::File(entry.path.clone()));
    }

    pub fn request_revert_all(&mut self) {
        if self.files.is_empty() {
            self.status_msg = "No changes to revert".into();
            return;
        }
        self.confirm_revert = Some(RevertTarget::All);
    }

    pub fn execute_revert(&mut self, target: RevertTarget) {
        if self.pending_git_revert.is_some() {
            self.status_msg = "Revert already in progress...".into();
            return;
        }
        self.status_msg = match &target {
            RevertTarget::File(path) => format!("Reverting {path}..."),
            RevertTarget::All => "Reverting all changes...".into(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_revert = Some(rx);
        std::thread::spawn(move || {
            let res = match target {
                RevertTarget::File(path) => revert_file(&path).map(|()| format!("Reverted {path}")),
                RevertTarget::All => revert_all().map(|()| "Reverted all changes".to_string()),
            };
            let _ = tx.send(res);
        });
    }

    pub fn poll_pending_git_revert(&mut self) -> bool {
        let Some(rx) = self.pending_git_revert.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(msg)) => {
                self.status_msg = msg;
                self.start_git_refresh_async(true, None);
                true
            }
            Ok(Err(err)) => {
                self.status_msg = format!("Revert error: {err}");
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_revert = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status_msg = "Revert aborted".into();
                true
            }
        }
    }

    pub fn request_history_reset(&mut self, mode: HistoryResetMode) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        self.confirm_history_reset = Some(HistoryResetTarget {
            hash: entry.hash.clone(),
            summary: entry.summary.clone(),
            mode,
        });
    }

    pub fn execute_history_reset(&mut self, target: HistoryResetTarget) {
        if self.pending_git_reset.is_some() {
            self.status_msg = "Reset already in progress...".into();
            return;
        }
        let short = &target.hash[..target.hash.len().min(7)];
        let (label, reset_type) = match target.mode {
            HistoryResetMode::Soft => ("Soft", git2::ResetType::Soft),
            HistoryResetMode::Hard => ("Hard", git2::ResetType::Hard),
        };
        self.status_msg = format!("{label} resetting to {short}...");
        let hash = target.hash.clone();
        let done_msg = format!("{label} reset to {short}");
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_reset = Some(rx);
        std::thread::spawn(move || {
            let res = reset_to_commit(&hash, reset_type).map(|()| done_msg);
            let _ = tx.send(res);
        });
    }

    pub fn poll_pending_git_reset(&mut self) -> bool {
        let Some(rx) = self.pending_git_reset.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(msg)) => {
                self.selected_history = 0;
                self.status_msg = msg.clone();
                self.start_git_refresh_async(true, Some(msg));
                true
            }
            Ok(Err(err)) => {
                self.status_msg = format!("Reset error: {err}");
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_reset = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status_msg = "Reset aborted".into();
                true
            }
        }
    }

    pub fn request_tag_commit(&mut self) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let last_annotated_tag = find_last_annotated_tag(Path::new("."));
        self.tag_modal = Some(TagModalState {
            hash: entry.hash.clone(),
            summary: entry.summary.clone(),
            tag_name: String::new(),
            name_cursor: 0,
            name_selection_anchor: None,
            tag_message: String::new(),
            message_cursor: 0,
            message_selection_anchor: None,
            active_field: TagModalField::Name,
            last_annotated_tag,
            push_tag: false,
        });
        self.editor_cursor_blink = std::time::Instant::now();
    }

    pub fn cancel_tag_modal(&mut self) {
        self.tag_modal = None;
        self.status_msg = "Tag canceled".into();
    }

    pub fn tag_modal_paste_str(&mut self, text: &str) {
        let Some(ref mut modal) = self.tag_modal else {
            return;
        };
        let sanitized: String = text.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        let insert_text = match modal.active_field {
            TagModalField::Name => sanitized.trim(),
            TagModalField::Message => sanitized.as_str(),
        };
        if insert_text.is_empty() && modal.active_selection_range().is_none() {
            return;
        }
        modal.delete_active_selection();
        let (buf, cursor, anchor) = modal.active_parts_mut();
        let pos = clamp_char_boundary(buf, *cursor);
        buf.insert_str(pos, insert_text);
        *cursor = pos + insert_text.len();
        *anchor = None;
        self.editor_cursor_blink = std::time::Instant::now();
    }

    pub fn handle_tag_modal_key(&mut self, key: &KeyEvent) {
        if self.tag_modal.is_none() {
            return;
        }
        self.editor_cursor_blink = std::time::Instant::now();
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl_or_super = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
        let word_mod = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL);
        let super_mod = key.modifiers.contains(KeyModifiers::SUPER);

        if let Some(ref mut modal) = self.tag_modal {
            let (buf, cursor, _) = modal.active_parts_mut();
            *cursor = clamp_char_boundary(buf, *cursor);
        }

        // Select All: Ctrl+A / Super+A
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
        {
            if let Some(ref mut modal) = self.tag_modal {
                let (buf, cursor, anchor) = modal.active_parts_mut();
                if !buf.is_empty() {
                    *anchor = Some(0);
                    *cursor = buf.len();
                }
            }
            return;
        }
        // Copy: Ctrl+C / Super+C
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            let text = self.tag_modal.as_ref().map(|modal| {
                let buf = match modal.active_field {
                    TagModalField::Name => &modal.tag_name,
                    TagModalField::Message => &modal.tag_message,
                };
                if let Some((s, e)) = modal.active_selection_range() {
                    buf[s..e].to_string()
                } else {
                    buf.clone()
                }
            });
            if let Some(text) = text
                && !text.is_empty()
            {
                match copy_to_clipboard(&text) {
                    Ok(()) => {
                        self.status_msg = format!("Copied {} chars", text.chars().count());
                    }
                    Err(err) => {
                        self.status_msg = format!("Copy failed: {err}");
                    }
                }
            }
            return;
        }
        // Cut: Ctrl+X / Super+X
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X'))
        {
            let cut_text = self.tag_modal.as_mut().and_then(|modal| {
                let range = modal.active_selection_range().unwrap_or_else(|| {
                    let len = match modal.active_field {
                        TagModalField::Name => modal.tag_name.len(),
                        TagModalField::Message => modal.tag_message.len(),
                    };
                    (0, len)
                });
                if range.0 < range.1 {
                    let (buf, cursor, anchor) = modal.active_parts_mut();
                    let text = buf[range.0..range.1].to_string();
                    buf.drain(range.0..range.1);
                    *cursor = range.0;
                    *anchor = None;
                    Some(text)
                } else {
                    None
                }
            });
            if let Some(text) = cut_text {
                let copy_res = copy_to_clipboard(&text);
                let chars = text.chars().count();
                self.status_msg = match copy_res {
                    Ok(()) => format!("Cut {chars} chars"),
                    Err(err) => format!("Cut ({chars} chars; clipboard error: {err})"),
                };
            }
            return;
        }
        // Paste: Ctrl+V / Super+V
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
        {
            match read_from_clipboard() {
                Ok(text) => {
                    let chars = text.chars().count();
                    self.tag_modal_paste_str(&text);
                    self.status_msg = format!("Pasted {chars} chars");
                }
                Err(err) => {
                    self.status_msg = format!("Paste failed: {err}");
                }
            }
            return;
        }
        // Delete previous word: Ctrl+W
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W'))
        {
            if let Some(ref mut modal) = self.tag_modal
                && !modal.delete_active_selection()
            {
                let (buf, cursor, _) = modal.active_parts_mut();
                if *cursor > 0 {
                    let prev = prev_word_boundary(buf, *cursor);
                    buf.drain(prev..*cursor);
                    *cursor = prev;
                }
            }
            return;
        }

        match key.code {
            KeyCode::Enter => {
                self.submit_tag_modal();
                return;
            }
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                if let Some(ref mut modal) = self.tag_modal {
                    modal.active_field = match modal.active_field {
                        TagModalField::Name => TagModalField::Message,
                        TagModalField::Message => TagModalField::Name,
                    };
                    let (buf, cursor, _) = modal.active_parts_mut();
                    *cursor = clamp_char_boundary(buf, *cursor);
                }
            }
            KeyCode::F(8) => {
                if let Some(ref mut modal) = self.tag_modal {
                    modal.push_tag = !modal.push_tag;
                }
            }
            KeyCode::Esc => {
                let had_selection = self
                    .tag_modal
                    .as_ref()
                    .and_then(|m| m.active_selection_range())
                    .is_some();
                if had_selection {
                    if let Some(ref mut modal) = self.tag_modal {
                        let (_, _, anchor) = modal.active_parts_mut();
                        *anchor = None;
                    }
                } else {
                    self.cancel_tag_modal();
                    return;
                }
            }
            KeyCode::Left => {
                if let Some(ref mut modal) = self.tag_modal {
                    let sel = modal.active_selection_range();
                    let (buf, cursor, anchor) = modal.active_parts_mut();
                    if shift {
                        if anchor.is_none() {
                            *anchor = Some(*cursor);
                        }
                        *cursor = if super_mod {
                            0
                        } else if word_mod {
                            prev_word_boundary(buf, *cursor)
                        } else {
                            prev_char_boundary(buf, *cursor)
                        };
                    } else if let Some((start, _)) = sel
                        && !word_mod
                        && !super_mod
                    {
                        *cursor = start;
                        *anchor = None;
                    } else {
                        *anchor = None;
                        *cursor = if super_mod {
                            0
                        } else if word_mod {
                            prev_word_boundary(buf, *cursor)
                        } else {
                            prev_char_boundary(buf, *cursor)
                        };
                    }
                }
            }
            KeyCode::Right => {
                if let Some(ref mut modal) = self.tag_modal {
                    let sel = modal.active_selection_range();
                    let (buf, cursor, anchor) = modal.active_parts_mut();
                    if shift {
                        if anchor.is_none() {
                            *anchor = Some(*cursor);
                        }
                        *cursor = if super_mod {
                            buf.len()
                        } else if word_mod {
                            next_word_boundary(buf, *cursor)
                        } else {
                            next_char_boundary(buf, *cursor)
                        };
                    } else if let Some((_, end)) = sel
                        && !word_mod
                        && !super_mod
                    {
                        *cursor = end;
                        *anchor = None;
                    } else {
                        *anchor = None;
                        *cursor = if super_mod {
                            buf.len()
                        } else if word_mod {
                            next_word_boundary(buf, *cursor)
                        } else {
                            next_char_boundary(buf, *cursor)
                        };
                    }
                }
            }
            KeyCode::Home => {
                if let Some(ref mut modal) = self.tag_modal {
                    let (_, cursor, anchor) = modal.active_parts_mut();
                    if shift {
                        if anchor.is_none() {
                            *anchor = Some(*cursor);
                        }
                    } else {
                        *anchor = None;
                    }
                    *cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(ref mut modal) = self.tag_modal {
                    let (buf, cursor, anchor) = modal.active_parts_mut();
                    if shift {
                        if anchor.is_none() {
                            *anchor = Some(*cursor);
                        }
                    } else {
                        *anchor = None;
                    }
                    *cursor = buf.len();
                }
            }
            KeyCode::Backspace => {
                if let Some(ref mut modal) = self.tag_modal
                    && !modal.delete_active_selection()
                {
                    let (buf, cursor, _) = modal.active_parts_mut();
                    if *cursor > 0 {
                        let prev = if super_mod {
                            0
                        } else if word_mod {
                            prev_word_boundary(buf, *cursor)
                        } else {
                            prev_char_boundary(buf, *cursor)
                        };
                        buf.drain(prev..*cursor);
                        *cursor = prev;
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(ref mut modal) = self.tag_modal
                    && !modal.delete_active_selection()
                {
                    let (buf, cursor, _) = modal.active_parts_mut();
                    if *cursor < buf.len() {
                        let next = if word_mod {
                            next_word_boundary(buf, *cursor)
                        } else {
                            next_char_boundary(buf, *cursor)
                        };
                        buf.drain(*cursor..next);
                    }
                }
            }
            KeyCode::Char(c) if is_text_input_char(key, c) => {
                if let Some(ref mut modal) = self.tag_modal {
                    modal.delete_active_selection();
                    let (buf, cursor, _) = modal.active_parts_mut();
                    let pos = clamp_char_boundary(buf, *cursor);
                    buf.insert(pos, c);
                    *cursor = pos + c.len_utf8();
                }
            }
            _ => {
                if let Some(hint) = macos_option_meta_hint(key) {
                    self.status_msg = hint;
                }
            }
        }

        if let Some(ref mut modal) = self.tag_modal {
            let (_, cursor, anchor) = modal.active_parts_mut();
            if *anchor == Some(*cursor) {
                *anchor = None;
            }
        }
    }

    pub fn submit_tag_modal(&mut self) {
        let Some(modal) = self.tag_modal.take() else {
            return;
        };
        let tag_name = modal.tag_name.trim().to_string();
        if tag_name.is_empty() {
            self.status_msg = "Tag name cannot be empty".into();
            return;
        }
        if self.pending_git_tag.is_some() {
            self.status_msg = "Tag creation already in progress...".into();
            return;
        }
        self.status_msg = format!("Creating tag {tag_name}...");
        let hash = modal.hash;
        let tag_message = modal.tag_message;
        let push_tag = modal.push_tag;
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_tag = Some(rx);
        std::thread::spawn(move || {
            let res = create_tag_in_repo(Path::new("."), &hash, &tag_name, Some(&tag_message)).map(
                |()| {
                    (
                        tag_name.clone(),
                        if push_tag { Some(tag_name) } else { None },
                    )
                },
            );
            let _ = tx.send(res);
        });
    }

    pub fn poll_pending_git_tag(&mut self) -> bool {
        let Some(rx) = self.pending_git_tag.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok((tag_name, Some(push_tag)))) => {
                let remote = resolve_git_remote(Path::new("."));
                self.start_git_refresh_async(true, None);
                self.status_msg = format!("Tag {tag_name} created — pushing...");
                let refspec = format!("refs/tags/{push_tag}");
                self.run_git_cmd(&["push", &remote, &refspec]);
                true
            }
            Ok(Ok((tag_name, None))) => {
                let msg = format!("Tag {tag_name} created");
                self.status_msg = msg.clone();
                self.start_git_refresh_async(true, Some(msg));
                true
            }
            Ok(Err(err)) => {
                self.status_msg = format!("Tag error: {err}");
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_tag = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status_msg = "Tag creation aborted".into();
                true
            }
        }
    }

    pub fn open_selected_file(&mut self) {
        let Some(path) = self.files.get(self.selected_file).map(|f| f.path.clone()) else {
            self.status_msg = "No modified file selected".into();
            return;
        };
        if path.ends_with('/') || Path::new(&path).is_dir() {
            self.status_msg = format!("Cannot edit directory: {path}");
            return;
        }
        match fs::read_to_string(&path) {
            Ok(content) => self.open_editor(path, content),
            Err(err) => {
                self.status_msg = format!("Cannot open {path}: {err}");
            }
        }
    }

    pub fn normalize_focus_side_effects(&mut self) {
        if (self.focus == Focus::Term && self.terminal_maximized == TerminalMaximized::Remote)
            || (self.focus == Focus::RemoteTerm
                && self.terminal_maximized == TerminalMaximized::Local)
        {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        if self.focus == Focus::History && !self.resize_mode {
            self.update_history_status();
        }
    }

    pub fn focus_prev(&mut self) {
        let local_minimized = self.terminal_maximized == TerminalMaximized::Remote;
        let remote_minimized = self.terminal_maximized == TerminalMaximized::Local;
        let next = match self.focus {
            Focus::Files => {
                if self.agent_panel_open {
                    Focus::AgentQueue
                } else if remote_minimized {
                    Focus::Term
                } else {
                    Focus::RemoteTerm
                }
            }
            Focus::History => Focus::Files,
            Focus::Diff => Focus::History,
            Focus::Term => Focus::Diff,
            Focus::RemoteTerm => {
                if local_minimized {
                    Focus::Diff
                } else {
                    Focus::Term
                }
            }
            Focus::Agent => {
                if remote_minimized {
                    Focus::Term
                } else {
                    Focus::RemoteTerm
                }
            }
            Focus::AgentQueue => Focus::Agent,
        };
        self.set_focus(next);
        self.normalize_focus_side_effects();
    }

    pub fn focus_next(&mut self) {
        let local_minimized = self.terminal_maximized == TerminalMaximized::Remote;
        let remote_minimized = self.terminal_maximized == TerminalMaximized::Local;
        let next = match self.focus {
            Focus::Files => Focus::History,
            Focus::History => Focus::Diff,
            Focus::Diff => {
                if local_minimized {
                    Focus::RemoteTerm
                } else {
                    Focus::Term
                }
            }
            Focus::Term => {
                if !remote_minimized {
                    Focus::RemoteTerm
                } else if self.agent_panel_open {
                    Focus::Agent
                } else {
                    Focus::Files
                }
            }
            Focus::RemoteTerm => {
                if self.agent_panel_open {
                    Focus::Agent
                } else {
                    Focus::Files
                }
            }
            Focus::Agent => Focus::AgentQueue,
            Focus::AgentQueue => Focus::Files,
        };
        self.set_focus(next);
        self.normalize_focus_side_effects();
    }

    pub fn request_git_refresh(&mut self) {
        self.status_msg = "Refreshing git...".into();
        self.start_git_refresh_async(true, Some("Git refreshed".into()));
    }

    pub fn refresh_git(&mut self) {
        self.refresh_git_with_scroll(true);
    }

    pub fn refresh_git_with_scroll(&mut self, reset_scroll: bool) {
        self.git_refresh_gen = self.git_refresh_gen.wrapping_add(1);
        self.pending_git_refresh = None;
        self.history_load_gen = self.history_load_gen.wrapping_add(1);
        self.pending_history_load = None;
        self.diff_load_gen = self.diff_load_gen.wrapping_add(1);
        self.pending_diff_load = None;
        self.in_git_repo = Repository::discover(".").is_ok();
        self.files = get_modified_files();
        self.files_diff_stats = if self.files.is_empty() {
            DiffStats::default()
        } else {
            get_git_diff_stats()
        };
        self.parent_diff_stats = get_parent_diff_stats();
        if self.selected_file >= self.files.len() {
            self.selected_file = self.files.len().saturating_sub(1);
        }
        self.load_history();
        if self.focus == Focus::History {
            self.update_history_status();
        }
        self.update_diff_for_selected(reset_scroll);
    }

    pub fn start_git_refresh_async(&mut self, reset_scroll: bool, status_override: Option<String>) {
        self.git_refresh_gen = self.git_refresh_gen.wrapping_add(1);
        let generation = self.git_refresh_gen;
        let history_limit = self.history_limit;
        let history_branch_only = self.history_branch_only;
        let selected_file = self.selected_file;
        let settings = self.settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_refresh = Some(rx);
        std::thread::spawn(move || {
            let in_git_repo = Repository::discover(".").is_ok();
            let files = get_modified_files();
            let files_diff_stats = if files.is_empty() {
                DiffStats::default()
            } else {
                get_git_diff_stats()
            };
            let parent_diff_stats = get_parent_diff_stats();
            let (history, history_has_more, history_branch_commit_count) =
                get_git_history(history_limit, history_branch_only);
            let clamped_idx = if files.is_empty() {
                0
            } else {
                selected_file.min(files.len() - 1)
            };
            let selected = files.get(clamped_idx).map(|f| f.path.as_str());
            let diff_lines = get_git_diff(&settings, selected);
            let _ = tx.send(GitRefreshSnapshot {
                generation,
                in_git_repo,
                files,
                files_diff_stats,
                parent_diff_stats,
                history,
                history_has_more,
                history_branch_commit_count,
                diff_lines,
                reset_scroll,
                status_override,
            });
        });
    }

    pub fn apply_git_refresh_snapshot(&mut self, snapshot: GitRefreshSnapshot) -> bool {
        if snapshot.generation != self.git_refresh_gen {
            return false;
        }
        self.history_load_gen = self.history_load_gen.wrapping_add(1);
        self.pending_history_load = None;
        self.diff_load_gen = self.diff_load_gen.wrapping_add(1);
        self.pending_diff_load = None;
        self.in_git_repo = snapshot.in_git_repo;
        self.files = snapshot.files;
        self.files_diff_stats = snapshot.files_diff_stats;
        self.parent_diff_stats = snapshot.parent_diff_stats;
        if self.selected_file >= self.files.len() {
            self.selected_file = self.files.len().saturating_sub(1);
        }
        self.history = snapshot.history;
        self.history_has_more = snapshot.history_has_more;
        self.history_branch_commit_count = snapshot.history_branch_commit_count;
        if self.selected_history >= self.history.len() {
            self.selected_history = self.history.len().saturating_sub(1);
        }
        if self.focus == Focus::History {
            self.update_history_status();
        }
        self.diff_lines = snapshot.diff_lines;
        if snapshot.reset_scroll {
            self.reset_diff_scroll();
        } else {
            self.clamp_diff_scroll();
        }
        if let Some(status) = snapshot.status_override {
            self.status_msg = status;
        }
        true
    }

    pub fn poll_pending_git_refresh(&mut self) -> bool {
        let Some(rx) = self.pending_git_refresh.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(snapshot) => self.apply_git_refresh_snapshot(snapshot),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_refresh = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        }
    }

    pub fn load_history(&mut self) {
        let (entries, has_more, branch_commit_count) =
            get_git_history(self.history_limit, self.history_branch_only);
        self.history = entries;
        self.history_has_more = has_more;
        self.history_branch_commit_count = branch_commit_count;
        if self.selected_history >= self.history.len() {
            self.selected_history = self.history.len().saturating_sub(1);
        }
    }

    pub fn start_history_load_async(
        &mut self,
        reset_selected: bool,
        branch_only_empty_hint: bool,
        loading_msg: &str,
    ) {
        self.history_load_gen = self.history_load_gen.wrapping_add(1);
        let generation = self.history_load_gen;
        let limit = self.history_limit;
        let branch_only = self.history_branch_only;
        self.status_msg = loading_msg.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_history_load = Some(rx);
        std::thread::spawn(move || {
            let (entries, has_more, branch_commit_count) = get_git_history(limit, branch_only);
            let _ = tx.send(HistoryLoadSnapshot {
                generation,
                entries,
                has_more,
                branch_commit_count,
                reset_selected,
                branch_only_empty_hint,
            });
        });
    }

    pub fn poll_pending_history_load(&mut self) -> bool {
        let Some(rx) = self.pending_history_load.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(snapshot) => {
                if snapshot.generation != self.history_load_gen {
                    return false;
                }
                self.history = snapshot.entries;
                self.history_has_more = snapshot.has_more;
                self.history_branch_commit_count = snapshot.branch_commit_count;
                if snapshot.reset_selected {
                    self.selected_history = 0;
                } else if self.selected_history >= self.history.len() {
                    self.selected_history = self.history.len().saturating_sub(1);
                }
                if snapshot.branch_only_empty_hint
                    && self.history.is_empty()
                    && self.history_branch_only
                {
                    self.status_msg = "No commits unique to this branch (press b for all)".into();
                } else {
                    self.update_history_status();
                }
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_history_load = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        }
    }

    pub fn toggle_history_branch_only(&mut self) {
        self.history_branch_only = !self.history_branch_only;
        self.selected_history = 0;
        let msg = if self.history_branch_only {
            "Loading branch history..."
        } else {
            "Loading full history..."
        };
        self.start_history_load_async(true, self.history_branch_only, msg);
    }

    pub fn select_history(&mut self, idx: usize) {
        if self.history.is_empty() {
            self.selected_history = 0;
            return;
        }
        let mut need_more = false;
        if idx >= self.history.len() && self.history_has_more {
            self.history_limit += HISTORY_PAGE_SIZE;
            need_more = true;
        }
        let clamped = idx.min(self.history.len() - 1);
        self.selected_history = clamped;
        if clamped + 1 >= self.history.len() && self.history_has_more {
            self.history_limit += HISTORY_PAGE_SIZE;
            need_more = true;
        }
        if need_more {
            self.start_history_load_async(false, false, "Loading more commits...");
        } else {
            self.update_history_status();
        }
    }

    pub fn update_history_status(&mut self) {
        if let Some(entry) = self.history.get(self.selected_history) {
            self.status_msg = format_history_status(entry);
        }
    }

    pub fn copy_selected_history_hash(&mut self) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let short = &entry.hash[..entry.hash.len().min(7)];
        match copy_to_clipboard(&entry.hash) {
            Ok(()) => {
                self.status_msg = format!("Copied {short} · {}", format_history_status(entry));
            }
            Err(err) => {
                self.status_msg = format!("Copy failed: {err}");
            }
        }
    }

    pub fn open_commit_detail_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_detail_modal_from_repo(&repo);
    }

    pub fn open_commit_detail_modal_from_repo(&mut self, repo: &Repository) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let oid = match git2::Oid::from_str(&entry.hash) {
            Ok(oid) => oid,
            Err(err) => {
                self.status_msg = format!("Invalid commit hash: {err}");
                return;
            }
        };
        let commit = match repo.find_commit(oid) {
            Ok(commit) => commit,
            Err(err) => {
                self.status_msg = format!("Could not load commit: {err}");
                return;
            }
        };
        let message = commit
            .message()
            .unwrap_or(entry.summary.as_str())
            .trim_end()
            .to_string();
        self.commit_detail_modal = Some(CommitDetailModalState {
            hash: entry.hash.clone(),
            author: entry.author.clone(),
            date: entry.date.clone(),
            branch: entry.branch.clone(),
            message,
            wrap: true,
            scroll_y: 0,
            scroll_x: 0,
            max_scroll_y: 0,
            max_scroll_x: 0,
        });
        self.clear_panel_selection();
    }

    pub fn selected_file_is_markdown(&self) -> bool {
        self.files
            .get(self.selected_file)
            .is_some_and(|f| !f.path.ends_with('/') && is_markdown_path(&f.path))
    }

    pub fn open_markdown_preview(
        &mut self,
        path: String,
        source: MarkdownPreviewSource,
        content: String,
    ) {
        self.markdown_preview_modal = Some(MarkdownPreviewModalState::new(
            path,
            source,
            content,
            self.settings.markdown_preview_summary,
            self.settings.markdown_preview_wrap,
            self.settings.markdown_preview_link_urls,
        ));
        self.clear_panel_selection();
    }

    pub fn open_browse_markdown_files_modal(&mut self) {
        let files = collect_markdown_files_in_dir(Path::new("."));
        if files.is_empty() {
            self.status_msg = "No Markdown (.md) files found".into();
            return;
        }
        let first_path = files[0].clone();
        let content = fs::read_to_string(&first_path)
            .unwrap_or_else(|err| format!("*Cannot read `{first_path}`: {err}*"));
        self.markdown_preview_modal = Some(MarkdownPreviewModalState::new_browser(
            files,
            content,
            self.settings.markdown_preview_summary,
            self.settings.markdown_preview_wrap,
            self.settings.markdown_preview_link_urls,
        ));
        self.clear_panel_selection();
    }

    pub fn open_readme_markdown_preview(&mut self) {
        let candidates = [
            "README.md",
            "readme.md",
            "Readme.md",
            "README.MD",
            "README.markdown",
        ];
        let found_path = candidates
            .iter()
            .find(|p| Path::new(p).is_file())
            .map(|p| (*p).to_string())
            .or_else(|| {
                fs::read_dir(".").ok().and_then(|entries| {
                    entries.flatten().find_map(|entry| {
                        let path = entry.path();
                        if !path.is_file() {
                            return None;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name.eq_ignore_ascii_case("readme.md")
                            || name.eq_ignore_ascii_case("readme.markdown")
                        {
                            Some(name)
                        } else {
                            None
                        }
                    })
                })
            });
        let Some(path) = found_path else {
            self.status_msg = "README.md not found in current folder".into();
            return;
        };
        match fs::read_to_string(&path) {
            Ok(content) => {
                self.open_markdown_preview(path, MarkdownPreviewSource::WorkingTree, content);
            }
            Err(err) => {
                self.status_msg = format!("Cannot preview {path}: {err}");
            }
        }
    }

    pub fn open_selected_markdown_preview(&mut self) {
        let Some(path) = self.files.get(self.selected_file).map(|f| f.path.clone()) else {
            self.status_msg = "No modified file selected".into();
            return;
        };
        if path.ends_with('/') || Path::new(&path).is_dir() {
            self.status_msg = format!("Cannot preview directory: {path}");
            return;
        }
        if !is_markdown_path(&path) {
            self.status_msg = format!("Preview only supports Markdown (.md) files: {path}");
            return;
        }
        match fs::read_to_string(&path) {
            Ok(content) => {
                self.open_markdown_preview(path, MarkdownPreviewSource::WorkingTree, content);
            }
            Err(err) => {
                // If the file was deleted in the working tree, try previewing it from HEAD.
                if let Ok(repo) = Repository::open(".")
                    && let Ok(content) = read_git_blob_text(&repo, "HEAD", &path)
                {
                    self.open_markdown_preview(
                        path,
                        MarkdownPreviewSource::Commit {
                            hash: "HEAD".to_string(),
                        },
                        content,
                    );
                    return;
                }
                self.status_msg = format!("Cannot preview {path}: {err}");
            }
        }
    }

    pub fn open_branch_diff_selected_markdown_preview(&mut self) {
        let Some((source, path, badge)) = self.branch_diff_modal.as_ref().and_then(|m| {
            m.selected_entry()
                .map(|e| (m.source.clone(), e.path.clone(), e.badge))
        }) else {
            self.status_msg = "No file selected".into();
            return;
        };
        if !is_markdown_path(&path) {
            self.status_msg = format!("Preview only supports Markdown (.md) files: {path}");
            return;
        }
        match source {
            DiffPreviewSource::CommitVsParent { hash } => {
                let Ok(repo) = Repository::open(".") else {
                    self.status_msg = "Not a git repository".into();
                    return;
                };
                let result = if badge == 'D' {
                    read_git_blob_text(&repo, &format!("{hash}^"), &path)
                        .or_else(|_| read_git_blob_text(&repo, &hash, &path))
                } else {
                    read_git_blob_text(&repo, &hash, &path)
                };
                match result {
                    Ok(content) => {
                        let rev_label = if badge == 'D' {
                            format!("{}^ (deleted)", &hash[..hash.len().min(7)])
                        } else {
                            hash
                        };
                        self.open_markdown_preview(
                            path,
                            MarkdownPreviewSource::Commit { hash: rev_label },
                            content,
                        );
                    }
                    Err(err) => {
                        self.status_msg = format!("Cannot preview {path}: {err}");
                    }
                }
            }
            DiffPreviewSource::BranchVsTarget | DiffPreviewSource::CommitVsWorkingTree { .. } => {
                if badge != 'D'
                    && let Ok(content) = fs::read_to_string(&path)
                {
                    self.open_markdown_preview(path, MarkdownPreviewSource::WorkingTree, content);
                    return;
                }
                if let Ok(repo) = Repository::open(".") {
                    let fallback_rev = match &source {
                        DiffPreviewSource::CommitVsWorkingTree { hash } => hash.as_str(),
                        _ => "HEAD",
                    };
                    if let Ok(content) = read_git_blob_text(&repo, fallback_rev, &path) {
                        self.open_markdown_preview(
                            path,
                            MarkdownPreviewSource::Commit {
                                hash: fallback_rev.to_string(),
                            },
                            content,
                        );
                        return;
                    }
                }
                self.status_msg = format!("Cannot preview {path}: file not readable");
            }
        }
    }

    pub fn toggle_markdown_preview_summary(&mut self) {
        let next = if let Some(ref mut modal) = self.markdown_preview_modal {
            modal.show_summary = !modal.show_summary;
            if !modal.show_summary && modal.focus == MarkdownPreviewFocus::Summary {
                modal.focus = if modal.has_files_pane() {
                    MarkdownPreviewFocus::Files
                } else {
                    MarkdownPreviewFocus::Content
                };
            }
            modal.show_summary
        } else {
            !self.settings.markdown_preview_summary
        };
        self.settings.markdown_preview_summary = next;
        let val_json = if next { "true" } else { "false" };
        self.persist_settings_value("markdown_preview_summary", val_json);
        self.clear_panel_selection();
    }

    pub fn toggle_markdown_preview_wrap(&mut self) {
        let next = if let Some(ref mut modal) = self.markdown_preview_modal {
            modal.wrap = !modal.wrap;
            if modal.wrap {
                modal.scroll_x = 0;
            }
            modal.wrap
        } else {
            !self.settings.markdown_preview_wrap
        };
        self.settings.markdown_preview_wrap = next;
        let val_json = if next { "true" } else { "false" };
        self.persist_settings_value("markdown_preview_wrap", val_json);
        self.clear_panel_selection();
    }

    pub fn toggle_markdown_preview_link_urls(&mut self) {
        let next = if let Some(ref mut modal) = self.markdown_preview_modal {
            modal.show_link_urls = !modal.show_link_urls;
            modal.show_link_urls
        } else {
            !self.settings.markdown_preview_link_urls
        };
        self.settings.markdown_preview_link_urls = next;
        let val_json = if next { "true" } else { "false" };
        self.persist_settings_value("markdown_preview_link_urls", val_json);
        self.clear_panel_selection();
    }

    pub fn markdown_preview_find_next(&mut self, advance: bool) {
        let Some(ref mut modal) = self.markdown_preview_modal else {
            return;
        };
        if modal.search_query.is_empty() {
            modal.prompt = MarkdownPreviewPrompt::Search;
            modal.prompt_input.clear();
            return;
        }
        let query = modal.search_query.clone();
        if let Some((idx, total)) = modal.find_next(advance) {
            self.status_msg = format!("Found \"{query}\" ({idx}/{total})");
        } else {
            self.status_msg = format!("Not found: {query}");
        }
    }

    pub fn execute_markdown_preview_open_link(
        &mut self,
        url: String,
        local_md_path: Option<String>,
        force_external_app: bool,
    ) {
        if let Some(local_path) = local_md_path {
            if !force_external_app {
                match fs::read_to_string(&local_path) {
                    Ok(content) => {
                        if let Some(ref mut modal) = self.markdown_preview_modal {
                            if let Some(idx) =
                                modal.browse_files.iter().position(|p| p == &local_path)
                            {
                                modal.selected_file = idx;
                            }
                            modal.path = local_path.clone();
                            modal.source = MarkdownPreviewSource::WorkingTree;
                            modal.raw_content = content;
                            modal.rendered_width = 0;
                            modal.rendered_lines.clear();
                            modal.rendered_source_lines.clear();
                            modal.rendered_links.clear();
                            modal.headings.clear();
                            modal.selected_heading = 0;
                            modal.summary_list_state = ListSelection::default();
                            modal.scroll_y = 0;
                            modal.scroll_x = 0;
                            modal.max_scroll_y = 0;
                            modal.max_scroll_x = 0;
                            modal.search_matches.clear();
                            modal.search_match_idx = None;
                            modal.prompt = MarkdownPreviewPrompt::None;
                        }
                        self.status_msg = format!("Opened {local_path}");
                    }
                    Err(err) => {
                        self.status_msg = format!("Cannot open {local_path}: {err}");
                    }
                }
                return;
            }
            let root = resolve_repo_root();
            let custom = self.settings.open_folder_command.as_deref();
            let spec = build_open_file_spec(custom, &root, Path::new(&local_path));
            match spawn_open_folder(&spec) {
                Ok(()) => {
                    self.status_msg = format!("Opened {local_path}");
                }
                Err(err) => {
                    self.status_msg = format!("Failed to open {local_path}: {err}");
                }
            }
            return;
        }

        if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
            match open_url(&url) {
                Ok(()) => {
                    self.status_msg = format!("Opened {url}");
                }
                Err(err) => {
                    self.status_msg = format!("Open failed: {err}");
                }
            }
        } else {
            let base_dir = self
                .markdown_preview_modal
                .as_ref()
                .and_then(|m| Path::new(&m.path).parent().map(Path::to_path_buf))
                .unwrap_or_default();
            let clean = url.split('#').next().unwrap_or(&url);
            let target = base_dir.join(clean);
            let root = resolve_repo_root();
            let custom = self.settings.open_folder_command.as_deref();
            let spec = build_open_file_spec(custom, &root, &target);
            match spawn_open_folder(&spec) {
                Ok(()) => {
                    self.status_msg = format!("Opened {url}");
                }
                Err(err) => {
                    self.status_msg = format!("Failed to open {url}: {err}");
                }
            }
        }
    }

    pub fn open_markdown_preview_file_in_app(&mut self) {
        let Some((path, source)) = self
            .markdown_preview_modal
            .as_ref()
            .map(|m| (m.path.clone(), m.source.clone()))
        else {
            return;
        };
        if source != MarkdownPreviewSource::WorkingTree {
            self.status_msg = "Cannot open a historical commit snapshot in app".into();
            return;
        }
        let root = resolve_repo_root();
        let custom = self.settings.open_folder_command.as_deref();
        let spec = build_open_file_spec(custom, &root, Path::new(&path));
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg = match custom {
                    Some(cmd) => format!("Opened {path} ({cmd})"),
                    None => format!("Opened {path} in default app"),
                };
            }
            Err(err) => {
                self.status_msg = format!("Failed to open {path}: {err}");
            }
        }
    }

    pub fn edit_markdown_preview_file(&mut self) {
        let Some((path, source)) = self
            .markdown_preview_modal
            .as_ref()
            .map(|m| (m.path.clone(), m.source.clone()))
        else {
            return;
        };
        if source != MarkdownPreviewSource::WorkingTree {
            self.status_msg = "Cannot edit a historical commit snapshot".into();
            return;
        }
        match fs::read_to_string(&path) {
            Ok(content) => {
                self.markdown_preview_modal = None;
                self.branch_diff_modal = None;
                self.open_editor(path, content);
            }
            Err(err) => {
                self.status_msg = format!("Cannot open {path}: {err}");
            }
        }
    }

    pub fn open_repo_in_browser(&mut self) {
        let result = resolve_repo_web_url(self.settings.git_repo_url.as_deref(), get_repo_web_url)
            .and_then(|url| open_url(&url).map(|()| url));
        match result {
            Ok(_) => {
                self.status_msg = "Opened repository in browser".into();
            }
            Err(err) => {
                self.status_msg = format!("Open failed: {err}");
            }
        }
    }

    pub fn open_selected_history_commit(&mut self) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        if entry.location == CommitLocation::LocalOnly {
            self.status_msg = "Commit is local only (push first)".into();
            return;
        }
        let short = &entry.hash[..entry.hash.len().min(7)];
        let result = resolve_commit_web_url(
            self.settings.git_repo_url.as_deref(),
            self.settings.git_commit_url.as_deref(),
            &entry.hash,
            get_commit_web_url,
        )
        .and_then(|url| open_url(&url).map(|()| url));
        match result {
            Ok(_) => {
                self.status_msg = format!("Opened {short} in browser");
            }
            Err(err) => {
                self.status_msg = format!("Open failed: {err}");
            }
        }
    }

    pub fn select_file(&mut self, idx: usize) {
        if self.files.is_empty() {
            self.selected_file = 0;
            return;
        }
        let clamped = idx.min(self.files.len() - 1);
        if clamped != self.selected_file {
            self.selected_file = clamped;
            if let Some(file) = self.files.get(clamped) {
                self.status_msg = format!("Loading diff for {}...", file.path);
            }
            self.start_diff_load_async(true, true);
        }
    }

    pub fn start_diff_load_async(&mut self, reset_scroll: bool, clear_loading_status: bool) {
        if reset_scroll {
            self.reset_diff_scroll();
        }
        self.diff_load_gen = self.diff_load_gen.wrapping_add(1);
        let generation = self.diff_load_gen;
        let selected = self.files.get(self.selected_file).map(|f| f.path.clone());
        let settings = self.settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_diff_load = Some(rx);
        std::thread::spawn(move || {
            let lines = get_git_diff(&settings, selected.as_deref());
            let _ = tx.send(DiffLoadSnapshot {
                generation,
                lines,
                reset_scroll,
                clear_loading_status,
            });
        });
    }

    pub fn poll_pending_diff_load(&mut self) -> bool {
        let Some(rx) = self.pending_diff_load.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(snapshot) => {
                if snapshot.generation != self.diff_load_gen {
                    return false;
                }
                self.diff_lines = snapshot.lines;
                if snapshot.reset_scroll {
                    self.reset_diff_scroll();
                } else {
                    self.clamp_diff_scroll();
                }
                if snapshot.clear_loading_status && self.status_msg.starts_with("Loading diff") {
                    self.status_msg.clear();
                }
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_diff_load = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        }
    }

    pub fn update_diff_for_selected(&mut self, reset_scroll: bool) {
        let selected = self.files.get(self.selected_file).map(|f| f.path.as_str());
        self.diff_lines = get_git_diff(&self.settings, selected);
        if reset_scroll {
            self.reset_diff_scroll();
        } else {
            self.clamp_diff_scroll();
        }
    }

    pub fn diff_rendered_line_count(&self) -> usize {
        if self.diff_wrap && self.diff_viewport_width > 0 {
            wrapped_lines_row_count(&self.diff_lines, self.diff_viewport_width)
        } else {
            self.diff_lines.len()
        }
    }

    pub fn diff_max_vertical_scroll(&self) -> u16 {
        max_vertical_scroll(self.diff_rendered_line_count(), self.diff_viewport_height)
    }

    pub fn diff_max_horizontal_scroll(&self) -> u16 {
        if self.diff_wrap {
            0
        } else {
            max_horizontal_scroll_styled(&self.diff_lines, self.diff_viewport_width)
        }
    }

    pub fn reset_diff_scroll(&mut self) {
        self.diff_scroll = 0;
        self.diff_h_scroll = 0;
    }

    pub fn clamp_diff_scroll(&mut self) {
        self.diff_scroll = self.diff_scroll.min(self.diff_max_vertical_scroll());
        self.diff_h_scroll = self.diff_h_scroll.min(self.diff_max_horizontal_scroll());
    }

    pub fn scroll_diff_down(&mut self, lines: u16) {
        let max_scroll = self.diff_max_vertical_scroll();
        self.diff_scroll = self.diff_scroll.saturating_add(lines).min(max_scroll);
    }

    pub fn scroll_diff_left(&mut self, cols: u16) {
        if self.diff_wrap {
            return;
        }
        self.diff_h_scroll = self.diff_h_scroll.saturating_sub(cols);
    }

    pub fn scroll_diff_right(&mut self, cols: u16) {
        if self.diff_wrap {
            return;
        }
        let max_scroll = self.diff_max_horizontal_scroll();
        self.diff_h_scroll = self.diff_h_scroll.saturating_add(cols).min(max_scroll);
    }

    pub fn toggle_diff_wrap(&mut self) {
        self.diff_wrap = !self.diff_wrap;
        self.settings.diff_wrap = self.diff_wrap;
        if self.diff_wrap {
            self.diff_h_scroll = 0;
        }
        self.clamp_diff_scroll();
        let val_json = if self.diff_wrap { "true" } else { "false" };
        self.persist_settings_value("diff_wrap", val_json);
        self.status_msg = if self.diff_wrap {
            "Diff line wrap: ON".into()
        } else {
            "Diff line wrap: OFF".into()
        };
    }

    pub fn scroll_editor_down(&mut self, lines: u16, viewport_height: u16) {
        let line_count = self.editor_buf.split('\n').count();
        let max_scroll = max_vertical_scroll(line_count, viewport_height);
        self.editor_scroll.0 = self.editor_scroll.0.saturating_add(lines).min(max_scroll);
    }

    pub fn create_commit_all_in_repo(repo_path: &Path, msg: &str) -> Result<String, String> {
        let repo = Repository::open(repo_path).map_err(|e| e.message().to_string())?;
        let mut index = repo.index().map_err(|e| e.message().to_string())?;
        index
            .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .map_err(|e| e.message().to_string())?;
        index.write().map_err(|e| e.message().to_string())?;
        let tree_id = index.write_tree().map_err(|e| e.message().to_string())?;
        let parent = repo
            .head()
            .and_then(|h| h.peel_to_commit())
            .map_err(|e| e.message().to_string())?;
        if tree_id == parent.tree_id() {
            return Err("Nothing to commit".to_string());
        }
        let tree = repo
            .find_tree(tree_id)
            .map_err(|e| e.message().to_string())?;
        let sig = repo.signature().map_err(|e| e.message().to_string())?;
        let oid = repo
            .commit(Some("HEAD"), &sig, &sig, msg, &tree, &[&parent])
            .map_err(|e| e.message().to_string())?;
        Ok(oid.to_string()[..7].to_string())
    }

    pub fn commit_selection_range(&self) -> Option<(usize, usize)> {
        normalized_selection_range(
            &self.commit_msg,
            self.commit_selection_anchor,
            self.commit_cursor,
        )
    }

    pub fn commit_delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.commit_selection_range() else {
            self.commit_selection_anchor = None;
            return false;
        };
        self.commit_msg.drain(start..end);
        self.commit_cursor = start;
        self.commit_selection_anchor = None;
        true
    }

    pub fn commit_paste_str(&mut self, text: &str) {
        let sanitized = sanitize_single_line_paste(text);
        if sanitized.is_empty() && self.commit_selection_range().is_none() {
            return;
        }
        self.commit_delete_selection();
        let cursor = clamp_char_boundary(&self.commit_msg, self.commit_cursor);
        self.commit_msg.insert_str(cursor, &sanitized);
        self.commit_cursor = cursor + sanitized.len();
        self.commit_selection_anchor = None;
        self.editor_cursor_blink = std::time::Instant::now();
    }

    #[cfg(test)]
    pub fn handle_commit_popup_key(&mut self, key: &KeyEvent) {
        self.handle_commit_popup_key_with_width(key, 0);
    }

    pub fn handle_commit_popup_key_with_width(&mut self, key: &KeyEvent, wrap_width: usize) {
        self.editor_cursor_blink = std::time::Instant::now();
        self.commit_cursor = clamp_char_boundary(&self.commit_msg, self.commit_cursor);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl_or_super = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
        let word_mod = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL);
        let super_mod = key.modifiers.contains(KeyModifiers::SUPER);

        // Select All: Ctrl+A / Super+A
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
        {
            if !self.commit_msg.is_empty() {
                self.commit_selection_anchor = Some(0);
                self.commit_cursor = self.commit_msg.len();
            }
            return;
        }
        // Copy: Ctrl+C / Super+C
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            let text = if let Some((s, e)) = self.commit_selection_range() {
                self.commit_msg[s..e].to_string()
            } else {
                self.commit_msg.clone()
            };
            if !text.is_empty() {
                match copy_to_clipboard(&text) {
                    Ok(()) => {
                        self.status_msg = format!("Copied {} chars", text.chars().count());
                    }
                    Err(err) => {
                        self.status_msg = format!("Copy failed: {err}");
                    }
                }
            }
            return;
        }
        // Cut: Ctrl+X / Super+X
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('x') | KeyCode::Char('X'))
        {
            let (start, end) = self
                .commit_selection_range()
                .unwrap_or((0, self.commit_msg.len()));
            if start < end {
                let text = self.commit_msg[start..end].to_string();
                let copy_res = copy_to_clipboard(&text);
                self.commit_msg.drain(start..end);
                self.commit_cursor = start;
                self.commit_selection_anchor = None;
                let chars = text.chars().count();
                self.status_msg = match copy_res {
                    Ok(()) => format!("Cut {chars} chars"),
                    Err(err) => format!("Cut ({chars} chars; clipboard error: {err})"),
                };
            }
            return;
        }
        // Paste: Ctrl+V / Super+V
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('v') | KeyCode::Char('V'))
        {
            match read_from_clipboard() {
                Ok(text) => {
                    let chars = text.chars().count();
                    self.commit_paste_str(&text);
                    self.status_msg = format!("Pasted {chars} chars");
                }
                Err(err) => {
                    self.status_msg = format!("Paste failed: {err}");
                }
            }
            return;
        }
        // Delete previous word: Ctrl+W
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W'))
        {
            if !self.commit_delete_selection() && self.commit_cursor > 0 {
                let prev = prev_word_boundary(&self.commit_msg, self.commit_cursor);
                self.commit_msg.drain(prev..self.commit_cursor);
                self.commit_cursor = prev;
            }
            return;
        }

        match key.code {
            KeyCode::Enter => {
                self.submit_commit_popup();
            }
            KeyCode::F(8) => {
                self.commit_and_push = !self.commit_and_push;
            }
            KeyCode::Esc => {
                if self.commit_selection_range().is_some() {
                    self.commit_selection_anchor = None;
                } else {
                    self.commit_popup = false;
                    self.commit_msg.clear();
                    self.commit_cursor = 0;
                    self.commit_selection_anchor = None;
                }
            }
            KeyCode::Left => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                    self.commit_cursor = if super_mod {
                        0
                    } else if word_mod {
                        prev_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        prev_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                } else if let Some((start, _)) = self.commit_selection_range()
                    && !word_mod
                    && !super_mod
                {
                    self.commit_cursor = start;
                    self.commit_selection_anchor = None;
                } else {
                    self.commit_selection_anchor = None;
                    self.commit_cursor = if super_mod {
                        0
                    } else if word_mod {
                        prev_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        prev_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                }
            }
            KeyCode::Right => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                    self.commit_cursor = if super_mod {
                        self.commit_msg.len()
                    } else if word_mod {
                        next_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        next_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                } else if let Some((_, end)) = self.commit_selection_range()
                    && !word_mod
                    && !super_mod
                {
                    self.commit_cursor = end;
                    self.commit_selection_anchor = None;
                } else {
                    self.commit_selection_anchor = None;
                    self.commit_cursor = if super_mod {
                        self.commit_msg.len()
                    } else if word_mod {
                        next_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        next_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                }
            }
            KeyCode::Up => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                } else {
                    self.commit_selection_anchor = None;
                }
                let char_idx = self.commit_msg[..self.commit_cursor].chars().count();
                if wrap_width > 0 && char_idx >= wrap_width {
                    let target_char = char_idx - wrap_width;
                    self.commit_cursor = self
                        .commit_msg
                        .char_indices()
                        .nth(target_char)
                        .map(|(idx, _)| idx)
                        .unwrap_or(0);
                } else {
                    self.commit_cursor = 0;
                }
            }
            KeyCode::Down => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                } else {
                    self.commit_selection_anchor = None;
                }
                let char_idx = self.commit_msg[..self.commit_cursor].chars().count();
                if wrap_width > 0 {
                    let target_char = char_idx.saturating_add(wrap_width);
                    self.commit_cursor = self
                        .commit_msg
                        .char_indices()
                        .nth(target_char)
                        .map(|(idx, _)| idx)
                        .unwrap_or(self.commit_msg.len());
                } else {
                    self.commit_cursor = self.commit_msg.len();
                }
            }
            KeyCode::Home => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                } else {
                    self.commit_selection_anchor = None;
                }
                self.commit_cursor = 0;
            }
            KeyCode::End => {
                if shift {
                    if self.commit_selection_anchor.is_none() {
                        self.commit_selection_anchor = Some(self.commit_cursor);
                    }
                } else {
                    self.commit_selection_anchor = None;
                }
                self.commit_cursor = self.commit_msg.len();
            }
            KeyCode::Backspace => {
                if !self.commit_delete_selection() && self.commit_cursor > 0 {
                    let prev = if super_mod {
                        0
                    } else if word_mod {
                        prev_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        prev_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                    self.commit_msg.drain(prev..self.commit_cursor);
                    self.commit_cursor = prev;
                }
            }
            KeyCode::Delete => {
                if !self.commit_delete_selection() && self.commit_cursor < self.commit_msg.len() {
                    let next = if word_mod {
                        next_word_boundary(&self.commit_msg, self.commit_cursor)
                    } else {
                        next_char_boundary(&self.commit_msg, self.commit_cursor)
                    };
                    self.commit_msg.drain(self.commit_cursor..next);
                }
            }
            KeyCode::Char(c) if is_text_input_char(key, c) => {
                self.commit_delete_selection();
                let cursor = clamp_char_boundary(&self.commit_msg, self.commit_cursor);
                self.commit_msg.insert(cursor, c);
                self.commit_cursor = cursor + c.len_utf8();
            }
            _ => {
                if let Some(hint) = macos_option_meta_hint(key) {
                    self.status_msg = hint;
                }
            }
        }
        if self.commit_selection_anchor == Some(self.commit_cursor) {
            self.commit_selection_anchor = None;
        }
    }

    pub fn submit_commit_popup(&mut self) {
        self.commit_popup = false;
        self.commit_selection_anchor = None;
        if self.commit_msg.trim().is_empty() {
            self.commit_msg.clear();
            self.commit_cursor = 0;
            self.status_msg = "Commit message cannot be empty".into();
            return;
        }
        self.git_commit_all();
    }

    pub fn git_commit_all(&mut self) {
        if self.pending_git_commit.is_some() {
            self.status_msg = "Commit already in progress...".into();
            return;
        }
        let msg = self.commit_msg.clone();
        self.pending_commit_push = self.commit_and_push;
        self.status_msg = "Creating commit...".into();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_commit = Some(rx);
        std::thread::spawn(move || {
            let res = Self::create_commit_all_in_repo(Path::new("."), &msg);
            let _ = tx.send(res);
        });
    }

    pub fn poll_pending_git_commit(&mut self) -> bool {
        let Some(rx) = self.pending_git_commit.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(hash)) => {
                let push_after = self.pending_commit_push;
                self.pending_commit_push = false;
                self.commit_msg.clear();
                self.commit_cursor = 0;
                self.commit_selection_anchor = None;
                self.start_git_refresh_async(true, None);
                if push_after {
                    self.status_msg = format!("Commit {hash} created — pushing...");
                    self.run_git_cmd(&["push"]);
                } else {
                    self.status_msg = format!("Commit {hash} created");
                }
                true
            }
            Ok(Err(err)) => {
                self.pending_commit_push = false;
                self.status_msg = format!("Commit error: {err}");
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_commit = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_commit_push = false;
                self.status_msg = "Commit aborted".into();
                true
            }
        }
    }

    pub fn run_git_cmd(&mut self, args: &[&str]) {
        if let Some((ref running, _)) = self.pending_git_cmd {
            self.status_msg = format!("Already running git {running}...");
            return;
        }
        let label = args.join(" ");
        self.status_msg = format!("Running git {label}...");
        let owned_args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_cmd = Some((label, rx));
        std::thread::spawn(move || {
            let res = Command::new("git").args(&owned_args).output();
            let _ = tx.send(res);
        });
    }

    pub fn poll_pending_git_cmd(&mut self) -> bool {
        let Some((label, rx)) = self.pending_git_cmd.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(res) => {
                match res {
                    Ok(out) if out.status.success() => {
                        self.status_msg = format!("git {label} OK");
                        self.start_git_refresh_async(true, None);
                    }
                    Ok(out) => {
                        let err = String::from_utf8_lossy(&out.stderr);
                        self.status_msg =
                            format!("Error: {}", err.lines().next().unwrap_or("failed"));
                    }
                    Err(e) => self.status_msg = format_git_spawn_error("Error", &e),
                }
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_git_cmd = Some((label, rx));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status_msg = format!("Error: git {label} aborted");
                true
            }
        }
    }
}
