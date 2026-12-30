//! Ratatui + crossterm TUI runtime (event loop, layout, and rendering).

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEventKind,
    },
    execute,
    terminal::SetTitle,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Padding,
        Paragraph, Wrap,
    },
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::domain::{
    app::App,
    cli::{CliArgs, apply_startup_dir},
    diff::{BranchDiffModalState, wrap_diff_lines},
    editor::{
        EditorPrompt, PageDir, clamp_char_boundary, cycle_index, desired_agent_queue_height,
        editor_gutter_width, ensure_editor_cursor_visible, line_col_from_offset,
        max_vertical_scroll, offset_from_line_col, page_index, queue_item_index_at_row,
        sanitize_single_line_paste, single_line_byte_offset_at_col, single_line_insert_str,
        word_byte_bounds_at_offset, wrapped_line_count, wrapped_single_line_byte_offset,
        wrapped_text_height,
    },
    git::{
        DiffPreviewSource, DiffStats, HistoryResetMode, RevertTarget, diff_modal_title,
        diff_panel_title, start_git_watcher,
    },
    markdown::{
        highlight_markdown_line, is_markdown_path, md_span_width, resolve_markdown_link_path,
    },
    modals::{
        AgentQueueDeleteTarget, BranchDiffFocus, BranchDiffModalMode, Focus, MarkdownPreviewFocus,
        MarkdownPreviewPrompt, MarkdownPreviewSource, ProjectModalMode, StatusHintAction,
        TagModalField, TerminalCommandsModalMode, WorktreeModalMode, filtered_project_entries,
        filtered_terminal_commands,
    },
    os::{
        copy_to_clipboard, default_shell, files_open_button_label, read_from_clipboard,
        resolve_repo_root_from, shell_display_name,
    },
    palette::PaletteAction,
    pty::{PtySession, outer_supports_truecolor, process_cwd},
    selection::{SelectionTarget, clamp_pos_to_rect, copy_panel_selection_status},
    settings::{
        AgentPanelPosition, AgentQueueEditMode, TerminalMaximized, resolve_agent_launch_command,
    },
    ssh::{RemoteHostHit, RemoteTermState, load_ssh_config_hosts},
    style::{DomainColor, StyledLine, TextStyle},
};
use crate::ui::{
    mapper::{
        AppCrosstermExt, FileStatusUiExt, ShortcutMatchExt, handle_single_line_input_key_ct,
        is_text_input_char_ct, macos_option_meta_hint_ct, page_nav_direction_ct,
        pty_scrollback_page_dir_ct, sync_from_ratatui_list_state, to_ratatui_line,
        to_ratatui_lines, to_ratatui_list_state,
    },
    pty_view::{PtyCrosstermExt, quantize_buffer_rgb_to_256, render_pty_widget},
    selection_view::{
        ClickTracker, build_char_wrapped_lines, build_selected_line_slice,
        extract_panel_selection_text_with_sources, highlight_panel_selection, register_left_click,
        selection_scroll_offset, start_panel_selection, update_dragging_selection_cursor,
        update_panel_selection_on_drag,
    },
    widgets::{
        AgentQueueListParams, apply_terminal_title, build_agent_launcher_lines,
        build_agent_queue_list_items, build_list_row_to_item_map, build_queue_input_line,
        centered_fixed_rect, centered_rect, compute_agent_panel_body_width, diff_stat_spans,
        dim_background, files_panel_rows, files_summary_line, format_history_line,
        format_history_selected_lines, format_palette_item_line_with_badge,
        format_status_bar_right, highlight_editor_line_with_selection, max_list_offset,
        parent_summary_line, popup_block, render_terminal_header, split_panel_with_header,
        wrapped_lines_height,
    },
};

mod keyboard;
mod mouse;
mod render_modals;
mod render_panels;

pub(super) struct TuiState {
    pub(super) app: App,
    pub(super) shell_name: String,
    pub(super) main_pty: PtySession,
    pub(super) remote_pty: Option<PtySession>,
    pub(super) remote_last_size: (u16, u16),
    pub(super) agent_pty: Option<PtySession>,
    pub(super) agent_last_size: (u16, u16),
    pub(super) files_area: Rect,
    pub(super) files_list_area: Rect,
    pub(super) branch_diff_files_area: Rect,
    pub(super) branch_diff_list_area: Rect,
    pub(super) branch_diff_pane_area: Rect,
    pub(super) branch_diff_body_area: Rect,
    pub(super) commit_detail_meta_area: Rect,
    pub(super) commit_detail_body_area: Rect,
    pub(super) markdown_preview_body_area: Rect,
    pub(super) markdown_preview_files_list_area: Rect,
    pub(super) markdown_preview_summary_list_area: Rect,
    pub(super) files_open_hit: Rect,
    pub(super) history_area: Rect,
    pub(super) history_list_area: Rect,
    pub(super) history_row_items: Vec<usize>,
    pub(super) history_open_hit: Rect,
    pub(super) diff_area: Rect,
    pub(super) diff_body_area: Rect,
    pub(super) term_area: Rect,
    pub(super) term_body_area: Rect,
    pub(super) local_term_external_hit: Rect,
    pub(super) remote_term_area: Rect,
    pub(super) remote_body_area: Rect,
    pub(super) minimized_term_tab_area: Rect,
    pub(super) remote_exit_hit: Rect,
    pub(super) remote_host_hits: Vec<(Rect, RemoteHostHit)>,
    pub(super) agent_area: Rect,
    pub(super) agent_body_area: Rect,
    pub(super) agent_passthrough_hit: Rect,
    pub(super) status_passthrough_hit: Rect,
    pub(super) status_update_hit: Rect,
    pub(super) commit_push_checkbox_hit: Rect,
    pub(super) commit_input_area: Rect,
    pub(super) commit_input_scroll_y: usize,
    pub(super) push_force_checkbox_hit: Rect,
    pub(super) tag_push_checkbox_hit: Rect,
    pub(super) tag_name_field_hit: Rect,
    pub(super) tag_name_input_area: Rect,
    pub(super) tag_name_scroll_x: usize,
    pub(super) tag_message_field_hit: Rect,
    pub(super) tag_message_input_area: Rect,
    pub(super) tag_message_scroll_x: usize,
    pub(super) agent_quick_hits: Vec<(Rect, Option<usize>)>,
    pub(super) agent_queue_area: Rect,
    pub(super) agent_queue_list_area: Rect,
    pub(super) agent_queue_item_heights: Vec<u16>,
    pub(super) editor_inner_area: Rect,
    pub(super) last_selected_text: Option<String>,
    pub(super) last_frame_buffer: Option<ratatui::buffer::Buffer>,
    pub(super) last_left_click: Option<ClickTracker>,
    pub(super) editor_double_click_active: bool,
    pub(super) commit_double_click_active: bool,
    pub(super) needs_redraw: bool,
}

pub fn run_tui(cli: CliArgs) -> Result<(), Box<dyn std::error::Error>> {
    let has_explicit_startup_dir = apply_startup_dir(cli.startup_dir);
    let mut app = App::new();
    app.maybe_start_startup_update_check();
    let recents_opened =
        app.maybe_open_startup_recents_modal(has_explicit_startup_dir, cli.recents_override);
    if !recents_opened {
        app.maybe_hint_add_current_project();
        app.maybe_queue_auto_launch_agent(std::env::current_dir().ok(), false);
    }

    // Start PTY with the system's default shell
    let shell_cmd = default_shell();
    let shell_name = shell_display_name(&shell_cmd);
    let main_pty = PtySession::spawn(None, (12, 120))?;
    let remote_pty: Option<PtySession> = None;
    let remote_last_size = (12u16, 60u16);
    let agent_pty: Option<PtySession> = None;
    let agent_last_size = (24u16, 40u16);

    let mut git_watcher = start_git_watcher();
    let mut pending_git_refresh: Option<Instant> = None;
    let mut pending_worktree_sync: Option<PathBuf> = None;

    let mut terminal = ratatui::init();
    struct TerminalCleanupGuard;
    impl Drop for TerminalCleanupGuard {
        fn drop(&mut self) {
            let mut stdout = std::io::stdout();
            let _ = execute!(
                stdout,
                DisableMouseCapture,
                DisableFocusChange,
                DisableBracketedPaste,
                SetTitle("")
            );
            ratatui::restore();
            let _ = stdout.flush();
        }
    }
    let _cleanup_guard = TerminalCleanupGuard;
    let term_signal = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        for sig in [
            signal_hook::consts::SIGINT,
            signal_hook::consts::SIGTERM,
            signal_hook::consts::SIGHUP,
        ] {
            let _ = signal_hook::flag::register(sig, Arc::clone(&term_signal));
        }
    }
    execute!(std::io::stdout(), EnableFocusChange, EnableBracketedPaste)?;
    let mut last_title_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut last_terminal_title = String::new();
    let mut last_mouse_enabled = app.mouse_enabled;
    apply_terminal_title(
        &resolve_repo_root_from(&last_title_dir),
        &mut last_terminal_title,
    );
    if app.mouse_enabled {
        execute!(std::io::stdout(), EnableMouseCapture)?;
    }
    let mut tui = TuiState {
        app,
        shell_name,
        main_pty,
        remote_pty,
        remote_last_size,
        agent_pty,
        agent_last_size,
        files_area: Rect::default(),
        files_list_area: Rect::default(),
        branch_diff_files_area: Rect::default(),
        branch_diff_list_area: Rect::default(),
        branch_diff_pane_area: Rect::default(),
        branch_diff_body_area: Rect::default(),
        commit_detail_meta_area: Rect::default(),
        commit_detail_body_area: Rect::default(),
        markdown_preview_body_area: Rect::default(),
        markdown_preview_files_list_area: Rect::default(),
        markdown_preview_summary_list_area: Rect::default(),
        files_open_hit: Rect::default(),
        history_area: Rect::default(),
        history_list_area: Rect::default(),
        history_row_items: Vec::new(),
        history_open_hit: Rect::default(),
        diff_area: Rect::default(),
        diff_body_area: Rect::default(),
        term_area: Rect::default(),
        term_body_area: Rect::default(),
        local_term_external_hit: Rect::default(),
        remote_term_area: Rect::default(),
        remote_body_area: Rect::default(),
        minimized_term_tab_area: Rect::default(),
        remote_exit_hit: Rect::default(),
        remote_host_hits: Vec::new(),
        agent_area: Rect::default(),
        agent_body_area: Rect::default(),
        agent_passthrough_hit: Rect::default(),
        status_passthrough_hit: Rect::default(),
        status_update_hit: Rect::default(),
        commit_push_checkbox_hit: Rect::default(),
        commit_input_area: Rect::default(),
        commit_input_scroll_y: 0,
        push_force_checkbox_hit: Rect::default(),
        tag_push_checkbox_hit: Rect::default(),
        tag_name_field_hit: Rect::default(),
        tag_name_input_area: Rect::default(),
        tag_name_scroll_x: 0,
        tag_message_field_hit: Rect::default(),
        tag_message_input_area: Rect::default(),
        tag_message_scroll_x: 0,
        agent_quick_hits: Vec::new(),
        agent_queue_area: Rect::default(),
        agent_queue_list_area: Rect::default(),
        agent_queue_item_heights: Vec::new(),
        editor_inner_area: Rect::default(),
        last_selected_text: None,
        last_frame_buffer: None,
        last_left_click: None,
        editor_double_click_active: false,
        commit_double_click_active: false,
        needs_redraw: true,
    };
    let mut last_main_seq = tui.main_pty.output_seq();
    let mut last_cwd_check = Instant::now();
    let mut pending_cwd_check: Option<std::sync::mpsc::Receiver<Option<PathBuf>>> = None;
    let mut last_draw_main_seq = last_main_seq;
    let mut last_draw_remote_seq = 0u64;
    let mut last_draw_agent_seq = 0u64;
    let mut last_editor_cursor_visible: Option<bool> = None;
    let mut last_agent_done_blink = false;
    loop {
        if term_signal.load(Ordering::Relaxed) || tui.main_pty.has_exited() {
            break;
        }
        let main_seq = tui.main_pty.output_seq();
        if tui.app.poll_pending_git_cmd() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_git_commit() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_git_revert() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_git_reset() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_git_tag() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_worktree_delete() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_worktree_list() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_git_refresh() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_history_load() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_diff_load() {
            tui.needs_redraw = true;
        }
        if tui.app.poll_pending_update_check() {
            tui.needs_redraw = true;
        }
        if main_seq != last_draw_main_seq {
            tui.needs_redraw = true;
        }
        if let Some(rx) = pending_cwd_check.take() {
            match rx.try_recv() {
                Ok(Some(cwd)) => {
                    if tui.app.sync_terminal_cwd(cwd) {
                        drop(git_watcher.take());
                        git_watcher = start_git_watcher();
                        pending_git_refresh = None;
                        tui.needs_redraw = true;
                    }
                }
                Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    pending_cwd_check = Some(rx);
                }
            }
        }
        if pending_cwd_check.is_none()
            && main_seq != last_main_seq
            && last_cwd_check.elapsed() >= Duration::from_millis(400)
        {
            last_main_seq = main_seq;
            last_cwd_check = Instant::now();
            if let Some(pid) = tui.main_pty.child.process_id() {
                let (tx, rx) = std::sync::mpsc::channel();
                pending_cwd_check = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(process_cwd(pid));
                });
            }
        }
        if let Some(ref mut pty) = tui.remote_pty {
            if pty.output_seq() != last_draw_remote_seq {
                tui.needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                let code = status.exit_code();
                if tui.app.remote_term_state == RemoteTermState::Local {
                    tui.app.remote_term_state = RemoteTermState::Selecting;
                    tui.app.status_msg = format!("Auxiliary local terminal exited (exit {code})");
                } else {
                    let host = match &tui.app.remote_term_state {
                        RemoteTermState::Connected { host } => host.clone(),
                        _ => "remote".to_string(),
                    };
                    tui.app.remote_term_state = RemoteTermState::Exited {
                        host: host.clone(),
                        code,
                    };
                    tui.app.status_msg = format!("SSH {host} disconnected (exit {code})");
                }
                tui.remote_pty = None;
                tui.needs_redraw = true;
            }
        }
        if tui.app.remote_pending_disconnect {
            tui.app.remote_pending_disconnect = false;
            let was_local = tui.app.remote_term_state == RemoteTermState::Local;
            if let Some(mut pty) = tui.remote_pty.take() {
                pty.kill();
                tui.app.status_msg = if was_local {
                    "Returned to remote host selector".into()
                } else {
                    "Remote terminal disconnected".into()
                };
            }
            tui.app.remote_term_state = RemoteTermState::Selecting;
            tui.app.remote_error = None;
            tui.needs_redraw = true;
        }
        if tui.app.remote_pending_local {
            tui.app.remote_pending_local = false;
            tui.needs_redraw = true;
            if let Some(mut old) = tui.remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_in_dir(
                None,
                tui.remote_last_size,
                tui.app.local_term_cwd.as_deref(),
            ) {
                Ok(pty) => {
                    tui.remote_pty = Some(pty);
                    tui.app.remote_term_state = RemoteTermState::Local;
                    tui.app.remote_error = None;
                    tui.app.status_msg =
                        format!("Auxiliary local terminal started ({})", tui.shell_name);
                }
                Err(err) => {
                    tui.app.remote_term_state = RemoteTermState::Selecting;
                    tui.app.remote_error = Some(format!("Failed to launch local shell: {err}"));
                    tui.app.status_msg = format!("Failed to launch local shell: {err}");
                }
            }
        }
        if let Some(host) = tui.app.remote_pending_connect.take() {
            tui.needs_redraw = true;
            if let Some(mut old) = tui.remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_ssh(&host, tui.remote_last_size) {
                Ok(pty) => {
                    tui.remote_pty = Some(pty);
                    tui.app.remote_term_state = RemoteTermState::Connected { host: host.clone() };
                    tui.app.remote_error = None;
                    tui.app.status_msg = format!("Connected SSH: {host}");
                }
                Err(err) => {
                    tui.app.remote_term_state = RemoteTermState::Selecting;
                    tui.app.remote_error = Some(format!("Failed to launch ssh {host}: {err}"));
                    tui.app.status_msg = format!("Failed to launch ssh {host}: {err}");
                }
            }
        }
        if let Some(cmd) = tui.app.terminal_pending_command.take() {
            tui.needs_redraw = true;
            match tui.app.focus {
                Focus::Term => {
                    tui.main_pty.write_command(&cmd);
                    tui.app.status_msg = format!("Ran in local terminal: {cmd}");
                }
                Focus::RemoteTerm => {
                    if let Some(ref mut pty) = tui.remote_pty {
                        pty.write_command(&cmd);
                        tui.app.status_msg = format!("Ran in remote terminal: {cmd}");
                    } else {
                        tui.app.status_msg = "Remote terminal is not connected".into();
                    }
                }
                _ => {
                    tui.app.status_msg = "Focus a terminal to run terminal commands".into();
                }
            }
        }
        if let Some(ref mut pty) = tui.agent_pty {
            if pty.output_seq() != last_draw_agent_seq {
                tui.needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                tui.needs_redraw = true;
                let launcher_label = tui
                    .app
                    .agent_active_launcher
                    .and_then(|i| tui.app.settings.agent_launchers.get(i))
                    .map(|l| format!("{} ({})", l.name, l.command))
                    .unwrap_or_else(|| "Agent command".to_string());
                if status.success() {
                    tui.app.agent_error = None;
                    tui.app.status_msg = format!("{launcher_label} exited");
                } else {
                    let output = pty.collect_output_summary();
                    let code = status.exit_code();
                    let detail = if output.is_empty() {
                        format!("{launcher_label} failed (exit code {code})")
                    } else {
                        format!("{launcher_label} failed (exit code {code}):\n{output}")
                    };
                    let first_line = output
                        .lines()
                        .find(|l| !l.trim().is_empty())
                        .map(str::trim)
                        .unwrap_or("");
                    tui.app.status_msg = if first_line.is_empty() {
                        format!("{launcher_label} failed (exit code {code})")
                    } else {
                        format!("Error: {first_line}")
                    };
                    tui.app.agent_error = Some(detail);
                }
                tui.agent_pty = None;
                tui.app.agent_active_launcher = None;
                tui.app.agent_launch_cwd = None;
                tui.app.agent_passthrough = false;
                tui.app.clear_agent_turn_pending();
                if !tui.app.window_focused {
                    tui.app.agent_done_notify = true;
                    tui.app.agent_done_at = Some(Instant::now());
                    let _ = std::io::stdout().write_all(b"\x07");
                    let _ = std::io::stdout().flush();
                }
            }
        }
        if tui.app.agent_pending_stop {
            tui.app.agent_pending_stop = false;
            tui.needs_redraw = true;
            if let Some(mut pty) = tui.agent_pty.take() {
                pty.kill();
                tui.app.agent_active_launcher = None;
                tui.app.agent_launch_cwd = None;
                tui.app.agent_passthrough = false;
                tui.app.clear_agent_done_notify();
                tui.app.clear_agent_turn_pending();
                if tui.app.agent_error.is_none() {
                    tui.app.status_msg = "Agent command stopped".into();
                }
            }
        }
        if let Some((idx, resume_override)) = tui.app.agent_pending_launch.take() {
            let pending_cwd = tui.app.agent_pending_launch_cwd.take();
            tui.needs_redraw = true;
            if let Some(launcher) = tui.app.settings.agent_launchers.get(idx).cloned() {
                if let Some(mut old) = tui.agent_pty.take() {
                    old.kill();
                }
                let launch_cwd = pending_cwd
                    .or_else(|| tui.main_pty.current_cwd())
                    .or_else(|| std::env::current_dir().ok());
                if let Some(ref cwd) = launch_cwd {
                    tui.app.local_term_cwd = Some(cwd.clone());
                }
                let resume_last = resume_override.unwrap_or(launcher.auto_resume);
                let launch_cmd = resolve_agent_launch_command(&launcher.command, resume_last);
                let spawn_size = if let Ok(term_size) = terminal.size() {
                    let w_pct = launcher
                        .width_percent
                        .unwrap_or(tui.app.settings.agent_panel_width_percent);
                    let cols = compute_agent_panel_body_width(
                        term_size.width,
                        w_pct,
                        tui.app.settings.agent_panel_position,
                    );
                    let rows = term_size.height.saturating_sub(2).max(1);
                    (rows, cols)
                } else {
                    tui.agent_last_size
                };
                match PtySession::spawn_in_dir(Some(&launch_cmd), spawn_size, launch_cwd.as_deref())
                {
                    Ok(pty) => {
                        tui.agent_pty = Some(pty);
                        tui.app.agent_active_launcher = Some(idx);
                        tui.app.agent_launch_cwd = launch_cwd;
                        tui.app.agent_error = None;
                        tui.app.clear_agent_done_notify();
                        tui.app.clear_agent_turn_pending();
                        tui.app.set_agent_launch_status(&launcher.name, &launch_cmd);
                    }
                    Err(err) => {
                        tui.app.agent_active_launcher = None;
                        tui.app.agent_launch_cwd = None;
                        tui.app.clear_agent_done_notify();
                        tui.app.clear_agent_turn_pending();
                        tui.app.agent_error = Some(format!(
                            "Failed to launch {} ({}):\n{err}",
                            launcher.name, launch_cmd
                        ));
                        tui.app.status_msg = format!("Failed to launch {}: {err}", launcher.name);
                    }
                }
            }
        }
        if let Some(pending) = tui.app.agent_queue_pending_send.take() {
            tui.needs_redraw = true;
            if let Some(ref mut pty) = tui.agent_pty {
                if pending.submit {
                    pty.write_command(&pending.text);
                    tui.app.clear_agent_done_notify();
                    tui.app
                        .note_agent_turn_submitted(Instant::now(), pty.output_seq());
                } else {
                    pty.write_paste(&pending.text);
                    tui.app.clear_agent_done_notify();
                }
                let preview: String = pending.text.chars().take(40).collect();
                let ellipsis = if pending.text.chars().count() > 40 {
                    "…"
                } else {
                    ""
                };
                tui.app.status_msg = if pending.submit {
                    format!("Sent to agent: {preview}{ellipsis}")
                } else {
                    format!("Inserted into agent: {preview}{ellipsis}")
                };
            } else {
                tui.app.agent_queue.insert(0, pending.text);
                tui.app.agent_queue_selected = 0;
                tui.app.persist_agent_queue();
                tui.app.status_msg = "No active agent running (start an agent first)".into();
            }
        }
        if let Some(ref pty) = tui.agent_pty {
            let bel = pty.take_bel_seen();
            let (finished, notified) =
                tui.app
                    .poll_agent_turn_finished(bel, pty.output_seq(), Instant::now());
            if finished {
                let agent_name = tui
                    .app
                    .agent_active_launcher
                    .and_then(|i| tui.app.settings.agent_launchers.get(i))
                    .map(|l| l.name.as_str())
                    .unwrap_or("Agent");
                tui.app.status_msg = format!("{agent_name} finished");
                tui.needs_redraw = true;
            }
            if notified {
                let _ = std::io::stdout().write_all(b"\x07");
                let _ = std::io::stdout().flush();
                tui.needs_redraw = true;
            }
        }
        if let Some(_switched_root) = pending_worktree_sync.take() {
            drop(git_watcher.take());
            git_watcher = start_git_watcher();
            pending_git_refresh = None;
            if let Some(status_msg) = tui.app.pending_worktree_refresh.take() {
                tui.app.start_git_refresh_async(true, Some(status_msg));
            }
            tui.needs_redraw = true;
        }
        if let Some(new_root) = tui.app.pending_worktree_cd.take() {
            tui.main_pty.send_cd(&new_root);
            tui.app.local_term_cwd = Some(new_root.clone());
            pending_worktree_sync = Some(new_root);
            tui.needs_redraw = true;
        }
        if let Some((_, ref dirty)) = git_watcher {
            if dirty.swap(false, Ordering::Relaxed) {
                pending_git_refresh = Some(Instant::now());
            }
            if let Some(since) = pending_git_refresh
                && since.elapsed() >= Duration::from_millis(200)
            {
                pending_git_refresh = None;
                tui.app.start_git_refresh_async(false, None);
            }
        }

        let editor_cursor_visible = if tui.app.editing_file.is_some() {
            Some(tui.app.editor_cursor_blink.elapsed().as_millis() % 1000 < 530)
        } else {
            None
        };
        if editor_cursor_visible != last_editor_cursor_visible {
            tui.needs_redraw = true;
        }
        let agent_done_blink = tui.app.should_blink_agent_done(Instant::now());
        if agent_done_blink != last_agent_done_blink {
            tui.needs_redraw = true;
        }
        if tui.app.clear_expired_copy_flash(Instant::now()) {
            tui.needs_redraw = true;
        }

        if tui.needs_redraw {
            tui.needs_redraw = false;
            last_draw_main_seq = tui.main_pty.output_seq();
            last_draw_remote_seq = tui.remote_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
            last_draw_agent_seq = tui.agent_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
            last_editor_cursor_visible = editor_cursor_visible;
            last_agent_done_blink = agent_done_blink;
            let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            if current_dir != last_title_dir {
                last_title_dir = current_dir;
                apply_terminal_title(
                    &resolve_repo_root_from(&last_title_dir),
                    &mut last_terminal_title,
                );
            }
            if tui.app.mouse_enabled != last_mouse_enabled {
                last_mouse_enabled = tui.app.mouse_enabled;
                if last_mouse_enabled {
                    let _ = execute!(std::io::stdout(), EnableMouseCapture);
                } else {
                    let _ = execute!(std::io::stdout(), DisableMouseCapture);
                }
            }
            terminal.draw(|f| {
                let base_style = tui.draw_main_panels(f);
                tui.draw_modals(f, base_style);
            })?;
        }

        let poll_timeout = if pending_worktree_sync.is_some() {
            Duration::from_millis(0)
        } else {
            Duration::from_millis(30)
        };
        let polled = match event::poll(poll_timeout) {
            Ok(ready) => ready,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                if term_signal.load(Ordering::Relaxed) {
                    break;
                }
                false
            }
            Err(err) => return Err(err.into()),
        };
        if polled {
            match event::read()? {
                Event::Mouse(mouse) => tui.handle_mouse_event(mouse),
                Event::Key(key) => {
                    if tui.handle_key_event(key) {
                        break;
                    }
                }
                Event::Paste(text) => tui.handle_paste_event(text),
                Event::FocusGained => {
                    tui.app.window_focused = true;
                    tui.app.clear_agent_done_notify();
                    tui.needs_redraw = true;
                }
                Event::FocusLost => {
                    tui.app.window_focused = false;
                    tui.needs_redraw = true;
                }
                Event::Resize(_, _) => {
                    tui.needs_redraw = true;
                }
            }
        }
    }

    tui.app.persist_current_folder_as_last_on_exit();
    drop(_cleanup_guard);
    Ok(())
}
