//! Core presentation-agnostic application state and business logic (`App`).

use git2::{IndexAddOption, Repository};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[cfg(any(target_os = "macos", test))]
use crate::domain::input::option_as_meta_panel_hint;
use crate::domain::{
    cli::StartupRecentsOverride,
    diff::{
        BranchDiffModalState, DiffLoadSnapshot, GitRefreshSnapshot, HISTORY_PAGE_SIZE,
        build_branch_diff_modal_state, build_commit_parent_diff_modal_state,
        build_commit_working_tree_diff_modal_state, get_git_diff, max_horizontal_scroll_styled,
        wrapped_lines_row_count,
    },
    editor::{
        EditorPrompt, PageDir, clamp_char_boundary, ensure_editor_cursor_visible, find_next_match,
        line_col_from_offset, max_vertical_scroll, next_char_boundary, next_word_boundary,
        normalize_newlines, normalized_selection_range, offset_from_line_col, page_index,
        prev_char_boundary, prev_word_boundary, sanitize_single_line_paste, single_line_insert_str,
    },
    git::{
        CommitLocation, DiffPreviewSource, DiffStats, FileEntry, HistoryEntry, HistoryResetMode,
        HistoryResetTarget, ParentDiffStats, RevertTarget, WorktreeDeleteOutcome, WorktreeEntry,
        WorktreeListUpdate, create_tag_in_repo, find_last_annotated_tag, format_git_spawn_error,
        format_history_status, get_commit_web_url, get_git_diff_stats, get_git_history,
        get_modified_files, get_parent_diff_stats, get_repo_web_url, is_git_cli_available,
        is_strict_parent_dir, is_worktree_dirty, list_git_branches_for_diff,
        list_git_worktrees_fast, paths_refer_to_same_dir, push_git_args, read_git_blob_text,
        remove_git_worktree, reset_to_commit, resolve_commit_web_url, resolve_default_base_branch,
        resolve_git_remote, resolve_repo_web_url, revert_all, revert_file,
    },
    input::{
        KeyCode, KeyEvent, KeyModifiers, handle_single_line_input_key, is_text_input_char,
        macos_option_meta_hint, page_nav_direction,
    },
    markdown::{MarkdownPreviewModalState, collect_markdown_files_in_dir, is_markdown_path},
    modals::{
        AgentQueueDeleteTarget, BranchDiffFocus, BranchDiffModalMode, CommitDetailModalState,
        Focus, GitTagResult, HistoryLoadSnapshot, MarkdownPreviewFocus, MarkdownPreviewPrompt,
        MarkdownPreviewSource, PendingAgentQueueSend, ProjectEntry, ProjectModalMode,
        ProjectModalState, StatusHintAction, TagModalField, TagModalState,
        TerminalCommandsModalMode, TerminalCommandsModalState, WorktreeModalMode,
        WorktreeModalState, filtered_project_entries, filtered_terminal_commands,
    },
    os::{
        build_external_terminal_spec, build_new_instance_spec, build_open_file_spec,
        build_open_folder_spec, copy_to_clipboard, default_file_manager_name, expand_project_path,
        normalize_path, open_url, project_display_name, read_from_clipboard, resolve_repo_root,
        resolve_repo_root_from, spawn_open_folder,
    },
    palette::{PALETTE_ITEMS, PaletteAction, PaletteContext, PaletteEntry, PaletteItem},
    selection::{COPY_FLASH_DURATION, PanelSelection, copy_panel_selection_status},
    settings::{
        AgentPanelPosition, AgentQueueEditMode, Settings, SettingsValidationError, TerminalCommand,
        TerminalMaximized, absolutize_settings_path, check_agent_launchers_available,
        ensure_local_settings_file, ensure_settings_file, escape_json_string,
        format_agent_queue_json, global_settings_file_path, load_agent_queue_from_file,
        load_settings_with_global_projects, project_agent_queue_path, project_settings_path,
        settings_file_path, upsert_json_value,
    },
    ssh::{RemoteTermState, SshHostEntry, load_ssh_config_hosts},
    style::{ListSelection, StyledLine, ViewportRect},
};

pub struct App {
    pub in_git_repo: bool,
    pub files: Vec<FileEntry>,
    pub files_diff_stats: DiffStats,
    pub parent_diff_stats: Option<ParentDiffStats>,
    pub selected_file: usize,
    pub files_list_state: ListSelection,
    pub diff_lines: Vec<StyledLine>,
    pub history: Vec<HistoryEntry>,
    pub selected_history: usize,
    pub history_list_state: ListSelection,
    pub history_limit: usize,
    pub history_has_more: bool,
    pub history_branch_only: bool,
    pub history_branch_commit_count: usize,
    pub focus: Focus,
    pub status_msg: String,
    pub status_hint: Option<(StatusHintAction, String)>,
    pub commit_popup: bool,
    pub commit_msg: String,
    pub commit_cursor: usize,
    pub commit_selection_anchor: Option<usize>,
    pub commit_and_push: bool,
    pub pending_commit_push: bool,
    pub confirm_revert: Option<RevertTarget>,
    pub confirm_push: Option<String>,
    pub push_force_with_lease: bool,
    pub confirm_history_reset: Option<HistoryResetTarget>,
    pub tag_modal: Option<TagModalState>,
    pub confirm_agent_queue_delete: Option<AgentQueueDeleteTarget>,
    pub pending_git_cmd: Option<(
        String,
        std::sync::mpsc::Receiver<Result<std::process::Output, std::io::Error>>,
    )>,
    pub pending_worktree_delete: Option<std::sync::mpsc::Receiver<WorktreeDeleteOutcome>>,
    pub pending_worktree_list: Option<std::sync::mpsc::Receiver<WorktreeListUpdate>>,
    pub pending_git_refresh: Option<std::sync::mpsc::Receiver<GitRefreshSnapshot>>,
    pub git_refresh_gen: u64,
    pub pending_history_load: Option<std::sync::mpsc::Receiver<HistoryLoadSnapshot>>,
    pub history_load_gen: u64,
    pub pending_diff_load: Option<std::sync::mpsc::Receiver<DiffLoadSnapshot>>,
    pub diff_load_gen: u64,
    pub pending_git_commit: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub pending_git_revert: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub pending_git_reset: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pub pending_git_tag: Option<std::sync::mpsc::Receiver<GitTagResult>>,
    pub worktree_modal: Option<WorktreeModalState>,
    pub project_modal: Option<ProjectModalState>,
    pub terminal_commands_modal: Option<TerminalCommandsModalState>,
    pub branch_diff_modal: Option<BranchDiffModalState>,
    pub commit_detail_modal: Option<CommitDetailModalState>,
    pub markdown_preview_modal: Option<MarkdownPreviewModalState>,
    pub pending_worktree_cd: Option<PathBuf>,
    pub pending_worktree_refresh: Option<String>,
    pub editing_file: Option<String>,
    pub editor_buf: String,
    pub editor_orig_buf: String,
    pub editor_validation_errors: Vec<SettingsValidationError>,
    pub editor_cursor: usize,
    pub editor_selection_anchor: Option<usize>,
    pub editor_undo_stack: Vec<(String, usize)>,
    pub editor_redo_stack: Vec<(String, usize)>,
    pub editor_scroll: (u16, u16),
    pub editor_prompt: EditorPrompt,
    pub editor_prompt_input: String,
    pub editor_prompt_cursor: usize,
    pub editor_search_query: String,
    pub editor_cursor_blink: std::time::Instant,
    pub diff_scroll: u16,
    pub diff_h_scroll: u16,
    pub diff_wrap: bool,
    pub diff_viewport_height: u16,
    pub diff_viewport_width: u16,
    pub history_viewport_height: u16,
    pub agent_queue_viewport_height: u16,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub palette_last_by_context: std::collections::HashMap<PaletteContext, PaletteAction>,
    pub mouse_enabled: bool,
    pub panel_selection: Option<PanelSelection>,
    pub panel_copy_flash: Option<(PanelSelection, Instant)>,
    pub window_focused: bool,
    pub should_quit: bool,
    pub agent_panel_open: bool,
    pub agent_passthrough: bool,
    pub agent_selected_launcher: usize,
    pub agent_active_launcher: Option<usize>,
    pub agent_launcher_available: Vec<bool>,
    pub agent_launch_cwd: Option<PathBuf>,
    pub local_term_cwd: Option<PathBuf>,
    pub agent_pending_launch: Option<(usize, Option<bool>)>,
    pub agent_pending_launch_cwd: Option<PathBuf>,
    pub agent_pending_stop: bool,
    pub agent_error: Option<String>,
    pub agent_done_notify: bool,
    pub agent_done_at: Option<Instant>,
    pub agent_turn_pending: bool,
    pub agent_turn_started_at: Option<Instant>,
    pub agent_turn_last_output_at: Option<Instant>,
    pub agent_turn_output_updates: u64,
    pub agent_turn_last_seq: u64,
    pub agent_queue: Vec<String>,
    pub agent_queue_path: PathBuf,
    pub agent_queue_selected: usize,
    pub agent_queue_list_state: ListSelection,
    pub agent_queue_editing: Option<AgentQueueEditMode>,
    pub agent_queue_input: String,
    pub agent_queue_cursor: usize,
    pub agent_queue_selection_anchor: Option<usize>,
    pub agent_queue_pending_send: Option<PendingAgentQueueSend>,
    pub terminal_maximized: TerminalMaximized,
    pub remote_hosts: Vec<SshHostEntry>,
    pub remote_selected_host: usize,
    pub remote_custom_host: String,
    pub remote_custom_host_cursor: usize,
    pub remote_term_state: RemoteTermState,
    pub remote_pending_connect: Option<String>,
    pub remote_pending_local: bool,
    pub remote_pending_disconnect: bool,
    pub remote_error: Option<String>,
    pub terminal_pending_command: Option<String>,
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub global_settings_path: PathBuf,
}

impl App {
    pub fn initial_focus_for_terminal_maximized(maximized: TerminalMaximized) -> Focus {
        match maximized {
            TerminalMaximized::Remote => Focus::RemoteTerm,
            TerminalMaximized::None | TerminalMaximized::Local => Focus::Term,
        }
    }

    pub fn new() -> Self {
        let settings_path = absolutize_settings_path(settings_file_path());
        let global_settings_path = global_settings_file_path()
            .map(absolutize_settings_path)
            .unwrap_or_else(|| settings_path.clone());
        let (settings, mut init_status) =
            match load_settings_with_global_projects(&settings_path, &global_settings_path) {
                Ok((s, Some(warn))) => (s, warn),
                Ok((s, None)) => (s, "Ready".to_string()),
                Err(e) => (
                    Settings::default(),
                    format!("Settings error (using defaults): {e}"),
                ),
            };
        if init_status == "Ready" && !is_git_cli_available() {
            init_status = format!("Warning: {GIT_CLI_MISSING_MSG}");
        }
        let remote_hosts = load_ssh_config_hosts();
        let agent_queue_path = project_agent_queue_path(&resolve_repo_root());
        let agent_queue = load_agent_queue_from_file(&agent_queue_path);

        let agent_launcher_available = check_agent_launchers_available(&settings.agent_launchers);
        let mut app = Self {
            in_git_repo: false,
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
            focus: Self::initial_focus_for_terminal_maximized(settings.terminal_maximized),
            status_msg: init_status,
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
            mouse_enabled: settings.mouse_capture,
            panel_selection: None,
            panel_copy_flash: None,
            window_focused: true,
            should_quit: false,
            agent_panel_open: settings.agent_panel_open,
            agent_passthrough: false,
            agent_selected_launcher: 0,
            agent_active_launcher: None,
            agent_launcher_available,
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
            agent_queue,
            agent_queue_path,
            agent_queue_selected: 0,
            agent_queue_list_state: ListSelection::default(),
            agent_queue_editing: None,
            agent_queue_input: String::new(),
            agent_queue_cursor: 0,
            agent_queue_selection_anchor: None,
            agent_queue_pending_send: None,
            terminal_maximized: settings.terminal_maximized,
            remote_hosts,
            remote_selected_host: 0,
            remote_custom_host: String::new(),
            remote_custom_host_cursor: 0,
            remote_term_state: RemoteTermState::Selecting,
            remote_pending_connect: None,
            remote_pending_local: false,
            remote_pending_disconnect: false,
            remote_error: None,
            terminal_pending_command: None,
            settings,
            settings_path,
            global_settings_path,
        };
        app.refresh_git();
        app
    }

    pub fn apply_settings_for_root(
        &mut self,
        root: &Path,
        refresh_diff: bool,
        force_check_agents: bool,
    ) -> Result<Option<String>, String> {
        self.settings_path = project_settings_path(root);
        if self.global_settings_path.as_os_str().is_empty() {
            self.global_settings_path = global_settings_file_path()
                .map(absolutize_settings_path)
                .unwrap_or_else(|| self.settings_path.clone());
        }
        let (s, theme_warn) =
            load_settings_with_global_projects(&self.settings_path, &self.global_settings_path)?;
        self.agent_panel_open = s.agent_panel_open;
        if !self.agent_panel_open && matches!(self.focus, Focus::Agent | Focus::AgentQueue) {
            self.focus = Focus::Files;
        }
        self.terminal_maximized = s.terminal_maximized;
        if (self.focus == Focus::Term && self.terminal_maximized == TerminalMaximized::Remote)
            || (self.focus == Focus::RemoteTerm
                && self.terminal_maximized == TerminalMaximized::Local)
        {
            self.focus = Focus::Files;
        }
        if self.mouse_enabled != s.mouse_capture {
            self.mouse_enabled = s.mouse_capture;
        }
        if self.diff_wrap != s.diff_wrap {
            self.diff_wrap = s.diff_wrap;
            if self.diff_wrap {
                self.diff_h_scroll = 0;
            }
            self.clamp_diff_scroll();
        }
        let launchers_changed = self.settings.agent_launchers != s.agent_launchers;
        self.settings = s;
        if force_check_agents || launchers_changed {
            self.agent_launcher_available =
                check_agent_launchers_available(&self.settings.agent_launchers);
        }
        if refresh_diff {
            self.start_diff_load_async(false, false);
        }
        Ok(theme_warn)
    }

    pub fn reload_settings(&mut self) {
        let root = resolve_repo_root();
        match self.apply_settings_for_root(&root, true, true) {
            Ok(theme_warn) => {
                let shown_path = if self.settings_path.exists() {
                    &self.settings_path
                } else {
                    &self.global_settings_path
                };
                self.status_msg = match theme_warn {
                    Some(warn) => warn,
                    None => format!("Settings reloaded ({})", shown_path.display()),
                };
            }
            Err(e) => {
                self.status_msg = format!("Settings error: {e}");
            }
        }
    }

    pub fn switch_settings_project(&mut self, new_root: &Path) {
        if self.settings_path.as_os_str().is_empty()
            && self.global_settings_path.as_os_str().is_empty()
        {
            return;
        }
        match self.apply_settings_for_root(new_root, false, false) {
            Ok(_) => {
                self.maybe_queue_auto_launch_agent(Some(new_root.to_path_buf()), true);
            }
            Err(e) => {
                self.status_msg = format!("Settings error: {e}");
            }
        }
    }

    pub fn refresh_editor_validation(&mut self) {
        if let Some(ref path) = self.editing_file
            && self.is_settings_file_path(Path::new(path))
        {
            let is_local = !self.is_global_settings_file_path(Path::new(path));
            self.editor_validation_errors =
                Settings::validate_json_str_for_scope(&self.editor_buf, is_local);
        } else {
            self.editor_validation_errors.clear();
        }
    }

    pub fn open_editor(&mut self, path: String, content: String) {
        self.editor_buf = content.replace("\r\n", "\n");
        self.editor_orig_buf = self.editor_buf.clone();
        self.editor_cursor = 0;
        self.editor_selection_anchor = None;
        self.editor_undo_stack.clear();
        self.editor_redo_stack.clear();
        self.editor_scroll = (0, 0);
        self.editor_prompt = EditorPrompt::None;
        self.editor_prompt_input.clear();
        self.editor_cursor_blink = std::time::Instant::now();
        self.editing_file = Some(path);
        self.refresh_editor_validation();
    }

    pub fn editor_selection_range(&self) -> Option<(usize, usize)> {
        normalized_selection_range(
            &self.editor_buf,
            self.editor_selection_anchor,
            self.editor_cursor,
        )
    }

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

    pub fn handle_editor_key(&mut self, key: &KeyEvent, path: &str, editor_inner_area: ViewportRect) {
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

    pub fn request_launch_agent_with_resume(&mut self, index: usize, resume_override: Option<bool>) {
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
            self.status_msg.clear();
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

    pub fn contextual_palette_shortcut(&self, action: PaletteAction, fallback: &str) -> String {
        let local_shortcut_active = match action {
            PaletteAction::RevertSelectedFile | PaletteAction::RevertAllChanges => {
                self.focus == Focus::Files
            }
            PaletteAction::EditSelected
            | PaletteAction::PreviewMarkdown
            | PaletteAction::OpenSelectedInApp
            | PaletteAction::OpenFolder => {
                matches!(self.focus, Focus::Files | Focus::Diff)
            }
            PaletteAction::ToggleDiffWrap => self.focus == Focus::Diff,
            PaletteAction::CopyCommitHash
            | PaletteAction::OpenCommitInBrowser
            | PaletteAction::OpenRepoInBrowser
            | PaletteAction::ToggleHistoryBranchOnly
            | PaletteAction::CommitDiffPreview
            | PaletteAction::CommitCompareWorkingTree
            | PaletteAction::ViewCommitMessage
            | PaletteAction::SoftResetCommit
            | PaletteAction::HardResetCommit
            | PaletteAction::TagCommit => self.focus == Focus::History,
            PaletteAction::ReloadSshHosts => {
                self.focus == Focus::RemoteTerm
                    && self.remote_term_state == RemoteTermState::Selecting
            }
            PaletteAction::ToggleAgentPassthrough => self.focus == Focus::Agent,
            PaletteAction::LaunchSelectedAgent
            | PaletteAction::LaunchSelectedAgentNew
            | PaletteAction::LaunchSelectedAgentResume => {
                self.focus == Focus::Agent
                    && self.agent_active_launcher.is_none()
                    && !self.settings.agent_launchers.is_empty()
            }
            PaletteAction::AgentQueueAdd
            | PaletteAction::AgentQueueEdit
            | PaletteAction::AgentQueueInsert
            | PaletteAction::AgentQueueSend
            | PaletteAction::AgentQueueCopy
            | PaletteAction::AgentQueueRemove
            | PaletteAction::AgentQueueClear
            | PaletteAction::AgentQueueMoveUp
            | PaletteAction::AgentQueueMoveDown => self.focus == Focus::AgentQueue,
            _ => true,
        };
        if local_shortcut_active {
            self.settings.shortcuts.palette_shortcut(action, fallback)
        } else {
            String::new()
        }
    }

    pub fn current_palette_context(&self) -> PaletteContext {
        if let Some(ref modal) = self.worktree_modal {
            return match &modal.mode {
                WorktreeModalMode::List => PaletteContext::WorktreeList,
                WorktreeModalMode::ConfirmDelete { .. } => PaletteContext::WorktreeConfirmDelete,
                WorktreeModalMode::ConfirmUnsavedSwitch { .. } => {
                    PaletteContext::WorktreeConfirmUnsavedSwitch
                }
            };
        }
        if let Some(ref modal) = self.terminal_commands_modal {
            return match &modal.mode {
                TerminalCommandsModalMode::List => PaletteContext::TerminalCommandsList,
                TerminalCommandsModalMode::Form { .. } => PaletteContext::TerminalCommandsForm,
                TerminalCommandsModalMode::ConfirmDelete { .. } => {
                    PaletteContext::TerminalCommandsConfirmDelete
                }
            };
        }
        if self.markdown_preview_modal.is_some() {
            return PaletteContext::MarkdownPreview;
        }
        if let Some(ref modal) = self.branch_diff_modal {
            return match &modal.mode {
                BranchDiffModalMode::View => PaletteContext::BranchDiffView,
                BranchDiffModalMode::SelectTarget { .. } => PaletteContext::BranchDiffSelectTarget,
            };
        }
        if let Some(ref modal) = self.project_modal {
            return match &modal.mode {
                ProjectModalMode::List => PaletteContext::ProjectList,
                ProjectModalMode::ConfirmUnsavedSwitch { .. } => {
                    PaletteContext::ProjectConfirmUnsavedSwitch
                }
                ProjectModalMode::ConfirmDelete { .. } => PaletteContext::ProjectConfirmDelete,
            };
        }
        if self.editing_file.is_some() {
            if self.editor_prompt == EditorPrompt::ConfirmSave {
                return PaletteContext::EditorConfirmSave;
            }
            return PaletteContext::Editor;
        }
        if self.commit_popup {
            return PaletteContext::CommitPopup;
        }
        if self.confirm_revert.is_some() {
            return PaletteContext::ConfirmRevert;
        }
        if self.confirm_push.is_some() {
            return PaletteContext::ConfirmPush;
        }
        if self.confirm_history_reset.is_some() {
            return PaletteContext::ConfirmHistoryReset;
        }
        if self.tag_modal.is_some() {
            return PaletteContext::TagModal;
        }
        if self.confirm_agent_queue_delete.is_some() {
            return PaletteContext::ConfirmAgentQueueDelete;
        }
        PaletteContext::Global
    }

    pub fn context_palette_entries(&self) -> Vec<PaletteEntry> {
        let ctx = self.current_palette_context();
        let mut entries = self.raw_context_palette_entries();
        if let Some(&last_action) = self.palette_last_by_context.get(&ctx)
            && let Some(pos) = entries.iter().position(|e| e.action == last_action)
        {
            let mut last_entry = entries.remove(pos);
            last_entry.is_last = true;
            entries.insert(0, last_entry);
        }
        entries
    }

    pub fn raw_context_palette_entries(&self) -> Vec<PaletteEntry> {
        let make_entry = |label: &str, shortcut: &str, action: PaletteAction| PaletteEntry {
            label: label.to_string(),
            shortcut: shortcut.to_string(),
            action,
            is_last: false,
        };

        // 1. If a modal is open, show ONLY that modal's specific actions
        if let Some(ref modal) = self.worktree_modal {
            return match &modal.mode {
                WorktreeModalMode::List => vec![
                    make_entry(
                        "Worktree: Switch in Current Window",
                        "Enter",
                        PaletteAction::WorktreeSwitchCurrent,
                    ),
                    make_entry(
                        "Worktree: Open in New Window",
                        "Ctrl+O",
                        PaletteAction::WorktreeOpenNewWindow,
                    ),
                    make_entry(
                        "Worktree: Delete Selected",
                        "Ctrl+D, Del",
                        PaletteAction::WorktreeDeleteSelected,
                    ),
                    make_entry(
                        "Worktree: Refresh List",
                        "Ctrl+R",
                        PaletteAction::WorktreeRefresh,
                    ),
                    make_entry("Worktree: Close", "Esc", PaletteAction::WorktreeClose),
                ],
                WorktreeModalMode::ConfirmDelete {
                    target,
                    force,
                    delete_branch,
                } => {
                    let mut out = vec![
                        make_entry(
                            "Worktree: Confirm Delete",
                            "y, Enter",
                            PaletteAction::WorktreeConfirmDelete,
                        ),
                        make_entry(
                            &format!(
                                "Worktree: Toggle Force (--force: {})",
                                if *force { "ON" } else { "OFF" }
                            ),
                            "f",
                            PaletteAction::WorktreeToggleForce,
                        ),
                    ];
                    if target.branch_ref.is_some() {
                        out.push(make_entry(
                            &format!(
                                "Worktree: Toggle Delete Branch ({})",
                                if *delete_branch { "ON" } else { "OFF" }
                            ),
                            "b",
                            PaletteAction::WorktreeToggleDeleteBranch,
                        ));
                    }
                    out.push(make_entry(
                        "Worktree: Cancel Delete",
                        "n, Esc",
                        PaletteAction::WorktreeCancelSubmode,
                    ));
                    out
                }
                WorktreeModalMode::ConfirmUnsavedSwitch { .. } => vec![
                    make_entry(
                        "Worktree: Save & Switch",
                        "s",
                        PaletteAction::WorktreeSaveAndSwitch,
                    ),
                    make_entry(
                        "Worktree: Discard & Switch",
                        "d",
                        PaletteAction::WorktreeDiscardAndSwitch,
                    ),
                    make_entry(
                        "Worktree: Cancel Switch",
                        "Esc",
                        PaletteAction::WorktreeCancelSubmode,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.terminal_commands_modal {
            return match &modal.mode {
                TerminalCommandsModalMode::List => vec![
                    make_entry(
                        "Terminal Command: Run in Local Terminal",
                        "Enter",
                        PaletteAction::TerminalCommandRunSelected,
                    ),
                    make_entry(
                        "Terminal Command: Add Favorite",
                        "Ctrl+A",
                        PaletteAction::TerminalCommandAdd,
                    ),
                    make_entry(
                        "Terminal Command: Edit Selected",
                        "Ctrl+E",
                        PaletteAction::TerminalCommandEditSelected,
                    ),
                    make_entry(
                        "Terminal Command: Delete Selected",
                        "Del, Ctrl+D",
                        PaletteAction::TerminalCommandDeleteSelected,
                    ),
                    make_entry(
                        "Terminal Command: Move Up",
                        "Shift+Up",
                        PaletteAction::TerminalCommandMoveUp,
                    ),
                    make_entry(
                        "Terminal Command: Move Down",
                        "Shift+Down",
                        PaletteAction::TerminalCommandMoveDown,
                    ),
                    make_entry(
                        "Terminal Command: Close",
                        "Esc",
                        PaletteAction::TerminalCommandClose,
                    ),
                ],
                TerminalCommandsModalMode::Form { .. } => vec![make_entry(
                    "Terminal Command: Cancel Form",
                    "Esc",
                    PaletteAction::TerminalCommandClose,
                )],
                TerminalCommandsModalMode::ConfirmDelete { .. } => vec![
                    make_entry(
                        "Terminal Command: Confirm Delete",
                        "y, Enter",
                        PaletteAction::TerminalCommandConfirmDelete,
                    ),
                    make_entry(
                        "Terminal Command: Cancel Delete",
                        "n, Esc",
                        PaletteAction::TerminalCommandCancelSubmode,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.markdown_preview_modal {
            let mut entries = Vec::new();
            if modal.is_editable() {
                entries.push(make_entry(
                    "Markdown Preview: Edit File",
                    "e",
                    PaletteAction::MarkdownPreviewEdit,
                ));
                entries.push(make_entry(
                    "Markdown Preview: Open in App",
                    "o",
                    PaletteAction::MarkdownPreviewOpenInApp,
                ));
            }
            entries.push(make_entry(
                "Markdown Preview: Find",
                "Ctrl+F",
                PaletteAction::MarkdownPreviewFind,
            ));
            entries.push(make_entry(
                "Markdown Preview: Find Next",
                "F3, Ctrl+N",
                PaletteAction::MarkdownPreviewFindNext,
            ));
            entries.push(make_entry(
                "Markdown Preview: Go to Line",
                "Ctrl+G",
                PaletteAction::MarkdownPreviewGotoLine,
            ));
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Toggle Summary ({})",
                    if modal.show_summary { "ON" } else { "OFF" }
                ),
                "s",
                PaletteAction::MarkdownPreviewToggleSummary,
            ));
            if modal.has_files_pane() || modal.show_summary {
                let label = match (modal.has_files_pane(), modal.show_summary) {
                    (true, true) => "Markdown Preview: Switch Pane (Files / Summary / Preview)",
                    (true, false) => "Markdown Preview: Switch Pane (Files / Preview)",
                    (false, true) => "Markdown Preview: Switch Pane (Summary / Preview)",
                    (false, false) => unreachable!(),
                };
                entries.push(make_entry(
                    label,
                    "Tab",
                    PaletteAction::MarkdownPreviewToggleFocus,
                ));
            }
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Links ({})",
                    if modal.show_link_urls { "URL" } else { "Text" }
                ),
                "u",
                PaletteAction::MarkdownPreviewToggleLinkUrls,
            ));
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Toggle Wrap ({})",
                    if modal.wrap { "ON" } else { "OFF" }
                ),
                "w",
                PaletteAction::MarkdownPreviewToggleWrap,
            ));
            entries.push(make_entry(
                "Markdown Preview: Close",
                "Esc, q",
                PaletteAction::MarkdownPreviewClose,
            ));
            return entries;
        }

        if let Some(ref modal) = self.branch_diff_modal {
            return match &modal.mode {
                BranchDiffModalMode::View => {
                    let mut entries = Vec::new();
                    if modal
                        .selected_entry()
                        .is_some_and(|e| is_markdown_path(&e.path))
                    {
                        let prefix = match modal.source {
                            DiffPreviewSource::BranchVsTarget => "Branch Diff",
                            DiffPreviewSource::CommitVsParent { .. }
                            | DiffPreviewSource::CommitVsWorkingTree { .. } => "Commit Diff",
                        };
                        entries.push(make_entry(
                            &format!("{prefix}: Preview Markdown (.md)"),
                            "p",
                            PaletteAction::BranchDiffPreviewMarkdown,
                        ));
                    }
                    if modal.source == DiffPreviewSource::BranchVsTarget {
                        entries.push(make_entry(
                            "Branch Diff: Change Target Branch",
                            "t, Ctrl+T",
                            PaletteAction::BranchDiffChangeTarget,
                        ));
                    }
                    let prefix = match modal.source {
                        DiffPreviewSource::BranchVsTarget => "Branch Diff",
                        DiffPreviewSource::CommitVsParent { .. }
                        | DiffPreviewSource::CommitVsWorkingTree { .. } => "Commit Diff",
                    };
                    entries.push(make_entry(
                        &format!("{prefix}: Refresh"),
                        "r, Ctrl+R",
                        PaletteAction::BranchDiffRefresh,
                    ));
                    entries.push(make_entry(
                        &format!("{prefix}: Switch Pane (Files / Diff)"),
                        "Tab",
                        PaletteAction::BranchDiffToggleFocus,
                    ));
                    entries.push(make_entry(
                        &format!(
                            "{prefix}: Toggle Wrap ({})",
                            if modal.diff_wrap { "ON" } else { "OFF" }
                        ),
                        "w",
                        PaletteAction::BranchDiffToggleWrap,
                    ));
                    entries.push(make_entry(
                        &format!("{prefix}: Close"),
                        "Esc, q",
                        PaletteAction::BranchDiffClose,
                    ));
                    entries
                }
                BranchDiffModalMode::SelectTarget { .. } => vec![
                    make_entry(
                        "Branch Diff: Select Target Branch",
                        "Enter",
                        PaletteAction::BranchDiffTargetConfirm,
                    ),
                    make_entry(
                        "Branch Diff: Back to Diff",
                        "Esc",
                        PaletteAction::BranchDiffTargetCancel,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.project_modal {
            return match &modal.mode {
                ProjectModalMode::List => {
                    let mut entries = vec![make_entry(
                        "Project: Switch to Selected",
                        "Enter",
                        PaletteAction::ProjectSwitchCurrent,
                    )];
                    if !self.is_path_in_projects(&self.current_project_root()) {
                        entries.push(make_entry(
                            "Project: Add Current Path",
                            "Ctrl+A",
                            PaletteAction::ProjectAddCurrent,
                        ));
                    }
                    entries.push(make_entry(
                        "Project: Delete Selected",
                        "Del, Backspace, Ctrl+D",
                        PaletteAction::ProjectDeleteSelected,
                    ));
                    entries.push(make_entry(
                        "Project: Close",
                        "Esc",
                        PaletteAction::ProjectClose,
                    ));
                    entries
                }
                ProjectModalMode::ConfirmUnsavedSwitch { .. } => vec![
                    make_entry(
                        "Project: Save & Switch",
                        "s",
                        PaletteAction::ProjectSaveAndSwitch,
                    ),
                    make_entry(
                        "Project: Discard & Switch",
                        "d",
                        PaletteAction::ProjectDiscardAndSwitch,
                    ),
                    make_entry(
                        "Project: Cancel Switch",
                        "Esc",
                        PaletteAction::ProjectCancelSubmode,
                    ),
                ],
                ProjectModalMode::ConfirmDelete { .. } => vec![
                    make_entry(
                        "Project: Confirm Delete",
                        "y, Enter",
                        PaletteAction::ProjectConfirmDelete,
                    ),
                    make_entry(
                        "Project: Cancel Delete",
                        "n, Esc",
                        PaletteAction::ProjectCancelSubmode,
                    ),
                ],
            };
        }

        if self.editing_file.is_some() {
            if self.editor_prompt == EditorPrompt::ConfirmSave {
                return vec![
                    make_entry(
                        "Editor: Save & Close",
                        "y",
                        PaletteAction::EditorSaveAndClose,
                    ),
                    make_entry(
                        "Editor: Discard Changes & Close",
                        "n",
                        PaletteAction::EditorDiscardAndClose,
                    ),
                    make_entry(
                        "Editor: Continue Editing",
                        "Esc",
                        PaletteAction::EditorCancelPrompt,
                    ),
                ];
            }
            return vec![
                make_entry(
                    "Editor: Save & Close",
                    "Ctrl+S",
                    PaletteAction::EditorSaveAndClose,
                ),
                make_entry("Editor: Find", "Ctrl+F", PaletteAction::EditorFind),
                make_entry(
                    "Editor: Find Next",
                    "F3, Ctrl+N",
                    PaletteAction::EditorFindNext,
                ),
                make_entry(
                    "Editor: Go to Line",
                    "Ctrl+G",
                    PaletteAction::EditorGotoLine,
                ),
                make_entry("Editor: Close", "Esc", PaletteAction::EditorClose),
            ];
        }

        if self.commit_popup {
            return vec![
                make_entry(
                    "Commit: Confirm Commit",
                    "Enter",
                    PaletteAction::CommitConfirm,
                ),
                make_entry(
                    "Commit: Toggle Push After Commit",
                    "F8",
                    PaletteAction::CommitTogglePush,
                ),
                make_entry("Commit: Cancel", "Esc", PaletteAction::CommitCancel),
            ];
        }

        if self.confirm_revert.is_some() {
            return vec![
                make_entry("Revert: Confirm", "y, Enter", PaletteAction::RevertConfirm),
                make_entry("Revert: Cancel", "n, Esc", PaletteAction::RevertCancel),
            ];
        }

        if self.confirm_push.is_some() {
            return vec![
                make_entry("Push: Confirm", "y, Enter", PaletteAction::PushConfirm),
                make_entry(
                    "Push: Toggle Force (--force-with-lease)",
                    "F8",
                    PaletteAction::PushToggleForce,
                ),
                make_entry("Push: Cancel", "n, Esc", PaletteAction::PushCancel),
            ];
        }

        if self.confirm_history_reset.is_some() {
            return vec![
                make_entry(
                    "Reset: Confirm",
                    "y, Enter",
                    PaletteAction::HistoryResetConfirm,
                ),
                make_entry("Reset: Cancel", "n, Esc", PaletteAction::HistoryResetCancel),
            ];
        }

        if self.tag_modal.is_some() {
            return vec![
                make_entry("Tag: Confirm", "Enter", PaletteAction::TagConfirm),
                make_entry("Tag: Toggle Push Tag", "F8", PaletteAction::TagTogglePush),
                make_entry("Tag: Cancel", "Esc", PaletteAction::TagCancel),
            ];
        }

        if self.confirm_agent_queue_delete.is_some() {
            return vec![
                make_entry(
                    "Agent Queue: Confirm Delete",
                    "y, Enter",
                    PaletteAction::AgentQueueDeleteConfirm,
                ),
                make_entry(
                    "Agent Queue: Cancel Delete",
                    "n, Esc",
                    PaletteAction::AgentQueueDeleteCancel,
                ),
            ];
        }

        // 2. No modal open: prioritize active panel's specific actions at the top
        let priority_actions: &[PaletteAction] = match self.focus {
            Focus::Files => &[
                PaletteAction::EditSelected,
                PaletteAction::OpenSelectedInApp,
                PaletteAction::OpenFolder,
                PaletteAction::RevertSelectedFile,
                PaletteAction::RevertAllChanges,
                PaletteAction::BranchDiffPreview,
                PaletteAction::PreviewMarkdown,
                PaletteAction::PreviewReadme,
                PaletteAction::BrowseMarkdownFiles,
            ],
            Focus::History => &[
                PaletteAction::CopyCommitHash,
                PaletteAction::OpenCommitInBrowser,
                PaletteAction::ToggleHistoryBranchOnly,
                PaletteAction::OpenRepoInBrowser,
                PaletteAction::CommitDiffPreview,
                PaletteAction::CommitCompareWorkingTree,
                PaletteAction::BranchDiffPreview,
                PaletteAction::ViewCommitMessage,
                PaletteAction::SoftResetCommit,
                PaletteAction::HardResetCommit,
                PaletteAction::TagCommit,
            ],
            Focus::Diff => &[
                PaletteAction::EditSelected,
                PaletteAction::OpenSelectedInApp,
                PaletteAction::ToggleDiffWrap,
                PaletteAction::PreviewMarkdown,
                PaletteAction::OpenFolder,
                PaletteAction::BranchDiffPreview,
            ],
            Focus::Agent => &[
                PaletteAction::LaunchSelectedAgent,
                PaletteAction::LaunchSelectedAgentNew,
                PaletteAction::LaunchSelectedAgentResume,
                PaletteAction::StopAgent,
                PaletteAction::SetAgentAutoLaunch,
                PaletteAction::ToggleAgentPassthrough,
                PaletteAction::AgentQueueAdd,
                PaletteAction::AgentQueueInsert,
                PaletteAction::AgentQueueSend,
                PaletteAction::AgentQueueCopy,
                PaletteAction::ToggleAgentPanel,
                PaletteAction::ToggleAgentPosition,
            ],
            Focus::AgentQueue => &[
                PaletteAction::AgentQueueAdd,
                PaletteAction::AgentQueueInsert,
                PaletteAction::AgentQueueSend,
                PaletteAction::AgentQueueCopy,
                PaletteAction::AgentQueueEdit,
                PaletteAction::AgentQueueRemove,
                PaletteAction::AgentQueueMoveUp,
                PaletteAction::AgentQueueMoveDown,
                PaletteAction::AgentQueueClear,
                PaletteAction::ToggleAgentPanel,
                PaletteAction::ToggleAgentPosition,
            ],
            Focus::Term => &[
                PaletteAction::TerminalCommands,
                PaletteAction::OpenExternalTerminal,
                PaletteAction::ToggleTermMaximize,
                PaletteAction::FocusRemoteTerm,
            ],
            Focus::RemoteTerm => match self.remote_term_state {
                RemoteTermState::Local => &[
                    PaletteAction::BackToRemoteList,
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::FocusTerm,
                ],
                RemoteTermState::Selecting => &[
                    PaletteAction::ReloadSshHosts,
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::FocusTerm,
                ],
                _ => &[
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::DisconnectRemoteTerm,
                    PaletteAction::FocusTerm,
                ],
            },
        };

        let to_entry = |item: &PaletteItem| PaletteEntry {
            label: item.label.to_string(),
            shortcut: self.contextual_palette_shortcut(item.action, item.shortcut),
            action: item.action,
            is_last: false,
        };

        let mut entries =
            Vec::with_capacity(PALETTE_ITEMS.len() + self.settings.terminal_commands.len().min(10));
        if matches!(self.focus, Focus::Term | Focus::RemoteTerm) {
            for (idx, cmd) in self.settings.terminal_commands.iter().take(10).enumerate() {
                entries.push(make_entry(
                    &format!("Terminal: {}", cmd.name),
                    &idx.to_string(),
                    PaletteAction::RunTerminalCommand(idx),
                ));
            }
        }
        let in_git_repo = self.in_git_repo;
        let has_history = !self.history.is_empty();
        let agent_running = self.agent_active_launcher.is_some();
        let has_queue_items = !self.agent_queue.is_empty();
        let can_reorder_queue = self.agent_queue.len() > 1;
        let has_modified_files = !self.files.is_empty();
        let selected_is_md = self.selected_file_is_markdown();
        let current_in_projects = self.is_path_in_projects(&self.current_project_root());
        let is_visible = |action: PaletteAction| -> bool {
            match action {
                PaletteAction::CommitAll => in_git_repo && has_modified_files,
                PaletteAction::GitPush
                | PaletteAction::GitPull
                | PaletteAction::GitRefresh
                | PaletteAction::ToggleDiffWrap
                | PaletteAction::Worktrees
                | PaletteAction::OpenRepoInBrowser
                | PaletteAction::ToggleHistoryBranchOnly
                | PaletteAction::BranchDiffPreview => in_git_repo,
                PaletteAction::CopyCommitHash
                | PaletteAction::OpenCommitInBrowser
                | PaletteAction::CommitDiffPreview
                | PaletteAction::CommitCompareWorkingTree
                | PaletteAction::ViewCommitMessage
                | PaletteAction::SoftResetCommit
                | PaletteAction::HardResetCommit
                | PaletteAction::TagCommit => in_git_repo && has_history,
                PaletteAction::LaunchSelectedAgent
                | PaletteAction::LaunchSelectedAgentNew
                | PaletteAction::LaunchSelectedAgentResume => !agent_running,
                PaletteAction::StopAgent | PaletteAction::SetAgentAutoLaunch => agent_running,
                PaletteAction::AgentQueueInsert | PaletteAction::AgentQueueSend => {
                    agent_running && has_queue_items
                }
                PaletteAction::AgentQueueEdit
                | PaletteAction::AgentQueueCopy
                | PaletteAction::AgentQueueRemove
                | PaletteAction::AgentQueueClear => has_queue_items,
                PaletteAction::AgentQueueMoveUp | PaletteAction::AgentQueueMoveDown => {
                    can_reorder_queue
                }
                PaletteAction::ToggleAgentPassthrough => agent_running || self.agent_passthrough,
                PaletteAction::DisconnectRemoteTerm => matches!(
                    self.remote_term_state,
                    RemoteTermState::Connected { .. } | RemoteTermState::Exited { .. }
                ),
                PaletteAction::BackToRemoteList => {
                    matches!(self.remote_term_state, RemoteTermState::Local)
                }
                PaletteAction::EditSelected | PaletteAction::OpenSelectedInApp => {
                    has_modified_files
                }
                PaletteAction::RevertSelectedFile | PaletteAction::RevertAllChanges => {
                    in_git_repo && has_modified_files
                }
                PaletteAction::PreviewMarkdown => selected_is_md,
                PaletteAction::ProjectAddCurrent => !current_in_projects,
                _ => true,
            }
        };
        for &prio in priority_actions {
            if is_visible(prio)
                && let Some(item) = PALETTE_ITEMS.iter().find(|i| i.action == prio)
            {
                entries.push(to_entry(item));
            }
        }
        for item in PALETTE_ITEMS {
            if is_visible(item.action) && !priority_actions.contains(&item.action) {
                entries.push(to_entry(item));
            }
        }
        entries
    }

    pub fn filtered_context_palette_entries(&self) -> Vec<PaletteEntry> {
        let entries = self.context_palette_entries();
        let q = self.palette_query.trim().to_lowercase();
        if q.is_empty() {
            return entries;
        }
        entries
            .into_iter()
            .filter(|entry| entry.label.to_lowercase().contains(&q))
            .collect()
    }

    pub fn toggle_term_maximize(&mut self) {
        match self.terminal_maximized {
            TerminalMaximized::None => {
                if self.focus == Focus::RemoteTerm {
                    self.terminal_maximized = TerminalMaximized::Remote;
                    self.status_msg = "Remote terminal maximized".into();
                } else {
                    self.terminal_maximized = TerminalMaximized::Local;
                    self.set_focus(Focus::Term);
                    self.status_msg = "Local terminal maximized".into();
                }
            }
            TerminalMaximized::Local | TerminalMaximized::Remote => {
                self.terminal_maximized = TerminalMaximized::None;
                self.status_msg = "Terminal split restored".into();
            }
        }
        self.persist_terminal_maximized();
    }

    pub fn focus_local_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Remote {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::Term);
    }

    pub fn focus_remote_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Local {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::RemoteTerm);
    }

    pub fn focus_agent_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::Agent);
    }

    pub fn focus_agent_queue_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::AgentQueue);
    }

    pub fn handle_global_focus_shortcut(&mut self, key: &KeyEvent) -> bool {
        if self.settings.shortcuts.focus_term.matches(key) {
            self.focus_local_term();
            return true;
        }
        if self.settings.shortcuts.focus_remote_term.matches(key) {
            self.focus_remote_term();
            return true;
        }
        if self.settings.shortcuts.focus_files.matches(key) {
            self.set_focus(Focus::Files);
            return true;
        }
        if self.settings.shortcuts.focus_history.matches(key) {
            self.set_focus(Focus::History);
            self.update_history_status();
            return true;
        }
        if self.settings.shortcuts.focus_diff.matches(key) {
            self.set_focus(Focus::Diff);
            return true;
        }
        if self.settings.shortcuts.focus_agent.matches(key) {
            self.focus_agent_panel();
            return true;
        }
        if self.settings.shortcuts.focus_agent_queue.matches(key) {
            self.focus_agent_queue_panel();
            return true;
        }
        false
    }

    pub fn clear_panel_selection(&mut self) {
        self.panel_selection = None;
        self.panel_copy_flash = None;
    }

    pub fn supports_panel_selection(&self) -> bool {
        if !self.has_modal_open() {
            return true;
        }
        let no_blocking_modal = !self.palette_open
            && !self.commit_popup
            && self.editing_file.is_none()
            && self.tag_modal.is_none()
            && self.worktree_modal.is_none()
            && self.project_modal.is_none()
            && self.terminal_commands_modal.is_none()
            && self.confirm_revert.is_none()
            && self.confirm_push.is_none()
            && self.confirm_history_reset.is_none()
            && self.confirm_agent_queue_delete.is_none();
        if !no_blocking_modal {
            return false;
        }
        if self.markdown_preview_modal.is_some() || self.commit_detail_modal.is_some() {
            return true;
        }
        self.branch_diff_modal
            .as_ref()
            .is_some_and(|m| matches!(m.mode, BranchDiffModalMode::View))
    }

    pub fn has_modal_open(&self) -> bool {
        self.palette_open
            || self.worktree_modal.is_some()
            || self.project_modal.is_some()
            || self.terminal_commands_modal.is_some()
            || self.branch_diff_modal.is_some()
            || self.commit_detail_modal.is_some()
            || self.markdown_preview_modal.is_some()
            || self.editing_file.is_some()
            || self.commit_popup
            || self.confirm_revert.is_some()
            || self.confirm_push.is_some()
            || self.confirm_history_reset.is_some()
            || self.tag_modal.is_some()
            || self.confirm_agent_queue_delete.is_some()
    }

    #[cfg(test)]
    pub fn execute_palette_action(&mut self, action: PaletteAction) {
        self.execute_palette_action_with_viewport(action, ViewportRect::new(0, 0, 80, 24));
    }

    pub fn execute_palette_action_with_viewport(
        &mut self,
        action: PaletteAction,
        editor_viewport: ViewportRect,
    ) {
        let ctx = self.current_palette_context();
        self.palette_last_by_context.insert(ctx, action);
        match action {
            PaletteAction::CommitAll => {
                self.commit_popup = true;
                self.commit_cursor = clamp_char_boundary(&self.commit_msg, self.commit_msg.len());
                self.commit_selection_anchor = None;
            }
            PaletteAction::GitPush => self.request_push(),
            PaletteAction::GitPull => self.run_git_cmd(&["pull"]),
            PaletteAction::GitRefresh => self.request_git_refresh(),
            PaletteAction::ToggleDiffWrap => self.toggle_diff_wrap(),
            PaletteAction::Worktrees => self.open_worktree_modal(),
            PaletteAction::RevertSelectedFile => self.request_revert_selected(),
            PaletteAction::RevertAllChanges => self.request_revert_all(),
            PaletteAction::CopyCommitHash => self.copy_selected_history_hash(),
            PaletteAction::ViewCommitMessage => self.open_commit_detail_modal(),
            PaletteAction::SoftResetCommit => self.request_history_reset(HistoryResetMode::Soft),
            PaletteAction::HardResetCommit => self.request_history_reset(HistoryResetMode::Hard),
            PaletteAction::TagCommit => self.request_tag_commit(),
            PaletteAction::OpenCommitInBrowser => self.open_selected_history_commit(),
            PaletteAction::OpenRepoInBrowser => self.open_repo_in_browser(),
            PaletteAction::ToggleHistoryBranchOnly => self.toggle_history_branch_only(),
            PaletteAction::BranchDiffPreview => self.open_branch_diff_modal(),
            PaletteAction::CommitDiffPreview => self.open_commit_diff_modal(),
            PaletteAction::CommitCompareWorkingTree => self.open_commit_working_tree_diff_modal(),
            PaletteAction::BranchDiffChangeTarget => {
                if self
                    .branch_diff_modal
                    .as_ref()
                    .is_some_and(|m| m.source == DiffPreviewSource::BranchVsTarget)
                {
                    self.open_branch_diff_target_picker();
                }
            }
            PaletteAction::BranchDiffRefresh => self.refresh_branch_diff_modal(),
            PaletteAction::BranchDiffToggleFocus => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.focus = match modal.focus {
                        BranchDiffFocus::Files => BranchDiffFocus::Diff,
                        BranchDiffFocus::Diff => BranchDiffFocus::Files,
                    };
                }
            }
            PaletteAction::BranchDiffToggleWrap => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.diff_wrap = !modal.diff_wrap;
                    modal.diff_scroll_x = 0;
                }
            }
            PaletteAction::BranchDiffPreviewMarkdown => {
                self.open_branch_diff_selected_markdown_preview();
            }
            PaletteAction::BranchDiffClose => {
                self.branch_diff_modal = None;
                self.clear_panel_selection();
            }
            PaletteAction::MarkdownPreviewEdit => self.edit_markdown_preview_file(),
            PaletteAction::MarkdownPreviewOpenInApp => self.open_markdown_preview_file_in_app(),
            PaletteAction::MarkdownPreviewFind => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.prompt = MarkdownPreviewPrompt::Search;
                    modal.prompt_input = modal.search_query.clone();
                    modal.prompt_cursor = modal.prompt_input.len();
                }
            }
            PaletteAction::MarkdownPreviewFindNext => {
                self.markdown_preview_find_next(true);
            }
            PaletteAction::MarkdownPreviewGotoLine => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.prompt = MarkdownPreviewPrompt::GotoLine;
                    modal.prompt_input.clear();
                    modal.prompt_cursor = 0;
                }
            }
            PaletteAction::MarkdownPreviewToggleSummary => {
                self.toggle_markdown_preview_summary();
            }
            PaletteAction::MarkdownPreviewToggleFocus => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.cycle_focus(true);
                }
            }
            PaletteAction::MarkdownPreviewToggleLinkUrls => {
                self.toggle_markdown_preview_link_urls();
            }
            PaletteAction::MarkdownPreviewToggleWrap => {
                self.toggle_markdown_preview_wrap();
            }
            PaletteAction::MarkdownPreviewClose => {
                self.markdown_preview_modal = None;
                self.clear_panel_selection();
            }
            PaletteAction::BranchDiffTargetConfirm => {
                let chosen = self.branch_diff_modal.as_ref().and_then(|m| {
                    if let BranchDiffModalMode::SelectTarget {
                        query,
                        branches,
                        selected,
                    } = &m.mode
                    {
                        let filtered =
                            BranchDiffModalState::filtered_target_branches(query, branches);
                        filtered
                            .get((*selected).min(filtered.len().saturating_sub(1)))
                            .map(|s| (*s).clone())
                    } else {
                        None
                    }
                });
                if let Some(target) = chosen {
                    self.set_branch_diff_target(target);
                }
            }
            PaletteAction::BranchDiffTargetCancel => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.mode = BranchDiffModalMode::View;
                    modal.error = None;
                }
            }
            PaletteAction::EditSelected => self.open_selected_file(),
            PaletteAction::PreviewMarkdown => self.open_selected_markdown_preview(),
            PaletteAction::PreviewReadme => self.open_readme_markdown_preview(),
            PaletteAction::BrowseMarkdownFiles => self.open_browse_markdown_files_modal(),
            PaletteAction::OpenSelectedInApp => self.open_selected_file_in_app(),
            PaletteAction::OpenFolder => self.open_repo_folder(),
            PaletteAction::TerminalCommands => self.open_terminal_commands_modal(),
            PaletteAction::TerminalCommandRunSelected => self.run_selected_terminal_command(),
            PaletteAction::TerminalCommandAdd => self.start_add_terminal_command(),
            PaletteAction::TerminalCommandEditSelected => {
                self.start_edit_selected_terminal_command()
            }
            PaletteAction::TerminalCommandDeleteSelected => {
                self.request_delete_selected_terminal_command();
            }
            PaletteAction::TerminalCommandConfirmDelete => {
                let target_idx = self.terminal_commands_modal.as_ref().and_then(|m| {
                    if let TerminalCommandsModalMode::ConfirmDelete { index, .. } = m.mode {
                        Some(index)
                    } else {
                        None
                    }
                });
                if let Some(idx) = target_idx {
                    self.execute_delete_terminal_command(idx);
                }
            }
            PaletteAction::TerminalCommandCancelSubmode => {
                if let Some(ref mut modal) = self.terminal_commands_modal {
                    modal.mode = TerminalCommandsModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::TerminalCommandMoveUp => self.move_selected_terminal_command(true),
            PaletteAction::TerminalCommandMoveDown => self.move_selected_terminal_command(false),
            PaletteAction::TerminalCommandClose => self.terminal_commands_modal = None,
            PaletteAction::Projects => self.open_project_modal(),
            PaletteAction::FocusFiles => self.set_focus(Focus::Files),
            PaletteAction::FocusHistory => {
                self.set_focus(Focus::History);
                self.update_history_status();
            }
            PaletteAction::FocusDiff => self.set_focus(Focus::Diff),
            PaletteAction::FocusTerm => self.focus_local_term(),
            PaletteAction::FocusRemoteTerm => self.focus_remote_term(),
            PaletteAction::OpenExternalTerminal => self.open_external_terminal(),
            PaletteAction::ToggleTermMaximize => self.toggle_term_maximize(),
            PaletteAction::DisconnectRemoteTerm | PaletteAction::BackToRemoteList => {
                self.remote_pending_disconnect = true;
            }
            PaletteAction::ReloadSshHosts => {
                self.remote_hosts = load_ssh_config_hosts();
                self.remote_selected_host = 0;
                self.status_msg =
                    format!("Reloaded ~/.ssh/config ({} hosts)", self.remote_hosts.len());
            }
            PaletteAction::RunTerminalCommand(idx) => {
                if let Some(cmd) = self.settings.terminal_commands.get(idx) {
                    self.terminal_pending_command = Some(cmd.command.clone());
                }
            }
            PaletteAction::FocusAgent => self.focus_agent_panel(),
            PaletteAction::FocusAgentQueue => self.focus_agent_queue_panel(),
            PaletteAction::FocusPrev => self.focus_prev(),
            PaletteAction::FocusNext => self.focus_next(),
            PaletteAction::LaunchSelectedAgent => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent(real_idx);
                }
            }
            PaletteAction::LaunchSelectedAgentNew => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent_with_resume(real_idx, Some(false));
                }
            }
            PaletteAction::LaunchSelectedAgentResume => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent_with_resume(real_idx, Some(true));
                }
            }
            PaletteAction::ToggleAgentPanel => self.toggle_agent_panel(),
            PaletteAction::ToggleAgentPassthrough => self.toggle_agent_passthrough(),
            PaletteAction::ToggleAgentPosition => self.toggle_agent_position(),
            PaletteAction::SetAgentAutoLaunch => self.set_active_agent_as_auto_launch(),
            PaletteAction::StopAgent => self.agent_pending_stop = true,
            PaletteAction::AgentQueueAdd => {
                if !self.agent_panel_open {
                    self.agent_panel_open = true;
                    self.persist_agent_panel_open();
                }
                self.start_agent_queue_add();
            }
            PaletteAction::AgentQueueEdit => self.start_agent_queue_edit(),
            PaletteAction::AgentQueueInsert => self.insert_agent_queue_selected(),
            PaletteAction::AgentQueueSend => self.send_agent_queue_selected(),
            PaletteAction::AgentQueueCopy => self.copy_agent_queue_selected(),
            PaletteAction::AgentQueueRemove => self.request_remove_agent_queue_selected(),
            PaletteAction::AgentQueueClear => self.request_clear_agent_queue(),
            PaletteAction::AgentQueueDeleteConfirm => {
                if let Some(target) = self.confirm_agent_queue_delete.take() {
                    self.execute_agent_queue_delete(target);
                }
            }
            PaletteAction::AgentQueueDeleteCancel => {
                self.confirm_agent_queue_delete = None;
                self.status_msg = "Queue delete canceled".into();
            }
            PaletteAction::AgentQueueMoveUp => self.move_agent_queue_selected(true),
            PaletteAction::AgentQueueMoveDown => self.move_agent_queue_selected(false),
            PaletteAction::ToggleMouse => self.toggle_mouse(),
            PaletteAction::ToggleAutoCopySelection => self.toggle_auto_copy_selection(),
            PaletteAction::EditSettingsGlobal => self.open_global_settings_editor(),
            PaletteAction::EditSettingsLocal => self.open_local_settings_editor(),
            PaletteAction::ReloadSettings => self.reload_settings(),
            PaletteAction::NewInstance => self.launch_new_instance(),
            PaletteAction::Quit => self.should_quit = true,
            // Modal-specific actions
            PaletteAction::ProjectSwitchCurrent => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    let filtered = filtered_project_entries(m);
                    filtered
                        .get(m.selected.min(filtered.len().saturating_sub(1)))
                        .map(|e| e.path.clone())
                });
                if let Some(path) = target {
                    self.request_switch_project(path);
                }
            }
            PaletteAction::ProjectAddCurrent => self.add_current_project(),
            PaletteAction::ProjectDeleteSelected => self.request_delete_selected_project(),
            PaletteAction::ProjectConfirmDelete => {
                let target_entry = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmDelete { entry } = &m.mode {
                        Some(entry.clone())
                    } else {
                        None
                    }
                });
                if let Some(entry) = target_entry {
                    self.execute_delete_project(entry);
                }
            }
            PaletteAction::ProjectClose => self.close_project_modal(),
            PaletteAction::ProjectSaveAndSwitch => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.save_editor_and_switch_project(&path);
                }
            }
            PaletteAction::ProjectDiscardAndSwitch => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.switch_to_project(&path);
                }
            }
            PaletteAction::ProjectCancelSubmode => {
                if let Some(ref mut modal) = self.project_modal {
                    modal.mode = ProjectModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeSwitchCurrent => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().map(|e| e.path.clone()));
                if let Some(path) = target {
                    self.request_switch_worktree(path);
                }
            }
            PaletteAction::WorktreeOpenNewWindow => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().map(|e| e.path.clone()));
                if let Some(path) = target {
                    self.worktree_modal = None;
                    self.launch_new_instance_at(&path);
                }
            }
            PaletteAction::WorktreeDeleteSelected => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().cloned());
                if let Some(entry) = target {
                    self.request_delete_worktree(entry);
                }
            }
            PaletteAction::WorktreeRefresh => self.refresh_worktree_modal(),
            PaletteAction::WorktreeClose => self.worktree_modal = None,
            PaletteAction::WorktreeConfirmDelete => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                let confirm = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &m.mode
                    {
                        Some((target.clone(), *force, *delete_branch))
                    } else {
                        None
                    }
                });
                if let Some((target, force, delete_branch)) = confirm {
                    self.execute_delete_worktree(target, force, delete_branch);
                }
            }
            PaletteAction::WorktreeToggleForce => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal
                    && let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &modal.mode
                {
                    modal.mode = WorktreeModalMode::ConfirmDelete {
                        target: target.clone(),
                        force: !*force,
                        delete_branch: *delete_branch,
                    };
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeToggleDeleteBranch => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal
                    && let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &modal.mode
                    && target.branch_ref.is_some()
                {
                    modal.mode = WorktreeModalMode::ConfirmDelete {
                        target: target.clone(),
                        force: *force,
                        delete_branch: !*delete_branch,
                    };
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeCancelSubmode => {
                if self.pending_worktree_delete.is_some() {
                    self.worktree_modal = None;
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.mode = WorktreeModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeSaveAndSwitch => {
                let target = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.save_editor_and_switch_worktree(&path);
                }
            }
            PaletteAction::WorktreeDiscardAndSwitch => {
                let target = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.switch_to_worktree(&path);
                }
            }
            PaletteAction::EditorSaveAndClose => {
                if let Some(path) = self.editing_file.clone() {
                    self.save_and_close_editor(&path);
                }
            }
            PaletteAction::EditorDiscardAndClose => {
                self.editing_file = None;
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
                self.status_msg = "Edit canceled".into();
            }
            PaletteAction::EditorFind => {
                if self.editing_file.is_some() {
                    self.editor_prompt = EditorPrompt::Search;
                    self.editor_prompt_input = self.editor_search_query.clone();
                    self.editor_prompt_cursor = self.editor_prompt_input.len();
                }
            }
            PaletteAction::EditorFindNext => {
                if self.editing_file.is_some() {
                    self.editor_find_next(true, editor_viewport);
                }
            }
            PaletteAction::EditorGotoLine => {
                if self.editing_file.is_some() {
                    self.editor_prompt = EditorPrompt::GotoLine;
                    self.editor_prompt_input.clear();
                }
            }
            PaletteAction::EditorClose => {
                if self.editing_file.is_some() {
                    if self.has_unsaved_editor_changes() {
                        self.editor_prompt = EditorPrompt::ConfirmSave;
                        self.editor_prompt_input.clear();
                    } else {
                        self.editing_file = None;
                        self.editor_prompt = EditorPrompt::None;
                        self.editor_prompt_input.clear();
                    }
                }
            }
            PaletteAction::EditorCancelPrompt => {
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
            }
            PaletteAction::CommitConfirm => {
                self.submit_commit_popup();
            }
            PaletteAction::CommitTogglePush => {
                self.commit_and_push = !self.commit_and_push;
            }
            PaletteAction::CommitCancel => {
                self.commit_popup = false;
                self.commit_msg.clear();
                self.commit_cursor = 0;
                self.commit_selection_anchor = None;
            }
            PaletteAction::RevertConfirm => {
                if let Some(target) = self.confirm_revert.take() {
                    self.execute_revert(target);
                }
            }
            PaletteAction::RevertCancel => {
                self.confirm_revert = None;
                self.status_msg = "Revert canceled".into();
            }
            PaletteAction::PushConfirm => {
                self.execute_confirm_push();
            }
            PaletteAction::PushToggleForce => {
                self.push_force_with_lease = !self.push_force_with_lease;
            }
            PaletteAction::PushCancel => {
                self.cancel_confirm_push();
            }
            PaletteAction::HistoryResetConfirm => {
                if let Some(target) = self.confirm_history_reset.take() {
                    self.execute_history_reset(target);
                }
            }
            PaletteAction::HistoryResetCancel => {
                self.confirm_history_reset = None;
                self.status_msg = "Reset canceled".into();
            }
            PaletteAction::TagConfirm => {
                self.submit_tag_modal();
            }
            PaletteAction::TagTogglePush => {
                if let Some(ref mut modal) = self.tag_modal {
                    modal.push_tag = !modal.push_tag;
                }
            }
            PaletteAction::TagCancel => {
                self.cancel_tag_modal();
            }
        }
    }

    pub fn launch_new_instance(&mut self) {
        let root = resolve_repo_root();
        self.launch_new_instance_at(&root);
    }

    pub fn launch_new_instance_at(&mut self, root: &Path) {
        let exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(err) => {
                self.status_msg = format!("Failed to locate micro-ide binary: {err}");
                return;
            }
        };
        let spec = build_new_instance_spec(&exe, root);
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg =
                    format!("Launched new micro-ide instance in {}", spec.cwd.display());
            }
            Err(err) => {
                self.status_msg = format!("Failed to launch new instance: {err}");
            }
        }
    }

    pub fn open_external_terminal(&mut self) {
        let dir = self
            .local_term_cwd
            .clone()
            .unwrap_or_else(resolve_repo_root);
        let spec = build_external_terminal_spec(&dir);
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg = format!("Opened external terminal in {}", spec.cwd.display());
            }
            Err(err) => {
                self.status_msg = format!("Failed to open external terminal: {err}");
            }
        }
    }

    pub fn projects_settings_path(&self) -> &Path {
        if !self.global_settings_path.as_os_str().is_empty() {
            &self.global_settings_path
        } else {
            &self.settings_path
        }
    }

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

    pub fn execute_delete_worktree(&mut self, target: WorktreeEntry, force: bool, delete_branch: bool) {
        if self.pending_worktree_delete.is_some() {
            return;
        }
        if let Some(ref mut modal) = self.worktree_modal {
            modal.error = None;
        }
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
                    modal.error = Some(error);
                }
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
        if self.focus == Focus::History {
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

pub const GIT_CLI_MISSING_MSG: &str = "git CLI is not installed (push/pull/worktrees unavailable)";

