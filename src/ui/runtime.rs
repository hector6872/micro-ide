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
    markdown::{highlight_markdown_line, is_markdown_path, md_span_width, resolve_markdown_link_path},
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

pub fn run_tui(cli: CliArgs) -> Result<(), Box<dyn std::error::Error>> {
    let has_explicit_startup_dir = apply_startup_dir(cli.startup_dir);
    let mut app = App::new();
    let recents_opened =
        app.maybe_open_startup_recents_modal(has_explicit_startup_dir, cli.recents_override);
    if !recents_opened {
        app.maybe_hint_add_current_project();
        app.maybe_queue_auto_launch_agent(std::env::current_dir().ok(), false);
    }

    // Start PTY with the system's default shell
    let shell_cmd = default_shell();
    let shell_name = shell_display_name(&shell_cmd);
    let mut main_pty = PtySession::spawn(None, (12, 120))?;
    let mut remote_pty: Option<PtySession> = None;
    let mut remote_last_size = (12u16, 60u16);
    let mut agent_pty: Option<PtySession> = None;
    let mut agent_last_size = (24u16, 40u16);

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
    let mut files_area = Rect::default();
    let mut files_list_area = Rect::default();
    let mut branch_diff_files_area = Rect::default();
    let mut branch_diff_list_area = Rect::default();
    let mut branch_diff_pane_area = Rect::default();
    let mut branch_diff_body_area = Rect::default();
    let mut commit_detail_meta_area = Rect::default();
    let mut commit_detail_body_area = Rect::default();
    let mut markdown_preview_body_area = Rect::default();
    let mut markdown_preview_files_list_area = Rect::default();
    let mut markdown_preview_summary_list_area = Rect::default();
    let mut files_open_hit = Rect::default();
    let mut history_area = Rect::default();
    let mut history_list_area = Rect::default();
    let mut history_row_items: Vec<usize> = Vec::new();
    let mut history_open_hit = Rect::default();
    let mut diff_area = Rect::default();
    let mut diff_body_area = Rect::default();
    let mut term_area = Rect::default();
    let mut term_body_area = Rect::default();
    let mut local_term_external_hit = Rect::default();
    let mut remote_term_area = Rect::default();
    let mut remote_body_area = Rect::default();
    let mut minimized_term_tab_area = Rect::default();
    let mut remote_exit_hit = Rect::default();
    let mut remote_host_hits: Vec<(Rect, RemoteHostHit)> = Vec::new();
    let mut agent_area = Rect::default();
    let mut agent_body_area = Rect::default();
    let mut agent_passthrough_hit = Rect::default();
    let mut status_passthrough_hit = Rect::default();
    let mut commit_push_checkbox_hit = Rect::default();
    let mut commit_input_area = Rect::default();
    let mut commit_input_scroll_y: usize = 0;
    let mut push_force_checkbox_hit = Rect::default();
    let mut tag_push_checkbox_hit = Rect::default();
    let mut tag_name_field_hit = Rect::default();
    let mut tag_name_input_area = Rect::default();
    let mut tag_name_scroll_x: usize = 0;
    let mut tag_message_field_hit = Rect::default();
    let mut tag_message_input_area = Rect::default();
    let mut tag_message_scroll_x: usize = 0;
    let mut agent_quick_hits: Vec<(Rect, Option<usize>)> = Vec::new();
    let mut agent_queue_area = Rect::default();
    let mut agent_queue_list_area = Rect::default();
    let mut agent_queue_item_heights: Vec<u16> = Vec::new();
    let mut editor_inner_area = Rect::default();
    let mut last_selected_text: Option<String> = None;
    let mut last_frame_buffer: Option<ratatui::buffer::Buffer> = None;
    let mut last_left_click: Option<ClickTracker> = None;
    let mut editor_double_click_active = false;
    let mut commit_double_click_active = false;
    let mut last_main_seq = main_pty.output_seq();
    let mut last_cwd_check = Instant::now();
    let mut pending_cwd_check: Option<std::sync::mpsc::Receiver<Option<PathBuf>>> = None;
    let mut needs_redraw = true;
    let mut last_draw_main_seq = last_main_seq;
    let mut last_draw_remote_seq = 0u64;
    let mut last_draw_agent_seq = 0u64;
    let mut last_editor_cursor_visible: Option<bool> = None;
    let mut last_agent_done_blink = false;
    loop {
        if term_signal.load(Ordering::Relaxed) || main_pty.has_exited() {
            break;
        }
        let main_seq = main_pty.output_seq();
        if app.poll_pending_git_cmd() {
            needs_redraw = true;
        }
        if app.poll_pending_git_commit() {
            needs_redraw = true;
        }
        if app.poll_pending_git_revert() {
            needs_redraw = true;
        }
        if app.poll_pending_git_reset() {
            needs_redraw = true;
        }
        if app.poll_pending_git_tag() {
            needs_redraw = true;
        }
        if app.poll_pending_worktree_delete() {
            needs_redraw = true;
        }
        if app.poll_pending_worktree_list() {
            needs_redraw = true;
        }
        if app.poll_pending_git_refresh() {
            needs_redraw = true;
        }
        if app.poll_pending_history_load() {
            needs_redraw = true;
        }
        if app.poll_pending_diff_load() {
            needs_redraw = true;
        }
        if main_seq != last_draw_main_seq {
            needs_redraw = true;
        }
        if let Some(rx) = pending_cwd_check.take() {
            match rx.try_recv() {
                Ok(Some(cwd)) => {
                    if app.sync_terminal_cwd(cwd) {
                        drop(git_watcher.take());
                        git_watcher = start_git_watcher();
                        pending_git_refresh = None;
                        needs_redraw = true;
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
            if let Some(pid) = main_pty.child.process_id() {
                let (tx, rx) = std::sync::mpsc::channel();
                pending_cwd_check = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(process_cwd(pid));
                });
            }
        }
        if let Some(ref mut pty) = remote_pty {
            if pty.output_seq() != last_draw_remote_seq {
                needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                let code = status.exit_code();
                if app.remote_term_state == RemoteTermState::Local {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.status_msg = format!("Auxiliary local terminal exited (exit {code})");
                } else {
                    let host = match &app.remote_term_state {
                        RemoteTermState::Connected { host } => host.clone(),
                        _ => "remote".to_string(),
                    };
                    app.remote_term_state = RemoteTermState::Exited {
                        host: host.clone(),
                        code,
                    };
                    app.status_msg = format!("SSH {host} disconnected (exit {code})");
                }
                remote_pty = None;
                needs_redraw = true;
            }
        }
        if app.remote_pending_disconnect {
            app.remote_pending_disconnect = false;
            let was_local = app.remote_term_state == RemoteTermState::Local;
            if let Some(mut pty) = remote_pty.take() {
                pty.kill();
                app.status_msg = if was_local {
                    "Returned to remote host selector".into()
                } else {
                    "Remote terminal disconnected".into()
                };
            }
            app.remote_term_state = RemoteTermState::Selecting;
            app.remote_error = None;
            needs_redraw = true;
        }
        if app.remote_pending_local {
            app.remote_pending_local = false;
            needs_redraw = true;
            if let Some(mut old) = remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_in_dir(None, remote_last_size, app.local_term_cwd.as_deref()) {
                Ok(pty) => {
                    remote_pty = Some(pty);
                    app.remote_term_state = RemoteTermState::Local;
                    app.remote_error = None;
                    app.status_msg = format!("Auxiliary local terminal started ({shell_name})");
                }
                Err(err) => {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.remote_error = Some(format!("Failed to launch local shell: {err}"));
                    app.status_msg = format!("Failed to launch local shell: {err}");
                }
            }
        }
        if let Some(host) = app.remote_pending_connect.take() {
            needs_redraw = true;
            if let Some(mut old) = remote_pty.take() {
                old.kill();
            }
            match PtySession::spawn_ssh(&host, remote_last_size) {
                Ok(pty) => {
                    remote_pty = Some(pty);
                    app.remote_term_state = RemoteTermState::Connected { host: host.clone() };
                    app.remote_error = None;
                    app.status_msg = format!("Connected SSH: {host}");
                }
                Err(err) => {
                    app.remote_term_state = RemoteTermState::Selecting;
                    app.remote_error = Some(format!("Failed to launch ssh {host}: {err}"));
                    app.status_msg = format!("Failed to launch ssh {host}: {err}");
                }
            }
        }
        if let Some(cmd) = app.terminal_pending_command.take() {
            needs_redraw = true;
            match app.focus {
                Focus::Term => {
                    main_pty.write_command(&cmd);
                    app.status_msg = format!("Ran in local terminal: {cmd}");
                }
                Focus::RemoteTerm => {
                    if let Some(ref mut pty) = remote_pty {
                        pty.write_command(&cmd);
                        app.status_msg = format!("Ran in remote terminal: {cmd}");
                    } else {
                        app.status_msg = "Remote terminal is not connected".into();
                    }
                }
                _ => {
                    app.status_msg = "Focus a terminal to run terminal commands".into();
                }
            }
        }
        if let Some(ref mut pty) = agent_pty {
            if pty.output_seq() != last_draw_agent_seq {
                needs_redraw = true;
            }
            if let Some(status) = pty.try_wait_exit() {
                needs_redraw = true;
                let launcher_label = app
                    .agent_active_launcher
                    .and_then(|i| app.settings.agent_launchers.get(i))
                    .map(|l| format!("{} ({})", l.name, l.command))
                    .unwrap_or_else(|| "Agent command".to_string());
                if status.success() {
                    app.agent_error = None;
                    app.status_msg = format!("{launcher_label} exited");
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
                    app.status_msg = if first_line.is_empty() {
                        format!("{launcher_label} failed (exit code {code})")
                    } else {
                        format!("Error: {first_line}")
                    };
                    app.agent_error = Some(detail);
                }
                agent_pty = None;
                app.agent_active_launcher = None;
                app.agent_launch_cwd = None;
                app.agent_passthrough = false;
                app.clear_agent_turn_pending();
                if !app.window_focused {
                    app.agent_done_notify = true;
                    app.agent_done_at = Some(Instant::now());
                    let _ = std::io::stdout().write_all(b"\x07");
                    let _ = std::io::stdout().flush();
                }
            }
        }
        if app.agent_pending_stop {
            app.agent_pending_stop = false;
            needs_redraw = true;
            if let Some(mut pty) = agent_pty.take() {
                pty.kill();
                app.agent_active_launcher = None;
                app.agent_launch_cwd = None;
                app.agent_passthrough = false;
                app.clear_agent_done_notify();
                app.clear_agent_turn_pending();
                if app.agent_error.is_none() {
                    app.status_msg = "Agent command stopped".into();
                }
            }
        }
        if let Some((idx, resume_override)) = app.agent_pending_launch.take() {
            let pending_cwd = app.agent_pending_launch_cwd.take();
            needs_redraw = true;
            if let Some(launcher) = app.settings.agent_launchers.get(idx).cloned() {
                if let Some(mut old) = agent_pty.take() {
                    old.kill();
                }
                let launch_cwd = pending_cwd
                    .or_else(|| main_pty.current_cwd())
                    .or_else(|| std::env::current_dir().ok());
                if let Some(ref cwd) = launch_cwd {
                    app.local_term_cwd = Some(cwd.clone());
                }
                let resume_last = resume_override.unwrap_or(launcher.auto_resume);
                let launch_cmd = resolve_agent_launch_command(&launcher.command, resume_last);
                let spawn_size = if let Ok(term_size) = terminal.size() {
                    let w_pct = launcher
                        .width_percent
                        .unwrap_or(app.settings.agent_panel_width_percent);
                    let cols = compute_agent_panel_body_width(
                        term_size.width,
                        w_pct,
                        app.settings.agent_panel_position,
                    );
                    let rows = term_size.height.saturating_sub(2).max(1);
                    (rows, cols)
                } else {
                    agent_last_size
                };
                match PtySession::spawn_in_dir(Some(&launch_cmd), spawn_size, launch_cwd.as_deref())
                {
                    Ok(pty) => {
                        agent_pty = Some(pty);
                        app.agent_active_launcher = Some(idx);
                        app.agent_launch_cwd = launch_cwd;
                        app.agent_error = None;
                        app.clear_agent_done_notify();
                        app.clear_agent_turn_pending();
                        app.set_agent_launch_status(&launcher.name, &launch_cmd);
                    }
                    Err(err) => {
                        app.agent_active_launcher = None;
                        app.agent_launch_cwd = None;
                        app.clear_agent_done_notify();
                        app.clear_agent_turn_pending();
                        app.agent_error = Some(format!(
                            "Failed to launch {} ({}):\n{err}",
                            launcher.name, launch_cmd
                        ));
                        app.status_msg = format!("Failed to launch {}: {err}", launcher.name);
                    }
                }
            }
        }
        if let Some(pending) = app.agent_queue_pending_send.take() {
            needs_redraw = true;
            if let Some(ref mut pty) = agent_pty {
                if pending.submit {
                    pty.write_command(&pending.text);
                    app.clear_agent_done_notify();
                    app.note_agent_turn_submitted(Instant::now(), pty.output_seq());
                } else {
                    pty.write_paste(&pending.text);
                    app.clear_agent_done_notify();
                }
                let preview: String = pending.text.chars().take(40).collect();
                let ellipsis = if pending.text.chars().count() > 40 {
                    "…"
                } else {
                    ""
                };
                app.status_msg = if pending.submit {
                    format!("Sent to agent: {preview}{ellipsis}")
                } else {
                    format!("Inserted into agent: {preview}{ellipsis}")
                };
            } else {
                app.agent_queue.insert(0, pending.text);
                app.agent_queue_selected = 0;
                app.persist_agent_queue();
                app.status_msg = "No active agent running (start an agent first)".into();
            }
        }
        if let Some(ref pty) = agent_pty {
            let bel = pty.take_bel_seen();
            let (finished, notified) =
                app.poll_agent_turn_finished(bel, pty.output_seq(), Instant::now());
            if finished {
                let agent_name = app
                    .agent_active_launcher
                    .and_then(|i| app.settings.agent_launchers.get(i))
                    .map(|l| l.name.as_str())
                    .unwrap_or("Agent");
                app.status_msg = format!("{agent_name} finished");
                needs_redraw = true;
            }
            if notified {
                let _ = std::io::stdout().write_all(b"\x07");
                let _ = std::io::stdout().flush();
                needs_redraw = true;
            }
        }
        if let Some(_switched_root) = pending_worktree_sync.take() {
            drop(git_watcher.take());
            git_watcher = start_git_watcher();
            pending_git_refresh = None;
            if let Some(status_msg) = app.pending_worktree_refresh.take() {
                app.start_git_refresh_async(true, Some(status_msg));
            }
            needs_redraw = true;
        }
        if let Some(new_root) = app.pending_worktree_cd.take() {
            main_pty.send_cd(&new_root);
            app.local_term_cwd = Some(new_root.clone());
            pending_worktree_sync = Some(new_root);
            needs_redraw = true;
        }
        if let Some((_, ref dirty)) = git_watcher {
            if dirty.swap(false, Ordering::Relaxed) {
                pending_git_refresh = Some(Instant::now());
            }
            if let Some(since) = pending_git_refresh
                && since.elapsed() >= Duration::from_millis(200)
            {
                pending_git_refresh = None;
                app.start_git_refresh_async(false, None);
            }
        }

        let editor_cursor_visible = if app.editing_file.is_some() {
            Some(app.editor_cursor_blink.elapsed().as_millis() % 1000 < 530)
        } else {
            None
        };
        if editor_cursor_visible != last_editor_cursor_visible {
            needs_redraw = true;
        }
        let agent_done_blink = app.should_blink_agent_done(Instant::now());
        if agent_done_blink != last_agent_done_blink {
            needs_redraw = true;
        }
        if app.clear_expired_copy_flash(Instant::now()) {
            needs_redraw = true;
        }

        if needs_redraw {
            needs_redraw = false;
            last_draw_main_seq = main_pty.output_seq();
            last_draw_remote_seq = remote_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
            last_draw_agent_seq = agent_pty.as_ref().map(|p| p.output_seq()).unwrap_or(0);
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
            if app.mouse_enabled != last_mouse_enabled {
                last_mouse_enabled = app.mouse_enabled;
                if last_mouse_enabled {
                    let _ = execute!(std::io::stdout(), EnableMouseCapture);
                } else {
                    let _ = execute!(std::io::stdout(), DisableMouseCapture);
                }
            }
            terminal.draw(|f| {
            let base_style = Style::default()
                .bg(app.settings.theme.bg_color.into())
                .fg(app.settings.theme.fg_color.into());
            if app.settings.theme.bg_color != DomainColor::Reset
                || app.settings.theme.fg_color != DomainColor::Reset
            {
                f.render_widget(Block::default().style(base_style), f.area());
            }

            let root_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Fill(1),   // Main workspace (+ optional agent side panel)
                    Constraint::Length(1), // Bottom status & shortcuts bar
                ])
                .split(f.area());

            let (ide_area, opt_agent_area) = if app.agent_panel_open {
                let w = app.effective_agent_panel_width_percent();
                match app.settings.agent_panel_position {
                    AgentPanelPosition::Left => {
                        let h = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Percentage(w), Constraint::Fill(1)])
                            .split(root_rows[0]);
                        (h[1], Some(h[0]))
                    }
                    AgentPanelPosition::Right => {
                        let h = Layout::default()
                            .direction(Direction::Horizontal)
                            .constraints([Constraint::Fill(1), Constraint::Percentage(w)])
                            .split(root_rows[0]);
                        (h[0], Some(h[1]))
                    }
                }
            } else {
                (root_rows[0], None)
            };

            let main_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(app.settings.top_height_percent), // Top area: Files + History + Diff
                    Constraint::Fill(1),                                     // Bottom terminal
                ])
                .split(ide_area);

            // 1. Top columns
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(app.settings.sidebar_width_percent), // Left: Files + History
                    Constraint::Fill(1),                                        // Right: Git Diff
                ])
                .split(main_rows[0]);

            // Single vertical divider between left sidebar and diff
            let left_block = Block::default()
                .borders(Borders::RIGHT)
                .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                .padding(Padding::horizontal(1));
            let left_inner = left_block.inner(cols[0]);
            f.render_widget(left_block, cols[0]);

            let left_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(app.settings.files_height_percent), // Modified files
                    Constraint::Length(1),                                     // Breathing room
                    Constraint::Fill(1),                                       // History
                ])
                .split(left_inner);

            let diff_block = Block::default().padding(Padding::horizontal(1));
            let diff_inner = diff_block.inner(cols[1]);

            files_area = left_rows[0];
            history_area = left_rows[2];
            diff_area = cols[1];

            // Modified files panel
            let (files_header_row, files_parent_row, files_local_row, files_body) =
                files_panel_rows(left_rows[0], app.parent_diff_stats.is_some());

            let open_label = files_open_button_label(app.settings.open_folder_command.as_deref());
            let open_w = open_label.chars().count() as u16;
            if files_header_row.width >= open_w + 10 {
                let header_cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Fill(1), Constraint::Length(open_w)])
                    .split(files_header_row);
                split_panel_with_header(
                    f,
                    header_cols[0],
                    "FILES",
                    None,
                    app.focus == Focus::Files,
                    &app.settings.theme,
                );
                f.render_widget(
                    Paragraph::new(Span::styled(
                        open_label,
                        Style::default().fg(app.settings.theme.accent_color.into()),
                    )),
                    header_cols[1],
                );
                files_open_hit = header_cols[1];
            } else {
                split_panel_with_header(
                    f,
                    files_header_row,
                    "FILES",
                    None,
                    app.focus == Focus::Files,
                    &app.settings.theme,
                );
                files_open_hit = Rect::default();
            }
            if let Some(parent_row) = files_parent_row
                && let Some(ref parent_stats) = app.parent_diff_stats {
                    f.render_widget(
                        Paragraph::new(parent_summary_line(
                            parent_stats,
                            parent_row.width,
                            &app.settings.theme,
                        )),
                        parent_row,
                    );
                }
            if let Some(local_row) = files_local_row {
                f.render_widget(
                    Paragraph::new(files_summary_line(
                        app.files.len(),
                        app.files_diff_stats,
                        &app.settings.theme,
                    )),
                    local_row,
                );
            }
            let file_items: Vec<ListItem> = if app.files.is_empty() {
                vec![ListItem::new(Span::styled(
                    "  No changes",
                    Style::default().fg(app.settings.theme.muted_color.into()),
                ))]
            } else {
                app.files
                    .iter()
                    .enumerate()
                    .map(|(idx, entry)| {
                        let is_active_sel = app.focus == Focus::Files && idx == app.selected_file;
                        if is_active_sel {
                            ListItem::new(Line::from(format!(
                                "{} {} · +{} -{}",
                                entry.status.badge(),
                                entry.path,
                                entry.stats.insertions,
                                entry.stats.deletions
                            )))
                        } else {
                            let mut spans = vec![
                                Span::styled(
                                    entry.status.badge(),
                                    Style::default()
                                        .fg(entry.status.color(&app.settings.theme))
                                        .add_modifier(Modifier::BOLD),
                                ),
                                Span::raw(" "),
                                Span::raw(entry.path.as_str()),
                            ];
                            spans.extend(diff_stat_spans(entry.stats, &app.settings.theme));
                            ListItem::new(Line::from(spans))
                        }
                    })
                    .collect()
            };
            let files_widget = List::new(file_items)
                .highlight_style(if app.focus == Focus::Files {
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                })
                .highlight_symbol("› ");
            files_list_area = files_body;
            if app.files.is_empty() {
                app.files_list_state.select(None);
                *app.files_list_state.offset_mut() = 0;
            } else {
                app.files_list_state.select(Some(app.selected_file));
            }
            let mut files_state = to_ratatui_list_state(&app.files_list_state);
            f.render_stateful_widget(files_widget, files_body, &mut files_state);
            sync_from_ratatui_list_state(&mut app.files_list_state, &files_state);

            // History panel
            let history_title = if app.history_branch_only {
                "HISTORY (branch)"
            } else {
                "HISTORY"
            };
            let (history_header_row, history_body_full) = if left_rows[2].height >= 2 {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Fill(1)])
                    .split(left_rows[2]);
                (Some(rows[0]), rows[1])
            } else {
                (None, left_rows[2])
            };
            let history_open_label = "↗ Open";
            let history_open_w = history_open_label.chars().count() as u16;
            if let Some(header_row) = history_header_row {
                if header_row.width >= history_open_w + 10 {
                    let header_cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Fill(1), Constraint::Length(history_open_w)])
                        .split(header_row);
                    split_panel_with_header(
                        f,
                        header_cols[0],
                        history_title,
                        None,
                        app.focus == Focus::History,
                        &app.settings.theme,
                    );
                    f.render_widget(
                        Paragraph::new(Span::styled(
                            history_open_label,
                            Style::default().fg(app.settings.theme.accent_color.into()),
                        )),
                        header_cols[1],
                    );
                    history_open_hit = header_cols[1];
                } else {
                    split_panel_with_header(
                        f,
                        header_row,
                        history_title,
                        None,
                        app.focus == Focus::History,
                        &app.settings.theme,
                    );
                    history_open_hit = Rect::default();
                }
            } else {
                history_open_hit = Rect::default();
            }
            let (history_summary_row, history_body) = if history_body_full.height >= 2 {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(1), Constraint::Fill(1)])
                    .split(history_body_full);
                (Some(rows[0]), rows[1])
            } else {
                (None, history_body_full)
            };
            if let Some(summary_row) = history_summary_row {
                let noun = if app.history_branch_commit_count == 1 {
                    "commit"
                } else {
                    "commits"
                };
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        format!("  {} {noun}", app.history_branch_commit_count),
                        Style::default().fg(app.settings.theme.status_color.into()),
                    ))),
                    summary_row,
                );
            }
            app.history_viewport_height = history_body.height;
            history_list_area = history_body;
            let history_content_width = history_body.width.saturating_sub(2).max(1);
            let history_focused = app.focus == Focus::History;
            let mut history_item_heights = Vec::with_capacity(app.history.len());
            let history_items: Vec<ListItem> = app
                .history
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let item = if i == app.selected_history {
                        ListItem::new(format_history_selected_lines(
                            h,
                            &app.settings.theme,
                            history_content_width,
                            history_focused,
                        ))
                    } else {
                        ListItem::new(format_history_line(h, &app.settings.theme))
                    };
                    history_item_heights.push(item.height());
                    item
                })
                .collect();
            let history_widget = if history_focused {
                List::new(history_items)
                    .highlight_style(
                        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD),
                    )
                    .highlight_symbol("› ")
            } else {
                List::new(history_items).highlight_symbol("  ")
            };
            if app.history.is_empty() {
                app.history_list_state.select(None);
                *app.history_list_state.offset_mut() = 0;
            } else {
                app.history_list_state.select(Some(app.selected_history));
            }
            let mut history_state = to_ratatui_list_state(&app.history_list_state);
            f.render_stateful_widget(history_widget, history_body, &mut history_state);
            sync_from_ratatui_list_state(&mut app.history_list_state, &history_state);
            history_row_items = build_list_row_to_item_map(
                &history_item_heights,
                app.history_list_state.offset(),
                history_body.height,
            );

            // Git Diff panel
            let diff_title = diff_panel_title(app.settings.diff_ignore_whitespace, app.diff_wrap);
            let diff_body = split_panel_with_header(
                f,
                diff_inner,
                diff_title,
                None,
                app.focus == Focus::Diff,
                &app.settings.theme,
            );
            diff_body_area = diff_body;
            app.diff_viewport_height = diff_body.height;
            app.diff_viewport_width = diff_body.width;
            app.clamp_diff_scroll();
            let rendered_diff_lines = if app.diff_wrap {
                wrap_diff_lines(&app.diff_lines, diff_body.width)
            } else {
                app.diff_lines.clone()
            };
            let diff_widget = Paragraph::new(to_ratatui_lines(&rendered_diff_lines)).scroll((
                app.diff_scroll,
                if app.diff_wrap { 0 } else { app.diff_h_scroll },
            ));
            f.render_widget(diff_widget, diff_body);

            // 2. Integrated terminals (Local + Remote split 50/50, or maximized with bottom tab)
            let term_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                .padding(Padding::horizontal(1));
            let term_inner = term_block.inner(main_rows[1]);
            f.render_widget(term_block, main_rows[1]);

            remote_host_hits.clear();
            remote_exit_hit = Rect::default();
            local_term_external_hit = Rect::default();
            minimized_term_tab_area = Rect::default();
            let (opt_local_rect, opt_remote_rect) = match app.terminal_maximized {
                TerminalMaximized::None => {
                    let cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .split(term_inner);
                    term_area = cols[0];
                    remote_term_area = cols[1];
                    (Some(cols[0]), Some(cols[1]))
                }
                TerminalMaximized::Local => {
                    term_area = term_inner;
                    remote_term_area = Rect::default();
                    (Some(term_inner), None)
                }
                TerminalMaximized::Remote => {
                    term_area = Rect::default();
                    remote_term_area = term_inner;
                    (None, Some(term_inner))
                }
            };

            let remote_tab_title = match &app.remote_term_state {
                RemoteTermState::Connected { host } => format!("REMOTE · {host}"),
                RemoteTermState::Local => format!("AUX · {shell_name}"),
                RemoteTermState::Exited { host, .. } => format!("REMOTE · {host} (disconnected)"),
                RemoteTermState::Selecting | RemoteTermState::EnteringHost => {
                    "REMOTE · SSH".to_string()
                }
            };

            if let Some(local_rect) = opt_local_rect {
                let local_title = format!("LOCAL · {shell_name}");
                let min_tab = (app.terminal_maximized == TerminalMaximized::Local)
                    .then_some(remote_tab_title.as_str());
                let (term_body, min_hit, ext_hit) = render_terminal_header(
                    f,
                    local_rect,
                    &local_title,
                    app.focus == Focus::Term,
                    Some(("↗ External", app.settings.theme.accent_color.into())),
                    min_tab,
                    &app.settings.theme,
                );
                if min_hit.width > 0 {
                    minimized_term_tab_area = min_hit;
                }
                local_term_external_hit = ext_hit;
                term_body_area = term_body;
                render_pty_widget(
                    f,
                    term_body,
                    &mut main_pty,
                    app.focus == Focus::Term,
                    !app.has_modal_open(),
                    app.settings.theme.muted_color.into(),
                );
            } else {
                term_body_area = Rect::default();
            }

            remote_body_area = Rect::default();
            if let Some(remote_rect) = opt_remote_rect {
                let remote_inner = if app.terminal_maximized == TerminalMaximized::None {
                    let r_block = Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                        .padding(Padding::left(1));
                    let inner = r_block.inner(remote_rect);
                    f.render_widget(r_block, remote_rect);
                    inner
                } else {
                    remote_rect
                };

                let local_title = format!("LOCAL · {shell_name}");
                let min_tab = (app.terminal_maximized == TerminalMaximized::Remote)
                    .then_some(local_title.as_str());
                let right_action = (app.remote_term_state == RemoteTermState::Local)
                    .then_some(("exit to return", app.settings.theme.muted_color.into()));
                let (remote_body, min_hit, exit_hit) = render_terminal_header(
                    f,
                    remote_inner,
                    &remote_tab_title,
                    app.focus == Focus::RemoteTerm,
                    right_action,
                    min_tab,
                    &app.settings.theme,
                );
                if min_hit.width > 0 {
                    minimized_term_tab_area = min_hit;
                }
                remote_exit_hit = exit_hit;
                remote_body_area = remote_body;
                remote_last_size = (remote_body.height.max(1), remote_body.width.max(1));

                if let Some(ref mut pty) = remote_pty {
                    render_pty_widget(
                        f,
                        remote_body,
                        pty,
                        app.focus == Focus::RemoteTerm,
                        !app.has_modal_open(),
                        app.settings.theme.muted_color.into(),
                    );
                } else {
                    match &app.remote_term_state {
                        RemoteTermState::Exited { host, code } => {
                            let lines = vec![
                                Line::from(Span::styled(
                                    format!("[Disconnected] {host} (exit {code})"),
                                    Style::default()
                                        .fg(app.settings.theme.stop_color.into())
                                        .add_modifier(Modifier::BOLD),
                                )),
                                Line::from(Span::styled(
                                    "Press Enter to reconnect or Esc to close",
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                )),
                            ];
                            f.render_widget(
                                Paragraph::new(lines).wrap(Wrap { trim: false }),
                                remote_body,
                            );
                        }
                        RemoteTermState::EnteringHost => {
                            let host_focused =
                                app.focus == Focus::RemoteTerm && !app.has_modal_open();
                            let prefix = "SSH host (user@host): ";
                            let mut host_spans = vec![
                                Span::styled(
                                    prefix,
                                    Style::default().fg(app.settings.theme.accent_color.into()),
                                ),
                                Span::styled(
                                    app.remote_custom_host.as_str(),
                                    Style::default().add_modifier(Modifier::BOLD),
                                ),
                            ];
                            if !host_focused {
                                host_spans.push(Span::styled(
                                    " ",
                                    Style::default().bg(app.settings.theme.muted_color.into()),
                                ));
                            }
                            let lines = vec![
                                Line::from(host_spans),
                                Line::from(Span::styled(
                                    "Enter to connect · Esc to go back",
                                    Style::default().fg(app.settings.theme.muted_color.into()),
                                )),
                            ];
                            f.render_widget(
                                Paragraph::new(lines).wrap(Wrap { trim: false }),
                                remote_body,
                            );
                            if host_focused && remote_body.width > 0 {
                                let host_cursor = clamp_char_boundary(
                                    &app.remote_custom_host,
                                    app.remote_custom_host_cursor,
                                );
                                let total_chars = prefix.chars().count()
                                    + app.remote_custom_host[..host_cursor].chars().count();
                                let w = remote_body.width as usize;
                                let cx = remote_body.x + (total_chars % w) as u16;
                                let cy = remote_body.y + (total_chars / w) as u16;
                                if cy < remote_body.bottom() {
                                    f.set_cursor_position(Position::new(cx, cy));
                                }
                            }
                        }
                        RemoteTermState::Selecting => {
                            let list_area = if let Some(ref err) = app.remote_error {
                                let chunks = Layout::default()
                                    .direction(Direction::Vertical)
                                    .constraints([Constraint::Length(2), Constraint::Fill(1)])
                                    .split(remote_body);
                                f.render_widget(
                                    Paragraph::new(vec![
                                        Line::from(Span::styled(
                                            err.as_str(),
                                            Style::default().fg(app.settings.theme.stop_color.into()),
                                        )),
                                        Line::from(Span::styled(
                                            "Esc to dismiss",
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        )),
                                    ])
                                    .wrap(Wrap { trim: false }),
                                    chunks[0],
                                );
                                chunks[1]
                            } else {
                                remote_body
                            };

                            let total_items = app.remote_hosts.len() + 2;
                            let sel = app.remote_selected_host.min(total_items.saturating_sub(1));
                            let focused = app.focus == Focus::RemoteTerm;

                            let items_rect = list_area;
                            let visible_h = items_rect.height as usize;
                            let scroll = if sel >= visible_h && visible_h > 0 {
                                sel + 1 - visible_h
                            } else {
                                0
                            };

                            let mut hits_order: Vec<RemoteHostHit> = Vec::with_capacity(total_items);
                            let mut items: Vec<ListItem> = Vec::with_capacity(total_items);

                            for (idx, entry) in app.remote_hosts.iter().enumerate() {
                                hits_order.push(RemoteHostHit::Host(idx));
                                if focused && idx == sel {
                                    let text = match &entry.detail {
                                        Some(detail) => format!("{}  ({detail})", entry.alias),
                                        None => entry.alias.clone(),
                                    };
                                    items.push(ListItem::new(text));
                                } else {
                                    let mut spans = vec![Span::raw(entry.alias.as_str())];
                                    if let Some(ref detail) = entry.detail {
                                        spans.push(Span::styled(
                                            format!("  ({detail})"),
                                            Style::default().fg(app.settings.theme.muted_color.into()),
                                        ));
                                    }
                                    items.push(ListItem::new(Line::from(spans)));
                                }
                            }

                            let custom_idx = app.remote_hosts.len();
                            hits_order.push(RemoteHostHit::Custom);
                            if focused && sel == custom_idx {
                                items.push(ListItem::new("+ Custom user@host..."));
                            } else {
                                items.push(ListItem::new(Line::from(Span::styled(
                                    "+ Custom user@host...",
                                    Style::default().fg(app.settings.theme.status_color.into()),
                                ))));
                            }

                            let local_idx = app.remote_hosts.len() + 1;
                            hits_order.push(RemoteHostHit::Local);
                            if focused && sel == local_idx {
                                items.push(ListItem::new("+ Aux terminal"));
                            } else {
                                items.push(ListItem::new(Line::from(Span::styled(
                                    "+ Aux terminal",
                                    Style::default().fg(app.settings.theme.status_color.into()),
                                ))));
                            }

                            for (row_offset, hit_idx) in hits_order
                                .into_iter()
                                .skip(scroll)
                                .take(visible_h)
                                .enumerate()
                            {
                                let r = Rect {
                                    x: items_rect.x,
                                    y: items_rect.y + row_offset as u16,
                                    width: items_rect.width,
                                    height: 1,
                                };
                                remote_host_hits.push((r, hit_idx));
                            }

                            let list = if focused {
                                List::new(items)
                                    .highlight_style(
                                        Style::default()
                                            .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                    )
                                    .highlight_symbol("› ")
                            } else {
                                List::new(items).highlight_symbol("  ")
                            };
                            let mut state = ListState::default();
                            *state.offset_mut() = scroll;
                            state.select(Some(sel));
                            f.render_stateful_widget(list, items_rect, &mut state);
                        }
                        RemoteTermState::Connected { .. } | RemoteTermState::Local => {}
                    }
                }
            }

            // 2b. Optional collapsible Agent side panel
            agent_quick_hits.clear();
            agent_passthrough_hit = Rect::default();
            status_passthrough_hit = Rect::default();
            commit_push_checkbox_hit = Rect::default();
            commit_input_area = Rect::default();
            commit_input_scroll_y = 0;
            push_force_checkbox_hit = Rect::default();
            tag_push_checkbox_hit = Rect::default();
            tag_name_field_hit = Rect::default();
            tag_name_input_area = Rect::default();
            tag_name_scroll_x = 0;
            tag_message_field_hit = Rect::default();
            tag_message_input_area = Rect::default();
            tag_message_scroll_x = 0;
            agent_queue_area = Rect::default();
            agent_queue_list_area = Rect::default();
            agent_queue_item_heights.clear();
            if let Some(a_area) = opt_agent_area {
                agent_area = a_area;
                let side_border = match app.settings.agent_panel_position {
                    AgentPanelPosition::Left => Borders::RIGHT,
                    AgentPanelPosition::Right => Borders::LEFT,
                };
                let agent_block = Block::default()
                    .borders(side_border)
                    .border_style(Style::default().fg(app.settings.theme.divider_color.into()))
                    .padding(Padding::horizontal(1));
                let agent_inner = agent_block.inner(a_area);
                f.render_widget(agent_block, a_area);

                let active_title = if agent_pty.is_some() {
                    app.agent_active_launcher
                        .and_then(|i| app.settings.agent_launchers.get(i))
                        .map(|l| format!("AGENT · {}", l.name))
                        .unwrap_or_else(|| "AGENT".to_string())
                } else {
                    "AGENT".to_string()
                };

                let queue_h = desired_agent_queue_height(
                    &app.agent_queue,
                    app.agent_queue_selected,
                    app.agent_queue_editing.as_ref(),
                    agent_inner.width,
                    agent_inner.height,
                );

                let folder_diff = app.agent_folder_diff_label();
                let diff_h: u16 = if folder_diff.is_some() && agent_inner.height >= 6 {
                    1
                } else {
                    0
                };
                let agent_rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(1),
                        Constraint::Fill(1),
                        Constraint::Length(diff_h),
                        Constraint::Length(queue_h),
                    ])
                    .split(agent_inner);
                let header_row = agent_rows[0];
                let agent_body = agent_rows[1];
                agent_body_area = agent_body;
                let folder_diff_row = agent_rows[2];
                let queue_area = agent_rows[3];

                if agent_pty.is_some() {
                    let pass_label = " Passthrough ";
                    let pass_w = pass_label.chars().count() as u16;
                    let stop_label = "× Stop";
                    let stop_w = stop_label.chars().count() as u16;
                    let header_cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([
                            Constraint::Fill(1),
                            Constraint::Length(pass_w),
                            Constraint::Length(1),
                            Constraint::Length(stop_w),
                        ])
                        .split(header_row);
                    split_panel_with_header(
                        f,
                        header_cols[0],
                        &active_title,
                        None,
                        app.focus == Focus::Agent,
                        &app.settings.theme,
                    );
                    let pass_style = if app.agent_passthrough {
                        Style::default()
                            .fg(app.settings.theme.accent_color.into())
                            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color.into())
                    };
                    f.render_widget(
                        Paragraph::new(Span::styled(pass_label, pass_style)),
                        header_cols[1],
                    );
                    agent_passthrough_hit = header_cols[1];
                    f.render_widget(
                        Paragraph::new(Span::styled(
                            stop_label,
                            Style::default().fg(app.settings.theme.stop_color.into()),
                        )),
                        header_cols[3],
                    );
                    agent_quick_hits.push((header_cols[3], None));

                    agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));
                    if let Some(ref mut pty) = agent_pty {
                        render_pty_widget(
                            f,
                            agent_body,
                            pty,
                            app.focus == Focus::Agent,
                            !app.has_modal_open(),
                            app.settings.theme.muted_color.into(),
                        );
                    }
                } else {
                    split_panel_with_header(
                        f,
                        header_row,
                        &active_title,
                        None,
                        app.focus == Focus::Agent,
                        &app.settings.theme,
                    );
                    agent_last_size = (agent_body.height.max(1), agent_body.width.max(1));

                    let list_area = if let Some(ref err_msg) = app.agent_error {
                        let inner_w = agent_body.width.saturating_sub(2).max(1);
                        let err_h = (wrapped_line_count(err_msg, inner_w) + 2)
                            .min(agent_body.height.saturating_sub(2).max(3))
                            .min(agent_body.height);
                        let chunks = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints([Constraint::Length(err_h), Constraint::Fill(1)])
                            .split(agent_body);
                        let err_block = Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(app.settings.theme.stop_color.into()))
                            .title(Span::styled(
                                " Error (Esc to dismiss) ",
                                Style::default()
                                    .fg(app.settings.theme.stop_color.into())
                                    .add_modifier(Modifier::BOLD),
                            ));
                        let err_para = Paragraph::new(err_msg.as_str())
                            .block(err_block)
                            .style(Style::default().fg(app.settings.theme.stop_color.into()))
                            .wrap(Wrap { trim: false });
                        f.render_widget(err_para, chunks[0]);
                        chunks[1]
                    } else {
                        agent_body
                    };

                    let active_launchers = app.settings.active_agent_launchers();
                    if app.settings.agent_launchers.is_empty() {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                "  No agent_launchers configured in settings.json",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                            list_area,
                        );
                    } else if active_launchers.is_empty() {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                "  No active agent_launchers (set \"active\": true in settings.json)",
                                Style::default().fg(app.settings.theme.muted_color.into()),
                            )),
                            list_area,
                        );
                    } else {
                        let selected = app
                            .agent_selected_launcher
                            .min(active_launchers.len() - 1);
                        let content_width = list_area.width.saturating_sub(2) as usize;
                        let items: Vec<ListItem> = active_launchers
                            .iter()
                            .enumerate()
                            .map(|(vis_idx, (real_idx, launcher))| {
                                let available = app
                                    .agent_launcher_available
                                    .get(*real_idx)
                                    .copied()
                                    .unwrap_or(true);
                                let lines = build_agent_launcher_lines(
                                    vis_idx,
                                    launcher,
                                    available,
                                    vis_idx == selected && app.focus == Focus::Agent,
                                    content_width,
                                    &app.settings.theme,
                                );
                                ListItem::new(lines)
                            })
                            .collect();
                        let list = if app.focus == Focus::Agent {
                            List::new(items)
                                .highlight_style(
                                    Style::default()
                                        .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                )
                                .highlight_symbol("› ")
                        } else {
                            List::new(items).highlight_symbol("  ")
                        };
                        let mut state = ListState::default();
                        state.select(Some(selected));
                        f.render_stateful_widget(list, list_area, &mut state);
                        let offset = state.offset();
                        for (slot, (real_idx, _)) in
                            active_launchers.iter().enumerate().skip(offset)
                        {
                            let row_y = list_area.y.saturating_add(((slot - offset) * 2) as u16);
                            if row_y >= list_area.bottom() {
                                break;
                            }
                            let row_h = (list_area.bottom() - row_y).min(2);
                            agent_quick_hits.push((
                                Rect::new(list_area.x, row_y, list_area.width, row_h),
                                Some(*real_idx),
                            ));
                        }
                    }
                }

                if diff_h > 0
                    && let Some(ref diff_text) = folder_diff {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                diff_text.as_str(),
                                Style::default().fg(app.settings.theme.accent_color.into()),
                            )),
                            folder_diff_row,
                        );
                    }

                // 2c. Bottom Agent Message Queue panel
                if queue_area.height > 0 {
                    agent_queue_area = queue_area;
                    let q_active = app.focus == Focus::AgentQueue;
                    let q_border_color = if q_active {
                        app.settings.theme.accent_color
                    } else {
                        app.settings.theme.divider_color
                    };
                    let q_block = Block::default()
                        .borders(Borders::TOP)
                        .border_style(Style::default().fg(q_border_color.into()));
                    let q_inner = q_block.inner(queue_area);
                    f.render_widget(q_block, queue_area);

                    if q_inner.height > 0 {
                        let show_bottom_input =
                            matches!(app.agent_queue_editing, Some(AgentQueueEditMode::Adding));
                        let q_rows = Layout::default()
                            .direction(Direction::Vertical)
                            .constraints(if show_bottom_input {
                                vec![
                                    Constraint::Length(1),
                                    Constraint::Fill(1),
                                    Constraint::Length(1),
                                ]
                            } else {
                                vec![
                                    Constraint::Length(1),
                                    Constraint::Fill(1),
                                    Constraint::Length(0),
                                ]
                            })
                            .split(q_inner);
                        let q_header = q_rows[0];
                        let q_list_area = q_rows[1];
                        let q_input_area = q_rows[2];

                        // Clean Queue header without extra info
                        split_panel_with_header(
                            f,
                            q_header,
                            "LOCAL QUEUE",
                            None,
                            q_active,
                            &app.settings.theme,
                        );

                        // Queue items list or empty hint
                        if q_list_area.height > 0 {
                            agent_queue_list_area = q_list_area;
                            app.agent_queue_viewport_height = q_list_area.height;
                            if app.agent_queue.is_empty() {
                                f.render_widget(
                                    Paragraph::new(Span::styled(
                                        "  Empty",
                                        Style::default().fg(app.settings.theme.muted_color.into()),
                                    )),
                                    q_list_area,
                                );
                            } else {
                                let is_adding = show_bottom_input;
                                let editing_idx = match app.agent_queue_editing {
                                    Some(AgentQueueEditMode::Editing(idx)) => Some(idx),
                                    _ => None,
                                };
                                let sel = app.agent_queue_selected.min(app.agent_queue.len() - 1);
                                let q_items = build_agent_queue_list_items(
                                    &app.agent_queue,
                                    &AgentQueueListParams {
                                        sel,
                                        is_adding,
                                        editing_idx,
                                        edit_input: &app.agent_queue_input,
                                        edit_cursor: app.agent_queue_cursor,
                                        edit_selection: app.agent_queue_selection_range(),
                                        list_width: q_list_area.width,
                                        list_height: q_list_area.height,
                                        q_active,
                                        theme: &app.settings.theme,
                                    },
                                );
                                agent_queue_item_heights =
                                    q_items.iter().map(|item| item.height() as u16).collect();
                                let max_offset = max_list_offset(&q_items, q_list_area.height);
                                let q_list = if q_active && !is_adding && editing_idx.is_none() {
                                    List::new(q_items)
                                        .highlight_style(
                                            Style::default()
                                                .add_modifier(Modifier::REVERSED | Modifier::BOLD),
                                        )
                                        .highlight_symbol("› ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                } else if q_active && editing_idx.is_some() {
                                    List::new(q_items)
                                        .highlight_symbol("› ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                } else {
                                    List::new(q_items)
                                        .highlight_symbol("  ")
                                        .highlight_spacing(HighlightSpacing::Always)
                                };
                                if is_adding {
                                    app.agent_queue_list_state.select(None);
                                    *app.agent_queue_list_state.offset_mut() = max_offset;
                                } else if let Some(idx) = editing_idx {
                                    app.agent_queue_list_state
                                        .select(Some(idx.min(app.agent_queue.len() - 1)));
                                    *app.agent_queue_list_state.offset_mut() =
                                        app.agent_queue_list_state.offset().min(max_offset);
                                } else {
                                    app.agent_queue_list_state.select(Some(sel));
                                    *app.agent_queue_list_state.offset_mut() =
                                        app.agent_queue_list_state.offset().min(max_offset);
                                }
                                let mut q_state =
                                    to_ratatui_list_state(&app.agent_queue_list_state);
                                f.render_stateful_widget(q_list, q_list_area, &mut q_state);
                                sync_from_ratatui_list_state(
                                    &mut app.agent_queue_list_state,
                                    &q_state,
                                );
                            }
                        }

                        // Inline input bar at the bottom when adding
                        if show_bottom_input && q_input_area.height > 0 {
                            let input_line = build_queue_input_line(
                                "+ ",
                                &app.agent_queue_input,
                                app.agent_queue_cursor,
                                app.agent_queue_selection_range(),
                                q_input_area.width,
                                q_active,
                                app.settings.theme.accent_color.into(),
                            );
                            f.render_widget(Paragraph::new(input_line), q_input_area);
                        }
                    }
                }
            } else {
                agent_area = Rect::default();
                agent_body_area = Rect::default();
            }

            // 3. Borderless bottom status & shortcuts bar
            let status_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(app.settings.status_left_width_percent),
                    Constraint::Fill(1),
                ])
                .split(root_rows[1]);

            let status_blink = app.should_blink_agent_done(Instant::now());
            let status_style = if status_blink {
                Style::default()
                    .fg(app.settings.theme.accent_color.into())
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else if app.agent_done_notify {
                Style::default()
                    .fg(app.settings.theme.accent_color.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.settings.theme.status_color.into())
            };
            let status_left = Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(app.status_msg.as_str(), status_style),
            ]));
            f.render_widget(status_left, status_cols[0]);

            let shortcuts = Paragraph::new(format_status_bar_right(
                &app.settings.shortcuts,
                &app.settings.theme,
                app.focus,
                app.agent_passthrough,
                app.agent_active_launcher.is_some(),
                app.agent_queue_editing.is_some(),
                app.selected_file_is_markdown(),
            ))
            .alignment(Alignment::Right);
            f.render_widget(shortcuts, status_cols[1]);
            if app.is_agent_passthrough_active() {
                status_passthrough_hit = status_cols[1];
            }

            if app.editing_file.is_some()
                || app.commit_popup
                || app.confirm_revert.is_some()
                || app.confirm_push.is_some()
                || app.confirm_history_reset.is_some()
                || app.tag_modal.is_some()
                || app.confirm_agent_queue_delete.is_some()
                || app.worktree_modal.is_some()
                || app.project_modal.is_some()
                || app.terminal_commands_modal.is_some()
                || app.branch_diff_modal.is_some()
                || app.commit_detail_modal.is_some()
                || app.markdown_preview_modal.is_some()
                || app.palette_open
            {
                dim_background(f);
            }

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
                editor_inner_area = cols[1];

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
                f.render_widget(editor, editor_inner_area);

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
                editor_inner_area = Rect::default();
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
                    commit_input_area = input_area;
                    commit_input_scroll_y = scroll_y;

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
                        commit_push_checkbox_hit = cb_area;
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

                    tag_name_field_hit = name_area;
                    tag_message_field_hit = msg_area;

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
                    tag_name_input_area = name_val_rect;
                    tag_name_scroll_x = name_scroll;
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
                    tag_message_input_area = msg_val_rect;
                    tag_message_scroll_x = msg_scroll;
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
                        tag_push_checkbox_hit = cb_area;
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
                        push_force_checkbox_hit = cb_area;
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
            branch_diff_files_area = Rect::default();
            branch_diff_list_area = Rect::default();
            branch_diff_pane_area = Rect::default();
            branch_diff_body_area = Rect::default();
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
                        branch_diff_files_area = panes[0];
                        branch_diff_pane_area = panes[1];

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
                        branch_diff_list_area = left_chunks[1];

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
                        branch_diff_body_area = right_inner;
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
            commit_detail_meta_area = Rect::default();
            commit_detail_body_area = Rect::default();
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
                commit_detail_meta_area = Rect::new(
                    chunks[0].x,
                    chunks[0].y,
                    chunks[0].width,
                    chunks[0].height.saturating_sub(1),
                );
                commit_detail_body_area = chunks[1];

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
            markdown_preview_body_area = Rect::default();
            markdown_preview_files_list_area = Rect::default();
            markdown_preview_summary_list_area = Rect::default();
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

                    markdown_preview_files_list_area = files_inner;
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

                    markdown_preview_summary_list_area = summary_inner;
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
                markdown_preview_body_area = content_rect;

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
            last_frame_buffer = Some(f.buffer_mut().clone());
            if app.supports_panel_selection() {
                if let Some(ref sel) = app.panel_selection {
                    let scroll = selection_scroll_offset(
                        sel.target,
                        &app,
                        &main_pty,
                        remote_pty.as_ref(),
                        agent_pty.as_ref(),
                    );
                    last_selected_text = Some(extract_panel_selection_text_with_sources(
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
                    last_selected_text = None;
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
                last_selected_text = None;
                app.panel_copy_flash = None;
            }
                if !outer_supports_truecolor() {
                    quantize_buffer_rgb_to_256(f.buffer_mut());
                }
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
                Event::Mouse(mouse) => {
                    if !matches!(mouse.kind, MouseEventKind::Moved) {
                        needs_redraw = true;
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
                                    &mut last_left_click,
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
                                        markdown_preview_body_area,
                                        SelectionTarget::MarkdownPreview,
                                        mouse.column,
                                        mouse.row,
                                        is_double_click,
                                        last_frame_buffer.as_ref(),
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                if let Some(ref mut modal) = app.markdown_preview_modal {
                                    modal.pending_link_click = None;
                                }
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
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
                                    app.finish_panel_selection(&mut last_selected_text);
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
                                    &mut app,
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
                                    &mut app,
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
                                    &mut app,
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
                                    &mut app,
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
                                    &mut last_left_click,
                                    mouse.column,
                                    mouse.row,
                                    Instant::now(),
                                );
                                let selection_rect = if commit_detail_body_area.contains(pos) {
                                    Some((commit_detail_body_area, SelectionTarget::CommitDetail))
                                } else if commit_detail_meta_area.contains(pos) {
                                    Some((commit_detail_meta_area, SelectionTarget::ScreenOnly))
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
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(&mut last_selected_text);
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
                                    &mut app,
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
                                    &mut app,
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
                                    &mut app,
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
                                    &mut app,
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
                                        &mut last_left_click,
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
                                                    branch_diff_list_area,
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
                                                    branch_diff_body_area,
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
                                            &mut last_selected_text,
                                            &mut app,
                                            &main_pty,
                                            remote_pty.as_ref(),
                                            agent_pty.as_ref(),
                                        );
                                    }
                                }
                                MouseEventKind::Drag(MouseButton::Left) => {
                                    last_left_click = None;
                                    update_panel_selection_on_drag(
                                        mouse.column,
                                        mouse.row,
                                        &mut app,
                                        &mut main_pty,
                                        remote_pty.as_mut(),
                                        agent_pty.as_mut(),
                                    );
                                }
                                MouseEventKind::Up(MouseButton::Left) => {
                                    app.finish_panel_selection(&mut last_selected_text);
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
                                            &mut app,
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
                                            &mut app,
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
                                        &mut app,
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
                                        &mut app,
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
                                editor_double_click_active = false;
                                let is_double_click =
                                    !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                        && register_left_click(
                                            &mut last_left_click,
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
                                            editor_double_click_active = true;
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
                                        editor_inner_area.into(),
                                        app.settings.tab_size,
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                if !editor_double_click_active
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
                                        editor_inner_area.into(),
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
                                editor_double_click_active = false;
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
                                    &mut app,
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
                                    &mut app,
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
                                commit_double_click_active = false;
                                if commit_push_checkbox_hit.contains(pos) {
                                    app.commit_and_push = !app.commit_and_push;
                                } else if commit_input_area.contains(pos) {
                                    let is_double_click =
                                        !mouse.modifiers.contains(KeyModifiers::SHIFT)
                                            && register_left_click(
                                                &mut last_left_click,
                                                mouse.column,
                                                mouse.row,
                                                Instant::now(),
                                            );
                                    let prev_cursor =
                                        clamp_char_boundary(&app.commit_msg, app.commit_cursor);
                                    let clicked_offset = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        commit_input_area.into(),
                                        commit_input_scroll_y,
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
                                            commit_double_click_active = true;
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
                                last_left_click = None;
                                if !commit_double_click_active
                                    && app.commit_selection_anchor.is_some()
                                    && commit_input_area.width > 0
                                    && commit_input_area.height > 0
                                {
                                    app.commit_cursor = wrapped_single_line_byte_offset(
                                        &app.commit_msg,
                                        commit_input_area.into(),
                                        commit_input_scroll_y,
                                        mouse.column,
                                        mouse.row,
                                    );
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                commit_double_click_active = false;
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
                                        tag_name_input_area.into(),
                                        tag_name_scroll_x,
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
                                        tag_message_input_area.into(),
                                        tag_message_scroll_x,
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
                                    &mut last_left_click,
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
                                            agent_queue_list_area,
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
                                        selection_rect = Some((agent_body_area, target));
                                    }
                                } else if files_open_hit.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    app.open_repo_folder();
                                } else if files_area.contains(pos) {
                                    app.set_focus(Focus::Files);
                                    if files_list_area.contains(pos) {
                                        selection_rect =
                                            Some((files_list_area, SelectionTarget::ScreenOnly));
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
                                            Some((history_list_area, SelectionTarget::ScreenOnly));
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
                                            Some((diff_body_area, SelectionTarget::Diff));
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
                                            Some((term_body_area, SelectionTarget::LocalPty));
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
                                        selection_rect = Some((remote_body_area, target));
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
                                        &mut last_selected_text,
                                        &mut app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                last_left_click = None;
                                update_panel_selection_on_drag(
                                    mouse.column,
                                    mouse.row,
                                    &mut app,
                                    &mut main_pty,
                                    remote_pty.as_mut(),
                                    agent_pty.as_mut(),
                                );
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                app.finish_panel_selection(&mut last_selected_text);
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
                                    if let Some(ref mut pty) = agent_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            agent_body_area,
                                            mouse.column,
                                            mouse.row,
                                        );
                                    }
                                } else if term_body_area.contains(pos) {
                                    main_pty.scroll_mouse_rect(
                                        up,
                                        3,
                                        term_body_area,
                                        mouse.column,
                                        mouse.row,
                                    );
                                } else if remote_body_area.contains(pos) {
                                    if let Some(ref mut pty) = remote_pty {
                                        pty.scroll_mouse_rect(
                                            up,
                                            3,
                                            remote_body_area,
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
                                    &mut app,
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
                Event::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    needs_redraw = true;
                    // 0a. If the command palette is open (works on top of any modal or panel)
                    if app.palette_open {
                        let is_palette_toggle = app.settings.shortcuts.palette.matches_crossterm(&key);
                        if is_palette_toggle || key.code == KeyCode::Esc {
                            app.palette_open = false;
                            app.palette_query.clear();
                            app.palette_selected = 0;
                            continue;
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
                                            editor_inner_area.into(),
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
                                        editor_inner_area.into(),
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
                            break;
                        }
                        continue;
                    }
                    if !app.is_agent_passthrough_active()
                        && app.settings.shortcuts.palette.matches_crossterm(&key)
                    {
                        app.palette_open = true;
                        app.palette_query.clear();
                        app.palette_selected = 0;
                        continue;
                    }
                    // 0. If the worktree modal is open
                    if let Some(mode) = app.worktree_modal.as_ref().map(|m| m.mode.clone()) {
                        let is_worktree_toggle = app.settings.shortcuts.worktrees.matches_crossterm(&key);
                        match mode {
                            WorktreeModalMode::List => {
                                if is_worktree_toggle || key.code == KeyCode::Esc {
                                    app.worktree_modal = None;
                                    continue;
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
                                    continue;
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
                        continue;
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
                            continue;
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
                                continue;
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
                            continue;
                        }
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(&mut last_selected_text);
                            continue;
                        }
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('g') | KeyCode::Char('G'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::GotoLine;
                                modal.prompt_input.clear();
                            }
                            continue;
                        }
                        if ctrl_or_super
                            && !key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('f') | KeyCode::Char('F'))
                        {
                            if let Some(ref mut modal) = app.markdown_preview_modal {
                                modal.prompt = MarkdownPreviewPrompt::Search;
                                modal.prompt_input.clear();
                            }
                            continue;
                        }
                        if key.code == KeyCode::F(3)
                            || (key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT)
                                && key.code == KeyCode::Char('n'))
                        {
                            app.markdown_preview_find_next(true);
                            continue;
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
                            continue;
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
                        continue;
                    }
                    // 0b2. If the commit detail modal is open
                    if app.commit_detail_modal.is_some() {
                        if app.panel_selection.is_some()
                            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                            && matches!(key.modifiers, KeyModifiers::ALT | KeyModifiers::CONTROL)
                        {
                            app.copy_active_panel_selection(&mut last_selected_text);
                            continue;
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
                            continue;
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
                        continue;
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
                                    app.copy_active_panel_selection(&mut last_selected_text);
                                    continue;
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
                        continue;
                    }
                    // 0b. If the project modal is open
                    if let Some(mode) = app.project_modal.as_ref().map(|m| m.mode.clone()) {
                        match mode {
                            ProjectModalMode::List => {
                                if key.code == KeyCode::Esc {
                                    app.close_project_modal();
                                    continue;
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
                        continue;
                    }
                    // 0c. If the local terminal favorite commands modal is open
                    if let Some(mode) = app.terminal_commands_modal.as_ref().map(|m| m.mode.clone())
                    {
                        let is_toggle = app.settings.shortcuts.terminal_commands.matches_crossterm(&key);
                        match mode {
                            TerminalCommandsModalMode::List => {
                                if is_toggle || key.code == KeyCode::Esc {
                                    app.terminal_commands_modal = None;
                                    continue;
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
                        continue;
                    }
                    if !app.has_modal_open()
                        && app.panel_selection.is_some()
                        && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
                        && key.modifiers == KeyModifiers::ALT
                    {
                        app.copy_active_panel_selection(&mut last_selected_text);
                        continue;
                    }
                    // 1. If the floating editor is open
                    if let Some(path) = app.editing_file.clone() {
                        app.handle_editor_key_ct(&key, &path, editor_inner_area);
                        continue;
                    }

                    // 2. If the commit popup is open
                    if app.commit_popup {
                        app.handle_commit_popup_key_with_width_ct(
                            &key,
                            commit_input_area.width as usize,
                        );
                        continue;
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
                        continue;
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
                        continue;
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
                        continue;
                    }

                    // 2b-tag. If the add-tag modal is open
                    if app.tag_modal.is_some() {
                        app.handle_tag_modal_key_ct(&key);
                        continue;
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
                        continue;
                    }

                    if app.focus == Focus::AgentQueue && app.agent_queue_editing.is_some() {
                        app.handle_agent_queue_input_key_ct(&key);
                        continue;
                    }

                    if app.matches_agent_passthrough_shortcut_ct(&key) {
                        app.toggle_agent_passthrough();
                        continue;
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
                            continue;
                        }
                        if app.handle_global_focus_shortcut_ct(&key) {
                            continue;
                        }
                        if app.settings.shortcuts.focus_prev.matches_crossterm(&key) {
                            app.focus_prev();
                            continue;
                        }
                        if app.settings.shortcuts.focus_next.matches_crossterm(&key) {
                            app.focus_next();
                            continue;
                        }
                        if app.settings.shortcuts.quit.matches_crossterm(&key) {
                            break;
                        }
                        if app.settings.shortcuts.commit.matches_crossterm(&key) {
                            app.commit_popup = true;
                            app.commit_cursor =
                                clamp_char_boundary(&app.commit_msg, app.commit_msg.len());
                            app.commit_selection_anchor = None;
                            continue;
                        }
                        if app.settings.shortcuts.push.matches_crossterm(&key) {
                            app.request_push();
                            continue;
                        }
                        if app.settings.shortcuts.pull.matches_crossterm(&key) {
                            app.run_git_cmd(&["pull"]);
                            continue;
                        }
                        if app.settings.shortcuts.toggle_mouse.matches_crossterm(&key) {
                            app.toggle_mouse();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_agent.matches_crossterm(&key) {
                            app.toggle_agent_panel();
                            continue;
                        }
                        if app.agent_active_launcher.is_some()
                            && app.active_status_hint()
                                == Some(StatusHintAction::SetAgentAutoLaunch)
                            && app.settings.shortcuts.set_agent_auto_launch.matches_crossterm(&key)
                        {
                            app.set_active_agent_as_auto_launch();
                            continue;
                        }
                        if app.active_status_hint() == Some(StatusHintAction::AddProject)
                            && app.settings.shortcuts.add_project.matches_crossterm(&key)
                        {
                            app.add_current_project();
                            continue;
                        }
                        if app.settings.shortcuts.worktrees.matches_crossterm(&key) {
                            app.open_worktree_modal();
                            continue;
                        }
                        if app.settings.shortcuts.terminal_commands.matches_crossterm(&key) {
                            app.open_terminal_commands_modal();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_term_maximize.matches_crossterm(&key) {
                            app.toggle_term_maximize();
                            continue;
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
                            if let Some(ref mut pty) = remote_pty {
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
                            if let Some(ref mut pty) = agent_pty {
                                if !app.is_agent_passthrough_active()
                                    && let Some(dir) = pty_scrollback_page_dir_ct(&key)
                                {
                                    let step =
                                        agent_body_area.height.saturating_sub(1).max(1) as usize;
                                    if pty.scroll_page(dir == PageDir::Up, step) {
                                        continue;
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
                }
                Event::Paste(text) => {
                    needs_redraw = true;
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
                                editor_inner_area.into(),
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
                        if let Some(ref mut pty) = agent_pty {
                            pty.write_paste(&text);
                            app.clear_agent_done_notify();
                        }
                    } else if app.focus == Focus::Term {
                        main_pty.write_paste(&text);
                    } else if app.focus == Focus::RemoteTerm
                        && let Some(ref mut pty) = remote_pty
                    {
                        pty.write_paste(&text);
                    }
                }
                Event::FocusGained => {
                    app.window_focused = true;
                    app.clear_agent_done_notify();
                    needs_redraw = true;
                }
                Event::FocusLost => {
                    app.window_focused = false;
                    needs_redraw = true;
                }
                Event::Resize(_, _) => {
                    needs_redraw = true;
                }
            }
        }
    }

    app.persist_current_folder_as_last_on_exit();
    drop(_cleanup_guard);
    Ok(())
}

