//! Projects, recents, terminal commands, and worktrees on `App`.

#[allow(unused_imports)]
use super::*;

impl App {
    pub fn persist_projects(&self) {
        let path = self.projects_settings_path();
        if path.as_os_str().is_empty() {
            return;
        }
        ensure_settings_file(path);
        let val_json = if self.settings.projects.is_empty() {
            "[]".to_string()
        } else {
            let items: Vec<String> = self
                .settings
                .projects
                .iter()
                .map(|p| format!("    {}", escape_json_string(p)))
                .collect();
            format!("[\n{}\n  ]", items.join(",\n"))
        };
        if let Ok(raw) = fs::read_to_string(path)
            && let Some(updated) = upsert_json_value(&raw, "projects", &val_json)
        {
            let _ = fs::write(path, updated);
        }
    }

    pub fn persist_last_project(&self) {
        let path = self.projects_settings_path();
        if path.as_os_str().is_empty() {
            return;
        }
        ensure_settings_file(path);
        let val_json = match &self.settings.last_project {
            Some(p) => escape_json_string(p),
            None => "null".to_string(),
        };
        if let Ok(raw) = fs::read_to_string(path)
            && let Some(updated) = upsert_json_value(&raw, "last_project", &val_json)
        {
            let _ = fs::write(path, updated);
        }
    }

    pub fn build_project_entries(&self) -> Vec<ProjectEntry> {
        let current_root = resolve_repo_root();
        self.build_project_entries_for(&current_root)
    }

    pub fn build_project_entries_for(&self, current_root: &Path) -> Vec<ProjectEntry> {
        let last_proj = self
            .settings
            .last_project
            .as_deref()
            .map(expand_project_path)
            .filter(|lp| !paths_refer_to_same_dir(lp, current_root));

        let mut entries: Vec<ProjectEntry> = Vec::new();
        for raw in &self.settings.projects {
            let path = expand_project_path(raw);
            if entries
                .iter()
                .any(|e| paths_refer_to_same_dir(&e.path, &path))
            {
                continue;
            }
            let is_current = paths_refer_to_same_dir(&path, current_root);
            let is_last = last_proj
                .as_ref()
                .is_some_and(|lp| paths_refer_to_same_dir(&path, lp));
            let exists = path.is_dir();
            let modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
            let name = project_display_name(&path);
            entries.push(ProjectEntry {
                raw_path: raw.clone(),
                path,
                name,
                modified,
                is_current,
                is_last,
                exists,
            });
        }

        if let Some(ref lp) = last_proj
            && !entries.iter().any(|e| paths_refer_to_same_dir(&e.path, lp))
        {
            let raw_path = self.settings.last_project.clone().unwrap_or_default();
            let exists = lp.is_dir();
            let modified = fs::metadata(lp).and_then(|m| m.modified()).ok();
            let name = project_display_name(lp);
            entries.push(ProjectEntry {
                raw_path,
                path: lp.clone(),
                name,
                modified,
                is_current: false,
                is_last: true,
                exists,
            });
        }

        entries.sort_by(|a, b| {
            b.is_last
                .cmp(&a.is_last)
                .then_with(|| b.modified.cmp(&a.modified))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.path.cmp(&b.path))
        });
        entries
    }

    pub fn should_open_recents_on_startup(
        &self,
        current_root: &Path,
        has_explicit_startup_dir: bool,
    ) -> bool {
        if has_explicit_startup_dir || !self.settings.open_recents_on_startup {
            return false;
        }
        if self.settings.projects.is_empty() && self.settings.last_project.is_none() {
            return false;
        }
        let is_projects_parent = self.settings.projects.iter().any(|raw| {
            let path = expand_project_path(raw);
            is_strict_parent_dir(current_root, &path)
        });
        if is_projects_parent {
            return true;
        }
        let is_configured_project = self.settings.projects.iter().any(|raw| {
            let path = expand_project_path(raw);
            paths_refer_to_same_dir(&path, current_root)
        });
        let has_micro_ide_dir = current_root.join(".micro-ide").is_dir();

        !(is_configured_project || has_micro_ide_dir)
    }

    pub fn maybe_open_startup_recents_modal(
        &mut self,
        has_explicit_startup_dir: bool,
        override_mode: StartupRecentsOverride,
    ) -> bool {
        let current_root = resolve_repo_root();
        self.maybe_open_startup_recents_modal_for(
            &current_root,
            has_explicit_startup_dir,
            override_mode,
        )
    }

    pub fn maybe_open_startup_recents_modal_for(
        &mut self,
        current_root: &Path,
        has_explicit_startup_dir: bool,
        override_mode: StartupRecentsOverride,
    ) -> bool {
        match override_mode {
            StartupRecentsOverride::ForceSkip => return false,
            StartupRecentsOverride::ForceOpen => {
                let entries = self.build_project_entries_for(current_root);
                self.project_modal = Some(ProjectModalState {
                    entries,
                    query: String::new(),
                    selected: 0,
                    mode: ProjectModalMode::List,
                    error: None,
                    status: None,
                    is_recents: true,
                });
                return true;
            }
            StartupRecentsOverride::Auto => {}
        }
        if !self.should_open_recents_on_startup(current_root, has_explicit_startup_dir) {
            return false;
        }
        let entries = self.build_project_entries_for(current_root);
        if entries.is_empty() {
            return false;
        }
        self.project_modal = Some(ProjectModalState {
            entries,
            query: String::new(),
            selected: 0,
            mode: ProjectModalMode::List,
            error: None,
            status: None,
            is_recents: true,
        });
        true
    }

    pub fn persist_current_folder_as_last_on_exit(&mut self) {
        let current_root = resolve_repo_root();
        self.persist_current_folder_as_last_on_exit_for(&current_root);
    }

    pub fn persist_current_folder_as_last_on_exit_for(&mut self, current_root: &Path) {
        if self.project_modal.is_some() {
            return;
        }
        let target = normalize_path(current_root);
        let unchanged = self
            .settings
            .last_project
            .as_deref()
            .is_some_and(|prev| paths_refer_to_same_dir(&expand_project_path(prev), &target));
        if unchanged {
            return;
        }
        self.settings.last_project = Some(target.to_string_lossy().to_string());
        self.persist_last_project();
    }

    pub fn open_project_modal(&mut self) {
        let entries = self.build_project_entries();
        self.project_modal = Some(ProjectModalState {
            entries,
            query: String::new(),
            selected: 0,
            mode: ProjectModalMode::List,
            error: None,
            status: None,
            is_recents: false,
        });
    }

    pub fn persist_terminal_commands(&self) {
        if self.settings_path.as_os_str().is_empty() {
            return;
        }
        let val_json = if self.settings.terminal_commands.is_empty() {
            "[]".to_string()
        } else {
            let items: Vec<String> = self
                .settings
                .terminal_commands
                .iter()
                .map(|c| {
                    format!(
                        "    {{ \"name\": {}, \"command\": {} }}",
                        escape_json_string(&c.name),
                        escape_json_string(&c.command)
                    )
                })
                .collect();
            format!("[\n{}\n  ]", items.join(",\n"))
        };
        self.persist_settings_value("terminal_commands", &val_json);
    }

    pub fn open_terminal_commands_modal(&mut self) {
        self.terminal_commands_modal = Some(TerminalCommandsModalState {
            query: String::new(),
            selected: 0,
            mode: TerminalCommandsModalMode::List,
            error: None,
            status: None,
        });
    }

    pub fn selected_terminal_command_index(&self) -> Option<usize> {
        let modal = self.terminal_commands_modal.as_ref()?;
        let filtered = filtered_terminal_commands(&self.settings.terminal_commands, &modal.query);
        filtered
            .get(modal.selected.min(filtered.len().saturating_sub(1)))
            .map(|(idx, _)| *idx)
    }

    pub fn run_selected_terminal_command(&mut self) {
        let Some(idx) = self.selected_terminal_command_index() else {
            return;
        };
        if let Some(cmd) = self.settings.terminal_commands.get(idx).cloned() {
            self.terminal_commands_modal = None;
            self.focus_local_term();
            self.terminal_pending_command = Some(cmd.command);
        }
    }

    pub fn start_add_terminal_command(&mut self) {
        if self.settings.terminal_commands.len() >= 10 {
            if let Some(ref mut modal) = self.terminal_commands_modal {
                modal.error = Some("Maximum 10 favorite commands reached".to_string());
                modal.status = None;
            }
            return;
        }
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.mode = TerminalCommandsModalMode::Form {
                editing_index: None,
                command: String::new(),
                command_cursor: 0,
                alias: String::new(),
                alias_cursor: 0,
                focus_alias: false,
            };
            modal.error = None;
            modal.status = None;
        }
    }

    pub fn start_edit_selected_terminal_command(&mut self) {
        let Some(idx) = self.selected_terminal_command_index() else {
            return;
        };
        let Some(existing) = self.settings.terminal_commands.get(idx).cloned() else {
            return;
        };
        let alias = if existing.name == existing.command {
            String::new()
        } else {
            existing.name
        };
        let command_cursor = existing.command.len();
        let alias_cursor = alias.len();
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.mode = TerminalCommandsModalMode::Form {
                editing_index: Some(idx),
                command: existing.command,
                command_cursor,
                alias,
                alias_cursor,
                focus_alias: false,
            };
            modal.error = None;
            modal.status = None;
        }
    }

    pub fn request_delete_selected_terminal_command(&mut self) {
        let Some(idx) = self.selected_terminal_command_index() else {
            return;
        };
        let entry = self.settings.terminal_commands[idx].clone();
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.mode = TerminalCommandsModalMode::ConfirmDelete {
                index: idx,
                name: entry.name,
                command: entry.command,
            };
            modal.error = None;
            modal.status = None;
        }
    }

    pub fn execute_delete_terminal_command(&mut self, idx: usize) {
        if idx >= self.settings.terminal_commands.len() {
            if let Some(ref mut modal) = self.terminal_commands_modal {
                modal.mode = TerminalCommandsModalMode::List;
                modal.error = None;
            }
            return;
        }
        let removed = self.settings.terminal_commands.remove(idx);
        self.persist_terminal_commands();
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.mode = TerminalCommandsModalMode::List;
            let filtered_len =
                filtered_terminal_commands(&self.settings.terminal_commands, &modal.query).len();
            if filtered_len == 0 {
                modal.selected = 0;
            } else {
                modal.selected = modal.selected.min(filtered_len - 1);
            }
            modal.error = None;
            modal.status = Some(format!("Removed \"{}\"", removed.name));
        }
    }

    pub fn move_selected_terminal_command(&mut self, up: bool) {
        let Some(ref modal) = self.terminal_commands_modal else {
            return;
        };
        let indices: Vec<usize> =
            filtered_terminal_commands(&self.settings.terminal_commands, &modal.query)
                .into_iter()
                .map(|(idx, _)| idx)
                .collect();
        if indices.len() < 2 {
            return;
        }
        let pos = modal.selected.min(indices.len() - 1);
        let target_pos = if up {
            let Some(prev) = pos.checked_sub(1) else {
                return;
            };
            prev
        } else if pos + 1 < indices.len() {
            pos + 1
        } else {
            return;
        };
        self.settings
            .terminal_commands
            .swap(indices[pos], indices[target_pos]);
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.selected = target_pos;
            modal.error = None;
            modal.status = None;
        }
        self.persist_terminal_commands();
    }

    pub fn submit_terminal_command_form(&mut self) {
        let Some(ref mut modal) = self.terminal_commands_modal else {
            return;
        };
        let TerminalCommandsModalMode::Form {
            editing_index,
            ref command,
            ref alias,
            ..
        } = modal.mode
        else {
            return;
        };
        let trimmed_cmd = command.trim().to_string();
        if trimmed_cmd.is_empty() {
            modal.error = Some("Command cannot be empty".to_string());
            modal.status = None;
            return;
        }
        let trimmed_alias = alias.trim().to_string();
        let final_name = if trimmed_alias.is_empty() {
            trimmed_cmd.clone()
        } else {
            trimmed_alias
        };
        let status_msg = if let Some(idx) = editing_index {
            if let Some(entry) = self.settings.terminal_commands.get_mut(idx) {
                entry.name = final_name.clone();
                entry.command = trimmed_cmd;
            }
            format!("Updated \"{final_name}\"")
        } else {
            if self.settings.terminal_commands.len() >= 10 {
                modal.error = Some("Maximum 10 favorite commands reached".to_string());
                modal.status = None;
                return;
            }
            self.settings.terminal_commands.push(TerminalCommand {
                name: final_name.clone(),
                command: trimmed_cmd,
            });
            format!("Added \"{final_name}\"")
        };
        modal.mode = TerminalCommandsModalMode::List;
        modal.error = None;
        modal.status = Some(status_msg);
        let filtered_len =
            filtered_terminal_commands(&self.settings.terminal_commands, &modal.query).len();
        if editing_index.is_none() && filtered_len > 0 {
            modal.selected = filtered_len - 1;
        } else if filtered_len > 0 {
            modal.selected = modal.selected.min(filtered_len - 1);
        } else {
            modal.selected = 0;
        }
        self.persist_terminal_commands();
    }

    pub fn current_project_root(&self) -> PathBuf {
        self.local_term_cwd
            .as_deref()
            .map(resolve_repo_root_from)
            .unwrap_or_else(resolve_repo_root)
    }

    pub fn is_path_in_projects(&self, path: &Path) -> bool {
        self.settings
            .projects
            .iter()
            .any(|p| paths_refer_to_same_dir(&expand_project_path(p), path))
    }

    pub fn add_project_hint_msg(&self, root: &Path) -> Option<String> {
        if self.is_path_in_projects(root) {
            return None;
        }
        let key = self.settings.shortcuts.add_project.primary_display();
        if key.is_empty() {
            return None;
        }
        Some(format!("Not in projects · {key} to add for future visits"))
    }

    pub fn maybe_hint_add_current_project(&mut self) -> bool {
        let current_root = self.current_project_root();
        self.maybe_hint_add_project_for(&current_root)
    }

    pub fn maybe_hint_add_project_for(&mut self, root: &Path) -> bool {
        if !self.status_msg.is_empty() && self.status_msg != "Ready" {
            return false;
        }
        let Some(msg) = self.add_project_hint_msg(root) else {
            return false;
        };
        self.status_hint = Some((StatusHintAction::AddProject, msg.clone()));
        self.status_msg = msg;
        true
    }

    pub fn close_project_modal(&mut self) {
        let was_recents = self.project_modal.as_ref().is_some_and(|m| m.is_recents);
        self.project_modal = None;
        if was_recents {
            self.maybe_hint_add_current_project();
        }
    }

    pub fn add_current_project(&mut self) {
        let current_root = self.current_project_root();
        let already_exists = self.is_path_in_projects(&current_root);

        if already_exists {
            if let Some(ref mut modal) = self.project_modal {
                modal.status = Some("Current path is already in projects".into());
                modal.error = None;
            } else {
                self.status_msg = "Current path is already in projects".into();
            }
            return;
        }

        let current_str = current_root.to_string_lossy().to_string();
        self.settings.projects.push(current_str);
        self.persist_projects();

        let new_entries = self.build_project_entries();
        if let Some(ref mut modal) = self.project_modal {
            modal.entries = new_entries;
            modal.error = None;
            modal.status = Some(format!("Added {}", current_root.display()));
            let filtered = filtered_project_entries(modal);
            if let Some(pos) = filtered
                .iter()
                .position(|e| paths_refer_to_same_dir(&e.path, &current_root))
            {
                modal.selected = pos;
            } else {
                modal.selected = 0;
            }
        } else {
            self.status_msg = format!("Added project {}", current_root.display());
        }
    }

    pub fn request_delete_selected_project(&mut self) {
        let selected_entry = self.project_modal.as_ref().and_then(|m| {
            let filtered = filtered_project_entries(m);
            filtered
                .get(m.selected.min(filtered.len().saturating_sub(1)))
                .cloned()
                .cloned()
        });
        let Some(entry) = selected_entry else {
            return;
        };
        if let Some(ref mut modal) = self.project_modal {
            modal.mode = ProjectModalMode::ConfirmDelete { entry };
            modal.error = None;
            modal.status = None;
        }
    }

    pub fn execute_delete_project(&mut self, entry: ProjectEntry) {
        let before_len = self.settings.projects.len();
        self.settings
            .projects
            .retain(|p| !paths_refer_to_same_dir(&expand_project_path(p), &entry.path));
        let removed_from_projects = self.settings.projects.len() != before_len;
        if removed_from_projects {
            self.persist_projects();
        }

        if entry.is_last && !removed_from_projects {
            self.settings.last_project = None;
            self.persist_last_project();
        }

        let new_entries = self.build_project_entries();
        if let Some(ref mut modal) = self.project_modal {
            modal.mode = ProjectModalMode::List;
            modal.entries = new_entries;
            let filtered_len = filtered_project_entries(modal).len();
            if filtered_len == 0 {
                modal.selected = 0;
            } else {
                modal.selected = modal.selected.min(filtered_len - 1);
            }
            modal.error = None;
            modal.status = Some(format!("Removed {}", entry.path.display()));
        }
    }

    pub fn request_switch_project(&mut self, target_path: PathBuf) {
        if !target_path.is_dir() {
            if let Some(ref mut modal) = self.project_modal {
                modal.error = Some(format!(
                    "Directory does not exist: {}",
                    target_path.display()
                ));
                modal.status = None;
            } else {
                self.status_msg = format!("Directory does not exist: {}", target_path.display());
            }
            return;
        }
        let current_root = resolve_repo_root();
        let norm_target = normalize_path(&target_path);
        if paths_refer_to_same_dir(&current_root, &norm_target) {
            self.project_modal = None;
            self.status_msg = "Already in this project".into();
            return;
        }
        if self.has_unsaved_editor_changes() {
            if let Some(ref mut modal) = self.project_modal {
                modal.mode = ProjectModalMode::ConfirmUnsavedSwitch { target_path };
                modal.error = None;
                modal.status = None;
            }
            return;
        }
        self.switch_to_project(&target_path);
    }

    pub fn save_editor_and_switch_project(&mut self, target_path: &Path) {
        if let Some(path) = self.editing_file.clone() {
            if let Err(err) = fs::write(&path, &self.editor_buf) {
                if let Some(ref mut modal) = self.project_modal {
                    modal.error = Some(format!("Failed to save {path}: {err}"));
                } else {
                    self.status_msg = format!("Failed to save {path}: {err}");
                }
                return;
            }
            self.editor_orig_buf = self.editor_buf.clone();
            if self.is_settings_file_path(Path::new(&path)) {
                self.reload_settings();
            }
        }
        self.switch_to_project(target_path);
    }

    pub fn switch_to_project(&mut self, target_path: &Path) {
        let old_root = resolve_repo_root();
        if let Err(err) = std::env::set_current_dir(target_path) {
            if let Some(ref mut modal) = self.project_modal {
                modal.error = Some(format!(
                    "Failed to switch to {}: {err}",
                    target_path.display()
                ));
            } else {
                self.status_msg = format!("Failed to switch project: {err}");
            }
            return;
        }
        if !paths_refer_to_same_dir(&old_root, target_path) {
            self.settings.last_project = Some(old_root.to_string_lossy().to_string());
            self.persist_last_project();
        }
        self.editing_file = None;
        self.editor_buf.clear();
        self.editor_orig_buf.clear();
        self.editor_prompt = EditorPrompt::None;
        self.editor_prompt_input.clear();
        self.selected_file = 0;
        self.selected_history = 0;
        self.diff_scroll = 0;
        self.diff_h_scroll = 0;
        self.history_limit = 25;
        self.project_modal = None;
        self.pending_worktree_cd = Some(target_path.to_path_buf());
        let new_root = resolve_repo_root();
        let switched_msg = if self.add_project_hint_msg(&new_root).is_some() {
            let key = self.settings.shortcuts.add_project.primary_display();
            let msg = format!(
                "Switched project to {} · {key} to add to projects",
                target_path.display()
            );
            self.status_hint = Some((StatusHintAction::AddProject, msg.clone()));
            msg
        } else {
            format!("Switched project to {}", target_path.display())
        };
        self.pending_worktree_refresh = Some(switched_msg);
        self.switch_agent_queue_project(&new_root);
        self.status_msg = format!("Switching project to {}...", target_path.display());
        self.switch_settings_project(&new_root);
    }

    pub fn sync_terminal_cwd(&mut self, new_cwd: PathBuf) -> bool {
        let term_changed = self
            .local_term_cwd
            .as_ref()
            .is_none_or(|prev| !paths_refer_to_same_dir(prev, &new_cwd));
        self.local_term_cwd = Some(new_cwd.clone());
        if !term_changed {
            return false;
        }

        let old_root = resolve_repo_root();
        let new_root = resolve_repo_root_from(&new_cwd);
        if paths_refer_to_same_dir(&old_root, &new_root) {
            return false;
        }

        if std::env::set_current_dir(&new_root).is_err() {
            return false;
        }
        if !paths_refer_to_same_dir(&old_root, &new_root) {
            self.settings.last_project = Some(old_root.to_string_lossy().to_string());
            self.persist_last_project();
        }

        let has_unsaved = self.has_unsaved_editor_changes();
        let is_editing_settings = self
            .editing_file
            .as_deref()
            .is_some_and(|p| self.is_settings_file_path(Path::new(p)));
        if let Some(ref mut path) = self.editing_file {
            if has_unsaved {
                let p = Path::new(path.as_str());
                if p.is_relative() {
                    *path = old_root.join(p).to_string_lossy().to_string();
                }
            } else if !is_editing_settings {
                self.editing_file = None;
                self.editor_buf.clear();
                self.editor_orig_buf.clear();
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
            }
        }

        self.selected_file = 0;
        self.selected_history = 0;
        self.diff_scroll = 0;
        self.diff_h_scroll = 0;
        self.history_limit = 25;
        self.switch_agent_queue_project(&new_root);
        self.status_msg = format!("Switching to {}...", new_root.display());
        self.switch_settings_project(&new_root);
        self.start_git_refresh_async(true, Some(format!("Switched to {}", new_root.display())));
        if self.project_modal.is_some() {
            let new_entries = self.build_project_entries();
            if let Some(ref mut modal) = self.project_modal {
                modal.entries = new_entries;
            }
        }
        true
    }

    pub fn open_branch_diff_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.branch_diff_modal = Some(BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                "HEAD",
                "main",
                self.settings.diff_wrap,
                "Not a Git repository",
            ));
            return;
        };
        self.open_branch_diff_modal_for_repo(&repo);
    }

    pub fn open_branch_diff_modal_for_repo(&mut self, repo: &Repository) {
        let default_target = resolve_default_base_branch(repo)
            .map(|(name, _)| name)
            .or_else(|| list_git_branches_for_diff(repo).into_iter().next())
            .unwrap_or_else(|| "HEAD".to_string());
        let mut modal = build_branch_diff_modal_state(repo, &default_target, &self.settings);
        if modal.error.is_none() && modal.files.is_empty() {
            self.status_msg = format!("No changes vs {}", modal.target_branch);
            return;
        }
        modal.diff_wrap = self.diff_wrap;
        self.clear_panel_selection();
        self.branch_diff_modal = Some(modal);
    }

    pub fn open_commit_diff_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_diff_modal_for_repo(&repo);
    }

    pub fn open_commit_diff_modal_for_repo(&mut self, repo: &Repository) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let hash = entry.hash.clone();
        let mut modal = build_commit_parent_diff_modal_state(repo, &hash, &self.settings);
        if modal.error.is_none() && modal.files.is_empty() {
            self.status_msg = format!("No changes in commit {:.7}", hash);
            return;
        }
        modal.diff_wrap = self.diff_wrap;
        self.clear_panel_selection();
        self.branch_diff_modal = Some(modal);
    }

    pub fn open_commit_working_tree_diff_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_working_tree_diff_modal_for_repo(&repo);
    }

    pub fn open_commit_working_tree_diff_modal_for_repo(&mut self, repo: &Repository) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let hash = entry.hash.clone();
        let mut modal = build_commit_working_tree_diff_modal_state(repo, &hash, &self.settings);
        if modal.error.is_none() && modal.files.is_empty() {
            self.status_msg = format!("No changes vs working tree (from {:.7})", hash);
            return;
        }
        modal.diff_wrap = self.diff_wrap;
        self.clear_panel_selection();
        self.branch_diff_modal = Some(modal);
    }

    pub fn refresh_branch_diff_modal(&mut self) {
        let Some((source, target_branch)) = self
            .branch_diff_modal
            .as_ref()
            .map(|m| (m.source.clone(), m.target_branch.clone()))
        else {
            return;
        };
        self.rebuild_branch_diff_modal(source, target_branch);
    }

    pub fn set_branch_diff_target(&mut self, target_branch: String) {
        self.rebuild_branch_diff_modal(DiffPreviewSource::BranchVsTarget, target_branch);
    }

    pub fn rebuild_branch_diff_modal(&mut self, source: DiffPreviewSource, target_branch: String) {
        let prev_wrap = self
            .branch_diff_modal
            .as_ref()
            .map(|m| m.diff_wrap)
            .unwrap_or(self.settings.diff_wrap);
        let prev_selected_path = self
            .branch_diff_modal
            .as_ref()
            .and_then(|m| m.selected_entry().map(|e| e.path.clone()));
        let Ok(repo) = Repository::open(".") else {
            if let Some(ref mut modal) = self.branch_diff_modal {
                modal.error = Some("Not a Git repository".to_string());
                modal.mode = BranchDiffModalMode::View;
            }
            return;
        };
        let mut next = match source {
            DiffPreviewSource::BranchVsTarget => {
                build_branch_diff_modal_state(&repo, &target_branch, &self.settings)
            }
            DiffPreviewSource::CommitVsParent { hash } => {
                build_commit_parent_diff_modal_state(&repo, &hash, &self.settings)
            }
            DiffPreviewSource::CommitVsWorkingTree { hash } => {
                build_commit_working_tree_diff_modal_state(&repo, &hash, &self.settings)
            }
        };
        next.diff_wrap = prev_wrap;
        if let Some(prev_path) = prev_selected_path
            && let Some(idx) = next.files.iter().position(|f| f.path == prev_path)
        {
            next.selected_file = idx;
        }
        self.clear_panel_selection();
        self.branch_diff_modal = Some(next);
    }

    pub fn open_branch_diff_target_picker(&mut self) {
        self.clear_panel_selection();
        let branches = Repository::open(".")
            .map(|repo| list_git_branches_for_diff(&repo))
            .unwrap_or_default();
        if let Some(ref mut modal) = self.branch_diff_modal {
            let selected = branches
                .iter()
                .position(|b| b == &modal.target_branch)
                .unwrap_or(0);
            modal.mode = BranchDiffModalMode::SelectTarget {
                query: String::new(),
                branches,
                selected,
            };
            modal.error = None;
        }
    }

    pub fn open_worktree_modal(&mut self) {
        self.worktree_modal = Some(WorktreeModalState {
            entries: Vec::new(),
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });
        self.start_worktree_list_load();
    }

    pub fn refresh_worktree_modal(&mut self) {
        if self.worktree_modal.is_none() {
            return;
        }
        self.start_worktree_list_load();
    }

    pub fn start_worktree_list_load(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_worktree_list = Some(rx);
        std::thread::spawn(move || match list_git_worktrees_fast() {
            Ok(entries) => {
                let dirty_targets: Vec<PathBuf> = entries
                    .iter()
                    .filter(|e| e.path.exists() && e.branch != "(bare)")
                    .map(|e| e.path.clone())
                    .collect();
                if tx.send(WorktreeListUpdate::Entries(Ok(entries))).is_err() {
                    return;
                }
                if !dirty_targets.is_empty() {
                    let flags: Vec<(PathBuf, bool)> = std::thread::scope(|s| {
                        let handles: Vec<_> = dirty_targets
                            .iter()
                            .map(|p| s.spawn(move || (p.clone(), is_worktree_dirty(p))))
                            .collect();
                        handles.into_iter().filter_map(|h| h.join().ok()).collect()
                    });
                    let _ = tx.send(WorktreeListUpdate::DirtyFlags(flags));
                }
            }
            Err(err) => {
                let _ = tx.send(WorktreeListUpdate::Entries(Err(err)));
            }
        });
    }

    pub fn apply_worktree_list_update(&mut self, update: WorktreeListUpdate) -> bool {
        let Some(ref mut modal) = self.worktree_modal else {
            return false;
        };
        match update {
            WorktreeListUpdate::Entries(Ok(entries)) => {
                if entries.len() <= 1 {
                    let was_initial = modal.entries.is_empty();
                    self.worktree_modal = None;
                    if was_initial {
                        self.status_msg = "No additional worktrees found".into();
                    }
                    return false;
                }
                let prev_path = modal.entries.get(modal.selected).map(|e| e.path.clone());
                modal.entries = entries;
                if let Some(prev) = prev_path {
                    modal.selected = modal
                        .entries
                        .iter()
                        .position(|e| e.path == prev)
                        .unwrap_or_else(|| modal.selected.min(modal.entries.len() - 1));
                } else {
                    modal.selected = modal.entries.iter().position(|e| e.is_current).unwrap_or(0);
                }
                modal.error = None;
                true
            }
            WorktreeListUpdate::Entries(Err(err)) => {
                if modal.entries.is_empty() {
                    self.worktree_modal = None;
                    self.status_msg = format!("Worktrees error: {err}");
                } else {
                    modal.error = Some(err);
                }
                false
            }
            WorktreeListUpdate::DirtyFlags(flags) => {
                for (path, dirty) in flags {
                    if let Some(entry) = modal.entries.iter_mut().find(|e| e.path == path) {
                        entry.is_dirty = dirty;
                    }
                    if let WorktreeModalMode::ConfirmDelete { ref mut target, .. } = modal.mode
                        && target.path == path
                    {
                        target.is_dirty = dirty;
                    }
                }
                true
            }
        }
    }

    pub fn poll_pending_worktree_list(&mut self) -> bool {
        let Some(rx) = self.pending_worktree_list.take() else {
            return false;
        };
        if self.worktree_modal.is_none() {
            return false;
        }
        let mut changed = false;
        let mut keep_rx = true;
        loop {
            match rx.try_recv() {
                Ok(update) => {
                    changed = true;
                    if !self.apply_worktree_list_update(update) {
                        keep_rx = false;
                        break;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    keep_rx = false;
                    break;
                }
            }
        }
        if keep_rx {
            self.pending_worktree_list = Some(rx);
        }
        changed
    }

    pub fn has_unsaved_editor_changes(&self) -> bool {
        self.editing_file.is_some() && self.editor_buf != self.editor_orig_buf
    }

    pub fn request_switch_worktree(&mut self, target_path: PathBuf) {
        let current_root = resolve_repo_root();
        let norm_target = normalize_path(&target_path);
        if paths_refer_to_same_dir(&current_root, &norm_target) {
            self.worktree_modal = None;
            self.status_msg = "Already on this worktree".into();
            return;
        }
        if self.has_unsaved_editor_changes() {
            if let Some(ref mut modal) = self.worktree_modal {
                modal.mode = WorktreeModalMode::ConfirmUnsavedSwitch { target_path };
                modal.error = None;
            }
            return;
        }
        self.switch_to_worktree(&target_path);
    }

    pub fn save_editor_and_switch_worktree(&mut self, target_path: &Path) {
        if let Some(path) = self.editing_file.clone() {
            if let Err(err) = fs::write(&path, &self.editor_buf) {
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.error = Some(format!("Failed to save {path}: {err}"));
                } else {
                    self.status_msg = format!("Failed to save {path}: {err}");
                }
                return;
            }
            self.editor_orig_buf = self.editor_buf.clone();
            if self.is_settings_file_path(Path::new(&path)) {
                self.reload_settings();
            }
        }
        self.switch_to_worktree(target_path);
    }

    pub fn switch_to_worktree(&mut self, target_path: &Path) {
        let old_root = resolve_repo_root();
        if let Err(err) = std::env::set_current_dir(target_path) {
            if let Some(ref mut modal) = self.worktree_modal {
                modal.error = Some(format!(
                    "Failed to switch to {}: {err}",
                    target_path.display()
                ));
            } else {
                self.status_msg = format!("Failed to switch worktree: {err}");
            }
            return;
        }
        if !paths_refer_to_same_dir(&old_root, target_path) {
            self.settings.last_project = Some(old_root.to_string_lossy().to_string());
            self.persist_last_project();
        }
        self.editing_file = None;
        self.editor_buf.clear();
        self.editor_orig_buf.clear();
        self.editor_prompt = EditorPrompt::None;
        self.editor_prompt_input.clear();
        self.selected_file = 0;
        self.selected_history = 0;
        self.diff_scroll = 0;
        self.diff_h_scroll = 0;
        self.history_limit = 25;
        self.worktree_modal = None;
        self.pending_worktree_cd = Some(target_path.to_path_buf());
        self.pending_worktree_refresh =
            Some(format!("Switched worktree to {}", target_path.display()));
        let new_root = resolve_repo_root();
        self.switch_agent_queue_project(&new_root);
        self.status_msg = format!("Switching worktree to {}...", target_path.display());
        self.switch_settings_project(&new_root);
    }

    pub fn request_delete_worktree(&mut self, entry: WorktreeEntry) {
        let Some(ref mut modal) = self.worktree_modal else {
            return;
        };
        if entry.is_main {
            modal.error = Some("Cannot remove the main worktree".into());
            return;
        }
        if entry.is_current {
            modal.error =
                Some("Cannot remove the active worktree (switch to another first)".into());
            return;
        }
        modal.error = None;
        modal.mode = WorktreeModalMode::ConfirmDelete {
            target: entry,
            force: false,
            delete_branch: false,
        };
    }

    pub fn execute_delete_worktree(
        &mut self,
        target: WorktreeEntry,
        force: bool,
        delete_branch: bool,
    ) {
        if self.pending_worktree_delete.is_some() {
            self.status_msg = "Worktree removal already in progress...".into();
            return;
        }
        self.worktree_modal = None;
        self.status_msg = format!("Removing worktree {}...", target.branch);
        let branch_to_delete = if delete_branch {
            target.branch_ref.clone()
        } else {
            None
        };
        let path = target.path;
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_worktree_delete = Some(rx);
        std::thread::spawn(move || {
            let outcome = remove_git_worktree(&path, force, branch_to_delete.as_deref());
            let _ = tx.send(outcome);
        });
    }

    pub fn apply_worktree_delete_outcome(&mut self, outcome: WorktreeDeleteOutcome) {
        match outcome {
            WorktreeDeleteOutcome::Removed { note } => {
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.mode = WorktreeModalMode::List;
                    modal.error = None;
                }
                self.refresh_worktree_modal();
                self.start_git_refresh_async(true, None);
                self.status_msg = note;
            }
            WorktreeDeleteOutcome::RemovedBranchFailed { message } => {
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.mode = WorktreeModalMode::List;
                    modal.error = None;
                }
                self.refresh_worktree_modal();
                self.start_git_refresh_async(true, None);
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.error = Some(message.clone());
                }
                self.status_msg = message;
            }
            WorktreeDeleteOutcome::Failed { error } => {
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.error = Some(error.clone());
                }
                self.status_msg = error;
            }
        }
    }

    pub fn poll_pending_worktree_delete(&mut self) -> bool {
        let Some(rx) = self.pending_worktree_delete.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(outcome) => {
                self.apply_worktree_delete_outcome(outcome);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_worktree_delete = Some(rx);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.apply_worktree_delete_outcome(WorktreeDeleteOutcome::Failed {
                    error: "Worktree removal aborted".into(),
                });
                true
            }
        }
    }
}
