//! Core presentation-agnostic application state and business logic (`App`).

use git2::{IndexAddOption, Repository};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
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
        TerminalCommandsModalMode, TerminalCommandsModalState, UpdateModalState, WorktreeModalMode,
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
    update::{
        PROJECT_URL, UpdateCheckOutcome, check_for_updates, dismiss_update_version,
        is_update_check_disabled_by_env, recommended_update_command, release_page_url,
        update_cache_path,
    },
};

mod agent;
mod editor;
mod git_ops;
mod palette;
mod workspace;

pub const GIT_CLI_MISSING_MSG: &str = "git CLI is not installed (push/pull/worktrees unavailable)";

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
    pub update_modal: Option<UpdateModalState>,
    pub available_update: Option<String>,
    pub pending_update_check: Option<(bool, std::sync::mpsc::Receiver<UpdateCheckOutcome>)>,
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
    pub zoomed_panel: Option<Focus>,
    pub resize_mode: bool,
    pub resize_mode_changed: bool,
    pub resize_persist_prompt: bool,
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
            update_modal: None,
            available_update: None,
            pending_update_check: None,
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
            zoomed_panel: None,
            resize_mode: false,
            resize_mode_changed: false,
            resize_persist_prompt: false,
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
        if !self.agent_panel_open
            && matches!(self.zoomed_panel, Some(Focus::Agent | Focus::AgentQueue))
        {
            self.zoomed_panel = None;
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

    pub fn maybe_start_startup_update_check(&mut self) {
        if self.settings.check_for_updates && !is_update_check_disabled_by_env() {
            self.start_update_check(false);
        }
    }

    pub fn start_update_check(&mut self, manual: bool) {
        if self.pending_update_check.is_some() {
            if manual {
                self.status_msg = "Checking for updates...".to_string();
            }
            return;
        }
        if manual {
            self.status_msg = "Checking for updates...".to_string();
        }
        let cache_path = update_cache_path(&self.global_settings_path);
        let current = env!("CARGO_PKG_VERSION").to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_update_check = Some((manual, rx));
        std::thread::spawn(move || {
            let outcome = check_for_updates(&cache_path, &current, manual);
            let _ = tx.send(outcome);
        });
    }

    pub fn poll_pending_update_check(&mut self) -> bool {
        let Some((manual, rx)) = self.pending_update_check.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(outcome) => {
                self.apply_update_check_outcome(outcome, manual);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.pending_update_check = Some((manual, rx));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                if manual {
                    self.status_msg = "Update check failed".to_string();
                }
                manual
            }
        }
    }

    pub fn apply_update_check_outcome(&mut self, outcome: UpdateCheckOutcome, manual: bool) {
        match outcome {
            UpdateCheckOutcome::UpdateAvailable {
                latest, dismissed, ..
            } => {
                if manual || !dismissed {
                    self.available_update = Some(latest.clone());
                }
                if manual {
                    self.open_update_modal();
                }
            }
            UpdateCheckOutcome::UpToDate { current, .. } => {
                self.available_update = None;
                if manual {
                    self.status_msg = format!("micro-ide v{current} is up to date");
                }
            }
            UpdateCheckOutcome::Failed(err) => {
                if manual {
                    self.status_msg = format!("Update check failed: {err}");
                }
            }
        }
    }

    pub fn open_update_modal(&mut self) {
        let Some(latest) = self.available_update.clone() else {
            return;
        };
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)));
        let update_command = recommended_update_command(exe.as_deref());
        let install_path = exe.map(|p| p.display().to_string());
        self.update_modal = Some(UpdateModalState {
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            latest_version: latest.clone(),
            release_url: release_page_url(&latest),
            update_command,
            install_path,
        });
    }

    pub fn dismiss_available_update(&mut self) {
        let version = self
            .update_modal
            .as_ref()
            .map(|m| m.latest_version.clone())
            .or_else(|| self.available_update.clone());
        self.update_modal = None;
        self.available_update = None;
        if let Some(ver) = version {
            let cache_path = update_cache_path(&self.global_settings_path);
            let _ = dismiss_update_version(&cache_path, &ver);
            self.status_msg = format!("Dismissed update v{ver}");
        }
    }

    pub fn copy_update_command(&mut self) {
        let Some(cmd) = self.update_modal.as_ref().map(|m| m.update_command.clone()) else {
            return;
        };
        match copy_to_clipboard(&cmd) {
            Ok(()) => self.status_msg = format!("Copied: {cmd}"),
            Err(err) => self.status_msg = format!("Failed to copy command: {err}"),
        }
    }

    pub fn open_update_release_page(&mut self) {
        let Some(url) = self.update_modal.as_ref().map(|m| m.release_url.clone()) else {
            return;
        };
        match open_url(&url) {
            Ok(()) => self.status_msg = format!("Opened {url}"),
            Err(err) => self.status_msg = format!("Failed to open {url}: {err}"),
        }
    }

    pub fn open_project_page(&mut self) {
        match open_url(PROJECT_URL) {
            Ok(()) => self.status_msg = format!("Opened {PROJECT_URL}"),
            Err(err) => self.status_msg = format!("Failed to open {PROJECT_URL}: {err}"),
        }
    }
}
