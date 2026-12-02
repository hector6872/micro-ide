use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers,
        MouseButton, MouseEventKind,
    },
    execute,
};
use git2::{DiffFormat, IndexAddOption, Repository};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Padding, Paragraph},
};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};
use tui_term::widget::PseudoTerminal;
use vt100::Parser;

fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
    }
}

fn shell_display_name(shell_path: &str) -> String {
    Path::new(shell_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(shell_path)
        .to_string()
}

#[derive(PartialEq, Clone, Copy)]
enum Focus {
    Files,
    History,
    Diff,
    Term,
}

#[derive(Clone, Copy)]
enum PaletteAction {
    CommitAll,
    GitPush,
    GitPull,
    GitRefresh,
    EditSelected,
    FocusFiles,
    FocusHistory,
    FocusDiff,
    FocusTerm,
    ToggleMouse,
    EditSettings,
    ReloadSettings,
    Quit,
}

struct PaletteItem {
    label: &'static str,
    shortcut: &'static str,
    action: PaletteAction,
}

const MOD_KEY: &str = "Ctrl";
const PANEL_SHORTCUT: &str = "Ctrl+J/K, F5/F6";

const PALETTE_ITEMS: &[PaletteItem] = &[
    PaletteItem {
        label: "Git: Commit All",
        shortcut: "F2",
        action: PaletteAction::CommitAll,
    },
    PaletteItem {
        label: "Git: Push",
        shortcut: "F3",
        action: PaletteAction::GitPush,
    },
    PaletteItem {
        label: "Git: Pull",
        shortcut: "F4",
        action: PaletteAction::GitPull,
    },
    PaletteItem {
        label: "Git: Refresh",
        shortcut: "r",
        action: PaletteAction::GitRefresh,
    },
    PaletteItem {
        label: "File: Edit Selected",
        shortcut: "Enter",
        action: PaletteAction::EditSelected,
    },
    PaletteItem {
        label: "View: Focus Files",
        shortcut: PANEL_SHORTCUT,
        action: PaletteAction::FocusFiles,
    },
    PaletteItem {
        label: "View: Focus History",
        shortcut: PANEL_SHORTCUT,
        action: PaletteAction::FocusHistory,
    },
    PaletteItem {
        label: "View: Focus Diff",
        shortcut: PANEL_SHORTCUT,
        action: PaletteAction::FocusDiff,
    },
    PaletteItem {
        label: "View: Focus Terminal",
        shortcut: PANEL_SHORTCUT,
        action: PaletteAction::FocusTerm,
    },
    PaletteItem {
        label: "View: Toggle Mouse Capture",
        shortcut: "F7",
        action: PaletteAction::ToggleMouse,
    },
    PaletteItem {
        label: "Settings: Edit (settings.json)",
        shortcut: "Ctrl+,",
        action: PaletteAction::EditSettings,
    },
    PaletteItem {
        label: "Settings: Reload",
        shortcut: "F8",
        action: PaletteAction::ReloadSettings,
    },
    PaletteItem {
        label: "App: Quit",
        shortcut: "Ctrl+Q",
        action: PaletteAction::Quit,
    },
];

fn filtered_palette_items(query: &str) -> Vec<&'static PaletteItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return PALETTE_ITEMS.iter().collect();
    }
    PALETTE_ITEMS
        .iter()
        .filter(|item| item.label.to_lowercase().contains(&q))
        .collect()
}

#[derive(Clone)]
struct Settings {
    accent_color: Color,
    palette_color: Color,
    divider_color: Color,
    status_color: Color,
    diff_add_color: Color,
    diff_del_color: Color,
    diff_hunk_color: Color,
    top_height_percent: u16,
    sidebar_width_percent: u16,
    files_height_percent: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accent_color: Color::Yellow,
            palette_color: Color::Cyan,
            divider_color: Color::DarkGray,
            status_color: Color::Gray,
            diff_add_color: Color::Green,
            diff_del_color: Color::Red,
            diff_hunk_color: Color::Cyan,
            top_height_percent: 65,
            sidebar_width_percent: 32,
            files_height_percent: 45,
        }
    }
}

impl Settings {
    fn default_json() -> &'static str {
        r#"{
  "accent_color": "yellow",
  "palette_color": "cyan",
  "divider_color": "darkgray",
  "status_color": "gray",
  "diff_add_color": "green",
  "diff_del_color": "red",
  "diff_hunk_color": "cyan",
  "top_height_percent": 65,
  "sidebar_width_percent": 32,
  "files_height_percent": 45
}
"#
    }

    fn from_json_str(raw: &str) -> Result<Self, String> {
        let mut s = Self::default();
        let trimmed = raw.trim();
        let inner = trimmed
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| "Expected JSON object".to_string())?;

        for line in inner.split(',') {
            let entry = line.trim();
            if entry.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = entry
                .split_once(':')
                .ok_or_else(|| format!("Invalid entry: {entry}"))?;
            let key = unquote_json(k_raw.trim())?;
            let val = v_raw.trim();

            match key {
                "accent_color" => s.accent_color = parse_color(unquote_json(val)?)?,
                "palette_color" => s.palette_color = parse_color(unquote_json(val)?)?,
                "divider_color" => s.divider_color = parse_color(unquote_json(val)?)?,
                "status_color" => s.status_color = parse_color(unquote_json(val)?)?,
                "diff_add_color" => s.diff_add_color = parse_color(unquote_json(val)?)?,
                "diff_del_color" => s.diff_del_color = parse_color(unquote_json(val)?)?,
                "diff_hunk_color" => s.diff_hunk_color = parse_color(unquote_json(val)?)?,
                "top_height_percent" => {
                    s.top_height_percent = parse_percent(val, "top_height_percent")?;
                }
                "sidebar_width_percent" => {
                    s.sidebar_width_percent = parse_percent(val, "sidebar_width_percent")?;
                }
                "files_height_percent" => {
                    s.files_height_percent = parse_percent(val, "files_height_percent")?;
                }
                _ => {}
            }
        }
        Ok(s)
    }
}

fn unquote_json(s: &str) -> Result<&str, String> {
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| format!("Expected quoted string: {s}"))
}

fn parse_percent(val: &str, name: &str) -> Result<u16, String> {
    let n: u16 = val
        .parse()
        .map_err(|_| format!("Invalid number for {name}: {val}"))?;
    Ok(n.clamp(20, 80))
}

fn parse_color(spec: &str) -> Result<Color, String> {
    let s = spec.trim().to_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            return Ok(Color::Rgb(r, g, b));
        }
        return Err(format!("Expected #RRGGBB hex color: {spec}"));
    }
    if let Ok(idx) = s.parse::<u8>() {
        return Ok(Color::Indexed(idx));
    }
    match s.as_str() {
        "black" => Ok(Color::Black),
        "red" => Ok(Color::Red),
        "green" => Ok(Color::Green),
        "yellow" => Ok(Color::Yellow),
        "blue" => Ok(Color::Blue),
        "magenta" => Ok(Color::Magenta),
        "cyan" => Ok(Color::Cyan),
        "gray" | "grey" => Ok(Color::Gray),
        "darkgray" | "darkgrey" | "dark_gray" => Ok(Color::DarkGray),
        "lightred" | "light_red" => Ok(Color::LightRed),
        "lightgreen" | "light_green" => Ok(Color::LightGreen),
        "lightyellow" | "light_yellow" => Ok(Color::LightYellow),
        "lightblue" | "light_blue" => Ok(Color::LightBlue),
        "lightmagenta" | "light_magenta" => Ok(Color::LightMagenta),
        "lightcyan" | "light_cyan" => Ok(Color::LightCyan),
        "white" => Ok(Color::White),
        "reset" | "default" => Ok(Color::Reset),
        _ => Err(format!("Unknown color: {spec}")),
    }
}

fn settings_file_path() -> PathBuf {
    let local = PathBuf::from(".micro-ide/settings.json");
    if local.exists() {
        return local;
    }
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata).join("micro-ide").join("settings.json");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("micro-ide")
            .join("settings.json");
    }
    local
}

fn ensure_settings_file(path: &Path) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, Settings::default_json());
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

struct App {
    files: Vec<String>,
    selected_file: usize,
    diff_lines: Vec<Line<'static>>,
    history: Vec<String>,
    focus: Focus,
    status_msg: String,
    commit_popup: bool,
    commit_msg: String,
    editing_file: Option<String>,
    editor_buf: String,
    diff_scroll: u16,
    palette_open: bool,
    palette_query: String,
    palette_selected: usize,
    mouse_enabled: bool,
    should_quit: bool,
    settings: Settings,
    settings_path: PathBuf,
    settings_mtime: Option<SystemTime>,
}

impl App {
    fn new() -> Self {
        let settings_path = settings_file_path();
        ensure_settings_file(&settings_path);
        let settings_mtime = file_mtime(&settings_path);
        let (settings, init_status) = match fs::read_to_string(&settings_path)
            .map_err(|e| e.to_string())
            .and_then(|raw| Settings::from_json_str(&raw))
        {
            Ok(s) => (
                s,
                format!("Ready | {MOD_KEY}+J/K or F5/F6: switch panel | F7: mouse | F8: reload settings"),
            ),
            Err(e) => (
                Settings::default(),
                format!("Settings error (using defaults): {e}"),
            ),
        };

        let mut app = Self {
            files: Vec::new(),
            selected_file: 0,
            diff_lines: Vec::new(),
            history: Vec::new(),
            focus: Focus::Files,
            status_msg: init_status,
            commit_popup: false,
            commit_msg: String::new(),
            editing_file: None,
            editor_buf: String::new(),
            diff_scroll: 0,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            mouse_enabled: true,
            should_quit: false,
            settings,
            settings_path,
            settings_mtime,
        };
        app.refresh_git();
        app
    }

    fn reload_settings(&mut self) {
        self.settings_path = settings_file_path();
        ensure_settings_file(&self.settings_path);
        self.settings_mtime = file_mtime(&self.settings_path);
        match fs::read_to_string(&self.settings_path)
            .map_err(|e| e.to_string())
            .and_then(|raw| Settings::from_json_str(&raw))
        {
            Ok(s) => {
                self.settings = s;
                self.diff_lines = get_git_diff(&self.settings);
                self.status_msg = format!("Settings reloaded ({})", self.settings_path.display());
            }
            Err(e) => {
                self.status_msg = format!("Settings error: {e}");
            }
        }
    }

    fn check_settings_reload(&mut self) {
        let current = file_mtime(&self.settings_path);
        if current.is_some() && current != self.settings_mtime {
            self.reload_settings();
        }
    }

    fn open_settings_editor(&mut self) {
        self.settings_path = settings_file_path();
        ensure_settings_file(&self.settings_path);
        let path_str = self.settings_path.to_string_lossy().to_string();
        self.editor_buf = fs::read_to_string(&self.settings_path)
            .unwrap_or_else(|_| Settings::default_json().to_string())
            .replace("\r\n", "\n");
        self.editing_file = Some(path_str);
    }

    fn toggle_mouse(&mut self) {
        self.mouse_enabled = !self.mouse_enabled;
        if self.mouse_enabled {
            let _ = execute!(std::io::stdout(), EnableMouseCapture);
            self.status_msg = "Mouse capture: ON (F7 to disable for text selection)".into();
        } else {
            let _ = execute!(std::io::stdout(), DisableMouseCapture);
            self.status_msg = "Mouse capture: OFF (native text selection enabled, F7 to re-enable)".into();
        }
    }

    fn execute_palette_action(&mut self, action: PaletteAction) {
        match action {
            PaletteAction::CommitAll => self.commit_popup = true,
            PaletteAction::GitPush => self.run_git_cmd(&["push"]),
            PaletteAction::GitPull => self.run_git_cmd(&["pull"]),
            PaletteAction::GitRefresh => self.refresh_git(),
            PaletteAction::EditSelected => {
                if let Some(path) = self.files.get(self.selected_file).cloned() {
                    self.editor_buf = fs::read_to_string(&path)
                        .unwrap_or_default()
                        .replace("\r\n", "\n");
                    self.editing_file = Some(path);
                } else {
                    self.status_msg = "No modified file selected".into();
                }
            }
            PaletteAction::FocusFiles => self.focus = Focus::Files,
            PaletteAction::FocusHistory => self.focus = Focus::History,
            PaletteAction::FocusDiff => self.focus = Focus::Diff,
            PaletteAction::FocusTerm => self.focus = Focus::Term,
            PaletteAction::ToggleMouse => self.toggle_mouse(),
            PaletteAction::EditSettings => self.open_settings_editor(),
            PaletteAction::ReloadSettings => self.reload_settings(),
            PaletteAction::Quit => self.should_quit = true,
        }
    }

    fn focus_prev(&mut self) {
        self.focus = match self.focus {
            Focus::Files => Focus::Term,
            Focus::History => Focus::Files,
            Focus::Diff => Focus::History,
            Focus::Term => Focus::Diff,
        };
    }

    fn focus_next(&mut self) {
        self.focus = match self.focus {
            Focus::Files => Focus::History,
            Focus::History => Focus::Diff,
            Focus::Diff => Focus::Term,
            Focus::Term => Focus::Files,
        };
    }

    fn refresh_git(&mut self) {
        self.refresh_git_with_scroll(true);
    }

    fn refresh_git_auto(&mut self) {
        self.refresh_git_with_scroll(false);
    }

    fn refresh_git_with_scroll(&mut self, reset_scroll: bool) {
        self.files = get_modified_files();
        if self.selected_file >= self.files.len() {
            self.selected_file = self.files.len().saturating_sub(1);
        }
        self.diff_lines = get_git_diff(&self.settings);
        self.history = get_git_history();
        if reset_scroll {
            self.diff_scroll = 0;
        } else {
            let max_scroll = u16::try_from(self.diff_lines.len().saturating_sub(1)).unwrap_or(u16::MAX);
            self.diff_scroll = self.diff_scroll.min(max_scroll);
        }
    }

    fn git_commit_all(&mut self) {
        let res = (|| -> Result<String, git2::Error> {
            let repo = Repository::open(".")?;
            let mut index = repo.index()?;
            index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
            index.write()?;
            let tree_id = index.write_tree()?;
            let tree = repo.find_tree(tree_id)?;
            let sig = repo.signature()?;
            let parent = repo.head()?.peel_to_commit()?;
            let oid = repo.commit(Some("HEAD"), &sig, &sig, &self.commit_msg, &tree, &[&parent])?;
            Ok(oid.to_string()[..7].to_string())
        })();

        match res {
            Ok(hash) => {
                self.status_msg = format!("Commit {hash} created");
                self.commit_msg.clear();
                self.refresh_git();
            }
            Err(e) => self.status_msg = format!("Commit error: {}", e.message()),
        }
    }

    fn run_git_cmd(&mut self, args: &[&str]) {
        self.status_msg = format!("Running git {}...", args.join(" "));
        match Command::new("git").args(args).output() {
            Ok(out) if out.status.success() => {
                self.status_msg = format!("git {} OK", args.join(" "));
                self.refresh_git();
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                self.status_msg = format!("Error: {}", err.lines().next().unwrap_or("failed"));
            }
            Err(e) => self.status_msg = format!("Error: {e}"),
        }
    }
}

fn get_modified_files() -> Vec<String> {
    let Ok(repo) = Repository::open(".") else {
        return vec![];
    };
    let Ok(statuses) = repo.statuses(None) else {
        return vec![];
    };
    statuses
        .iter()
        .filter_map(|entry| entry.path().map(String::from))
        .collect()
}

fn get_git_diff(settings: &Settings) -> Vec<Line<'static>> {
    let Ok(repo) = Repository::open(".") else {
        return vec![Line::from("Not a Git repository")];
    };
    let Ok(diff) = repo.diff_index_to_workdir(None, None) else {
        return vec![Line::from("No changes")];
    };
    let mut lines = Vec::new();
    let _ = diff.print(DiffFormat::Patch, |_, _, line| {
        let text = String::from_utf8_lossy(line.content()).trim_end().to_string();
        let color = match line.origin() {
            '+' => settings.diff_add_color,
            '-' => settings.diff_del_color,
            '@' => settings.diff_hunk_color,
            _ => Color::Reset,
        };
        lines.push(Line::from(Span::styled(
            format!("{}{}", line.origin(), text),
            Style::default().fg(color),
        )));
        true
    });
    if lines.is_empty() {
        lines.push(Line::from("Clean working tree"));
    }
    lines
}

fn get_git_history() -> Vec<String> {
    let Ok(repo) = Repository::open(".") else {
        return vec![];
    };
    let Ok(mut revwalk) = repo.revwalk() else {
        return vec![];
    };
    let _ = revwalk.push_head();
    revwalk
        .take(25)
        .filter_map(|oid| {
            let commit = repo.find_commit(oid.ok()?).ok()?;
            let hash = &commit.id().to_string()[..7];
            let msg = commit.summary().unwrap_or("");
            Some(format!("{hash} {msg}"))
        })
        .collect()
}

fn split_panel_with_header(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    hint: Option<&str>,
    active: bool,
    accent: Color,
) -> Rect {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Fill(1)])
        .split(area);

    let mut spans = if active {
        vec![
            Span::styled(
                "▶ ",
                Style::default()
                    .fg(accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(accent)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ),
        ]
    } else {
        vec![
            Span::raw("  "),
            Span::styled(title, Style::default().add_modifier(Modifier::DIM)),
        ]
    };

    if let Some(h) = hint {
        spans.push(Span::styled(
            format!("  {h}"),
            Style::default().add_modifier(Modifier::DIM),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);
    chunks[1]
}

fn popup_block<'a>(title: &'a str, hint: Option<&'a str>, accent: Color) -> Block<'a> {
    let mut spans = vec![
        Span::styled(
            "▶ ",
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::REVERSED | Modifier::BOLD),
        ),
    ];
    if let Some(h) = hint {
        spans.push(Span::styled(
            format!("  {h}"),
            Style::default().add_modifier(Modifier::DIM),
        ));
    }
    Block::default()
        .title(Line::from(spans))
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_style(Style::default().fg(accent))
        .padding(Padding::new(2, 2, 1, 0))
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

fn is_relevant_path(path: &Path) -> bool {
    let mut components = path.components().map(|c| c.as_os_str());
    let mut in_git = false;
    let mut after_git: Vec<&std::ffi::OsStr> = Vec::new();

    for comp in &mut components {
        if in_git {
            after_git.push(comp);
        } else if comp == "target" || comp == "node_modules" || comp == ".DS_Store" {
            return false;
        } else if comp == ".git" {
            in_git = true;
        }
    }

    if !in_git {
        return true;
    }

    match after_git.first().and_then(|s| s.to_str()) {
        Some("index" | "HEAD" | "MERGE_HEAD" | "refs") => true,
        _ => false,
    }
}

fn is_relevant_git_event(event: &notify::Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|p| is_relevant_path(p))
}

fn start_git_watcher() -> Option<(RecommendedWatcher, Arc<AtomicBool>)> {
    let dirty = Arc::new(AtomicBool::new(false));
    let dirty_clone = Arc::clone(&dirty);

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
            if is_relevant_git_event(&event) {
                dirty_clone.store(true, Ordering::Relaxed);
            }
        }
    })
    .ok()?;

    watcher
        .watch(Path::new("."), RecursiveMode::Recursive)
        .ok()?;
    Some((watcher, dirty))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = App::new();

    // Start PTY with the system's default shell
    let shell_cmd = default_shell();
    let shell_name = shell_display_name(&shell_cmd);
    let pty_system = native_pty_system();
    let mut term_size = (12u16, 120u16);
    let portable_pty::PtyPair { master, slave } = pty_system.openpty(PtySize {
        rows: term_size.0,
        cols: term_size.1,
        pixel_width: 0,
        pixel_height: 0,
    })?;
    let mut cmd = CommandBuilder::new(&shell_cmd);
    cmd.cwd(std::env::current_dir()?);
    let mut child = slave.spawn_command(cmd)?;
    drop(slave);

    let mut reader = master.try_clone_reader()?;
    let mut writer = master.take_writer()?;
    let parser = Arc::new(Mutex::new(Parser::new(term_size.0, term_size.1, 0)));
    let parser_clone = Arc::clone(&parser);

    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            parser_clone.lock().unwrap().process(&buf[..n]);
        }
    });

    let git_watcher = start_git_watcher();
    let mut pending_git_refresh: Option<Instant> = None;

    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let mut files_area = Rect::default();
    let mut history_area = Rect::default();
    let mut diff_area = Rect::default();
    let mut term_area = Rect::default();
    let mut last_settings_check = Instant::now();
    loop {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        if last_settings_check.elapsed() >= Duration::from_millis(500) {
            last_settings_check = Instant::now();
            app.check_settings_reload();
        }
        if let Some((_, ref dirty)) = git_watcher {
            if dirty.swap(false, Ordering::Relaxed) {
                pending_git_refresh = Some(Instant::now());
            }
            if let Some(since) = pending_git_refresh {
                if since.elapsed() >= Duration::from_millis(200) {
                    pending_git_refresh = None;
                    app.refresh_git_auto();
                }
            }
        }

        terminal.draw(|f| {
            let main_rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(app.settings.top_height_percent), // Top area: Files + History + Diff
                    Constraint::Fill(1),                                     // Bottom terminal
                    Constraint::Length(1),                                   // Bottom status & shortcuts bar
                ])
                .split(f.area());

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
                .border_style(Style::default().fg(app.settings.divider_color))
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
            term_area = main_rows[1];

            // Modified files panel
            let files_body = split_panel_with_header(
                f,
                left_rows[0],
                "FILES",
                Some("Enter: edit"),
                app.focus == Focus::Files,
                app.settings.accent_color,
            );
            let file_items: Vec<ListItem> = if app.files.is_empty() {
                vec![ListItem::new(Span::styled(
                    "  (No changes)",
                    Style::default().fg(Color::DarkGray),
                ))]
            } else {
                app.files.iter().map(|p| ListItem::new(p.as_str())).collect()
            };
            let files_widget = List::new(file_items)
                .highlight_style(if app.focus == Focus::Files {
                    Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::BOLD)
                })
                .highlight_symbol("› ");
            let mut list_state = ListState::default();
            if !app.files.is_empty() {
                list_state.select(Some(app.selected_file));
            }
            f.render_stateful_widget(files_widget, files_body, &mut list_state);

            // History panel
            let history_body = split_panel_with_header(
                f,
                left_rows[2],
                "HISTORY",
                None,
                app.focus == Focus::History,
                app.settings.accent_color,
            );
            let history_items: Vec<ListItem> = app
                .history
                .iter()
                .map(|h| {
                    ListItem::new(Span::styled(
                        h.as_str(),
                        Style::default().fg(app.settings.status_color),
                    ))
                })
                .collect();
            let history_widget = List::new(history_items);
            f.render_widget(history_widget, history_body);

            // Git Diff panel
            let diff_body = split_panel_with_header(
                f,
                diff_inner,
                "GIT DIFF",
                Some("↑/↓ scroll"),
                app.focus == Focus::Diff,
                app.settings.accent_color,
            );
            let diff_widget =
                Paragraph::new(app.diff_lines.clone()).scroll((app.diff_scroll, 0));
            f.render_widget(diff_widget, diff_body);

            // 2. Integrated terminal (single top divider + header)
            let term_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(app.settings.divider_color))
                .padding(Padding::horizontal(1));
            let term_inner = term_block.inner(main_rows[1]);
            f.render_widget(term_block, main_rows[1]);

            let term_title = format!("TERMINAL · {shell_name}");
            let term_body = split_panel_with_header(
                f,
                term_inner,
                &term_title,
                None,
                app.focus == Focus::Term,
                app.settings.accent_color,
            );

            let inner_rows = term_body.height.max(1);
            let inner_cols = term_body.width.max(1);
            if (inner_rows, inner_cols) != term_size {
                term_size = (inner_rows, inner_cols);
                let _ = master.resize(PtySize {
                    rows: inner_rows,
                    cols: inner_cols,
                    pixel_width: 0,
                    pixel_height: 0,
                });
                parser.lock().unwrap().screen_mut().set_size(inner_rows, inner_cols);
            }
            let screen = parser.lock().unwrap();
            let term_widget = PseudoTerminal::new(screen.screen());
            f.render_widget(term_widget, term_body);

            // 3. Borderless bottom status & shortcuts bar
            let status_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
                .split(main_rows[2]);

            let status_left = Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    app.status_msg.as_str(),
                    Style::default().fg(app.settings.status_color),
                ),
            ]));
            f.render_widget(status_left, status_cols[0]);

            let shortcuts = Paragraph::new(Line::from(vec![
                Span::styled(
                    format!("{MOD_KEY}+P"),
                    Style::default().fg(app.settings.status_color),
                ),
                Span::styled(" Palette  ·  ", Style::default().add_modifier(Modifier::DIM)),
                Span::styled(
                    format!("{MOD_KEY}+J/K"),
                    Style::default().fg(app.settings.status_color),
                ),
                Span::styled(" Panels  ·  ", Style::default().add_modifier(Modifier::DIM)),
                Span::styled("F2", Style::default().fg(app.settings.status_color)),
                Span::styled(" Commit  ·  ", Style::default().add_modifier(Modifier::DIM)),
                Span::styled("F8", Style::default().fg(app.settings.status_color)),
                Span::styled(" Reload  ·  ", Style::default().add_modifier(Modifier::DIM)),
                Span::styled("Ctrl+Q", Style::default().fg(app.settings.status_color)),
                Span::styled(" Quit ", Style::default().add_modifier(Modifier::DIM)),
            ]))
            .alignment(Alignment::Right);
            f.render_widget(shortcuts, status_cols[1]);

            // Floating quick editor popup
            if let Some(ref path) = app.editing_file {
                let area = centered_rect(75, 70, f.area());
                f.render_widget(Clear, area);
                let title = format!("EDITING · {path}");
                let editor = Paragraph::new(app.editor_buf.as_str()).block(popup_block(
                    &title,
                    Some("Ctrl+S: save & close | Esc: cancel"),
                    app.settings.accent_color,
                ));
                f.render_widget(editor, area);
            }

            // Commit popup
            if app.commit_popup {
                let area = centered_rect(50, 15, f.area());
                f.render_widget(Clear, area);
                let input = Paragraph::new(app.commit_msg.as_str()).block(popup_block(
                    "COMMIT MESSAGE",
                    Some("Enter: confirm | Esc: cancel"),
                    app.settings.accent_color,
                ));
                f.render_widget(input, area);
            }

            // Command palette popup
            if app.palette_open {
                let area = centered_rect(55, 45, f.area());
                f.render_widget(Clear, area);

                let block = popup_block(
                    "COMMAND PALETTE",
                    Some("Enter: run | Esc: close"),
                    app.settings.palette_color,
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
                            .fg(app.settings.palette_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(app.palette_query.as_str()),
                ]))
                .block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(app.settings.divider_color)),
                );
                f.render_widget(query_widget, chunks[0]);

                let matches = filtered_palette_items(&app.palette_query);
                let items: Vec<ListItem> = if matches.is_empty() {
                    vec![ListItem::new(Span::styled(
                        "  (No matching commands)",
                        Style::default().fg(Color::DarkGray),
                    ))]
                } else {
                    matches
                        .iter()
                        .map(|item| {
                            ListItem::new(Line::from(vec![
                                Span::raw(format!("{} ", item.label)),
                                Span::styled(
                                    format!("[{}]", item.shortcut),
                                    Style::default().fg(Color::DarkGray),
                                ),
                            ]))
                        })
                        .collect()
                };
                let list = List::new(items)
                    .highlight_style(
                        Style::default()
                            .bg(Color::DarkGray)
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    )
                    .highlight_symbol("› ");
                let mut state = ListState::default();
                if !matches.is_empty() {
                    state.select(Some(app.palette_selected.min(matches.len() - 1)));
                }
                f.render_stateful_widget(list, chunks[1], &mut state);
            }
        })?;

        if event::poll(Duration::from_millis(30))? {
            match event::read()? {
                Event::Mouse(mouse) => {
                    if app.editing_file.is_none() && !app.commit_popup && !app.palette_open {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                if files_area.contains(pos) {
                                    app.focus = Focus::Files;
                                    if mouse.row > files_area.y && mouse.row < files_area.bottom() {
                                        let idx = (mouse.row - files_area.y - 1) as usize;
                                        if idx < app.files.len() {
                                            app.selected_file = idx;
                                        }
                                    }
                                } else if history_area.contains(pos) {
                                    app.focus = Focus::History;
                                } else if diff_area.contains(pos) {
                                    app.focus = Focus::Diff;
                                } else if term_area.contains(pos) {
                                    app.focus = Focus::Term;
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                #[cfg(target_os = "macos")]
                                {
                                    app.status_msg =
                                        "Tip: hold Fn (or Option/Shift) + drag to select/copy text"
                                            .into();
                                }
                                #[cfg(not(target_os = "macos"))]
                                {
                                    app.status_msg =
                                        "Tip: hold Shift + drag to select/copy text".into();
                                }
                            }
                            MouseEventKind::ScrollUp => {
                                if diff_area.contains(pos) {
                                    app.diff_scroll = app.diff_scroll.saturating_sub(3);
                                } else if files_area.contains(pos) && !app.files.is_empty() {
                                    app.selected_file = app.selected_file.saturating_sub(1);
                                }
                            }
                            MouseEventKind::ScrollDown => {
                                if diff_area.contains(pos) {
                                    app.diff_scroll = app.diff_scroll.saturating_add(3);
                                } else if files_area.contains(pos) && !app.files.is_empty() {
                                    app.selected_file =
                                        (app.selected_file + 1).min(app.files.len() - 1);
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
                // 1. If the floating editor is open
                if let Some(path) = app.editing_file.clone() {
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('s')
                    {
                        let _ = fs::write(&path, &app.editor_buf);
                        app.editing_file = None;
                        if Path::new(&path) == app.settings_path {
                            app.reload_settings();
                        } else {
                            app.refresh_git();
                            app.status_msg = format!("{path} saved");
                        }
                    } else {
                        match key.code {
                            KeyCode::Esc => {
                                app.editing_file = None;
                                app.status_msg = "Edit canceled".into();
                            }
                            KeyCode::Char(c) => app.editor_buf.push(c),
                            KeyCode::Enter => app.editor_buf.push('\n'),
                            KeyCode::Backspace => {
                                app.editor_buf.pop();
                            }
                            _ => {}
                        }
                    }
                    continue;
                }

                // 2. If the commit popup is open
                if app.commit_popup {
                    match key.code {
                        KeyCode::Enter => {
                            app.commit_popup = false;
                            if !app.commit_msg.trim().is_empty() {
                                app.git_commit_all();
                            }
                        }
                        KeyCode::Esc => {
                            app.commit_popup = false;
                            app.commit_msg.clear();
                        }
                        KeyCode::Char(c) => app.commit_msg.push(c),
                        KeyCode::Backspace => {
                            app.commit_msg.pop();
                        }
                        _ => {}
                    }
                    continue;
                }

                // 3. If the command palette is open
                if app.palette_open {
                    let is_palette_toggle = (key.modifiers.contains(KeyModifiers::CONTROL)
                        || key.modifiers.contains(KeyModifiers::SUPER))
                        && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P'));
                    if is_palette_toggle || key.code == KeyCode::Esc {
                        app.palette_open = false;
                        app.palette_query.clear();
                        app.palette_selected = 0;
                        continue;
                    }

                    let matches = filtered_palette_items(&app.palette_query);
                    match key.code {
                        KeyCode::Down => {
                            if !matches.is_empty() {
                                app.palette_selected =
                                    (app.palette_selected + 1).min(matches.len() - 1);
                            }
                        }
                        KeyCode::Up => {
                            app.palette_selected = app.palette_selected.saturating_sub(1);
                        }
                        KeyCode::Enter => {
                            if let Some(item) = matches
                                .get(app.palette_selected.min(matches.len().saturating_sub(1)))
                            {
                                let action = item.action;
                                app.palette_open = false;
                                app.palette_query.clear();
                                app.palette_selected = 0;
                                app.execute_palette_action(action);
                            }
                        }
                        KeyCode::Backspace => {
                            app.palette_query.pop();
                            app.palette_selected = 0;
                        }
                        KeyCode::Char(c)
                            if !key.modifiers.intersects(
                                KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::ALT,
                            ) =>
                        {
                            app.palette_query.push(c);
                            app.palette_selected = 0;
                        }
                        _ => {}
                    }
                    if app.should_quit {
                        break;
                    }
                    continue;
                }

                // 4. Global shortcuts
                let has_cmd_or_ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
                    || key.modifiers.contains(KeyModifiers::SUPER);
                if has_cmd_or_ctrl && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P')) {
                    app.palette_open = true;
                    app.palette_query.clear();
                    app.palette_selected = 0;
                    continue;
                }
                if has_cmd_or_ctrl && matches!(key.code, KeyCode::Char('j') | KeyCode::Char('J')) {
                    app.focus_next();
                    continue;
                }
                if has_cmd_or_ctrl && matches!(key.code, KeyCode::Char('k') | KeyCode::Char('K')) {
                    app.focus_prev();
                    continue;
                }
                if has_cmd_or_ctrl && key.code == KeyCode::Char(',') {
                    app.open_settings_editor();
                    continue;
                }
                if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
                    break;
                }
                match key.code {
                    KeyCode::F(2) => {
                        app.commit_popup = true;
                        continue;
                    }
                    KeyCode::F(3) => {
                        app.run_git_cmd(&["push"]);
                        continue;
                    }
                    KeyCode::F(4) => {
                        app.run_git_cmd(&["pull"]);
                        continue;
                    }
                    KeyCode::F(5) => {
                        app.focus_prev();
                        continue;
                    }
                    KeyCode::F(6) => {
                        app.focus_next();
                        continue;
                    }
                    KeyCode::F(7) => {
                        app.toggle_mouse();
                        continue;
                    }
                    KeyCode::F(8) => {
                        app.reload_settings();
                        continue;
                    }
                    _ => {}
                }

                // 4. Controls for the active panel
                match app.focus {
                    Focus::Files => match key.code {
                        KeyCode::Down | KeyCode::Char('j') => {
                            if !app.files.is_empty() {
                                app.selected_file =
                                    (app.selected_file + 1).min(app.files.len() - 1);
                            }
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            app.selected_file = app.selected_file.saturating_sub(1);
                        }
                        KeyCode::Enter => {
                            if let Some(path) = app.files.get(app.selected_file).cloned() {
                                app.editor_buf = fs::read_to_string(&path)
                                    .unwrap_or_default()
                                    .replace("\r\n", "\n");
                                app.editing_file = Some(path);
                            }
                        }
                        KeyCode::Char('r') => app.refresh_git(),
                        _ => {}
                    },
                    Focus::Diff => match key.code {
                        KeyCode::Down | KeyCode::Char('j') => {
                            app.diff_scroll = app.diff_scroll.saturating_add(1)
                        }
                        KeyCode::Up | KeyCode::Char('k') => {
                            app.diff_scroll = app.diff_scroll.saturating_sub(1)
                        }
                        KeyCode::Char('r') => app.refresh_git(),
                        _ => {}
                    },
                    Focus::Term => {
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('c')
                        {
                            let _ = write!(writer, "\x03");
                        } else {
                            match key.code {
                                KeyCode::Char(c) => {
                                    let _ = write!(writer, "{c}");
                                }
                                KeyCode::Enter => {
                                    let _ = write!(writer, "\r");
                                }
                                KeyCode::Tab => {
                                    let _ = write!(writer, "\t");
                                }
                                KeyCode::Backspace => {
                                    let _ = write!(writer, "\x7f");
                                }
                                KeyCode::Up => {
                                    let _ = write!(writer, "\x1b[A");
                                }
                                KeyCode::Down => {
                                    let _ = write!(writer, "\x1b[B");
                                }
                                KeyCode::Right => {
                                    let _ = write!(writer, "\x1b[C");
                                }
                                KeyCode::Left => {
                                    let _ = write!(writer, "\x1b[D");
                                }
                                KeyCode::Home => {
                                    let _ = write!(writer, "\x1b[H");
                                }
                                KeyCode::End => {
                                    let _ = write!(writer, "\x1b[F");
                                }
                                KeyCode::Delete => {
                                    let _ = write!(writer, "\x1b[3~");
                                }
                                KeyCode::Esc => {
                                    let _ = write!(writer, "\x1b");
                                }
                                _ => {}
                            }
                        }
                    }
                    Focus::History => {
                        if key.code == KeyCode::Char('r') {
                            app.refresh_git();
                        }
                    }
                }
                }
                _ => {}
            }
        }
    }

    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        filtered_palette_items, is_relevant_path, parse_color, Settings, PALETTE_ITEMS,
    };
    use ratatui::style::Color;
    use std::path::Path;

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
        assert_eq!(parse_color("yellow").unwrap(), Color::Yellow);
        assert_eq!(parse_color("DarkGray").unwrap(), Color::DarkGray);
        assert_eq!(parse_color("#ff8800").unwrap(), Color::Rgb(255, 136, 0));
        assert_eq!(parse_color("42").unwrap(), Color::Indexed(42));
        assert!(parse_color("notacolor").is_err());
    }

    #[test]
    fn parses_settings_json_and_clamps_percentages() {
        let json = r##"{
            "accent_color": "#00d7ff",
            "divider_color": "blue",
            "top_height_percent": 95,
            "sidebar_width_percent": 10
        }"##;
        let s = Settings::from_json_str(json).unwrap();
        assert_eq!(s.accent_color, Color::Rgb(0, 215, 255));
        assert_eq!(s.divider_color, Color::Blue);
        assert_eq!(s.top_height_percent, 80);
        assert_eq!(s.sidebar_width_percent, 20);
        assert_eq!(s.palette_color, Color::Cyan);
    }
}
