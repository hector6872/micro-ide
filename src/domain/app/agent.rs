//! AI agent panel, auto-launch, and prompt queue operations on `App`.

#[allow(unused_imports)]
use super::*;

impl App {
    pub fn set_agent_launch_status(&mut self, launcher_name: &str, launch_cmd: &str) {
        let msg = self.agent_launch_status_msg(launcher_name, launch_cmd);
        if !self
            .settings
            .shortcuts
            .set_agent_auto_launch
            .primary_display()
            .is_empty()
        {
            self.status_hint = Some((StatusHintAction::SetAgentAutoLaunch, msg.clone()));
        } else {
            self.status_hint = None;
        }
        self.status_msg = msg;
    }

    pub fn set_active_agent_as_auto_launch(&mut self) {
        let Some(name) = self
            .agent_active_launcher
            .and_then(|idx| self.settings.agent_launchers.get(idx))
            .map(|l| l.name.clone())
        else {
            self.status_msg = "No active agent running".into();
            return;
        };
        let is_current_auto_launch = self
            .settings
            .agent_auto_launch
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(&name));
        if is_current_auto_launch {
            self.persist_agent_auto_launch(None);
            self.status_msg =
                format!("Auto-launch disabled for \"{name}\" (.micro-ide/settings.json)");
        } else {
            self.persist_agent_auto_launch(Some(&name));
            self.status_msg = format!("Auto-launch set to \"{name}\" (.micro-ide/settings.json)");
        }
    }

    pub fn persist_terminal_maximized(&mut self) {
        self.settings.terminal_maximized = self.terminal_maximized;
        let val_json = match self.terminal_maximized {
            TerminalMaximized::None => "\"none\"",
            TerminalMaximized::Local => "\"local\"",
            TerminalMaximized::Remote => "\"remote\"",
        };
        self.persist_settings_value("terminal_maximized", val_json);
    }

    pub fn toggle_agent_panel(&mut self) {
        self.agent_panel_open = !self.agent_panel_open;
        if self.agent_panel_open {
            self.set_focus(Focus::Agent);
            self.status_msg = "Agent panel opened (F8 to hide)".into();
        } else {
            self.agent_passthrough = false;
            if matches!(self.zoomed_panel, Some(Focus::Agent | Focus::AgentQueue)) {
                self.zoomed_panel = None;
            }
            if matches!(self.focus, Focus::Agent | Focus::AgentQueue) {
                self.set_focus(Focus::Files);
            }
            self.status_msg = "Agent panel hidden (F8 to show)".into();
        }
        self.persist_agent_panel_open();
    }

    pub fn is_agent_passthrough_active(&self) -> bool {
        self.agent_passthrough && self.focus == Focus::Agent
    }

    pub fn matches_agent_passthrough_shortcut(&self, key: &KeyEvent) -> bool {
        self.focus == Focus::Agent
            && self
                .settings
                .shortcuts
                .toggle_agent_passthrough
                .matches(key)
    }

    pub fn toggle_agent_passthrough(&mut self) {
        self.agent_passthrough = !self.agent_passthrough;
        let key_hint = {
            let key = self
                .settings
                .shortcuts
                .toggle_agent_passthrough
                .primary_display();
            if key.is_empty() {
                "header".to_string()
            } else {
                key.to_string()
            }
        };
        if self.agent_passthrough {
            if !self.agent_panel_open {
                self.agent_panel_open = true;
                self.persist_agent_panel_open();
            }
            self.set_focus(Focus::Agent);
            self.status_msg =
                format!("Agent passthrough: ON (IDE shortcuts disabled, {key_hint} to exit)");
        } else {
            self.status_msg = "Agent passthrough: OFF (IDE shortcuts restored)".into();
        }
    }

    pub fn toggle_agent_position(&mut self) {
        self.settings.agent_panel_position = match self.settings.agent_panel_position {
            AgentPanelPosition::Left => AgentPanelPosition::Right,
            AgentPanelPosition::Right => AgentPanelPosition::Left,
        };
        let side = match self.settings.agent_panel_position {
            AgentPanelPosition::Left => "left",
            AgentPanelPosition::Right => "right",
        };
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.set_focus(Focus::Agent);
            self.persist_agent_panel_open();
        }
        self.persist_agent_panel_position();
        self.status_msg = format!("Agent panel positioned on {side}");
    }

    pub fn effective_agent_panel_width_percent(&self) -> u16 {
        self.agent_active_launcher
            .and_then(|i| self.settings.agent_launchers.get(i))
            .and_then(|l| l.width_percent)
            .unwrap_or(self.settings.agent_panel_width_percent)
    }

    pub fn request_launch_agent(&mut self, index: usize) {
        self.request_launch_agent_with_resume(index, None);
    }

    pub fn request_launch_agent_with_resume(
        &mut self,
        index: usize,
        resume_override: Option<bool>,
    ) {
        if let Some(launcher) = self.settings.agent_launchers.get(index)
            && launcher.active
        {
            if !self.agent_panel_open {
                self.agent_panel_open = true;
                self.persist_agent_panel_open();
            }
            self.set_focus(Focus::Agent);
            if let Some(vis_idx) = self
                .settings
                .active_agent_launchers()
                .iter()
                .position(|(i, _)| *i == index)
            {
                self.agent_selected_launcher = vis_idx;
            }
            self.agent_pending_launch = Some((index, resume_override));
            self.agent_pending_launch_cwd = None;
            self.agent_error = None;
            self.clear_agent_done_notify();
        }
    }

    pub fn maybe_queue_auto_launch_agent(
        &mut self,
        target_cwd: Option<PathBuf>,
        stop_existing_on_auto_launch: bool,
    ) -> bool {
        let Some(target_name) = self
            .settings
            .agent_auto_launch
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            return false;
        };
        if !self.agent_panel_open {
            return false;
        }
        if let Some((vis_idx, (real_idx, _))) = self
            .settings
            .active_agent_launchers()
            .into_iter()
            .enumerate()
            .find(|(_, (_, l))| l.name.eq_ignore_ascii_case(&target_name))
        {
            self.agent_selected_launcher = vis_idx;
            self.agent_pending_launch = Some((real_idx, None));
            self.agent_pending_launch_cwd = target_cwd;
            self.agent_error = None;
            self.clear_agent_done_notify();
            return true;
        }
        let is_inactive = self
            .settings
            .agent_launchers
            .iter()
            .any(|l| !l.active && l.name.eq_ignore_ascii_case(&target_name));
        let msg = if is_inactive {
            format!("Auto-launch agent \"{target_name}\" is inactive in agent_launchers")
        } else {
            format!("Auto-launch agent \"{target_name}\" not found in agent_launchers")
        };
        if stop_existing_on_auto_launch && self.agent_active_launcher.is_some() {
            self.agent_pending_stop = true;
        }
        self.agent_error = Some(msg.clone());
        self.status_msg = msg;
        false
    }

    pub fn agent_folder_diff_label(&self) -> Option<String> {
        let agent_dir = self.agent_launch_cwd.as_ref()?;
        let current_dir = self
            .local_term_cwd
            .clone()
            .or_else(|| std::env::current_dir().ok())?;
        if paths_refer_to_same_dir(agent_dir, &current_dir) {
            return None;
        }
        let dir_label = |path: &Path| -> String {
            path.file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string())
        };
        let agent_name = dir_label(agent_dir);
        let current_name = dir_label(&current_dir);
        if agent_name == current_name {
            Some(format!("⚠ folder diff: {}", agent_dir.display()))
        } else {
            Some(format!("⚠ folder diff: {agent_name} -> {current_name}"))
        }
    }

    /// Detect when an agent turn finishes via BEL `\x07` while the window is unfocused.
    pub fn check_agent_turn_finished(&mut self, bel_seen: bool) -> bool {
        if bel_seen && !self.window_focused {
            self.agent_done_notify = true;
            self.agent_done_at = Some(Instant::now());
            true
        } else {
            false
        }
    }

    /// Clear any pending agent completion notification and stop blinking.
    pub fn clear_agent_done_notify(&mut self) {
        self.agent_done_notify = false;
        self.agent_done_at = None;
    }

    /// Record that a prompt was submitted to the active agent PTY.
    pub fn note_agent_turn_submitted(&mut self, now: Instant, output_seq: u64) {
        self.agent_turn_pending = true;
        self.agent_turn_started_at = Some(now);
        self.agent_turn_last_output_at = None;
        self.agent_turn_output_updates = 0;
        self.agent_turn_last_seq = output_seq;
    }

    /// Clear any in-flight agent turn tracking state.
    pub fn clear_agent_turn_pending(&mut self) {
        self.agent_turn_pending = false;
        self.agent_turn_started_at = None;
        self.agent_turn_last_output_at = None;
        self.agent_turn_output_updates = 0;
    }

    /// Detect when an agent turn finishes via BEL `\x07` or sustained output followed by quiescence.
    /// Returns `(finished, notified_unfocused)`.
    pub fn poll_agent_turn_finished(
        &mut self,
        bel_seen: bool,
        output_seq: u64,
        now: Instant,
    ) -> (bool, bool) {
        const IDLE_TIMEOUT: Duration = Duration::from_millis(2000);
        const MIN_ACTIVE_DURATION: Duration = Duration::from_millis(600);
        const MIN_OUTPUT_UPDATES: u64 = 2;

        if bel_seen {
            self.clear_agent_turn_pending();
            let notified = self.check_agent_turn_finished(true);
            return (true, notified);
        }
        if !self.agent_turn_pending {
            return (false, false);
        }
        if output_seq != self.agent_turn_last_seq {
            self.agent_turn_last_seq = output_seq;
            self.agent_turn_last_output_at = Some(now);
            self.agent_turn_output_updates = self.agent_turn_output_updates.saturating_add(1);
            return (false, false);
        }
        let (Some(last_out), Some(started_at)) =
            (self.agent_turn_last_output_at, self.agent_turn_started_at)
        else {
            return (false, false);
        };
        if now.saturating_duration_since(last_out) < IDLE_TIMEOUT {
            return (false, false);
        }
        let active_span = last_out.saturating_duration_since(started_at);
        let finished = self.agent_turn_output_updates >= MIN_OUTPUT_UPDATES
            && active_span >= MIN_ACTIVE_DURATION;
        self.clear_agent_turn_pending();
        if finished {
            let notified = self.check_agent_turn_finished(true);
            (true, notified)
        } else {
            (false, false)
        }
    }

    /// Return `true` on the 500ms "on" phase when an agent finished while the terminal window lacked focus.
    pub fn should_blink_agent_done(&self, now: Instant) -> bool {
        self.agent_done_notify
            && !self.window_focused
            && self.agent_done_at.is_some_and(|t| {
                (now.saturating_duration_since(t).as_millis() / 500).is_multiple_of(2)
            })
    }

    pub fn persist_agent_queue(&self) {
        if self.agent_queue_path.as_os_str().is_empty() {
            return;
        }
        if self.agent_queue.is_empty() {
            if self.agent_queue_path.exists() {
                let _ = fs::remove_file(&self.agent_queue_path);
            }
            return;
        }
        if let Some(parent) = self.agent_queue_path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return;
        }
        let _ = fs::write(
            &self.agent_queue_path,
            format_agent_queue_json(&self.agent_queue),
        );
    }

    pub fn switch_agent_queue_project(&mut self, new_root: &Path) {
        if self.agent_queue_path.as_os_str().is_empty() {
            return;
        }
        self.persist_agent_queue();
        self.agent_queue_path = project_agent_queue_path(new_root);
        self.agent_queue = load_agent_queue_from_file(&self.agent_queue_path);
        self.agent_queue_selected = 0;
        self.agent_queue_list_state.select(None);
        self.agent_queue_editing = None;
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
    }

    pub fn start_agent_queue_add(&mut self) {
        self.set_focus(Focus::AgentQueue);
        self.agent_queue_editing = Some(AgentQueueEditMode::Adding);
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
        self.agent_queue_selection_anchor = None;
    }

    pub fn start_agent_queue_edit(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        let msg = self.agent_queue[idx].clone();
        self.set_focus(Focus::AgentQueue);
        self.agent_queue_editing = Some(AgentQueueEditMode::Editing(idx));
        self.agent_queue_cursor = msg.len();
        self.agent_queue_selection_anchor = None;
        self.agent_queue_input = msg;
    }

    pub fn commit_agent_queue_input(&mut self) {
        let trimmed = self.agent_queue_input.trim().to_string();
        let mut changed = false;
        if let Some(mode) = self.agent_queue_editing.take()
            && !trimmed.is_empty()
        {
            match mode {
                AgentQueueEditMode::Adding => {
                    self.agent_queue.push(trimmed);
                    self.agent_queue_selected = self.agent_queue.len() - 1;
                    self.status_msg =
                        format!("Queued message ({} in queue)", self.agent_queue.len());
                    changed = true;
                }
                AgentQueueEditMode::Editing(idx) => {
                    if idx < self.agent_queue.len() {
                        self.agent_queue[idx] = trimmed;
                        self.agent_queue_selected = idx;
                        self.status_msg = "Updated queued message".into();
                        changed = true;
                    }
                }
            }
        }
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
        self.agent_queue_selection_anchor = None;
        if changed {
            self.persist_agent_queue();
        }
    }

    pub fn cancel_agent_queue_input(&mut self) {
        self.agent_queue_editing = None;
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
        self.agent_queue_selection_anchor = None;
    }

    pub fn agent_queue_selection_range(&self) -> Option<(usize, usize)> {
        normalized_selection_range(
            &self.agent_queue_input,
            self.agent_queue_selection_anchor,
            self.agent_queue_cursor,
        )
    }

    pub fn agent_queue_delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.agent_queue_selection_range() else {
            self.agent_queue_selection_anchor = None;
            return false;
        };
        self.agent_queue_input.drain(start..end);
        self.agent_queue_cursor = start;
        self.agent_queue_selection_anchor = None;
        true
    }

    pub fn agent_queue_paste_str(&mut self, text: &str) {
        let sanitized = sanitize_single_line_paste(text);
        if sanitized.is_empty() && self.agent_queue_selection_range().is_none() {
            return;
        }
        self.agent_queue_delete_selection();
        let cursor = clamp_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
        self.agent_queue_input.insert_str(cursor, &sanitized);
        self.agent_queue_cursor = cursor + sanitized.len();
        self.agent_queue_selection_anchor = None;
    }

    pub fn set_focus(&mut self, focus: Focus) {
        let prev = self.focus;
        self.focus = focus;
        self.on_focus_changed(prev);
    }

    pub fn on_focus_changed(&mut self, prev_focus: Focus) {
        if prev_focus != self.focus {
            if self.zoomed_panel.is_some_and(|z| z != self.focus) {
                self.zoomed_panel = None;
            }
            if self.resize_mode {
                self.status_msg = self.resize_mode_status_msg();
            } else {
                self.status_msg.clear();
            }
        }
        if prev_focus == Focus::AgentQueue
            && self.focus != Focus::AgentQueue
            && self.agent_queue_editing.is_some()
            && self.agent_queue_input.trim().is_empty()
        {
            self.cancel_agent_queue_input();
        }
    }

    pub fn select_agent_queue(&mut self, idx: usize) {
        if self.agent_queue.is_empty() {
            self.agent_queue_selected = 0;
        } else {
            self.agent_queue_selected = idx.min(self.agent_queue.len() - 1);
        }
    }

    pub fn request_remove_agent_queue_selected(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        self.confirm_agent_queue_delete = Some(AgentQueueDeleteTarget::Selected {
            index: idx,
            preview: self.agent_queue[idx].clone(),
        });
    }

    pub fn request_clear_agent_queue(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        self.confirm_agent_queue_delete = Some(AgentQueueDeleteTarget::All(self.agent_queue.len()));
    }

    pub fn execute_agent_queue_delete(&mut self, target: AgentQueueDeleteTarget) {
        match target {
            AgentQueueDeleteTarget::Selected { index, .. } => {
                if index < self.agent_queue.len() {
                    self.agent_queue_selected = index;
                    self.remove_agent_queue_selected();
                }
            }
            AgentQueueDeleteTarget::All(_) => {
                self.clear_agent_queue();
            }
        }
    }

    pub fn remove_agent_queue_selected(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        self.agent_queue.remove(idx);
        if self.agent_queue.is_empty() {
            self.agent_queue_selected = 0;
            self.agent_queue_list_state.select(None);
        } else {
            self.agent_queue_selected = idx.saturating_sub(1).min(self.agent_queue.len() - 1);
        }
        self.status_msg = format!("Removed message ({} left)", self.agent_queue.len());
        self.persist_agent_queue();
    }

    pub fn clear_agent_queue(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        self.agent_queue.clear();
        self.agent_queue_selected = 0;
        self.agent_queue_list_state.select(None);
        self.status_msg = "Cleared agent queue".into();
        self.persist_agent_queue();
    }

    pub fn move_agent_queue_selected(&mut self, up: bool) {
        if self.agent_queue.len() < 2 {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        let mut moved = false;
        if up && idx > 0 {
            self.agent_queue.swap(idx, idx - 1);
            self.agent_queue_selected = idx - 1;
            moved = true;
        } else if !up && idx + 1 < self.agent_queue.len() {
            self.agent_queue.swap(idx, idx + 1);
            self.agent_queue_selected = idx + 1;
            moved = true;
        }
        if moved {
            self.persist_agent_queue();
        }
    }

    pub fn copy_agent_queue_selected(&mut self) {
        if self.agent_queue.is_empty() {
            self.status_msg = "Agent queue is empty".into();
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        let msg = &self.agent_queue[idx];
        match copy_to_clipboard(msg) {
            Ok(()) => {
                self.status_msg = format!("Copied queued message ({} chars)", msg.chars().count());
            }
            Err(err) => {
                self.status_msg = format!("Copy failed: {err}");
            }
        }
    }

    pub fn insert_agent_queue_selected(&mut self) {
        self.dispatch_agent_queue_selected(false);
    }

    pub fn send_agent_queue_selected(&mut self) {
        self.dispatch_agent_queue_selected(true);
    }

    pub fn dispatch_agent_queue_selected(&mut self, submit: bool) {
        if self.agent_queue.is_empty() {
            self.status_msg = "Agent queue is empty".into();
            return;
        }
        if self.agent_active_launcher.is_none() {
            self.status_msg =
                "No active agent running (start an agent or press 'c' to copy)".into();
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        let msg = self.agent_queue.remove(idx);
        if self.agent_queue.is_empty() {
            self.agent_queue_selected = 0;
            self.agent_queue_list_state.select(None);
        } else {
            self.agent_queue_selected = idx.saturating_sub(1).min(self.agent_queue.len() - 1);
        }
        self.agent_queue_pending_send = Some(PendingAgentQueueSend { text: msg, submit });
        self.set_focus(Focus::Agent);
        self.persist_agent_queue();
    }

    pub fn handle_agent_queue_key(&mut self, key: &KeyEvent) {
        if let Some(dir) = page_nav_direction(key, false) {
            let step = if self.agent_queue_viewport_height > 0 {
                self.agent_queue_viewport_height as usize
            } else {
                10
            };
            self.select_agent_queue(page_index(
                self.agent_queue_selected,
                self.agent_queue.len(),
                step,
                dir == PageDir::Down,
            ));
            return;
        }
        match key.code {
            KeyCode::Char('a') | KeyCode::Char('+') | KeyCode::Char('n') => {
                self.start_agent_queue_add();
            }
            KeyCode::Char('e') => {
                self.start_agent_queue_edit();
            }
            KeyCode::Char('d') | KeyCode::Delete | KeyCode::Backspace => {
                self.request_remove_agent_queue_selected();
            }
            KeyCode::Char('x') | KeyCode::Char('X')
                if key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.request_clear_agent_queue();
            }
            KeyCode::Char('c') => {
                self.copy_agent_queue_selected();
            }
            KeyCode::Enter => {
                if key.modifiers.contains(KeyModifiers::ALT) {
                    self.send_agent_queue_selected();
                } else {
                    self.insert_agent_queue_selected();
                }
            }
            KeyCode::Char('s') => {
                self.send_agent_queue_selected();
            }
            KeyCode::Char(c @ '1'..='9')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                let idx = (c as usize) - ('1' as usize);
                if idx < self.agent_queue.len() {
                    self.select_agent_queue(idx);
                    self.insert_agent_queue_selected();
                }
            }
            KeyCode::Up => {
                if key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL)
                {
                    self.move_agent_queue_selected(true);
                } else {
                    self.select_agent_queue(self.agent_queue_selected.saturating_sub(1));
                }
            }
            KeyCode::Down => {
                if key
                    .modifiers
                    .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL)
                {
                    self.move_agent_queue_selected(false);
                } else {
                    self.select_agent_queue(self.agent_queue_selected + 1);
                }
            }
            KeyCode::Char('j') | KeyCode::Char('J') => {
                self.move_agent_queue_selected(true);
            }
            KeyCode::Char('k') | KeyCode::Char('K') => {
                self.move_agent_queue_selected(false);
            }
            _ => {
                self.maybe_hint_macos_option_as_meta(key);
            }
        }
    }

    pub fn maybe_hint_macos_option_as_meta(&mut self, key: &KeyEvent) {
        #[cfg(target_os = "macos")]
        if let Some(hint) = option_as_meta_panel_hint(key) {
            self.status_msg = hint;
        }
        #[cfg(not(target_os = "macos"))]
        let _ = key;
    }

    pub fn handle_agent_queue_input_key(&mut self, key: &KeyEvent) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl_or_super = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER);
        let word_mod = key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL);
        let super_mod = key.modifiers.contains(KeyModifiers::SUPER);

        // Super+A: select all (Ctrl+A stays move-to-start for readline compatibility)
        if super_mod
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('a') | KeyCode::Char('A'))
        {
            if !self.agent_queue_input.is_empty() {
                self.agent_queue_selection_anchor = Some(0);
                self.agent_queue_cursor = self.agent_queue_input.len();
            }
            return;
        }
        // Copy: Ctrl+C / Super+C
        if ctrl_or_super
            && !key.modifiers.contains(KeyModifiers::ALT)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            let text = if let Some((s, e)) = self.agent_queue_selection_range() {
                self.agent_queue_input[s..e].to_string()
            } else {
                self.agent_queue_input.clone()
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
                .agent_queue_selection_range()
                .unwrap_or((0, self.agent_queue_input.len()));
            if start < end {
                let text = self.agent_queue_input[start..end].to_string();
                let copy_res = copy_to_clipboard(&text);
                self.agent_queue_input.drain(start..end);
                self.agent_queue_cursor = start;
                self.agent_queue_selection_anchor = None;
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
                    self.agent_queue_paste_str(&text);
                    self.status_msg = format!("Pasted {chars} chars");
                }
                Err(err) => {
                    self.status_msg = format!("Paste failed: {err}");
                }
            }
            return;
        }

        match key.code {
            KeyCode::Enter => self.commit_agent_queue_input(),
            KeyCode::Esc => self.cancel_agent_queue_input(),
            KeyCode::Left => {
                if shift {
                    if self.agent_queue_selection_anchor.is_none() {
                        self.agent_queue_selection_anchor = Some(self.agent_queue_cursor);
                    }
                    self.agent_queue_cursor = if super_mod {
                        0
                    } else if word_mod {
                        prev_word_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else if self.agent_queue_cursor > 0 {
                        prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else {
                        0
                    };
                } else if let Some((start, _)) = self.agent_queue_selection_range()
                    && !word_mod
                    && !super_mod
                {
                    self.agent_queue_cursor = start;
                    self.agent_queue_selection_anchor = None;
                } else {
                    self.agent_queue_selection_anchor = None;
                    self.agent_queue_cursor = if super_mod {
                        0
                    } else if word_mod {
                        prev_word_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else if self.agent_queue_cursor > 0 {
                        prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else {
                        0
                    };
                }
            }
            KeyCode::Right => {
                if shift {
                    if self.agent_queue_selection_anchor.is_none() {
                        self.agent_queue_selection_anchor = Some(self.agent_queue_cursor);
                    }
                    self.agent_queue_cursor = if super_mod {
                        self.agent_queue_input.len()
                    } else if word_mod {
                        next_word_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else if self.agent_queue_cursor < self.agent_queue_input.len() {
                        next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else {
                        self.agent_queue_input.len()
                    };
                } else if let Some((_, end)) = self.agent_queue_selection_range()
                    && !word_mod
                    && !super_mod
                {
                    self.agent_queue_cursor = end;
                    self.agent_queue_selection_anchor = None;
                } else {
                    self.agent_queue_selection_anchor = None;
                    self.agent_queue_cursor = if super_mod {
                        self.agent_queue_input.len()
                    } else if word_mod {
                        next_word_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else if self.agent_queue_cursor < self.agent_queue_input.len() {
                        next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor)
                    } else {
                        self.agent_queue_input.len()
                    };
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                self.agent_queue_cursor = 0;
            }
            KeyCode::Char('e') | KeyCode::Char('E')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                self.agent_queue_cursor = self.agent_queue_input.len();
            }
            KeyCode::Char('b') | KeyCode::Char('B')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.agent_queue_selection_anchor = None;
                self.agent_queue_cursor =
                    prev_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Char('f') | KeyCode::Char('F')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.agent_queue_selection_anchor = None;
                self.agent_queue_cursor =
                    next_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Char('b') | KeyCode::Char('B')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                if self.agent_queue_cursor > 0 {
                    self.agent_queue_cursor =
                        prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Char('f') | KeyCode::Char('F')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                if self.agent_queue_cursor < self.agent_queue_input.len() {
                    self.agent_queue_cursor =
                        next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Home => {
                if shift {
                    if self.agent_queue_selection_anchor.is_none() {
                        self.agent_queue_selection_anchor = Some(self.agent_queue_cursor);
                    }
                } else {
                    self.agent_queue_selection_anchor = None;
                }
                self.agent_queue_cursor = 0;
            }
            KeyCode::End => {
                if shift {
                    if self.agent_queue_selection_anchor.is_none() {
                        self.agent_queue_selection_anchor = Some(self.agent_queue_cursor);
                    }
                } else {
                    self.agent_queue_selection_anchor = None;
                }
                self.agent_queue_cursor = self.agent_queue_input.len();
            }
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::SUPER) => {
                if !self.agent_queue_delete_selection() {
                    let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                    self.agent_queue_input.drain(..cursor);
                    self.agent_queue_cursor = 0;
                }
            }
            KeyCode::Backspace
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                if !self.agent_queue_delete_selection() {
                    let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                    let prev = prev_word_boundary(&self.agent_queue_input, cursor);
                    self.agent_queue_input.drain(prev..cursor);
                    self.agent_queue_cursor = prev;
                }
            }
            KeyCode::Char('w') | KeyCode::Char('W')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if !self.agent_queue_delete_selection() {
                    let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                    let prev = prev_word_boundary(&self.agent_queue_input, cursor);
                    self.agent_queue_input.drain(prev..cursor);
                    self.agent_queue_cursor = prev;
                }
            }
            KeyCode::Delete
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                if !self.agent_queue_delete_selection() {
                    let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                    let next = next_word_boundary(&self.agent_queue_input, cursor);
                    self.agent_queue_input.drain(cursor..next);
                }
            }
            KeyCode::Char('d') | KeyCode::Char('D')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                if !self.agent_queue_delete_selection() {
                    let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                    let next = next_word_boundary(&self.agent_queue_input, cursor);
                    self.agent_queue_input.drain(cursor..next);
                }
            }
            KeyCode::Char('u') | KeyCode::Char('U')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.drain(..cursor);
                self.agent_queue_cursor = 0;
            }
            KeyCode::Char('k') | KeyCode::Char('K')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_selection_anchor = None;
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.drain(cursor..);
            }
            KeyCode::Backspace => {
                if !self.agent_queue_delete_selection() && self.agent_queue_cursor > 0 {
                    let prev = prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                    self.agent_queue_input.drain(prev..self.agent_queue_cursor);
                    self.agent_queue_cursor = prev;
                }
            }
            KeyCode::Delete => {
                if !self.agent_queue_delete_selection()
                    && self.agent_queue_cursor < self.agent_queue_input.len()
                {
                    let next = next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                    self.agent_queue_input.drain(self.agent_queue_cursor..next);
                }
            }
            KeyCode::Char(c) if is_text_input_char(key, c) => {
                self.agent_queue_delete_selection();
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.insert(cursor, c);
                self.agent_queue_cursor = cursor + c.len_utf8();
            }
            _ => {
                if let Some(hint) = macos_option_meta_hint(key) {
                    self.status_msg = hint;
                }
            }
        }
        if self.agent_queue_selection_anchor == Some(self.agent_queue_cursor) {
            self.agent_queue_selection_anchor = None;
        }
    }
}
