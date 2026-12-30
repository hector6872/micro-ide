#[allow(unused_imports)]
use crate::domain::{
    app::*,
    cli::*,
    diff::*,
    editor::*,
    git::*,
    input::{ALT_MOD_LABEL, ShortcutBinding},
    markdown::*,
    modals::*,
    os::*,
    palette::*,
    pty::*,
    selection::*,
    settings::*,
    shortcuts::*,
    ssh::*,
    style::*,
    theme::*,
};
#[allow(unused_imports)]
use crate::ui::{mapper::*, pty_view::*, selection_view::*, widgets::*};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use git2::{IndexAddOption, Repository, Signature, Status};
use notify::Event;
use notify::event::{AccessKind, CreateKind, EventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::path::{Path, PathBuf};

fn test_app() -> App {
    App {
        in_git_repo: true,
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
        focus: Focus::Term,
        status_msg: String::new(),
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
        mouse_enabled: true,
        panel_selection: None,
        panel_copy_flash: None,
        window_focused: true,
        should_quit: false,
        agent_panel_open: false,
        agent_passthrough: false,
        agent_selected_launcher: 0,
        agent_active_launcher: None,
        agent_launcher_available: Vec::new(),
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
        agent_queue: Vec::new(),
        agent_queue_path: PathBuf::new(),
        agent_queue_selected: 0,
        agent_queue_list_state: ListSelection::default(),
        agent_queue_editing: None,
        agent_queue_input: String::new(),
        agent_queue_cursor: 0,
        agent_queue_selection_anchor: None,
        agent_queue_pending_send: None,
        terminal_maximized: TerminalMaximized::None,
        zoomed_panel: None,
        resize_mode: false,
        resize_mode_changed: false,
        resize_persist_prompt: false,
        remote_hosts: Vec::new(),
        remote_selected_host: 0,
        remote_custom_host: String::new(),
        remote_custom_host_cursor: 0,
        remote_term_state: RemoteTermState::Selecting,
        remote_pending_connect: None,
        remote_pending_local: false,
        remote_pending_disconnect: false,
        remote_error: None,
        terminal_pending_command: None,
        settings: Settings::default(),
        settings_path: PathBuf::new(),
        global_settings_path: PathBuf::new(),
    }
}

#[test]
fn filters_noisy_and_accepts_relevant_paths() {
    assert!(is_relevant_path(Path::new("src/main.rs")));
    assert!(is_relevant_path(Path::new(".git/index")));
    assert!(is_relevant_path(Path::new(".git/HEAD")));
    assert!(is_relevant_path(Path::new(".git/refs/heads/main")));

    assert!(!is_relevant_path(Path::new(".git/index.lock")));
    assert!(!is_relevant_path(Path::new(".git/objects/ab/cdef")));
    assert!(!is_relevant_path(Path::new("target/debug/micro-ide")));
    assert!(!is_relevant_path(Path::new("node_modules/pkg/index.js")));
    assert!(!is_relevant_path(Path::new(".DS_Store")));
}

#[test]
fn palette_filtering_matches_case_insensitively() {
    assert_eq!(filtered_palette_items("").len(), PALETTE_ITEMS.len());
    let git_matches = filtered_palette_items("push");
    assert_eq!(git_matches.len(), 1);
    assert_eq!(git_matches[0].label, "Git: Push");
    assert!(filtered_palette_items("nonexistent").is_empty());
}

#[test]
fn parses_named_and_hex_colors() {
    assert_eq!(parse_color("yellow").unwrap(), DomainColor::Yellow);
    assert_eq!(parse_color("DarkGray").unwrap(), DomainColor::DarkGray);
    assert_eq!(
        parse_color("#ff8800").unwrap(),
        DomainColor::Rgb(255, 136, 0)
    );
    assert_eq!(parse_color("42").unwrap(), DomainColor::Indexed(42));
    assert!(parse_color("notacolor").is_err());
}

#[test]
fn parses_theme_json_and_preserves_terminal_defaults() {
    let json = r##"{
        "accent_color": "#00d7ff",
        "divider_color": "blue"
    }"##;
    let t = Theme::from_json_str(json).unwrap();
    assert_eq!(t.bg_color, DomainColor::Reset);
    assert_eq!(t.fg_color, DomainColor::Reset);
    assert_eq!(t.accent_color, DomainColor::Rgb(0, 215, 255));
    assert_eq!(t.divider_color, DomainColor::Blue);
    assert_eq!(t.palette_color, DomainColor::Cyan);

    let full_json = r##"{
        "bg_color": "#1e1e2e",
        "fg_color": "#cdd6f4"
    }"##;
    let ft = Theme::from_json_str(full_json).unwrap();
    assert_eq!(ft.bg_color, DomainColor::Rgb(30, 30, 46));
    assert_eq!(ft.fg_color, DomainColor::Rgb(205, 214, 244));
}

#[test]
fn parses_settings_json_and_clamps_percentages() {
    let json = r#"{
        "theme": "themes/dark.json",
        "top_height_percent": 95,
        "sidebar_width_percent": 10
    }"#;
    let s = Settings::from_json_str(json).unwrap();
    assert_eq!(s.theme_path.as_deref(), Some("themes/dark.json"));
    assert_eq!(s.theme, Theme::default());
    assert_eq!(s.top_height_percent, 80);
    assert_eq!(s.sidebar_width_percent, 20);
    assert_eq!(s.tab_size, 2);
    assert!(s.insert_spaces);

    let tab_json = r#"{ "tab_size": 4, "insert_spaces": false }"#;
    let ts = Settings::from_json_str(tab_json).unwrap();
    assert_eq!(ts.theme_path, None);
    assert_eq!(ts.tab_size, 4);
    assert!(!ts.insert_spaces);
}

#[test]
fn loads_theme_file_and_falls_back_on_missing_or_invalid() {
    let dir = std::env::temp_dir().join(format!("micro-ide-theme-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let settings_path = dir.join("settings.json");
    let theme_path = dir.join("my-theme.json");
    std::fs::write(
        &theme_path,
        r##"{ "bg_color": "#11111b", "accent_color": "#f38ba8" }"##,
    )
    .unwrap();
    std::fs::write(&settings_path, r#"{ "theme": "my-theme.json" }"#).unwrap();

    let (loaded, warn) = Settings::load_from_file(&settings_path).unwrap();
    assert!(warn.is_none());
    assert_eq!(loaded.theme.bg_color, DomainColor::Rgb(17, 17, 27));
    assert_eq!(loaded.theme.fg_color, DomainColor::Reset);
    assert_eq!(loaded.theme.accent_color, DomainColor::Rgb(243, 139, 168));

    // Missing theme falls back to defaults with warning
    std::fs::write(&settings_path, r#"{ "theme": "missing.json" }"#).unwrap();
    let (fallback, warn) = Settings::load_from_file(&settings_path).unwrap();
    assert!(warn.is_some());
    assert_eq!(fallback.theme, Theme::default());

    // Invalid theme falls back to defaults with warning
    std::fs::write(&theme_path, r#"{ "accent_color": "notacolor" }"#).unwrap();
    std::fs::write(&settings_path, r#"{ "theme": "my-theme.json" }"#).unwrap();
    let (fallback2, warn2) = Settings::load_from_file(&settings_path).unwrap();
    assert!(warn2.is_some());
    assert_eq!(fallback2.theme, Theme::default());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn editor_cursor_line_col_and_utf8_boundaries() {
    let buf = "hola\nmundo 🌍\n\tfin";
    assert_eq!(line_col_from_offset(buf, 0, 4), (0, 0));
    assert_eq!(line_col_from_offset(buf, 4, 4), (0, 4));
    assert_eq!(line_col_from_offset(buf, 5, 4), (1, 0));
    // "mundo " is 6 bytes, 🌍 is 4 bytes
    assert_eq!(line_col_from_offset(buf, 11, 4), (1, 6));
    assert_eq!(line_col_from_offset(buf, 15, 4), (1, 7));
    // "\t" on line 2 expands to tab_size (4) visual columns
    assert_eq!(line_col_from_offset(buf, 17, 4), (2, 4));

    assert_eq!(offset_from_line_col(buf, 0, 2, 4), 2);
    assert_eq!(offset_from_line_col(buf, 1, 99, 4), 15);
    assert_eq!(offset_from_line_col(buf, 2, 2, 4), 16);
    assert_eq!(offset_from_line_col(buf, 2, 4, 4), 17);
    assert_eq!(offset_from_line_col(buf, 99, 99, 4), buf.len());

    assert_eq!(prev_char_boundary(buf, 15), 11);
    assert_eq!(next_char_boundary(buf, 11), 15);
}

#[test]
fn editor_scroll_keeps_cursor_in_viewport() {
    let buf = "0\n1\n2\n3\n4\n5";
    let viewport = Rect::new(0, 0, 10, 3);
    let mut scroll = (0, 0);
    let cursor_line5 = offset_from_line_col(buf, 5, 0, 4);
    ensure_editor_cursor_visible(buf, cursor_line5, &mut scroll, viewport.into(), 4);
    assert_eq!(scroll, (3, 0));

    let cursor_line1 = offset_from_line_col(buf, 1, 0, 4);
    ensure_editor_cursor_visible(buf, cursor_line1, &mut scroll, viewport.into(), 4);
    assert_eq!(scroll, (1, 0));
}

#[test]
fn settings_default_json_parses_cleanly_and_rejects_invalid_inputs() {
    let parsed = Settings::from_json_str(Settings::default_json()).unwrap();
    let defaults = Settings::default();
    assert_eq!(parsed.theme_path.as_deref(), Some("themes/default.json"));
    assert_eq!(parsed.theme, defaults.theme);

    let parsed_theme = Theme::from_json_str(Theme::default_json()).unwrap();
    assert_eq!(parsed_theme, Theme::default());
    assert_eq!(parsed.top_height_percent, defaults.top_height_percent);
    assert_eq!(parsed.sidebar_width_percent, defaults.sidebar_width_percent);
    assert_eq!(parsed.files_height_percent, defaults.files_height_percent);
    assert_eq!(
        parsed.status_left_width_percent,
        defaults.status_left_width_percent
    );
    assert_eq!(parsed.editor_width_percent, defaults.editor_width_percent);
    assert_eq!(parsed.editor_height_percent, defaults.editor_height_percent);
    assert_eq!(parsed.commit_width_percent, defaults.commit_width_percent);
    assert_eq!(parsed.commit_height_percent, defaults.commit_height_percent);
    assert_eq!(parsed.palette_width_percent, defaults.palette_width_percent);
    assert_eq!(
        parsed.palette_height_percent,
        defaults.palette_height_percent
    );
    assert_eq!(parsed.agent_panel_open, defaults.agent_panel_open);
    assert!(parsed.agent_panel_open);
    assert_eq!(
        parsed.agent_panel_width_percent,
        defaults.agent_panel_width_percent
    );
    assert_eq!(parsed.agent_panel_position, defaults.agent_panel_position);
    assert_eq!(parsed.agent_launchers, defaults.agent_launchers);
    assert_eq!(parsed.open_folder_command, defaults.open_folder_command);
    assert_eq!(parsed.open_folder_command, None);
    assert_eq!(parsed.tab_size, defaults.tab_size);
    assert_eq!(parsed.insert_spaces, defaults.insert_spaces);
    assert_eq!(
        parsed.diff_ignore_whitespace,
        defaults.diff_ignore_whitespace
    );
    assert_eq!(parsed.diff_context_lines, defaults.diff_context_lines);
    assert_eq!(parsed.auto_copy_selection, defaults.auto_copy_selection);
    assert!(defaults.auto_copy_selection);

    let clamped = Settings::from_json_str(r#"{ "tab_size": 0 }"#).unwrap();
    assert_eq!(clamped.tab_size, 1);
    let clamped_max = Settings::from_json_str(r#"{ "tab_size": 99 }"#).unwrap();
    assert_eq!(clamped_max.tab_size, 16);

    let diff_opts = Settings::from_json_str(
        r#"{ "diff_ignore_whitespace": false, "diff_context_lines": 250, "auto_copy_selection": false }"#,
    )
    .unwrap();
    assert!(!diff_opts.diff_ignore_whitespace);
    assert_eq!(diff_opts.diff_context_lines, 100);
    assert!(!diff_opts.auto_copy_selection);

    assert!(Settings::from_json_str("[]").is_err());
    assert!(Settings::from_json_str(r#"{ "insert_spaces": "yes" }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "tab_size": "two" }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "diff_ignore_whitespace": 1 }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "diff_context_lines": -1 }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "auto_copy_selection": "yes" }"#).is_err());
    assert!(Settings::from_json_str(r#"{ broken }"#).is_err());
}

#[test]
fn git_watcher_ignores_access_events() {
    let access_event = Event {
        kind: EventKind::Access(AccessKind::Any),
        paths: vec![PathBuf::from("src/main.rs")],
        attrs: Default::default(),
    };
    assert!(!is_relevant_git_event(&access_event));

    let create_relevant = Event {
        kind: EventKind::Create(CreateKind::File),
        paths: vec![PathBuf::from("src/main.rs")],
        attrs: Default::default(),
    };
    assert!(is_relevant_git_event(&create_relevant));

    let create_noisy = Event {
        kind: EventKind::Create(CreateKind::File),
        paths: vec![PathBuf::from("target/debug/micro-ide")],
        attrs: Default::default(),
    };
    assert!(!is_relevant_git_event(&create_noisy));
}

#[test]
fn git_watcher_handles_linked_worktree_git_paths() {
    assert!(is_relevant_path(Path::new(
        "/repo/.git/worktrees/feat/HEAD"
    )));
    assert!(is_relevant_path(Path::new(
        "/repo/.git/worktrees/feat/index"
    )));
    assert!(is_relevant_path(Path::new(
        "/repo/.git/worktrees/feat/refs/heads/feat"
    )));
    assert!(is_relevant_path(Path::new("/repo/.git/packed-refs")));
    assert!(!is_relevant_path(Path::new(
        "/repo/.git/worktrees/feat/logs/HEAD"
    )));
    assert!(!is_relevant_path(Path::new("/repo/.git/objects/ab/cdef")));
}

#[test]
fn app_focus_cycles_editor_normalizes_crlf_and_palette_actions_work() {
    let mut app = test_app();
    assert!(app.focus == Focus::Term);
    app.focus_next();
    assert!(app.focus == Focus::RemoteTerm);
    app.focus_next();
    assert!(app.focus == Focus::Files);
    app.focus_next();
    assert!(app.focus == Focus::History);
    app.focus_next();
    assert!(app.focus == Focus::Diff);
    app.focus_next();
    assert!(app.focus == Focus::Term);
    app.focus_prev();
    assert!(app.focus == Focus::Diff);
    app.focus_prev();
    assert!(app.focus == Focus::History);

    app.editor_cursor = 5;
    app.editor_scroll = (3, 4);
    app.open_editor("a.txt".into(), "line1\r\nline2\r\n".into());
    assert_eq!(app.editing_file.as_deref(), Some("a.txt"));
    assert_eq!(app.editor_buf, "line1\nline2\n");
    assert_eq!(app.editor_cursor, 0);
    assert_eq!(app.editor_scroll, (0, 0));

    app.execute_palette_action(PaletteAction::EditSelected);
    assert_eq!(app.status_msg, "No modified file selected");
    app.execute_palette_action(PaletteAction::CommitAll);
    assert!(app.commit_popup);
    app.execute_palette_action(PaletteAction::Quit);
    assert!(app.should_quit);
}

#[test]
fn open_selected_file_refuses_directories() {
    let mut app = test_app();
    app.files = vec![
        FileEntry {
            path: "target/".into(),
            status: FileStatus::New,
            stats: DiffStats::default(),
        },
        FileEntry {
            path: "src".into(),
            status: FileStatus::Modified,
            stats: DiffStats::default(),
        },
    ];

    app.selected_file = 0;
    app.open_selected_file();
    assert!(app.editing_file.is_none());
    assert_eq!(app.status_msg, "Cannot edit directory: target/");

    app.selected_file = 1;
    app.open_selected_file();
    assert!(app.editing_file.is_none());
    assert_eq!(app.status_msg, "Cannot edit directory: src");
}

#[test]
fn select_file_updates_selection_and_resets_diff_scroll() {
    let mut app = test_app();
    app.files = vec![
        FileEntry {
            path: "src/main.rs".into(),
            status: FileStatus::Modified,
            stats: DiffStats::default(),
        },
        FileEntry {
            path: "README.md".into(),
            status: FileStatus::Modified,
            stats: DiffStats::default(),
        },
    ];
    app.diff_scroll = 12;

    app.select_file(1);
    assert_eq!(app.selected_file, 1);
    assert_eq!(app.diff_scroll, 0);

    app.diff_scroll = 5;
    app.select_file(1);
    assert_eq!(app.diff_scroll, 5);

    app.select_file(99);
    assert_eq!(app.selected_file, 1);
}

#[test]
fn parses_agent_panel_settings_and_launchers() {
    let json = r#"{
        "agent_panel_width_percent": 40,
        "agent_panel_position": "left",
        "agent_launchers": [
            { "name": "Claude", "command": "claude --continue" },
            { "name": "Antigravity", "command": "agy", "active": false, "auto_resume": false, "width_percent": 55 },
            { "name": "Wide", "command": "wide", "width_percent": 99 },
            { "name": "NullWidth", "command": "nw", "width_percent": null }
        ]
    }"#;
    let s = Settings::from_json_str(json).unwrap();
    assert_eq!(s.agent_panel_width_percent, 40);
    assert_eq!(s.agent_panel_position, AgentPanelPosition::Left);
    assert_eq!(
        s.agent_launchers,
        vec![
            AgentLauncher {
                name: "Claude".into(),
                command: "claude --continue".into(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
            AgentLauncher {
                name: "Antigravity".into(),
                command: "agy".into(),
                active: false,
                auto_resume: false,
                width_percent: Some(55),
            },
            AgentLauncher {
                name: "Wide".into(),
                command: "wide".into(),
                active: true,
                auto_resume: true,
                width_percent: Some(80),
            },
            AgentLauncher {
                name: "NullWidth".into(),
                command: "nw".into(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
        ]
    );
    assert_eq!(s.active_agent_launchers().len(), 3);
    assert_eq!(s.active_agent_launchers()[0].0, 0);

    assert!(Settings::from_json_str(r#"{ "agent_panel_position": "top" }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "agent_launchers": "claude" }"#).is_err());
    assert!(Settings::from_json_str(r#"{ "agent_launchers": [{ "name": "OnlyName" }] }"#).is_err());
    assert!(
        Settings::from_json_str(
            r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "active": "yes" }] }"#
        )
        .is_err()
    );
    assert!(
        Settings::from_json_str(
            r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "auto_resume": "yes" }] }"#
        )
        .is_err()
    );
    assert!(
        Settings::from_json_str(
            r#"{ "agent_launchers": [{ "name": "Claude", "command": "claude", "width_percent": "wide" }] }"#
        )
        .is_err()
    );
    assert!(Settings::from_json_str(r#"{ "agent_panel_open": "yes" }"#).is_err());

    let updated = upsert_json_bool(Settings::default_json(), "agent_panel_open", false).unwrap();
    assert!(!Settings::from_json_str(&updated).unwrap().agent_panel_open);

    let added = upsert_json_bool(r#"{ "tab_size": 4 }"#, "agent_panel_open", false).unwrap();
    let parsed_added = Settings::from_json_str(&added).unwrap();
    assert_eq!(parsed_added.tab_size, 4);
    assert!(!parsed_added.agent_panel_open);
}

#[test]
fn agent_panel_toggles_focus_cycles_and_position_switches() {
    let mut app = test_app();
    assert!(!app.agent_panel_open);
    assert_eq!(app.settings.agent_panel_position, AgentPanelPosition::Right);

    app.execute_palette_action(PaletteAction::ToggleAgentPanel);
    assert!(app.agent_panel_open);
    assert!(app.focus == Focus::Agent);

    app.focus_next();
    assert!(app.focus == Focus::AgentQueue);
    app.focus_next();
    assert!(app.focus == Focus::Files);
    app.focus_prev();
    assert!(app.focus == Focus::AgentQueue);
    app.focus_prev();
    assert!(app.focus == Focus::Agent);
    app.focus_prev();
    assert!(app.focus == Focus::RemoteTerm);
    app.focus_prev();
    assert!(app.focus == Focus::Term);

    app.execute_palette_action(PaletteAction::ToggleAgentPosition);
    assert_eq!(app.settings.agent_panel_position, AgentPanelPosition::Left);

    app.execute_palette_action(PaletteAction::FocusAgent);
    assert!(app.focus == Focus::Agent);
    app.execute_palette_action(PaletteAction::ToggleAgentPanel);
    assert!(!app.agent_panel_open);
    assert!(app.focus == Focus::Files);
}

#[test]
fn agent_queue_add_edit_reorder_remove_and_send() {
    let mut app = test_app();

    // Add two messages via inline input
    app.start_agent_queue_add();
    assert_eq!(app.focus, Focus::AgentQueue);
    for c in "first task".chars() {
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["first task"]);
    assert_eq!(app.agent_queue_selected, 0);

    app.start_agent_queue_add();
    for c in "second task".chars() {
        app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["first task", "second task"]);
    assert_eq!(app.agent_queue_selected, 1);

    // Cancel add does not modify queue
    app.start_agent_queue_add();
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["first task", "second task"]);

    // Edit selected item
    app.start_agent_queue_edit();
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["first task", "second tass"]);

    // Move up
    app.move_agent_queue_selected(true);
    assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
    assert_eq!(app.agent_queue_selected, 0);

    // Reorder via keyboard shortcuts (Shift+Up/Down, Opt/Alt+Up/Down, K/J)
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
    assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
    assert_eq!(app.agent_queue_selected, 1);

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
    assert_eq!(app.agent_queue_selected, 0);

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
    assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
    assert_eq!(app.agent_queue_selected, 1);

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
    assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
    assert_eq!(app.agent_queue_selected, 0);

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
    assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
    assert_eq!(app.agent_queue_selected, 1);

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
    assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
    assert_eq!(app.agent_queue_selected, 0);

    // Sending without active agent keeps queue intact
    app.send_agent_queue_selected();
    assert!(app.agent_queue_pending_send.is_none());

    // Switching away from AgentQueue with empty input cancels editing
    app.start_agent_queue_add();
    assert!(app.agent_queue_editing.is_some());
    app.set_focus(Focus::Files);
    assert!(app.agent_queue_editing.is_none());

    // Switching away with non-empty input preserves the draft
    app.start_agent_queue_add();
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    app.set_focus(Focus::Files);
    assert!(app.agent_queue_editing.is_some());
    assert_eq!(app.agent_queue.len(), 2);

    // Sending with active agent dequeues, queues pending send (with submit = true), and focuses Agent
    app.agent_active_launcher = Some(0);
    app.set_focus(Focus::AgentQueue);
    app.send_agent_queue_selected();
    let pending = app.agent_queue_pending_send.take().expect("pending send");
    assert_eq!(pending.text, "second tass");
    assert!(pending.submit);
    assert_eq!(app.focus, Focus::Agent);
    assert_eq!(app.agent_queue, vec!["first task"]);

    // Inserting with active agent dequeues, queues pending send without submit, and focuses Agent
    app.set_focus(Focus::AgentQueue);
    app.insert_agent_queue_selected();
    let pending_insert = app.agent_queue_pending_send.take().expect("pending insert");
    assert_eq!(pending_insert.text, "first task");
    assert!(!pending_insert.submit);
    assert_eq!(app.focus, Focus::Agent);
    assert!(app.agent_queue.is_empty());

    // Remove and clear require confirmation
    app.agent_queue = vec!["only".into()];
    app.agent_queue_selected = 0;
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    assert!(app.confirm_agent_queue_delete.is_some());
    assert_eq!(app.agent_queue, vec!["only"]);
    app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
    assert!(app.confirm_agent_queue_delete.is_none());
    assert_eq!(app.agent_queue, vec!["only"]);
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
    assert!(app.confirm_agent_queue_delete.is_some());
    app.execute_palette_action(PaletteAction::AgentQueueDeleteConfirm);
    assert!(app.confirm_agent_queue_delete.is_none());
    assert!(app.agent_queue.is_empty());

    app.agent_queue = vec!["a".into(), "b".into()];
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
    assert_eq!(app.agent_queue, vec!["a", "b"]);
    assert!(app.confirm_agent_queue_delete.is_none());
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
    assert!(matches!(
        app.confirm_agent_queue_delete,
        Some(AgentQueueDeleteTarget::All(2))
    ));
    assert_eq!(app.agent_queue, vec!["a", "b"]);
    app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
    assert_eq!(app.agent_queue, vec!["a", "b"]);
    app.execute_palette_action(PaletteAction::AgentQueueClear);
    assert!(matches!(
        app.confirm_agent_queue_delete,
        Some(AgentQueueDeleteTarget::All(2))
    ));
    app.execute_palette_action(PaletteAction::AgentQueueDeleteConfirm);
    assert!(app.confirm_agent_queue_delete.is_none());
    assert!(app.agent_queue.is_empty());

    // Dispatching an item in the middle selects the previous item rather than advancing to the next
    app.agent_queue = (1..=7).map(|i| format!("item {i}")).collect();
    app.agent_queue_selected = 5; // item 6
    app.agent_active_launcher = Some(0);
    app.send_agent_queue_selected();
    let pending_mid = app.agent_queue_pending_send.take().expect("pending mid");
    assert_eq!(pending_mid.text, "item 6");
    assert_eq!(app.agent_queue_selected, 4); // item 5
    assert_eq!(app.agent_queue[app.agent_queue_selected], "item 5");
}

#[test]
fn agent_queue_persists_per_project_and_switches_cleanly() {
    let base = std::env::temp_dir().join(format!(
        "micro-ide-queue-persist-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    let proj_a = base.join("proj_a");
    let proj_b = base.join("proj_b");
    std::fs::create_dir_all(&proj_a).unwrap();
    std::fs::create_dir_all(&proj_b).unwrap();

    let mut app = test_app();
    app.agent_queue_path = project_agent_queue_path(&proj_a);

    // Add items including special characters & duplicates
    app.start_agent_queue_add();
    app.agent_queue_input = "fix \"quoted\" \\ path\nnext line".into();
    app.commit_agent_queue_input();

    app.start_agent_queue_add();
    app.agent_queue_input = "second item".into();
    app.commit_agent_queue_input();

    let queue_a_file = proj_a.join(".micro-ide/queue.json");
    assert!(queue_a_file.exists());
    assert_eq!(
        load_agent_queue_from_file(&queue_a_file),
        vec!["fix \"quoted\" \\ path\nnext line", "second item"]
    );

    // Reorder persists
    app.move_agent_queue_selected(true);
    assert_eq!(
        load_agent_queue_from_file(&queue_a_file),
        vec!["second item", "fix \"quoted\" \\ path\nnext line"]
    );

    // Switch to proj_b (starts empty, does not create queue.json until items are added)
    app.switch_agent_queue_project(&proj_b);
    assert!(app.agent_queue.is_empty());
    assert!(!proj_b.join(".micro-ide/queue.json").exists());

    app.start_agent_queue_add();
    app.agent_queue_input = "project b task".into();
    app.commit_agent_queue_input();
    assert!(proj_b.join(".micro-ide/queue.json").exists());

    // Switch back to proj_a -> restores proj_a's queue
    app.switch_agent_queue_project(&proj_a);
    assert_eq!(
        app.agent_queue,
        vec!["second item", "fix \"quoted\" \\ path\nnext line"]
    );

    // Clearing removes the queue file
    app.clear_agent_queue();
    assert!(!queue_a_file.exists());

    // Invalid JSON falls back to empty cleanly
    std::fs::write(&queue_a_file, "not json").unwrap();
    assert!(load_agent_queue_from_file(&queue_a_file).is_empty());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn agent_queue_word_navigation() {
    let mut app = test_app();
    app.start_agent_queue_add();
    app.agent_queue_input = "fix src/main.rs now".to_string();
    app.agent_queue_cursor = app.agent_queue_input.len();

    // Alt+Left moves backward by word
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 16); // "now"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 13); // "rs"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_cursor, 8); // "main"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 4); // "src"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 0); // "fix"

    // Alt+Right / Ctrl+Right / Alt+f moves forward by word
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 3); // after "fix"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
    assert_eq!(app.agent_queue_cursor, 7); // after "src"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_cursor, 12); // after "main"

    // Ctrl+E / End / Super+Right go to end; Ctrl+A / Home / Super+Left go to start
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_cursor, 0);
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::SUPER));
    assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::SUPER));
    assert_eq!(app.agent_queue_cursor, 0);

    // Word and line deletions (Alt+d, Ctrl+w, Ctrl+k, Ctrl+u)
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT));
    assert_eq!(app.agent_queue_input, " src/main.rs now");
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_input, " src/main.rs ");
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_input, " src");
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(app.agent_queue_input, "");
}

#[test]
fn wrapped_line_count_accounts_for_newlines_and_wrapping() {
    assert_eq!(wrapped_line_count("short", 20), 1);
    assert_eq!(wrapped_line_count("1234567890", 4), 3);
    assert_eq!(wrapped_line_count("line1\n\nline3", 10), 3);
}

#[cfg(not(windows))]
#[test]
fn nonexistent_agent_command_reports_failure_and_output() {
    let mut pty = PtySession::spawn(Some("micro_ide_nonexistent_cmd_99999"), (24, 80))
        .expect("shell should spawn");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let status = loop {
        if let Some(st) = pty.try_wait_exit() {
            break st;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for nonexistent command to exit; output: {:?}",
            pty.collect_output_summary()
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };

    assert!(!status.success());
    assert_ne!(status.exit_code(), 0);
    let output_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut output = pty.collect_output_summary();
    while !output.contains("micro_ide_nonexistent_cmd_99999")
        && std::time::Instant::now() < output_deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
        output = pty.collect_output_summary();
    }
    assert!(
        output.contains("micro_ide_nonexistent_cmd_99999"),
        "expected command name in PTY error output, got: {output:?}"
    );
}

#[test]
fn merge_missing_default_settings_adds_new_keys_and_preserves_existing() {
    let old = r#"{
  "theme": "themes/custom.json",
  "tab_size": 4
}
"#;
    let merged = merge_missing_default_settings(old, Settings::default_json())
        .expect("missing keys should be added");
    let parsed = Settings::from_json_str(&merged).expect("merged JSON should be valid");
    assert_eq!(parsed.theme_path.as_deref(), Some("themes/custom.json"));
    assert_eq!(parsed.tab_size, 4);
    assert_eq!(parsed.agent_launchers, Settings::default().agent_launchers);
    assert!(merge_missing_default_settings(&merged, Settings::default_json()).is_none());
}

#[test]
fn cycle_index_wraps_around_in_both_directions() {
    assert_eq!(cycle_index(0, 0, true), 0);
    assert_eq!(cycle_index(0, 0, false), 0);
    assert_eq!(cycle_index(0, 1, true), 0);
    assert_eq!(cycle_index(0, 1, false), 0);
    assert_eq!(cycle_index(0, 3, true), 1);
    assert_eq!(cycle_index(2, 3, true), 0);
    assert_eq!(cycle_index(0, 3, false), 2);
    assert_eq!(cycle_index(2, 3, false), 1);
}

#[test]
fn page_index_clamps_without_wrapping() {
    assert_eq!(page_index(0, 0, 10, true), 0);
    assert_eq!(page_index(0, 0, 10, false), 0);
    assert_eq!(page_index(0, 25, 10, true), 10);
    assert_eq!(page_index(20, 25, 10, true), 24);
    assert_eq!(page_index(24, 25, 10, false), 14);
    assert_eq!(page_index(5, 25, 10, false), 0);
    assert_eq!(page_index(0, 5, 0, true), 1);
}

#[test]
fn page_nav_direction_supports_standard_and_macos_keys() {
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), true),
        Some(PageDir::Up)
    );
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE), true),
        Some(PageDir::Down)
    );
    // macOS Terminal.app Shift+Fn+Up/Down sends Shift+PageUp/PageDown
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT), false),
        Some(PageDir::Up)
    );
    assert_eq!(
        page_nav_direction_ct(
            &KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT),
            false
        ),
        Some(PageDir::Down)
    );
    // macOS Opt+Up/Down (Alt+Up/Down)
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), true),
        Some(PageDir::Up)
    );
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), true),
        Some(PageDir::Down)
    );
    // Disabled where Alt+Up/Down is used for reordering (AgentQueue, TerminalCommands)
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT), false),
        None
    );
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT), false),
        None
    );
    // Ctrl+PageUp/Down ignored
    assert_eq!(
        page_nav_direction_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::CONTROL), true),
        None
    );
}

#[test]
fn pty_scrollback_page_dir_matches_shift_and_alt_page_keys_only() {
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::SHIFT)),
        Some(PageDir::Up)
    );
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT)),
        Some(PageDir::Down)
    );
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::ALT)),
        Some(PageDir::Up)
    );
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::ALT)),
        Some(PageDir::Down)
    );
    // Plain PageUp/PageDown pass straight to the PTY app
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
        None
    );
    assert_eq!(
        pty_scrollback_page_dir_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        None
    );
}

#[test]
fn scroll_pty_page_adjusts_normal_scrollback_and_skips_alt_screen() {
    let parser = std::sync::Arc::new(std::sync::Mutex::new(new_vt100_parser(4, 20, 100)));
    {
        let mut p = parser.lock().unwrap();
        for i in 0..20 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
    }
    assert!(scroll_pty_page(&parser, true, 5));
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 5);
    assert!(scroll_pty_page(&parser, false, 3));
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 2);
    assert!(scroll_pty_page(&parser, false, 10));
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);

    // Alternate screen should NOT be intercepted so pagers/editors handle it
    parser.lock().unwrap().process(b"\x1b[?1049h");
    assert!(!scroll_pty_page(&parser, true, 5));
}

#[test]
fn csi_3j_clears_pty_scrollback() {
    let parser = std::sync::Arc::new(std::sync::Mutex::new(new_vt100_parser(4, 20, 100)));
    {
        let mut p = parser.lock().unwrap();
        for i in 0..20 {
            process_vt100_bytes(&mut p, format!("line {i}\r\n").as_bytes());
        }
    }
    assert!(scroll_pty_page(&parser, true, 5));
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 5);

    {
        let mut p = parser.lock().unwrap();
        process_vt100_bytes(&mut p, b"\x1b[2J\x1b[3J\x1b[H");
    }
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);
    // After CSI 3 J, scrollback is empty so scrolling up stays at 0.
    assert!(scroll_pty_page(&parser, true, 5));
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);
}

#[test]
fn agent_queue_supports_page_up_and_page_down_without_breaking_alt_reorder() {
    let mut app = test_app();
    app.agent_queue = (0..15).map(|i| format!("item {i}")).collect();
    app.agent_queue_viewport_height = 5;
    app.agent_queue_selected = 0;

    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    assert_eq!(app.agent_queue_selected, 5);
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::SHIFT));
    assert_eq!(app.agent_queue_selected, 10);
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
    assert_eq!(app.agent_queue_selected, 5);

    // Alt+Up still reorders instead of paging
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
    assert_eq!(app.agent_queue_selected, 4);
    assert_eq!(app.agent_queue[4], "item 5");
}

#[test]
fn file_status_maps_git2_flags_to_badges_and_colors() {
    let theme = Theme::default();

    assert_eq!(FileStatus::from_git2(Status::WT_NEW), FileStatus::New);
    assert_eq!(FileStatus::from_git2(Status::INDEX_NEW), FileStatus::New);
    assert_eq!(FileStatus::New.badge(), "A");
    assert_eq!(FileStatus::New.color(&theme), theme.diff_add_color.into());

    assert_eq!(
        FileStatus::from_git2(Status::WT_MODIFIED),
        FileStatus::Modified
    );
    assert_eq!(
        FileStatus::from_git2(Status::INDEX_MODIFIED),
        FileStatus::Modified
    );
    assert_eq!(FileStatus::Modified.badge(), "M");
    assert_eq!(
        FileStatus::Modified.color(&theme),
        theme.accent_color.into()
    );

    assert_eq!(
        FileStatus::from_git2(Status::WT_DELETED),
        FileStatus::Deleted
    );
    assert_eq!(
        FileStatus::from_git2(Status::INDEX_DELETED),
        FileStatus::Deleted
    );
    assert_eq!(FileStatus::Deleted.badge(), "D");
    assert_eq!(
        FileStatus::Deleted.color(&theme),
        theme.diff_del_color.into()
    );

    assert_eq!(
        FileStatus::from_git2(Status::INDEX_DELETED | Status::WT_NEW),
        FileStatus::New
    );
}

#[test]
fn editor_gutter_width_scales_with_line_count() {
    assert_eq!(editor_gutter_width(1), 3);
    assert_eq!(editor_gutter_width(9), 3);
    assert_eq!(editor_gutter_width(10), 4);
    assert_eq!(editor_gutter_width(999), 5);
}

#[test]
fn editor_goto_line_and_search_next_work_with_wrap_around() {
    let mut app = test_app();
    app.open_editor(
        "test.rs".into(),
        "alpha\nbeta Alpha\ngamma\nALPHA delta".into(),
    );
    let viewport = Rect::new(0, 0, 40, 2);

    app.editor_goto_line(3, viewport.into());
    assert_eq!(
        line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
        (2, 0)
    );
    app.editor_goto_line(99, viewport.into());
    assert_eq!(
        line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
        (3, 0)
    );

    app.editor_cursor = 0;
    app.editor_search_query = "alpha".into();
    assert!(app.editor_find_next(false, viewport.into()));
    assert_eq!(app.editor_cursor, 0);

    assert!(app.editor_find_next(true, viewport.into()));
    assert_eq!(
        line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
        (1, 5)
    );

    assert!(app.editor_find_next(true, viewport.into()));
    assert_eq!(
        line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
        (3, 0)
    );

    assert!(app.editor_find_next(true, viewport.into()));
    assert_eq!(app.editor_cursor, 0);

    assert_eq!(find_next_match("hello", "missing", 0), None);
    let line = highlight_editor_line("\talpha", "alpha", 4, &Theme::default());
    assert_eq!(line.spans.len(), 2);
    assert_eq!(line.spans[0].content.as_ref(), "    ");
    assert_eq!(line.spans[1].content.as_ref(), "alpha");
}

#[test]
fn parses_open_folder_command_settings() {
    let null_cfg = Settings::from_json_str(r#"{ "open_folder_command": null }"#).unwrap();
    assert_eq!(null_cfg.open_folder_command, None);

    let empty_cfg = Settings::from_json_str(r#"{ "open_folder_command": "   " }"#).unwrap();
    assert_eq!(empty_cfg.open_folder_command, None);

    let vscode_cfg = Settings::from_json_str(r#"{ "open_folder_command": "code ." }"#).unwrap();
    assert_eq!(vscode_cfg.open_folder_command.as_deref(), Some("code ."));

    let escaped_cfg =
        Settings::from_json_str(r#"{ "open_folder_command": "open -a \"Visual Studio Code\" ." }"#)
            .unwrap();
    assert_eq!(
        escaped_cfg.open_folder_command.as_deref(),
        Some("open -a \"Visual Studio Code\" .")
    );

    assert!(Settings::from_json_str(r#"{ "open_folder_command": 42 }"#).is_err());
}

#[test]
fn builds_default_and_custom_open_folder_specs() {
    let root = Path::new("/tmp/my repo/");
    let default_spec = build_open_folder_spec(None, root);
    assert_eq!(default_spec.cwd, normalize_path(root));
    #[cfg(target_os = "macos")]
    assert_eq!(default_spec.program, "open");
    #[cfg(windows)]
    assert_eq!(default_spec.program, "explorer");
    #[cfg(not(any(target_os = "macos", windows)))]
    assert_eq!(default_spec.program, "xdg-open");
    assert_eq!(
        default_spec.args,
        vec![normalize_path(root).to_string_lossy().to_string()]
    );

    let custom_spec = build_open_folder_spec(Some("code ."), root);
    assert_eq!(custom_spec.cwd, normalize_path(root));
    #[cfg(windows)]
    assert_eq!(custom_spec.args, vec!["/C", "code ."]);
    #[cfg(not(windows))]
    assert_eq!(custom_spec.args, vec!["-lc", "code ."]);

    let expanded_unquoted =
        expand_folder_command_template("code {path}", Path::new("/tmp/my repo"));
    #[cfg(windows)]
    assert_eq!(expanded_unquoted, "code \"/tmp/my repo\"");
    #[cfg(not(windows))]
    assert_eq!(expanded_unquoted, "code '/tmp/my repo'");

    let expanded_quoted =
        expand_folder_command_template("code \"{path}\"", Path::new("/tmp/my repo"));
    assert_eq!(expanded_quoted, "code \"/tmp/my repo\"");

    assert_eq!(files_open_button_label(Some("code .")), "↗ Open");
    #[cfg(target_os = "macos")]
    assert_eq!(files_open_button_label(None), "↗ Finder");
    #[cfg(windows)]
    assert_eq!(files_open_button_label(None), "↗ Explorer");
    #[cfg(not(any(target_os = "macos", windows)))]
    assert_eq!(files_open_button_label(None), "↗ Open");

    let palette_matches = filtered_palette_items("open folder");
    assert_eq!(palette_matches.len(), 1);
    assert_eq!(palette_matches[0].label, OPEN_FOLDER_PALETTE_LABEL);
    assert_eq!(
        ShortcutsConfig::default()
            .palette_shortcut(palette_matches[0].action, palette_matches[0].shortcut),
        "F9"
    );

    let file_spec_default = build_open_file_spec(None, root, Path::new("src/main.rs"));
    assert_eq!(file_spec_default.cwd, normalize_path(root));
    assert!(
        file_spec_default.args[0].ends_with("src/main.rs")
            || file_spec_default.args[0].ends_with("src\\main.rs")
    );

    #[cfg(not(windows))]
    {
        let file_spec_custom = build_open_file_spec(Some("code ."), root, Path::new("src/main.rs"));
        assert!(
            file_spec_custom.args[1].contains("code . ")
                && file_spec_custom.args[1].contains("src/main.rs")
        );

        let file_spec_templated =
            build_open_file_spec(Some("code {path}"), root, Path::new("src/main.rs"));
        assert!(
            file_spec_templated.args[1].starts_with("code '")
                && file_spec_templated.args[1].contains("src/main.rs")
        );
    }

    let repo_root = resolve_repo_root();
    assert!(repo_root.is_dir());

    let bad_spec = FolderOpenSpec {
        program: "micro_ide_nonexistent_opener_99999".to_string(),
        args: vec![],
        cwd: repo_root,
    };
    assert!(spawn_open_folder(&bad_spec).is_err());
}

#[test]
fn builds_new_instance_spec_for_current_platform() {
    let exe = Path::new("/usr/local/bin/micro-ide");
    let root = Path::new("/tmp/my repo/");
    let spec = build_new_instance_spec(exe, root);
    assert_eq!(spec.cwd, normalize_path(root));

    #[cfg(target_os = "macos")]
    {
        assert_eq!(spec.program, "open");
        assert_eq!(
            spec.args,
            vec![
                "-na",
                "Terminal",
                "--env",
                "MICRO_IDE_CWD=/tmp/my repo",
                "/usr/local/bin/micro-ide",
            ]
        );
    }

    #[cfg(windows)]
    {
        assert_eq!(spec.program, "cmd.exe");
        assert_eq!(spec.args[0], "/C");
        assert_eq!(spec.args[1], "start");
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        assert_eq!(spec.args[0], "-lc");
        assert!(spec.args[1].contains("/usr/local/bin/micro-ide"));
    }

    let matches = filtered_palette_items("new instance");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].label, "App: New Instance");
}

#[test]
fn builds_external_terminal_spec_and_palette_entry() {
    let dir = Path::new("/tmp/my repo/");
    let spec = build_external_terminal_spec(dir);
    assert_eq!(spec.cwd, normalize_path(dir));

    #[cfg(target_os = "macos")]
    {
        assert_eq!(spec.program, "open");
        assert_eq!(spec.args, vec!["-a", "Terminal", "/tmp/my repo"]);
    }

    #[cfg(windows)]
    {
        assert_eq!(spec.program, "cmd.exe");
        assert_eq!(spec.args[0], "/C");
        assert_eq!(spec.args[1], "start");
        assert_eq!(spec.args[5], "cmd.exe");
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    {
        assert_eq!(spec.args[0], "-lc");
        assert!(spec.args[1].contains("/tmp/my repo"));
    }

    let matches = filtered_palette_items("open external");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].label, "Terminal: Open External");
    assert_eq!(matches[0].action, PaletteAction::OpenExternalTerminal);

    let mut app = test_app();
    app.focus = Focus::Term;
    let term_entries = app.context_palette_entries();
    assert!(
        term_entries
            .iter()
            .take(4)
            .any(|e| e.action == PaletteAction::OpenExternalTerminal)
    );
}

#[test]
fn files_summary_line_formats_counts_and_styles() {
    let theme = Theme::default();

    let empty = files_summary_line(0, DiffStats::default(), &theme);
    assert_eq!(empty.to_string(), "  0 files · +0 -0");
    assert_eq!(empty.spans[0].style.fg, Some(theme.status_color.into()));
    assert_eq!(empty.spans[2].style.fg, Some(theme.muted_color.into()));
    assert_eq!(empty.spans[4].style.fg, Some(theme.muted_color.into()));

    let single_add = files_summary_line(
        1,
        DiffStats {
            insertions: 7,
            deletions: 0,
        },
        &theme,
    );
    assert_eq!(single_add.to_string(), "  1 file · +7 -0");
    assert_eq!(
        single_add.spans[0].style.fg,
        Some(theme.status_color.into())
    );
    assert_eq!(
        single_add.spans[2].style.fg,
        Some(theme.diff_add_color.into())
    );
    assert_eq!(single_add.spans[4].style.fg, Some(theme.muted_color.into()));

    let mixed = files_summary_line(
        3,
        DiffStats {
            insertions: 120,
            deletions: 45,
        },
        &theme,
    );
    assert_eq!(mixed.to_string(), "  3 files · +120 -45");
    assert_eq!(mixed.spans[0].style.fg, Some(theme.status_color.into()));
    assert_eq!(mixed.spans[2].style.fg, Some(theme.diff_add_color.into()));
    assert_eq!(mixed.spans[4].style.fg, Some(theme.diff_del_color.into()));
}

#[test]
fn files_panel_rows_reserves_summary_row_when_tall_enough() {
    let (header, parent, local, body) = files_panel_rows(Rect::new(2, 4, 30, 8), false);
    assert_eq!(header, Rect::new(2, 4, 30, 1));
    assert_eq!(parent, None);
    assert_eq!(local, Some(Rect::new(2, 5, 30, 1)));
    assert_eq!(body, Rect::new(2, 6, 30, 6));

    let (header_pr, parent_pr, local_pr, body_pr) = files_panel_rows(Rect::new(2, 4, 30, 8), true);
    assert_eq!(header_pr, Rect::new(2, 4, 30, 1));
    assert_eq!(parent_pr, Some(Rect::new(2, 5, 30, 1)));
    assert_eq!(local_pr, Some(Rect::new(2, 6, 30, 1)));
    assert_eq!(body_pr, Rect::new(2, 7, 30, 5));

    let (header_tight, parent_tight, local_tight, body_tight) =
        files_panel_rows(Rect::new(2, 4, 30, 3), true);
    assert_eq!(header_tight, Rect::new(2, 4, 30, 1));
    assert_eq!(parent_tight, None);
    assert_eq!(local_tight, Some(Rect::new(2, 5, 30, 1)));
    assert_eq!(body_tight, Rect::new(2, 6, 30, 1));

    let (header_small, parent_small, local_small, body_small) =
        files_panel_rows(Rect::new(2, 4, 30, 2), true);
    assert_eq!(header_small, Rect::new(2, 4, 30, 1));
    assert_eq!(parent_small, None);
    assert_eq!(local_small, None);
    assert_eq!(body_small, Rect::new(2, 5, 30, 1));
}

#[test]
fn parent_summary_line_formats_branch_and_stats() {
    let theme = Theme::default();

    let empty_pr = ParentDiffStats {
        base_branch: "main".into(),
        files_changed: 0,
        stats: DiffStats::default(),
    };
    let line_empty = parent_summary_line(&empty_pr, 40, &theme);
    assert_eq!(line_empty.to_string(), "  vs main (0) · +0 -0");
    assert_eq!(
        line_empty.spans[0].style.fg,
        Some(theme.status_color.into())
    );
    assert_eq!(line_empty.spans[2].style.fg, Some(theme.muted_color.into()));
    assert_eq!(line_empty.spans[4].style.fg, Some(theme.muted_color.into()));

    let active_pr = ParentDiffStats {
        base_branch: "main".into(),
        files_changed: 7,
        stats: DiffStats {
            insertions: 1299,
            deletions: 445,
        },
    };
    let line_active = parent_summary_line(&active_pr, 40, &theme);
    assert_eq!(line_active.to_string(), "  vs main (7) · +1299 -445");
    assert_eq!(
        line_active.spans[0].style.fg,
        Some(theme.status_color.into())
    );
    assert_eq!(
        line_active.spans[2].style.fg,
        Some(theme.diff_add_color.into())
    );
    assert_eq!(
        line_active.spans[4].style.fg,
        Some(theme.diff_del_color.into())
    );

    let long_branch_pr = ParentDiffStats {
        base_branch: "feature/very-long-parent-branch-name".into(),
        files_changed: 7,
        stats: DiffStats {
            insertions: 120,
            deletions: 45,
        },
    };
    let line_truncated = parent_summary_line(&long_branch_pr, 32, &theme);
    assert_eq!(
        line_truncated.to_string(),
        "  vs feature/ver… (7) · +120 -45"
    );
    assert_eq!(line_truncated.to_string().chars().count(), 32);
}

#[test]
fn compute_repo_diff_stats_counts_staged_unstaged_deleted_and_untracked() {
    let dir =
        std::env::temp_dir().join(format!("micro-ide-diff-stats-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();

    // Unborn HEAD: staged + untracked files both count as insertions
    std::fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(dir.join("keep.txt"), "a\nb\nc\n").unwrap();
    std::fs::write(dir.join("del_wt.txt"), "d1\nd2\n").unwrap();
    std::fs::write(dir.join("del_idx.txt"), "e1\ne2\ne3\n").unwrap();
    std::fs::write(dir.join("staged_mod.txt"), "s1\ns2\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        idx.write().unwrap();
    }
    std::fs::write(dir.join("untracked_pre.txt"), "u1\nu2\n").unwrap();
    std::fs::write(dir.join("ignored.txt"), "x\ny\nz\n").unwrap();
    // .gitignore (1) + keep (3) + del_wt (2) + del_idx (3) + staged_mod (2) + untracked_pre (2) = 13
    assert_eq!(
        compute_repo_diff_stats(&repo),
        DiffStats {
            insertions: 13,
            deletions: 0,
        }
    );

    // Commit base files (removing untracked_pre first so working tree becomes clean)
    std::fs::remove_file(dir.join("untracked_pre.txt")).unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        idx.write().unwrap();
        let tree_id = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
    }

    // Clean working tree (ignored.txt still exists and must not be counted)
    assert_eq!(
        compute_repo_diff_stats(&repo),
        DiffStats {
            insertions: 0,
            deletions: 0,
        }
    );

    // 1. Unstaged modification: keep.txt ("a\nb\nc\n" -> "a\nB\nc\nd\n") => +2 -1
    std::fs::write(dir.join("keep.txt"), "a\nB\nc\nd\n").unwrap();

    // 2. Staged modification: staged_mod.txt ("s1\ns2\n" -> "S1\ns2\ns3\n") => +2 -1
    std::fs::write(dir.join("staged_mod.txt"), "S1\ns2\ns3\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("staged_mod.txt")).unwrap();
        idx.write().unwrap();
    }

    // 3. Unstaged deletion: del_wt.txt (2 lines) => +0 -2
    std::fs::remove_file(dir.join("del_wt.txt")).unwrap();

    // 4. Staged deletion: del_idx.txt (3 lines) => +0 -3
    std::fs::remove_file(dir.join("del_idx.txt")).unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.remove_path(Path::new("del_idx.txt")).unwrap();
        idx.write().unwrap();
    }

    // 5. Staged new file then edited further in workdir: staged_new.txt (3 lines total) => +3 -0
    std::fs::write(dir.join("staged_new.txt"), "n1\nn2\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("staged_new.txt")).unwrap();
        idx.write().unwrap();
    }
    std::fs::write(dir.join("staged_new.txt"), "n1\nn2\nn3\n").unwrap();

    // Also edit staged_mod.txt again in workdir ("s1\ns2\n" -> "S1\ns2\ns3\ns4\n") => +3 -1 net vs HEAD
    std::fs::write(dir.join("staged_mod.txt"), "S1\ns2\ns3\ns4\n").unwrap();

    // 6. Untracked file inside a nested untracked directory (3 lines) => +3 -0
    std::fs::create_dir_all(dir.join("nested/sub")).unwrap();
    std::fs::write(dir.join("nested/sub/new.txt"), "x1\nx2\nx3\n").unwrap();

    // 7. Binary untracked file => +0 -0
    std::fs::write(dir.join("blob.bin"), [0u8, 1, 2, 255, 0, 42]).unwrap();

    // Totals: insertions = 2 (keep) + 3 (staged_mod) + 3 (staged_new) + 3 (nested) = 11
    //         deletions  = 1 (keep) + 1 (staged_mod) + 2 (del_wt) + 3 (del_idx) = 7
    assert_eq!(
        compute_repo_diff_stats(&repo),
        DiffStats {
            insertions: 11,
            deletions: 7,
        }
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_git_diff_includes_staged_unstaged_and_untracked() {
    let dir = std::env::temp_dir().join(format!("micro-ide-git-diff-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();
    std::fs::write(dir.join("file.txt"), "line1\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        idx.write().unwrap();
        let tree_id = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
            .unwrap();
    }

    let settings = Settings::default();
    let line_text = |lines: &[StyledLine]| -> String {
        lines
            .iter()
            .map(StyledLine::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    };

    // Unstaged modification
    std::fs::write(dir.join("file.txt"), "line1\nunstaged\n").unwrap();
    let unstaged = line_text(&compute_git_diff(&repo, &settings, Some("file.txt")));
    assert!(unstaged.contains("+unstaged"), "got: {unstaged}");

    // Staged modification (index == workdir, HEAD != index)
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("file.txt")).unwrap();
        idx.write().unwrap();
    }
    let staged = line_text(&compute_git_diff(&repo, &settings, Some("file.txt")));
    assert!(staged.contains("+unstaged"), "got: {staged}");

    // Untracked file
    std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
    let untracked = line_text(&compute_git_diff(&repo, &settings, Some("new.txt")));
    assert!(untracked.contains("+hello"), "got: {untracked}");

    // Untracked file inside a new (untracked) subdirectory
    std::fs::create_dir_all(dir.join("tools")).unwrap();
    std::fs::write(dir.join("tools/export_vsr_to_onnx.py"), "print('ok')\n").unwrap();
    let nested_untracked = line_text(&compute_git_diff(
        &repo,
        &settings,
        Some("tools/export_vsr_to_onnx.py"),
    ));
    assert!(
        nested_untracked.contains("+print('ok')"),
        "got: {nested_untracked}"
    );

    // Staged new file in root
    std::fs::write(dir.join("staged_new.txt"), "staged_line\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("staged_new.txt"))
            .unwrap();
        idx.write().unwrap();
    }
    let staged_new = line_text(&compute_git_diff(&repo, &settings, Some("staged_new.txt")));
    assert!(
        staged_new.contains("+staged_line"),
        "staged_new got: {staged_new}"
    );

    // Uppercase untracked file in root with core.ignorecase = true (macOS default)
    repo.config()
        .unwrap()
        .set_bool("core.ignorecase", true)
        .unwrap();
    std::fs::write(dir.join("UpperCase.py"), "x = 1\n").unwrap();
    let upper_untracked = line_text(&compute_git_diff(&repo, &settings, Some("UpperCase.py")));
    assert!(
        upper_untracked.contains("+x = 1"),
        "upper_untracked got: {upper_untracked}"
    );

    // Untracked file without trailing newline
    std::fs::write(dir.join("no_nl.py"), "hello").unwrap();
    let no_nl = line_text(&compute_git_diff(&repo, &settings, Some("no_nl.py")));
    assert!(no_nl.contains("+hello"), "no_nl got: {no_nl}");
    assert!(
        no_nl.contains("\\ No newline at end of file"),
        "no_nl got: {no_nl}"
    );
    assert!(
        !no_nl.contains("<\\") && !no_nl.contains(">\\") && !no_nl.contains("=\\"),
        "unexpected eofnl origin prefix in: {no_nl}"
    );

    // Unborn HEAD (repo with no commits yet) + untracked file in root
    let unborn_dir =
        std::env::temp_dir().join(format!("micro-ide-git-diff-unborn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&unborn_dir);
    std::fs::create_dir_all(&unborn_dir).unwrap();
    let unborn_repo = Repository::init(&unborn_dir).unwrap();
    std::fs::write(unborn_dir.join("first.py"), "a = 1\n").unwrap();
    let unborn_diff = line_text(&compute_git_diff(&unborn_repo, &settings, Some("first.py")));
    let _ = std::fs::remove_dir_all(&unborn_dir);
    assert!(
        unborn_diff.contains("+a = 1"),
        "unborn_diff got: {unborn_diff}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_git_diff_shows_whitespace_only_notice_when_ignore_ws_enabled() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro-ide-git-diff-ws-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Test", "test@example.com").unwrap();

    std::fs::write(dir.join("ws.txt"), "hello world\n").unwrap();
    let tree_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("ws.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree = repo.find_tree(tree_oid).unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();

    let line_text = |lines: &[StyledLine]| -> String {
        lines
            .iter()
            .map(StyledLine::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    };

    let mut settings = Settings {
        diff_ignore_whitespace: true,
        ..Settings::default()
    };

    // Clean file should still say "No diff for ..." / "Clean working tree"
    let clean_file = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
    assert_eq!(clean_file, "No diff for ws.txt");
    let clean_repo = line_text(&compute_git_diff(&repo, &settings, None));
    assert_eq!(clean_repo, "Clean working tree");

    // Whitespace-only edit with ignore-ws enabled shows explicit notice
    std::fs::write(dir.join("ws.txt"), "hello    world\n").unwrap();
    let ws_file = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
    assert_eq!(ws_file, "Whitespace-only changes (hidden by ignore-ws)");
    let ws_repo = line_text(&compute_git_diff(&repo, &settings, None));
    assert_eq!(ws_repo, "Whitespace-only changes (hidden by ignore-ws)");

    // With ignore-ws disabled, the actual diff is shown
    settings.diff_ignore_whitespace = false;
    let shown = line_text(&compute_git_diff(&repo, &settings, Some("ws.txt")));
    assert!(shown.contains("-hello world"), "shown got: {shown}");
    assert!(shown.contains("+hello    world"), "shown got: {shown}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compute_parent_diff_stats_uses_merge_base_to_workdir_and_detects_stacked_branches() {
    let dir =
        std::env::temp_dir().join(format!("micro-ide-parent-diff-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();

    let commit_all = |repo: &Repository, msg: &str| {
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        idx.write().unwrap();
        let tree_id = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let parent = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let parents: Vec<&git2::Commit> = parent.iter().collect();
        repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &parents)
            .unwrap()
    };

    // Initial commit on default branch, ensure branch is named "main"
    std::fs::write(dir.join("base.txt"), "1\n2\n3\n").unwrap();
    let main_c0 = commit_all(&repo, "init");
    let head_branch = repo.head().unwrap().shorthand().unwrap().to_string();
    if head_branch != "main" {
        repo.find_branch(&head_branch, git2::BranchType::Local)
            .unwrap()
            .rename("main", true)
            .unwrap();
    }

    // On main itself: no parent comparison
    assert_eq!(compute_parent_diff_stats(&repo), None);

    // Create feature branch "feat-1" from main
    let main_commit = repo.find_commit(main_c0).unwrap();
    repo.branch("feat-1", &main_commit, false).unwrap();
    repo.set_head("refs/heads/feat-1").unwrap();

    // Commit on feat-1: modify base.txt (+1 -1) and add f1.txt (+2 -0)
    std::fs::write(dir.join("base.txt"), "1\n2b\n3\n").unwrap();
    std::fs::write(dir.join("f1.txt"), "a\nb\n").unwrap();
    let feat1_c1 = commit_all(&repo, "feat-1 commit");

    // Advance main with an unrelated commit (must NOT affect feat-1's merge-base diff!)
    repo.set_head("refs/heads/main").unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
    std::fs::write(dir.join("other_on_main.txt"), "m1\nm2\nm3\nm4\n").unwrap();
    commit_all(&repo, "unrelated main commit");

    // Switch back to feat-1 and add uncommitted local workdir changes (+2 -0 in untracked)
    repo.set_head("refs/heads/feat-1").unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
    std::fs::write(dir.join("wip.txt"), "w1\nw2\n").unwrap();

    // Expected vs main: base.txt (+1 -1), f1.txt (+2 -0), wip.txt (+2 -0) => 3 files, +5 -1
    assert_eq!(
        compute_parent_diff_stats(&repo),
        Some(ParentDiffStats {
            base_branch: "main".into(),
            files_changed: 3,
            stats: DiffStats {
                insertions: 5,
                deletions: 1,
            },
        })
    );

    // Create stacked branch "feat-2" from feat-1 (after committing wip.txt on feat-1 first)
    commit_all(&repo, "feat-1 wip");
    let feat1_tip = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("feat-2", &feat1_tip, false).unwrap();
    repo.set_head("refs/heads/feat-2").unwrap();
    std::fs::write(dir.join("f2.txt"), "z1\nz2\nz3\n").unwrap();
    commit_all(&repo, "feat-2 commit");
    let _ = feat1_c1;

    assert_eq!(
        compute_parent_diff_stats(&repo),
        Some(ParentDiffStats {
            base_branch: "feat-1".into(),
            files_changed: 1,
            stats: DiffStats {
                insertions: 3,
                deletions: 0,
            },
        })
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn format_diff_line_renders_old_and_new_line_numbers() {
    let theme = Theme::default();

    assert_eq!(
        format_diff_line('F', None, None, "diff --git a/f b/f", 2, &theme),
        None
    );

    let ctx = format_diff_line(' ', Some(10), Some(12), "unchanged", 2, &theme).unwrap();
    assert_eq!(ctx.spans.len(), 2);
    assert_eq!(ctx.spans[0].text.as_str(), "  10   12 │ ");
    assert_eq!(ctx.spans[0].style.fg, Some(theme.muted_color));
    assert_eq!(ctx.spans[1].text.as_str(), " unchanged");
    assert_eq!(ctx.spans[1].style.fg, Some(DomainColor::Reset));

    let add = format_diff_line('+', None, Some(13), "\tadded", 4, &theme).unwrap();
    assert_eq!(add.spans[0].text.as_str(), "       13 │ ");
    assert_eq!(add.spans[1].text.as_str(), "+    added");
    assert_eq!(add.spans[1].style.fg, Some(theme.diff_add_color));

    let del = format_diff_line('-', Some(11), None, "removed", 2, &theme).unwrap();
    assert_eq!(del.spans[0].text.as_str(), "  11      │ ");
    assert_eq!(del.spans[1].text.as_str(), "-removed");
    assert_eq!(del.spans[1].style.fg, Some(theme.diff_del_color));

    let hdr = format_diff_line(
        'H',
        None,
        None,
        "@@ -10,3 +12,3 @@ #[derive(Clone, PartialEq, Eq, Debug)]
enum RevertTarget {
File(String),
All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HistoryResetMode {
Soft,
Hard,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct HistoryResetTarget {
hash: String,
summary: String,
mode: HistoryResetMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagModalField {
Name,
Message,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TagModalState {
hash: String,
summary: String,
tag_name: String,
tag_message: String,
active_field: TagModalField,
last_annotated_tag: Option<String>,
push_tag: bool,
}

struct PendingAgentQueueSend {
text: String,
submit: bool,
}

struct App {",
        2,
        &theme,
    )
    .unwrap();
    assert_eq!(hdr.spans.len(), 1);
    assert_eq!(
        hdr.spans[0].text.as_str(),
        "───────── │ #[derive(Clone, PartialEq, Eq, Debug)]
enum RevertTarget {
File(String),
All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HistoryResetMode {
Soft,
Hard,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct HistoryResetTarget {
hash: String,
summary: String,
mode: HistoryResetMode,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TagModalField {
Name,
Message,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TagModalState {
hash: String,
summary: String,
tag_name: String,
tag_message: String,
active_field: TagModalField,
last_annotated_tag: Option<String>,
push_tag: bool,
}

struct PendingAgentQueueSend {
text: String,
submit: bool,
}

struct App {"
    );
    assert_eq!(hdr.spans[0].style.fg, Some(theme.diff_hunk_color));

    let hdr_no_ctx = format_diff_line('H', None, None, "@@ -1,3 +1,3 @@", 2, &theme).unwrap();
    assert_eq!(hdr_no_ctx.spans[0].text.as_str(), "─────────");

    for origin in ['<', '>', '='] {
        let eofnl = format_diff_line(
            origin,
            None,
            None,
            "\n\\ No newline at end of file",
            2,
            &theme,
        )
        .unwrap();
        assert_eq!(eofnl.spans[0].text.as_str(), "\\ No newline at end of file");
        assert_eq!(eofnl.spans[0].style.fg, Some(theme.muted_color));
    }
}

#[test]
fn format_diff_lines_aligns_gutter_across_digit_boundaries() {
    let theme = Theme::default();
    let raw = vec![
        (
            'H',
            None,
            None,
            "@@ -9998,4 +9998,5 @@ fn big_file()".to_string(),
        ),
        (' ', Some(9999), Some(9999), "ctx".to_string()),
        ('-', Some(10000), None, "old".to_string()),
        ('+', None, Some(10000), "new".to_string()),
        ('+', None, Some(10001), "new2".to_string()),
    ];

    let lines = format_diff_lines(&raw, 2, &theme);
    assert_eq!(lines.len(), 5);
    assert_eq!(
        lines[0].spans[0].text.as_str(),
        "─────────── │ fn big_file()"
    );
    assert_eq!(lines[1].spans[0].text.as_str(), " 9999  9999 │ ");
    assert_eq!(lines[2].spans[0].text.as_str(), "10000       │ ");
    assert_eq!(lines[3].spans[0].text.as_str(), "      10000 │ ");
    assert_eq!(lines[4].spans[0].text.as_str(), "      10001 │ ");
}

#[test]
fn diff_scroll_clamps_to_last_visible_line() {
    assert_eq!(max_vertical_scroll(0, 10), 0);
    assert_eq!(max_vertical_scroll(8, 10), 0);
    assert_eq!(max_vertical_scroll(10, 10), 0);
    assert_eq!(max_vertical_scroll(25, 10), 15);

    let mut app = test_app();
    app.diff_lines = (0..20)
        .map(|i| StyledLine::raw(format!("line {i}")))
        .collect();
    app.diff_viewport_height = 8;

    app.scroll_diff_down(5);
    assert_eq!(app.diff_scroll, 5);

    app.scroll_diff_down(50);
    assert_eq!(app.diff_scroll, 12);
}

#[test]
fn diff_horizontal_scroll_clamps_to_longest_line() {
    let mut app = test_app();
    app.diff_lines = vec![
        StyledLine::raw("short"),
        StyledLine::raw("012345678901234567890123456789"), // 30 chars
    ];
    app.diff_viewport_width = 10;

    app.scroll_diff_right(8);
    assert_eq!(app.diff_h_scroll, 8);

    app.scroll_diff_right(50);
    assert_eq!(app.diff_h_scroll, 20);

    app.scroll_diff_left(6);
    assert_eq!(app.diff_h_scroll, 14);

    app.scroll_diff_left(50);
    assert_eq!(app.diff_h_scroll, 0);
}

#[test]
fn diff_wrap_defaults_false_and_toggles_cleanly() {
    let mut app = test_app();
    assert!(!app.diff_wrap);
    app.focus = Focus::Diff;
    app.diff_lines = vec![StyledLine::raw("01234567890123456789")];
    app.diff_viewport_width = 10;
    app.scroll_diff_right(5);
    assert_eq!(app.diff_h_scroll, 5);

    let diff_entries = app.filtered_context_palette_entries();
    let wrap_entry = diff_entries
        .iter()
        .find(|e| e.action == PaletteAction::ToggleDiffWrap)
        .expect("ToggleDiffWrap should be in Diff contextual palette");
    assert_eq!(wrap_entry.shortcut, "w");

    app.execute_palette_action(PaletteAction::ToggleDiffWrap);
    assert!(app.diff_wrap);
    assert_eq!(app.diff_h_scroll, 0);
    app.scroll_diff_right(5);
    assert_eq!(app.diff_h_scroll, 0);

    app.execute_palette_action(PaletteAction::ToggleDiffWrap);
    assert!(!app.diff_wrap);
}

#[test]
fn diff_panel_title_formats_whitespace_and_wrap_flags() {
    assert_eq!(diff_panel_title(false, false), "GIT DIFF");
    assert_eq!(diff_panel_title(false, true), "GIT DIFF [wrap]");
    assert_eq!(diff_panel_title(true, false), "GIT DIFF [ignore-ws]");
    assert_eq!(diff_panel_title(true, true), "GIT DIFF [ignore-ws, wrap]");
}

#[test]
fn wrap_diff_lines_preserves_gutter_and_aligns_continuation() {
    let theme = Theme::default();
    let raw = vec![
        (
            'H',
            None,
            None,
            "@@ -10,2 +10,2 @@ fn very_long_function_name(a, b)".to_string(),
        ),
        (' ', Some(10), Some(10), "short".to_string()),
        (
            '+',
            None,
            Some(11),
            "let value = compute(first_arg, second_arg);".to_string(),
        ),
        ('-', Some(11), None, "old_line_text".to_string()),
    ];
    let lines = format_diff_lines(&raw, 2, &theme);
    // Gutter is "  10   10 │ " (width 12). With viewport width 24:
    // - line 1 content width = 12 (includes '+'/'-'/' ' sign)
    // - continuation gutter is "          │  " (width 13), content width = 11
    let wrapped = wrap_diff_lines(&lines, 24);
    let texts: Vec<String> = wrapped.iter().map(StyledLine::plain_text).collect();

    assert_eq!(
        texts,
        vec![
            "───────── │ fn very_long",
            "          │ _function_na",
            "          │ me(a, b)",
            "  10   10 │  short",
            "       11 │ +let value =",
            "          │   compute(fi",
            "          │  rst_arg, se",
            "          │  cond_arg);",
            "  11      │ -old_line_te",
            "          │  xt",
        ]
    );
    // Continuation lines preserve gutter muted style and content diff color.
    assert_eq!(wrapped[5].spans[0].style.fg, Some(theme.muted_color));
    assert_eq!(wrapped[5].spans[1].style.fg, Some(theme.diff_add_color));
    assert_eq!(wrapped[9].spans[0].style.fg, Some(theme.muted_color));
    assert_eq!(wrapped[9].spans[1].style.fg, Some(theme.diff_del_color));
    assert_eq!(wrapped_lines_row_count(&lines, 24), wrapped.len());
}

#[test]
fn wrap_diff_lines_handles_narrow_viewports_and_wide_chars() {
    let theme = Theme::default();
    let line = format_diff_line('+', None, Some(1), "你好世界abc", 2, &theme).unwrap();
    // Gutter width = 12. Viewport width 17 => first_content_w = 5 ("+你好"),
    // cont_gutter width = 13, cont_content_w = 4 ("世界", "abc").
    let wrapped = wrap_diff_lines(std::slice::from_ref(&line), 17);
    let texts: Vec<String> = wrapped.iter().map(StyledLine::plain_text).collect();
    assert_eq!(
        texts,
        vec!["        1 │ +你好", "          │  世界", "          │  abc",]
    );
    for l in &wrapped {
        assert!(l.width() <= 17);
    }

    // Narrow viewport smaller than gutter falls back without panicking.
    let narrow = wrap_diff_lines(std::slice::from_ref(&line), 6);
    assert!(narrow.len() >= 3);
    assert_eq!(
        wrapped_lines_row_count(std::slice::from_ref(&line), 6),
        narrow.len()
    );
}

#[test]
fn editor_scroll_clamps_to_last_visible_line() {
    let mut app = test_app();
    app.editor_buf = (0..20)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");

    app.scroll_editor_down(5, 8);
    assert_eq!(app.editor_scroll.0, 5);

    app.scroll_editor_down(50, 8);
    assert_eq!(app.editor_scroll.0, 12);

    app.editor_scroll.0 = 0;
    app.scroll_editor_down(5, 25);
    assert_eq!(app.editor_scroll.0, 0);
}

#[test]
fn palette_item_line_right_aligns_shortcuts() {
    let line = format_palette_item_line("Git: Push", "F3", 30, Color::DarkGray);
    let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(rendered.chars().count(), 30);
    assert!(rendered.starts_with("Git: Push"));
    assert!(rendered.ends_with("[F3]"));

    let combo = format_palette_item_line("Editor: Find Next", "F3, Ctrl+N", 40, Color::DarkGray);
    let rendered_combo: String = combo.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(rendered_combo.ends_with("[F3, ctrl+n]"));

    let no_shortcut = format_palette_item_line("Settings: Reload", "", 30, Color::DarkGray);
    let rendered_no_shortcut: String = no_shortcut
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
    assert_eq!(rendered_no_shortcut, "Settings: Reload");

    let narrow = format_palette_item_line("Very Long Command", "Ctrl+Q", 10, Color::DarkGray);
    let rendered_narrow: String = narrow.spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(rendered_narrow, "Very Long Command [ctrl+q]");
}

#[test]
fn parses_and_matches_configurable_shortcuts_with_mod_and_platform_overrides() {
    let cfg = ShortcutsConfig::from_json_val_for_platform(
        r#"{
            "palette": "Mod+P",
            "commit": "Alt+C, F10",
            "quit": "",
            "mac": { "commit": "Ctrl+M" },
            "linux": { "push": "F11" }
        }"#,
        "mac",
    )
    .unwrap();

    assert_eq!(cfg.palette.display, "Ctrl+P");
    assert_eq!(cfg.commit.display, "Ctrl+M");
    assert_eq!(cfg.push.display, format!("{}+P", ALT_MOD_LABEL));
    assert_eq!(cfg.pull.display, format!("{}+L", ALT_MOD_LABEL));
    assert_eq!(cfg.focus_files.display, "F3");
    assert_eq!(cfg.quit.display, "");

    // Mod+P matches both Ctrl+P and Super+P.
    assert!(
        cfg.palette
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL))
    );
    assert!(
        cfg.palette
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SUPER))
    );
    assert!(
        !cfg.palette
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT))
    );

    // Unbound shortcut never matches.
    assert!(
        !cfg.quit
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL))
    );

    // Linux platform override applies on linux and not mac.
    let linux_cfg = ShortcutsConfig::from_json_val_for_platform(
        r#"{
            "commit": "Alt+C, F10",
            "mac": { "commit": "Ctrl+M" },
            "linux": { "push": "F11" }
        }"#,
        "linux",
    )
    .unwrap();
    assert_eq!(
        linux_cfg.commit.display,
        format!("{}+C, F10", ALT_MOD_LABEL)
    );
    assert_eq!(linux_cfg.push.display, "F11");
    assert!(
        linux_cfg
            .commit
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT))
    );
    assert!(
        linux_cfg
            .commit
            .matches_crossterm(&KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE))
    );

    // Invalid shortcut in any platform block fails validation.
    assert!(
        ShortcutsConfig::from_json_val_for_platform(
            r#"{ "windows": { "commit": "BogusMod+X" } }"#,
            "mac",
        )
        .is_err()
    );
}

#[test]
fn f1_to_f7_focus_each_panel_globally() {
    let mut app = test_app();
    assert_eq!(app.focus, Focus::Term);
    assert!(!app.agent_panel_open);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::RemoteTerm);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::Files);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::History);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::Diff);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::Agent);
    assert!(app.agent_panel_open);

    app.agent_panel_open = false;
    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::AgentQueue);
    assert!(app.agent_panel_open);

    assert!(app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE)));
    assert_eq!(app.focus, Focus::Term);
}

#[test]
fn directional_and_alt_jk_focus_navigation_and_palette_actions() {
    let mut app = test_app();
    assert_eq!(
        app.settings.shortcuts.focus_prev.display,
        format!("{}+J", ALT_MOD_LABEL)
    );
    assert_eq!(
        app.settings.shortcuts.focus_next.display,
        format!("{}+K", ALT_MOD_LABEL)
    );
    assert_eq!(app.settings.shortcuts.focus_agent_queue.display, "F7");
    assert_eq!(app.settings.shortcuts.toggle_mouse.display, "");

    // Alt+arrow keys are never bound to global focus so PTY apps receive Option/Alt+arrow word motions.
    assert!(!app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT)));
    assert!(
        !app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT))
    );
    assert!(!app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)));
    assert!(!app.handle_global_focus_shortcut_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT)));

    // Palette actions for FocusNext / FocusPrev / FocusAgentQueue
    app.agent_panel_open = true;
    app.execute_palette_action(PaletteAction::FocusAgentQueue);
    assert_eq!(app.focus, Focus::AgentQueue);
    app.execute_palette_action(PaletteAction::FocusPrev);
    assert_eq!(app.focus, Focus::Agent);
    app.execute_palette_action(PaletteAction::FocusNext);
    assert_eq!(app.focus, Focus::AgentQueue);
}

#[test]
fn loads_keybindings_file_and_ui_helpers_reflect_custom_shortcuts() {
    let parsed_default = ShortcutsConfig::from_json_val(ShortcutsConfig::default_json()).unwrap();
    assert_eq!(parsed_default, ShortcutsConfig::default());

    let dir =
        std::env::temp_dir().join(format!("micro-ide-keybindings-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings_path = dir.join("settings.json");
    let kb_path = dir.join("custom-keys.json");
    std::fs::write(
        &kb_path,
        r#"{
            "palette": "Alt+Space",
            "commit": "Ctrl+G",
            "quit": "none"
        }"#,
    )
    .unwrap();
    std::fs::write(
        &settings_path,
        r#"{ "theme": null, "keybindings": "custom-keys.json" }"#,
    )
    .unwrap();

    let (settings, warn) = Settings::load_from_file(&settings_path).unwrap();
    assert!(warn.is_none());
    assert_eq!(
        settings.keybindings_path.as_deref(),
        Some("custom-keys.json")
    );
    assert_eq!(
        settings
            .shortcuts
            .palette_shortcut(PaletteAction::CommitAll, ""),
        "Ctrl+G"
    );
    assert_eq!(
        settings.shortcuts.palette_shortcut(PaletteAction::Quit, ""),
        ""
    );

    let bar = format_status_bar_right(
        &settings.shortcuts,
        &settings.theme,
        Focus::Diff,
        false,
        false,
        false,
        false,
        false,
    );
    let rendered: String = bar.spans.iter().map(|s| s.content.as_ref()).collect();
    assert!(rendered.contains(&format!("{}+Space Palette", ALT_MOD_LABEL)));
    assert!(!rendered.contains("Quit"));

    // Missing or invalid keybindings file falls back to defaults with a warning.
    std::fs::write(&kb_path, r#"{ "commit": "InvalidMod+X" }"#).unwrap();
    let (fallback, warn) = Settings::load_from_file(&settings_path).unwrap();
    assert!(warn.unwrap().contains("Keybindings error"));
    assert_eq!(fallback.shortcuts, ShortcutsConfig::default());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn git_history_omits_hash_and_marks_local_remote_commits() {
    let dir = std::env::temp_dir().join(format!("micro-ide-history-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    let sig = Signature::new("Test User", "test@example.com", &git2::Time::new(0, 0)).unwrap();

    let make_commit = |message: &str, parents: &[&git2::Commit]| -> git2::Oid {
        let mut idx = repo.index().unwrap();
        let tree_oid = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_oid).unwrap();
        repo.commit(None, &sig, &sig, message, &tree, parents)
            .unwrap()
    };

    let base_oid = make_commit("base commit", &[]);
    let base_commit = repo.find_commit(base_oid).unwrap();
    let local_oid = make_commit("local only commit", &[&base_commit]);
    let remote_oid = make_commit("remote only commit", &[&base_commit]);

    repo.reference("refs/heads/main", local_oid, true, "init main")
        .unwrap();
    repo.reference(
        "refs/remotes/origin/main",
        remote_oid,
        true,
        "init origin/main",
    )
    .unwrap();
    repo.remote("origin", "https://example.com/repo.git")
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let mut branch = repo.find_branch("main", git2::BranchType::Local).unwrap();
    branch.set_upstream(Some("origin/main")).unwrap();

    let (paged_entries, has_more, branch_count) = get_git_history_from_repo(&repo, 2, false);
    assert_eq!(paged_entries.len(), 2);
    assert!(has_more);
    assert_eq!(branch_count, 2);

    let (entries, has_more, branch_count) = get_git_history_from_repo(&repo, 25, false);
    assert!(!has_more);
    assert_eq!(entries.len(), 3);
    assert_eq!(branch_count, 2);

    let local_entry = entries
        .iter()
        .find(|e| e.summary == "local only commit")
        .unwrap();
    assert_eq!(local_entry.location, CommitLocation::LocalOnly);
    assert!(local_entry.on_current_branch);
    assert_eq!(local_entry.hash, local_oid.to_string());
    assert_eq!(local_entry.branch, "main");
    assert_eq!(local_entry.author, "Test User");
    assert_eq!(local_entry.date, "1970-01-01 00:00");
    assert_eq!(
        format_history_status(local_entry),
        "main · 1970-01-01 00:00 · Test User"
    );

    let remote_entry = entries
        .iter()
        .find(|e| e.summary == "remote only commit")
        .unwrap();
    assert_eq!(remote_entry.location, CommitLocation::RemoteOnly);
    assert_eq!(remote_entry.hash, remote_oid.to_string());
    assert_eq!(remote_entry.branch, "origin/main");

    let both_entry = entries.iter().find(|e| e.summary == "base commit").unwrap();
    assert_eq!(both_entry.location, CommitLocation::Both);
    assert_eq!(both_entry.hash, base_oid.to_string());

    // Feature branch differentiates branch commits from inherited main commits.
    let feat_oid = make_commit("feature commit", &[&base_commit]);
    repo.reference("refs/heads/feat/test", feat_oid, true, "init feat")
        .unwrap();
    repo.set_head("refs/heads/feat/test").unwrap();

    let (all_feat_entries, _, feat_branch_count) = get_git_history_from_repo(&repo, 25, false);
    assert_eq!(all_feat_entries.len(), 2);
    assert_eq!(feat_branch_count, 1);
    let feat_commit = all_feat_entries
        .iter()
        .find(|e| e.summary == "feature commit")
        .unwrap();
    assert!(feat_commit.on_current_branch);
    assert_eq!(feat_commit.branch, "feat/test");

    let shared_base = all_feat_entries
        .iter()
        .find(|e| e.summary == "base commit")
        .unwrap();
    assert!(!shared_base.on_current_branch);
    assert_eq!(shared_base.branch, "main, feat/test");

    let (only_feat_entries, _, _) = get_git_history_from_repo(&repo, 25, true);
    assert_eq!(only_feat_entries.len(), 1);
    assert_eq!(only_feat_entries[0].summary, "feature commit");

    let theme = Theme::default();
    let local_line = format_history_line(local_entry, &theme);
    assert_eq!(local_line.spans[0].content.as_ref(), "↑ ");
    assert_eq!(
        local_line.spans[0].style.fg,
        Some(theme.accent_color.into())
    );
    assert_eq!(local_line.spans[1].content.as_ref(), "local only commit");
    assert_eq!(local_line.spans[1].style.fg, Some(theme.fg_color.into()));

    let inherited_entry = all_feat_entries
        .iter()
        .find(|e| e.summary == "base commit")
        .unwrap();
    let inherited_line = format_history_line(inherited_entry, &theme);
    assert_eq!(inherited_line.spans[0].content.as_ref(), "  ");
    assert_eq!(
        inherited_line.spans[1].style.fg,
        Some(theme.status_color.into())
    );

    let remote_line = format_history_line(remote_entry, &theme);
    assert_eq!(remote_line.spans[0].content.as_ref(), "↓ ");
    assert_eq!(
        remote_line.spans[0].style.fg,
        Some(theme.diff_hunk_color.into())
    );
    assert_eq!(remote_line.spans[1].content.as_ref(), "remote only commit");

    let both_line = format_history_line(both_entry, &theme);
    assert_eq!(both_line.spans[0].content.as_ref(), "✓ ");
    assert_eq!(
        both_line.spans[0].style.fg,
        Some(theme.diff_add_color.into())
    );
    assert_eq!(both_line.spans[1].content.as_ref(), "base commit");

    assert_eq!(format_git_time(&git2::Time::new(0, 60)), "1970-01-01 01:00");
    assert_eq!(
        commit_web_url_from_remote("git@github.com:user/repo.git", "abc1234").as_deref(),
        Some("https://github.com/user/repo/commit/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote("https://github.com/user/repo.git/", "abc1234").as_deref(),
        Some("https://github.com/user/repo/commit/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote("ssh://git@gitlab.com:2222/group/repo.git", "abc1234")
            .as_deref(),
        Some("https://gitlab.com/group/repo/-/commit/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote("git@bitbucket.org:team/repo.git", "abc1234").as_deref(),
        Some("https://bitbucket.org/team/repo/commits/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote(
            "git@ssh.bitbucket.org:gigigo/mcdonalds-brasil-android.git",
            "abc1234"
        )
        .as_deref(),
        Some("https://bitbucket.org/gigigo/mcdonalds-brasil-android/commits/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote(
            "ssh://git@altssh.bitbucket.org:443/team/repo.git",
            "abc1234"
        )
        .as_deref(),
        Some("https://bitbucket.org/team/repo/commits/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote("ssh://git@ssh.github.com:443/user/repo.git", "abc1234")
            .as_deref(),
        Some("https://github.com/user/repo/commit/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote("https://username@bitbucket.org/team/repo.git", "abc1234")
            .as_deref(),
        Some("https://bitbucket.org/team/repo/commits/abc1234")
    );
    assert_eq!(
        commit_web_url_from_remote_with_resolver("git@work-bb:team/repo.git", "abc1234", |host| {
            (host == "work-bb").then(|| "bitbucket.org".to_string())
        })
        .as_deref(),
        Some("https://bitbucket.org/team/repo/commits/abc1234")
    );

    assert_eq!(
        resolve_repo_web_url(Some("https://git.empresa.com/proj/repo/"), || {
            Err("should not fallback".into())
        })
        .as_deref(),
        Ok("https://git.empresa.com/proj/repo")
    );
    assert_eq!(
        resolve_commit_web_url(
            Some("https://git.empresa.com/proj/repo"),
            Some("https://git.empresa.com/proj/repo/-/commit/{hash}"),
            "abc1234",
            |_| Err("should not fallback".into()),
        )
        .as_deref(),
        Ok("https://git.empresa.com/proj/repo/-/commit/abc1234")
    );
    assert_eq!(
        resolve_commit_web_url(
            None,
            Some("https://git.empresa.com/proj/repo/-/commit/"),
            "abc1234",
            |_| Err("should not fallback".into()),
        )
        .as_deref(),
        Ok("https://git.empresa.com/proj/repo/-/commit/abc1234")
    );
    assert_eq!(
        resolve_commit_web_url(
            Some("https://bitbucket.org/team/repo"),
            None,
            "abc1234",
            |_| Err("should not fallback".into()),
        )
        .as_deref(),
        Ok("https://bitbucket.org/team/repo/commits/abc1234")
    );
    let parsed_urls = Settings::from_json_str(
        r#"{
            "git_repo_url": "https://git.empresa.com/proj/repo",
            "git_commit_url": "https://git.empresa.com/proj/repo/-/commit/{hash}"
        }"#,
    )
    .unwrap();
    assert_eq!(
        parsed_urls.git_repo_url.as_deref(),
        Some("https://git.empresa.com/proj/repo")
    );
    assert_eq!(
        parsed_urls.git_commit_url.as_deref(),
        Some("https://git.empresa.com/proj/repo/-/commit/{hash}")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_selected_commit_wraps_and_maps_rows_for_scroll() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::{List, ListItem, ListState};

    let theme = Theme::default();
    let entry = HistoryEntry {
        hash: "abc1234".into(),
        summary: "Implement async git refresh and expandable commit message wrapping".into(),
        has_body: false,
        author: "Test".into(),
        date: "2026-12-14 10:00".into(),
        branch: "main".into(),
        on_current_branch: true,
        location: CommitLocation::Both,
    };

    // content_width = 22 -> text_width = 20 (2 cols for badge/indent)
    let lines = format_history_selected_lines(&entry, &theme, 22, true);
    assert!(lines.len() >= 3);
    assert!(lines[0].to_string().starts_with("✓ "));
    assert!(lines[1].to_string().starts_with("  "));
    assert!(lines.iter().all(|l| l.width() <= 22));

    // Verify Ratatui List advances offset when selected bottom item expands,
    // and build_list_row_to_item_map maps each screen row to the right commit.
    let mut heights = vec![1, 1, 1, 1, 1];
    heights[4] = lines.len();
    let items: Vec<ListItem> = (0..5)
        .map(|i| {
            if i == 4 {
                ListItem::new(lines.clone())
            } else {
                ListItem::new(format!("✓ item {i}"))
            }
        })
        .collect();

    let mut state = ListState::default();
    state.select(Some(4));
    let mut terminal = Terminal::new(TestBackend::new(24, 5)).unwrap();
    terminal
        .draw(|f| {
            let list = List::new(items).highlight_symbol("› ");
            f.render_stateful_widget(list, f.area(), &mut state);
        })
        .unwrap();

    let row_map = build_list_row_to_item_map(&heights, state.offset(), 5);
    assert_eq!(row_map.len(), 5);
    assert_eq!(row_map.last().copied(), Some(4));
    assert!(state.offset() > 0);
}

#[test]
fn revert_file_and_revert_all_discard_tracked_staged_and_untracked_changes() {
    let dir = std::env::temp_dir().join(format!("micro-ide-revert-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();
    std::fs::write(dir.join("a.txt"), "original a\n").unwrap();
    std::fs::write(dir.join("b.txt"), "original b\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
            .unwrap();
        idx.write().unwrap();
        let tree_oid = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_oid).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
    }

    // Modify a.txt (staged), b.txt (unstaged), and create untracked c.txt.
    std::fs::write(dir.join("a.txt"), "changed a\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("a.txt")).unwrap();
        idx.write().unwrap();
    }
    std::fs::write(dir.join("b.txt"), "changed b\n").unwrap();
    std::fs::write(dir.join("c.txt"), "untracked c\n").unwrap();

    // Revert single tracked+staged file a.txt
    revert_file_in_repo(&repo, "a.txt").unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "original a\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("b.txt")).unwrap(),
        "changed b\n"
    );
    assert!(dir.join("c.txt").exists());

    // Revert single untracked file c.txt
    revert_file_in_repo(&repo, "c.txt").unwrap();
    assert!(!dir.join("c.txt").exists());

    // Modify a.txt again + add another untracked file, then revert all
    std::fs::write(dir.join("a.txt"), "changed a again\n").unwrap();
    std::fs::write(dir.join("d.txt"), "untracked d\n").unwrap();
    revert_all_in_repo(&repo).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "original a\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("b.txt")).unwrap(),
        "original b\n"
    );
    assert!(!dir.join("d.txt").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reset_to_commit_soft_and_hard_behave_as_expected() {
    let dir = std::env::temp_dir().join(format!("micro-ide-reset-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    let sig = Signature::now("Test User", "test@example.com").unwrap();

    std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
    let c1 = {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("a.txt")).unwrap();
        idx.write().unwrap();
        let tree_oid = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_oid).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
            .unwrap()
    };

    std::fs::write(dir.join("a.txt"), "v2\n").unwrap();
    let c2 = {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("a.txt")).unwrap();
        idx.write().unwrap();
        let tree_oid = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_oid).unwrap();
        let parent = repo.find_commit(c1).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "second", &tree, &[&parent])
            .unwrap()
    };
    assert_eq!(repo.head().unwrap().target().unwrap(), c2);

    // Soft reset to c1: HEAD moves to c1, working tree & index retain v2
    reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Soft).unwrap();
    assert_eq!(repo.head().unwrap().target().unwrap(), c1);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v2\n");
    let status = repo.status_file(Path::new("a.txt")).unwrap();
    assert!(status.contains(Status::INDEX_MODIFIED));

    // Hard reset to c1: working tree & index are restored to v1
    reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Hard).unwrap();
    assert_eq!(repo.head().unwrap().target().unwrap(), c1);
    assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v1\n");
    assert!(repo.statuses(None).unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_reset_palette_and_confirm_state() {
    let mut app = test_app();
    app.focus = Focus::History;

    app.request_history_reset(HistoryResetMode::Soft);
    assert!(app.confirm_history_reset.is_none());
    assert_eq!(app.status_msg, "No commit selected");

    app.history.push(HistoryEntry {
        hash: "1234567890abcdef".to_string(),
        summary: "test commit".to_string(),
        has_body: false,
        branch: "main".to_string(),
        date: "today".to_string(),
        author: "dev".to_string(),
        location: CommitLocation::LocalOnly,
        on_current_branch: true,
    });

    app.execute_palette_action(PaletteAction::SoftResetCommit);
    assert_eq!(
        app.confirm_history_reset,
        Some(HistoryResetTarget {
            hash: "1234567890abcdef".to_string(),
            summary: "test commit".to_string(),
            mode: HistoryResetMode::Soft,
        })
    );
    let confirm_entries = app.context_palette_entries();
    assert_eq!(confirm_entries.len(), 2);
    assert_eq!(
        confirm_entries[0].action,
        PaletteAction::HistoryResetConfirm
    );
    assert_eq!(confirm_entries[1].action, PaletteAction::HistoryResetCancel);

    app.execute_palette_action(PaletteAction::HistoryResetCancel);
    assert!(app.confirm_history_reset.is_none());
    assert_eq!(app.status_msg, "Reset canceled");

    app.execute_palette_action(PaletteAction::HardResetCommit);
    assert_eq!(
        app.confirm_history_reset.as_ref().map(|t| t.mode),
        Some(HistoryResetMode::Hard)
    );
}

#[test]
fn parses_git_worktree_list_porcelain() {
    let porcelain = "\
worktree /repo/main
HEAD 1234567890abcdef1234567890abcdef12345678
branch refs/heads/main

worktree /repo/wt-feature
HEAD abcdef1234567890abcdef1234567890abcdef12
branch refs/heads/feature/test
locked reason here

worktree /repo/wt-detached
HEAD 9999999000000000000000000000000000000000
detached
prunable gitdir file points to non-existent location
";
    let entries = parse_worktree_list_porcelain(porcelain, Path::new("/repo/wt-feature"));
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0].path, PathBuf::from("/repo/main"));
    assert_eq!(entries[0].branch, "main");
    assert_eq!(entries[0].branch_ref.as_deref(), Some("main"));
    assert!(entries[0].is_main);
    assert!(!entries[0].is_current);

    assert_eq!(entries[1].path, PathBuf::from("/repo/wt-feature"));
    assert_eq!(entries[1].branch, "feature/test");
    assert_eq!(entries[1].branch_ref.as_deref(), Some("feature/test"));
    assert!(!entries[1].is_main);
    assert!(entries[1].is_current);
    assert!(entries[1].is_locked);

    assert_eq!(entries[2].path, PathBuf::from("/repo/wt-detached"));
    assert_eq!(entries[2].branch, "detached (9999999)");
    assert!(entries[2].branch_ref.is_none());
    assert!(entries[2].is_prunable);
}

#[test]
fn worktree_delete_guards_main_and_current() {
    let main_wt = WorktreeEntry {
        path: PathBuf::from("/repo/main"),
        branch: "main".into(),
        branch_ref: Some("main".into()),
        head_short: "1234567".into(),
        is_main: true,
        is_current: false,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };
    let current_wt = WorktreeEntry {
        path: PathBuf::from("/repo/wt-1"),
        branch: "wt-1".into(),
        branch_ref: Some("wt-1".into()),
        head_short: "2345678".into(),
        is_main: false,
        is_current: true,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };
    let other_wt = WorktreeEntry {
        path: PathBuf::from("/repo/wt-2"),
        branch: "wt-2".into(),
        branch_ref: Some("wt-2".into()),
        head_short: "3456789".into(),
        is_main: false,
        is_current: false,
        is_dirty: true,
        is_locked: false,
        is_prunable: false,
    };

    let mut app = test_app();
    app.worktree_modal = Some(WorktreeModalState {
        entries: vec![main_wt.clone(), current_wt.clone(), other_wt.clone()],
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::List,
        error: None,
    });

    app.request_delete_worktree(main_wt);
    let modal = app.worktree_modal.as_ref().unwrap();
    assert_eq!(modal.mode, WorktreeModalMode::List);
    assert!(modal.error.as_deref().unwrap().contains("main"));

    app.request_delete_worktree(current_wt);
    let modal = app.worktree_modal.as_ref().unwrap();
    assert_eq!(modal.mode, WorktreeModalMode::List);
    assert!(modal.error.as_deref().unwrap().contains("active"));

    app.request_delete_worktree(other_wt.clone());
    let modal = app.worktree_modal.as_ref().unwrap();
    assert_eq!(
        modal.mode,
        WorktreeModalMode::ConfirmDelete {
            target: other_wt,
            force: false,
            delete_branch: false,
        }
    );
    assert!(modal.error.is_none());
}

#[test]
fn worktree_delete_outcome_transitions_cleanly() {
    let other_wt = WorktreeEntry {
        path: PathBuf::from("/repo/wt-other"),
        branch: "other".into(),
        branch_ref: Some("other".into()),
        head_short: "3333333".into(),
        is_main: false,
        is_current: false,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };

    // Failed outcome surfaces the error in status_msg (and in modal.error if reopened).
    let mut app = test_app();
    app.apply_worktree_delete_outcome(WorktreeDeleteOutcome::Failed {
        error: "dirty worktree".into(),
    });
    assert!(app.worktree_modal.is_none());
    assert_eq!(app.status_msg, "dirty worktree");

    app.worktree_modal = Some(WorktreeModalState {
        entries: vec![other_wt.clone()],
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::ConfirmDelete {
            target: other_wt.clone(),
            force: false,
            delete_branch: false,
        },
        error: None,
    });
    app.apply_worktree_delete_outcome(WorktreeDeleteOutcome::Failed {
        error: "dirty worktree".into(),
    });
    let modal = app.worktree_modal.as_ref().unwrap();
    assert!(matches!(
        modal.mode,
        WorktreeModalMode::ConfirmDelete { .. }
    ));
    assert_eq!(modal.error.as_deref(), Some("dirty worktree"));
    assert_eq!(app.status_msg, "dirty worktree");

    // RemovedBranchFailed exits ConfirmDelete (so dialog is not stuck) and preserves status_msg.
    let mut app = test_app();
    app.worktree_modal = Some(WorktreeModalState {
        entries: vec![other_wt.clone()],
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::ConfirmDelete {
            target: other_wt.clone(),
            force: false,
            delete_branch: true,
        },
        error: None,
    });
    app.apply_worktree_delete_outcome(WorktreeDeleteOutcome::RemovedBranchFailed {
        message: "Worktree removed, but branch 'other' not deleted".into(),
    });
    assert!(!matches!(
        app.worktree_modal.as_ref().map(|m| &m.mode),
        Some(WorktreeModalMode::ConfirmDelete { .. })
    ));
    assert_eq!(
        app.status_msg,
        "Worktree removed, but branch 'other' not deleted"
    );

    // Removed outcome exits ConfirmDelete and sets status_msg to the removal note.
    let mut app = test_app();
    app.worktree_modal = Some(WorktreeModalState {
        entries: vec![other_wt.clone()],
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::ConfirmDelete {
            target: other_wt,
            force: false,
            delete_branch: false,
        },
        error: None,
    });
    let (tx, rx) = std::sync::mpsc::channel();
    app.pending_worktree_delete = Some(rx);
    tx.send(WorktreeDeleteOutcome::Removed {
        note: "Removed worktree /repo/wt-other".into(),
    })
    .unwrap();
    assert!(app.poll_pending_worktree_delete());
    assert!(app.pending_worktree_delete.is_none());
    assert!(!matches!(
        app.worktree_modal.as_ref().map(|m| &m.mode),
        Some(WorktreeModalMode::ConfirmDelete { .. })
    ));
    assert_eq!(app.status_msg, "Removed worktree /repo/wt-other");
}

#[test]
fn worktree_list_async_updates_entries_and_dirty_flags() {
    let wt1 = WorktreeEntry {
        path: PathBuf::from("/repo/main"),
        branch: "main".into(),
        branch_ref: Some("main".into()),
        head_short: "1111111".into(),
        is_main: true,
        is_current: false,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };
    let wt2 = WorktreeEntry {
        path: PathBuf::from("/repo/wt-feat"),
        branch: "feat".into(),
        branch_ref: Some("feat".into()),
        head_short: "2222222".into(),
        is_main: false,
        is_current: true,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };

    let mut app = test_app();
    app.worktree_modal = Some(WorktreeModalState {
        entries: Vec::new(),
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::List,
        error: None,
    });
    let (tx, rx) = std::sync::mpsc::channel();
    app.pending_worktree_list = Some(rx);
    tx.send(WorktreeListUpdate::Entries(Ok(vec![
        wt1.clone(),
        wt2.clone(),
    ])))
    .unwrap();
    tx.send(WorktreeListUpdate::DirtyFlags(vec![(
        wt2.path.clone(),
        true,
    )]))
    .unwrap();
    drop(tx);

    assert!(app.poll_pending_worktree_list());
    assert!(app.pending_worktree_list.is_none());
    let modal = app.worktree_modal.as_ref().unwrap();
    assert_eq!(modal.entries.len(), 2);
    assert_eq!(modal.selected, 1); // Selects is_current entry on initial load.
    assert!(!modal.entries[0].is_dirty);
    assert!(modal.entries[1].is_dirty);
}

#[test]
fn worktree_switch_prompts_when_editor_has_unsaved_changes() {
    let mut app = test_app();
    app.open_editor("src/main.rs".into(), "original".into());
    app.editor_buf = "modified".into();
    app.worktree_modal = Some(WorktreeModalState {
        entries: Vec::new(),
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::List,
        error: None,
    });

    let target = PathBuf::from("/tmp/some-other-worktree");
    app.request_switch_worktree(target.clone());
    let modal = app.worktree_modal.as_ref().unwrap();
    assert_eq!(
        modal.mode,
        WorktreeModalMode::ConfirmUnsavedSwitch {
            target_path: target
        }
    );
}

#[test]
fn worktree_dirty_detection_in_real_git_repo() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base_dir = std::env::temp_dir().join(format!("micro_ide_wt_test_{unique}"));
    let main_dir = base_dir.join("main");
    let wt_dir = base_dir.join("wt-feat");
    let _ = std::fs::remove_dir_all(&base_dir);
    std::fs::create_dir_all(&main_dir).unwrap();

    let repo = git2::Repository::init(&main_dir).unwrap();
    let sig = git2::Signature::now("Test User", "test@example.com").unwrap();
    std::fs::write(main_dir.join("file.txt"), "hello\n").unwrap();
    {
        let mut idx = repo.index().unwrap();
        idx.add_path(Path::new("file.txt")).unwrap();
        idx.write().unwrap();
        let tree_id = idx.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .unwrap();
    }

    let out = std::process::Command::new("git")
        .args(["worktree", "add", "-b", "feat-wt", wt_dir.to_str().unwrap()])
        .current_dir(&main_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(!is_worktree_dirty(&main_dir));
    assert!(!is_worktree_dirty(&wt_dir));

    std::fs::write(wt_dir.join("file.txt"), "dirty\n").unwrap();
    assert!(is_worktree_dirty(&wt_dir));

    let _ = std::fs::remove_dir_all(&base_dir);
}

#[test]
fn palette_prioritizes_active_panel_actions_at_top() {
    let mut app = test_app();

    app.focus = Focus::Files;
    // When there are no modified files, file-specific actions are hidden
    let empty_files_entries = app.context_palette_entries();
    assert_eq!(empty_files_entries[0].action, PaletteAction::OpenFolder);
    assert!(!empty_files_entries.iter().any(|e| matches!(
        e.action,
        PaletteAction::EditSelected
            | PaletteAction::OpenSelectedInApp
            | PaletteAction::RevertSelectedFile
            | PaletteAction::RevertAllChanges
            | PaletteAction::PreviewMarkdown
    )));

    // When a non-markdown modified file exists, file actions appear but not PreviewMarkdown
    app.files = vec![FileEntry {
        path: "src/main.rs".into(),
        status: FileStatus::Modified,
        stats: DiffStats::default(),
    }];
    let files_entries = app.context_palette_entries();
    assert_eq!(files_entries[0].action, PaletteAction::EditSelected);
    assert_eq!(files_entries[1].action, PaletteAction::OpenSelectedInApp);
    assert_eq!(files_entries[2].action, PaletteAction::OpenFolder);
    assert_eq!(files_entries[3].action, PaletteAction::RevertSelectedFile);
    assert_eq!(files_entries[4].action, PaletteAction::RevertAllChanges);
    assert!(files_entries.len() < PALETTE_ITEMS.len());

    app.focus = Focus::History;
    // With empty history, commit-specific actions are hidden
    let empty_history_entries = app.context_palette_entries();
    assert_eq!(
        empty_history_entries[0].action,
        PaletteAction::ToggleHistoryBranchOnly
    );
    assert!(!empty_history_entries.iter().any(|e| matches!(
        e.action,
        PaletteAction::CopyCommitHash
            | PaletteAction::OpenCommitInBrowser
            | PaletteAction::CommitDiffPreview
            | PaletteAction::CommitCompareWorkingTree
            | PaletteAction::ViewCommitMessage
            | PaletteAction::SoftResetCommit
            | PaletteAction::HardResetCommit
            | PaletteAction::TagCommit
    )));

    app.history = vec![HistoryEntry {
        hash: "abcdef1234567".into(),
        summary: "init".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "Tester".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    }];
    let history_entries = app.context_palette_entries();
    assert_eq!(history_entries[0].action, PaletteAction::CopyCommitHash);
    assert_eq!(
        history_entries[1].action,
        PaletteAction::OpenCommitInBrowser
    );
    assert_eq!(
        history_entries[2].action,
        PaletteAction::ToggleHistoryBranchOnly
    );
    assert_eq!(history_entries[3].action, PaletteAction::OpenRepoInBrowser);

    app.focus = Focus::Agent;
    let agent_entries = app.context_palette_entries();
    assert_eq!(agent_entries[0].action, PaletteAction::LaunchSelectedAgent);
    assert_eq!(
        agent_entries[1].action,
        PaletteAction::LaunchSelectedAgentNew
    );
    assert_eq!(
        agent_entries[2].action,
        PaletteAction::LaunchSelectedAgentResume
    );
    // When no agent is running and queue is empty, active-agent and queue-item actions are hidden (Add stays)
    assert!(
        agent_entries
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueAdd)
    );
    assert!(!agent_entries.iter().any(|e| matches!(
        e.action,
        PaletteAction::StopAgent
            | PaletteAction::SetAgentAutoLaunch
            | PaletteAction::ToggleAgentPassthrough
            | PaletteAction::AgentQueueEdit
            | PaletteAction::AgentQueueInsert
            | PaletteAction::AgentQueueSend
            | PaletteAction::AgentQueueCopy
            | PaletteAction::AgentQueueRemove
            | PaletteAction::AgentQueueMoveUp
            | PaletteAction::AgentQueueMoveDown
            | PaletteAction::AgentQueueClear
    )));

    // When an agent is running with empty queue, Stop/AutoLaunch/Passthrough appear, but Insert/Send stay hidden
    app.agent_active_launcher = Some(0);
    let running_empty_q = app.context_palette_entries();
    assert_eq!(running_empty_q[0].action, PaletteAction::StopAgent);
    assert!(
        running_empty_q
            .iter()
            .any(|e| e.action == PaletteAction::SetAgentAutoLaunch)
    );
    assert!(
        running_empty_q
            .iter()
            .any(|e| e.action == PaletteAction::ToggleAgentPassthrough)
    );
    assert!(!running_empty_q.iter().any(|e| matches!(
        e.action,
        PaletteAction::AgentQueueInsert | PaletteAction::AgentQueueSend
    )));

    // With 1 queued message: Edit/Insert/Send/Copy/Remove/Clear appear, MoveUp/Down stay hidden
    app.agent_queue = vec!["first".into()];
    let running_one_q = app.context_palette_entries();
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueInsert)
    );
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueSend)
    );
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueEdit)
    );
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueCopy)
    );
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueRemove)
    );
    assert!(
        running_one_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueClear)
    );
    assert!(!running_one_q.iter().any(|e| matches!(
        e.action,
        PaletteAction::AgentQueueMoveUp | PaletteAction::AgentQueueMoveDown
    )));

    // With 2 queued messages: MoveUp/MoveDown also appear
    app.agent_queue.push("second".into());
    let running_two_q = app.context_palette_entries();
    assert!(
        running_two_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueMoveUp)
    );
    assert!(
        running_two_q
            .iter()
            .any(|e| e.action == PaletteAction::AgentQueueMoveDown)
    );
    assert!(!running_two_q.iter().any(|e| matches!(
        e.action,
        PaletteAction::LaunchSelectedAgent
            | PaletteAction::LaunchSelectedAgentNew
            | PaletteAction::LaunchSelectedAgentResume
    )));
    app.focus = Focus::Files;
    let running_files_entries = app.context_palette_entries();
    assert!(!running_files_entries.iter().any(|e| matches!(
        e.action,
        PaletteAction::LaunchSelectedAgent
            | PaletteAction::LaunchSelectedAgentNew
            | PaletteAction::LaunchSelectedAgentResume
    )));

    // PreviewMarkdown only appears when selected file is markdown
    assert!(
        !running_files_entries
            .iter()
            .any(|e| e.action == PaletteAction::PreviewMarkdown)
    );
    app.files = vec![FileEntry {
        path: "README.md".into(),
        status: FileStatus::Modified,
        stats: DiffStats::default(),
    }];
    app.selected_file = 0;
    let md_files_entries = app.context_palette_entries();
    assert!(
        md_files_entries
            .iter()
            .any(|e| e.action == PaletteAction::PreviewMarkdown)
    );

    // Remote terminal actions match remote_term_state
    app.remote_term_state = RemoteTermState::Selecting;
    let selecting_entries = app.context_palette_entries();
    assert!(!selecting_entries.iter().any(|e| matches!(
        e.action,
        PaletteAction::DisconnectRemoteTerm | PaletteAction::BackToRemoteList
    )));
    app.remote_term_state = RemoteTermState::Connected {
        host: "prod".into(),
    };
    let connected_entries = app.context_palette_entries();
    assert!(
        connected_entries
            .iter()
            .any(|e| e.action == PaletteAction::DisconnectRemoteTerm)
    );
    assert!(
        !connected_entries
            .iter()
            .any(|e| e.action == PaletteAction::BackToRemoteList)
    );
    app.remote_term_state = RemoteTermState::Local;
    let local_entries = app.context_palette_entries();
    assert!(
        !local_entries
            .iter()
            .any(|e| e.action == PaletteAction::DisconnectRemoteTerm)
    );
    assert!(
        !local_entries
            .iter()
            .any(|e| e.action == PaletteAction::ReloadSshHosts)
    );
    assert!(
        local_entries
            .iter()
            .any(|e| e.action == PaletteAction::BackToRemoteList)
    );

    // ProjectAddCurrent is hidden when current path is already in projects (global + modal),
    // and its shortcut only shows in the palette while the AddProject status hint is active.
    let cur_root = app.current_project_root();
    app.settings.projects.clear();
    assert!(
        app.context_palette_entries()
            .iter()
            .any(|e| e.action == PaletteAction::ProjectAddCurrent)
    );
    assert_eq!(
        app.contextual_palette_shortcut(PaletteAction::ProjectAddCurrent, ""),
        ""
    );
    app.status_msg = "Ready".into();
    assert!(app.maybe_hint_add_project_for(&cur_root));
    assert!(
        !app.contextual_palette_shortcut(PaletteAction::ProjectAddCurrent, "")
            .is_empty()
    );
    app.status_msg.clear();
    assert_eq!(
        app.contextual_palette_shortcut(PaletteAction::SetAgentAutoLaunch, ""),
        ""
    );
    app.settings
        .projects
        .push(cur_root.to_string_lossy().to_string());
    assert!(
        !app.context_palette_entries()
            .iter()
            .any(|e| e.action == PaletteAction::ProjectAddCurrent)
    );
    app.open_project_modal();
    assert!(
        !app.context_palette_entries()
            .iter()
            .any(|e| e.action == PaletteAction::ProjectAddCurrent)
    );
    app.project_modal = None;

    // Outside a Git repository: no Git:* or Diff:* actions appear at all
    app.in_git_repo = false;
    app.focus = Focus::Files;
    let no_git_entries = app.context_palette_entries();
    assert!(
        !no_git_entries
            .iter()
            .any(|e| { e.label.starts_with("Git:") || e.label.starts_with("Diff:") })
    );
    assert!(
        no_git_entries
            .iter()
            .any(|e| e.action == PaletteAction::Projects)
    );
    assert!(
        no_git_entries
            .iter()
            .any(|e| e.action == PaletteAction::Quit)
    );
}

#[test]
fn palette_hides_non_contextual_panel_shortcuts() {
    let mut app = test_app();
    app.files = vec![FileEntry {
        path: "src/main.rs".into(),
        status: FileStatus::Modified,
        stats: DiffStats::default(),
    }];
    app.history = vec![HistoryEntry {
        hash: "abcdef1234567".into(),
        summary: "init".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "Tester".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    }];
    let shortcut_for = |entries: &[PaletteEntry], action: PaletteAction| -> String {
        entries
            .iter()
            .find(|e| e.action == action)
            .map(|e| e.shortcut.clone())
            .unwrap_or_default()
    };

    // In Terminal: global shortcuts remain, panel-local shortcuts are hidden
    app.focus = Focus::Term;
    let term_entries = app.context_palette_entries();
    assert!(!shortcut_for(&term_entries, PaletteAction::CommitAll).is_empty());
    assert!(!shortcut_for(&term_entries, PaletteAction::GitPush).is_empty());
    assert!(!shortcut_for(&term_entries, PaletteAction::GitPull).is_empty());
    assert_eq!(shortcut_for(&term_entries, PaletteAction::GitRefresh), "");
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::RevertSelectedFile),
        ""
    );
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::RevertAllChanges),
        ""
    );
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::CopyCommitHash),
        ""
    );
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::OpenCommitInBrowser),
        ""
    );
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::OpenRepoInBrowser),
        ""
    );
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::ToggleHistoryBranchOnly),
        ""
    );
    assert_eq!(shortcut_for(&term_entries, PaletteAction::EditSelected), "");
    assert_eq!(
        shortcut_for(&term_entries, PaletteAction::AgentQueueAdd),
        ""
    );
    assert_eq!(shortcut_for(&term_entries, PaletteAction::OpenFolder), "");

    // In Files: Files-local shortcuts appear, History/Diff-local ones do not
    app.focus = Focus::Files;
    let files_entries = app.context_palette_entries();
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::EditSelected),
        "Enter, e"
    );
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::OpenSelectedInApp),
        "o"
    );
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::RevertSelectedFile),
        "r"
    );
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::RevertAllChanges),
        "Alt+R"
    );
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::OpenFolder),
        "F9"
    );
    assert_eq!(shortcut_for(&files_entries, PaletteAction::GitRefresh), "");
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::CopyCommitHash),
        ""
    );
    assert_eq!(
        shortcut_for(&files_entries, PaletteAction::OpenRepoInBrowser),
        ""
    );

    // In Diff: Diff-local shortcuts and shared Files/Diff shortcuts appear
    app.focus = Focus::Diff;
    let diff_entries = app.context_palette_entries();
    assert_eq!(diff_entries[0].action, PaletteAction::EditSelected);
    assert_eq!(diff_entries[1].action, PaletteAction::OpenSelectedInApp);
    assert_eq!(
        shortcut_for(&diff_entries, PaletteAction::EditSelected),
        "Enter, e"
    );
    assert_eq!(
        shortcut_for(&diff_entries, PaletteAction::OpenSelectedInApp),
        "o"
    );
    assert_eq!(shortcut_for(&diff_entries, PaletteAction::OpenFolder), "F9");
    assert_eq!(shortcut_for(&diff_entries, PaletteAction::GitRefresh), "");

    // In History: History-local shortcuts appear, Files-local ones do not
    app.focus = Focus::History;
    let history_entries = app.context_palette_entries();
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::CopyCommitHash),
        "c"
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::OpenCommitInBrowser),
        "o"
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::OpenRepoInBrowser),
        "F9"
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::OpenFolder),
        ""
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::ToggleHistoryBranchOnly),
        "b"
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::GitRefresh),
        ""
    );
    assert_eq!(
        shortcut_for(&history_entries, PaletteAction::RevertSelectedFile),
        ""
    );
}

#[test]
fn palette_shows_only_modal_actions_when_modal_is_open() {
    let mut app = test_app();

    // Worktree modal
    app.worktree_modal = Some(WorktreeModalState {
        entries: Vec::new(),
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::List,
        error: None,
    });
    let wt_entries = app.context_palette_entries();
    assert_eq!(wt_entries.len(), 5);
    assert!(wt_entries.iter().all(|e| e.label.starts_with("Worktree: ")));
    app.worktree_modal = None;

    // Floating editor modal
    app.open_editor("src/main.rs".into(), "hello".into());
    let ed_entries = app.context_palette_entries();
    assert_eq!(ed_entries.len(), 5);
    assert!(ed_entries.iter().all(|e| e.label.starts_with("Editor: ")));
    app.editing_file = None;

    // Commit popup modal
    app.commit_popup = true;
    let commit_entries = app.context_palette_entries();
    assert_eq!(commit_entries.len(), 3);
    assert!(
        commit_entries
            .iter()
            .all(|e| e.label.starts_with("Commit: "))
    );
    app.commit_popup = false;
}

#[test]
fn git_push_opens_confirmation_modal_and_cancels_cleanly() {
    let mut app = test_app();
    assert!(!app.has_modal_open());

    app.execute_palette_action(PaletteAction::GitPush);
    assert!(app.confirm_push.is_some());
    assert!(app.has_modal_open());

    let push_entries = app.context_palette_entries();
    assert_eq!(push_entries.len(), 3);
    assert_eq!(push_entries[0].action, PaletteAction::PushConfirm);
    assert_eq!(push_entries[1].action, PaletteAction::PushToggleForce);
    assert_eq!(push_entries[2].action, PaletteAction::PushCancel);

    assert!(!app.push_force_with_lease);
    app.execute_palette_action(PaletteAction::PushToggleForce);
    assert!(app.push_force_with_lease);
    assert_eq!(push_git_args(false), &["push"]);
    assert_eq!(push_git_args(true), &["push", "--force-with-lease"]);

    app.execute_palette_action(PaletteAction::PushCancel);
    assert!(app.confirm_push.is_none());
    assert!(!app.push_force_with_lease);
    assert!(!app.has_modal_open());
    assert_eq!(app.status_msg, "Push canceled");

    app.push_force_with_lease = true;
    app.execute_palette_action(PaletteAction::GitPush);
    assert!(app.confirm_push.is_some());
    assert!(!app.push_force_with_lease);
}

#[test]
fn parses_ssh_config_hosts_and_skips_wildcards() {
    let cfg = r#"
# Global defaults
Host *
ServerAliveInterval 60

Host prod-api
HostName 10.0.0.5
User deploy

Host staging bastion
HostName bast.example.com

Host *.internal !excluded
User nobody
"#;
    let hosts = parse_ssh_config_str(cfg);
    assert_eq!(
        hosts,
        vec![
            SshHostEntry {
                alias: "prod-api".into(),
                detail: Some("deploy@10.0.0.5".into()),
            },
            SshHostEntry {
                alias: "staging".into(),
                detail: Some("bast.example.com".into()),
            },
            SshHostEntry {
                alias: "bastion".into(),
                detail: Some("bast.example.com".into()),
            },
        ]
    );
}

#[test]
fn panel_zoom_toggles_100_percent_on_every_panel_and_unzooms_on_focus_change() {
    let mut app = test_app();
    app.agent_panel_open = true;
    assert_eq!(app.zoomed_panel, None);

    for panel in [
        Focus::Files,
        Focus::History,
        Focus::Diff,
        Focus::Term,
        Focus::RemoteTerm,
        Focus::Agent,
        Focus::AgentQueue,
    ] {
        app.set_focus(panel);
        app.toggle_panel_zoom();
        assert_eq!(app.zoomed_panel, Some(panel));
        assert!(app.status_msg.contains("zoomed 100%"));

        // Toggling again unzooms and restores layout
        app.toggle_panel_zoom();
        assert_eq!(app.zoomed_panel, None);
        assert!(app.status_msg.contains("unzoomed"));
    }

    // Switching focus to a different panel automatically exits zoom
    app.set_focus(Focus::Diff);
    app.toggle_panel_zoom();
    assert_eq!(app.zoomed_panel, Some(Focus::Diff));
    app.set_focus(Focus::Diff);
    assert_eq!(app.zoomed_panel, Some(Focus::Diff));
    app.focus_next();
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.zoomed_panel, None);

    // Hiding the Agent panel while zoomed on Agent or AgentQueue exits zoom
    app.set_focus(Focus::Agent);
    app.toggle_panel_zoom();
    assert_eq!(app.zoomed_panel, Some(Focus::Agent));
    app.toggle_agent_panel();
    assert!(!app.agent_panel_open);
    assert_eq!(app.zoomed_panel, None);

    // Palette action TogglePanelZoom triggers panel zoom for any focused panel
    app.set_focus(Focus::Files);
    app.execute_palette_action(PaletteAction::TogglePanelZoom);
    assert_eq!(app.zoomed_panel, Some(Focus::Files));
    app.execute_palette_action(PaletteAction::TogglePanelZoom);
    assert_eq!(app.zoomed_panel, None);
}

#[test]
fn terminal_maximize_toggles_and_restores_on_focus() {
    let mut app = test_app();
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);

    // Maximizing when focused on Term maximizes Local (minimizing Remote)
    app.focus = Focus::Term;
    app.toggle_term_maximize();
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);

    // Alt+K / Alt+J (focus_next / focus_prev) skip minimized RemoteTerm
    app.focus_next();
    assert_eq!(app.focus, Focus::Files);
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);
    app.focus_prev();
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);

    // Focusing RemoteTerm directly auto-restores split
    app.focus_remote_term();
    assert_eq!(app.focus, Focus::RemoteTerm);
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);

    // Maximizing when focused on RemoteTerm maximizes Remote
    app.toggle_term_maximize();
    assert_eq!(app.terminal_maximized, TerminalMaximized::Remote);

    // Focusing Local Term directly auto-restores split
    app.focus_local_term();
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);

    // Palette action ToggleTermMaximize toggles terminal maximize independently of F12 panel zoom
    assert!(
        app.context_palette_entries()
            .iter()
            .any(|e| e.action == PaletteAction::ToggleTermMaximize)
    );
    assert!(
        !app.contextual_palette_shortcut(PaletteAction::ToggleTermMaximize, "")
            .is_empty()
    );
    app.execute_palette_action(PaletteAction::ToggleTermMaximize);
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);
    assert_eq!(app.zoomed_panel, None);
    app.execute_palette_action(PaletteAction::ToggleTermMaximize);
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);

    // Contextual: outside Local/Remote Terminal, ToggleTermMaximize is hidden and a no-op
    app.focus = Focus::Files;
    assert!(
        !app.context_palette_entries()
            .iter()
            .any(|e| e.action == PaletteAction::ToggleTermMaximize)
    );
    assert_eq!(
        app.contextual_palette_shortcut(PaletteAction::ToggleTermMaximize, ""),
        ""
    );
    app.toggle_term_maximize();
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);
    assert_eq!(app.focus, Focus::Files);

    // Legacy keybindings.json with only `"toggle_term_maximize": "F12"` migrates cleanly
    // so F12 does 100% panel zoom and Alt+M toggles terminal split.
    let legacy = ShortcutsConfig::from_json_val(r#"{ "toggle_term_maximize": "F12" }"#).unwrap();
    assert_eq!(legacy.toggle_panel_zoom.primary_display(), "F12");
    assert_eq!(
        legacy.toggle_term_maximize.primary_display(),
        format!("{}+M", ALT_MOD_LABEL)
    );

    // Explicit `toggle_panel_zoom` preserves custom `toggle_term_maximize: F12`.
    let explicit = ShortcutsConfig::from_json_val(
        r#"{ "toggle_term_maximize": "F12", "toggle_panel_zoom": "F11" }"#,
    )
    .unwrap();
    assert_eq!(explicit.toggle_panel_zoom.primary_display(), "F11");
    assert_eq!(explicit.toggle_term_maximize.primary_display(), "F12");
}

#[test]
fn resize_mode_adjusts_panels_prompts_on_exit_and_layout_save_reset_work() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_resize_mode_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let local_path = base.join(".micro-ide").join("settings.json");
    let global_path = base.join("global").join("settings.json");
    std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
    std::fs::write(&global_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = local_path.clone();
    app.global_settings_path = global_path.clone();
    app.agent_panel_open = true;

    // Entering resize mode exits zoom and does not prompt if exited unchanged
    app.set_focus(Focus::Diff);
    app.toggle_panel_zoom();
    assert_eq!(app.zoomed_panel, Some(Focus::Diff));
    app.execute_palette_action(PaletteAction::LayoutResizeMode);
    assert_eq!(app.zoomed_panel, None);
    assert!(app.resize_mode);
    assert!(!app.resize_mode_changed);
    app.exit_resize_mode();
    assert!(!app.resize_mode);
    assert!(!app.resize_persist_prompt);

    // Resizing Files adjusts sidebar width (horizontal) and files height (vertical)
    app.set_focus(Focus::Files);
    app.enter_resize_mode();
    app.resize_active_panel(1, 1, false);
    assert_eq!(app.settings.sidebar_width_percent, 37);
    assert_eq!(app.settings.files_height_percent, 50);
    assert!(app.resize_mode_changed);

    // Fine step (Shift) adjusts by 1%
    app.resize_active_panel(-1, -1, true);
    assert_eq!(app.settings.sidebar_width_percent, 36);
    assert_eq!(app.settings.files_height_percent, 49);

    // Resizing Term vertically adjusts top_height_percent, and horizontally adjusts right agent width
    app.set_focus(Focus::Term);
    app.resize_active_panel(-1, -1, false);
    assert_eq!(app.settings.top_height_percent, 60);
    // Agent on Right: moving divider left (-1) widens agent panel (+5)
    assert_eq!(app.settings.agent_panel_width_percent, 37);

    // Clamping respects 20..=80 bounds
    for _ in 0..20 {
        app.resize_active_panel(-1, -1, false);
    }
    assert_eq!(app.settings.top_height_percent, 20);
    assert_eq!(app.settings.agent_panel_width_percent, 80);

    // Exiting resize mode after changes opens the persist confirmation modal; declining keeps session-only
    app.exit_resize_mode();
    assert!(!app.resize_mode);
    assert!(app.resize_persist_prompt);
    assert!(app.has_modal_open());
    app.confirm_resize_persist(false);
    assert!(!app.resize_persist_prompt);
    assert!(!app.has_modal_open());
    assert!(!local_path.exists());
    assert_eq!(app.settings.top_height_percent, 20);

    // Exiting resize mode and confirming persists to .micro-ide/settings.json
    app.enter_resize_mode();
    app.set_focus(Focus::Diff);
    app.resize_active_panel(0, 1, false);
    assert_eq!(app.settings.top_height_percent, 25);
    app.exit_resize_mode();
    assert!(app.resize_persist_prompt);
    app.confirm_resize_persist(true);
    assert!(!app.resize_persist_prompt);
    assert!(local_path.exists());
    let (reloaded, _) = load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(reloaded.top_height_percent, 25);
    assert_eq!(reloaded.sidebar_width_percent, 36);
    assert_eq!(reloaded.files_height_percent, 49);
    assert_eq!(reloaded.agent_panel_width_percent, 80);

    // Layout: Reset restores defaults in memory, and Layout: Save persists them
    app.execute_palette_action(PaletteAction::LayoutReset);
    let defaults = Settings::default();
    assert_eq!(app.settings.top_height_percent, defaults.top_height_percent);
    assert_eq!(
        app.settings.sidebar_width_percent,
        defaults.sidebar_width_percent
    );
    assert_eq!(
        app.settings.files_height_percent,
        defaults.files_height_percent
    );
    assert_eq!(
        app.settings.agent_panel_width_percent,
        defaults.agent_panel_width_percent
    );

    app.execute_palette_action(PaletteAction::LayoutSave);
    let (reloaded_reset, _) =
        load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(
        reloaded_reset.top_height_percent,
        defaults.top_height_percent
    );
    assert_eq!(
        reloaded_reset.sidebar_width_percent,
        defaults.sidebar_width_percent
    );

    // Status bar right renders RESIZE MODE badge
    let theme = Theme::default();
    let resize_bar: String = format_status_bar_right(
        &app.settings.shortcuts,
        &theme,
        Focus::Files,
        false,
        false,
        false,
        false,
        true,
    )
    .spans
    .iter()
    .map(|s| s.content.as_ref())
    .collect();
    assert!(resize_bar.contains("RESIZE MODE"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn persists_and_loads_terminal_maximized_and_agent_panel_position() {
    assert_eq!(
        Settings::from_json_str(Settings::default_json())
            .unwrap()
            .terminal_maximized,
        TerminalMaximized::None
    );
    assert_eq!(
        Settings::from_json_str(r#"{ "terminal_maximized": "local" }"#)
            .unwrap()
            .terminal_maximized,
        TerminalMaximized::Local
    );
    assert_eq!(
        Settings::from_json_str(r#"{ "terminal_maximized": "remote" }"#)
            .unwrap()
            .terminal_maximized,
        TerminalMaximized::Remote
    );
    assert!(Settings::from_json_str(r#"{ "terminal_maximized": "both" }"#).is_err());

    let tmp = std::env::temp_dir().join(format!("micro_ide_layout_persist_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp);
    let settings_path = tmp.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();

    app.settings.top_height_percent = 55;
    app.save_layout();
    app.toggle_agent_position();

    let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
    assert_eq!(reloaded.top_height_percent, 55);
    assert_eq!(reloaded.agent_panel_position, AgentPanelPosition::Left);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn persist_settings_value_creates_local_file_without_touching_global() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_local_persist_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let global_path = base.join("global").join("settings.json");
    let project_dir = base.join("project");
    let local_path = project_dir.join(".micro-ide").join("settings.json");
    std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::write(&global_path, Settings::default_json()).unwrap();
    let global_before = std::fs::read_to_string(&global_path).unwrap();

    let (loaded, _) = load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert!(!local_path.exists());
    assert_eq!(loaded.terminal_maximized, TerminalMaximized::None);

    let mut app = test_app();
    app.settings = loaded;
    app.settings_path = local_path.clone();
    app.global_settings_path = global_path.clone();
    app.focus = Focus::Term;

    app.settings.top_height_percent = 55;
    app.save_layout();
    app.toggle_diff_wrap();

    assert!(local_path.exists());
    let local_raw = std::fs::read_to_string(&local_path).unwrap();
    assert!(local_raw.contains("\"top_height_percent\": 55"));
    assert!(local_raw.contains("\"diff_wrap\": true"));
    assert_eq!(
        std::fs::read_to_string(&global_path).unwrap(),
        global_before
    );

    let (reloaded, _) = load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(reloaded.top_height_percent, 55);
    assert!(reloaded.diff_wrap);

    let _ = std::fs::remove_dir_all(&base);
}

static CWD_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn switching_project_worktree_or_cwd_reloads_and_persists_local_settings() {
    let _cwd_guard = CWD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct RestoreCwd(PathBuf);
    impl Drop for RestoreCwd {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }

    let orig_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(orig_cwd);

    let base = std::env::temp_dir().join(format!(
        "micro_ide_switch_settings_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let global_path = base.join("global").join("settings.json");
    let repo_a = base.join("repo_a");
    let repo_b = base.join("repo_b");
    let repo_c = base.join("repo_c");
    std::fs::create_dir_all(global_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(repo_a.join(".micro-ide")).unwrap();
    std::fs::create_dir_all(repo_b.join(".micro-ide")).unwrap();
    std::fs::create_dir_all(&repo_c).unwrap();
    git2::Repository::init(&repo_a).unwrap();
    git2::Repository::init(&repo_b).unwrap();
    git2::Repository::init(&repo_c).unwrap();

    std::fs::write(&global_path, Settings::default_json()).unwrap();
    std::fs::write(
        repo_a.join(".micro-ide/settings.json"),
        "{\n  \"terminal_maximized\": \"local\",\n  \"diff_wrap\": true\n}\n",
    )
    .unwrap();
    std::fs::write(
        repo_b.join(".micro-ide/settings.json"),
        "{\n  \"terminal_maximized\": \"remote\",\n  \"agent_panel_open\": false\n}\n",
    )
    .unwrap();

    std::env::set_current_dir(&repo_a).unwrap();
    let mut app = test_app();
    app.global_settings_path = global_path.clone();
    app.reload_settings();
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);
    assert!(app.diff_wrap);
    assert!(app.agent_panel_open);

    // Switching project loads repo_b local settings
    app.switch_to_project(&repo_b);
    assert_eq!(app.terminal_maximized, TerminalMaximized::Remote);
    assert!(!app.diff_wrap);
    assert!(!app.agent_panel_open);
    assert!(paths_refer_to_same_dir(
        &app.settings_path,
        &repo_b.join(".micro-ide/settings.json")
    ));

    // Switching via terminal cwd to repo_c (no local file) falls back to global defaults
    app.local_term_cwd = Some(repo_b.clone());
    assert!(app.sync_terminal_cwd(repo_c.clone()));
    assert_eq!(app.terminal_maximized, TerminalMaximized::None);
    assert!(app.agent_panel_open);
    assert!(app.settings_path.ends_with(".micro-ide/settings.json"));
    assert!(paths_refer_to_same_dir(
        app.settings_path.parent().unwrap().parent().unwrap(),
        &repo_c
    ));
    assert!(!repo_c.join(".micro-ide/settings.json").exists());

    // Saving layout in repo_c creates repo_c's local settings without modifying global
    app.focus = Focus::Term;
    app.settings.top_height_percent = 50;
    app.save_layout();
    assert!(repo_c.join(".micro-ide/settings.json").exists());
    let (reloaded_c, _) =
        load_settings_with_global_projects(&repo_c.join(".micro-ide/settings.json"), &global_path)
            .unwrap();
    assert_eq!(reloaded_c.top_height_percent, 50);
    let (global_after, _) = Settings::load_from_file(&global_path).unwrap();
    assert_eq!(global_after.top_height_percent, 65);

    // Switching worktree reloads target settings
    app.switch_to_worktree(&repo_a);
    assert_eq!(app.terminal_maximized, TerminalMaximized::Local);
    assert!(app.diff_wrap);
    assert!(paths_refer_to_same_dir(
        &app.settings_path,
        &repo_a.join(".micro-ide/settings.json")
    ));

    drop(_restore);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn parses_terminal_commands_and_caps_at_ten() {
    let json = r#"{
      "terminal_commands": [
        { "name": "Status", "command": "git status" },
        { "name": "Tests", "command": "cargo test" },
        { "name": "C2", "command": "echo 2" },
        { "name": "C3", "command": "echo 3" },
        { "name": "C4", "command": "echo 4" },
        { "name": "C5", "command": "echo 5" },
        { "name": "C6", "command": "echo 6" },
        { "name": "C7", "command": "echo 7" },
        { "name": "C8", "command": "echo 8" },
        { "name": "C9", "command": "echo 9" },
        { "name": "Extra", "command": "echo 10" }
      ]
    }"#;
    let s = Settings::from_json_str(json).unwrap();
    assert_eq!(s.terminal_commands.len(), 10);
    assert_eq!(s.terminal_commands[0].name, "Status");
    assert_eq!(s.terminal_commands[0].command, "git status");
    assert_eq!(s.terminal_commands[9].name, "C9");
}

#[test]
fn palette_shows_terminal_commands_only_when_focused_on_terminal() {
    let mut app = test_app();
    app.settings.terminal_commands = vec![
        TerminalCommand {
            name: "Status".into(),
            command: "git status".into(),
        },
        TerminalCommand {
            name: "Build".into(),
            command: "cargo build".into(),
        },
    ];

    // Hidden when focused on Files/History/Diff/Agent
    app.focus = Focus::Files;
    let files_items = app.filtered_context_palette_entries();
    assert!(
        !files_items
            .iter()
            .any(|i| matches!(i.action, PaletteAction::RunTerminalCommand(_)))
    );

    // Visible with 0..9 shortcuts when focused on Local or Remote terminal
    for term_focus in [Focus::Term, Focus::RemoteTerm] {
        app.focus = term_focus;
        let items = app.filtered_context_palette_entries();
        assert_eq!(items[0].label, "Terminal: Status");
        assert_eq!(items[0].shortcut, "0");
        assert!(matches!(
            items[0].action,
            PaletteAction::RunTerminalCommand(0)
        ));
        assert_eq!(items[1].label, "Terminal: Build");
        assert_eq!(items[1].shortcut, "1");
        assert!(matches!(
            items[1].action,
            PaletteAction::RunTerminalCommand(1)
        ));
    }

    // Executing queues the command
    app.execute_palette_action(PaletteAction::RunTerminalCommand(1));
    assert_eq!(app.terminal_pending_command.as_deref(), Some("cargo build"));
}

#[test]
fn terminal_commands_modal_opens_from_palette_filters_and_runs_in_local_terminal() {
    let mut app = test_app();
    app.focus = Focus::Files;
    app.settings.terminal_commands = vec![
        TerminalCommand {
            name: "Status".into(),
            command: "git status".into(),
        },
        TerminalCommand {
            name: "Tests".into(),
            command: "cargo test".into(),
        },
    ];

    let palette_entry = app
        .filtered_context_palette_entries()
        .into_iter()
        .find(|i| i.action == PaletteAction::TerminalCommands)
        .expect("Terminal: Favorite Commands should be in palette");
    assert_eq!(palette_entry.label, "Terminal: Favorite Commands");
    assert_eq!(palette_entry.shortcut, "");

    app.execute_palette_action(PaletteAction::TerminalCommands);
    assert!(app.terminal_commands_modal.is_some());
    assert!(app.has_modal_open());

    // When modal is open, palette shows modal-specific actions
    let modal_palette = app.filtered_context_palette_entries();
    assert!(
        modal_palette
            .iter()
            .any(|i| i.action == PaletteAction::TerminalCommandRunSelected)
    );

    // Filter by command text and run selected
    app.terminal_commands_modal.as_mut().unwrap().query = "cargo".into();
    app.run_selected_terminal_command();

    assert!(app.terminal_commands_modal.is_none());
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.terminal_pending_command.as_deref(), Some("cargo test"));
}

#[test]
fn terminal_commands_modal_add_edit_delete_persists_and_validates() {
    let tmp = std::env::temp_dir().join(format!(
        "micro_ide_term_cmds_test_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    let settings_path = tmp.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    app.open_terminal_commands_modal();

    // Empty name/command is rejected
    app.start_add_terminal_command();
    app.submit_terminal_command_form();
    assert!(
        app.terminal_commands_modal
            .as_ref()
            .unwrap()
            .error
            .is_some()
    );

    // Add valid command without alias (defaults name to command)
    if let Some(ref mut modal) = app.terminal_commands_modal {
        modal.mode = TerminalCommandsModalMode::Form {
            editing_index: None,
            command: "npm run dev".into(),
            command_cursor: "npm run dev".len(),
            alias: String::new(),
            alias_cursor: 0,
            focus_alias: false,
        };
    }
    app.submit_terminal_command_form();
    assert_eq!(app.settings.terminal_commands.len(), 1);
    assert_eq!(app.settings.terminal_commands[0].name, "npm run dev");
    assert_eq!(app.settings.terminal_commands[0].command, "npm run dev");

    // Reload from disk to verify persistence
    let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
    assert_eq!(reloaded.terminal_commands.len(), 1);
    assert_eq!(reloaded.terminal_commands[0].name, "npm run dev");

    // Edit selected command (starts with empty alias since name == command, then set alias)
    app.start_edit_selected_terminal_command();
    assert!(matches!(
        app.terminal_commands_modal.as_ref().unwrap().mode,
        TerminalCommandsModalMode::Form {
            editing_index: Some(0),
            ref alias,
            ..
        } if alias.is_empty()
    ));
    if let Some(ref mut modal) = app.terminal_commands_modal {
        modal.mode = TerminalCommandsModalMode::Form {
            editing_index: Some(0),
            command: "cargo build --release".into(),
            command_cursor: "cargo build --release".len(),
            alias: "Build".into(),
            alias_cursor: "Build".len(),
            focus_alias: true,
        };
    }
    app.submit_terminal_command_form();
    assert_eq!(app.settings.terminal_commands[0].name, "Build");
    assert_eq!(
        app.settings.terminal_commands[0].command,
        "cargo build --release"
    );

    // Delete selected command requires confirmation
    app.request_delete_selected_terminal_command();
    assert!(matches!(
        app.terminal_commands_modal.as_ref().unwrap().mode,
        TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
    ));
    assert_eq!(app.settings.terminal_commands.len(), 1);
    app.execute_palette_action(PaletteAction::TerminalCommandCancelSubmode);
    assert!(matches!(
        app.terminal_commands_modal.as_ref().unwrap().mode,
        TerminalCommandsModalMode::List
    ));
    assert_eq!(app.settings.terminal_commands.len(), 1);

    app.execute_palette_action(PaletteAction::TerminalCommandDeleteSelected);
    assert!(matches!(
        app.terminal_commands_modal.as_ref().unwrap().mode,
        TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
    ));
    app.execute_palette_action(PaletteAction::TerminalCommandConfirmDelete);
    assert!(matches!(
        app.terminal_commands_modal.as_ref().unwrap().mode,
        TerminalCommandsModalMode::List
    ));
    assert!(app.settings.terminal_commands.is_empty());
    let (reloaded_after_del, _) = Settings::load_from_file(&settings_path).unwrap();
    assert!(reloaded_after_del.terminal_commands.is_empty());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn terminal_commands_modal_reorder_persists() {
    let tmp = std::env::temp_dir().join(format!(
        "micro_ide_term_cmds_reorder_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();
    let settings_path = tmp.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    app.settings.terminal_commands = vec![
        TerminalCommand {
            name: "First".into(),
            command: "echo 1".into(),
        },
        TerminalCommand {
            name: "Second".into(),
            command: "echo 2".into(),
        },
        TerminalCommand {
            name: "Third".into(),
            command: "echo 3".into(),
        },
    ];
    app.open_terminal_commands_modal();
    app.terminal_commands_modal.as_mut().unwrap().selected = 1;

    app.move_selected_terminal_command(true);
    assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 0);
    assert_eq!(app.settings.terminal_commands[0].name, "Second");
    assert_eq!(app.settings.terminal_commands[1].name, "First");

    // Moving past top is a no-op
    app.move_selected_terminal_command(true);
    assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 0);
    assert_eq!(app.settings.terminal_commands[0].name, "Second");

    app.move_selected_terminal_command(false);
    assert_eq!(app.terminal_commands_modal.as_ref().unwrap().selected, 1);
    assert_eq!(app.settings.terminal_commands[0].name, "First");
    assert_eq!(app.settings.terminal_commands[1].name, "Second");

    let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
    assert_eq!(reloaded.terminal_commands[0].name, "First");
    assert_eq!(reloaded.terminal_commands[1].name, "Second");
    assert_eq!(reloaded.terminal_commands[2].name, "Third");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn parses_and_persists_projects_and_last_project_in_settings() {
    let raw = r#"{
  "projects": [
"/tmp/alpha",
"/tmp/beta",
"/tmp/alpha"
  ],
  "last_project": "/tmp/gamma"
}"#;
    let parsed = Settings::from_json_str(raw).unwrap();
    assert_eq!(parsed.projects, vec!["/tmp/alpha", "/tmp/beta"]);
    assert_eq!(parsed.last_project.as_deref(), Some("/tmp/gamma"));

    let updated = upsert_json_value(
        raw,
        "projects",
        "[\n    \"/tmp/alpha\",\n    \"/tmp/delta\"\n  ]",
    )
    .unwrap();
    let reparsed = Settings::from_json_str(&updated).unwrap();
    assert_eq!(reparsed.projects, vec!["/tmp/alpha", "/tmp/delta"]);
    assert_eq!(reparsed.last_project.as_deref(), Some("/tmp/gamma"));

    let updated_last = upsert_json_value(&updated, "last_project", "null").unwrap();
    let reparsed2 = Settings::from_json_str(&updated_last).unwrap();
    assert_eq!(reparsed2.last_project, None);
    assert!(reparsed2.open_recents_on_startup);

    let disabled = Settings::from_json_str(r#"{ "open_recents_on_startup": false }"#).unwrap();
    assert!(!disabled.open_recents_on_startup);
    assert!(Settings::from_json_str(r#"{ "open_recents_on_startup": "yes" }"#).is_err());
}

#[test]
fn startup_recents_modal_respects_setting_explicit_path_entries_and_dir_rules() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_startup_recents_modal_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let projects_root = base.join("Developer");
    let proj_a = projects_root.join("proj-a");
    let proj_b = projects_root.join("proj-b");
    let other_dir = base.join("other");
    std::fs::create_dir_all(proj_a.join(".micro-ide")).unwrap();
    std::fs::create_dir_all(proj_b.join(".micro-ide")).unwrap();
    std::fs::create_dir_all(&other_dir).unwrap();

    let mut app = test_app();
    assert!(app.settings.open_recents_on_startup);

    // No projects and no last_project -> never opens in Auto mode
    assert!(!app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // ForceOpen opens even with no projects, no last_project, explicit path, and setting disabled
    app.settings.open_recents_on_startup = false;
    assert!(app.maybe_open_startup_recents_modal_for(
        &other_dir,
        true,
        StartupRecentsOverride::ForceOpen
    ));
    assert!(app.project_modal.as_ref().unwrap().is_recents);
    app.project_modal = None;
    app.settings.open_recents_on_startup = true;

    // Only last_project equal to current_root -> no entries to show -> does not open
    app.settings.last_project = Some(other_dir.to_string_lossy().to_string());
    assert!(!app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // Only last_project pointing elsewhere -> opens as Recents with [LAST] entry
    app.settings.last_project = Some(proj_a.to_string_lossy().to_string());
    assert!(app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::Auto
    ));
    let modal = app.project_modal.as_ref().unwrap();
    assert!(modal.is_recents);
    assert_eq!(modal.entries.len(), 1);
    assert!(modal.entries[0].is_last);
    app.project_modal = None;

    // ForceSkip prevents opening even when Auto mode would open it
    assert!(!app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::ForceSkip
    ));
    assert!(app.project_modal.is_none());

    // Configure projects list
    app.settings.projects = vec![
        proj_a.to_string_lossy().to_string(),
        proj_b.to_string_lossy().to_string(),
    ];
    app.settings.last_project = Some(proj_a.to_string_lossy().to_string());

    // Explicit startup path given -> never opens in Auto mode
    assert!(!app.maybe_open_startup_recents_modal_for(
        &other_dir,
        true,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // Setting disabled -> never opens in Auto mode
    app.settings.open_recents_on_startup = false;
    assert!(!app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());
    app.settings.open_recents_on_startup = true;

    // In configured project (last_project) with .micro-ide and not a parent -> does not open
    assert!(!app.maybe_open_startup_recents_modal_for(
        &proj_a,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // In another configured project (even if not last_project) -> does not open
    assert!(!app.maybe_open_startup_recents_modal_for(
        &proj_b,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // In a configured project WITHOUT .micro-ide -> still does not open
    std::fs::remove_dir_all(proj_a.join(".micro-ide")).unwrap();
    assert!(!app.maybe_open_startup_recents_modal_for(
        &proj_a,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // In a non-configured directory WITH .micro-ide -> does not open
    let local_proj = base.join("local-proj");
    std::fs::create_dir_all(local_proj.join(".micro-ide")).unwrap();
    assert!(!app.maybe_open_startup_recents_modal_for(
        &local_proj,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_none());

    // In a non-configured directory WITHOUT .micro-ide -> opens
    assert!(app.maybe_open_startup_recents_modal_for(
        &other_dir,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_some());
    app.project_modal = None;

    // In parent folder of projects (even if it is last_project and has .micro-ide) -> opens
    std::fs::create_dir_all(projects_root.join(".micro-ide")).unwrap();
    app.settings.last_project = Some(projects_root.to_string_lossy().to_string());
    assert!(app.maybe_open_startup_recents_modal_for(
        &projects_root,
        false,
        StartupRecentsOverride::Auto
    ));
    assert!(app.project_modal.is_some());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn persist_current_folder_as_last_on_exit_saves_any_folder_unless_modal_open() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_last_folder_exit_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let plain_folder = base.join("plain-notes");
    let other_folder = base.join("other-folder");
    let global_settings = base.join("global_settings.json");
    std::fs::create_dir_all(&plain_folder).unwrap();
    std::fs::create_dir_all(&other_folder).unwrap();
    std::fs::write(&global_settings, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = global_settings.clone();
    app.global_settings_path = global_settings.clone();

    // Exiting in a plain non-project folder saves it as last_project
    app.persist_current_folder_as_last_on_exit_for(&plain_folder);
    let saved = Settings::load_from_file(&global_settings).unwrap().0;
    assert_eq!(
        saved.last_project.as_deref(),
        Some(plain_folder.to_string_lossy().as_ref())
    );

    // If the project modal is still open (e.g., user quit immediately on startup modal),
    // do NOT overwrite last_project
    app.open_project_modal();
    app.persist_current_folder_as_last_on_exit_for(&other_folder);
    let unchanged = Settings::load_from_file(&global_settings).unwrap().0;
    assert_eq!(
        unchanged.last_project.as_deref(),
        Some(plain_folder.to_string_lossy().as_ref())
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn visit_project_page_palette_entry_has_no_shortcut() {
    let item = PALETTE_ITEMS
        .iter()
        .find(|i| i.action == PaletteAction::VisitProjectPage)
        .expect("VisitProjectPage item should exist in PALETTE_ITEMS");
    assert_eq!(item.label, "App: micro-ide Home");
    assert_eq!(item.shortcut, "");
    assert_eq!(
        ShortcutsConfig::default().palette_shortcut(PaletteAction::VisitProjectPage, item.shortcut),
        ""
    );
    assert_eq!(
        crate::domain::update::PROJECT_URL,
        "https://github.com/hector6872/micro-ide"
    );
}

#[test]
fn projects_palette_entry_has_no_shortcut_and_opens_modal() {
    let item = PALETTE_ITEMS
        .iter()
        .find(|i| i.action == PaletteAction::Projects)
        .expect("Projects item should exist in PALETTE_ITEMS");
    assert_eq!(item.shortcut, "");

    let mut app = test_app();
    assert!(app.project_modal.is_none());
    app.execute_palette_action(PaletteAction::Projects);
    assert!(app.project_modal.is_some());

    // When project_modal is open, command palette shows modal actions
    let modal_entries = app.filtered_context_palette_entries();
    assert!(
        modal_entries
            .iter()
            .all(|e| e.label.starts_with("Project: "))
    );
}

#[test]
fn project_modal_sorts_by_mtime_filters_and_handles_last_project() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_proj_sort_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let dir_old = base.join("alpha-old");
    let dir_new = base.join("zeta-new");
    let dir_last = base.join("prev-last");
    std::fs::create_dir_all(&dir_old).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::create_dir_all(&dir_new).unwrap();
    std::fs::create_dir_all(&dir_last).unwrap();

    let mut app = test_app();
    app.settings.projects = vec![
        dir_old.to_string_lossy().to_string(),
        dir_new.to_string_lossy().to_string(),
    ];
    app.settings.last_project = Some(dir_last.to_string_lossy().to_string());

    app.open_project_modal();
    let modal = app.project_modal.as_ref().unwrap();
    // Special last_project comes first, then newer mtime before older mtime
    assert_eq!(modal.entries.len(), 3);
    assert!(modal.entries[0].is_last);
    assert_eq!(modal.entries[0].path, normalize_path(&dir_last));
    assert_eq!(modal.entries[1].path, normalize_path(&dir_new));
    assert_eq!(modal.entries[2].path, normalize_path(&dir_old));

    // Text filtering matches name or path case-insensitively
    let mut filtered_modal = modal.clone();
    filtered_modal.query = "ZETA".to_string();
    let filtered = filtered_project_entries(&filtered_modal);
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].path, normalize_path(&dir_new));

    // If last_project equals current root, it is NOT shown as special project
    let current_root = resolve_repo_root();
    app.settings.last_project = Some(current_root.to_string_lossy().to_string());
    app.open_project_modal();
    let modal2 = app.project_modal.as_ref().unwrap();
    assert_eq!(modal2.entries.len(), 2);
    assert!(modal2.entries.iter().all(|e| !e.is_last));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn projects_always_load_from_and_persist_to_global_settings() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_proj_global_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&base).unwrap();
    let local_settings = base.join("local_settings.json");
    let global_settings = base.join("global_settings.json");
    let project_a = base.join("project_a");
    let project_b = base.join("project_b");
    std::fs::create_dir_all(&project_a).unwrap();
    std::fs::create_dir_all(&project_b).unwrap();

    std::fs::write(
        &local_settings,
        format!(
            r#"{{ "tab_size": 4, "projects": [{}], "last_project": {} }}"#,
            escape_json_string(&project_a.to_string_lossy()),
            escape_json_string(&project_a.to_string_lossy()),
        ),
    )
    .unwrap();
    std::fs::write(
        &global_settings,
        format!(
            r#"{{ "tab_size": 2, "projects": [{}], "last_project": null }}"#,
            escape_json_string(&project_b.to_string_lossy()),
        ),
    )
    .unwrap();

    let (loaded, _) =
        load_settings_with_global_projects(&local_settings, &global_settings).unwrap();
    assert_eq!(loaded.tab_size, 4);
    assert_eq!(
        loaded.projects,
        vec![project_b.to_string_lossy().to_string()]
    );
    assert_eq!(loaded.last_project, None);

    let mut app = test_app();
    app.settings = loaded;
    app.settings_path = local_settings.clone();
    app.global_settings_path = global_settings.clone();
    app.local_term_cwd = Some(project_a.clone());
    app.add_current_project();
    app.settings.last_project = Some(project_b.to_string_lossy().to_string());
    app.persist_last_project();

    let global_after = Settings::load_from_file(&global_settings).unwrap().0;
    assert_eq!(global_after.projects.len(), 2);
    assert!(
        global_after
            .projects
            .iter()
            .any(|p| paths_refer_to_same_dir(Path::new(p), &project_a))
    );
    assert_eq!(
        global_after.last_project.as_deref(),
        Some(project_b.to_string_lossy().as_ref())
    );

    let local_after = Settings::load_from_file(&local_settings).unwrap().0;
    assert_eq!(
        local_after.projects,
        vec![project_a.to_string_lossy().to_string()]
    );
    assert_eq!(
        local_after.last_project.as_deref(),
        Some(project_a.to_string_lossy().as_ref())
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn project_modal_add_current_dedupes_and_delete_persists() {
    let base = std::env::temp_dir().join(format!(
        "micro_ide_proj_persist_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&base).unwrap();
    let settings_path = base.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    app.open_project_modal();

    // Add current path
    app.add_current_project();
    assert_eq!(app.settings.projects.len(), 1);
    let saved = Settings::load_from_file(&settings_path).unwrap().0;
    assert_eq!(saved.projects.len(), 1);

    // Adding again should not duplicate
    app.add_current_project();
    assert_eq!(app.settings.projects.len(), 1);
    assert_eq!(
        app.project_modal.as_ref().unwrap().status.as_deref(),
        Some("Current path is already in projects")
    );

    // Delete selected project requires confirmation
    app.request_delete_selected_project();
    assert!(matches!(
        app.project_modal.as_ref().unwrap().mode,
        ProjectModalMode::ConfirmDelete { .. }
    ));
    assert_eq!(app.settings.projects.len(), 1);
    app.execute_palette_action(PaletteAction::ProjectCancelSubmode);
    assert!(matches!(
        app.project_modal.as_ref().unwrap().mode,
        ProjectModalMode::List
    ));
    assert_eq!(app.settings.projects.len(), 1);

    app.execute_palette_action(PaletteAction::ProjectDeleteSelected);
    assert!(matches!(
        app.project_modal.as_ref().unwrap().mode,
        ProjectModalMode::ConfirmDelete { .. }
    ));
    app.execute_palette_action(PaletteAction::ProjectConfirmDelete);
    assert!(matches!(
        app.project_modal.as_ref().unwrap().mode,
        ProjectModalMode::List
    ));
    assert!(app.settings.projects.is_empty());
    let saved_after = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(saved_after.projects.is_empty());

    // When terminal cwd changes to another folder, add_current_project uses it
    let term_dir = base.join("other_terminal_folder");
    std::fs::create_dir_all(&term_dir).unwrap();
    app.local_term_cwd = Some(term_dir.clone());
    app.add_current_project();
    assert_eq!(app.settings.projects.len(), 1);
    assert!(paths_refer_to_same_dir(
        Path::new(&app.settings.projects[0]),
        &term_dir
    ));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn settings_palette_offers_global_and_local_editors() {
    assert!(
        PALETTE_ITEMS
            .iter()
            .any(|i| i.action == PaletteAction::EditSettingsGlobal)
    );
    assert!(
        PALETTE_ITEMS
            .iter()
            .any(|i| i.action == PaletteAction::EditSettingsLocal)
    );

    let base = std::env::temp_dir().join(format!(
        "micro_ide_edit_settings_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&base).unwrap();
    let global_settings = base.join("global_settings.json");
    let local_settings = base.join(".micro-ide/settings.json");

    let mut app = test_app();
    app.global_settings_path = global_settings.clone();
    app.settings_path = local_settings.clone();

    app.execute_palette_action(PaletteAction::EditSettingsGlobal);
    assert_eq!(
        app.editing_file.as_deref(),
        Some(global_settings.to_string_lossy().as_ref())
    );
    assert!(global_settings.exists());
    assert!(app.is_settings_file_path(&global_settings));
    assert!(app.is_settings_file_path(&local_settings));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn worktree_modal_filters_by_branch_and_path() {
    let make = |branch: &str, path: &str| WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.into(),
        branch_ref: Some(branch.into()),
        head_short: "1234567".into(),
        is_main: false,
        is_current: false,
        is_dirty: false,
        is_locked: false,
        is_prunable: false,
    };
    let mut modal = WorktreeModalState {
        entries: vec![
            make("main", "/repos/app"),
            make("feat/auth", "/repos/app-auth"),
            make("fix/bug", "/tmp/hotfix"),
        ],
        selected: 0,
        query: String::new(),
        mode: WorktreeModalMode::List,
        error: None,
    };

    assert_eq!(modal.filtered_entries().len(), 3);

    modal.query = "AUTH".into();
    let filtered = modal.filtered_entries();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].branch, "feat/auth");
    assert_eq!(modal.selected_entry().unwrap().branch, "feat/auth");

    modal.query = "hotfix".into();
    let filtered = modal.filtered_entries();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].branch, "fix/bug");
}

#[test]
fn format_git_spawn_error_distinguishes_missing_git_cli() {
    let not_found = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
    assert_eq!(
        format_git_spawn_error("Error", &not_found),
        "git CLI is not installed"
    );

    let perm = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    assert_eq!(format_git_spawn_error("Error", &perm), "Error: denied");
}

#[test]
fn write_key_forwards_shift_tab_as_backtab_escape() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut buf = Vec::new();
    write_key_to_writer(
        &mut buf,
        &from_crossterm_key_event(&KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)).unwrap(),
    );
    assert_eq!(buf, b"\x1b[Z");

    buf.clear();
    write_key_to_writer(
        &mut buf,
        &from_crossterm_key_event(&KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT)).unwrap(),
    );
    assert_eq!(buf, b"\x1b[Z");

    buf.clear();
    write_key_to_writer(
        &mut buf,
        &from_crossterm_key_event(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)).unwrap(),
    );
    assert_eq!(buf, b"\t");
}

#[test]
fn write_key_forwards_ctrl_alt_and_modified_navigation_keys() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let encode = |code, mods| {
        let mut buf = Vec::new();
        write_key_to_writer(
            &mut buf,
            &from_crossterm_key_event(&KeyEvent::new(code, mods)).unwrap(),
        );
        buf
    };

    assert_eq!(encode(KeyCode::Char('c'), KeyModifiers::CONTROL), b"\x03");
    assert_eq!(encode(KeyCode::Char('d'), KeyModifiers::CONTROL), b"\x04");
    assert_eq!(encode(KeyCode::Char('l'), KeyModifiers::CONTROL), b"\x0c");
    assert_eq!(encode(KeyCode::Char('w'), KeyModifiers::CONTROL), b"\x17");
    assert_eq!(encode(KeyCode::Char(' '), KeyModifiers::CONTROL), b"\x00");
    assert_eq!(encode(KeyCode::Char('b'), KeyModifiers::ALT), b"\x1bb");
    assert_eq!(
        encode(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        ),
        b"\x1b\x12"
    );
    assert_eq!(encode(KeyCode::Enter, KeyModifiers::ALT), b"\x1b\r");
    assert_eq!(encode(KeyCode::Backspace, KeyModifiers::ALT), b"\x1b\x7f");
    assert_eq!(encode(KeyCode::Backspace, KeyModifiers::CONTROL), b"\x08");
    assert_eq!(encode(KeyCode::Left, KeyModifiers::CONTROL), b"\x1b[1;5D");
    assert_eq!(encode(KeyCode::Right, KeyModifiers::SHIFT), b"\x1b[1;2C");
    assert_eq!(encode(KeyCode::Home, KeyModifiers::CONTROL), b"\x1b[1;5H");
    assert_eq!(encode(KeyCode::Delete, KeyModifiers::CONTROL), b"\x1b[3;5~");
    assert_eq!(encode(KeyCode::PageUp, KeyModifiers::NONE), b"\x1b[5~");
    assert_eq!(encode(KeyCode::PageDown, KeyModifiers::SHIFT), b"\x1b[6;2~");
    assert_eq!(encode(KeyCode::F(8), KeyModifiers::NONE), b"\x1b[19~");
    assert_eq!(encode(KeyCode::F(1), KeyModifiers::SHIFT), b"\x1b[1;2P");
}

#[test]
fn write_key_respects_application_cursor_mode() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let encode_app = |code, mods| {
        let mut buf = Vec::new();
        write_key_to_writer_with_mode(
            &mut buf,
            &from_crossterm_key_event(&KeyEvent::new(code, mods)).unwrap(),
            true,
        );
        buf
    };

    assert_eq!(encode_app(KeyCode::Up, KeyModifiers::NONE), b"\x1bOA");
    assert_eq!(encode_app(KeyCode::Down, KeyModifiers::NONE), b"\x1bOB");
    assert_eq!(encode_app(KeyCode::Right, KeyModifiers::NONE), b"\x1bOC");
    assert_eq!(encode_app(KeyCode::Left, KeyModifiers::NONE), b"\x1bOD");
    assert_eq!(encode_app(KeyCode::Home, KeyModifiers::NONE), b"\x1bOH");
    assert_eq!(encode_app(KeyCode::End, KeyModifiers::NONE), b"\x1bOF");
    // Modified keys still use CSI format even in application cursor mode.
    assert_eq!(
        encode_app(KeyCode::Left, KeyModifiers::CONTROL),
        b"\x1b[1;5D"
    );
    assert_eq!(encode_app(KeyCode::Left, KeyModifiers::ALT), b"\x1b[1;3D");
}

#[test]
fn agent_turn_completion_and_unfocused_blink() {
    let mut app = test_app();

    // No BEL -> does not trigger
    assert!(!app.check_agent_turn_finished(false));
    assert!(!app.agent_done_notify);

    // BEL while focused -> does not notify or blink later when switching windows
    assert!(!app.check_agent_turn_finished(true));
    assert!(!app.agent_done_notify);
    app.window_focused = false;
    assert!(!app.should_blink_agent_done(std::time::Instant::now()));

    // BEL while unfocused -> notifies and blinks every 500ms
    assert!(app.check_agent_turn_finished(true));
    assert!(app.agent_done_notify);
    let done_at = app.agent_done_at.unwrap();
    assert!(app.should_blink_agent_done(done_at + std::time::Duration::from_millis(100)));
    assert!(!app.should_blink_agent_done(done_at + std::time::Duration::from_millis(600)));
    assert!(app.should_blink_agent_done(done_at + std::time::Duration::from_millis(1100)));

    // FocusGained / clear stops notification & blink
    app.window_focused = true;
    app.clear_agent_done_notify();
    assert!(!app.agent_done_notify);
    assert!(!app.should_blink_agent_done(done_at + std::time::Duration::from_millis(1100)));
}

#[test]
fn agent_turn_completion_falls_back_to_output_quiescence_without_bel() {
    let mut app = test_app();
    let t0 = std::time::Instant::now();

    // Without submitting a turn, output quiescence does not trigger finished.
    assert_eq!(app.poll_agent_turn_finished(false, 1, t0), (false, false));
    assert_eq!(
        app.poll_agent_turn_finished(false, 1, t0 + std::time::Duration::from_secs(5)),
        (false, false)
    );

    // Brief output burst after Enter (< min active duration) does not false-trigger.
    app.note_agent_turn_submitted(t0, 10);
    assert_eq!(
        app.poll_agent_turn_finished(false, 11, t0 + std::time::Duration::from_millis(50)),
        (false, false)
    );
    assert_eq!(
        app.poll_agent_turn_finished(false, 11, t0 + std::time::Duration::from_millis(2100)),
        (false, false)
    );
    assert!(!app.agent_turn_pending);

    // Sustained output followed by 2s of quiescence triggers finished (and notifies when unfocused).
    app.window_focused = false;
    let t1 = t0 + std::time::Duration::from_secs(10);
    app.note_agent_turn_submitted(t1, 20);
    assert_eq!(
        app.poll_agent_turn_finished(false, 21, t1 + std::time::Duration::from_millis(200)),
        (false, false)
    );
    assert_eq!(
        app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(900)),
        (false, false)
    );
    assert_eq!(
        app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(2500)),
        (false, false)
    );
    assert_eq!(
        app.poll_agent_turn_finished(false, 22, t1 + std::time::Duration::from_millis(2950)),
        (true, true)
    );
    assert!(!app.agent_turn_pending);

    // BEL still triggers immediately and clears pending idle tracking.
    let t2 = t1 + std::time::Duration::from_secs(10);
    app.note_agent_turn_submitted(t2, 30);
    assert_eq!(
        app.poll_agent_turn_finished(true, 31, t2 + std::time::Duration::from_millis(100)),
        (true, true)
    );
    assert!(!app.agent_turn_pending);
}

#[test]
fn standalone_bel_detector_ignores_osc_and_string_terminators() {
    let mut detector = StandaloneBelDetector::default();

    // OSC title updates (e.g. Claude spinner) terminated with BEL must not trigger.
    assert!(!detector.feed(b"\x1b]0;\xe2\xa0\x8b Thinking...\x07"));
    assert!(!detector.feed(b"\x1b]2;Working\x07\x1b]8;;https://example.com\x07link\x1b]8;;\x07"));

    // Other string control sequences (DCS, PM, APC, SOS) terminated with BEL must not trigger.
    assert!(!detector.feed(b"\x1bP1$q\x07\x1b^pm\x07\x1b_apc\x07\x1bXsos\x07"));

    // Chunked OSC across read boundaries must not trigger.
    assert!(!detector.feed(b"\x1b"));
    assert!(!detector.feed(b"]0;Spinner"));
    assert!(!detector.feed(b"\x07"));

    // Standalone BEL outside OSC/string sequences must trigger.
    assert!(detector.feed(b"done\x07"));

    // OSC terminated with ST (\x1b\\) split across chunks, followed by standalone BEL.
    assert!(!detector.feed(b"\x1b]0;Title\x1b"));
    assert!(!detector.feed(b"\\"));
    assert!(detector.feed(b"\x07"));

    // OSC terminated by BEL immediately followed by standalone BEL.
    assert!(detector.feed(b"\x1b]0;Title\x07\x07"));
}

#[test]
fn agent_folder_diff_label_detects_mismatch() {
    let mut app = test_app();
    let base = std::env::temp_dir().join(format!("micro_ide_folder_diff_{}", std::process::id()));
    let dir_a = base.join("folder_diff_a");
    let dir_b = base.join("folder_diff_b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    // No active agent -> no diff label
    app.local_term_cwd = Some(dir_a.clone());
    assert_eq!(app.agent_folder_diff_label(), None);

    // Agent in same directory -> no diff label
    app.agent_launch_cwd = Some(dir_a.clone());
    assert_eq!(app.agent_folder_diff_label(), None);

    // Local terminal / project changed -> shows folder diff
    app.local_term_cwd = Some(dir_b.clone());
    let label = app.agent_folder_diff_label().expect("expected folder diff");
    assert!(label.starts_with("⚠ folder diff: "), "got: {label}");
    assert!(label.contains("->"), "got: {label}");

    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn pty_session_spawn_in_dir_and_current_cwd() {
    let dir = std::env::temp_dir().join(format!("micro_ide_pty_cwd_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut pty = PtySession::spawn_in_dir(Some("sleep 5"), (24, 80), Some(&dir))
        .expect("spawn_in_dir should succeed");
    let observed = pty.current_cwd().expect("current_cwd should resolve");
    assert!(
        paths_refer_to_same_dir(&observed, &dir),
        "expected {}, got {}",
        dir.display(),
        observed.display()
    );
    pty.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sync_terminal_cwd_refreshes_panels_on_repo_change() {
    let _cwd_guard = CWD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct RestoreCwd(PathBuf);
    impl Drop for RestoreCwd {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }

    let orig_cwd = std::env::current_dir().unwrap();
    let _restore = RestoreCwd(orig_cwd.clone());

    let base = std::env::temp_dir().join(format!(
        "micro_ide_sync_cwd_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let repo_a = base.join("repo_a");
    let repo_b = base.join("repo_b");
    std::fs::create_dir_all(repo_a.join("sub")).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    git2::Repository::init(&repo_a).unwrap();
    git2::Repository::init(&repo_b).unwrap();
    std::fs::write(repo_b.join("new_file.txt"), "hello\n").unwrap();

    std::env::set_current_dir(&repo_a).unwrap();
    let mut app = test_app();
    app.local_term_cwd = Some(repo_a.clone());
    app.refresh_git();
    assert!(app.files.is_empty());

    // Moving to a subdir of the same repo updates local_term_cwd without changing root
    assert!(!app.sync_terminal_cwd(repo_a.join("sub")));
    assert!(paths_refer_to_same_dir(
        app.local_term_cwd.as_deref().unwrap(),
        &repo_a.join("sub")
    ));

    // Moving to a different repo updates cwd and refreshes files/panels
    assert!(app.sync_terminal_cwd(repo_b.clone()));
    assert!(paths_refer_to_same_dir(
        &std::env::current_dir().unwrap(),
        &repo_b
    ));
    let start = std::time::Instant::now();
    while app.pending_git_refresh.is_some() && start.elapsed() < std::time::Duration::from_secs(5) {
        app.poll_pending_git_refresh();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(app.pending_git_refresh.is_none());
    assert_eq!(app.files.len(), 1);
    assert_eq!(app.files[0].path, "new_file.txt");

    drop(_restore);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn apply_git_refresh_snapshot_updates_diff_when_history_focused() {
    let mut app = test_app();
    app.focus = Focus::History;
    app.files = vec![FileEntry {
        path: "external.txt".into(),
        status: FileStatus::New,
        stats: DiffStats {
            insertions: 1,
            deletions: 0,
        },
    }];
    app.diff_lines = vec![StyledLine::raw("+hello from external")];
    app.git_refresh_gen = 42;

    let applied = app.apply_git_refresh_snapshot(GitRefreshSnapshot {
        generation: 42,
        in_git_repo: true,
        files: Vec::new(),
        files_diff_stats: DiffStats::default(),
        parent_diff_stats: None,
        history: Vec::new(),
        history_has_more: false,
        history_branch_commit_count: 0,
        diff_lines: vec![StyledLine::raw("Clean working tree")],
        reset_scroll: false,
        status_override: None,
    });

    assert!(applied);
    assert!(app.files.is_empty());
    assert_eq!(
        app.diff_lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>(),
        vec!["Clean working tree".to_string()]
    );
}

#[test]
fn sync_output_buffer_batches_frames_across_split_chunks() {
    let mut sync = SyncOutputBuffer::new();
    let mut emitted: Vec<Vec<u8>> = Vec::new();

    // Normal text followed by partial SYNC_BEGIN ("\x1b[?20")
    sync.push(b"hello\x1b[?20", |c| emitted.push(c.to_vec()));
    assert_eq!(emitted, vec![b"hello".to_vec()]);

    // Rest of SYNC_BEGIN ("26h") + frame part 1 + partial SYNC_END ("\x1b[?202")
    sync.push(b"26hframe1-\x1b[?202", |c| emitted.push(c.to_vec()));
    assert_eq!(emitted.len(), 1);

    // Rest of SYNC_END ("6l") + trailing normal output
    sync.push(b"6l-after", |c| emitted.push(c.to_vec()));
    assert_eq!(
        emitted,
        vec![b"hello".to_vec(), b"frame1-".to_vec(), b"-after".to_vec(),]
    );
}

#[test]
fn normalize_vt100_sequences_maps_csi_save_restore_cursor() {
    let mut parser = new_vt100_parser(5, 20, 0);
    let raw = b"> /\x1b[s\r\n  /help\r\n  /clear\x1b[uc";
    let norm = normalize_vt100_sequences(raw);
    parser.process(&norm);
    assert_eq!(parser.screen().contents().lines().next(), Some("> /c"));
    assert_eq!(parser.screen().cursor_position(), (0, 4));
}

#[test]
fn normalize_vt100_sequences_handles_colon_truecolor_underline_and_underline_color() {
    let mut parser = new_vt100_parser(3, 30, 0);
    // Colon-separated truecolor fg+bg + curly underline, then underline color 58;2;0;128;255
    // (which without normalization would trigger dim=2 and reset=0 in vt100 0.16), then 4:0.
    let raw = b"\x1b[38:2::100:150:200;48:2::20:30:40;4:3mA\x1b[58;2;0;128;255mB\x1b[4:0;59mC";
    let norm = normalize_vt100_sequences(raw);
    parser.process(&norm);
    let screen = parser.screen();

    let cell_a = screen.cell(0, 0).unwrap();
    assert_eq!(cell_a.fgcolor(), vt100::Color::Rgb(100, 150, 200));
    assert_eq!(cell_a.bgcolor(), vt100::Color::Rgb(20, 30, 40));
    assert!(cell_a.underline());

    let cell_b = screen.cell(0, 1).unwrap();
    assert_eq!(cell_b.fgcolor(), vt100::Color::Rgb(100, 150, 200));
    assert_eq!(cell_b.bgcolor(), vt100::Color::Rgb(20, 30, 40));
    assert!(!cell_b.dim());

    let cell_c = screen.cell(0, 2).unwrap();
    assert!(!cell_c.underline());

    // Fast path borrows unchanged sequences.
    let plain = b"\x1b[38;2;1;2;3mhello\x1b[0m";
    assert!(matches!(
        normalize_vt100_sequences(plain),
        std::borrow::Cow::Borrowed(_)
    ));
}

#[test]
fn rgb_to_xterm256_quantizes_colors_and_buffer() {
    assert_eq!(rgb_to_xterm256(0, 0, 0), 16);
    assert_eq!(rgb_to_xterm256(255, 255, 255), 231);
    assert_eq!(rgb_to_xterm256(255, 0, 0), 196);
    assert_eq!(rgb_to_xterm256(128, 128, 128), 244);

    let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
    buf[(0, 0)].fg = Color::Rgb(255, 0, 0);
    buf[(0, 0)].bg = Color::Rgb(0, 0, 0);
    buf[(1, 0)].fg = Color::Indexed(33);
    quantize_buffer_rgb_to_256(&mut buf);
    assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
    assert_eq!(buf[(0, 0)].bg, Color::Indexed(16));
    assert_eq!(buf[(1, 0)].fg, Color::Indexed(33));
}

#[test]
fn normalize_vt100_sequences_maps_ecma48_cursor_aliases() {
    let mut parser = new_vt100_parser(4, 30, 0);
    // Write "auto mode", then use HPA (`) + EL (K) to replace the line, and HVP (f) to move.
    let raw = b"auto mode\x1b[1`\x1b[2Kplan mode\x1b[2;3fhi\x1b[2e\x1b[1k\x1b[4a\x1b[2j!";
    let norm = normalize_vt100_sequences(raw);
    parser.process(&norm);
    let contents = parser.screen().contents();
    let lines: Vec<&str> = contents.lines().collect();
    assert_eq!(lines.first().copied(), Some("plan mode"));
    assert_eq!(lines.get(1).copied(), Some("  hi"));
    // Row 2 (1-based) + 2 down (e) - 1 up (k) = row 3 (2 in 0-based), col 4 + 4 right (a) - 2 left (j) = col 6.
    assert_eq!(lines.get(2).copied(), Some("      !"));
}

#[test]
fn process_vt100_bytes_handles_cbt_and_cht_tab_stops() {
    let mut parser = new_vt100_parser(4, 30, 0);
    // Write 23 chars (cursor at col 23), then CBT 3 (\x1b[3Z) -> 23 -> 16 -> 8 -> 0.
    process_vt100_bytes(&mut parser, b"> ok esto es una preuba\x1b[3Z");
    assert_eq!(parser.screen().cursor_position(), (0, 0));

    // CHT 2 (\x1b[2I) from col 0 -> col 16, then CBT 1 (\x1b[Z) -> col 8.
    process_vt100_bytes(&mut parser, b"\x1b[2I");
    assert_eq!(parser.screen().cursor_position(), (0, 16));
    process_vt100_bytes(&mut parser, b"\x1b[Z");
    assert_eq!(parser.screen().cursor_position(), (0, 8));

    // CHT from col 20 clamps at last column (29).
    process_vt100_bytes(&mut parser, b"\x1b[21G\x1b[5I");
    assert_eq!(parser.screen().cursor_position(), (0, 29));
}

#[test]
fn process_vt100_bytes_emulates_irm_insert_mode_for_nano() {
    let mut parser = new_vt100_parser(4, 30, 0);
    let mut state = Vt100StreamState::default();

    // Initial text on row 0: "hola mundo"
    process_vt100_bytes_with_state(&mut parser, &mut state, b"hola mundo");
    // Move cursor to col 5 ("m") and insert "gran " using IRM (\x1b[4h ... \x1b[4l) like nano.
    process_vt100_bytes_with_state(
        &mut parser,
        &mut state,
        b"\x1b[1;6H\x1b[4hg\x1b[4l\x1b[1;7H\x1b[4hr\x1b[4l\x1b[1;8H\x1b[4ha\x1b[4l\x1b[1;9H\x1b[4hn\x1b[4l\x1b[1;10H\x1b[4h \x1b[4l",
    );
    assert_eq!(
        parser.screen().contents().lines().next(),
        Some("hola gran mundo")
    );
    assert!(!state.insert_mode);

    // Insert mode persists across chunks and handles multi-byte UTF-8 characters.
    process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[1;1H\x1b[4h");
    assert!(state.insert_mode);
    process_vt100_bytes_with_state(&mut parser, &mut state, "¡".as_bytes());
    process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4l");
    assert!(!state.insert_mode);
    assert_eq!(
        parser.screen().contents().lines().next(),
        Some("¡hola gran mundo")
    );

    // RIS (\x1bc) resets insert mode.
    process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4h\x1bc");
    assert!(!state.insert_mode);
}

#[test]
fn sync_output_buffer_holds_split_csi_sequences_for_normalization() {
    let mut sync = SyncOutputBuffer::new();
    let mut parser = new_vt100_parser(4, 20, 0);

    // Split "\x1b[s" and "\x1b[u" across read chunks.
    for chunk in [
        b"abc\x1b[".as_slice(),
        b"s\r\nstream\x1b[".as_slice(),
        b"ud".as_slice(),
    ] {
        sync.push(chunk, |c| {
            let norm = normalize_vt100_sequences(c);
            parser.process(&norm);
        });
    }
    assert_eq!(parser.screen().contents().lines().next(), Some("abcd"));
    assert_eq!(parser.screen().cursor_position(), (0, 4));
}

#[test]
fn panel_selection_clamps_to_panel_and_extracts_only_panel_text() {
    use ratatui::style::{Modifier, Style};

    let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 4));
    buf.set_string(0, 0, "LEFT_0   |AGENT_0   ", Style::default());
    buf.set_string(0, 1, "LEFT_1   |AGENT_1   ", Style::default());
    buf.set_string(0, 2, "LEFT_2   |AGENT_2   ", Style::default());
    buf.set_string(0, 3, "LEFT_3   |AGENT_3   ", Style::default());

    let agent_rect = Rect::new(10, 0, 10, 4);
    // Drag starts inside agent_rect at (12, 0) and goes outside to the left (2, 2).
    let clamped_end = clamp_pos_to_rect(2, 2, agent_rect.into());
    assert_eq!(clamped_end, (10, 2));

    let sel = PanelSelection::screen_only(agent_rect, (12, 0), clamped_end);
    assert_eq!(
        extract_panel_selection_text(&buf, &sel, (0, 0)),
        "ENT_0\nAGENT_1\nA"
    );

    highlight_panel_selection(&mut buf, &sel, (0, 0));
    // Neighboring left panel must never be highlighted.
    assert!(!buf[(2, 1)].modifier.contains(Modifier::REVERSED));
    // Inside agent panel selection is highlighted.
    assert!(buf[(12, 0)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(15, 1)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(10, 2)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(11, 2)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn panel_selection_single_click_produces_empty_text() {
    let buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 10, 2));
    let sel = PanelSelection::screen_only(Rect::new(0, 0, 10, 2), (3, 1), (3, 1));
    assert_eq!(extract_panel_selection_text(&buf, &sel, (0, 0)), "");
    assert_eq!(clamp_pos_to_rect(5, 5, Rect::default().into()), (0, 0));
}

#[test]
fn double_click_tracker_detects_same_cell_within_timeout_only() {
    use std::time::{Duration, Instant};

    let t0 = Instant::now();
    let mut tracker: Option<ClickTracker> = None;

    // First click is never a double click.
    assert!(!register_left_click(&mut tracker, 5, 2, t0));
    // Second click on same cell within timeout triggers double click and resets tracker.
    assert!(register_left_click(
        &mut tracker,
        5,
        2,
        t0 + Duration::from_millis(200)
    ));
    // Third immediate click starts a new sequence rather than re-triggering.
    assert!(!register_left_click(
        &mut tracker,
        5,
        2,
        t0 + Duration::from_millis(250)
    ));
    // Clicking a different cell does not trigger double click.
    assert!(!register_left_click(
        &mut tracker,
        6,
        2,
        t0 + Duration::from_millis(300)
    ));
    // Exceeding timeout does not trigger double click.
    assert!(!register_left_click(
        &mut tracker,
        6,
        2,
        t0 + Duration::from_millis(300) + DOUBLE_CLICK_TIMEOUT + Duration::from_millis(1)
    ));
}

#[test]
fn double_click_word_selection_in_panel_and_editor_respects_bounds_and_auto_copy() {
    use ratatui::style::{Modifier, Style};

    let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 24, 2));
    buf.set_string(0, 0, "LEFT|let x = foo_bar::z", Style::default());
    let panel_rect = Rect::new(5, 0, 19, 2);

    // Word inside panel ("foo_bar")
    let (s, e) = word_col_bounds_in_buffer(&buf, panel_rect, 15, 0).unwrap();
    let sel = PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, s, e, 0, (0, 0));
    assert_eq!(extract_panel_selection_text(&buf, &sel, (0, 0)), "foo_bar");

    // Single-character word ("x") is highlighted and extracted
    let (sx, ex) = word_col_bounds_in_buffer(&buf, panel_rect, 9, 0).unwrap();
    assert_eq!((sx, ex), (9, 9));
    let sel_x = PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, sx, ex, 0, (0, 0));
    assert_eq!(extract_panel_selection_text(&buf, &sel_x, (0, 0)), "x");
    highlight_panel_selection(&mut buf, &sel_x, (0, 0));
    assert!(buf[(9, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(8, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(10, 0)].modifier.contains(Modifier::REVERSED));

    // Punctuation run ("::")
    let (sp, ep) = word_col_bounds_in_buffer(&buf, panel_rect, 20, 0).unwrap();
    let sel_p = PanelSelection::word(panel_rect, SelectionTarget::ScreenOnly, sp, ep, 0, (0, 0));
    assert_eq!(extract_panel_selection_text(&buf, &sel_p, (0, 0)), "::");

    // Whitespace returns None
    assert_eq!(word_col_bounds_in_buffer(&buf, panel_rect, 8, 0), None);

    // Word selection stops at panel boundary ("let" does not include "|")
    let (sl, el) = word_col_bounds_in_buffer(&buf, panel_rect, 5, 0).unwrap();
    assert_eq!((sl, el), (5, 7));

    // Respects auto_copy_selection = false (keeps 1-char word selection visible)
    let mut app = test_app();
    app.settings.auto_copy_selection = false;
    app.panel_selection = Some(sel_x);
    let mut selected = Some("x".to_string());
    app.finish_panel_selection(&mut selected);
    assert!(app.panel_selection.is_some());
    assert_eq!(selected.as_deref(), Some("x"));

    // Editor byte bounds: ASCII, single-char, UTF-8, punctuation, whitespace/newline
    let text = "let x = señal::ok\n";
    assert_eq!(word_byte_bounds_at_offset(text, 1), Some((0, 3))); // "let"
    assert_eq!(word_byte_bounds_at_offset(text, 4), Some((4, 5))); // "x"
    let senal_pos = text.find("señal").unwrap();
    assert_eq!(
        word_byte_bounds_at_offset(text, senal_pos + 2).map(|(a, b)| &text[a..b]),
        Some("señal")
    );
    let colons_pos = text.find("::").unwrap();
    assert_eq!(
        word_byte_bounds_at_offset(text, colons_pos).map(|(a, b)| &text[a..b]),
        Some("::")
    );
    assert_eq!(word_byte_bounds_at_offset(text, 3), None); // space
    assert_eq!(word_byte_bounds_at_offset(text, text.len() - 1), None); // newline

    // Status message uses char count for single-line selections and line count for multi-line.
    assert_eq!(format_copied_selection_status("x"), "Copied 1 char");
    assert_eq!(format_copied_selection_status("foo_bar"), "Copied 7 chars");
    assert_eq!(format_copied_selection_status("a\nb\nc"), "Copied 3 lines");

    // Highlighting toggles REVERSED so it remains visible even on already-reversed rows
    // (such as focused Files / History / Agent Queue items).
    let mut rev_buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 10, 1));
    rev_buf.set_string(
        0,
        0,
        "hello rust",
        Style::default().add_modifier(Modifier::REVERSED),
    );
    let rev_sel = PanelSelection::word(
        Rect::new(0, 0, 10, 1),
        SelectionTarget::ScreenOnly,
        6,
        9,
        0,
        (0, 0),
    );
    highlight_panel_selection(&mut rev_buf, &rev_sel, (0, 0));
    assert!(rev_buf[(0, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!rev_buf[(6, 0)].modifier.contains(Modifier::REVERSED));
    assert!(!rev_buf[(9, 0)].modifier.contains(Modifier::REVERSED));

    // Copy flash persists briefly after copy and expires cleanly.
    let flash_start = std::time::Instant::now();
    app.panel_copy_flash = Some((rev_sel, flash_start));
    assert!(!app.clear_expired_copy_flash(flash_start + std::time::Duration::from_millis(50)));
    assert!(app.panel_copy_flash.is_some());
    assert!(app.clear_expired_copy_flash(
        flash_start + COPY_FLASH_DURATION + std::time::Duration::from_millis(1)
    ));
    assert!(app.panel_copy_flash.is_none());
}

#[test]
fn unfocused_pty_render_uses_underline_without_cursor_glyph() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};

    let mut parser = new_vt100_parser(4, 20, 0);
    parser.process(b"$ ls");
    let backend = TestBackend::new(20, 4);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            render_pty_screen(f, f.area(), parser.screen(), false, true, Color::DarkGray);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    // Cursor is at col 4, row 0 (right after "$ ls"): it must stay a space
    // with a muted underline rather than writing a block cursor glyph like '█'.
    assert_eq!(buf[(4, 0)].symbol(), " ");
    assert_eq!(buf[(4, 0)].fg, Color::DarkGray);
    assert!(buf[(4, 0)].modifier.contains(Modifier::UNDERLINED));

    let sel = PanelSelection::screen_only(Rect::new(0, 0, 20, 4), (0, 0), (10, 0));
    assert_eq!(extract_panel_selection_text(buf, &sel, (0, 0)), "$ ls");
}

#[test]
fn auto_copy_selection_setting_toggles_persists_and_controls_mouse_up_copy() {
    let dir = std::env::temp_dir().join(format!("micro-ide-autocopy-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings_path = dir.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    assert!(app.settings.auto_copy_selection);

    app.execute_palette_action(PaletteAction::ToggleAutoCopySelection);
    assert!(!app.settings.auto_copy_selection);
    assert_eq!(app.status_msg, "Auto-copy selection: OFF");
    let persisted = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(!persisted.auto_copy_selection);

    // When auto_copy_selection is OFF, releasing a drag selection keeps it visible
    // so the user can copy it manually with Option+C / Alt+C.
    app.panel_selection = Some(PanelSelection::screen_only(
        Rect::new(0, 0, 20, 4),
        (0, 0),
        (5, 0),
    ));
    let mut selected = Some("hello".to_string());
    app.finish_panel_selection(&mut selected);
    assert!(app.panel_selection.is_some());
    assert_eq!(selected.as_deref(), Some("hello"));
    assert_eq!(app.status_msg, "Auto-copy selection: OFF");

    // Manual copy clears the kept selection and consumes the selected text.
    assert!(app.copy_active_panel_selection(&mut selected));
    assert!(app.panel_selection.is_none());
    assert!(selected.is_none());

    // A single click (anchor == cursor) still clears the selection even when OFF.
    app.panel_selection = Some(PanelSelection::screen_only(
        Rect::new(0, 0, 20, 4),
        (2, 1),
        (2, 1),
    ));
    let mut empty_selected = Some(String::new());
    app.finish_panel_selection(&mut empty_selected);
    assert!(app.panel_selection.is_none());
    assert!(empty_selected.is_none());

    app.execute_palette_action(PaletteAction::ToggleAutoCopySelection);
    assert!(app.settings.auto_copy_selection);
    assert_eq!(app.status_msg, "Auto-copy selection: ON");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn panel_selection_scrolls_highlight_and_extracts_offscreen_editor_and_diff() {
    use ratatui::style::Modifier;

    let rect = Rect::new(0, 0, 20, 3);
    let mut sel = PanelSelection::start(rect, SelectionTarget::Editor, 2, 1, (0, 0));
    // Scroll down to row 4 and extend selection to (4, 2) -> content (4, 6).
    sel.cursor = (4, 6);

    // At scroll_y = 4, visible rows are content 4..7.
    // Content row 1 is above viewport; rows 4, 5 are full width; row 6 is 0..=4.
    let mut buf = ratatui::buffer::Buffer::empty(rect);
    highlight_panel_selection(&mut buf, &sel, (0, 4));
    assert!(buf[(0, 0)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(19, 0)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(0, 1)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(19, 1)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(0, 2)].modifier.contains(Modifier::REVERSED));
    assert!(buf[(4, 2)].modifier.contains(Modifier::REVERSED));
    assert!(!buf[(5, 2)].modifier.contains(Modifier::REVERSED));

    let editor_buf = "line0\nline1_abc\nline2\nline3\nline4\nline5\nline6_xyz\nline7";
    assert_eq!(
        extract_editor_selection_text(editor_buf, 4, &sel),
        "ne1_abc\nline2\nline3\nline4\nline5\nline6"
    );

    let diff_lines: Vec<StyledLine> = (0..8)
        .map(|i| StyledLine::raw(format!("diff_line_{i}")))
        .collect();
    let diff_sel = PanelSelection {
        panel_rect: rect.into(),
        target: SelectionTarget::Diff,
        anchor: (5, 1),
        cursor: (8, 5),
        is_dragging: false,
        include_single_cell: false,
    };
    assert_eq!(
        extract_diff_selection_text(&diff_lines, false, &diff_sel),
        "line_1\ndiff_line_2\ndiff_line_3\ndiff_line_4\ndiff_line"
    );
}

#[test]
fn panel_selection_extracts_across_pty_scrollback_and_restores_scrollback() {
    use std::sync::{Arc, Mutex};

    let mut parser = new_vt100_parser(3, 20, 50);
    for i in 0..8 {
        parser.process(format!("row_{i}\r\n").as_bytes());
    }
    // Scroll back 3 lines; visible screen is rows 3..6, while row_0..row_2 are in scrollback.
    parser.screen_mut().set_scrollback(3);
    let parser = Arc::new(Mutex::new(parser));

    // Select from scrollback (virtual row -4) to live area (virtual row 0).
    let sel = PanelSelection {
        panel_rect: Rect::new(0, 0, 20, 3).into(),
        target: SelectionTarget::LocalPty,
        anchor: (0, -4),
        cursor: (4, 0),
        is_dragging: false,
        include_single_cell: false,
    };
    let extracted = extract_pty_selection_text(&parser, &sel);
    assert_eq!(extracted, "row_2\nrow_3\nrow_4\nrow_5\nrow_6");
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
}

#[test]
fn preview_modals_support_panel_selection_and_wrapped_commit_offset() {
    let mut app = test_app();
    assert!(app.supports_panel_selection());

    app.branch_diff_modal = Some(BranchDiffModalState {
        source: DiffPreviewSource::BranchVsTarget,
        current_branch: "feat".to_string(),
        target_branch: "main".to_string(),
        files: vec![BranchDiffFileEntry {
            path: "src/lib.rs".to_string(),
            badge: 'M',
            insertions: 2,
            deletions: 0,
            diff_lines: vec![
                StyledLine::raw("@@ -1,2 +1,4 @@"),
                StyledLine::raw("+let alpha = 1;"),
                StyledLine::raw("+let beta = 2;"),
                StyledLine::raw(" let gamma = 3;"),
            ],
        }],
        selected_file: 0,
        focus: BranchDiffFocus::Diff,
        diff_scroll_y: 1,
        diff_scroll_x: 0,
        diff_wrap: false,
        total_insertions: 2,
        total_deletions: 0,
        diff_viewport_height: 2,
        diff_viewport_width: 30,
        files_list_state: ListSelection::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    });
    assert!(app.supports_panel_selection());

    let branch_sel = PanelSelection {
        panel_rect: Rect::new(0, 0, 30, 2).into(),
        target: SelectionTarget::BranchDiff,
        anchor: (1, 1),
        cursor: (13, 2),
        is_dragging: false,
        include_single_cell: false,
    };
    let entry = app
        .branch_diff_modal
        .as_ref()
        .unwrap()
        .selected_entry()
        .unwrap();
    assert_eq!(
        extract_diff_selection_text(&entry.diff_lines, false, &branch_sel),
        "let alpha = 1;\n+let beta = 2;"
    );

    app.branch_diff_modal.as_mut().unwrap().mode = BranchDiffModalMode::SelectTarget {
        query: String::new(),
        branches: vec!["main".to_string()],
        selected: 0,
    };
    assert!(!app.supports_panel_selection());

    app.branch_diff_modal = None;
    app.commit_detail_modal = Some(CommitDetailModalState {
        hash: "abcdef1234567890".to_string(),
        author: "Dev".to_string(),
        date: "2026-01-01".to_string(),
        branch: "main".to_string(),
        message: "feat: title\n\nDetailed body line".to_string(),
        wrap: false,
        scroll_y: 0,
        scroll_x: 0,
        max_scroll_y: 1,
        max_scroll_x: 0,
    });
    assert!(app.supports_panel_selection());

    app.palette_open = true;
    assert!(!app.supports_panel_selection());
    app.palette_open = false;

    let area = Rect::new(10, 5, 5, 3);
    let msg = "abcde12345ñxy";
    assert_eq!(
        wrapped_single_line_byte_offset(msg, area.into(), 0, 10, 5),
        0
    );
    assert_eq!(
        wrapped_single_line_byte_offset(msg, area.into(), 0, 12, 6),
        7
    );
    assert_eq!(
        wrapped_single_line_byte_offset(msg, area.into(), 0, 11, 7),
        "abcde12345ñ".len()
    );
    assert_eq!(
        wrapped_single_line_byte_offset(msg, area.into(), 0, 14, 7),
        msg.len()
    );
}

#[test]
fn mouse_capture_setting_parses_toggles_and_persists() {
    let defaults = Settings::default();
    assert!(defaults.mouse_capture);
    assert!(
        Settings::from_json_str(Settings::default_json())
            .unwrap()
            .mouse_capture
    );

    let disabled = Settings::from_json_str(r#"{ "mouse_capture": false }"#).unwrap();
    assert!(!disabled.mouse_capture);
    assert!(Settings::from_json_str(r#"{ "mouse_capture": "yes" }"#).is_err());

    let dir = std::env::temp_dir().join(format!(
        "micro-ide-mouse-capture-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings_path = dir.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    assert!(app.mouse_enabled);
    assert!(app.settings.mouse_capture);

    app.execute_palette_action(PaletteAction::ToggleMouse);
    assert!(!app.mouse_enabled);
    assert!(!app.settings.mouse_capture);
    let persisted = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(!persisted.mouse_capture);

    app.execute_palette_action(PaletteAction::ToggleMouse);
    assert!(app.mouse_enabled);
    assert!(app.settings.mouse_capture);
    let persisted = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(persisted.mouse_capture);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diff_wrap_setting_parses_toggles_and_persists() {
    let defaults = Settings::default();
    assert!(!defaults.diff_wrap);
    assert!(
        !Settings::from_json_str(Settings::default_json())
            .unwrap()
            .diff_wrap
    );

    let enabled = Settings::from_json_str(r#"{ "diff_wrap": true }"#).unwrap();
    assert!(enabled.diff_wrap);
    assert!(Settings::from_json_str(r#"{ "diff_wrap": "yes" }"#).is_err());

    let dir = std::env::temp_dir().join(format!("micro-ide-diff-wrap-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let settings_path = dir.join("settings.json");
    std::fs::write(&settings_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    assert!(!app.diff_wrap);
    assert!(!app.settings.diff_wrap);

    app.execute_palette_action(PaletteAction::ToggleDiffWrap);
    assert!(app.diff_wrap);
    assert!(app.settings.diff_wrap);
    let persisted = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(persisted.diff_wrap);

    app.execute_palette_action(PaletteAction::ToggleDiffWrap);
    assert!(!app.diff_wrap);
    assert!(!app.settings.diff_wrap);
    let persisted = Settings::load_from_file(&settings_path).unwrap().0;
    assert!(!persisted.diff_wrap);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_passthrough_toggles_focuses_agent_and_resets_when_panel_hidden() {
    let mut app = test_app();
    app.agent_panel_open = false;
    app.focus = Focus::Files;
    assert!(!app.agent_passthrough);

    // Toggling ON opens the Agent panel if hidden and focuses Focus::Agent.
    app.execute_palette_action(PaletteAction::ToggleAgentPassthrough);
    assert!(app.agent_passthrough);
    assert!(app.agent_panel_open);
    assert_eq!(app.focus, Focus::Agent);
    assert!(app.status_msg.contains("Agent passthrough: ON"));

    // Toggling OFF restores IDE shortcuts.
    app.execute_palette_action(PaletteAction::ToggleAgentPassthrough);
    assert!(!app.agent_passthrough);
    assert!(app.status_msg.contains("Agent passthrough: OFF"));

    // Hiding the Agent panel while passthrough is ON disables passthrough.
    app.toggle_agent_passthrough();
    assert!(app.agent_passthrough);
    app.toggle_agent_panel();
    assert!(!app.agent_panel_open);
    assert!(!app.agent_passthrough);
}

#[test]
fn agent_passthrough_shortcut_parses_and_status_bar_reflects_mode() {
    let defaults = ShortcutsConfig::from_json_val(ShortcutsConfig::default_json()).unwrap();
    assert_eq!(
        defaults.toggle_agent_passthrough.primary_display(),
        format!("{}+A", ALT_MOD_LABEL)
    );
    assert!(
        defaults
            .toggle_agent_passthrough
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT))
    );

    let custom = ShortcutsConfig::from_json_val(r#"{"toggle_agent_passthrough": "F11"}"#).unwrap();
    assert_eq!(custom.toggle_agent_passthrough.primary_display(), "F11");

    let theme = Theme::default();
    let line_text = |focus: Focus, pass: bool, running: bool, editing: bool| -> String {
        format_status_bar_right(
            &defaults, &theme, focus, pass, running, editing, false, false,
        )
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect()
    };

    let normal_text = line_text(Focus::Files, false, false, false);
    assert!(normal_text.contains("Enter Edit"));
    assert!(normal_text.contains("r Revert"));
    assert!(normal_text.contains(&format!("{} Revert All", REVERT_ALL_SHORTCUT)));
    assert!(normal_text.contains("Palette"));
    assert!(!normal_text.contains("Zoom"));
    assert!(!normal_text.contains("F12"));
    assert!(!normal_text.contains("Quit"));
    assert!(!normal_text.contains("PASSTHROUGH ON"));

    let agent_idle = line_text(Focus::Agent, false, false, false);
    assert!(agent_idle.contains("Enter Launch"));
    assert!(agent_idle.contains("n New"));
    assert!(agent_idle.contains("r Resume"));
    assert!(agent_idle.contains("Queue"));
    assert!(agent_idle.contains("Palette"));

    let agent_running = line_text(Focus::Agent, false, true, false);
    assert!(agent_running.contains(&format!("{}+A Passthrough", ALT_MOD_LABEL)));
    assert!(agent_running.contains("Palette"));

    let queue_list = line_text(Focus::AgentQueue, false, false, false);
    assert!(queue_list.contains("a Add"));
    assert!(queue_list.contains("d Del"));
    assert!(queue_list.contains("Palette"));

    let queue_edit = line_text(Focus::AgentQueue, false, false, true);
    assert!(queue_edit.contains("Enter Save"));
    assert!(queue_edit.contains("Esc Cancel"));

    let pass_text = line_text(Focus::Agent, true, true, false);
    assert!(pass_text.contains("PASSTHROUGH ON"));
    assert!(pass_text.contains(&format!("{}+A Exit", ALT_MOD_LABEL)));

    // When passthrough is enabled but another panel has focus, IDE shortcuts & status bar remain active.
    let unfocused_pass = line_text(Focus::Files, true, true, false);
    assert!(!unfocused_pass.contains("PASSTHROUGH ON"));
    assert!(unfocused_pass.contains("Palette"));

    let mut app = test_app();
    app.agent_passthrough = true;
    app.focus = Focus::Agent;
    assert!(app.is_agent_passthrough_active());
    app.set_focus(Focus::Files);
    assert!(!app.is_agent_passthrough_active());
    assert!(app.agent_passthrough);

    // Shortcut is contextual to Focus::Agent (regardless of whether an agent is running).
    let alt_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT);
    app.agent_active_launcher = None;
    for focus in [
        Focus::Files,
        Focus::History,
        Focus::Diff,
        Focus::Term,
        Focus::RemoteTerm,
        Focus::AgentQueue,
    ] {
        app.focus = focus;
        assert!(!app.matches_agent_passthrough_shortcut_ct(&alt_a));
        assert_eq!(
            app.contextual_palette_shortcut(PaletteAction::ToggleAgentPassthrough, ""),
            ""
        );
    }
    app.focus = Focus::Agent;
    assert!(app.matches_agent_passthrough_shortcut_ct(&alt_a));
    assert!(
        !app.contextual_palette_shortcut(PaletteAction::ToggleAgentPassthrough, "")
            .is_empty()
    );
}

#[test]
fn pty_scrollback_and_mouse_scroll_modes() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let shared = SharedBuf::default();
    let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(Box::new(shared.clone())));
    let parser = Arc::new(Mutex::new(new_vt100_parser(4, 20, 100)));
    {
        let mut p = parser.lock().unwrap();
        for i in 1..=10 {
            p.process(format!("line {i}\r\n").as_bytes());
        }
    }

    let area = Rect::new(10, 5, 20, 4);
    // 1. Normal screen: scrolling up adjusts vt100 scrollback and hides cursor.
    scroll_pty_mouse(&parser, &writer, true, 3, (area).into(), 12, 6);
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
    {
        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let p = parser.lock().unwrap();
        terminal
            .draw(|f| {
                render_pty_screen(
                    f,
                    f.area(),
                    p.screen(),
                    false,
                    true,
                    ratatui::style::Color::DarkGray,
                );
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        // When scrolled back, live cursor must not be drawn.
        assert_ne!(buf[(0, 3)].bg, ratatui::style::Color::DarkGray);
    }

    scroll_pty_mouse(&parser, &writer, false, 2, (area).into(), 12, 6);
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 1);
    scroll_pty_mouse(&parser, &writer, false, 5, (area).into(), 12, 6);
    assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);

    // 2. Alternate screen without mouse protocol sends Up/Down arrow keys.
    parser.lock().unwrap().process(b"\x1b[?1049h");
    scroll_pty_mouse(&parser, &writer, true, 2, (area).into(), 12, 6);
    assert_eq!(shared.0.lock().unwrap().as_slice(), b"\x1b[A\x1b[A");
    shared.0.lock().unwrap().clear();

    // 3. Mouse protocol enabled (SGR): forwards SGR wheel sequence with relative coords.
    parser.lock().unwrap().process(b"\x1b[?1000h\x1b[?1006h");
    scroll_pty_mouse(&parser, &writer, false, 3, (area).into(), 12, 6);
    assert_eq!(shared.0.lock().unwrap().as_slice(), b"\x1b[<65;3;2M");
}

#[test]
fn agent_resume_last_conversation_setting_and_command_resolution() {
    let defaults = Settings::default();
    assert_eq!(defaults.agent_launchers.len(), 5);
    assert!(
        defaults
            .agent_launchers
            .iter()
            .all(|l| l.active && l.auto_resume)
    );
    let parsed_defaults = Settings::from_json_str(Settings::default_json()).unwrap();
    assert_eq!(parsed_defaults.agent_launchers, defaults.agent_launchers);

    assert_eq!(
        resolve_agent_launch_command("claude", true),
        "claude --continue"
    );
    assert_eq!(
        resolve_agent_launch_command("/usr/local/bin/agy --model pro", true),
        "/usr/local/bin/agy --model pro --continue"
    );
    assert_eq!(
        resolve_agent_launch_command("opencode", true),
        "opencode --continue"
    );
    assert_eq!(
        resolve_agent_launch_command("opencode -s abc", true),
        "opencode -s abc"
    );
    assert_eq!(resolve_agent_launch_command("pi", true), "pi --continue");
    assert_eq!(
        resolve_agent_launch_command("pi --no-session", true),
        "pi --no-session"
    );
    assert_eq!(
        resolve_agent_launch_command("claude --resume abc", true),
        "claude --resume abc"
    );
    assert_eq!(
        resolve_agent_launch_command("codex", true),
        "codex resume --last"
    );
    assert_eq!(
        resolve_agent_launch_command("codex resume --all", true),
        "codex resume --all"
    );
    assert_eq!(
        resolve_agent_launch_command("my-custom-agent", true),
        "my-custom-agent"
    );
    assert_eq!(resolve_agent_launch_command("claude", false), "claude");
    assert_eq!(resolve_agent_launch_command("codex", false), "codex");
    assert_eq!(resolve_agent_launch_command("opencode", false), "opencode");
    assert_eq!(resolve_agent_launch_command("pi", false), "pi");

    let mut app = App::new();
    app.request_launch_agent(0);
    assert_eq!(app.agent_pending_launch, Some((0, None)));
    app.request_launch_agent_with_resume(0, Some(false));
    assert_eq!(app.agent_pending_launch, Some((0, Some(false))));
    app.request_launch_agent_with_resume(0, Some(true));
    assert_eq!(app.agent_pending_launch, Some((0, Some(true))));

    // Inactive launchers cannot be launched.
    app.settings.agent_launchers[0].active = false;
    app.agent_pending_launch = None;
    app.request_launch_agent(0);
    assert_eq!(app.agent_pending_launch, None);
}

#[test]
fn migrate_settings_json_removes_deprecated_and_adds_launcher_fields() {
    let legacy = r#"{
  "tab_size": 4,
  "agent_resume_last_conversation": false,
  "agent_launchers": [
{ "name": "Claude", "command": "claude" },
{ "name": "Codex", "command": "codex", "auto_resume": true }
  ]
}"#;
    let migrated = migrate_settings_json(legacy, Settings::default_json(), true).unwrap();
    let parsed = Settings::from_json_str(&migrated).unwrap();
    assert_eq!(parsed.tab_size, 4);
    assert_eq!(
        parsed.agent_launchers,
        vec![
            AgentLauncher {
                name: "Claude".into(),
                command: "claude".into(),
                active: true,
                auto_resume: false,
                width_percent: None,
            },
            AgentLauncher {
                name: "Codex".into(),
                command: "codex".into(),
                active: true,
                auto_resume: true,
                width_percent: None,
            },
        ]
    );
    assert!(!migrated.contains("agent_resume_last_conversation"));
    assert!(migrate_settings_json(&migrated, Settings::default_json(), true).is_none());
}

#[test]
fn agent_launcher_availability_checks_paths_and_commands() {
    assert_eq!(
        extract_agent_executable("FOO=1 BAR=baz \"/tmp/my agent\" --flag").as_deref(),
        Some("/tmp/my agent")
    );
    assert_eq!(
        extract_agent_executable("claude --model sonnet").as_deref(),
        Some("claude")
    );
    assert_eq!(extract_agent_executable("   "), None);

    let dir = std::env::temp_dir().join(format!("micro-ide-agent-avail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let exec_path = dir.join("fake agent");
    std::fs::write(&exec_path, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&exec_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&exec_path, perms).unwrap();
    }

    let non_exec_path = dir.join("not-exec");
    std::fs::write(&non_exec_path, "text").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&non_exec_path).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&non_exec_path, perms).unwrap();
    }

    let missing_path = dir.join("does-not-exist");
    let launchers = vec![
        AgentLauncher {
            name: "ExecPath".into(),
            command: format!("\"{}\" --flag", exec_path.display()),
            active: true,
            auto_resume: true,
            width_percent: None,
        },
        AgentLauncher {
            name: "MissingPath".into(),
            command: missing_path.display().to_string(),
            active: true,
            auto_resume: true,
            width_percent: None,
        },
        AgentLauncher {
            name: "MissingCmd".into(),
            command: "definitely_nonexistent_agent_binary_xyz_123".into(),
            active: true,
            auto_resume: true,
            width_percent: None,
        },
        AgentLauncher {
            name: "NonExec".into(),
            command: non_exec_path.display().to_string(),
            active: true,
            auto_resume: true,
            width_percent: None,
        },
    ];

    let avail = check_agent_launchers_available(&launchers);
    assert!(avail[0]);
    assert!(!avail[1]);
    assert!(!avail[2]);
    #[cfg(unix)]
    assert!(!avail[3]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_panel_width_override_uses_launcher_width_when_active() {
    let mut app = test_app();
    app.settings.agent_panel_width_percent = 32;
    app.settings.agent_launchers[0].width_percent = None;
    app.settings.agent_launchers[1].width_percent = Some(55);

    // No active agent -> default width
    assert_eq!(app.effective_agent_panel_width_percent(), 32);

    // Active launcher without override -> default width
    app.agent_active_launcher = Some(0);
    assert_eq!(app.effective_agent_panel_width_percent(), 32);

    // Active launcher with override -> overridden width
    app.agent_active_launcher = Some(1);
    assert_eq!(app.effective_agent_panel_width_percent(), 55);

    // Stopped agent -> back to default width
    app.agent_active_launcher = None;
    assert_eq!(app.effective_agent_panel_width_percent(), 32);

    // Body width helper reflects override width
    let w_default = compute_agent_panel_body_width(200, 32, AgentPanelPosition::Right);
    let w_override = compute_agent_panel_body_width(200, 55, AgentPanelPosition::Right);
    assert!(w_override > w_default);
    assert_eq!(w_default, 61);
    assert_eq!(w_override, 107);
}

#[test]
fn agent_launcher_two_line_layout_and_truncation() {
    let theme = Settings::default().theme;
    let launcher = AgentLauncher {
        name: "Claude Code".into(),
        command: "claude --dangerously-skip-permissions".into(),
        active: true,
        auto_resume: false,
        width_percent: None,
    };

    let line_text = |line: &ratatui::text::Line<'_>| -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    };

    // Full width: title + tags on line 1, indented command without parentheses on line 2
    let full_unselected = build_agent_launcher_lines(0, &launcher, false, false, 80, &theme);
    assert_eq!(full_unselected.len(), 2);
    assert_eq!(
        line_text(&full_unselected[0]),
        "[1] Claude Code  [no-resume]  [not found]"
    );
    assert_eq!(
        line_text(&full_unselected[1]),
        "    claude --dangerously-skip-permissions"
    );

    let full_selected = build_agent_launcher_lines(0, &launcher, false, true, 80, &theme);
    assert_eq!(line_text(&full_selected[0]), line_text(&full_unselected[0]));
    assert_eq!(line_text(&full_selected[1]), line_text(&full_unselected[1]));

    // Narrow width: both lines truncated at the end with ellipsis, matching between selected and unselected
    let narrow_unselected = build_agent_launcher_lines(0, &launcher, false, false, 20, &theme);
    let narrow_selected = build_agent_launcher_lines(0, &launcher, false, true, 20, &theme);
    assert_eq!(line_text(&narrow_unselected[0]), "[1] Claude Code  [n…");
    assert_eq!(line_text(&narrow_unselected[1]), "    claude --danger…");
    assert_eq!(
        line_text(&narrow_selected[0]),
        line_text(&narrow_unselected[0])
    );
    assert_eq!(
        line_text(&narrow_selected[1]),
        line_text(&narrow_unselected[1])
    );
}

#[test]
fn agent_queue_scroll_offset_clamps_after_removing_items() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::widgets::{List, ListItem};

    let items: Vec<ListItem> = (1..=6)
        .map(|i| ListItem::new(format!("{i}. item")))
        .collect();
    assert_eq!(max_list_offset(&items, 4), 2);
    assert_eq!(max_list_offset(&items[..3], 4), 0);

    let multi_line = vec![
        ListItem::new("1. a"),
        ListItem::new("2. b"),
        ListItem::new("3. c\nd\ne"),
    ];
    assert_eq!(max_list_offset(&multi_line, 4), 1);

    // Simulate a 4-row queue scrolled to offset=3, then removing the bottom item so 5 remain.
    let mut state = ratatui::widgets::ListState::default();
    *state.offset_mut() = 3;
    state.select(Some(4));
    let remaining: Vec<ListItem> = (1..=5)
        .map(|i| ListItem::new(format!("{i}. item")))
        .collect();
    let max_offset = max_list_offset(&remaining, 4);
    assert_eq!(max_offset, 1);
    *state.offset_mut() = state.offset().min(max_offset);

    let backend = TestBackend::new(20, 4);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| {
            f.render_stateful_widget(List::new(remaining), f.area(), &mut state);
        })
        .unwrap();

    assert_eq!(state.offset(), 1);
    let buf = terminal.backend().buffer();
    let row3: String = (0..20).map(|x| buf[(x, 3)].symbol()).collect();
    assert!(
        row3.starts_with("5. item"),
        "expected no blank bottom row, got: {row3:?}"
    );
}

#[test]
fn remote_local_terminal_palette_prioritizes_back_to_remote_list() {
    let mut app = test_app();
    app.focus = Focus::RemoteTerm;
    app.remote_term_state = RemoteTermState::Selecting;

    let selecting_entries = app.context_palette_entries();
    assert_eq!(selecting_entries[0].action, PaletteAction::ReloadSshHosts);
    assert_eq!(selecting_entries[0].shortcut, "r");
    assert_eq!(
        selecting_entries[1].action,
        PaletteAction::ToggleTermMaximize
    );

    app.remote_term_state = RemoteTermState::Connected {
        host: "prod".into(),
    };
    let connected_entries = app.context_palette_entries();
    assert_eq!(
        connected_entries[0].action,
        PaletteAction::ToggleTermMaximize
    );
    assert_eq!(
        connected_entries[1].action,
        PaletteAction::DisconnectRemoteTerm
    );

    app.remote_term_state = RemoteTermState::Local;
    let local_entries = app.context_palette_entries();
    assert_eq!(local_entries[0].action, PaletteAction::BackToRemoteList);
    assert_eq!(local_entries[0].label, "Terminal: Back to Remote List");

    app.execute_palette_action(PaletteAction::BackToRemoteList);
    assert!(app.remote_pending_disconnect);
}

#[test]
fn agent_queue_expands_only_selected_item_and_maps_rows() {
    let theme = Theme::default();
    let queue = vec![
        "alpha beta gamma delta epsilon".to_string(),
        "second long message that should stay truncated".to_string(),
        "third item".to_string(),
    ];
    // list_width=18 => content_width=16, prefix="[1] " (4 chars) => body_width=12
    let items = build_agent_queue_list_items(
        &queue,
        &AgentQueueListParams {
            sel: 0,
            is_adding: false,
            editing_idx: None,
            edit_input: "",
            edit_cursor: 0,
            edit_selection: None,
            list_width: 18,
            list_height: 5,
            q_active: true,
            theme: &theme,
        },
    );
    assert!(items[0].height() >= 2);
    assert_eq!(items[1].height(), 1);
    assert_eq!(items[2].height(), 1);

    let heights: Vec<u16> = items.iter().map(|it| it.height() as u16).collect();
    // Item 0 occupies rows 0..heights[0], item 1 is at heights[0], item 2 is at heights[0]+1.
    assert_eq!(queue_item_index_at_row(0, &heights, 0), Some(0));
    assert_eq!(
        queue_item_index_at_row(0, &heights, heights[0] - 1),
        Some(0)
    );
    assert_eq!(queue_item_index_at_row(0, &heights, heights[0]), Some(1));
    assert_eq!(
        queue_item_index_at_row(0, &heights, heights[0] + 1),
        Some(2)
    );
    assert_eq!(queue_item_index_at_row(0, &heights, heights[0] + 2), None);

    // max_list_offset accounts for the expanded selected item's height.
    let items_sel_last = build_agent_queue_list_items(
        &queue,
        &AgentQueueListParams {
            sel: 2,
            is_adding: false,
            editing_idx: None,
            edit_input: "",
            edit_cursor: 0,
            edit_selection: None,
            list_width: 18,
            list_height: 5,
            q_active: true,
            theme: &theme,
        },
    );
    assert_eq!(items_sel_last[0].height(), 1);
    assert_eq!(items_sel_last[2].height(), 1);
    assert_eq!(max_list_offset(&items, 3), 1);

    // A selected item longer than list_height is capped to list_height so Ratatui List never drops it.
    let long_queue = vec![
        "short".to_string(),
        "one two three four five six seven eight nine ten eleven twelve".to_string(),
    ];
    let capped_items = build_agent_queue_list_items(
        &long_queue,
        &AgentQueueListParams {
            sel: 1,
            is_adding: false,
            editing_idx: None,
            edit_input: "",
            edit_cursor: 0,
            edit_selection: None,
            list_width: 18,
            list_height: 2,
            q_active: true,
            theme: &theme,
        },
    );
    assert_eq!(capped_items[1].height(), 2);
    let backend = ratatui::backend::TestBackend::new(18, 2);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let mut state = ratatui::widgets::ListState::default();
    state.select(Some(1));
    terminal
        .draw(|f| {
            f.render_stateful_widget(
                ratatui::widgets::List::new(capped_items).highlight_symbol("› "),
                f.area(),
                &mut state,
            );
        })
        .unwrap();
    let row0: String = (0..18)
        .map(|x| terminal.backend().buffer()[(x, 0)].symbol())
        .collect();
    assert!(row0.starts_with("› [2] one"), "got: {row0:?}");

    // desired_agent_queue_height grows when the selected item wraps, and clamps to max_queue_h.
    let single_short = vec!["short".to_string()];
    assert_eq!(
        desired_agent_queue_height(&single_short, 0, None, 18, 20),
        3 // 2 (border+header) + 1 line
    );
    let single_long = vec!["alpha beta gamma delta epsilon zeta".to_string()];
    // width=18 -> body_width=12 -> wraps to 3 lines => 2 + 3 = 5
    assert_eq!(desired_agent_queue_height(&single_long, 0, None, 18, 20), 5);
    // Clamps to agent_inner_height.saturating_sub(4).max(3) when panel is short.
    assert_eq!(desired_agent_queue_height(&single_long, 0, None, 18, 7), 3);

    // Pressing '2' in AgentQueue selects and inserts item #2 into the agent input.
    let mut app = test_app();
    app.focus = Focus::AgentQueue;
    app.agent_active_launcher = Some(0);
    app.agent_queue = vec!["first".to_string(), "second".to_string()];
    app.handle_agent_queue_key_ct(&KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    let pending = app.agent_queue_pending_send.as_ref().unwrap();
    assert_eq!(pending.text, "second");
    assert!(!pending.submit);
    assert_eq!(app.agent_queue, vec!["first".to_string()]);
    assert_eq!(app.focus, Focus::Agent);
}

#[test]
fn branch_diff_preview_in_files_and_history_context_palette() {
    let mut app = test_app();

    app.focus = Focus::Files;
    let files_entries = app.context_palette_entries();
    assert!(
        files_entries
            .iter()
            .take(8)
            .any(|e| e.action == PaletteAction::BranchDiffPreview),
        "BranchDiffPreview should be prioritized in Files context palette"
    );

    app.focus = Focus::History;
    let history_entries = app.context_palette_entries();
    assert!(
        history_entries
            .iter()
            .take(8)
            .any(|e| e.action == PaletteAction::BranchDiffPreview),
        "BranchDiffPreview should be prioritized in History context palette"
    );

    app.focus = Focus::Diff;
    let diff_entries = app.context_palette_entries();
    assert!(
        diff_entries
            .iter()
            .take(8)
            .any(|e| e.action == PaletteAction::BranchDiffPreview),
        "BranchDiffPreview should be prioritized in Diff context palette"
    );

    app.branch_diff_modal = Some(BranchDiffModalState {
        source: DiffPreviewSource::BranchVsTarget,
        current_branch: "feature".to_string(),
        target_branch: "main".to_string(),
        files: Vec::new(),
        selected_file: 0,
        focus: BranchDiffFocus::Files,
        diff_scroll_y: 0,
        diff_scroll_x: 0,
        diff_wrap: false,
        total_insertions: 0,
        total_deletions: 0,
        diff_viewport_height: 0,
        diff_viewport_width: 0,
        files_list_state: ListSelection::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    });
    let modal_entries = app.context_palette_entries();
    assert!(
        modal_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffChangeTarget)
    );
    assert!(
        modal_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffClose)
    );

    if let Some(ref mut modal) = app.branch_diff_modal {
        modal.mode = BranchDiffModalMode::SelectTarget {
            query: "ma".to_string(),
            branches: vec!["main".to_string(), "dev".to_string()],
            selected: 0,
        };
    }
    let target_entries = app.context_palette_entries();
    assert!(
        target_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffTargetConfirm)
    );
    assert_eq!(
        BranchDiffModalState::filtered_target_branches(
            "ma",
            &["main".to_string(), "dev".to_string()]
        ),
        vec![&"main".to_string()]
    );
}

#[test]
fn build_branch_diff_modal_state_groups_commits_and_switches_target() {
    let dir =
        std::env::temp_dir().join(format!("micro-ide-branch-diff-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

    // Commit 1 on main
    std::fs::write(dir.join("base.txt"), "line1\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("base.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();
    repo.branch("main", &c1, true).unwrap();
    repo.set_head("refs/heads/main").unwrap();

    // Create branch 'dev' at c1 + one extra file 'dev.txt'
    repo.branch("dev", &c1, false).unwrap();
    repo.set_head("refs/heads/dev").unwrap();
    std::fs::write(dir.join("dev.txt"), "dev\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("dev.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let c_dev_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "dev commit", &tree, &[&c1])
        .unwrap();
    let c_dev = repo.find_commit(c_dev_oid).unwrap();

    // Create 'feature' from 'dev' with 2 commits
    repo.branch("feature", &c_dev, false).unwrap();
    repo.set_head("refs/heads/feature").unwrap();
    std::fs::write(dir.join("feat.txt"), "hello\nworld\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("feat.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let c_f1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "feat 1", &tree, &[&c_dev])
        .unwrap();
    let c_f1 = repo.find_commit(c_f1_oid).unwrap();

    std::fs::write(dir.join("base.txt"), "line1\nline2\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("base.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    repo.commit(Some("HEAD"), &sig, &sig, "feat 2", &tree, &[&c_f1])
        .unwrap();

    let settings = Settings::default();

    // Compare feature vs main: should include base.txt (M), dev.txt (A), feat.txt (A)
    let vs_main = build_branch_diff_modal_state(&repo, "main", &settings);
    assert!(vs_main.error.is_none());
    assert_eq!(vs_main.current_branch, "feature");
    assert_eq!(vs_main.target_branch, "main");
    assert_eq!(vs_main.files.len(), 3);
    assert!(
        vs_main
            .files
            .iter()
            .any(|f| f.path == "base.txt" && f.badge == 'M')
    );
    assert!(
        vs_main
            .files
            .iter()
            .any(|f| f.path == "dev.txt" && f.badge == 'A')
    );
    assert!(
        vs_main
            .files
            .iter()
            .any(|f| f.path == "feat.txt" && f.badge == 'A')
    );
    assert!(vs_main.total_insertions >= 4);

    // Switch target to dev: should only include base.txt (M) and feat.txt (A)
    // Add a whitespace-only change to verify parity with compute_parent_diff_stats.
    std::fs::write(dir.join("base.txt"), "line1 \nline2\n").unwrap();
    let parent_stats = compute_parent_diff_stats(&repo).unwrap();
    let vs_dev = build_branch_diff_modal_state(&repo, &parent_stats.base_branch, &settings);
    assert!(vs_dev.error.is_none());
    assert_eq!(vs_dev.target_branch, "dev");
    assert_eq!(vs_dev.files.len(), parent_stats.files_changed);
    assert_eq!(vs_dev.total_insertions, parent_stats.stats.insertions);
    assert_eq!(vs_dev.total_deletions, parent_stats.stats.deletions);
    assert!(
        vs_dev
            .files
            .iter()
            .any(|f| f.path == "base.txt" && f.badge == 'M')
    );
    assert!(
        vs_dev
            .files
            .iter()
            .any(|f| f.path == "feat.txt" && f.badge == 'A')
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_branch_diff_modal_skips_modal_and_sets_status_when_no_changes() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro_ide_branch_diff_empty_{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let repo = Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();
    std::fs::write(dir.join("base.txt"), "line1\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("base.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();
    repo.branch("main", &c1, true).unwrap();
    repo.set_head("refs/heads/main").unwrap();

    let mut app = test_app();
    app.open_branch_diff_modal_for_repo(&repo);
    assert!(app.branch_diff_modal.is_none());
    assert_eq!(app.status_msg, "No changes vs main");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn changing_panel_clears_status_msg() {
    let mut app = test_app();
    app.focus = Focus::Files;
    app.status_msg = "Copied something".into();

    // Focusing the same panel preserves status_msg.
    app.set_focus(Focus::Files);
    assert_eq!(app.status_msg, "Copied something");

    // Changing panel clears status_msg.
    app.set_focus(Focus::Diff);
    assert_eq!(app.focus, Focus::Diff);
    assert_eq!(app.status_msg, "");

    // focus_next / focus_prev clear status_msg on panel change.
    app.status_msg = "Diff wrap: ON".into();
    app.focus_next();
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.status_msg, "");

    app.status_msg = "Ran in local terminal".into();
    app.focus_prev();
    assert_eq!(app.focus, Focus::Diff);
    assert_eq!(app.status_msg, "");

    // Global focus shortcut clears status_msg when switching panels.
    app.status_msg = "Stale message".into();
    let f1 = KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE);
    assert!(app.handle_global_focus_shortcut_ct(&f1));
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.status_msg, "");

    // Switching to History shows commit status, and leaving History clears it.
    app.history.push(HistoryEntry {
        hash: "1234567890abcdef".into(),
        summary: "feat: test commit".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "Tester".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    });
    app.selected_history = 0;
    app.status_msg = "Old terminal message".into();
    let f4 = KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE);
    assert!(app.handle_global_focus_shortcut_ct(&f4));
    assert_eq!(app.focus, Focus::History);
    assert_eq!(app.status_msg, "main · 2026-01-01 · Tester");

    app.focus_next();
    assert_eq!(app.focus, Focus::Diff);
    assert_eq!(app.status_msg, "");
}

#[test]
fn format_terminal_title_uses_folder_or_root() {
    assert_eq!(
        format_terminal_title(Path::new("/tmp/my-repo")),
        "micro-ide — my-repo"
    );
    assert_eq!(format_terminal_title(Path::new("/")), "micro-ide — /");
}

#[test]
fn format_osc7_sequence_percent_encodes_path() {
    assert_eq!(
        format_osc7_sequence(Path::new("/Users/test/my repo"), "localhost"),
        "\x1b]7;file://localhost/Users/test/my%20repo\x07"
    );
}

#[test]
fn settings_validation_reports_line_numbers_and_unknown_keys() {
    let json =
        "{\n  \"tab_size\": 4,\n  \"agent_panel_opn\": true,\n  \"insert_spaces\": \"yes\"\n}";
    let errs = Settings::validate_json_str(json);
    assert_eq!(errs.len(), 2);
    assert_eq!(errs[0].line, 3);
    assert!(errs[0].is_unknown_key);
    assert!(errs[0].message.contains("agent_panel_open"));
    assert_eq!(errs[1].line, 4);
    assert!(!errs[1].is_unknown_key);

    let parse_err = Settings::from_json_str(json).err().unwrap();
    assert!(parse_err.starts_with("L4:"), "got: {parse_err}");
}

#[test]
fn settings_load_from_file_warns_with_line_number_for_unknown_key() {
    let dir = std::env::temp_dir().join(format!(
        "micro-ide-settings-warn-test-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("settings.json");
    std::fs::write(&path, "{\n  \"tab_size\": 2,\n  \"unknown_opt\": 1\n}").unwrap();
    let (settings, warn) = Settings::load_from_file(&path).unwrap();
    assert_eq!(settings.tab_size, 2);
    let warn_msg = warn.expect("expected warning for unknown key");
    assert!(warn_msg.contains("L3:"), "got: {warn_msg}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_editor_validates_live_and_blocks_invalid_save() {
    let dir = std::env::temp_dir().join(format!(
        "micro-ide-settings-editor-test-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let settings_path = dir.join("settings.json");
    let original = "{\n  \"tab_size\": 2\n}\n";
    std::fs::write(&settings_path, original).unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    app.open_editor(
        settings_path.to_string_lossy().to_string(),
        "{\n  \"tab_size\": 2,\n  \"tab_sze\": 4\n}\n".to_string(),
    );
    assert_eq!(app.editor_validation_errors.len(), 1);
    assert_eq!(app.editor_validation_errors[0].line, 3);

    app.save_and_close_editor(&settings_path.to_string_lossy());
    assert!(app.editing_file.is_some(), "should stay open on error");
    assert!(app.status_msg.contains("L3:"), "got: {}", app.status_msg);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), original);

    app.editor_buf = "{\n  \"tab_size\": 4\n}\n".to_string();
    app.refresh_editor_validation();
    assert!(app.editor_validation_errors.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn layered_settings_reads_local_then_global_then_default_and_tags_errors() {
    let dir = std::env::temp_dir().join(format!(
        "micro-ide-layered-settings-test-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let global_path = dir.join("global.json");
    let local_path = dir.join("local.json");

    // Global sets tab_size=6 and diff_wrap=true; local overrides only tab_size=8.
    // diff_context_lines is absent in both -> uses Settings::default() (3).
    std::fs::write(
        &global_path,
        "{\n  \"tab_size\": 6,\n  \"diff_wrap\": true,\n  \"unknown_g\": 1\n}\n",
    )
    .unwrap();
    std::fs::write(
        &local_path,
        "{\n  \"tab_size\": 8,\n  \"unknown_l\": 2\n}\n",
    )
    .unwrap();

    let (loaded, warn) = load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(loaded.tab_size, 8);
    assert!(loaded.diff_wrap);
    assert_eq!(
        loaded.diff_context_lines,
        Settings::default().diff_context_lines
    );
    let warn_msg = warn.expect("expected warnings from both global and local");
    assert!(warn_msg.contains("[global]"), "got: {warn_msg}");
    assert!(warn_msg.contains("[local]"), "got: {warn_msg}");
    assert!(warn_msg.contains("L4:"), "got: {warn_msg}");
    assert!(warn_msg.contains("L3:"), "got: {warn_msg}");

    // Invalid value in global still loads local & reports [global] error with line number
    std::fs::write(&global_path, "{\n  \"tab_size\": \"bad\"\n}\n").unwrap();
    std::fs::write(&local_path, "{\n  \"diff_wrap\": true\n}\n").unwrap();
    let (loaded2, warn2) = load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert!(loaded2.diff_wrap);
    let w2 = warn2.expect("expected global error warning");
    assert!(w2.contains("[global]"), "got: {w2}");
    assert!(w2.contains("L2:"), "got: {w2}");

    // Invalid value in local returns Err tagged with [local]
    std::fs::write(&local_path, "{\n  \"diff_wrap\": \"nope\"\n}\n").unwrap();
    let err = load_settings_with_global_projects(&local_path, &global_path)
        .err()
        .unwrap();
    assert!(err.contains("[local]"), "got: {err}");
    assert!(err.contains("L2:"), "got: {err}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ensure_local_settings_file_creates_minimal_empty_object() {
    let dir =
        std::env::temp_dir().join(format!("micro-ide-local-empty-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let local_path = dir.join(".micro-ide/settings.json");
    ensure_local_settings_file(&local_path);
    let content = std::fs::read_to_string(&local_path).unwrap();
    assert_eq!(content, "{\n}\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_commit_body_indicator_and_modal_load_on_demand() {
    let dir = std::env::temp_dir().join(format!(
        "micro_ide_commit_msg_modal_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = git2::Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();
    let tree_oid = {
        let mut idx = repo.index().unwrap();
        idx.write_tree().unwrap()
    };
    let tree = repo.find_tree(tree_oid).unwrap();

    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "feat: single line", &tree, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();
    let full_msg = "fix: multi-line commit\n\nFirst body paragraph.\nSecond body line.";
    repo.commit(Some("HEAD"), &sig, &sig, full_msg, &tree, &[&c1])
        .unwrap();

    let (entries, _, _) = get_git_history_from_repo(&repo, 10, false);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].summary, "fix: multi-line commit");
    assert!(entries[0].has_body);
    assert_eq!(entries[1].summary, "feat: single line");
    assert!(!entries[1].has_body);

    let theme = Theme::default();
    assert!(
        format_history_line(&entries[0], &theme)
            .to_string()
            .ends_with(" …")
    );
    assert!(
        !format_history_line(&entries[1], &theme)
            .to_string()
            .ends_with(" …")
    );
    let selected_lines = format_history_selected_lines(&entries[0], &theme, 40, true);
    assert!(
        selected_lines
            .last()
            .is_some_and(|l| l.to_string().ends_with(" …"))
    );

    let mut app = App::new();
    app.history = entries;
    app.selected_history = 0;
    assert!(app.commit_detail_modal.is_none());

    app.open_commit_detail_modal_from_repo(&repo);
    let modal = app.commit_detail_modal.as_ref().expect("modal opened");
    assert_eq!(modal.message, full_msg);
    assert_eq!(modal.author, "Tester");
    assert!(modal.wrap);
    assert_eq!(modal.scroll_y, 0);
    assert_eq!(modal.scroll_x, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commit_diff_vs_parent_and_root_commit() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro_ide_commit_parent_diff_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();

    let repo = git2::Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    let tree1_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("a.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree1 = repo.find_tree(tree1_oid).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "init", &tree1, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();

    std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(dir.join("b.txt"), "new file\n").unwrap();
    let tree2_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("a.txt")).unwrap();
        idx.add_path(std::path::Path::new("b.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree2 = repo.find_tree(tree2_oid).unwrap();
    let c2_oid = repo
        .commit(
            Some("HEAD"),
            &sig,
            &sig,
            "update a and add b",
            &tree2,
            &[&c1],
        )
        .unwrap();

    let settings = Settings::default();

    // Second commit vs its parent
    let c2_modal = build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
    assert!(c2_modal.error.is_none());
    assert_eq!(
        c2_modal.source,
        DiffPreviewSource::CommitVsParent {
            hash: c2_oid.to_string()
        }
    );
    assert_eq!(c2_modal.files.len(), 2);
    assert!(
        c2_modal
            .files
            .iter()
            .any(|f| f.path == "a.txt" && f.badge == 'M')
    );
    assert!(
        c2_modal
            .files
            .iter()
            .any(|f| f.path == "b.txt" && f.badge == 'A')
    );

    // Root commit (no parent)
    let c1_modal = build_commit_parent_diff_modal_state(&repo, &c1_oid.to_string(), &settings);
    assert!(c1_modal.error.is_none());
    assert_eq!(c1_modal.files.len(), 1);
    assert_eq!(c1_modal.files[0].path, "a.txt");
    assert_eq!(c1_modal.files[0].badge, 'A');

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commit_compare_with_working_tree_includes_later_commits_and_uncommitted_edits() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro_ide_commit_wt_diff_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();

    let repo = git2::Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

    std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
    let tree1_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("a.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree1 = repo.find_tree(tree1_oid).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "c1", &tree1, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();

    std::fs::write(dir.join("b.txt"), "from c2\n").unwrap();
    let tree2_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("b.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree2 = repo.find_tree(tree2_oid).unwrap();
    let c2_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "c2", &tree2, &[&c1])
        .unwrap();

    // Clean working tree vs HEAD (c2) has no changes
    let mut app = App::new();
    app.history = vec![
        HistoryEntry {
            hash: c2_oid.to_string(),
            summary: "c2".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01 00:00".into(),
            author: "Tester".into(),
            location: CommitLocation::LocalOnly,
            on_current_branch: true,
        },
        HistoryEntry {
            hash: c1_oid.to_string(),
            summary: "c1".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01 00:00".into(),
            author: "Tester".into(),
            location: CommitLocation::LocalOnly,
            on_current_branch: true,
        },
    ];
    app.selected_history = 0;
    app.open_commit_working_tree_diff_modal_for_repo(&repo);
    assert!(app.branch_diff_modal.is_none());
    assert!(app.status_msg.contains("No changes vs working tree"));

    // Add uncommitted modification to a.txt and untracked c.txt, then compare c1 vs working tree
    std::fs::write(dir.join("a.txt"), "v1\nedited\n").unwrap();
    std::fs::write(dir.join("c.txt"), "untracked\n").unwrap();

    app.selected_history = 1;
    app.open_commit_working_tree_diff_modal_for_repo(&repo);
    let modal = app.branch_diff_modal.as_ref().expect("modal opened");
    assert!(modal.error.is_none());
    assert_eq!(
        modal.source,
        DiffPreviewSource::CommitVsWorkingTree {
            hash: c1_oid.to_string()
        }
    );
    assert_eq!(modal.files.len(), 3);
    assert!(
        modal
            .files
            .iter()
            .any(|f| f.path == "a.txt" && f.badge == 'M')
    );
    assert!(
        modal
            .files
            .iter()
            .any(|f| f.path == "b.txt" && f.badge == 'A')
    );
    assert!(
        modal
            .files
            .iter()
            .any(|f| f.path == "c.txt" && f.badge == 'A')
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn history_context_palette_includes_commit_diff_actions_and_hides_target_picker() {
    let mut app = App::new();
    app.in_git_repo = true;
    app.history = vec![HistoryEntry {
        hash: "abcdef1234567".into(),
        summary: "init".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "Tester".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    }];
    app.focus = Focus::History;
    let history_entries = app.context_palette_entries();
    assert!(
        history_entries
            .iter()
            .take(10)
            .any(|e| e.action == PaletteAction::CommitDiffPreview)
    );
    assert!(
        history_entries
            .iter()
            .take(10)
            .any(|e| e.action == PaletteAction::CommitCompareWorkingTree)
    );

    app.branch_diff_modal = Some(BranchDiffModalState {
        source: DiffPreviewSource::CommitVsParent {
            hash: "abcdef1234567".to_string(),
        },
        current_branch: "abcdef1".to_string(),
        target_branch: "parent".to_string(),
        files: Vec::new(),
        selected_file: 0,
        focus: BranchDiffFocus::Files,
        diff_scroll_y: 0,
        diff_scroll_x: 0,
        diff_wrap: false,
        total_insertions: 0,
        total_deletions: 0,
        diff_viewport_height: 0,
        diff_viewport_width: 0,
        files_list_state: ListSelection::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    });
    let modal_entries = app.context_palette_entries();
    assert!(
        !modal_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffChangeTarget)
    );
    assert!(
        modal_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffRefresh)
    );
}

#[test]
fn commit_diff_and_compare_inherit_ignore_whitespace_and_title_indicator() {
    assert_eq!(
        diff_modal_title(
            &DiffPreviewSource::CommitVsParent {
                hash: "1234567".into(),
            },
            "1234567",
            "parent",
            true,
        ),
        "COMMIT DIFF: 1234567 vs parent [ignore-ws]"
    );
    assert_eq!(
        diff_modal_title(
            &DiffPreviewSource::CommitVsWorkingTree {
                hash: "1234567".into(),
            },
            "1234567",
            "working tree",
            false,
        ),
        "COMMIT DIFF: 1234567 vs working tree"
    );

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro_ide_commit_ws_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();

    let repo = git2::Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

    std::fs::write(dir.join("ws.txt"), "hello world\n").unwrap();
    let tree1_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("ws.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree1 = repo.find_tree(tree1_oid).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "c1", &tree1, &[])
        .unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();

    // Whitespace-only change in c2
    std::fs::write(dir.join("ws.txt"), "hello   world\n").unwrap();
    let tree2_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("ws.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree2 = repo.find_tree(tree2_oid).unwrap();
    let c2_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "ws only", &tree2, &[&c1])
        .unwrap();

    let mut settings = Settings {
        diff_ignore_whitespace: true,
        ..Settings::default()
    };
    let parent_ignored =
        build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
    assert!(parent_ignored.error.is_none());
    assert_eq!(parent_ignored.total_insertions, 0);
    assert_eq!(parent_ignored.total_deletions, 0);
    let parent_ws_text = parent_ignored.files[0].diff_lines[0].plain_text();
    assert_eq!(
        parent_ws_text,
        "Whitespace-only changes (hidden by ignore-ws)"
    );

    let wt_ignored =
        build_commit_working_tree_diff_modal_state(&repo, &c1_oid.to_string(), &settings);
    assert!(wt_ignored.error.is_none());
    assert_eq!(wt_ignored.total_insertions, 0);
    assert_eq!(wt_ignored.total_deletions, 0);
    let wt_ws_text = wt_ignored.files[0].diff_lines[0].plain_text();
    assert_eq!(wt_ws_text, "Whitespace-only changes (hidden by ignore-ws)");

    settings.diff_ignore_whitespace = false;
    let parent_shown = build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
    assert!(parent_shown.total_insertions > 0 || parent_shown.total_deletions > 0);

    let wt_shown =
        build_commit_working_tree_diff_modal_state(&repo, &c1_oid.to_string(), &settings);
    assert!(wt_shown.total_insertions > 0 || wt_shown.total_deletions > 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn create_commit_all_rejects_empty_commit_and_commits_changes() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("micro_ide_empty_commit_guard_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let repo = git2::Repository::init(&dir).unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_str("user.name", "Test").unwrap();
    cfg.set_str("user.email", "test@example.com").unwrap();
    let sig = git2::Signature::now("Test", "test@example.com").unwrap();

    std::fs::write(dir.join("file.txt"), "initial\n").unwrap();
    let tree_oid = {
        let mut idx = repo.index().unwrap();
        idx.add_path(std::path::Path::new("file.txt")).unwrap();
        idx.write_tree().unwrap()
    };
    let tree = repo.find_tree(tree_oid).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "initial", &tree, &[])
        .unwrap();

    // No pending changes: must fail without creating a new commit
    let err = App::create_commit_all_in_repo(&dir, "empty").unwrap_err();
    assert_eq!(err, "Nothing to commit");
    assert_eq!(repo.head().unwrap().target().unwrap(), c1_oid);

    // With a change: must create a new commit
    std::fs::write(dir.join("file.txt"), "updated\n").unwrap();
    let short_hash = App::create_commit_all_in_repo(&dir, "update file").unwrap();
    assert_eq!(short_hash.len(), 7);
    let head_oid = repo.head().unwrap().target().unwrap();
    assert_ne!(head_oid, c1_oid);
    assert!(head_oid.to_string().starts_with(&short_hash));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commit_popup_blocks_empty_submit_and_pushes_only_on_success() {
    let mut app = test_app();
    app.commit_popup = true;
    app.commit_msg = "   ".into();
    app.submit_commit_popup();
    assert!(!app.commit_popup);
    assert!(app.commit_msg.is_empty());
    assert_eq!(app.status_msg, "Commit message cannot be empty");
    assert!(app.pending_git_commit.is_none());

    assert!(!app.commit_and_push);
    app.execute_palette_action(PaletteAction::CommitTogglePush);
    assert!(app.commit_and_push);

    // Failed commit must not trigger push
    let (tx_err, rx_err) = std::sync::mpsc::channel();
    app.pending_git_commit = Some(rx_err);
    app.pending_commit_push = true;
    tx_err.send(Err("Nothing to commit".into())).unwrap();
    assert!(app.poll_pending_git_commit());
    assert!(!app.pending_commit_push);
    assert!(app.pending_git_cmd.is_none());
    assert_eq!(app.status_msg, "Commit error: Nothing to commit");

    // Successful commit with pending_commit_push=true must trigger git push
    let (tx_ok, rx_ok) = std::sync::mpsc::channel();
    app.pending_git_commit = Some(rx_ok);
    app.pending_commit_push = true;
    app.commit_msg = "feat: test".into();
    tx_ok.send(Ok("abc1234".into())).unwrap();
    assert!(app.poll_pending_git_commit());
    assert!(!app.pending_commit_push);
    assert!(app.commit_msg.is_empty());
    assert_eq!(
        app.pending_git_cmd
            .as_ref()
            .map(|(label, _)| label.as_str()),
        Some("push")
    );
}

#[test]
fn history_tag_modal_palette_toggle_cancel_and_empty_submit() {
    let mut app = test_app();
    app.focus = Focus::History;
    app.history = vec![HistoryEntry {
        hash: "1234567890abcdef".into(),
        summary: "feat: initial".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "Tester".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    }];
    app.selected_history = 0;

    let history_entries = app.context_palette_entries();
    assert!(
        history_entries
            .iter()
            .any(|e| e.action == PaletteAction::TagCommit)
    );

    app.execute_palette_action(PaletteAction::TagCommit);
    let modal = app.tag_modal.as_ref().expect("tag modal opened");
    assert_eq!(modal.hash, "1234567890abcdef");
    assert_eq!(modal.summary, "feat: initial");
    assert!(modal.tag_name.is_empty());
    assert!(!modal.push_tag);

    let modal_entries = app.context_palette_entries();
    assert_eq!(
        modal_entries.iter().map(|e| e.action).collect::<Vec<_>>(),
        vec![
            PaletteAction::TagConfirm,
            PaletteAction::TagTogglePush,
            PaletteAction::TagCancel,
        ]
    );

    app.execute_palette_action(PaletteAction::TagTogglePush);
    assert!(app.tag_modal.as_ref().unwrap().push_tag);

    app.tag_modal.as_mut().unwrap().tag_name = "   ".into();
    app.execute_palette_action(PaletteAction::TagConfirm);
    assert!(app.tag_modal.is_none());
    assert_eq!(app.status_msg, "Tag name cannot be empty");
    assert!(app.pending_git_tag.is_none());

    app.execute_palette_action(PaletteAction::TagCommit);
    assert!(app.tag_modal.is_some());
    app.execute_palette_action(PaletteAction::TagCancel);
    assert!(app.tag_modal.is_none());
    assert_eq!(app.status_msg, "Tag canceled");
}

#[test]
fn create_tag_in_repo_creates_lightweight_tag_and_rejects_duplicates() {
    let dir = std::env::temp_dir().join(format!(
        "micro_ide_create_tag_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::create_dir_all(&dir);
    let repo = git2::Repository::init(&dir).unwrap();
    let sig = git2::Signature::now("Tester", "tester@example.com").unwrap();

    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    let mut idx = repo.index().unwrap();
    idx.add_path(Path::new("a.txt")).unwrap();
    let tree_oid = idx.write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let c1_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "first", &tree, &[])
        .unwrap();

    std::fs::write(dir.join("b.txt"), "world\n").unwrap();
    idx.add_path(Path::new("b.txt")).unwrap();
    let tree2_oid = idx.write_tree().unwrap();
    let tree2 = repo.find_tree(tree2_oid).unwrap();
    let c1 = repo.find_commit(c1_oid).unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_str("user.name", "Tester").unwrap();
    cfg.set_str("user.email", "tester@example.com").unwrap();

    let _c2_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "second", &tree2, &[&c1])
        .unwrap();

    assert_eq!(find_last_annotated_tag(&dir), None);

    // Lightweight tag (empty/None message)
    create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", Some("   ")).unwrap();
    let tag_ref = repo.find_reference("refs/tags/v1.0.0").unwrap();
    assert_eq!(tag_ref.target(), Some(c1_oid));
    // Lightweight tag is not reported as an annotated tag
    assert_eq!(find_last_annotated_tag(&dir), None);

    // Annotated tag (non-empty message)
    create_tag_in_repo(&dir, &_c2_oid.to_string(), "v1.1.0", Some("Release v1.1.0")).unwrap();
    let ann_ref = repo.find_reference("refs/tags/v1.1.0").unwrap();
    let ann_obj = ann_ref.peel(git2::ObjectType::Tag).unwrap();
    let ann_tag = ann_obj.as_tag().expect("annotated tag object");
    assert_eq!(ann_tag.message(), Ok(Some("Release v1.1.0")));
    assert_eq!(find_last_annotated_tag(&dir), Some("v1.1.0".to_string()));

    assert!(create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", None).is_err());
    assert!(create_tag_in_repo(&dir, &c1_oid.to_string(), "bad tag", None).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn poll_pending_git_tag_pushes_only_when_checkbox_enabled() {
    let mut app = test_app();

    // Local tag only (push_tag = false)
    let (tx_local, rx_local) = std::sync::mpsc::channel();
    app.pending_git_tag = Some(rx_local);
    tx_local.send(Ok(("v1.0.0".into(), None))).unwrap();
    assert!(app.poll_pending_git_tag());
    assert!(app.pending_git_cmd.is_none());
    assert_eq!(app.status_msg, "Tag v1.0.0 created");

    // Tag + push (push_tag = true)
    let (tx_push, rx_push) = std::sync::mpsc::channel();
    app.pending_git_tag = Some(rx_push);
    tx_push
        .send(Ok(("v1.0.1".into(), Some("v1.0.1".into()))))
        .unwrap();
    assert!(app.poll_pending_git_tag());
    let label = app
        .pending_git_cmd
        .as_ref()
        .map(|(l, _)| l.as_str())
        .expect("push command queued");
    assert!(label.starts_with("push ") && label.ends_with(" refs/tags/v1.0.1"));
}

#[test]
fn cli_args_parse_flags_paths_and_errors() {
    use std::path::PathBuf;

    assert_eq!(
        parse_cli_args(Vec::<&str>::new()),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: None,
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["."]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: Some(PathBuf::from(".")),
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["--recents"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: None,
            recents_override: StartupRecentsOverride::ForceOpen,
        })
    );
    assert_eq!(
        parse_cli_args(["-r", "/tmp/repo"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: Some(PathBuf::from("/tmp/repo")),
            recents_override: StartupRecentsOverride::ForceOpen,
        })
    );
    assert_eq!(
        parse_cli_args(["--no-recents"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: None,
            recents_override: StartupRecentsOverride::ForceSkip,
        })
    );
    assert_eq!(
        parse_cli_args(["-R"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: None,
            recents_override: StartupRecentsOverride::ForceSkip,
        })
    );
    assert_eq!(
        parse_cli_args(["--no-recents", "--recents"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: None,
            recents_override: StartupRecentsOverride::ForceOpen,
        })
    );
    assert_eq!(
        parse_cli_args(["--help"]),
        Ok(CliArgs {
            command: CliCommand::PrintHelp,
            startup_dir: None,
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["-h"]),
        Ok(CliArgs {
            command: CliCommand::PrintHelp,
            startup_dir: None,
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["--version"]),
        Ok(CliArgs {
            command: CliCommand::PrintVersion,
            startup_dir: None,
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["-V"]),
        Ok(CliArgs {
            command: CliCommand::PrintVersion,
            startup_dir: None,
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert_eq!(
        parse_cli_args(["--", "-weird-dir"]),
        Ok(CliArgs {
            command: CliCommand::Run,
            startup_dir: Some(PathBuf::from("-weird-dir")),
            recents_override: StartupRecentsOverride::Auto,
        })
    );
    assert!(parse_cli_args(["--unknown"]).is_err());
    assert!(parse_cli_args(["-v"]).is_err());
    assert!(parse_cli_args(["dir1", "dir2"]).is_err());
    assert_eq!(
        version_output(),
        format!("micro-ide {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(help_output().contains("--recents"));
    assert!(help_output().contains("--no-recents"));
    assert!(help_output().contains("--help"));
    assert!(help_output().contains("--version"));
}

#[test]
fn editor_selection_word_nav_replace_paste_and_undo_redo() {
    let mut app = test_app();
    let vp = Rect::new(0, 0, 40, 10);
    app.open_editor("test.txt".into(), "hello world\nsecond line".into());

    // Shift+Alt+Right selects first word ("hello")
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Right, KeyModifiers::ALT | KeyModifiers::SHIFT),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_selected_text(), Some("hello"));

    // Typing replaces selection
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('H'), KeyModifiers::NONE),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_buf, "H world\nsecond line");
    assert_eq!(app.editor_selection_range(), None);

    // Undo restores original buffer
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_buf, "hello world\nsecond line");

    // Redo reapplies edit
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_buf, "H world\nsecond line");

    // Ctrl+A selects all; Left collapses to start
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_selected_text(), Some("H world\nsecond line"));
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_cursor, 0);
    assert_eq!(app.editor_selection_range(), None);

    // Paste normalizes CRLF and replaces selection
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        "test.txt",
        vp,
    );
    app.editor_paste_str("one\r\ntwo\rthree");
    assert_eq!(app.editor_buf, "one\ntwo\nthree");
    assert_eq!(app.editor_selection_range(), None);

    // Esc clears active selection first before prompting/closing
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        "test.txt",
        vp,
    );
    assert!(app.editor_selection_range().is_some());
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        "test.txt",
        vp,
    );
    assert_eq!(app.editor_selection_range(), None);

    // macOS Option+key (ALT) and AltGr (CONTROL | ALT) composed symbols (e.g. '#' via Option+3)
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('#'), KeyModifiers::ALT),
        "test.txt",
        vp,
    );
    app.handle_editor_key_ct(
        &KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        "test.txt",
        vp,
    );
    // ASCII letter with ALT (shortcut) is NOT inserted as text
    app.handle_editor_key_ct(
        &KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT),
        "test.txt",
        vp,
    );
    assert!(app.editor_buf.contains("#@"));
    assert!(!app.editor_buf.contains("#@c"));

    // Option-as-Meta diagnostic hint when Option as Meta is disabled in non-text panels
    let panel_hint =
        option_as_meta_panel_hint_ct(&KeyEvent::new(KeyCode::Char('π'), KeyModifiers::NONE));
    assert!(
        panel_hint
            .as_deref()
            .is_some_and(|m| m.contains("Option as Meta"))
    );
    assert_eq!(
        option_as_meta_panel_hint_ct(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE,)),
        None
    );

    // Alt+digit produces an Option-as-Meta hint without inserting text
    let alt3 = KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT);
    assert!(
        option_meta_symbol_hint_ct(&alt3).is_some_and(|m| m.contains("Opt+3 captured as Meta"))
    );
    assert!(
        option_meta_symbol_hint_ct(&KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE))
            .is_none()
    );
    let before = app.editor_buf.clone();
    app.handle_editor_key_ct(&alt3, "test.txt", vp);
    assert_eq!(app.editor_buf, before);
    if cfg!(target_os = "macos") {
        assert!(app.status_msg.contains("Opt+3 captured as Meta"));
    }
    assert!(app.editing_file.is_some());
    assert_eq!(app.editor_prompt, EditorPrompt::None);

    // Prompt paste sanitizes Search and filters digits for GotoLine
    app.editor_prompt = EditorPrompt::Search;
    app.editor_prompt_input.clear();
    app.editor_paste_into_prompt("foo\nbar");
    assert_eq!(app.editor_prompt_input, "foo bar");

    app.editor_prompt = EditorPrompt::GotoLine;
    app.editor_prompt_input.clear();
    app.editor_paste_into_prompt("L42\n");
    assert_eq!(app.editor_prompt_input, "42");
}

#[test]
fn editor_selection_highlighting_renders_reversed_spans() {
    use ratatui::style::Modifier;
    let theme = Theme::default();
    let line = highlight_editor_line_with_selection("hello world", "", Some((0, 5)), 4, &theme);
    assert_eq!(line.spans.len(), 2);
    assert_eq!(line.spans[0].content.as_ref(), "hello");
    assert!(
        line.spans[0]
            .style
            .add_modifier
            .contains(Modifier::REVERSED)
    );
    assert_eq!(line.spans[1].content.as_ref(), " world");
    assert!(
        !line.spans[1]
            .style
            .add_modifier
            .contains(Modifier::REVERSED)
    );

    // Blank line with newline selected gets a single reversed space indicator
    let blank = highlight_editor_line_with_selection("", "", Some((0, 1)), 4, &theme);
    assert_eq!(blank.spans.len(), 1);
    assert_eq!(blank.spans[0].content.as_ref(), " ");
    assert!(
        blank.spans[0]
            .style
            .add_modifier
            .contains(Modifier::REVERSED)
    );
}

#[test]
fn agent_queue_editor_selection_replace_and_paste() {
    let mut app = test_app();
    app.start_agent_queue_add();
    app.agent_queue_input = "fix bug now".to_string();
    app.agent_queue_cursor = app.agent_queue_input.len();

    // Alt+Shift+Left selects "now"
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(
        KeyCode::Left,
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));
    assert_eq!(app.agent_queue_selection_range(), Some((8, 11)));

    // Paste replaces selected "now" and flattens newlines
    app.agent_queue_paste_str("right\naway");
    assert_eq!(app.agent_queue_input, "fix bug right away");
    assert_eq!(app.agent_queue_selection_range(), None);

    // Super+A selects all and Backspace clears it
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER));
    assert_eq!(
        app.agent_queue_selection_range(),
        Some((0, app.agent_queue_input.len()))
    );
    app.handle_agent_queue_input_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    assert_eq!(app.agent_queue_input, "");
    assert_eq!(app.agent_queue_cursor, 0);
}

#[test]
fn commit_popup_cursor_selection_word_ops_and_paste() {
    let mut app = test_app();
    app.commit_popup = true;
    app.commit_paste_str("feat: add\nclipboard");
    assert_eq!(app.commit_msg, "feat: add clipboard");
    assert_eq!(app.commit_cursor, app.commit_msg.len());

    // Alt+Shift+Left selects "clipboard", typing replaces it
    app.handle_commit_popup_key_ct(&KeyEvent::new(
        KeyCode::Left,
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));
    assert_eq!(app.commit_selection_range(), Some((10, 19)));
    app.commit_paste_str("selection");
    assert_eq!(app.commit_msg, "feat: add selection");

    // Ctrl+A selects all; Esc clears selection without closing popup
    app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    assert!(app.commit_selection_range().is_some());
    app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.commit_selection_range(), None);
    assert!(app.commit_popup);

    // Second Esc closes and clears commit popup
    app.handle_commit_popup_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.commit_popup);
    assert!(app.commit_msg.is_empty());
}

#[test]
fn commit_popup_up_down_and_char_wrapped_lines() {
    let mut app = test_app();
    app.commit_popup = true;
    app.commit_paste_str("abcdefghijkl");
    assert_eq!(app.commit_cursor, 12);

    // Width 5 => rows: "abcde" (0..5), "fghij" (5..10), "kl" (10..12)
    // Up from col 2 on row 2 (index 12) -> index 7 ("h")
    app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
    assert_eq!(app.commit_cursor, 7);

    // Up again -> index 2 ("c")
    app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
    assert_eq!(app.commit_cursor, 2);

    // Up from first row clamps to 0
    app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), 5);
    assert_eq!(app.commit_cursor, 0);

    // Shift+Down selects from 0 to 5
    app.handle_commit_popup_key_with_width_ct(
        &KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT),
        5,
    );
    assert_eq!(app.commit_cursor, 5);
    assert_eq!(app.commit_selection_range(), Some((0, 5)));

    // Down again without shift clears selection and moves to 10
    app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), 5);
    assert_eq!(app.commit_cursor, 10);
    assert_eq!(app.commit_selection_range(), None);

    // Down past end clamps to len
    app.handle_commit_popup_key_with_width_ct(&KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), 5);
    assert_eq!(app.commit_cursor, 12);

    let lines = build_char_wrapped_lines("abcde fghij", 5, Some((3, 8)));
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].to_string(), "abcde");
    assert_eq!(lines[1].to_string(), " fghi");
    assert_eq!(lines[2].to_string(), "j");
}

#[test]
fn tag_modal_cursor_navigation_editing_selection_and_paste() {
    let mut app = test_app();
    app.history.push(HistoryEntry {
        hash: "abcdef1234567890".into(),
        summary: "feat: release".into(),
        has_body: false,
        branch: "main".into(),
        date: "2026-01-01".into(),
        author: "dev".into(),
        location: CommitLocation::Both,
        on_current_branch: true,
    });
    app.request_tag_commit();

    // Type into tag name, move left, insert in the middle, delete forward
    for c in "v1.0".chars() {
        app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE));
    assert_eq!(app.tag_modal.as_ref().unwrap().tag_name, "v1.5");

    // Home/End and paste at cursor
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    app.tag_modal_paste_str("  rel- \n");
    assert_eq!(app.tag_modal.as_ref().unwrap().tag_name, "rel-v1.5");
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
    assert_eq!(
        app.tag_modal.as_ref().unwrap().name_cursor,
        "rel-v1.5".len()
    );

    // Switch to message field with Tab and test cursor + selection + Esc
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(
        app.tag_modal.as_ref().unwrap().active_field,
        TagModalField::Message
    );
    app.tag_modal_paste_str("hello world");
    app.handle_tag_modal_key_ct(&KeyEvent::new(
        KeyCode::Left,
        KeyModifiers::ALT | KeyModifiers::SHIFT,
    ));
    assert_eq!(
        app.tag_modal.as_ref().unwrap().active_selection_range(),
        Some((6, 11))
    );
    app.tag_modal_paste_str("tags");
    assert_eq!(app.tag_modal.as_ref().unwrap().tag_message, "hello tags");

    // Ctrl+A selects all; first Esc clears selection, second Esc closes modal
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
    assert!(
        app.tag_modal
            .as_ref()
            .unwrap()
            .active_selection_range()
            .is_some()
    );
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.tag_modal.is_some());
    assert_eq!(
        app.tag_modal.as_ref().unwrap().active_selection_range(),
        None
    );
    app.handle_tag_modal_key_ct(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(app.tag_modal.is_none());
}

#[test]
fn single_line_input_helper_and_editor_prompt_support_cursor_editing() {
    let mut buf = String::from("user@prod-host");
    let mut cursor = buf.len();
    assert!(handle_single_line_input_key_ct(
        &mut buf,
        &mut cursor,
        &KeyEvent::new(KeyCode::Left, KeyModifiers::ALT),
        false,
    ));
    assert!(handle_single_line_input_key_ct(
        &mut buf,
        &mut cursor,
        &KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        false,
    ));
    assert_eq!(buf, "user@prod-2host");
    assert!(handle_single_line_input_key_ct(
        &mut buf,
        &mut cursor,
        &KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        false,
    ));
    assert_eq!(buf, "user@prod-2ost");
    assert!(handle_single_line_input_key_ct(
        &mut buf,
        &mut cursor,
        &KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        false,
    ));
    single_line_insert_str(&mut buf, &mut cursor, "ssh ");
    assert_eq!(buf, "ssh user@prod-2ost");
    assert!(handle_single_line_input_key_ct(
        &mut buf,
        &mut cursor,
        &KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL),
        false,
    ));
    assert_eq!(buf, "user@prod-2ost");

    // Digits-only mode ignores non-digits while allowing cursor moves
    let mut line_num = String::from("120");
    let mut line_cursor = line_num.len();
    assert!(!handle_single_line_input_key_ct(
        &mut line_num,
        &mut line_cursor,
        &KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        true,
    ));
    assert!(handle_single_line_input_key_ct(
        &mut line_num,
        &mut line_cursor,
        &KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        true,
    ));
    assert!(handle_single_line_input_key_ct(
        &mut line_num,
        &mut line_cursor,
        &KeyEvent::new(KeyCode::Char('5'), KeyModifiers::NONE),
        true,
    ));
    assert_eq!(line_num, "1250");
}

#[test]
fn is_markdown_path_detects_markdown_extensions() {
    assert!(is_markdown_path("README.md"));
    assert!(is_markdown_path("docs/GUIDE.MD"));
    assert!(is_markdown_path("notes.markdown"));
    assert!(is_markdown_path("page.mdx"));
    assert!(!is_markdown_path("src/main.rs"));
    assert!(!is_markdown_path("README"));
    assert!(!is_markdown_path("docs/"));
}

#[test]
fn render_markdown_lines_formats_blocks_tables_alerts_and_inline_styles() {
    let md = "\
---
title: Demo
---

# Main Heading

## Section

Paragraph with **bold**, *italic*, ~~strike~~, `inline()`, and [Docs](https://example.com).

> [!NOTE]
> Important callout message.

- [x] Done task
- [ ] Pending task
- Regular bullet
  - Nested bullet
1. First item

| Name | Value |
| --- | ---: |
| `alpha` | 42 |

```rust
fn main() {}
```

---
";
    let theme = Theme::default();
    let lines = render_markdown_lines(md, 100, true, &theme);
    let plain: Vec<String> = lines
        .iter()
        .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect();
    let joined = plain.join("\n");

    assert!(joined.contains("╭─ frontmatter"));
    assert!(joined.contains("Main Heading"));
    assert!(joined.contains("━━━"));
    assert!(joined.contains("Section"));
    assert!(joined.contains("inline()"));
    assert!(joined.contains("Docs"));
    assert!(!joined.contains("https://example.com"));
    // With show_link_urls=true, renders the URL instead of the link text (including badge links)
    let (url_lines, _, url_links, _) = render_markdown_full(
        "[Docs](https://example.com) [![CI](https://img.example/ci.svg)](https://ci.example.com)",
        120,
        true,
        true,
        &theme,
    );
    let url_plain: String = url_lines[0].spans.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(url_plain, "https://example.com https://ci.example.com");
    assert_eq!(url_links[0].len(), 2);
    assert_eq!(url_links[0][0].url, "https://example.com");
    assert_eq!(url_links[0][1].url, "https://ci.example.com");

    // Click hitboxes work in Text mode as well
    let (_, _, text_links, _) = render_markdown_full(
        "See [Docs](https://example.com) now",
        80,
        true,
        false,
        &theme,
    );
    assert_eq!(text_links[0].len(), 1);
    assert_eq!(text_links[0][0].start_col, 4);
    assert_eq!(text_links[0][0].end_col, 8);
    assert_eq!(text_links[0][0].url, "https://example.com");

    // Relative .md link resolution works from nested docs/
    assert_eq!(
        resolve_markdown_link_path("README.md", "docs/SHORTCUTS.md"),
        Some("docs/SHORTCUTS.md".to_string())
    );
    assert_eq!(
        resolve_markdown_link_path("docs/SHORTCUTS.md", "SETTINGS.md"),
        Some("docs/SETTINGS.md".to_string())
    );
    assert_eq!(
        resolve_markdown_link_path("README.md", "https://example.com"),
        None
    );

    // Code block syntax highlighting styles keywords and strings distinctly
    let rust_spans = md_highlight_code_line("fn main() { let s = \"hi\"; // ok", "rust", &theme);
    assert!(
        rust_spans
            .iter()
            .any(|s| s.text == "fn" && s.style.fg == Some(theme.palette_color))
    );
    assert!(
        rust_spans
            .iter()
            .any(|s| s.text == "\"hi\"" && s.style.fg == Some(theme.diff_add_color))
    );
    assert!(
        rust_spans
            .iter()
            .any(|s| s.text == "// ok" && s.style.fg == Some(theme.muted_color))
    );
    assert!(joined.contains("ℹ NOTE"));
    assert!(joined.contains("Important callout message."));
    assert!(joined.contains("☑ Done task"));
    assert!(joined.contains("☐ Pending task"));
    assert!(joined.contains("• Regular bullet"));
    assert!(joined.contains("◦ Nested bullet"));
    assert!(joined.contains("1. First item"));
    assert!(joined.contains("┌"));
    assert!(joined.contains("Name"));
    assert!(joined.contains("42"));
    assert!(joined.contains("╰"));
    assert!(joined.contains("╭─ rust "));
    assert!(joined.contains("│ fn main() {}"));

    // Code block top/bottom borders match in width and preserve indentation
    let code_md = "```json\n{\n  \"key\": \"val\"\n}\n```";
    let code_lines = render_markdown_lines(code_md, 80, true, &theme);
    assert_eq!(code_lines[0].width(), code_lines.last().unwrap().width());
    let code_body: String = code_lines[2]
        .spans
        .iter()
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(code_body, "│   \"key\": \"val\"");

    // Narrow width wraps long paragraphs cleanly
    let wrapped = render_markdown_lines(
        "One two three four five six seven eight nine ten eleven twelve.",
        24,
        true,
        &theme,
    );
    assert!(wrapped.len() >= 3);
    assert!(wrapped.iter().all(|l| l.width() <= 24));

    // With wrap=false, paragraph stays on a single unwrapped line
    let unwrapped = render_markdown_lines(
        "One two three four five six seven eight nine ten eleven twelve.",
        24,
        false,
        &theme,
    );
    assert_eq!(unwrapped.len(), 1);
    assert!(unwrapped[0].width() > 24);

    // Real docs/SHORTCUTS.md: wide table fits within modal width and keeps the final lines
    if let Ok(shortcuts_md) = std::fs::read_to_string("docs/SHORTCUTS.md") {
        let rendered = render_markdown_lines(&shortcuts_md, 80, true, &theme);
        let all_text: String = rendered
            .iter()
            .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("\"open_folder\": \"F11\""));
        assert!(all_text.contains("Shortcut / Action"));
        assert!(all_text.contains("Description"));
        // All table border/cell lines must fit within width 80
        for line in &rendered {
            let s: String = line.spans.iter().map(|sp| sp.text.as_str()).collect();
            if s.starts_with('┌') || s.starts_with('│') || s.starts_with('├') || s.starts_with('└')
            {
                assert!(
                    line.width() <= 80,
                    "table line exceeded width 80 ({}): {s}",
                    line.width()
                );
            }
        }
    }
}

#[test]
fn markdown_preview_opens_from_files_and_branch_diff_and_exposes_palette_actions() {
    let mut app = test_app();
    app.focus = Focus::Files;
    app.files = vec![
        FileEntry {
            path: "src/main.rs".into(),
            status: FileStatus::Modified,
            stats: DiffStats::default(),
        },
        FileEntry {
            path: "README.md".into(),
            status: FileStatus::Modified,
            stats: DiffStats::default(),
        },
    ];

    // Non-markdown file is rejected cleanly
    app.selected_file = 0;
    assert!(!app.selected_file_is_markdown());
    app.open_selected_markdown_preview();
    assert!(app.markdown_preview_modal.is_none());
    assert!(app.status_msg.contains("only supports Markdown"));

    // Status bar shows Preview hint only when a Markdown file is selected
    app.selected_file = 1;
    assert!(app.selected_file_is_markdown());
    let bar_md: String = format_status_bar_right(
        &app.settings.shortcuts,
        &app.settings.theme,
        Focus::Files,
        false,
        false,
        false,
        app.selected_file_is_markdown(),
        false,
    )
    .spans
    .iter()
    .map(|s| s.content.as_ref())
    .collect();
    assert!(bar_md.contains("p Preview"));

    // Files context palette prioritizes PreviewReadme and opens README.md directly
    let files_entries = app.context_palette_entries();
    assert!(
        files_entries
            .iter()
            .take(8)
            .any(|e| e.action == PaletteAction::PreviewReadme)
    );
    app.execute_palette_action(PaletteAction::PreviewReadme);
    assert!(
        app.markdown_preview_modal
            .as_ref()
            .is_some_and(|m| m.path.eq_ignore_ascii_case("README.md"))
    );
    app.markdown_preview_modal = None;

    // BranchDiffModal exposes Markdown preview action when a .md file is selected
    app.branch_diff_modal = Some(BranchDiffModalState {
        source: DiffPreviewSource::BranchVsTarget,
        current_branch: "feat".into(),
        target_branch: "main".into(),
        files: vec![BranchDiffFileEntry {
            path: "README.md".into(),
            badge: 'M',
            insertions: 1,
            deletions: 0,
            diff_lines: Vec::new(),
        }],
        selected_file: 0,
        focus: BranchDiffFocus::Files,
        diff_scroll_y: 0,
        diff_scroll_x: 0,
        diff_wrap: false,
        total_insertions: 1,
        total_deletions: 0,
        diff_viewport_height: 20,
        diff_viewport_width: 80,
        files_list_state: ListSelection::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    });
    let branch_entries = app.context_palette_entries();
    assert!(
        branch_entries
            .iter()
            .any(|e| e.action == PaletteAction::BranchDiffPreviewMarkdown)
    );

    // Opening preview modal on top of branch_diff_modal prioritizes Markdown Preview palette entries
    app.open_markdown_preview(
        "README.md".into(),
        MarkdownPreviewSource::WorkingTree,
        "# Hello".into(),
    );
    assert!(app.has_modal_open());
    let preview_entries = app.context_palette_entries();
    assert!(
        preview_entries
            .iter()
            .any(|e| e.action == PaletteAction::MarkdownPreviewEdit)
    );
    assert!(
        preview_entries
            .iter()
            .any(|e| e.action == PaletteAction::MarkdownPreviewOpenInApp)
    );
    assert!(
        preview_entries
            .iter()
            .any(|e| e.action == PaletteAction::MarkdownPreviewClose)
    );

    // Closing preview returns to branch_diff_modal
    app.execute_palette_action(PaletteAction::MarkdownPreviewClose);
    assert!(app.markdown_preview_modal.is_none());
    assert!(app.branch_diff_modal.is_some());
}

#[test]
fn markdown_preview_search_find_next_wraps_and_highlights() {
    let mut app = test_app();
    app.open_markdown_preview(
        "README.md".into(),
        MarkdownPreviewSource::WorkingTree,
        "# Alpha\n\nFirst beta line\n\nSecond BETA line".into(),
    );
    let theme = app.settings.theme.clone();
    if let Some(ref mut modal) = app.markdown_preview_modal {
        modal.viewport_height = 2;
        modal.ensure_rendered(80, &theme);
        modal.max_scroll_y = (modal.rendered_lines.len() as u16).saturating_sub(2);
        modal.search_query = "beta".into();
        modal.recompute_search_matches();
        assert_eq!(modal.search_matches.len(), 2);
    }

    // First search jumps to match 1/2
    app.markdown_preview_find_next(false);
    assert_eq!(app.status_msg, "Found \"beta\" (1/2)");

    // Find Next advances to 2/2 and wraps back to 1/2
    app.markdown_preview_find_next(true);
    assert_eq!(app.status_msg, "Found \"beta\" (2/2)");
    app.markdown_preview_find_next(true);
    assert_eq!(app.status_msg, "Found \"beta\" (1/2)");

    // Highlight helper marks matched substring with REVERSED
    let line = StyledLine::raw("First beta line");
    let highlighted = highlight_markdown_line(&line, "BETA", true, &theme);
    assert!(
        highlighted
            .spans
            .iter()
            .any(|s| { s.text == "beta" && s.style.modifiers.contains(TextModifier::REVERSED) })
    );

    // Go to line jumps by source line number and clamps cleanly
    if let Some(ref mut modal) = app.markdown_preview_modal {
        // Source line 3 is "First beta line"
        modal.goto_line(3);
        let landed = modal.rendered_lines[modal.scroll_y as usize].plain_text();
        assert!(landed.contains("First beta line"));
        modal.goto_line(999);
        assert_eq!(modal.scroll_y, modal.max_scroll_y);
        modal.goto_line(0);
        assert_eq!(modal.scroll_y, 0);
    }
}

#[test]
fn markdown_preview_summary_extracts_headings_jumps_and_persists_setting() {
    let md = "# Top Title\n\nIntro\n\n## Section **One**\n\nBody\n\n### Subsection `A`\n\nEnd";
    let theme = Theme::default();
    let (lines, headings) = render_markdown_with_headings(md, 80, true, &theme);
    assert_eq!(headings.len(), 3);
    assert_eq!(headings[0].level, 1);
    assert_eq!(headings[0].title, "Top Title");
    assert_eq!(headings[1].level, 2);
    assert_eq!(headings[1].title, "Section One");
    assert_eq!(headings[2].level, 3);
    assert_eq!(headings[2].title, "Subsection A");
    assert!(headings[0].line_index < headings[1].line_index);
    assert!(headings[1].line_index < headings[2].line_index);
    assert!(headings[2].line_index < lines.len());

    // Setting parses cleanly and persists on toggle
    let parsed = Settings::from_json_str(r#"{ "markdown_preview_summary": false }"#).unwrap();
    assert!(!parsed.markdown_preview_summary);

    let dir =
        std::env::temp_dir().join(format!("micro-ide-md-summary-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let settings_path = dir.join("settings.json");
    std::fs::write(&settings_path, "{}\n").unwrap();

    let mut app = test_app();
    app.settings_path = settings_path.clone();
    app.open_markdown_preview(
        "README.md".into(),
        MarkdownPreviewSource::WorkingTree,
        md.into(),
    );
    if let Some(ref mut modal) = app.markdown_preview_modal {
        assert!(modal.show_summary);
        modal.ensure_rendered(80, &theme);
        modal.max_scroll_y = modal.rendered_lines.len() as u16;
        modal.jump_to_heading(2);
        assert_eq!(modal.selected_heading, 2);
        assert_eq!(modal.scroll_y as usize, modal.headings[2].line_index);

        // Scrolling to the bottom highlights the final heading even when it is below scroll_y
        modal.viewport_height = 6;
        modal.max_scroll_y = modal.rendered_lines.len().saturating_sub(6) as u16;
        modal.scroll_y = modal.max_scroll_y;
        modal.sync_selected_heading_to_scroll();
        assert_eq!(modal.selected_heading, modal.headings.len() - 1);
        modal.scroll_y = 0;
        modal.sync_selected_heading_to_scroll();
        assert_eq!(modal.selected_heading, 0);
    }

    app.toggle_markdown_preview_summary();
    assert!(!app.settings.markdown_preview_summary);
    assert!(
        app.markdown_preview_modal
            .as_ref()
            .is_some_and(|m| !m.show_summary)
    );

    app.toggle_markdown_preview_wrap();
    assert!(!app.settings.markdown_preview_wrap);
    assert!(app.markdown_preview_modal.as_ref().is_some_and(|m| !m.wrap));

    app.toggle_markdown_preview_link_urls();
    assert!(app.settings.markdown_preview_link_urls);
    assert!(
        app.markdown_preview_modal
            .as_ref()
            .is_some_and(|m| m.show_link_urls)
    );

    let saved = std::fs::read_to_string(&settings_path).unwrap();
    assert!(saved.contains("\"markdown_preview_summary\": false"));
    assert!(saved.contains("\"markdown_preview_wrap\": false"));
    assert!(saved.contains("\"markdown_preview_link_urls\": true"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn browse_markdown_files_collects_recursively_and_cycles_three_panes() {
    let dir = std::env::temp_dir().join(format!("micro-ide-md-browse-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("docs/sub")).unwrap();
    std::fs::create_dir_all(dir.join("target")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::fs::write(dir.join("README.md"), "# Root").unwrap();
    std::fs::write(dir.join("docs/GUIDE.md"), "# Guide").unwrap();
    std::fs::write(dir.join("docs/sub/notes.mdx"), "# Notes").unwrap();
    std::fs::write(dir.join("src_code.rs"), "fn main() {}").unwrap();
    std::fs::write(dir.join("target/ignored.md"), "# Ignored").unwrap();
    std::fs::write(dir.join("node_modules/ignored.md"), "# Ignored").unwrap();

    let files = collect_markdown_files_in_dir(&dir);
    assert_eq!(
        files,
        vec!["docs/GUIDE.md", "docs/sub/notes.mdx", "README.md"]
    );

    let mut modal =
        MarkdownPreviewModalState::new_browser(files, "# Root".into(), true, true, false);
    assert!(modal.has_files_pane());
    assert_eq!(modal.focus, MarkdownPreviewFocus::Files);
    modal.cycle_focus(true);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Summary);
    modal.cycle_focus(true);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Content);
    modal.cycle_focus(true);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Files);
    modal.cycle_focus(false);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Content);

    // With summary hidden, cycles only between Files and Content
    modal.show_summary = false;
    modal.focus = MarkdownPreviewFocus::Files;
    modal.cycle_focus(true);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Content);
    modal.cycle_focus(true);
    assert_eq!(modal.focus, MarkdownPreviewFocus::Files);

    // Files context palette prioritizes BrowseMarkdownFiles
    let mut app = test_app();
    app.focus = Focus::Files;
    let entries = app.context_palette_entries();
    assert!(
        entries
            .iter()
            .take(10)
            .any(|e| e.action == PaletteAction::BrowseMarkdownFiles)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn palette_tracks_last_used_action_in_memory_and_pins_it_first() {
    let mut app = test_app();
    app.focus = Focus::Files;

    // Initially no entry is marked as last
    let initial = app.context_palette_entries();
    assert!(initial.iter().all(|e| !e.is_last));

    // Executing a command in the global palette pins it first with [LAST] across panels
    app.execute_palette_action(PaletteAction::ToggleDiffWrap);
    let entries = app.context_palette_entries();
    assert_eq!(entries[0].action, PaletteAction::ToggleDiffWrap);
    assert!(entries[0].is_last);
    assert!(entries[1..].iter().all(|e| !e.is_last));

    app.focus = Focus::History;
    let history_entries = app.context_palette_entries();
    assert_eq!(history_entries[0].action, PaletteAction::ToggleDiffWrap);
    assert!(history_entries[0].is_last);
    assert!(history_entries[1..].iter().all(|e| !e.is_last));

    // Filtering preserves the is_last flag when matching
    app.palette_query = "wrap".into();
    let filtered = app.filtered_context_palette_entries();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].action, PaletteAction::ToggleDiffWrap);
    assert!(filtered[0].is_last);
    app.palette_query.clear();

    // Modal contextual palettes do NOT show the global last and track their own last independently
    app.commit_popup = true;
    let modal_before = app.context_palette_entries();
    assert!(modal_before.iter().all(|e| !e.is_last));
    app.execute_palette_action(PaletteAction::CommitTogglePush);
    let modal_after = app.context_palette_entries();
    assert_eq!(modal_after[0].action, PaletteAction::CommitTogglePush);
    assert!(modal_after[0].is_last);
    assert!(modal_after[1..].iter().all(|e| !e.is_last));

    // Closing the modal preserves the global palette's last (modal action did not overwrite it)
    app.commit_popup = false;
    let global_restored = app.context_palette_entries();
    assert_eq!(global_restored[0].action, PaletteAction::ToggleDiffWrap);
    assert!(global_restored[0].is_last);
    assert!(global_restored[1..].iter().all(|e| !e.is_last));
}

#[test]
fn palette_item_line_with_last_badge_styles_and_aligns_shortcut() {
    let line = format_palette_item_line_with_badge(
        "Diff: Toggle Line Wrap",
        "Ctrl+W",
        true,
        40,
        Color::Cyan,
        Color::DarkGray,
    );
    assert_eq!(line.spans[0].content.as_ref(), "[LAST] ");
    assert_eq!(line.spans[0].style.fg, Some(Color::Cyan));
    assert!(line.spans[0].style.add_modifier.contains(Modifier::BOLD));

    let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(rendered.chars().count(), 40);
    assert!(rendered.starts_with("[LAST] Diff: Toggle Line Wrap"));
    assert!(rendered.ends_with("[ctrl+w]"));

    let no_shortcut = format_palette_item_line_with_badge(
        "Settings: Reload",
        "",
        true,
        30,
        Color::Cyan,
        Color::DarkGray,
    );
    let rendered_no_shortcut: String = no_shortcut
        .spans
        .iter()
        .map(|s| s.content.as_ref())
        .collect();
    assert_eq!(rendered_no_shortcut, "[LAST] Settings: Reload");
}

#[test]
fn agent_auto_launch_is_local_only_in_validation_and_loading() {
    assert!(!Settings::default_json().contains("agent_auto_launch"));

    let local_errs =
        Settings::validate_json_str_for_scope(r#"{ "agent_auto_launch": "Claude" }"#, true);
    assert!(
        local_errs.is_empty(),
        "expected valid local setting, got {local_errs:?}"
    );

    let global_errs =
        Settings::validate_json_str_for_scope(r#"{ "agent_auto_launch": "Claude" }"#, false);
    assert_eq!(global_errs.len(), 1);
    assert!(global_errs[0].message.contains("local"));

    let dir = std::env::temp_dir().join(format!(
        "micro_ide_auto_launch_scope_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let global_path = dir.join("global_settings.json");
    let local_path = dir.join("repo").join(".micro-ide").join("settings.json");
    std::fs::create_dir_all(local_path.parent().unwrap()).unwrap();
    std::fs::write(
        &global_path,
        r#"{ "agent_panel_open": true, "agent_auto_launch": "Claude" }"#,
    )
    .unwrap();
    std::fs::write(&local_path, "{}").unwrap();

    let (loaded_global_only, warn) =
        load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(loaded_global_only.agent_auto_launch, None);
    assert!(
        warn.as_deref()
            .is_some_and(|w| w.contains("agent_auto_launch") && w.contains("[global]")),
        "expected global warning, got {warn:?}"
    );

    std::fs::write(&local_path, r#"{ "agent_auto_launch": "Codex" }"#).unwrap();
    let (loaded_with_local, _) =
        load_settings_with_global_projects(&local_path, &global_path).unwrap();
    assert_eq!(
        loaded_with_local.agent_auto_launch.as_deref(),
        Some("Codex")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_auto_launch_respects_panel_visibility_name_lookup_and_project_switch() {
    let mut app = test_app();
    app.focus = Focus::Term;
    app.agent_panel_open = false;
    app.settings.agent_auto_launch = Some("codex".to_string());

    // Panel hidden -> must NOT launch or open the panel
    assert!(!app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj")), false));
    assert!(!app.agent_panel_open);
    assert_eq!(app.agent_pending_launch, None);
    assert_eq!(app.focus, Focus::Term);

    // Panel open -> queues matching active launcher (case-insensitive) and preserves focus
    app.agent_panel_open = true;
    assert!(app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj")), false));
    assert_eq!(app.agent_pending_launch, Some((2, None)));
    assert_eq!(
        app.agent_pending_launch_cwd,
        Some(PathBuf::from("/tmp/proj"))
    );
    assert_eq!(app.agent_selected_launcher, 2);
    assert_eq!(app.focus, Focus::Term);
    assert_eq!(app.agent_error, None);

    // Unknown name -> reports error and stops running agent when switching projects
    app.agent_pending_launch = None;
    app.agent_active_launcher = Some(0);
    app.settings.agent_auto_launch = Some("DoesNotExist".to_string());
    assert!(!app.maybe_queue_auto_launch_agent(Some(PathBuf::from("/tmp/proj2")), true));
    assert_eq!(app.agent_pending_launch, None);
    assert!(app.agent_pending_stop);
    assert!(
        app.agent_error
            .as_deref()
            .is_some_and(|e| e.contains("DoesNotExist") && e.contains("not found"))
    );

    // Inactive launcher -> reports inactive error
    app.agent_pending_stop = false;
    app.agent_error = None;
    app.settings.agent_launchers[0].active = false;
    app.settings.agent_auto_launch = Some("Claude".to_string());
    assert!(!app.maybe_queue_auto_launch_agent(None, false));
    assert!(
        app.agent_error
            .as_deref()
            .is_some_and(|e| e.contains("Claude") && e.contains("inactive"))
    );

    // Project switch integration: project with auto_launch vs project without auto_launch
    let dir = std::env::temp_dir().join(format!(
        "micro_ide_auto_launch_switch_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let global_path = dir.join("global_settings.json");
    let proj_a = dir.join("proj_a");
    let proj_b = dir.join("proj_b");
    std::fs::create_dir_all(proj_a.join(".micro-ide")).unwrap();
    std::fs::create_dir_all(proj_b.join(".micro-ide")).unwrap();
    std::fs::write(&global_path, r#"{ "agent_panel_open": true }"#).unwrap();
    std::fs::write(
        proj_a.join(".micro-ide").join("settings.json"),
        r#"{ "agent_auto_launch": "Antigravity" }"#,
    )
    .unwrap();
    std::fs::write(proj_b.join(".micro-ide").join("settings.json"), "{}").unwrap();

    let mut switch_app = test_app();
    switch_app.global_settings_path = global_path;
    switch_app.settings_path = proj_b.join(".micro-ide").join("settings.json");

    switch_app.switch_settings_project(&proj_a);
    assert_eq!(switch_app.agent_pending_launch, Some((1, None)));
    assert_eq!(switch_app.agent_pending_launch_cwd, Some(proj_a.clone()));

    // Switching to a project without agent_auto_launch does nothing
    switch_app.agent_pending_launch = None;
    switch_app.agent_pending_launch_cwd = None;
    switch_app.agent_pending_stop = false;
    switch_app.switch_settings_project(&proj_b);
    assert_eq!(switch_app.agent_pending_launch, None);
    assert!(!switch_app.agent_pending_stop);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn agent_auto_launch_status_hint_and_shortcut_persist_locally() {
    let dir = std::env::temp_dir().join(format!(
        "micro_ide_set_auto_launch_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let global_path = dir.join("global_settings.json");
    let local_path = dir.join("repo").join(".micro-ide").join("settings.json");
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    std::fs::write(&global_path, r#"{ "agent_panel_open": true }"#).unwrap();

    let mut app = test_app();
    app.global_settings_path = global_path.clone();
    app.settings_path = local_path.clone();
    app.settings.agent_auto_launch = None;

    let key = app
        .settings
        .shortcuts
        .set_agent_auto_launch
        .primary_display();
    assert!(!key.is_empty());

    // No auto-launch configured -> launch message hints shortcut
    let msg_unset = app.agent_launch_status_msg("Claude", "claude --continue");
    assert!(msg_unset.contains("Launched Claude (claude --continue)"));
    assert!(msg_unset.contains(&format!("{key} to auto-launch next time")));

    // Different agent configured -> launch message hints shortcut
    app.settings.agent_auto_launch = Some("Codex".to_string());
    let msg_diff = app.agent_launch_status_msg("Claude", "claude --continue");
    assert!(msg_diff.contains(&format!("{key} to auto-launch next time")));

    // Same agent configured (case-insensitive) -> hints disabling auto-launch
    app.settings.agent_auto_launch = Some("claude".to_string());
    let msg_same = app.agent_launch_status_msg("Claude", "claude --continue");
    assert!(msg_same.contains("Launched Claude (claude --continue)"));
    assert!(msg_same.contains(&format!("{key} to disable auto-launch")));

    // Saving active agent via shortcut/action writes to local settings only
    app.agent_active_launcher = Some(2); // Codex
    app.set_active_agent_as_auto_launch();
    assert_eq!(app.settings.agent_auto_launch.as_deref(), Some("Codex"));
    assert!(app.status_msg.contains("Codex"));

    let local_raw = std::fs::read_to_string(&local_path).unwrap();
    assert!(local_raw.contains("\"agent_auto_launch\": \"Codex\""));
    let global_raw = std::fs::read_to_string(&global_path).unwrap();
    assert!(!global_raw.contains("agent_auto_launch"));

    // Pressing again on the already auto-launched agent disables auto-launch locally
    app.set_active_agent_as_auto_launch();
    assert_eq!(app.settings.agent_auto_launch, None);
    assert!(app.status_msg.contains("disabled"));
    let local_raw_cleared = std::fs::read_to_string(&local_path).unwrap();
    assert!(local_raw_cleared.contains("\"agent_auto_launch\": null"));

    // Unbound shortcut -> no hint even if different
    app.settings.shortcuts.set_agent_auto_launch =
        ShortcutBinding::parse("none").expect("valid none");
    let msg_unbound = app.agent_launch_status_msg("Claude", "claude --continue");
    assert_eq!(msg_unbound, "Launched Claude (claude --continue)");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn startup_add_project_hint_and_shortcut_persist_globally() {
    let dir = std::env::temp_dir().join(format!(
        "micro_ide_add_project_hint_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let repo_a = dir.join("repo-a");
    let repo_b = dir.join("repo-b");
    let global_path = dir.join("global_settings.json");
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&repo_b).unwrap();
    std::fs::write(&global_path, Settings::default_json()).unwrap();

    let mut app = test_app();
    app.global_settings_path = global_path.clone();
    app.settings_path = global_path.clone();
    app.settings.projects = vec![repo_a.to_string_lossy().to_string()];
    app.local_term_cwd = Some(repo_b.clone());

    let key = app
        .settings
        .shortcuts
        .add_project
        .primary_display()
        .to_string();
    assert_eq!(key, format!("{}+B", ALT_MOD_LABEL));
    assert!(
        app.settings
            .shortcuts
            .add_project
            .matches_crossterm(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT))
    );

    // Already configured project -> no hint
    app.status_msg = "Ready".into();
    assert!(!app.maybe_hint_add_project_for(&repo_a));
    assert_eq!(app.status_msg, "Ready");

    // Unconfigured project with warning/error -> does not clobber existing warning
    app.status_msg = "Settings error: bad json".into();
    assert!(!app.maybe_hint_add_project_for(&repo_b));
    assert_eq!(app.status_msg, "Settings error: bad json");

    // Unconfigured project with Ready status -> shows shortcut hint and activates it
    app.status_msg = "Ready".into();
    assert!(app.maybe_hint_add_project_for(&repo_b));
    assert!(app.status_msg.contains("Not in projects"));
    assert!(app.status_msg.contains(&key));
    assert_eq!(app.active_status_hint(), Some(StatusHintAction::AddProject));

    // Once status_msg changes/clears, the status hint shortcut is no longer active
    app.status_msg.clear();
    assert_eq!(app.active_status_hint(), None);

    // Agent launch status activates SetAgentAutoLaunch hint only while shown
    app.set_agent_launch_status("Claude", "claude --continue");
    assert_eq!(
        app.active_status_hint(),
        Some(StatusHintAction::SetAgentAutoLaunch)
    );
    app.status_msg = "Something else".into();
    assert_eq!(app.active_status_hint(), None);

    // Closing startup Recents modal shows hint when current path is not in projects
    app.status_msg = "Ready".into();
    app.project_modal = Some(ProjectModalState {
        entries: Vec::new(),
        query: String::new(),
        selected: 0,
        mode: ProjectModalMode::List,
        error: None,
        status: None,
        is_recents: true,
    });
    app.close_project_modal();
    assert!(app.project_modal.is_none());
    assert!(app.status_msg.contains(&key));

    // Closing regular (non-recents) Projects modal does not trigger startup hint
    app.status_msg = "Ready".into();
    app.open_project_modal();
    app.close_project_modal();
    assert_eq!(app.status_msg, "Ready");

    // Adding current project persists globally and clears future hints for that path
    app.add_current_project();
    assert!(app.status_msg.contains("Added project"));
    assert!(app.add_project_hint_msg(&repo_b).is_none());
    let global_raw = std::fs::read_to_string(&global_path).unwrap();
    assert!(global_raw.contains("repo-b"));

    // Unbound shortcut -> no hint even for an unconfigured path
    let repo_c = dir.join("repo-c");
    std::fs::create_dir_all(&repo_c).unwrap();
    app.settings.shortcuts.add_project = ShortcutBinding::parse("none").expect("valid none");
    assert!(app.add_project_hint_msg(&repo_c).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn update_semver_comparison_and_header_parsing() {
    use crate::domain::update::{
        is_newer_version, parse_checksum_for_asset, parse_latest_version_from_headers, parse_semver,
    };

    assert!(parse_semver("1.5.2").is_some());
    assert!(parse_semver("v1.5.2").is_some());
    assert!(parse_semver("1.5.2-rc.1").is_some());
    assert!(parse_semver("not-a-version").is_none());

    assert!(is_newer_version("1.5.2", "1.5.3"));
    assert!(is_newer_version("1.5.2", "v1.6.0"));
    assert!(is_newer_version("1.5.2", "2.0.0"));
    assert!(is_newer_version("1.6.0-rc.1", "1.6.0"));
    assert!(!is_newer_version("1.5.2", "1.5.2"));
    assert!(!is_newer_version("1.6.0", "1.5.2"));
    assert!(!is_newer_version("1.6.0", "1.6.0-rc.1"));

    let headers = "HTTP/2 302 \r\ncontent-type: text/html\r\nLocation: https://github.com/hector6872/micro-ide/releases/tag/v1.7.0\r\n\r\n";
    assert_eq!(
        parse_latest_version_from_headers(headers).as_deref(),
        Some("1.7.0")
    );
    assert_eq!(parse_latest_version_from_headers("HTTP/2 200\r\n"), None);

    let sha = "a".repeat(64);
    let checksums = format!(
        "# comment\n{sha}  micro-ide-macos-arm64.tar.gz\n{}  micro-ide-linux-x86_64.tar.gz\n",
        "b".repeat(64)
    );
    assert_eq!(
        parse_checksum_for_asset(&checksums, "micro-ide-macos-arm64.tar.gz").as_deref(),
        Some(sha.as_str())
    );
    assert_eq!(
        parse_checksum_for_asset(&checksums, "micro-ide-windows-x86_64.zip"),
        None
    );
}

#[test]
fn update_cache_roundtrip_and_dismiss() {
    use crate::domain::update::{
        UpdateCache, UpdateCheckOutcome, check_for_updates, dismiss_update_version,
        load_update_cache, save_update_cache, unix_now_secs,
    };

    let dir = std::env::temp_dir().join(format!("micro_ide_update_cache_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cache_path = dir.join("update-check.json");

    let now = unix_now_secs();
    save_update_cache(
        &cache_path,
        &UpdateCache {
            checked_at: now,
            latest_version: "9.9.9".to_string(),
            dismissed_version: None,
        },
    )
    .expect("save cache");

    let loaded = load_update_cache(&cache_path).expect("load cache");
    assert_eq!(loaded.latest_version, "9.9.9");
    assert_eq!(loaded.dismissed_version, None);

    // Fresh cache returns UpdateAvailable without hitting the network
    let outcome = check_for_updates(&cache_path, "1.5.2", false);
    assert_eq!(
        outcome,
        UpdateCheckOutcome::UpdateAvailable {
            current: "1.5.2".to_string(),
            latest: "9.9.9".to_string(),
            dismissed: false,
        }
    );

    // Dismissing version persists and marks subsequent cached checks as dismissed
    dismiss_update_version(&cache_path, "9.9.9").expect("dismiss");
    let outcome2 = check_for_updates(&cache_path, "1.5.2", false);
    assert_eq!(
        outcome2,
        UpdateCheckOutcome::UpdateAvailable {
            current: "1.5.2".to_string(),
            latest: "9.9.9".to_string(),
            dismissed: true,
        }
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn update_install_kind_and_cli_parsing() {
    use crate::domain::cli::{CliCommand, parse_cli_args};
    use crate::domain::update::{InstallKind, detect_install_kind};

    assert_eq!(
        detect_install_kind(Path::new("/Users/dev/micro-ide/target/release/micro-ide")),
        InstallKind::CargoBuild
    );
    assert_eq!(
        detect_install_kind(Path::new(
            "/opt/homebrew/Cellar/micro-ide/1.5.2/bin/micro-ide"
        )),
        InstallKind::Homebrew
    );
    assert_eq!(
        detect_install_kind(Path::new("/usr/local/bin/micro-ide")),
        InstallKind::Standalone
    );
    assert_eq!(
        detect_install_kind(Path::new("/Users/dev/bin/micro-ide")),
        InstallKind::Standalone
    );

    assert_eq!(
        parse_cli_args(["--check-update"]).unwrap().command,
        CliCommand::CheckUpdate
    );
    assert_eq!(
        parse_cli_args(["--update"]).unwrap().command,
        CliCommand::Update
    );
    assert_eq!(
        parse_cli_args(["update"]).unwrap().command,
        CliCommand::Update
    );
}

#[test]
fn check_for_updates_setting_and_app_modal_flow() {
    use crate::domain::update::UpdateCheckOutcome;

    let def = Settings::default();
    assert!(def.check_for_updates);
    let disabled = Settings::from_json_str(r#"{ "check_for_updates": false }"#).unwrap();
    assert!(!disabled.check_for_updates);
    assert!(Settings::from_json_str(r#"{ "check_for_updates": "yes" }"#).is_err());

    let dir = std::env::temp_dir().join(format!("micro_ide_update_app_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut app = test_app();
    app.global_settings_path = dir.join("settings.json");

    // Auto check with dismissed update does not show badge
    app.apply_update_check_outcome(
        UpdateCheckOutcome::UpdateAvailable {
            current: "1.5.2".to_string(),
            latest: "9.9.9".to_string(),
            dismissed: true,
        },
        false,
    );
    assert_eq!(app.available_update, None);
    assert!(app.update_modal.is_none());

    // Auto check with non-dismissed update shows badge without forcing modal
    app.apply_update_check_outcome(
        UpdateCheckOutcome::UpdateAvailable {
            current: "1.5.2".to_string(),
            latest: "9.9.9".to_string(),
            dismissed: false,
        },
        false,
    );
    assert_eq!(app.available_update.as_deref(), Some("9.9.9"));
    assert!(app.update_modal.is_none());

    // Opening modal and dismissing clears badge and closes modal
    app.open_update_modal();
    assert!(app.update_modal.is_some());
    assert!(app.has_modal_open());
    app.dismiss_available_update();
    assert!(app.update_modal.is_none());
    assert!(app.available_update.is_none());

    // Manual check opens modal even if previously dismissed
    app.apply_update_check_outcome(
        UpdateCheckOutcome::UpdateAvailable {
            current: "1.5.2".to_string(),
            latest: "9.9.9".to_string(),
            dismissed: true,
        },
        true,
    );
    assert_eq!(app.available_update.as_deref(), Some("9.9.9"));
    assert!(app.update_modal.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}
