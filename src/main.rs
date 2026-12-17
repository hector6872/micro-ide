use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseButton, MouseEventKind,
    },
    execute,
    terminal::SetTitle,
};
use git2::{DiffFormat, DiffOptions, IndexAddOption, Repository, Status, StatusOptions};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, HighlightSpacing, List, ListItem, ListState, Padding,
        Paragraph, Wrap,
    },
};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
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

fn default_file_manager_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Finder"
    }
    #[cfg(windows)]
    {
        "Explorer"
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "File Manager"
    }
}

fn files_open_button_label(custom_command: Option<&str>) -> &'static str {
    if custom_command.is_some() {
        return "↗ Open";
    }
    #[cfg(target_os = "macos")]
    {
        "↗ Finder"
    }
    #[cfg(windows)]
    {
        "↗ Explorer"
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "↗ Open"
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct FolderOpenSpec {
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
}

fn normalize_path(path: &Path) -> PathBuf {
    path.components().collect()
}

fn resolve_repo_root_from(dir: &Path) -> PathBuf {
    if let Ok(repo) = Repository::discover(dir)
        && let Some(workdir) = repo.workdir()
    {
        return normalize_path(workdir);
    }
    normalize_path(dir)
}

fn resolve_repo_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_repo_root_from(&cwd)
}

fn format_terminal_title(root: &Path) -> String {
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .map(|n| n.to_string())
        .unwrap_or_else(|| root.display().to_string());
    format!("micro-ide — {name}")
}

fn is_apple_terminal() -> bool {
    std::env::var("TERM_PROGRAM").is_ok_and(|tp| tp == "Apple_Terminal")
}

fn percent_encode_osc7_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        if matches!(
            byte,
            b'/' | b'.' | b'_' | b'~' | b'-' | b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9'
        ) {
            out.push(*byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn format_osc7_sequence(root: &Path, host: &str) -> String {
    let encoded = percent_encode_osc7_path(root);
    format!("\x1b]7;file://{host}{encoded}\x07")
}

fn apply_terminal_title(root: &Path, last_title: &mut String) {
    let apple_terminal = is_apple_terminal();
    let next = if apple_terminal {
        let host = std::env::var("HOST")
            .ok()
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| "localhost".to_string());
        format_osc7_sequence(root, &host)
    } else {
        format_terminal_title(root)
    };
    if next == *last_title {
        return;
    }
    *last_title = next;
    let mut stdout = std::io::stdout();
    if apple_terminal {
        let _ = execute!(stdout, SetTitle(""));
        let _ = stdout.write_all(last_title.as_bytes());
        let _ = stdout.flush();
    } else {
        let _ = execute!(stdout, SetTitle(last_title.as_str()));
    }
}

fn expand_project_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return normalize_path(&PathBuf::from(home).join(rest));
        }
    } else if trimmed == "~"
        && let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
    {
        return normalize_path(&PathBuf::from(home));
    }
    let p = PathBuf::from(trimmed);
    if p.is_relative() {
        std::env::current_dir()
            .map(|cwd| normalize_path(&cwd.join(&p)))
            .unwrap_or_else(|_| normalize_path(&p))
    } else {
        normalize_path(&p)
    }
}

fn project_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn filtered_project_entries(modal: &ProjectModalState) -> Vec<&ProjectEntry> {
    let q = modal.query.trim().to_lowercase();
    if q.is_empty() {
        return modal.entries.iter().collect();
    }
    modal
        .entries
        .iter()
        .filter(|entry| {
            entry.name.to_lowercase().contains(&q)
                || entry.path.to_string_lossy().to_lowercase().contains(&q)
                || entry.raw_path.to_lowercase().contains(&q)
        })
        .collect()
}

fn shell_quote_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        format!("\"{}\"", s.replace('"', "\"\""))
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn expand_folder_command_template(template: &str, root: &Path) -> String {
    if !template.contains("{path}") {
        return template.to_string();
    }
    let raw_path = root.to_string_lossy();
    let quoted_path = shell_quote_path(root);
    let mut out = String::with_capacity(template.len() + quoted_path.len());
    let mut rest = template;
    while let Some(idx) = rest.find("{path}") {
        let before = &rest[..idx];
        let after = &rest[idx + "{path}".len()..];
        out.push_str(before);
        let already_quoted = (before.ends_with('"') && after.starts_with('"'))
            || (before.ends_with('\'') && after.starts_with('\''));
        if already_quoted {
            out.push_str(&raw_path);
        } else {
            out.push_str(&quoted_path);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn build_open_folder_spec(custom_command: Option<&str>, root: &Path) -> FolderOpenSpec {
    let cwd = normalize_path(root);
    if let Some(cmd_template) = custom_command.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_folder_command_template(cmd_template, &cwd);
        #[cfg(windows)]
        {
            FolderOpenSpec {
                program: "cmd.exe".to_string(),
                args: vec!["/C".to_string(), expanded],
                cwd,
            }
        }
        #[cfg(not(windows))]
        {
            FolderOpenSpec {
                program: default_shell(),
                args: vec!["-lc".to_string(), expanded],
                cwd,
            }
        }
    } else {
        let target = cwd.to_string_lossy().to_string();
        #[cfg(target_os = "macos")]
        let program = "open".to_string();
        #[cfg(windows)]
        let program = "explorer".to_string();
        #[cfg(not(any(target_os = "macos", windows)))]
        let program = "xdg-open".to_string();

        FolderOpenSpec {
            program,
            args: vec![target],
            cwd,
        }
    }
}

fn build_open_file_spec(
    custom_command: Option<&str>,
    root: &Path,
    file_path: &Path,
) -> FolderOpenSpec {
    let cwd = normalize_path(root);
    let resolved_file = if file_path.is_absolute() {
        normalize_path(file_path)
    } else {
        normalize_path(&cwd.join(file_path))
    };
    if let Some(cmd_template) = custom_command.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = if cmd_template.contains("{path}") {
            expand_folder_command_template(cmd_template, &resolved_file)
        } else {
            format!("{cmd_template} {}", shell_quote_path(&resolved_file))
        };
        #[cfg(windows)]
        {
            FolderOpenSpec {
                program: "cmd.exe".to_string(),
                args: vec!["/C".to_string(), expanded],
                cwd,
            }
        }
        #[cfg(not(windows))]
        {
            FolderOpenSpec {
                program: default_shell(),
                args: vec!["-lc".to_string(), expanded],
                cwd,
            }
        }
    } else {
        let target = resolved_file.to_string_lossy().to_string();
        #[cfg(target_os = "macos")]
        let program = "open".to_string();
        #[cfg(windows)]
        let program = "explorer".to_string();
        #[cfg(not(any(target_os = "macos", windows)))]
        let program = "xdg-open".to_string();

        FolderOpenSpec {
            program,
            args: vec![target],
            cwd,
        }
    }
}

fn build_new_instance_spec(exe: &Path, root: &Path) -> FolderOpenSpec {
    let cwd = normalize_path(root);
    #[cfg(target_os = "macos")]
    {
        FolderOpenSpec {
            program: "open".to_string(),
            args: vec![
                "-na".to_string(),
                "Terminal".to_string(),
                "--env".to_string(),
                format!("MICRO_IDE_CWD={}", cwd.to_string_lossy()),
                exe.to_string_lossy().to_string(),
            ],
            cwd,
        }
    }
    #[cfg(windows)]
    {
        FolderOpenSpec {
            program: "cmd.exe".to_string(),
            args: vec![
                "/C".to_string(),
                "start".to_string(),
                String::new(),
                "/D".to_string(),
                cwd.to_string_lossy().to_string(),
                exe.to_string_lossy().to_string(),
            ],
            cwd,
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let quoted_exe = shell_quote_path(exe);
        let quoted_cwd = shell_quote_path(&cwd);
        let script = format!(
            "if command -v x-terminal-emulator >/dev/null 2>&1; then exec x-terminal-emulator -e {quoted_exe}; \
             elif command -v gnome-terminal >/dev/null 2>&1; then exec gnome-terminal -- {quoted_exe}; \
             elif command -v konsole >/dev/null 2>&1; then exec konsole -e {quoted_exe}; \
             elif command -v xfce4-terminal >/dev/null 2>&1; then exec xfce4-terminal -e {quoted_exe}; \
             elif command -v alacritty >/dev/null 2>&1; then exec alacritty -e {quoted_exe}; \
             elif command -v kitty >/dev/null 2>&1; then exec kitty {quoted_exe}; \
             elif command -v wezterm >/dev/null 2>&1; then exec wezterm start --cwd {quoted_cwd} -- {quoted_exe}; \
             elif command -v xterm >/dev/null 2>&1; then exec xterm -e {quoted_exe}; \
             else exit 1; fi"
        );
        FolderOpenSpec {
            program: default_shell(),
            args: vec!["-lc".to_string(), script],
            cwd,
        }
    }
}

fn build_external_terminal_spec(dir: &Path) -> FolderOpenSpec {
    let cwd = normalize_path(dir);
    #[cfg(target_os = "macos")]
    {
        FolderOpenSpec {
            program: "open".to_string(),
            args: vec![
                "-a".to_string(),
                "Terminal".to_string(),
                cwd.to_string_lossy().to_string(),
            ],
            cwd,
        }
    }
    #[cfg(windows)]
    {
        FolderOpenSpec {
            program: "cmd.exe".to_string(),
            args: vec![
                "/C".to_string(),
                "start".to_string(),
                String::new(),
                "/D".to_string(),
                cwd.to_string_lossy().to_string(),
                "cmd.exe".to_string(),
            ],
            cwd,
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let quoted_cwd = shell_quote_path(&cwd);
        let script = format!(
            "if command -v x-terminal-emulator >/dev/null 2>&1; then exec x-terminal-emulator; \
             elif command -v gnome-terminal >/dev/null 2>&1; then exec gnome-terminal --working-directory={quoted_cwd}; \
             elif command -v konsole >/dev/null 2>&1; then exec konsole --workdir {quoted_cwd}; \
             elif command -v xfce4-terminal >/dev/null 2>&1; then exec xfce4-terminal --working-directory={quoted_cwd}; \
             elif command -v alacritty >/dev/null 2>&1; then exec alacritty --working-directory {quoted_cwd}; \
             elif command -v kitty >/dev/null 2>&1; then exec kitty --directory {quoted_cwd}; \
             elif command -v wezterm >/dev/null 2>&1; then exec wezterm start --cwd {quoted_cwd}; \
             elif command -v xterm >/dev/null 2>&1; then exec xterm; \
             else exit 1; fi"
        );
        FolderOpenSpec {
            program: default_shell(),
            args: vec!["-lc".to_string(), script],
            cwd,
        }
    }
}

fn spawn_open_folder(spec: &FolderOpenSpec) -> Result<(), String> {
    let mut child = Command::new(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Focus {
    Files,
    History,
    Diff,
    Term,
    RemoteTerm,
    Agent,
    AgentQueue,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
enum TerminalMaximized {
    None,
    Local,
    Remote,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct SshHostEntry {
    alias: String,
    detail: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RemoteTermState {
    Selecting,
    EnteringHost,
    Connected { host: String },
    Local,
    Exited { host: String, code: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RemoteHostHit {
    Host(usize),
    Custom,
    Local,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaletteAction {
    CommitAll,
    GitPush,
    GitPull,
    GitRefresh,
    ToggleDiffWrap,
    Worktrees,
    RevertSelectedFile,
    RevertAllChanges,
    CopyCommitHash,
    OpenCommitInBrowser,
    OpenRepoInBrowser,
    ToggleHistoryBranchOnly,
    EditSelected,
    OpenSelectedInApp,
    OpenFolder,
    FocusFiles,
    FocusHistory,
    FocusDiff,
    FocusTerm,
    FocusRemoteTerm,
    OpenExternalTerminal,
    TerminalGoToDefaultDir,
    ToggleTermMaximize,
    DisconnectRemoteTerm,
    BackToRemoteList,
    ReloadSshHosts,
    RunTerminalCommand(usize),
    FocusAgent,
    FocusAgentQueue,
    FocusPrev,
    FocusNext,
    LaunchSelectedAgent,
    LaunchSelectedAgentNew,
    LaunchSelectedAgentResume,
    ToggleAgentPanel,
    ToggleAgentPassthrough,
    ToggleAgentPosition,
    StopAgent,
    AgentQueueAdd,
    AgentQueueEdit,
    AgentQueueInsert,
    AgentQueueSend,
    AgentQueueCopy,
    AgentQueueRemove,
    AgentQueueClear,
    AgentQueueDeleteConfirm,
    AgentQueueDeleteCancel,
    AgentQueueMoveUp,
    AgentQueueMoveDown,
    ToggleMouse,
    ToggleAutoCopySelection,
    EditSettingsGlobal,
    EditSettingsLocal,
    ReloadSettings,
    NewInstance,
    Quit,
    // Modal-specific actions
    TerminalCommands,
    TerminalCommandRunSelected,
    TerminalCommandAdd,
    TerminalCommandEditSelected,
    TerminalCommandDeleteSelected,
    TerminalCommandConfirmDelete,
    TerminalCommandCancelSubmode,
    TerminalCommandMoveUp,
    TerminalCommandMoveDown,
    TerminalCommandClose,
    Projects,
    ProjectSwitchCurrent,
    ProjectAddCurrent,
    ProjectDeleteSelected,
    ProjectConfirmDelete,
    ProjectClose,
    ProjectSaveAndSwitch,
    ProjectDiscardAndSwitch,
    ProjectCancelSubmode,
    WorktreeSwitchCurrent,
    WorktreeOpenNewWindow,
    WorktreeDeleteSelected,
    WorktreeRefresh,
    WorktreeClose,
    WorktreeConfirmDelete,
    WorktreeToggleForce,
    WorktreeToggleDeleteBranch,
    WorktreeCancelSubmode,
    WorktreeSaveAndSwitch,
    WorktreeDiscardAndSwitch,
    EditorSaveAndClose,
    EditorDiscardAndClose,
    EditorFind,
    EditorFindNext,
    EditorGotoLine,
    EditorClose,
    EditorCancelPrompt,
    CommitConfirm,
    CommitTogglePush,
    CommitCancel,
    RevertConfirm,
    RevertCancel,
    PushConfirm,
    PushToggleForce,
    PushCancel,
    HistoryResetConfirm,
    HistoryResetCancel,
    BranchDiffPreview,
    BranchDiffChangeTarget,
    BranchDiffRefresh,
    BranchDiffToggleFocus,
    BranchDiffToggleWrap,
    BranchDiffClose,
    BranchDiffTargetConfirm,
    BranchDiffTargetCancel,
    CommitDiffPreview,
    CommitCompareWorkingTree,
    ViewCommitMessage,
    SoftResetCommit,
    HardResetCommit,
    TagCommit,
    TagConfirm,
    TagTogglePush,
    TagCancel,
}

struct PaletteItem {
    label: &'static str,
    shortcut: &'static str,
    action: PaletteAction,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct PaletteEntry {
    label: String,
    shortcut: String,
    action: PaletteAction,
}

#[cfg(target_os = "macos")]
const ALT_MOD_LABEL: &str = "Opt";
#[cfg(not(target_os = "macos"))]
const ALT_MOD_LABEL: &str = "Alt";

#[cfg(target_os = "macos")]
const REVERT_ALL_SHORTCUT: &str = "Opt+R";
#[cfg(not(target_os = "macos"))]
const REVERT_ALL_SHORTCUT: &str = "Alt+R";

#[cfg(target_os = "macos")]
const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in Finder";
#[cfg(windows)]
const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in Explorer";
#[cfg(not(any(target_os = "macos", windows)))]
const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in File Manager";

const PALETTE_ITEMS: &[PaletteItem] = &[
    PaletteItem {
        label: "Git: Commit All",
        shortcut: "",
        action: PaletteAction::CommitAll,
    },
    PaletteItem {
        label: "Git: Push",
        shortcut: "",
        action: PaletteAction::GitPush,
    },
    PaletteItem {
        label: "Git: Pull",
        shortcut: "",
        action: PaletteAction::GitPull,
    },
    PaletteItem {
        label: "Git: Refresh",
        shortcut: "r",
        action: PaletteAction::GitRefresh,
    },
    PaletteItem {
        label: "Diff: Toggle Line Wrap",
        shortcut: "w",
        action: PaletteAction::ToggleDiffWrap,
    },
    PaletteItem {
        label: "Git: Worktrees",
        shortcut: "",
        action: PaletteAction::Worktrees,
    },
    PaletteItem {
        label: "Git: Revert Selected File",
        shortcut: "r",
        action: PaletteAction::RevertSelectedFile,
    },
    PaletteItem {
        label: "Git: Revert All Changes",
        shortcut: "Alt+R",
        action: PaletteAction::RevertAllChanges,
    },
    PaletteItem {
        label: "Git: Copy Commit Hash",
        shortcut: "c",
        action: PaletteAction::CopyCommitHash,
    },
    PaletteItem {
        label: "Git: Open Commit in Browser",
        shortcut: "o",
        action: PaletteAction::OpenCommitInBrowser,
    },
    PaletteItem {
        label: "Git: Open Repository in Browser",
        shortcut: "F9",
        action: PaletteAction::OpenRepoInBrowser,
    },
    PaletteItem {
        label: "Git: Toggle Branch-Only History",
        shortcut: "b",
        action: PaletteAction::ToggleHistoryBranchOnly,
    },
    PaletteItem {
        label: "Git: Branch Diff / PR Preview",
        shortcut: "",
        action: PaletteAction::BranchDiffPreview,
    },
    PaletteItem {
        label: "Git: Commit Diff (vs Parent)",
        shortcut: "d",
        action: PaletteAction::CommitDiffPreview,
    },
    PaletteItem {
        label: "Git: Compare Commit with Working Tree",
        shortcut: "w",
        action: PaletteAction::CommitCompareWorkingTree,
    },
    PaletteItem {
        label: "Git: View Commit Message",
        shortcut: "i",
        action: PaletteAction::ViewCommitMessage,
    },
    PaletteItem {
        label: "Git: Soft Reset to Commit",
        shortcut: "",
        action: PaletteAction::SoftResetCommit,
    },
    PaletteItem {
        label: "Git: Hard Reset to Commit",
        shortcut: "",
        action: PaletteAction::HardResetCommit,
    },
    PaletteItem {
        label: "Git: Add Tag to Commit",
        shortcut: "t",
        action: PaletteAction::TagCommit,
    },
    PaletteItem {
        label: "File: Edit Selected",
        shortcut: "Enter, e",
        action: PaletteAction::EditSelected,
    },
    PaletteItem {
        label: "File: Open Selected in App",
        shortcut: "o",
        action: PaletteAction::OpenSelectedInApp,
    },
    PaletteItem {
        label: OPEN_FOLDER_PALETTE_LABEL,
        shortcut: "",
        action: PaletteAction::OpenFolder,
    },
    PaletteItem {
        label: "Project: Switch / Manage",
        shortcut: "",
        action: PaletteAction::Projects,
    },
    PaletteItem {
        label: "View: Focus Files",
        shortcut: "",
        action: PaletteAction::FocusFiles,
    },
    PaletteItem {
        label: "View: Focus History",
        shortcut: "",
        action: PaletteAction::FocusHistory,
    },
    PaletteItem {
        label: "View: Focus Diff",
        shortcut: "",
        action: PaletteAction::FocusDiff,
    },
    PaletteItem {
        label: "View: Focus Local Terminal",
        shortcut: "",
        action: PaletteAction::FocusTerm,
    },
    PaletteItem {
        label: "View: Focus Remote Terminal",
        shortcut: "",
        action: PaletteAction::FocusRemoteTerm,
    },
    PaletteItem {
        label: "Terminal: Favorite Commands",
        shortcut: "",
        action: PaletteAction::TerminalCommands,
    },
    PaletteItem {
        label: "Terminal: Open External",
        shortcut: "",
        action: PaletteAction::OpenExternalTerminal,
    },
    PaletteItem {
        label: "Terminal: Go to Default Folder",
        shortcut: "",
        action: PaletteAction::TerminalGoToDefaultDir,
    },
    PaletteItem {
        label: "Terminal: Maximize / Restore Active",
        shortcut: "",
        action: PaletteAction::ToggleTermMaximize,
    },
    PaletteItem {
        label: "Terminal: Disconnect Remote",
        shortcut: "",
        action: PaletteAction::DisconnectRemoteTerm,
    },
    PaletteItem {
        label: "Terminal: Back to Remote List",
        shortcut: "",
        action: PaletteAction::BackToRemoteList,
    },
    PaletteItem {
        label: "Terminal: Reload SSH Hosts",
        shortcut: "r",
        action: PaletteAction::ReloadSshHosts,
    },
    PaletteItem {
        label: "View: Focus Agent Panel",
        shortcut: "",
        action: PaletteAction::FocusAgent,
    },
    PaletteItem {
        label: "View: Focus Agent Queue",
        shortcut: "",
        action: PaletteAction::FocusAgentQueue,
    },
    PaletteItem {
        label: "View: Focus Previous Panel",
        shortcut: "",
        action: PaletteAction::FocusPrev,
    },
    PaletteItem {
        label: "View: Focus Next Panel",
        shortcut: "",
        action: PaletteAction::FocusNext,
    },
    PaletteItem {
        label: "Agent: Launch Selected",
        shortcut: "Enter",
        action: PaletteAction::LaunchSelectedAgent,
    },
    PaletteItem {
        label: "Agent: Launch Selected (New Session)",
        shortcut: "n",
        action: PaletteAction::LaunchSelectedAgentNew,
    },
    PaletteItem {
        label: "Agent: Launch Selected (Resume Last)",
        shortcut: "r",
        action: PaletteAction::LaunchSelectedAgentResume,
    },
    PaletteItem {
        label: "Agent: Toggle Side Panel",
        shortcut: "",
        action: PaletteAction::ToggleAgentPanel,
    },
    PaletteItem {
        label: "Agent: Toggle Passthrough Mode",
        shortcut: "",
        action: PaletteAction::ToggleAgentPassthrough,
    },
    PaletteItem {
        label: "Agent: Toggle Position (Left/Right)",
        shortcut: "",
        action: PaletteAction::ToggleAgentPosition,
    },
    PaletteItem {
        label: "Agent: Stop Active Command",
        shortcut: "",
        action: PaletteAction::StopAgent,
    },
    PaletteItem {
        label: "Agent Queue: Add Message",
        shortcut: "a",
        action: PaletteAction::AgentQueueAdd,
    },
    PaletteItem {
        label: "Agent Queue: Edit Selected",
        shortcut: "e",
        action: PaletteAction::AgentQueueEdit,
    },
    PaletteItem {
        label: "Agent Queue: Insert Selected into Agent",
        shortcut: "Enter",
        action: PaletteAction::AgentQueueInsert,
    },
    PaletteItem {
        label: "Agent Queue: Send Selected to Agent",
        shortcut: "Alt+Enter, s",
        action: PaletteAction::AgentQueueSend,
    },
    PaletteItem {
        label: "Agent Queue: Copy Selected",
        shortcut: "c",
        action: PaletteAction::AgentQueueCopy,
    },
    PaletteItem {
        label: "Agent Queue: Remove Selected",
        shortcut: "d, Del",
        action: PaletteAction::AgentQueueRemove,
    },
    PaletteItem {
        label: "Agent Queue: Clear All",
        shortcut: "Alt+X",
        action: PaletteAction::AgentQueueClear,
    },
    PaletteItem {
        label: "Agent Queue: Move Up",
        shortcut: "j, Shift+↑, Alt+↑",
        action: PaletteAction::AgentQueueMoveUp,
    },
    PaletteItem {
        label: "Agent Queue: Move Down",
        shortcut: "k, Shift+↓, Alt+↓",
        action: PaletteAction::AgentQueueMoveDown,
    },
    PaletteItem {
        label: "View: Toggle Mouse Capture",
        shortcut: "",
        action: PaletteAction::ToggleMouse,
    },
    PaletteItem {
        label: "View: Toggle Auto-Copy Selection",
        shortcut: "",
        action: PaletteAction::ToggleAutoCopySelection,
    },
    PaletteItem {
        label: "Settings: Edit Global (settings.json)",
        shortcut: "",
        action: PaletteAction::EditSettingsGlobal,
    },
    PaletteItem {
        label: "Settings: Edit Local (.micro-ide/settings.json)",
        shortcut: "",
        action: PaletteAction::EditSettingsLocal,
    },
    PaletteItem {
        label: "Settings: Reload",
        shortcut: "",
        action: PaletteAction::ReloadSettings,
    },
    PaletteItem {
        label: "App: New Instance",
        shortcut: "",
        action: PaletteAction::NewInstance,
    },
    PaletteItem {
        label: "App: Quit",
        shortcut: "",
        action: PaletteAction::Quit,
    },
];

#[cfg(test)]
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

fn format_palette_shortcut(shortcut: &str) -> String {
    shortcut
        .split(',')
        .map(|chord| {
            chord
                .trim()
                .split('+')
                .map(|part| {
                    let lower = part.trim().to_lowercase();
                    #[cfg(target_os = "macos")]
                    if lower == "alt" {
                        return "opt".to_string();
                    }
                    if let Some(num_str) = lower.strip_prefix('f')
                        && let Ok(n) = num_str.parse::<u8>()
                        && (1..=24).contains(&n)
                    {
                        return format!("F{n}");
                    }
                    lower
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_palette_item_line(
    label: &str,
    shortcut: &str,
    width: usize,
    muted_color: Color,
) -> Line<'static> {
    if shortcut.is_empty() {
        return Line::from(Span::raw(label.to_string()));
    }
    let shortcut_display = format_palette_shortcut(shortcut);
    let shortcut_text = format!("[{shortcut_display}]");
    let label_len = label.chars().count();
    let shortcut_len = shortcut_text.chars().count();
    let gap = width.saturating_sub(label_len + shortcut_len).max(1);
    Line::from(vec![
        Span::raw(format!("{label}{}", " ".repeat(gap))),
        Span::styled(shortcut_text, Style::default().fg(muted_color)),
    ])
}

fn format_status_bar_items(items: &[(&str, &str)], theme: &Theme) -> Line<'static> {
    let mut spans = Vec::with_capacity(items.len() * 3);
    for (idx, (key, label)) in items.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(
                "  ·  ",
                Style::default().fg(theme.muted_color),
            ));
        }
        spans.push(Span::styled(
            (*key).to_string(),
            Style::default().fg(theme.status_color),
        ));
        let suffix = if idx + 1 == items.len() {
            format!(" {label} ")
        } else {
            format!(" {label}")
        };
        spans.push(Span::styled(suffix, Style::default().fg(theme.muted_color)));
    }
    Line::from(spans)
}

fn format_status_bar_right(
    shortcuts: &ShortcutsConfig,
    theme: &Theme,
    focus: Focus,
    agent_passthrough: bool,
    agent_running: bool,
    agent_queue_editing: bool,
) -> Line<'static> {
    if !(agent_passthrough && focus == Focus::Agent) {
        let mut items: Vec<(&str, &str)> = Vec::new();
        match focus {
            Focus::Files => {
                items.push(("Enter", "Edit"));
                items.push(("r", "Revert"));
                items.push((REVERT_ALL_SHORTCUT, "Revert All"));
            }
            Focus::History => {
                items.push(("i", "Msg"));
                items.push(("c", "Copy"));
                items.push(("o", "Open"));
                items.push(("b", "Branch"));
            }
            Focus::Diff => {
                items.push(("j/k", "Scroll"));
                items.push(("h/l", "Horiz"));
                items.push(("w", "Wrap"));
                items.push(("r", "Refresh"));
            }
            Focus::Term | Focus::RemoteTerm => {
                let cmds = shortcuts.terminal_commands.primary_display();
                if !cmds.is_empty() {
                    items.push((cmds, "Cmds"));
                }
                let max = shortcuts.toggle_term_maximize.primary_display();
                if !max.is_empty() {
                    items.push((max, "Max"));
                }
            }
            Focus::Agent => {
                if agent_running {
                    let pass = shortcuts.toggle_agent_passthrough.primary_display();
                    if !pass.is_empty() {
                        items.push((pass, "Passthrough"));
                    }
                } else {
                    items.push(("Enter", "Launch"));
                    items.push(("n", "New"));
                    items.push(("r", "Resume"));
                }
                let queue = shortcuts.focus_agent_queue.primary_display();
                if !queue.is_empty() {
                    items.push((queue, "Queue"));
                }
            }
            Focus::AgentQueue => {
                if agent_queue_editing {
                    items.push(("Enter", "Save"));
                    items.push(("Esc", "Cancel"));
                } else {
                    items.push(("a", "Add"));
                    items.push(("e", "Edit"));
                    items.push(("s", "Send"));
                    items.push(("d", "Del"));
                }
            }
        }
        let palette = shortcuts.palette.primary_display();
        if !palette.is_empty() {
            items.push((palette, "Palette"));
        }
        return format_status_bar_items(&items, theme);
    }
    let key = shortcuts.toggle_agent_passthrough.primary_display();
    let exit_hint = if key.is_empty() {
        "Click Passthrough to exit".to_string()
    } else {
        format!("{key} Exit")
    };
    Line::from(vec![
        Span::styled(
            " PASSTHROUGH ON ",
            Style::default()
                .fg(theme.accent_color)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
        Span::styled("  ·  ", Style::default().fg(theme.muted_color)),
        Span::styled(exit_hint, Style::default().fg(theme.status_color)),
        Span::raw(" "),
    ])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AgentPanelPosition {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AgentQueueEditMode {
    Adding,
    Editing(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct AgentLauncher {
    name: String,
    command: String,
    active: bool,
    auto_resume: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TerminalCommand {
    name: String,
    command: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Theme {
    bg_color: Color,
    fg_color: Color,
    accent_color: Color,
    palette_color: Color,
    palette_select_bg: Color,
    palette_select_fg: Color,
    divider_color: Color,
    status_color: Color,
    muted_color: Color,
    stop_color: Color,
    diff_add_color: Color,
    diff_del_color: Color,
    diff_hunk_color: Color,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bg_color: Color::Reset,
            fg_color: Color::Reset,
            accent_color: Color::Yellow,
            palette_color: Color::Cyan,
            palette_select_bg: Color::DarkGray,
            palette_select_fg: Color::White,
            divider_color: Color::DarkGray,
            status_color: Color::DarkGray,
            muted_color: Color::DarkGray,
            stop_color: Color::Red,
            diff_add_color: Color::Green,
            diff_del_color: Color::Red,
            diff_hunk_color: Color::Cyan,
        }
    }
}

impl Theme {
    fn default_json() -> &'static str {
        r#"{
  "bg_color": "reset",
  "fg_color": "reset",
  "accent_color": "yellow",
  "palette_color": "cyan",
  "palette_select_bg": "darkgray",
  "palette_select_fg": "white",
  "divider_color": "darkgray",
  "status_color": "darkgray",
  "muted_color": "darkgray",
  "stop_color": "red",
  "diff_add_color": "green",
  "diff_del_color": "red",
  "diff_hunk_color": "cyan"
}
"#
    }

    fn from_json_str(raw: &str) -> Result<Self, String> {
        let mut t = Self::default();
        let trimmed = raw.trim();
        let inner = trimmed
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| "Expected JSON object".to_string())?;

        for entry in split_json_top_level(inner, ',')? {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = split_json_key_value(entry)?;
            let key = unquote_json(k_raw.trim())?;
            let val = v_raw.trim();

            match key {
                "bg_color" => t.bg_color = parse_color(unquote_json(val)?)?,
                "fg_color" => t.fg_color = parse_color(unquote_json(val)?)?,
                "accent_color" => t.accent_color = parse_color(unquote_json(val)?)?,
                "palette_color" => t.palette_color = parse_color(unquote_json(val)?)?,
                "palette_select_bg" => t.palette_select_bg = parse_color(unquote_json(val)?)?,
                "palette_select_fg" => t.palette_select_fg = parse_color(unquote_json(val)?)?,
                "divider_color" => t.divider_color = parse_color(unquote_json(val)?)?,
                "status_color" => t.status_color = parse_color(unquote_json(val)?)?,
                "muted_color" => t.muted_color = parse_color(unquote_json(val)?)?,
                "stop_color" => t.stop_color = parse_color(unquote_json(val)?)?,
                "diff_add_color" => t.diff_add_color = parse_color(unquote_json(val)?)?,
                "diff_del_color" => t.diff_del_color = parse_color(unquote_json(val)?)?,
                "diff_hunk_color" => t.diff_hunk_color = parse_color(unquote_json(val)?)?,
                _ => {}
            }
        }
        Ok(t)
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct KeyChord {
    modifiers: KeyModifiers,
    allow_super_as_mod: bool,
    code: KeyCode,
    display: String,
}

impl KeyChord {
    fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Empty shortcut chord".to_string());
        }

        // Handle trailing '+' like "Ctrl++" as well as standard "Ctrl+P".
        let mut parts: Vec<&str> = trimmed.split('+').map(str::trim).collect();
        let key_part = if trimmed.ends_with("++") {
            parts.pop();
            parts.pop();
            "+"
        } else {
            parts.pop().unwrap_or("")
        };

        if key_part.is_empty() {
            return Err(format!("Missing key in shortcut '{raw}'"));
        }

        let mut modifiers = KeyModifiers::NONE;
        let mut allow_super_as_mod = false;

        for m in parts {
            if m.is_empty() {
                return Err(format!("Empty modifier in shortcut '{raw}'"));
            }
            match m.to_ascii_lowercase().as_str() {
                "mod" | "cmdorctrl" | "primary" => {
                    modifiers |= KeyModifiers::CONTROL;
                    allow_super_as_mod = true;
                }
                "ctrl" | "control" => {
                    modifiers |= KeyModifiers::CONTROL;
                }
                "alt" | "opt" | "option" | "meta" => {
                    modifiers |= KeyModifiers::ALT;
                }
                "shift" => {
                    modifiers |= KeyModifiers::SHIFT;
                }
                "super" | "cmd" | "command" | "win" => {
                    modifiers |= KeyModifiers::SUPER;
                }
                _ => return Err(format!("Unknown modifier '{m}' in shortcut '{raw}'")),
            }
        }

        let (code, key_label) = parse_shortcut_key(key_part, !modifiers.is_empty(), raw)?;

        let mut labels = Vec::new();
        if modifiers.contains(KeyModifiers::CONTROL) {
            labels.push("Ctrl");
        }
        if modifiers.contains(KeyModifiers::ALT) {
            labels.push(ALT_MOD_LABEL);
        }
        if modifiers.contains(KeyModifiers::SHIFT) {
            labels.push("Shift");
        }
        if modifiers.contains(KeyModifiers::SUPER) {
            #[cfg(target_os = "macos")]
            labels.push("Cmd");
            #[cfg(not(target_os = "macos"))]
            labels.push("Super");
        }
        labels.push(&key_label);

        Ok(Self {
            modifiers,
            allow_super_as_mod,
            code,
            display: labels.join("+"),
        })
    }

    fn matches(&self, key: &KeyEvent) -> bool {
        let code_matches = match (self.code, key.code) {
            (KeyCode::Char(expected), KeyCode::Char(actual)) => {
                if self
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
                    || self.modifiers.contains(KeyModifiers::SHIFT)
                    || self.allow_super_as_mod
                {
                    expected.eq_ignore_ascii_case(&actual)
                } else {
                    expected == actual
                }
            }
            _ => self.code == key.code,
        };
        if !code_matches {
            return false;
        }

        let actual = key.modifiers;
        let ctrl_ok = if self.allow_super_as_mod {
            actual.contains(KeyModifiers::CONTROL) || actual.contains(KeyModifiers::SUPER)
        } else {
            actual.contains(KeyModifiers::CONTROL) == self.modifiers.contains(KeyModifiers::CONTROL)
        };
        if !ctrl_ok {
            return false;
        }

        let super_ok = if self.allow_super_as_mod && !self.modifiers.contains(KeyModifiers::SUPER) {
            true
        } else {
            actual.contains(KeyModifiers::SUPER) == self.modifiers.contains(KeyModifiers::SUPER)
        };
        if !super_ok {
            return false;
        }

        if actual.contains(KeyModifiers::ALT) != self.modifiers.contains(KeyModifiers::ALT) {
            return false;
        }

        let allow_implicit_shift = self.modifiers.is_empty()
            && matches!(self.code, KeyCode::Char(c) if c.is_ascii_uppercase());
        allow_implicit_shift
            || actual.contains(KeyModifiers::SHIFT) == self.modifiers.contains(KeyModifiers::SHIFT)
    }
}

fn parse_shortcut_key(
    key_part: &str,
    has_modifiers: bool,
    raw: &str,
) -> Result<(KeyCode, String), String> {
    let lower = key_part.to_ascii_lowercase();
    if let Some(num_str) = lower.strip_prefix('f')
        && let Ok(n) = num_str.parse::<u8>()
        && (1..=24).contains(&n)
    {
        return Ok((KeyCode::F(n), format!("F{n}")));
    }
    match lower.as_str() {
        "enter" | "return" => return Ok((KeyCode::Enter, "Enter".to_string())),
        "esc" | "escape" => return Ok((KeyCode::Esc, "Esc".to_string())),
        "tab" => return Ok((KeyCode::Tab, "Tab".to_string())),
        "space" => return Ok((KeyCode::Char(' '), "Space".to_string())),
        "backspace" => return Ok((KeyCode::Backspace, "Backspace".to_string())),
        "delete" | "del" => return Ok((KeyCode::Delete, "Del".to_string())),
        "insert" | "ins" => return Ok((KeyCode::Insert, "Ins".to_string())),
        "home" => return Ok((KeyCode::Home, "Home".to_string())),
        "end" => return Ok((KeyCode::End, "End".to_string())),
        "pageup" | "pgup" => return Ok((KeyCode::PageUp, "PageUp".to_string())),
        "pagedown" | "pgdn" => return Ok((KeyCode::PageDown, "PageDown".to_string())),
        "up" => return Ok((KeyCode::Up, "Up".to_string())),
        "down" => return Ok((KeyCode::Down, "Down".to_string())),
        "left" => return Ok((KeyCode::Left, "Left".to_string())),
        "right" => return Ok((KeyCode::Right, "Right".to_string())),
        "plus" => return Ok((KeyCode::Char('+'), "+".to_string())),
        _ => {}
    }

    let mut chars = key_part.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if has_modifiers {
            return Ok((
                KeyCode::Char(ch.to_ascii_lowercase()),
                ch.to_ascii_uppercase().to_string(),
            ));
        }
        return Ok((KeyCode::Char(ch), ch.to_string()));
    }

    Err(format!("Unknown key '{key_part}' in shortcut '{raw}'"))
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ShortcutBinding {
    chords: Vec<KeyChord>,
    display: String,
}

impl ShortcutBinding {
    fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("unbound")
        {
            return Ok(Self {
                chords: Vec::new(),
                display: String::new(),
            });
        }
        let mut chords = Vec::new();
        for part in trimmed.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            chords.push(KeyChord::parse(part)?);
        }
        if chords.is_empty() {
            return Ok(Self {
                chords,
                display: String::new(),
            });
        }
        let display = chords
            .iter()
            .map(|c| c.display.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        Ok(Self { chords, display })
    }

    fn matches(&self, key: &KeyEvent) -> bool {
        self.chords.iter().any(|c| c.matches(key))
    }

    fn primary_display(&self) -> &str {
        self.chords
            .first()
            .map(|c| c.display.as_str())
            .unwrap_or("")
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ShortcutsConfig {
    palette: ShortcutBinding,
    focus_term: ShortcutBinding,
    focus_remote_term: ShortcutBinding,
    focus_files: ShortcutBinding,
    focus_history: ShortcutBinding,
    focus_diff: ShortcutBinding,
    focus_agent: ShortcutBinding,
    focus_agent_queue: ShortcutBinding,
    commit: ShortcutBinding,
    push: ShortcutBinding,
    pull: ShortcutBinding,
    focus_prev: ShortcutBinding,
    focus_next: ShortcutBinding,
    toggle_mouse: ShortcutBinding,
    toggle_agent: ShortcutBinding,
    toggle_agent_passthrough: ShortcutBinding,
    open_folder: ShortcutBinding,
    worktrees: ShortcutBinding,
    terminal_commands: ShortcutBinding,
    toggle_term_maximize: ShortcutBinding,
    quit: ShortcutBinding,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            palette: ShortcutBinding::parse("Mod+P").expect("valid default"),
            focus_term: ShortcutBinding::parse("F1").expect("valid default"),
            focus_remote_term: ShortcutBinding::parse("F2").expect("valid default"),
            focus_files: ShortcutBinding::parse("F3").expect("valid default"),
            focus_history: ShortcutBinding::parse("F4").expect("valid default"),
            focus_diff: ShortcutBinding::parse("F5").expect("valid default"),
            focus_agent: ShortcutBinding::parse("F6").expect("valid default"),
            focus_agent_queue: ShortcutBinding::parse("F7").expect("valid default"),
            commit: ShortcutBinding::parse("Alt+C").expect("valid default"),
            push: ShortcutBinding::parse("Alt+P").expect("valid default"),
            pull: ShortcutBinding::parse("Alt+L").expect("valid default"),
            focus_prev: ShortcutBinding::parse("Alt+J").expect("valid default"),
            focus_next: ShortcutBinding::parse("Alt+K").expect("valid default"),
            toggle_mouse: ShortcutBinding::parse("none").expect("valid default"),
            toggle_agent: ShortcutBinding::parse("F8").expect("valid default"),
            toggle_agent_passthrough: ShortcutBinding::parse("Alt+A").expect("valid default"),
            open_folder: ShortcutBinding::parse("F9").expect("valid default"),
            worktrees: ShortcutBinding::parse("none").expect("valid default"),
            terminal_commands: ShortcutBinding::parse("none").expect("valid default"),
            toggle_term_maximize: ShortcutBinding::parse("F12").expect("valid default"),
            quit: ShortcutBinding::parse("Mod+Q").expect("valid default"),
        }
    }
}

impl ShortcutsConfig {
    fn default_json() -> &'static str {
        r#"{
  "palette": "Mod+P",
  "focus_term": "F1",
  "focus_remote_term": "F2",
  "focus_files": "F3",
  "focus_history": "F4",
  "focus_diff": "F5",
  "focus_agent": "F6",
  "focus_agent_queue": "F7",
  "commit": "Alt+C",
  "push": "Alt+P",
  "pull": "Alt+L",
  "focus_prev": "Alt+J",
  "focus_next": "Alt+K",
  "toggle_mouse": "none",
  "toggle_agent": "F8",
  "toggle_agent_passthrough": "Alt+A",
  "open_folder": "F9",
  "worktrees": "none",
  "terminal_commands": "none",
  "toggle_term_maximize": "F12",
  "quit": "Mod+Q"
}
"#
    }

    fn current_platform_key() -> &'static str {
        #[cfg(target_os = "macos")]
        {
            "mac"
        }
        #[cfg(windows)]
        {
            "windows"
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            "linux"
        }
    }

    fn apply_field(&mut self, key: &str, val: &str) -> Result<(), String> {
        let spec = parse_json_string(val)?;
        let binding = ShortcutBinding::parse(&spec)?;
        match key {
            "palette" => self.palette = binding,
            "focus_term" => self.focus_term = binding,
            "focus_remote_term" => self.focus_remote_term = binding,
            "focus_files" => self.focus_files = binding,
            "focus_history" => self.focus_history = binding,
            "focus_diff" => self.focus_diff = binding,
            "focus_agent" => self.focus_agent = binding,
            "focus_agent_queue" => self.focus_agent_queue = binding,
            "commit" => self.commit = binding,
            "push" => self.push = binding,
            "pull" => self.pull = binding,
            "focus_prev" => self.focus_prev = binding,
            "focus_next" => self.focus_next = binding,
            "toggle_mouse" => self.toggle_mouse = binding,
            "toggle_agent" => self.toggle_agent = binding,
            "toggle_agent_passthrough" => self.toggle_agent_passthrough = binding,
            "open_folder" => self.open_folder = binding,
            "worktrees" => self.worktrees = binding,
            "terminal_commands" => self.terminal_commands = binding,
            "toggle_term_maximize" => self.toggle_term_maximize = binding,
            "quit" => self.quit = binding,
            _ => {}
        }
        Ok(())
    }

    fn from_json_val(val: &str) -> Result<Self, String> {
        Self::from_json_val_for_platform(val, Self::current_platform_key())
    }

    fn from_json_val_for_platform(val: &str, platform: &str) -> Result<Self, String> {
        let trimmed = val.trim();
        let inner = trimmed
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| "Expected JSON object for shortcuts".to_string())?;

        let mut cfg = Self::default();
        let mut platform_overrides: Option<&str> = None;

        for entry in split_json_top_level(inner, ',')? {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = split_json_key_value(entry)?;
            let key = unquote_json(k_raw.trim())?;
            let v = v_raw.trim();

            match key {
                "mac" | "linux" | "windows" => {
                    // Validate all platform override blocks even when not active on this OS.
                    let obj_inner = v
                        .strip_prefix('{')
                        .and_then(|s| s.strip_suffix('}'))
                        .ok_or_else(|| format!("Expected JSON object for shortcuts.{key}"))?;
                    let mut scratch = Self::default();
                    for sub in split_json_top_level(obj_inner, ',')? {
                        let sub = sub.trim();
                        if sub.is_empty() {
                            continue;
                        }
                        let (sk_raw, sv_raw) = split_json_key_value(sub)?;
                        let sk = unquote_json(sk_raw.trim())?;
                        scratch.apply_field(sk, sv_raw.trim())?;
                    }
                    if key == platform {
                        platform_overrides = Some(obj_inner);
                    }
                }
                _ => cfg.apply_field(key, v)?,
            }
        }

        if let Some(obj_inner) = platform_overrides {
            for sub in split_json_top_level(obj_inner, ',')? {
                let sub = sub.trim();
                if sub.is_empty() {
                    continue;
                }
                let (sk_raw, sv_raw) = split_json_key_value(sub)?;
                let sk = unquote_json(sk_raw.trim())?;
                cfg.apply_field(sk, sv_raw.trim())?;
            }
        }

        Ok(cfg)
    }

    fn palette_shortcut(&self, action: PaletteAction, fallback: &str) -> String {
        match action {
            PaletteAction::CommitAll => self.commit.display.clone(),
            PaletteAction::GitPush => self.push.display.clone(),
            PaletteAction::GitPull => self.pull.display.clone(),
            PaletteAction::OpenFolder => self.open_folder.display.clone(),
            PaletteAction::FocusFiles => self.focus_files.display.clone(),
            PaletteAction::FocusHistory => self.focus_history.display.clone(),
            PaletteAction::FocusDiff => self.focus_diff.display.clone(),
            PaletteAction::FocusTerm => self.focus_term.display.clone(),
            PaletteAction::FocusRemoteTerm => self.focus_remote_term.display.clone(),
            PaletteAction::FocusAgent => self.focus_agent.display.clone(),
            PaletteAction::FocusAgentQueue => self.focus_agent_queue.display.clone(),
            PaletteAction::FocusPrev => self.focus_prev.display.clone(),
            PaletteAction::FocusNext => self.focus_next.display.clone(),
            PaletteAction::ToggleTermMaximize => self.toggle_term_maximize.display.clone(),
            PaletteAction::ToggleAgentPanel => self.toggle_agent.display.clone(),
            PaletteAction::ToggleAgentPassthrough => self.toggle_agent_passthrough.display.clone(),
            PaletteAction::ToggleMouse => self.toggle_mouse.display.clone(),
            PaletteAction::Worktrees => self.worktrees.display.clone(),
            PaletteAction::TerminalCommands => self.terminal_commands.display.clone(),
            PaletteAction::Quit => self.quit.display.clone(),
            _ => fallback.to_string(),
        }
    }
}

#[derive(Clone)]
struct Settings {
    theme_path: Option<String>,
    theme: Theme,
    keybindings_path: Option<String>,
    top_height_percent: u16,
    sidebar_width_percent: u16,
    files_height_percent: u16,
    status_left_width_percent: u16,
    editor_width_percent: u16,
    editor_height_percent: u16,
    commit_width_percent: u16,
    commit_height_percent: u16,
    palette_width_percent: u16,
    palette_height_percent: u16,
    agent_panel_open: bool,
    agent_panel_width_percent: u16,
    agent_panel_position: AgentPanelPosition,
    terminal_maximized: TerminalMaximized,
    terminal_default_dir: Option<String>,
    agent_launchers: Vec<AgentLauncher>,
    terminal_commands: Vec<TerminalCommand>,
    open_folder_command: Option<String>,
    git_repo_url: Option<String>,
    git_commit_url: Option<String>,
    projects: Vec<String>,
    last_project: Option<String>,
    tab_size: usize,
    insert_spaces: bool,
    diff_ignore_whitespace: bool,
    diff_context_lines: u32,
    diff_wrap: bool,
    auto_copy_selection: bool,
    mouse_capture: bool,
    shortcuts: ShortcutsConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme_path: None,
            theme: Theme::default(),
            keybindings_path: None,
            top_height_percent: 65,
            sidebar_width_percent: 32,
            files_height_percent: 45,
            status_left_width_percent: 45,
            editor_width_percent: 75,
            editor_height_percent: 70,
            commit_width_percent: 50,
            commit_height_percent: 15,
            palette_width_percent: 55,
            palette_height_percent: 45,
            agent_panel_open: true,
            agent_panel_width_percent: 32,
            agent_panel_position: AgentPanelPosition::Right,
            terminal_maximized: TerminalMaximized::None,
            terminal_default_dir: None,
            agent_launchers: vec![
                AgentLauncher {
                    name: "Claude".to_string(),
                    command: "claude".to_string(),
                    active: true,
                    auto_resume: true,
                },
                AgentLauncher {
                    name: "Antigravity".to_string(),
                    command: "agy".to_string(),
                    active: true,
                    auto_resume: true,
                },
                AgentLauncher {
                    name: "Codex".to_string(),
                    command: "codex".to_string(),
                    active: true,
                    auto_resume: true,
                },
                AgentLauncher {
                    name: "OpenCode".to_string(),
                    command: "opencode".to_string(),
                    active: true,
                    auto_resume: true,
                },
                AgentLauncher {
                    name: "Pi".to_string(),
                    command: "pi".to_string(),
                    active: true,
                    auto_resume: true,
                },
            ],
            terminal_commands: Vec::new(),
            open_folder_command: None,
            git_repo_url: None,
            git_commit_url: None,
            projects: Vec::new(),
            last_project: None,
            tab_size: 2,
            insert_spaces: true,
            diff_ignore_whitespace: true,
            diff_context_lines: 3,
            diff_wrap: false,
            auto_copy_selection: true,
            mouse_capture: true,
            shortcuts: ShortcutsConfig::default(),
        }
    }
}

impl Settings {
    fn active_agent_launchers(&self) -> Vec<(usize, &AgentLauncher)> {
        self.agent_launchers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.active)
            .collect()
    }

    fn default_json() -> &'static str {
        r#"{
  "theme": "themes/default.json",
  "keybindings": "keybindings.json",
  "top_height_percent": 65,
  "sidebar_width_percent": 32,
  "files_height_percent": 45,
  "status_left_width_percent": 45,
  "editor_width_percent": 75,
  "editor_height_percent": 70,
  "commit_width_percent": 50,
  "commit_height_percent": 15,
  "palette_width_percent": 55,
  "palette_height_percent": 45,
  "agent_panel_open": true,
  "agent_panel_width_percent": 32,
  "agent_panel_position": "right",
  "terminal_maximized": "none",
  "terminal_default_dir": null,
  "agent_launchers": [
    { "name": "Claude", "command": "claude", "active": true, "auto_resume": true },
    { "name": "Antigravity", "command": "agy", "active": true, "auto_resume": true },
    { "name": "Codex", "command": "codex", "active": true, "auto_resume": true },
    { "name": "OpenCode", "command": "opencode", "active": true, "auto_resume": true },
    { "name": "Pi", "command": "pi", "active": true, "auto_resume": true }
  ],
  "terminal_commands": [],
  "open_folder_command": null,
  "projects": [],
  "last_project": null,
  "tab_size": 2,
  "insert_spaces": true,
  "diff_ignore_whitespace": true,
  "diff_context_lines": 3,
  "diff_wrap": false,
  "auto_copy_selection": true,
  "mouse_capture": true
}
"#
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettingsValidationError {
    line: usize,
    message: String,
    is_unknown_key: bool,
}

const KNOWN_SETTING_KEYS: &[&str] = &[
    "theme",
    "keybindings",
    "top_height_percent",
    "sidebar_width_percent",
    "files_height_percent",
    "status_left_width_percent",
    "editor_width_percent",
    "editor_height_percent",
    "commit_width_percent",
    "commit_height_percent",
    "palette_width_percent",
    "palette_height_percent",
    "agent_panel_open",
    "agent_panel_width_percent",
    "agent_panel_position",
    "terminal_maximized",
    "terminal_default_dir",
    "agent_launchers",
    "terminal_commands",
    "open_folder_command",
    "git_repo_url",
    "git_commit_url",
    "projects",
    "last_project",
    "tab_size",
    "insert_spaces",
    "diff_ignore_whitespace",
    "diff_context_lines",
    "diff_wrap",
    "auto_copy_selection",
    "mouse_capture",
];

fn line_number_at_offset(raw: &str, offset: usize) -> usize {
    raw[..offset.min(raw.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn suggest_setting_key(unknown: &str) -> Option<&'static str> {
    let lower = unknown.to_ascii_lowercase();
    KNOWN_SETTING_KEYS
        .iter()
        .filter_map(|&k| {
            let d = levenshtein_distance(&lower, k);
            (d <= 3).then_some((d, k))
        })
        .min_by_key(|&(d, _)| d)
        .map(|(_, k)| k)
}

impl Settings {
    #[cfg(test)]
    fn from_json_str(raw: &str) -> Result<Self, String> {
        let (settings, errors) = Self::parse_settings_json(raw);
        if let Some(err) = errors.into_iter().find(|e| !e.is_unknown_key) {
            return Err(format!("L{}: {}", err.line, err.message));
        }
        Ok(settings)
    }

    fn validate_json_str(raw: &str) -> Vec<SettingsValidationError> {
        Self::parse_settings_json(raw).1
    }

    fn apply_json_str(&mut self, raw: &str) -> Result<Option<String>, String> {
        let errs = self.apply_json_into(raw);
        if let Some(err) = errs.iter().find(|e| !e.is_unknown_key) {
            return Err(format!("L{}: {}", err.line, err.message));
        }
        if let Some(first_unknown) = errs.into_iter().find(|e| e.is_unknown_key) {
            return Ok(Some(format!(
                "L{}: {}",
                first_unknown.line, first_unknown.message
            )));
        }
        Ok(None)
    }

    fn parse_settings_json(raw: &str) -> (Self, Vec<SettingsValidationError>) {
        let mut s = Self::default();
        let errors = s.apply_json_into(raw);
        (s, errors)
    }

    fn apply_json_into(&mut self, raw: &str) -> Vec<SettingsValidationError> {
        let mut errors = Vec::new();
        let leading_ws = raw.len() - raw.trim_start().len();
        let trimmed = raw.trim();
        if !trimmed.starts_with('{') {
            errors.push(SettingsValidationError {
                line: line_number_at_offset(raw, leading_ws),
                message: "Expected JSON object".to_string(),
                is_unknown_key: false,
            });
            return errors;
        }
        if !trimmed.ends_with('}') {
            let end_offset = leading_ws + trimmed.len().saturating_sub(1);
            errors.push(SettingsValidationError {
                line: line_number_at_offset(raw, end_offset),
                message: "Expected JSON object".to_string(),
                is_unknown_key: false,
            });
            return errors;
        }

        let inner_offset = leading_ws + 1;
        let inner = &trimmed[1..trimmed.len() - 1];
        let entries = match split_json_top_level_with_offsets(inner, ',') {
            Ok(v) => v,
            Err((rel_off, message)) => {
                errors.push(SettingsValidationError {
                    line: line_number_at_offset(raw, inner_offset + rel_off),
                    message,
                    is_unknown_key: false,
                });
                return errors;
            }
        };

        for (rel_entry_off, entry_raw) in entries {
            let entry_ws = entry_raw.len() - entry_raw.trim_start().len();
            let entry = entry_raw.trim();
            if entry.is_empty() {
                continue;
            }
            let entry_abs = inner_offset + rel_entry_off + entry_ws;
            let entry_line = line_number_at_offset(raw, entry_abs);
            let (k_raw, v_raw) = match split_json_key_value(entry) {
                Ok(kv) => kv,
                Err(message) => {
                    errors.push(SettingsValidationError {
                        line: entry_line,
                        message,
                        is_unknown_key: false,
                    });
                    continue;
                }
            };
            let key = match unquote_json(k_raw.trim()) {
                Ok(k) => k,
                Err(message) => {
                    errors.push(SettingsValidationError {
                        line: entry_line,
                        message,
                        is_unknown_key: false,
                    });
                    continue;
                }
            };
            let val_ws = v_raw.len() - v_raw.trim_start().len();
            let val = v_raw.trim();
            let val_abs = entry_abs + k_raw.len() + 1 + val_ws;
            let val_line = line_number_at_offset(raw, val_abs);

            let apply_res: Result<(), String> = (|| {
                match key {
                    "theme" => {
                        self.theme_path = parse_optional_path(val)?;
                    }
                    "keybindings" => {
                        self.keybindings_path = parse_optional_path(val)?;
                    }
                    "top_height_percent" => {
                        self.top_height_percent = parse_percent(val, "top_height_percent")?;
                    }
                    "sidebar_width_percent" => {
                        self.sidebar_width_percent = parse_percent(val, "sidebar_width_percent")?;
                    }
                    "files_height_percent" => {
                        self.files_height_percent = parse_percent(val, "files_height_percent")?;
                    }
                    "status_left_width_percent" => {
                        self.status_left_width_percent =
                            parse_percent(val, "status_left_width_percent")?;
                    }
                    "editor_width_percent" => {
                        self.editor_width_percent =
                            parse_percent_range(val, "editor_width_percent", 10, 95)?;
                    }
                    "editor_height_percent" => {
                        self.editor_height_percent =
                            parse_percent_range(val, "editor_height_percent", 10, 95)?;
                    }
                    "commit_width_percent" => {
                        self.commit_width_percent =
                            parse_percent_range(val, "commit_width_percent", 10, 95)?;
                    }
                    "commit_height_percent" => {
                        self.commit_height_percent =
                            parse_percent_range(val, "commit_height_percent", 10, 95)?;
                    }
                    "palette_width_percent" => {
                        self.palette_width_percent =
                            parse_percent_range(val, "palette_width_percent", 10, 95)?;
                    }
                    "palette_height_percent" => {
                        self.palette_height_percent =
                            parse_percent_range(val, "palette_height_percent", 10, 95)?;
                    }
                    "agent_panel_open" => {
                        self.agent_panel_open = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!("Invalid boolean for agent_panel_open: {val}"));
                            }
                        };
                    }
                    "agent_panel_width_percent" => {
                        self.agent_panel_width_percent =
                            parse_percent(val, "agent_panel_width_percent")?;
                    }
                    "agent_panel_position" => {
                        self.agent_panel_position = match unquote_json(val)?
                            .trim()
                            .to_lowercase()
                            .as_str()
                        {
                            "left" => AgentPanelPosition::Left,
                            "right" => AgentPanelPosition::Right,
                            other => {
                                return Err(format!(
                                    "Invalid agent_panel_position: {other} (expected left or right)"
                                ));
                            }
                        };
                    }
                    "terminal_maximized" => {
                        self.terminal_maximized = match unquote_json(val)?
                            .trim()
                            .to_lowercase()
                            .as_str()
                        {
                            "none" => TerminalMaximized::None,
                            "local" => TerminalMaximized::Local,
                            "remote" => TerminalMaximized::Remote,
                            other => {
                                return Err(format!(
                                    "Invalid terminal_maximized: {other} (expected none, local or remote)"
                                ));
                            }
                        };
                    }
                    "agent_launchers" => {
                        self.agent_launchers = parse_agent_launchers(val)?;
                    }
                    "terminal_commands" => {
                        self.terminal_commands = parse_terminal_commands(val)?;
                    }
                    "terminal_default_dir" => {
                        self.terminal_default_dir = parse_optional_path(val)?;
                    }
                    "open_folder_command" => {
                        if val == "null" {
                            self.open_folder_command = None;
                        } else {
                            let raw_cmd = parse_json_string(val)?.trim().to_string();
                            self.open_folder_command = if raw_cmd.is_empty() {
                                None
                            } else {
                                Some(raw_cmd)
                            };
                        }
                    }
                    "git_repo_url" => {
                        self.git_repo_url = parse_optional_path(val)?;
                    }
                    "git_commit_url" => {
                        self.git_commit_url = parse_optional_path(val)?;
                    }
                    "projects" => {
                        self.projects = parse_string_array(val, "projects")?;
                    }
                    "last_project" => {
                        if val == "null" {
                            self.last_project = None;
                        } else {
                            let raw_path = parse_json_string(val)?.trim().to_string();
                            self.last_project = if raw_path.is_empty() {
                                None
                            } else {
                                Some(raw_path)
                            };
                        }
                    }
                    "tab_size" => {
                        let n: usize = val
                            .parse()
                            .map_err(|_| format!("Invalid number for tab_size: {val}"))?;
                        self.tab_size = n.clamp(1, 16);
                    }
                    "insert_spaces" => {
                        self.insert_spaces = match val {
                            "true" => true,
                            "false" => false,
                            _ => return Err(format!("Invalid boolean for insert_spaces: {val}")),
                        };
                    }
                    "diff_ignore_whitespace" => {
                        self.diff_ignore_whitespace = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for diff_ignore_whitespace: {val}"
                                ));
                            }
                        };
                    }
                    "diff_context_lines" => {
                        let n: u32 = val
                            .parse()
                            .map_err(|_| format!("Invalid number for diff_context_lines: {val}"))?;
                        self.diff_context_lines = n.min(100);
                    }
                    "diff_wrap" => {
                        self.diff_wrap = match val {
                            "true" => true,
                            "false" => false,
                            _ => return Err(format!("Invalid boolean for diff_wrap: {val}")),
                        };
                    }
                    "auto_copy_selection" => {
                        self.auto_copy_selection = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for auto_copy_selection: {val}"
                                ));
                            }
                        };
                    }
                    "mouse_capture" => {
                        self.mouse_capture = match val {
                            "true" => true,
                            "false" => false,
                            _ => return Err(format!("Invalid boolean for mouse_capture: {val}")),
                        };
                    }
                    _ => {
                        let message = match suggest_setting_key(key) {
                            Some(suggestion) => {
                                format!(
                                    "Unknown setting \"{key}\" (did you mean \"{suggestion}\"?)"
                                )
                            }
                            None => format!("Unknown setting \"{key}\""),
                        };
                        errors.push(SettingsValidationError {
                            line: entry_line,
                            message,
                            is_unknown_key: true,
                        });
                    }
                }
                Ok(())
            })();
            if let Err(message) = apply_res {
                errors.push(SettingsValidationError {
                    line: val_line,
                    message,
                    is_unknown_key: false,
                });
            }
        }
        errors
    }

    fn apply_theme_and_keybindings(
        &mut self,
        settings_path: &Path,
        load_theme: bool,
        load_kb: bool,
        warnings: &mut Vec<String>,
    ) {
        if load_theme {
            if let Some(ref theme_spec) = self.theme_path {
                let resolved = resolve_config_path(settings_path, theme_spec);
                match fs::read_to_string(&resolved)
                    .map_err(|e| e.to_string())
                    .and_then(|theme_raw| Theme::from_json_str(&theme_raw))
                {
                    Ok(theme) => self.theme = theme,
                    Err(e) => {
                        self.theme = Theme::default();
                        warnings.push(format!(
                            "Theme error ({}): {e} (using defaults)",
                            resolved.display()
                        ));
                    }
                }
            } else {
                self.theme = Theme::default();
            }
        }
        if load_kb {
            if let Some(ref kb_spec) = self.keybindings_path {
                let resolved = resolve_config_path(settings_path, kb_spec);
                match fs::read_to_string(&resolved)
                    .map_err(|e| e.to_string())
                    .and_then(|kb_raw| ShortcutsConfig::from_json_val(&kb_raw))
                {
                    Ok(shortcuts) => self.shortcuts = shortcuts,
                    Err(e) => {
                        self.shortcuts = ShortcutsConfig::default();
                        warnings.push(format!(
                            "Keybindings error ({}): {e} (using defaults)",
                            resolved.display()
                        ));
                    }
                }
            } else {
                self.shortcuts = ShortcutsConfig::default();
            }
        }
    }

    fn load_from_file(settings_path: &Path) -> Result<(Self, Option<String>), String> {
        let raw = fs::read_to_string(settings_path).map_err(|e| e.to_string())?;
        let mut s = Self::default();
        let mut warnings = Vec::new();
        if let Some(unknown_warn) = s.apply_json_str(&raw)? {
            warnings.push(format!("Settings warning: {unknown_warn}"));
        }
        s.apply_theme_and_keybindings(settings_path, true, true, &mut warnings);
        let warning = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join("; "))
        };
        Ok((s, warning))
    }
}

fn parse_optional_path(val: &str) -> Result<Option<String>, String> {
    if val == "null" {
        return Ok(None);
    }
    let raw_path = parse_json_string(val)?.trim().to_string();
    Ok(if raw_path.is_empty() {
        None
    } else {
        Some(raw_path)
    })
}

fn resolve_config_path(settings_path: &Path, spec: &str) -> PathBuf {
    let expanded = if let Some(rest) = spec.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(rest)
        } else {
            PathBuf::from(spec)
        }
    } else {
        PathBuf::from(spec)
    };
    if expanded.is_absolute() {
        return expanded;
    }
    if let Some(parent) = settings_path.parent()
        && !parent.as_os_str().is_empty()
    {
        return parent.join(expanded);
    }
    expanded
}

/// Splits a JSON fragment at `delimiter` only at nesting depth 0 (outside strings, objects, and arrays),
/// returning `(byte_offset, slice)` for each part or `(byte_offset, error_message)` on syntax errors.
fn split_json_top_level_with_offsets(
    input: &str,
    delimiter: char,
) -> Result<Vec<(usize, &str)>, (usize, String)> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut start = 0usize;
    let mut last_open_string = 0usize;
    let mut last_open_bracket = 0usize;

    for (idx, ch) in input.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                last_open_string = idx;
            }
            '{' | '[' => {
                if depth == 0 {
                    last_open_bracket = idx;
                }
                depth += 1;
            }
            '}' | ']' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| (idx, "Unexpected closing bracket in JSON".to_string()))?;
            }
            c if c == delimiter && depth == 0 => {
                parts.push((start, &input[start..idx]));
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if in_string {
        return Err((last_open_string, "Unterminated string in JSON".to_string()));
    }
    if depth != 0 {
        return Err((
            last_open_bracket,
            "Unterminated bracket in JSON".to_string(),
        ));
    }
    parts.push((start, &input[start..]));
    Ok(parts)
}

/// Splits a JSON fragment at `delimiter` only at nesting depth 0 (outside strings, objects, and arrays).
fn split_json_top_level(input: &str, delimiter: char) -> Result<Vec<&str>, String> {
    split_json_top_level_with_offsets(input, delimiter)
        .map(|parts| parts.into_iter().map(|(_, s)| s).collect())
        .map_err(|(_, msg)| msg)
}

fn split_json_key_value(entry: &str) -> Result<(&str, &str), String> {
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in entry.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            ':' => return Ok((&entry[..idx], &entry[idx + 1..])),
            _ => {}
        }
    }
    Err(format!("Invalid entry: {entry}"))
}

fn parse_agent_launchers(val: &str) -> Result<Vec<AgentLauncher>, String> {
    let trimmed = val.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(|| "Expected JSON array for agent_launchers".to_string())?;

    let mut launchers = Vec::new();
    for item in split_json_top_level(inner, ',')? {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let obj_inner = item
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| format!("Expected JSON object in agent_launchers: {item}"))?;
        let mut name: Option<String> = None;
        let mut command: Option<String> = None;
        let mut active = true;
        let mut auto_resume = true;
        for field in split_json_top_level(obj_inner, ',')? {
            let field = field.trim();
            if field.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = split_json_key_value(field)?;
            let k = unquote_json(k_raw.trim())?;
            let v_trimmed = v_raw.trim();
            match k {
                "name" => name = Some(unquote_json(v_trimmed)?.to_string()),
                "command" => command = Some(unquote_json(v_trimmed)?.to_string()),
                "active" => {
                    active = match v_trimmed {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(format!(
                                "Invalid boolean for 'active' in agent_launchers item: {item}"
                            ));
                        }
                    };
                }
                "auto_resume" => {
                    auto_resume = match v_trimmed {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(format!(
                                "Invalid boolean for 'auto_resume' in agent_launchers item: {item}"
                            ));
                        }
                    };
                }
                _ => {}
            }
        }
        let name = name
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| format!("Missing 'name' in agent_launchers item: {item}"))?;
        let command = command
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| format!("Missing 'command' in agent_launchers item: {item}"))?;
        launchers.push(AgentLauncher {
            name,
            command,
            active,
            auto_resume,
        });
    }
    Ok(launchers)
}

/// Extracts the executable token from a shell command, skipping leading
/// `KEY=VALUE` environment assignments and expanding a leading `~/`.
fn extract_agent_executable(command: &str) -> Option<String> {
    let mut s = command.trim();
    while !s.is_empty() {
        let (token, rest) = if let Some(first) = s.chars().next()
            && (first == '"' || first == '\'')
        {
            let after_quote = &s[first.len_utf8()..];
            if let Some(end) = after_quote.find(first) {
                (&after_quote[..end], after_quote[end + first.len_utf8()..].trim_start())
            } else {
                (after_quote, "")
            }
        } else {
            match s.find(char::is_whitespace) {
                Some(idx) => (&s[..idx], s[idx..].trim_start()),
                None => (s, ""),
            }
        };

        if token.is_empty() {
            s = rest;
            continue;
        }
        if let Some((k, _)) = token.split_once('=')
            && !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            s = rest;
            continue;
        }
        return Some(expand_home_tilde(token));
    }
    None
}

fn expand_home_tilde(path: &str) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .ok();
        if let Some(home) = home {
            let suffix = path.strip_prefix('~').unwrap_or("");
            return format!("{home}{suffix}");
        }
    }
    path.to_string()
}

fn is_executable_path(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Checks whether each configured launcher's command resolves to an existing
/// executable/command without ever executing the agent itself.
fn check_agent_launchers_available(launchers: &[AgentLauncher]) -> Vec<bool> {
    let mut results = vec![true; launchers.len()];
    let mut shell_checks: Vec<(usize, String)> = Vec::new();

    for (idx, launcher) in launchers.iter().enumerate() {
        let Some(exe) = extract_agent_executable(&launcher.command) else {
            results[idx] = false;
            continue;
        };
        let is_explicit_path = exe.contains('/')
            || exe.contains('\\')
            || exe.starts_with('.');
        if is_explicit_path {
            results[idx] = is_executable_path(Path::new(&exe));
        } else {
            shell_checks.push((idx, exe));
        }
    }

    if shell_checks.is_empty() {
        return results;
    }

    #[cfg(not(windows))]
    {
        let shell = default_shell();
        let mut cmd = std::process::Command::new(&shell);
        cmd.arg("-lc")
            .arg("for c in \"$@\"; do command -v -- \"$c\" >/dev/null 2>&1 && echo 1 || echo 0; done")
            .arg("micro-ide-check");
        for (_, name) in &shell_checks {
            cmd.arg(name);
        }
        if let Ok(output) = cmd.output()
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for ((idx, _), line) in shell_checks.iter().zip(stdout.lines()) {
                results[*idx] = line.trim() == "1";
            }
        }
    }

    #[cfg(windows)]
    {
        for (idx, name) in &shell_checks {
            if let Ok(status) = std::process::Command::new("where")
                .arg(name)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                results[*idx] = status.success();
            }
        }
    }

    results
}

/// Resolves the shell command for an agent launcher, optionally appending the
/// CLI's resume-last-conversation flag when `resume_last` is enabled.
fn resolve_agent_launch_command(command: &str, resume_last: bool) -> String {
    let trimmed = command.trim();
    if !resume_last || trimmed.is_empty() {
        return command.to_string();
    }
    let mut parts = trimmed.split_whitespace();
    let Some(first) = parts.next() else {
        return command.to_string();
    };
    let bin = Path::new(first)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first);
    let rest: Vec<&str> = parts.collect();
    match bin {
        "claude" | "agy" | "opencode" | "pi" => {
            if rest.iter().any(|arg| {
                matches!(
                    *arg,
                    "--continue"
                        | "-c"
                        | "--resume"
                        | "-r"
                        | "--conversation"
                        | "--session"
                        | "-s"
                        | "--no-session"
                )
            }) {
                command.to_string()
            } else {
                format!("{trimmed} --continue")
            }
        }
        "codex" => {
            if rest.iter().any(|arg| matches!(*arg, "resume" | "continue")) {
                command.to_string()
            } else {
                format!("{trimmed} resume --last")
            }
        }
        _ => command.to_string(),
    }
}

fn parse_terminal_commands(val: &str) -> Result<Vec<TerminalCommand>, String> {
    let trimmed = val.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(|| "Expected JSON array for terminal_commands".to_string())?;

    let mut commands = Vec::new();
    for item in split_json_top_level(inner, ',')? {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let obj_inner = item
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| format!("Expected JSON object in terminal_commands: {item}"))?;
        let mut name: Option<String> = None;
        let mut command: Option<String> = None;
        for field in split_json_top_level(obj_inner, ',')? {
            let field = field.trim();
            if field.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = split_json_key_value(field)?;
            let k = unquote_json(k_raw.trim())?;
            let v = unquote_json(v_raw.trim())?;
            match k {
                "name" => name = Some(v.to_string()),
                "command" => command = Some(v.to_string()),
                _ => {}
            }
        }
        let name = name
            .filter(|n| !n.trim().is_empty())
            .ok_or_else(|| format!("Missing 'name' in terminal_commands item: {item}"))?;
        let command = command
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| format!("Missing 'command' in terminal_commands item: {item}"))?;
        if commands.len() < 10 {
            commands.push(TerminalCommand { name, command });
        }
    }
    Ok(commands)
}

fn parse_string_array(val: &str, key_name: &str) -> Result<Vec<String>, String> {
    let inner = val
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(|| format!("Expected JSON array for {key_name}"))?;
    let mut items = Vec::new();
    for item in split_json_top_level(inner, ',')? {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let s = parse_json_string(item)?.trim().to_string();
        if !s.is_empty() && !items.contains(&s) {
            items.push(s);
        }
    }
    Ok(items)
}

fn parse_agent_queue_json(raw: &str) -> Result<Vec<String>, String> {
    let inner = raw
        .trim()
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(|| "Expected JSON array for agent queue".to_string())?;
    let mut items = Vec::new();
    for item in split_json_top_level(inner, ',')? {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let s = parse_json_string(item)?;
        if !s.trim().is_empty() {
            items.push(s);
        }
    }
    Ok(items)
}

fn format_agent_queue_json(queue: &[String]) -> String {
    if queue.is_empty() {
        return "[]\n".to_string();
    }
    let items: Vec<String> = queue
        .iter()
        .map(|s| format!("  {}", escape_json_string(s)))
        .collect();
    format!("[\n{}\n]\n", items.join(",\n"))
}

fn project_agent_queue_path(project_root: &Path) -> PathBuf {
    project_root.join(".micro-ide/queue.json")
}

fn load_agent_queue_from_file(path: &Path) -> Vec<String> {
    if path.as_os_str().is_empty() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_agent_queue_json(&raw).unwrap_or_default()
}

fn escape_json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn find_top_level_json_value_span(raw: &str, target_key: &str) -> Option<(usize, usize)> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= len || bytes[i] != b'{' {
        return None;
    }
    i += 1;

    let skip_ws = |idx: &mut usize| {
        while *idx < len && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    let skip_string = |idx: &mut usize| -> Option<()> {
        if *idx >= len || bytes[*idx] != b'"' {
            return None;
        }
        *idx += 1;
        while *idx < len {
            if bytes[*idx] == b'\\' {
                *idx += 2;
                continue;
            }
            if bytes[*idx] == b'"' {
                *idx += 1;
                return Some(());
            }
            *idx += 1;
        }
        None
    };

    loop {
        skip_ws(&mut i);
        if i >= len || bytes[i] == b'}' {
            return None;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        let key_start = i;
        skip_string(&mut i)?;
        let key_end = i;
        let key_str = parse_json_string(&raw[key_start..key_end]).ok()?;

        skip_ws(&mut i);
        if i >= len || bytes[i] != b':' {
            return None;
        }
        i += 1;
        skip_ws(&mut i);
        let val_start = i;

        let mut depth = 0usize;
        let mut in_str = false;
        let mut escaped = false;
        while i < len {
            let b = bytes[i];
            if in_str {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_str = false;
                }
                i += 1;
                continue;
            }
            match b {
                b'"' => {
                    in_str = true;
                    i += 1;
                }
                b'{' | b'[' => {
                    depth += 1;
                    i += 1;
                }
                b'}' | b']' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    i += 1;
                }
                b',' if depth == 0 => break,
                _ => {
                    i += 1;
                }
            }
        }
        let val_end = raw[val_start..i].trim_end().len() + val_start;
        if key_str == target_key {
            return Some((val_start, val_end));
        }
    }
}

fn upsert_json_value(raw: &str, key: &str, value_json: &str) -> Option<String> {
    if let Some((val_start, val_end)) = find_top_level_json_value_span(raw, key) {
        let mut out = String::with_capacity(raw.len() + value_json.len());
        out.push_str(&raw[..val_start]);
        out.push_str(value_json);
        out.push_str(&raw[val_end..]);
        return Some(out);
    }

    let close_brace = raw.rfind('}')?;
    let before = raw[..close_brace].trim_end();
    let needs_comma = !before.ends_with('{') && !before.ends_with(',');
    let mut out = String::with_capacity(raw.len() + key.len() + value_json.len() + 16);
    out.push_str(before);
    if needs_comma {
        out.push(',');
    }
    out.push_str(&format!("\n  \"{key}\": {value_json}\n"));
    out.push_str(&raw[close_brace..]);
    Some(out)
}

#[cfg(test)]
fn upsert_json_bool(raw: &str, key: &str, value: bool) -> Option<String> {
    let val_str = if value { "true" } else { "false" };
    let needle = format!("\"{key}\"");
    if let Some(key_pos) = raw.find(&needle) {
        let after_key = &raw[key_pos + needle.len()..];
        let colon_rel = after_key.find(':')?;
        let val_start = key_pos + needle.len() + colon_rel + 1;
        let rest = &raw[val_start..];
        let ws_len = rest.len() - rest.trim_start().len();
        let abs_val_start = val_start + ws_len;
        let trimmed = rest.trim_start();
        let old_len = if trimmed.starts_with("true") {
            4
        } else if trimmed.starts_with("false") {
            5
        } else {
            return None;
        };
        let mut out = String::with_capacity(raw.len() + 2);
        out.push_str(&raw[..abs_val_start]);
        out.push_str(val_str);
        out.push_str(&raw[abs_val_start + old_len..]);
        return Some(out);
    }

    let close_brace = raw.rfind('}')?;
    let before = raw[..close_brace].trim_end();
    let needs_comma = !before.ends_with('{') && !before.ends_with(',');
    let mut out = String::with_capacity(raw.len() + 32);
    out.push_str(before);
    if needs_comma {
        out.push(',');
    }
    out.push_str(&format!("\n  \"{key}\": {val_str}\n"));
    out.push_str(&raw[close_brace..]);
    Some(out)
}

fn unquote_json(s: &str) -> Result<&str, String> {
    s.strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .ok_or_else(|| format!("Expected quoted string: {s}"))
}

fn parse_json_string(val: &str) -> Result<String, String> {
    let inner = unquote_json(val)?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => {
                    return Err(format!("Unsupported escape sequence \\{other} in {val}"));
                }
                None => return Err(format!("Unterminated escape sequence in {val}")),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

fn parse_percent(val: &str, name: &str) -> Result<u16, String> {
    parse_percent_range(val, name, 20, 80)
}

fn parse_percent_range(val: &str, name: &str, min: u16, max: u16) -> Result<u16, String> {
    let n: u16 = val
        .parse()
        .map_err(|_| format!("Invalid number for {name}: {val}"))?;
    Ok(n.clamp(min, max))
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

fn global_settings_file_path() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return Some(
            PathBuf::from(appdata)
                .join("micro-ide")
                .join("settings.json"),
        );
    }
    if let Ok(home) = std::env::var("HOME") {
        return Some(
            PathBuf::from(home)
                .join(".config")
                .join("micro-ide")
                .join("settings.json"),
        );
    }
    None
}

fn settings_file_path() -> PathBuf {
    let local = PathBuf::from(".micro-ide/settings.json");
    if local.exists() {
        return local;
    }
    global_settings_file_path().unwrap_or(local)
}

fn absolutize_settings_path(path: PathBuf) -> PathBuf {
    if path.is_relative() {
        std::env::current_dir()
            .map(|cwd| normalize_path(&cwd.join(&path)))
            .unwrap_or(path)
    } else {
        path
    }
}

fn load_settings_with_global_projects(
    settings_path: &Path,
    global_settings_path: &Path,
) -> Result<(Settings, Option<String>), String> {
    let has_distinct_global =
        !global_settings_path.as_os_str().is_empty() && global_settings_path != settings_path;
    if !has_distinct_global {
        ensure_settings_file(settings_path);
        return match Settings::load_from_file(settings_path) {
            Ok((s, Some(warn))) => Ok((s, Some(format!("[global] {warn}")))),
            Ok((s, None)) => Ok((s, None)),
            Err(e) => Err(format!("[global] {e}")),
        };
    }

    ensure_settings_file(global_settings_path);
    let mut warnings = Vec::new();
    let mut global_err: Option<String> = None;
    let mut settings = match Settings::load_from_file(global_settings_path) {
        Ok((global, g_warn)) => {
            if let Some(w) = g_warn {
                warnings.push(format!("[global] {w}"));
            }
            global
        }
        Err(ge) => {
            global_err = Some(format!("[global] {ge}"));
            Settings::default()
        }
    };

    if settings_path.exists() {
        let mut local_raw =
            fs::read_to_string(settings_path).map_err(|e| format!("[local] {e}"))?;
        if let Some(migrated) = migrate_settings_json(&local_raw, Settings::default_json(), false) {
            let _ = fs::write(settings_path, &migrated);
            local_raw = migrated;
        }
        let global_theme_spec = settings.theme_path.clone();
        let global_kb_spec = settings.keybindings_path.clone();
        let global_projects = settings.projects.clone();
        let global_last_project = settings.last_project.clone();

        match settings.apply_json_str(&local_raw) {
            Ok(Some(l_warn)) => warnings.push(format!("Settings warning [local]: {l_warn}")),
            Ok(None) => {}
            Err(le) => {
                return Err(match global_err {
                    Some(ge) => format!("{ge}; [local] {le}"),
                    None => format!("[local] {le}"),
                });
            }
        }

        settings.projects = global_projects;
        settings.last_project = global_last_project;

        let mut local_asset_warns = Vec::new();
        let load_local_theme = settings.theme_path != global_theme_spec;
        let load_local_kb = settings.keybindings_path != global_kb_spec;
        settings.apply_theme_and_keybindings(
            settings_path,
            load_local_theme,
            load_local_kb,
            &mut local_asset_warns,
        );
        for w in local_asset_warns {
            warnings.push(format!("[local] {w}"));
        }
    }

    if let Some(ge) = global_err {
        warnings.insert(0, format!("Settings error {ge} (using local/defaults)"));
    }

    let warning = if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("; "))
    };
    Ok((settings, warning))
}

const DEPRECATED_SETTING_KEYS: &[&str] = &["agent_resume_last_conversation"];

fn migrate_agent_launchers_json(val: &str, default_auto_resume: bool) -> Option<String> {
    let trimmed = val.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?;
    let items = split_json_top_level(inner, ',').ok()?;
    let mut changed = false;
    let mut migrated_items = Vec::new();
    for item in items {
        let item_trimmed = item.trim();
        if item_trimmed.is_empty() {
            continue;
        }
        let Some(obj_inner) = item_trimmed.strip_prefix('{').and_then(|v| v.strip_suffix('}')) else {
            return None;
        };
        let mut has_active = false;
        let mut has_auto_resume = false;
        for field in split_json_top_level(obj_inner, ',').ok()? {
            let field = field.trim();
            if field.is_empty() {
                continue;
            }
            let (k_raw, _) = split_json_key_value(field).ok()?;
            match unquote_json(k_raw.trim()).ok()? {
                "active" => has_active = true,
                "auto_resume" => has_auto_resume = true,
                _ => {}
            }
        }
        if has_active && has_auto_resume {
            migrated_items.push(item_trimmed.to_string());
        } else {
            changed = true;
            let mut extras = Vec::new();
            if !has_active {
                extras.push("\"active\": true".to_string());
            }
            if !has_auto_resume {
                extras.push(format!("\"auto_resume\": {default_auto_resume}"));
            }
            let obj_body = obj_inner.trim();
            let updated_obj = if obj_body.is_empty() {
                format!("{{ {} }}", extras.join(", "))
            } else {
                format!("{{ {obj_body}, {} }}", extras.join(", "))
            };
            migrated_items.push(updated_obj);
        }
    }
    if !changed {
        return None;
    }
    if migrated_items.is_empty() {
        Some("[]".to_string())
    } else {
        Some(format!("[\n    {}\n  ]", migrated_items.join(",\n    ")))
    }
}

fn migrate_settings_json(
    raw: &str,
    defaults_json: &str,
    add_missing_defaults: bool,
) -> Option<String> {
    let raw_trimmed = raw.trim();
    let raw_inner = raw_trimmed.strip_prefix('{')?.strip_suffix('}')?;
    let mut kept_entries: Vec<(String, String)> = Vec::new();
    let mut removed_or_modified = false;
    let mut migrated_auto_resume = true;

    for entry in split_json_top_level(raw_inner, ',').ok()? {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (k_raw, v_raw) = split_json_key_value(entry).ok()?;
        let key = unquote_json(k_raw.trim()).ok()?;
        let val = v_raw.trim();
        if DEPRECATED_SETTING_KEYS.contains(&key) {
            if key == "agent_resume_last_conversation" && val == "false" {
                migrated_auto_resume = false;
            }
            removed_or_modified = true;
            continue;
        }
        kept_entries.push((key.to_string(), val.to_string()));
    }

    for (key, val) in &mut kept_entries {
        if key == "agent_launchers"
            && let Some(updated_launchers) =
                migrate_agent_launchers_json(val, migrated_auto_resume)
        {
            *val = updated_launchers;
            removed_or_modified = true;
        }
    }

    let mut missing_entries = Vec::new();
    if add_missing_defaults {
        let def_inner = defaults_json.trim().strip_prefix('{')?.strip_suffix('}')?;
        for entry in split_json_top_level(def_inner, ',').ok()? {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (k_raw, v_raw) = split_json_key_value(entry).ok()?;
            let key = unquote_json(k_raw.trim()).ok()?;
            if !kept_entries.iter().any(|(k, _)| k == key) {
                missing_entries.push((key.to_string(), v_raw.trim().to_string()));
            }
        }
    }

    if !removed_or_modified && missing_entries.is_empty() {
        return None;
    }

    if !removed_or_modified {
        let formatted_missing: Vec<String> = missing_entries
            .into_iter()
            .map(|(k, v)| format!("  \"{k}\": {v}"))
            .collect();
        let close_brace = raw.rfind('}')?;
        let before = raw[..close_brace].trim_end();
        let needs_comma = !before.ends_with('{') && !before.ends_with(',');
        let mut out = String::with_capacity(
            raw.len() + formatted_missing.iter().map(|s| s.len() + 2).sum::<usize>(),
        );
        out.push_str(before);
        if needs_comma {
            out.push(',');
        }
        out.push('\n');
        out.push_str(&formatted_missing.join(",\n"));
        out.push('\n');
        out.push_str(&raw[close_brace..]);
        return Some(out);
    }

    kept_entries.extend(missing_entries);
    if kept_entries.is_empty() {
        return Some("{\n}\n".to_string());
    }
    let body: Vec<String> = kept_entries
        .into_iter()
        .map(|(k, v)| format!("  \"{k}\": {v}"))
        .collect();
    Some(format!("{{\n{}\n}}\n", body.join(",\n")))
}

fn merge_missing_default_settings(raw: &str, defaults_json: &str) -> Option<String> {
    migrate_settings_json(raw, defaults_json, true)
}

fn ensure_local_settings_file(path: &Path) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, "{\n}\n");
    }
}

fn ensure_settings_file(path: &Path) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, Settings::default_json());
    } else if let Ok(raw) = fs::read_to_string(path)
        && let Some(updated) = merge_missing_default_settings(&raw, Settings::default_json())
    {
        let _ = fs::write(path, updated);
    }
    if let Some(parent) = path.parent() {
        let themes_dir = parent.join("themes");
        let default_theme_path = themes_dir.join("default.json");
        if !default_theme_path.exists() {
            let _ = fs::create_dir_all(&themes_dir);
            let _ = fs::write(&default_theme_path, Theme::default_json());
        }
        let default_keybindings_path = parent.join("keybindings.json");
        if !default_keybindings_path.exists() {
            let _ = fs::write(&default_keybindings_path, ShortcutsConfig::default_json());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileStatus {
    New,
    Modified,
    Deleted,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct FileEntry {
    path: String,
    status: FileStatus,
    stats: DiffStats,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct DiffStats {
    insertions: usize,
    deletions: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ParentDiffStats {
    base_branch: String,
    files_changed: usize,
    stats: DiffStats,
}

fn diff_stat_spans(stats: DiffStats, theme: &Theme) -> Vec<Span<'static>> {
    let add_color = if stats.insertions == 0 {
        theme.muted_color
    } else {
        theme.diff_add_color
    };
    let del_color = if stats.deletions == 0 {
        theme.muted_color
    } else {
        theme.diff_del_color
    };
    vec![
        Span::styled(" · ", Style::default().fg(theme.muted_color)),
        Span::styled(
            format!("+{}", stats.insertions),
            Style::default().fg(add_color),
        ),
        Span::raw(" "),
        Span::styled(
            format!("-{}", stats.deletions),
            Style::default().fg(del_color),
        ),
    ]
}

fn truncate_with_ellipsis(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    match max_chars {
        0 => String::new(),
        1 => "…".to_string(),
        n => {
            let mut out: String = s.chars().take(n - 1).collect();
            out.push('…');
            out
        }
    }
}

fn parent_summary_line(parent: &ParentDiffStats, max_width: u16, theme: &Theme) -> Line<'static> {
    let count_suffix = format!(" ({})", parent.files_changed);
    let stats_text_len = format!(
        " · +{} -{}",
        parent.stats.insertions, parent.stats.deletions
    )
    .chars()
    .count();
    let fixed_chars = "  vs ".chars().count() + count_suffix.chars().count() + stats_text_len;
    let avail = (max_width as usize).saturating_sub(fixed_chars);
    let branch = truncate_with_ellipsis(&parent.base_branch, avail);
    let mut spans = vec![Span::styled(
        format!("  vs {branch}{count_suffix}"),
        Style::default().fg(theme.status_color),
    )];
    spans.extend(diff_stat_spans(parent.stats, theme));
    Line::from(spans)
}

fn files_summary_line(file_count: usize, stats: DiffStats, theme: &Theme) -> Line<'static> {
    let noun = if file_count == 1 { "file" } else { "files" };
    let mut spans = vec![Span::styled(
        format!("  {file_count} {noun}"),
        Style::default().fg(theme.status_color),
    )];
    spans.extend(diff_stat_spans(stats, theme));
    Line::from(spans)
}

fn files_panel_rows(
    area: Rect,
    show_parent_summary: bool,
) -> (Rect, Option<Rect>, Option<Rect>, Rect) {
    if show_parent_summary && area.height >= 4 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(area);
        (rows[0], Some(rows[1]), Some(rows[2]), rows[3])
    } else if area.height >= 3 {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .split(area);
        (rows[0], None, Some(rows[1]), rows[2])
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Fill(1)])
            .split(area);
        (rows[0], None, None, rows[1])
    }
}

impl FileStatus {
    fn from_git2(status: Status) -> Self {
        if status.intersects(Status::WT_DELETED)
            || (status.intersects(Status::INDEX_DELETED) && !status.intersects(Status::WT_NEW))
        {
            Self::Deleted
        } else if status.intersects(Status::INDEX_NEW | Status::WT_NEW) {
            Self::New
        } else {
            Self::Modified
        }
    }

    fn badge(self) -> &'static str {
        match self {
            Self::New => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
        }
    }

    fn color(self, theme: &Theme) -> Color {
        match self {
            Self::New => theme.diff_add_color,
            Self::Modified => theme.accent_color,
            Self::Deleted => theme.diff_del_color,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EditorPrompt {
    None,
    GotoLine,
    Search,
    ConfirmSave,
}

#[derive(Clone, PartialEq, Eq, Debug)]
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

#[derive(Clone, PartialEq, Eq, Debug)]
struct WorktreeEntry {
    path: PathBuf,
    branch: String,
    branch_ref: Option<String>,
    head_short: String,
    is_main: bool,
    is_current: bool,
    is_dirty: bool,
    is_locked: bool,
    is_prunable: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum WorktreeModalMode {
    List,
    ConfirmUnsavedSwitch {
        target_path: PathBuf,
    },
    ConfirmDelete {
        target: WorktreeEntry,
        force: bool,
        delete_branch: bool,
    },
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum WorktreeDeleteOutcome {
    Removed { note: String },
    RemovedBranchFailed { message: String },
    Failed { error: String },
}

enum WorktreeListUpdate {
    Entries(Result<Vec<WorktreeEntry>, String>),
    DirtyFlags(Vec<(PathBuf, bool)>),
}

struct GitRefreshSnapshot {
    generation: u64,
    files: Vec<FileEntry>,
    files_diff_stats: DiffStats,
    parent_diff_stats: Option<ParentDiffStats>,
    history: Vec<HistoryEntry>,
    history_has_more: bool,
    history_branch_commit_count: usize,
    diff_lines: Option<Vec<Line<'static>>>,
    reset_scroll: bool,
    status_override: Option<String>,
}

struct HistoryLoadSnapshot {
    generation: u64,
    entries: Vec<HistoryEntry>,
    has_more: bool,
    branch_commit_count: usize,
    reset_selected: bool,
    branch_only_empty_hint: bool,
}

struct DiffLoadSnapshot {
    generation: u64,
    lines: Vec<Line<'static>>,
    reset_scroll: bool,
    clear_loading_status: bool,
}

#[derive(Clone, Debug)]
struct WorktreeModalState {
    entries: Vec<WorktreeEntry>,
    selected: usize,
    query: String,
    mode: WorktreeModalMode,
    error: Option<String>,
}

impl WorktreeModalState {
    fn filtered_entries(&self) -> Vec<&WorktreeEntry> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.branch.to_lowercase().contains(&q)
                    || e.path.to_string_lossy().to_lowercase().contains(&q)
            })
            .collect()
    }

    fn selected_entry(&self) -> Option<&WorktreeEntry> {
        let filtered = self.filtered_entries();
        if filtered.is_empty() {
            None
        } else {
            filtered.get(self.selected.min(filtered.len() - 1)).copied()
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct ProjectEntry {
    raw_path: String,
    path: PathBuf,
    name: String,
    modified: Option<std::time::SystemTime>,
    is_current: bool,
    is_last: bool,
    exists: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum AgentQueueDeleteTarget {
    Selected { index: usize, preview: String },
    All(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BranchDiffFocus {
    Files,
    Diff,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum BranchDiffModalMode {
    View,
    SelectTarget {
        query: String,
        branches: Vec<String>,
        selected: usize,
    },
}

#[derive(Clone, Debug)]
struct BranchDiffFileEntry {
    path: String,
    badge: char,
    insertions: usize,
    deletions: usize,
    diff_lines: Vec<Line<'static>>,
}

#[derive(Clone, Debug)]
struct CommitDetailModalState {
    hash: String,
    author: String,
    date: String,
    branch: String,
    message: String,
    wrap: bool,
    scroll_y: u16,
    scroll_x: u16,
    max_scroll_y: u16,
    max_scroll_x: u16,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum DiffPreviewSource {
    BranchVsTarget,
    CommitVsParent { hash: String },
    CommitVsWorkingTree { hash: String },
}

#[derive(Clone, Debug)]
struct BranchDiffModalState {
    source: DiffPreviewSource,
    current_branch: String,
    target_branch: String,
    files: Vec<BranchDiffFileEntry>,
    selected_file: usize,
    focus: BranchDiffFocus,
    diff_scroll_y: u16,
    diff_scroll_x: u16,
    diff_wrap: bool,
    total_insertions: usize,
    total_deletions: usize,
    diff_viewport_height: u16,
    diff_viewport_width: u16,
    files_list_state: ListState,
    error: Option<String>,
    mode: BranchDiffModalMode,
}

impl BranchDiffModalState {
    fn with_error(
        source: DiffPreviewSource,
        current_branch: impl Into<String>,
        target_branch: impl Into<String>,
        diff_wrap: bool,
        error: impl Into<String>,
    ) -> Self {
        Self {
            source,
            current_branch: current_branch.into(),
            target_branch: target_branch.into(),
            files: Vec::new(),
            selected_file: 0,
            focus: BranchDiffFocus::Files,
            diff_scroll_y: 0,
            diff_scroll_x: 0,
            diff_wrap,
            total_insertions: 0,
            total_deletions: 0,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            files_list_state: ListState::default(),
            error: Some(error.into()),
            mode: BranchDiffModalMode::View,
        }
    }

    fn selected_entry(&self) -> Option<&BranchDiffFileEntry> {
        self.files.get(self.selected_file)
    }

    fn rendered_diff_line_count(&self) -> usize {
        let Some(entry) = self.selected_entry() else {
            return 0;
        };
        if self.diff_wrap && self.diff_viewport_width > 0 {
            wrapped_lines_row_count(&entry.diff_lines, self.diff_viewport_width)
        } else {
            entry.diff_lines.len()
        }
    }

    fn max_diff_vertical_scroll(&self) -> u16 {
        max_vertical_scroll(self.rendered_diff_line_count(), self.diff_viewport_height)
    }

    fn max_diff_horizontal_scroll(&self) -> u16 {
        if self.diff_wrap {
            return 0;
        }
        let Some(entry) = self.selected_entry() else {
            return 0;
        };
        max_horizontal_scroll(&entry.diff_lines, self.diff_viewport_width)
    }

    fn clamp_diff_scroll(&mut self) {
        self.diff_scroll_y = self.diff_scroll_y.min(self.max_diff_vertical_scroll());
        self.diff_scroll_x = self.diff_scroll_x.min(self.max_diff_horizontal_scroll());
    }

    fn filtered_target_branches<'a>(query: &str, branches: &'a [String]) -> Vec<&'a String> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            branches.iter().collect()
        } else {
            branches
                .iter()
                .filter(|b| b.to_lowercase().contains(&q))
                .collect()
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum ProjectModalMode {
    List,
    ConfirmUnsavedSwitch { target_path: PathBuf },
    ConfirmDelete { entry: ProjectEntry },
}

#[derive(Clone, Debug)]
struct ProjectModalState {
    entries: Vec<ProjectEntry>,
    query: String,
    selected: usize,
    mode: ProjectModalMode,
    error: Option<String>,
    status: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum TerminalCommandsModalMode {
    List,
    Form {
        editing_index: Option<usize>,
        command: String,
        alias: String,
        focus_alias: bool,
    },
    ConfirmDelete {
        index: usize,
        name: String,
        command: String,
    },
}

#[derive(Clone, Debug)]
struct TerminalCommandsModalState {
    query: String,
    selected: usize,
    mode: TerminalCommandsModalMode,
    error: Option<String>,
    status: Option<String>,
}

fn filtered_terminal_commands<'a>(
    commands: &'a [TerminalCommand],
    query: &str,
) -> Vec<(usize, &'a TerminalCommand)> {
    let q = query.trim().to_lowercase();
    commands
        .iter()
        .enumerate()
        .filter(|(_, cmd)| {
            q.is_empty()
                || cmd.name.to_lowercase().contains(&q)
                || cmd.command.to_lowercase().contains(&q)
        })
        .collect()
}

fn parse_ssh_config_str(content: &str) -> Vec<SshHostEntry> {
    let mut entries: Vec<SshHostEntry> = Vec::new();
    let mut current_aliases: Vec<String> = Vec::new();
    let mut current_hostname: Option<String> = None;
    let mut current_user: Option<String> = None;

    let flush_block = |entries: &mut Vec<SshHostEntry>,
                       aliases: &mut Vec<String>,
                       hostname: &mut Option<String>,
                       user: &mut Option<String>| {
        if aliases.is_empty() {
            *hostname = None;
            *user = None;
            return;
        }
        let detail = match (user.take(), hostname.take()) {
            (Some(u), Some(h)) => Some(format!("{u}@{h}")),
            (None, Some(h)) => Some(h),
            (Some(u), None) => Some(format!("{u}@")),
            (None, None) => None,
        };
        for alias in aliases.drain(..) {
            if !entries.iter().any(|e| e.alias == alias) {
                let block_detail = detail
                    .as_ref()
                    .filter(|d| d.as_str() != alias.as_str())
                    .cloned();
                entries.push(SshHostEntry {
                    alias,
                    detail: block_detail,
                });
            }
        }
    };

    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else {
            continue;
        };
        let rest: Vec<&str> = parts.collect();
        if rest.is_empty() {
            continue;
        }
        if keyword.eq_ignore_ascii_case("Host") {
            flush_block(
                &mut entries,
                &mut current_aliases,
                &mut current_hostname,
                &mut current_user,
            );
            for pat in rest {
                if !pat.contains('*') && !pat.contains('?') && !pat.starts_with('!') {
                    current_aliases.push(pat.to_string());
                }
            }
        } else if keyword.eq_ignore_ascii_case("Match") {
            flush_block(
                &mut entries,
                &mut current_aliases,
                &mut current_hostname,
                &mut current_user,
            );
        } else if keyword.eq_ignore_ascii_case("HostName") {
            if current_hostname.is_none() {
                current_hostname = Some(rest[0].to_string());
            }
        } else if keyword.eq_ignore_ascii_case("User") && current_user.is_none() {
            current_user = Some(rest[0].to_string());
        }
    }
    flush_block(
        &mut entries,
        &mut current_aliases,
        &mut current_hostname,
        &mut current_user,
    );
    entries
}

fn load_ssh_config_hosts() -> Vec<SshHostEntry> {
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    let Some(home) = home else {
        return Vec::new();
    };
    let path = PathBuf::from(home).join(".ssh").join("config");
    match fs::read_to_string(path) {
        Ok(content) => parse_ssh_config_str(&content),
        Err(_) => Vec::new(),
    }
}

struct PendingAgentQueueSend {
    text: String,
    submit: bool,
}

type GitTagResult = Result<(String, Option<String>), String>;

struct App {
    files: Vec<FileEntry>,
    files_diff_stats: DiffStats,
    parent_diff_stats: Option<ParentDiffStats>,
    selected_file: usize,
    files_list_state: ListState,
    diff_lines: Vec<Line<'static>>,
    history: Vec<HistoryEntry>,
    selected_history: usize,
    history_list_state: ListState,
    history_limit: usize,
    history_has_more: bool,
    history_branch_only: bool,
    history_branch_commit_count: usize,
    focus: Focus,
    status_msg: String,
    commit_popup: bool,
    commit_msg: String,
    commit_and_push: bool,
    pending_commit_push: bool,
    confirm_revert: Option<RevertTarget>,
    confirm_push: Option<String>,
    push_force_with_lease: bool,
    confirm_history_reset: Option<HistoryResetTarget>,
    tag_modal: Option<TagModalState>,
    confirm_agent_queue_delete: Option<AgentQueueDeleteTarget>,
    pending_git_cmd: Option<(
        String,
        std::sync::mpsc::Receiver<Result<std::process::Output, std::io::Error>>,
    )>,
    pending_worktree_delete: Option<std::sync::mpsc::Receiver<WorktreeDeleteOutcome>>,
    pending_worktree_list: Option<std::sync::mpsc::Receiver<WorktreeListUpdate>>,
    pending_git_refresh: Option<std::sync::mpsc::Receiver<GitRefreshSnapshot>>,
    git_refresh_gen: u64,
    pending_history_load: Option<std::sync::mpsc::Receiver<HistoryLoadSnapshot>>,
    history_load_gen: u64,
    pending_diff_load: Option<std::sync::mpsc::Receiver<DiffLoadSnapshot>>,
    diff_load_gen: u64,
    pending_git_commit: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pending_git_revert: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pending_git_reset: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    pending_git_tag: Option<std::sync::mpsc::Receiver<GitTagResult>>,
    worktree_modal: Option<WorktreeModalState>,
    project_modal: Option<ProjectModalState>,
    terminal_commands_modal: Option<TerminalCommandsModalState>,
    branch_diff_modal: Option<BranchDiffModalState>,
    commit_detail_modal: Option<CommitDetailModalState>,
    pending_worktree_cd: Option<PathBuf>,
    pending_terminal_cd: Option<PathBuf>,
    pending_worktree_refresh: Option<String>,
    editing_file: Option<String>,
    editor_buf: String,
    editor_orig_buf: String,
    editor_validation_errors: Vec<SettingsValidationError>,
    editor_cursor: usize,
    editor_scroll: (u16, u16),
    editor_prompt: EditorPrompt,
    editor_prompt_input: String,
    editor_search_query: String,
    editor_cursor_blink: std::time::Instant,
    diff_scroll: u16,
    diff_h_scroll: u16,
    diff_wrap: bool,
    diff_viewport_height: u16,
    diff_viewport_width: u16,
    history_viewport_height: u16,
    palette_open: bool,
    palette_query: String,
    palette_selected: usize,
    mouse_enabled: bool,
    panel_selection: Option<PanelSelection>,
    window_focused: bool,
    should_quit: bool,
    agent_panel_open: bool,
    agent_passthrough: bool,
    agent_selected_launcher: usize,
    agent_active_launcher: Option<usize>,
    agent_launcher_available: Vec<bool>,
    agent_launch_cwd: Option<PathBuf>,
    local_term_cwd: Option<PathBuf>,
    agent_pending_launch: Option<(usize, Option<bool>)>,
    agent_pending_stop: bool,
    agent_error: Option<String>,
    agent_done_notify: bool,
    agent_done_at: Option<Instant>,
    agent_turn_pending: bool,
    agent_turn_started_at: Option<Instant>,
    agent_turn_last_output_at: Option<Instant>,
    agent_turn_output_updates: u64,
    agent_turn_last_seq: u64,
    agent_queue: Vec<String>,
    agent_queue_path: PathBuf,
    agent_queue_selected: usize,
    agent_queue_list_state: ListState,
    agent_queue_editing: Option<AgentQueueEditMode>,
    agent_queue_input: String,
    agent_queue_cursor: usize,
    agent_queue_pending_send: Option<PendingAgentQueueSend>,
    terminal_maximized: TerminalMaximized,
    remote_hosts: Vec<SshHostEntry>,
    remote_selected_host: usize,
    remote_custom_host: String,
    remote_term_state: RemoteTermState,
    remote_pending_connect: Option<String>,
    remote_pending_local: bool,
    remote_pending_disconnect: bool,
    remote_error: Option<String>,
    terminal_pending_command: Option<String>,
    settings: Settings,
    settings_path: PathBuf,
    global_settings_path: PathBuf,
}

impl App {
    fn new() -> Self {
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
            files: Vec::new(),
            files_diff_stats: DiffStats::default(),
            parent_diff_stats: None,
            selected_file: 0,
            files_list_state: ratatui::widgets::ListState::default(),
            diff_lines: Vec::new(),
            history: Vec::new(),
            selected_history: 0,
            history_list_state: ratatui::widgets::ListState::default(),
            history_limit: 25,
            history_has_more: false,
            history_branch_only: false,
            history_branch_commit_count: 0,
            focus: Focus::Term,
            status_msg: init_status,
            commit_popup: false,
            commit_msg: String::new(),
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
            pending_worktree_cd: None,
            pending_terminal_cd: None,
            pending_worktree_refresh: None,
            editing_file: None,
            editor_buf: String::new(),
            editor_orig_buf: String::new(),
            editor_validation_errors: Vec::new(),
            editor_cursor: 0,
            editor_scroll: (0, 0),
            editor_prompt: EditorPrompt::None,
            editor_prompt_input: String::new(),
            editor_search_query: String::new(),
            editor_cursor_blink: std::time::Instant::now(),
            diff_scroll: 0,
            diff_h_scroll: 0,
            diff_wrap: false,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            history_viewport_height: 0,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            mouse_enabled: settings.mouse_capture,
            panel_selection: None,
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
            agent_queue_list_state: ListState::default(),
            agent_queue_editing: None,
            agent_queue_input: String::new(),
            agent_queue_cursor: 0,
            agent_queue_pending_send: None,
            terminal_maximized: settings.terminal_maximized,
            remote_hosts,
            remote_selected_host: 0,
            remote_custom_host: String::new(),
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

    fn reload_settings(&mut self) {
        self.settings_path = absolutize_settings_path(settings_file_path());
        self.global_settings_path = global_settings_file_path()
            .map(absolutize_settings_path)
            .unwrap_or_else(|| self.settings_path.clone());
        match load_settings_with_global_projects(&self.settings_path, &self.global_settings_path) {
            Ok((s, theme_warn)) => {
                self.agent_panel_open = s.agent_panel_open;
                if !self.agent_panel_open && matches!(self.focus, Focus::Agent | Focus::AgentQueue)
                {
                    self.focus = Focus::Files;
                }
                self.terminal_maximized = s.terminal_maximized;
                if (self.focus == Focus::Term
                    && self.terminal_maximized == TerminalMaximized::Remote)
                    || (self.focus == Focus::RemoteTerm
                        && self.terminal_maximized == TerminalMaximized::Local)
                {
                    self.focus = Focus::Files;
                }
                if self.mouse_enabled != s.mouse_capture {
                    self.mouse_enabled = s.mouse_capture;
                    if self.mouse_enabled {
                        let _ = execute!(std::io::stdout(), EnableMouseCapture);
                    } else {
                        let _ = execute!(std::io::stdout(), DisableMouseCapture);
                    }
                }
                if self.diff_wrap != s.diff_wrap {
                    self.diff_wrap = s.diff_wrap;
                    if self.diff_wrap {
                        self.diff_h_scroll = 0;
                    }
                    self.clamp_diff_scroll();
                }
                self.settings = s;
                self.agent_launcher_available =
                    check_agent_launchers_available(&self.settings.agent_launchers);
                self.start_diff_load_async(false, false);
                self.status_msg = match theme_warn {
                    Some(warn) => warn,
                    None => format!("Settings reloaded ({})", self.settings_path.display()),
                };
            }
            Err(e) => {
                self.status_msg = format!("Settings error: {e}");
            }
        }
    }

    fn refresh_editor_validation(&mut self) {
        if let Some(ref path) = self.editing_file
            && self.is_settings_file_path(Path::new(path))
        {
            self.editor_validation_errors = Settings::validate_json_str(&self.editor_buf);
        } else {
            self.editor_validation_errors.clear();
        }
    }

    fn open_editor(&mut self, path: String, content: String) {
        self.editor_buf = content.replace("\r\n", "\n");
        self.editor_orig_buf = self.editor_buf.clone();
        self.editor_cursor = 0;
        self.editor_scroll = (0, 0);
        self.editor_prompt = EditorPrompt::None;
        self.editor_prompt_input.clear();
        self.editor_cursor_blink = std::time::Instant::now();
        self.editing_file = Some(path);
        self.refresh_editor_validation();
    }

    fn save_and_close_editor(&mut self, path: &str) {
        if self.is_settings_file_path(Path::new(path)) {
            self.editor_validation_errors = Settings::validate_json_str(&self.editor_buf);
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

    fn editor_goto_line(&mut self, line_num_1based: usize, viewport: Rect) {
        let total_lines = self.editor_buf.split('\n').count();
        let target_row = line_num_1based.clamp(1, total_lines) - 1;
        self.editor_cursor =
            offset_from_line_col(&self.editor_buf, target_row, 0, self.settings.tab_size);
        ensure_editor_cursor_visible(
            &self.editor_buf,
            self.editor_cursor,
            &mut self.editor_scroll,
            viewport,
            self.settings.tab_size,
        );
    }

    fn editor_find_next(&mut self, from_next_char: bool, viewport: Rect) -> bool {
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

    fn local_settings_file_path(&self) -> PathBuf {
        absolutize_settings_path(resolve_repo_root().join(".micro-ide/settings.json"))
    }

    fn is_settings_file_path(&self, path: &Path) -> bool {
        let normalized = absolutize_settings_path(path.to_path_buf());
        (!self.settings_path.as_os_str().is_empty() && normalized == self.settings_path)
            || (!self.global_settings_path.as_os_str().is_empty()
                && normalized == self.global_settings_path)
            || normalized == self.local_settings_file_path()
    }

    fn open_settings_editor_for(&mut self, path: PathBuf) {
        ensure_settings_file(&path);
        let path_str = path.to_string_lossy().to_string();
        let content =
            fs::read_to_string(&path).unwrap_or_else(|_| Settings::default_json().to_string());
        self.open_editor(path_str, content);
    }

    fn open_global_settings_editor(&mut self) {
        let path = if !self.global_settings_path.as_os_str().is_empty() {
            self.global_settings_path.clone()
        } else {
            global_settings_file_path()
                .map(absolutize_settings_path)
                .unwrap_or_else(|| self.settings_path.clone())
        };
        self.open_settings_editor_for(path);
    }

    fn open_local_settings_editor(&mut self) {
        let path = self.local_settings_file_path();
        ensure_local_settings_file(&path);
        let path_str = path.to_string_lossy().to_string();
        let content = fs::read_to_string(&path).unwrap_or_else(|_| "{\n}\n".to_string());
        self.open_editor(path_str, content);
    }

    fn toggle_mouse(&mut self) {
        self.mouse_enabled = !self.mouse_enabled;
        self.settings.mouse_capture = self.mouse_enabled;
        let val_json = if self.mouse_enabled { "true" } else { "false" };
        self.persist_settings_value("mouse_capture", val_json);
        let key = self.settings.shortcuts.toggle_mouse.primary_display();
        let key_hint = if key.is_empty() { "palette" } else { key };
        if self.mouse_enabled {
            let _ = execute!(std::io::stdout(), EnableMouseCapture);
            self.status_msg =
                format!("Mouse capture: ON ({key_hint} to disable for text selection)");
        } else {
            let _ = execute!(std::io::stdout(), DisableMouseCapture);
            self.status_msg = format!(
                "Mouse capture: OFF (native text selection enabled, {key_hint} to re-enable)"
            );
        }
    }

    fn toggle_auto_copy_selection(&mut self) {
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

    fn finish_panel_selection(&mut self, last_selected_text: &mut Option<String>) {
        let Some(sel) = self.panel_selection.as_ref() else {
            *last_selected_text = None;
            return;
        };
        if sel.anchor == sel.cursor {
            self.panel_selection = None;
            *last_selected_text = None;
            return;
        }
        if self.settings.auto_copy_selection {
            self.panel_selection = None;
            if let Some(text) = last_selected_text.take() {
                self.status_msg = copy_panel_selection_status(&text);
            }
        } else if let Some(ref mut sel) = self.panel_selection {
            sel.is_dragging = false;
        }
    }

    fn copy_active_panel_selection(&mut self, last_selected_text: &mut Option<String>) -> bool {
        if self.panel_selection.is_none() {
            return false;
        }
        self.panel_selection = None;
        if let Some(text) = last_selected_text.take()
            && !text.is_empty()
        {
            self.status_msg = copy_panel_selection_status(&text);
            return true;
        }
        false
    }

    fn persist_settings_value(&self, key: &str, value_json: &str) {
        if self.settings_path.as_os_str().is_empty() {
            return;
        }
        if let Ok(raw) = fs::read_to_string(&self.settings_path)
            && let Some(updated) = upsert_json_value(&raw, key, value_json)
        {
            let _ = fs::write(&self.settings_path, updated);
        }
    }

    fn persist_agent_panel_open(&mut self) {
        self.settings.agent_panel_open = self.agent_panel_open;
        let val_json = if self.agent_panel_open {
            "true"
        } else {
            "false"
        };
        self.persist_settings_value("agent_panel_open", val_json);
    }

    fn persist_agent_panel_position(&self) {
        let val_json = match self.settings.agent_panel_position {
            AgentPanelPosition::Left => "\"left\"",
            AgentPanelPosition::Right => "\"right\"",
        };
        self.persist_settings_value("agent_panel_position", val_json);
    }

    fn persist_terminal_maximized(&mut self) {
        self.settings.terminal_maximized = self.terminal_maximized;
        let val_json = match self.terminal_maximized {
            TerminalMaximized::None => "\"none\"",
            TerminalMaximized::Local => "\"local\"",
            TerminalMaximized::Remote => "\"remote\"",
        };
        self.persist_settings_value("terminal_maximized", val_json);
    }

    fn toggle_agent_panel(&mut self) {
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

    fn is_agent_passthrough_active(&self) -> bool {
        self.agent_passthrough && self.focus == Focus::Agent
    }

    fn toggle_agent_passthrough(&mut self) {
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

    fn toggle_agent_position(&mut self) {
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

    fn request_launch_agent(&mut self, index: usize) {
        self.request_launch_agent_with_resume(index, None);
    }

    fn request_launch_agent_with_resume(&mut self, index: usize, resume_override: Option<bool>) {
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
            self.agent_error = None;
            self.clear_agent_done_notify();
        }
    }

    fn agent_folder_diff_label(&self) -> Option<String> {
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
    fn check_agent_turn_finished(&mut self, bel_seen: bool) -> bool {
        if bel_seen && !self.window_focused {
            self.agent_done_notify = true;
            self.agent_done_at = Some(Instant::now());
            true
        } else {
            false
        }
    }

    /// Clear any pending agent completion notification and stop blinking.
    fn clear_agent_done_notify(&mut self) {
        self.agent_done_notify = false;
        self.agent_done_at = None;
    }

    /// Record that a prompt was submitted to the active agent PTY.
    fn note_agent_turn_submitted(&mut self, now: Instant, output_seq: u64) {
        self.agent_turn_pending = true;
        self.agent_turn_started_at = Some(now);
        self.agent_turn_last_output_at = None;
        self.agent_turn_output_updates = 0;
        self.agent_turn_last_seq = output_seq;
    }

    /// Clear any in-flight agent turn tracking state.
    fn clear_agent_turn_pending(&mut self) {
        self.agent_turn_pending = false;
        self.agent_turn_started_at = None;
        self.agent_turn_last_output_at = None;
        self.agent_turn_output_updates = 0;
    }

    /// Detect when an agent turn finishes via BEL `\x07` or sustained output followed by quiescence.
    /// Returns `(finished, notified_unfocused)`.
    fn poll_agent_turn_finished(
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
    fn should_blink_agent_done(&self, now: Instant) -> bool {
        self.agent_done_notify
            && !self.window_focused
            && self.agent_done_at.is_some_and(|t| {
                (now.saturating_duration_since(t).as_millis() / 500).is_multiple_of(2)
            })
    }

    fn persist_agent_queue(&self) {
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

    fn switch_agent_queue_project(&mut self, new_root: &Path) {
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

    fn start_agent_queue_add(&mut self) {
        self.set_focus(Focus::AgentQueue);
        self.agent_queue_editing = Some(AgentQueueEditMode::Adding);
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
    }

    fn start_agent_queue_edit(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        let msg = self.agent_queue[idx].clone();
        self.set_focus(Focus::AgentQueue);
        self.agent_queue_editing = Some(AgentQueueEditMode::Editing(idx));
        self.agent_queue_cursor = msg.len();
        self.agent_queue_input = msg;
    }

    fn commit_agent_queue_input(&mut self) {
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
        if changed {
            self.persist_agent_queue();
        }
    }

    fn cancel_agent_queue_input(&mut self) {
        self.agent_queue_editing = None;
        self.agent_queue_input.clear();
        self.agent_queue_cursor = 0;
    }

    fn set_focus(&mut self, focus: Focus) {
        let prev = self.focus;
        self.focus = focus;
        self.on_focus_changed(prev);
    }

    fn on_focus_changed(&mut self, prev_focus: Focus) {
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

    fn select_agent_queue(&mut self, idx: usize) {
        if self.agent_queue.is_empty() {
            self.agent_queue_selected = 0;
        } else {
            self.agent_queue_selected = idx.min(self.agent_queue.len() - 1);
        }
    }

    fn request_remove_agent_queue_selected(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        let idx = self.agent_queue_selected.min(self.agent_queue.len() - 1);
        self.confirm_agent_queue_delete = Some(AgentQueueDeleteTarget::Selected {
            index: idx,
            preview: self.agent_queue[idx].clone(),
        });
    }

    fn request_clear_agent_queue(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        self.confirm_agent_queue_delete = Some(AgentQueueDeleteTarget::All(self.agent_queue.len()));
    }

    fn execute_agent_queue_delete(&mut self, target: AgentQueueDeleteTarget) {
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

    fn remove_agent_queue_selected(&mut self) {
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

    fn clear_agent_queue(&mut self) {
        if self.agent_queue.is_empty() {
            return;
        }
        self.agent_queue.clear();
        self.agent_queue_selected = 0;
        self.agent_queue_list_state.select(None);
        self.status_msg = "Cleared agent queue".into();
        self.persist_agent_queue();
    }

    fn move_agent_queue_selected(&mut self, up: bool) {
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

    fn copy_agent_queue_selected(&mut self) {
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

    fn insert_agent_queue_selected(&mut self) {
        self.dispatch_agent_queue_selected(false);
    }

    fn send_agent_queue_selected(&mut self) {
        self.dispatch_agent_queue_selected(true);
    }

    fn dispatch_agent_queue_selected(&mut self, submit: bool) {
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

    fn handle_agent_queue_key(&mut self, key: &KeyEvent) {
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
            _ => {}
        }
    }

    fn handle_agent_queue_input_key(&mut self, key: &KeyEvent) {
        match key.code {
            KeyCode::Enter => self.commit_agent_queue_input(),
            KeyCode::Esc => self.cancel_agent_queue_input(),
            KeyCode::Left if key.modifiers.contains(KeyModifiers::SUPER) => {
                self.agent_queue_cursor = 0;
            }
            KeyCode::Right if key.modifiers.contains(KeyModifiers::SUPER) => {
                self.agent_queue_cursor = self.agent_queue_input.len();
            }
            KeyCode::Left
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                self.agent_queue_cursor =
                    prev_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Right
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                self.agent_queue_cursor =
                    next_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Char('a') | KeyCode::Char('A')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_cursor = 0;
            }
            KeyCode::Char('e') | KeyCode::Char('E')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.agent_queue_cursor = self.agent_queue_input.len();
            }
            KeyCode::Char('b') | KeyCode::Char('B')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.agent_queue_cursor =
                    prev_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Char('f') | KeyCode::Char('F')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.agent_queue_cursor =
                    next_word_boundary(&self.agent_queue_input, self.agent_queue_cursor);
            }
            KeyCode::Char('b') | KeyCode::Char('B')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if self.agent_queue_cursor > 0 {
                    self.agent_queue_cursor =
                        prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Char('f') | KeyCode::Char('F')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                if self.agent_queue_cursor < self.agent_queue_input.len() {
                    self.agent_queue_cursor =
                        next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Left => {
                if self.agent_queue_cursor > 0 {
                    self.agent_queue_cursor =
                        prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Right => {
                if self.agent_queue_cursor < self.agent_queue_input.len() {
                    self.agent_queue_cursor =
                        next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                }
            }
            KeyCode::Home => self.agent_queue_cursor = 0,
            KeyCode::End => self.agent_queue_cursor = self.agent_queue_input.len(),
            KeyCode::Backspace if key.modifiers.contains(KeyModifiers::SUPER) => {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.drain(..cursor);
                self.agent_queue_cursor = 0;
            }
            KeyCode::Backspace
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                let prev = prev_word_boundary(&self.agent_queue_input, cursor);
                self.agent_queue_input.drain(prev..cursor);
                self.agent_queue_cursor = prev;
            }
            KeyCode::Char('w') | KeyCode::Char('W')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                let prev = prev_word_boundary(&self.agent_queue_input, cursor);
                self.agent_queue_input.drain(prev..cursor);
                self.agent_queue_cursor = prev;
            }
            KeyCode::Delete
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                let next = next_word_boundary(&self.agent_queue_input, cursor);
                self.agent_queue_input.drain(cursor..next);
            }
            KeyCode::Char('d') | KeyCode::Char('D')
                if key.modifiers.contains(KeyModifiers::ALT)
                    && !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                let next = next_word_boundary(&self.agent_queue_input, cursor);
                self.agent_queue_input.drain(cursor..next);
            }
            KeyCode::Char('u') | KeyCode::Char('U')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.drain(..cursor);
                self.agent_queue_cursor = 0;
            }
            KeyCode::Char('k') | KeyCode::Char('K')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.drain(cursor..);
            }
            KeyCode::Backspace => {
                if self.agent_queue_cursor > 0 {
                    let prev = prev_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                    self.agent_queue_input.drain(prev..self.agent_queue_cursor);
                    self.agent_queue_cursor = prev;
                }
            }
            KeyCode::Delete => {
                if self.agent_queue_cursor < self.agent_queue_input.len() {
                    let next = next_char_boundary(&self.agent_queue_input, self.agent_queue_cursor);
                    self.agent_queue_input.drain(self.agent_queue_cursor..next);
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let cursor = self.agent_queue_cursor.min(self.agent_queue_input.len());
                self.agent_queue_input.insert(cursor, c);
                self.agent_queue_cursor = cursor + c.len_utf8();
            }
            _ => {}
        }
    }

    fn contextual_palette_shortcut(&self, action: PaletteAction, fallback: &str) -> String {
        let local_shortcut_active = match action {
            PaletteAction::RevertSelectedFile | PaletteAction::RevertAllChanges => {
                self.focus == Focus::Files
            }
            PaletteAction::EditSelected
            | PaletteAction::OpenSelectedInApp
            | PaletteAction::OpenFolder => {
                matches!(self.focus, Focus::Files | Focus::Diff)
            }
            PaletteAction::GitRefresh => matches!(self.focus, Focus::History | Focus::Diff),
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

    fn context_palette_entries(&self) -> Vec<PaletteEntry> {
        let make_entry = |label: &str, shortcut: &str, action: PaletteAction| PaletteEntry {
            label: label.to_string(),
            shortcut: shortcut.to_string(),
            action,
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

        if let Some(ref modal) = self.branch_diff_modal {
            return match &modal.mode {
                BranchDiffModalMode::View => {
                    let mut entries = Vec::new();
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
                ProjectModalMode::List => vec![
                    make_entry(
                        "Project: Switch to Selected",
                        "Enter",
                        PaletteAction::ProjectSwitchCurrent,
                    ),
                    make_entry(
                        "Project: Add Current Path",
                        "Ctrl+A",
                        PaletteAction::ProjectAddCurrent,
                    ),
                    make_entry(
                        "Project: Delete Selected",
                        "Del, Backspace, Ctrl+D",
                        PaletteAction::ProjectDeleteSelected,
                    ),
                    make_entry("Project: Close", "Esc", PaletteAction::ProjectClose),
                ],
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
            ],
            Focus::History => &[
                PaletteAction::CopyCommitHash,
                PaletteAction::OpenCommitInBrowser,
                PaletteAction::ToggleHistoryBranchOnly,
                PaletteAction::GitRefresh,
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
                PaletteAction::OpenFolder,
                PaletteAction::GitRefresh,
                PaletteAction::BranchDiffPreview,
            ],
            Focus::Agent => &[
                PaletteAction::LaunchSelectedAgent,
                PaletteAction::LaunchSelectedAgentNew,
                PaletteAction::LaunchSelectedAgentResume,
                PaletteAction::StopAgent,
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
                PaletteAction::TerminalGoToDefaultDir,
                PaletteAction::OpenExternalTerminal,
                PaletteAction::ToggleTermMaximize,
                PaletteAction::FocusRemoteTerm,
            ],
            Focus::RemoteTerm => match self.remote_term_state {
                RemoteTermState::Local => &[
                    PaletteAction::BackToRemoteList,
                    PaletteAction::TerminalGoToDefaultDir,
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
        for &prio in priority_actions {
            if let Some(item) = PALETTE_ITEMS.iter().find(|i| i.action == prio) {
                entries.push(to_entry(item));
            }
        }
        for item in PALETTE_ITEMS {
            if !priority_actions.contains(&item.action) {
                entries.push(to_entry(item));
            }
        }
        entries
    }

    fn filtered_context_palette_entries(&self) -> Vec<PaletteEntry> {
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

    fn toggle_term_maximize(&mut self) {
        match self.terminal_maximized {
            TerminalMaximized::None => {
                if self.focus == Focus::RemoteTerm {
                    self.terminal_maximized = TerminalMaximized::Remote;
                    self.status_msg = "Remote terminal maximized".into();
                } else {
                    self.terminal_maximized = TerminalMaximized::Local;
                    self.focus = Focus::Term;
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

    fn focus_local_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Remote {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::Term);
    }

    fn focus_remote_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Local {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::RemoteTerm);
    }

    fn focus_agent_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::Agent);
    }

    fn focus_agent_queue_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::AgentQueue);
    }

    fn handle_global_focus_shortcut(&mut self, key: &KeyEvent) -> bool {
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

    fn has_modal_open(&self) -> bool {
        self.palette_open
            || self.worktree_modal.is_some()
            || self.project_modal.is_some()
            || self.terminal_commands_modal.is_some()
            || self.branch_diff_modal.is_some()
            || self.commit_detail_modal.is_some()
            || self.editing_file.is_some()
            || self.commit_popup
            || self.confirm_revert.is_some()
            || self.confirm_push.is_some()
            || self.confirm_history_reset.is_some()
            || self.tag_modal.is_some()
            || self.confirm_agent_queue_delete.is_some()
    }

    #[cfg(test)]
    fn execute_palette_action(&mut self, action: PaletteAction) {
        self.execute_palette_action_with_viewport(action, Rect::new(0, 0, 80, 24));
    }

    fn execute_palette_action_with_viewport(
        &mut self,
        action: PaletteAction,
        editor_viewport: Rect,
    ) {
        match action {
            PaletteAction::CommitAll => self.commit_popup = true,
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
            PaletteAction::BranchDiffClose => self.branch_diff_modal = None,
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
            PaletteAction::TerminalGoToDefaultDir => self.go_to_terminal_default_dir(),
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
            PaletteAction::ProjectClose => self.project_modal = None,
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

    fn launch_new_instance(&mut self) {
        let root = resolve_repo_root();
        self.launch_new_instance_at(&root);
    }

    fn launch_new_instance_at(&mut self, root: &Path) {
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

    fn go_to_terminal_default_dir(&mut self) {
        let Some(raw) = self.settings.terminal_default_dir.as_deref() else {
            self.status_msg = "No terminal_default_dir configured in settings".into();
            return;
        };
        let repo_root = resolve_repo_root();
        let dir = resolve_terminal_default_dir(raw, Some(&repo_root));
        if !dir.is_dir() {
            self.status_msg = format!("Default folder not found: {}", dir.display());
            return;
        }
        self.pending_terminal_cd = Some(dir);
    }

    fn open_external_terminal(&mut self) {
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

    fn projects_settings_path(&self) -> &Path {
        if !self.global_settings_path.as_os_str().is_empty() {
            &self.global_settings_path
        } else {
            &self.settings_path
        }
    }

    fn persist_projects(&self) {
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

    fn persist_last_project(&self) {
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

    fn build_project_entries(&self) -> Vec<ProjectEntry> {
        let current_root = resolve_repo_root();
        let last_proj = self
            .settings
            .last_project
            .as_deref()
            .map(expand_project_path)
            .filter(|lp| !paths_refer_to_same_dir(lp, &current_root));

        let mut entries: Vec<ProjectEntry> = Vec::new();
        for raw in &self.settings.projects {
            let path = expand_project_path(raw);
            if entries
                .iter()
                .any(|e| paths_refer_to_same_dir(&e.path, &path))
            {
                continue;
            }
            let is_current = paths_refer_to_same_dir(&path, &current_root);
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

    fn open_project_modal(&mut self) {
        let entries = self.build_project_entries();
        self.project_modal = Some(ProjectModalState {
            entries,
            query: String::new(),
            selected: 0,
            mode: ProjectModalMode::List,
            error: None,
            status: None,
        });
    }

    fn persist_terminal_commands(&self) {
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

    fn open_terminal_commands_modal(&mut self) {
        self.terminal_commands_modal = Some(TerminalCommandsModalState {
            query: String::new(),
            selected: 0,
            mode: TerminalCommandsModalMode::List,
            error: None,
            status: None,
        });
    }

    fn selected_terminal_command_index(&self) -> Option<usize> {
        let modal = self.terminal_commands_modal.as_ref()?;
        let filtered = filtered_terminal_commands(&self.settings.terminal_commands, &modal.query);
        filtered
            .get(modal.selected.min(filtered.len().saturating_sub(1)))
            .map(|(idx, _)| *idx)
    }

    fn run_selected_terminal_command(&mut self) {
        let Some(idx) = self.selected_terminal_command_index() else {
            return;
        };
        if let Some(cmd) = self.settings.terminal_commands.get(idx).cloned() {
            self.terminal_commands_modal = None;
            self.focus_local_term();
            self.terminal_pending_command = Some(cmd.command);
        }
    }

    fn start_add_terminal_command(&mut self) {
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
                alias: String::new(),
                focus_alias: false,
            };
            modal.error = None;
            modal.status = None;
        }
    }

    fn start_edit_selected_terminal_command(&mut self) {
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
        if let Some(ref mut modal) = self.terminal_commands_modal {
            modal.mode = TerminalCommandsModalMode::Form {
                editing_index: Some(idx),
                command: existing.command,
                alias,
                focus_alias: false,
            };
            modal.error = None;
            modal.status = None;
        }
    }

    fn request_delete_selected_terminal_command(&mut self) {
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

    fn execute_delete_terminal_command(&mut self, idx: usize) {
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

    fn move_selected_terminal_command(&mut self, up: bool) {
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

    fn submit_terminal_command_form(&mut self) {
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

    fn add_current_project(&mut self) {
        let current_root = self
            .local_term_cwd
            .as_deref()
            .map(resolve_repo_root_from)
            .unwrap_or_else(resolve_repo_root);
        let already_exists = self
            .settings
            .projects
            .iter()
            .any(|p| paths_refer_to_same_dir(&expand_project_path(p), &current_root));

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

    fn request_delete_selected_project(&mut self) {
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

    fn execute_delete_project(&mut self, entry: ProjectEntry) {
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

    fn request_switch_project(&mut self, target_path: PathBuf) {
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

    fn save_editor_and_switch_project(&mut self, target_path: &Path) {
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
            if Path::new(&path) == self.settings_path {
                self.reload_settings();
            }
        }
        self.switch_to_project(target_path);
    }

    fn switch_to_project(&mut self, target_path: &Path) {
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
        self.pending_worktree_refresh =
            Some(format!("Switched project to {}", target_path.display()));
        self.switch_agent_queue_project(&resolve_repo_root());
        self.status_msg = format!("Switching project to {}...", target_path.display());
    }

    fn sync_terminal_cwd(&mut self, new_cwd: PathBuf) -> bool {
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

        let has_unsaved = self.has_unsaved_editor_changes();
        if let Some(ref mut path) = self.editing_file {
            if has_unsaved {
                let p = Path::new(path.as_str());
                if p.is_relative() {
                    *path = old_root.join(p).to_string_lossy().to_string();
                }
            } else if Path::new(path.as_str()) != self.settings_path {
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
        self.start_git_refresh_async(true, Some(format!("Switched to {}", new_root.display())));
        if self.project_modal.is_some() {
            let new_entries = self.build_project_entries();
            if let Some(ref mut modal) = self.project_modal {
                modal.entries = new_entries;
            }
        }
        true
    }

    fn open_branch_diff_modal(&mut self) {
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

    fn open_branch_diff_modal_for_repo(&mut self, repo: &Repository) {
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
        self.branch_diff_modal = Some(modal);
    }

    fn open_commit_diff_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_diff_modal_for_repo(&repo);
    }

    fn open_commit_diff_modal_for_repo(&mut self, repo: &Repository) {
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
        self.branch_diff_modal = Some(modal);
    }

    fn open_commit_working_tree_diff_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_working_tree_diff_modal_for_repo(&repo);
    }

    fn open_commit_working_tree_diff_modal_for_repo(&mut self, repo: &Repository) {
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
        self.branch_diff_modal = Some(modal);
    }

    fn refresh_branch_diff_modal(&mut self) {
        let Some((source, target_branch)) = self
            .branch_diff_modal
            .as_ref()
            .map(|m| (m.source.clone(), m.target_branch.clone()))
        else {
            return;
        };
        self.rebuild_branch_diff_modal(source, target_branch);
    }

    fn set_branch_diff_target(&mut self, target_branch: String) {
        self.rebuild_branch_diff_modal(DiffPreviewSource::BranchVsTarget, target_branch);
    }

    fn rebuild_branch_diff_modal(&mut self, source: DiffPreviewSource, target_branch: String) {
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
        self.branch_diff_modal = Some(next);
    }

    fn open_branch_diff_target_picker(&mut self) {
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

    fn open_worktree_modal(&mut self) {
        self.worktree_modal = Some(WorktreeModalState {
            entries: Vec::new(),
            selected: 0,
            query: String::new(),
            mode: WorktreeModalMode::List,
            error: None,
        });
        self.start_worktree_list_load();
    }

    fn refresh_worktree_modal(&mut self) {
        if self.worktree_modal.is_none() {
            return;
        }
        self.start_worktree_list_load();
    }

    fn start_worktree_list_load(&mut self) {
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

    fn apply_worktree_list_update(&mut self, update: WorktreeListUpdate) -> bool {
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

    fn poll_pending_worktree_list(&mut self) -> bool {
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

    fn has_unsaved_editor_changes(&self) -> bool {
        self.editing_file.is_some() && self.editor_buf != self.editor_orig_buf
    }

    fn request_switch_worktree(&mut self, target_path: PathBuf) {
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

    fn save_editor_and_switch_worktree(&mut self, target_path: &Path) {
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
            if Path::new(&path) == self.settings_path {
                self.reload_settings();
            }
        }
        self.switch_to_worktree(target_path);
    }

    fn switch_to_worktree(&mut self, target_path: &Path) {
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
        self.switch_agent_queue_project(&resolve_repo_root());
        self.status_msg = format!("Switching worktree to {}...", target_path.display());
    }

    fn request_delete_worktree(&mut self, entry: WorktreeEntry) {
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

    fn execute_delete_worktree(&mut self, target: WorktreeEntry, force: bool, delete_branch: bool) {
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

    fn apply_worktree_delete_outcome(&mut self, outcome: WorktreeDeleteOutcome) {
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

    fn poll_pending_worktree_delete(&mut self) -> bool {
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

    fn open_repo_folder(&mut self) {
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

    fn open_selected_file_in_app(&mut self) {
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

    fn request_push(&mut self) {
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

    fn execute_confirm_push(&mut self) {
        self.confirm_push = None;
        let force = self.push_force_with_lease;
        self.push_force_with_lease = false;
        self.run_git_cmd(push_git_args(force));
    }

    fn cancel_confirm_push(&mut self) {
        self.confirm_push = None;
        self.push_force_with_lease = false;
        self.status_msg = "Push canceled".into();
    }

    fn request_revert_selected(&mut self) {
        let Some(entry) = self.files.get(self.selected_file) else {
            self.status_msg = "No modified file selected".into();
            return;
        };
        self.confirm_revert = Some(RevertTarget::File(entry.path.clone()));
    }

    fn request_revert_all(&mut self) {
        if self.files.is_empty() {
            self.status_msg = "No changes to revert".into();
            return;
        }
        self.confirm_revert = Some(RevertTarget::All);
    }

    fn execute_revert(&mut self, target: RevertTarget) {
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

    fn poll_pending_git_revert(&mut self) -> bool {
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

    fn request_history_reset(&mut self, mode: HistoryResetMode) {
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

    fn execute_history_reset(&mut self, target: HistoryResetTarget) {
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

    fn poll_pending_git_reset(&mut self) -> bool {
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

    fn request_tag_commit(&mut self) {
        let Some(entry) = self.history.get(self.selected_history) else {
            self.status_msg = "No commit selected".into();
            return;
        };
        let last_annotated_tag = find_last_annotated_tag(Path::new("."));
        self.tag_modal = Some(TagModalState {
            hash: entry.hash.clone(),
            summary: entry.summary.clone(),
            tag_name: String::new(),
            tag_message: String::new(),
            active_field: TagModalField::Name,
            last_annotated_tag,
            push_tag: false,
        });
        self.editor_cursor_blink = std::time::Instant::now();
    }

    fn cancel_tag_modal(&mut self) {
        self.tag_modal = None;
        self.status_msg = "Tag canceled".into();
    }

    fn submit_tag_modal(&mut self) {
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

    fn poll_pending_git_tag(&mut self) -> bool {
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

    fn open_selected_file(&mut self) {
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

    fn normalize_focus_side_effects(&mut self) {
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

    fn focus_prev(&mut self) {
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
            Focus::RemoteTerm => Focus::Term,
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

    fn focus_next(&mut self) {
        let remote_minimized = self.terminal_maximized == TerminalMaximized::Local;
        let next = match self.focus {
            Focus::Files => Focus::History,
            Focus::History => Focus::Diff,
            Focus::Diff => Focus::Term,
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

    fn request_git_refresh(&mut self) {
        self.status_msg = "Refreshing git...".into();
        self.start_git_refresh_async(true, Some("Git refreshed".into()));
    }

    fn refresh_git(&mut self) {
        self.refresh_git_with_scroll(true);
    }

    fn refresh_git_with_scroll(&mut self, reset_scroll: bool) {
        self.git_refresh_gen = self.git_refresh_gen.wrapping_add(1);
        self.pending_git_refresh = None;
        self.history_load_gen = self.history_load_gen.wrapping_add(1);
        self.pending_history_load = None;
        self.diff_load_gen = self.diff_load_gen.wrapping_add(1);
        self.pending_diff_load = None;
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

    fn start_git_refresh_async(&mut self, reset_scroll: bool, status_override: Option<String>) {
        self.git_refresh_gen = self.git_refresh_gen.wrapping_add(1);
        let generation = self.git_refresh_gen;
        let history_limit = self.history_limit;
        let history_branch_only = self.history_branch_only;
        let selected_file = self.selected_file;
        let compute_diff = self.focus != Focus::History;
        let settings = self.settings.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pending_git_refresh = Some(rx);
        std::thread::spawn(move || {
            let files = get_modified_files();
            let files_diff_stats = if files.is_empty() {
                DiffStats::default()
            } else {
                get_git_diff_stats()
            };
            let parent_diff_stats = get_parent_diff_stats();
            let (history, history_has_more, history_branch_commit_count) =
                get_git_history(history_limit, history_branch_only);
            let diff_lines = if compute_diff {
                let clamped_idx = if files.is_empty() {
                    0
                } else {
                    selected_file.min(files.len() - 1)
                };
                let selected = files.get(clamped_idx).map(|f| f.path.as_str());
                Some(get_git_diff(&settings, selected))
            } else {
                None
            };
            let _ = tx.send(GitRefreshSnapshot {
                generation,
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

    fn apply_git_refresh_snapshot(&mut self, snapshot: GitRefreshSnapshot) -> bool {
        if snapshot.generation != self.git_refresh_gen {
            return false;
        }
        self.history_load_gen = self.history_load_gen.wrapping_add(1);
        self.pending_history_load = None;
        self.diff_load_gen = self.diff_load_gen.wrapping_add(1);
        self.pending_diff_load = None;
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
        } else if let Some(diff_lines) = snapshot.diff_lines {
            self.diff_lines = diff_lines;
            if snapshot.reset_scroll {
                self.reset_diff_scroll();
            } else {
                self.clamp_diff_scroll();
            }
        } else {
            self.update_diff_for_selected(snapshot.reset_scroll);
        }
        if let Some(status) = snapshot.status_override {
            self.status_msg = status;
        }
        true
    }

    fn poll_pending_git_refresh(&mut self) -> bool {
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

    fn load_history(&mut self) {
        let (entries, has_more, branch_commit_count) =
            get_git_history(self.history_limit, self.history_branch_only);
        self.history = entries;
        self.history_has_more = has_more;
        self.history_branch_commit_count = branch_commit_count;
        if self.selected_history >= self.history.len() {
            self.selected_history = self.history.len().saturating_sub(1);
        }
    }

    fn start_history_load_async(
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

    fn poll_pending_history_load(&mut self) -> bool {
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

    fn toggle_history_branch_only(&mut self) {
        self.history_branch_only = !self.history_branch_only;
        self.selected_history = 0;
        let msg = if self.history_branch_only {
            "Loading branch history..."
        } else {
            "Loading full history..."
        };
        self.start_history_load_async(true, self.history_branch_only, msg);
    }

    fn select_history(&mut self, idx: usize) {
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

    fn update_history_status(&mut self) {
        if let Some(entry) = self.history.get(self.selected_history) {
            self.status_msg = format_history_status(entry);
        }
    }

    fn copy_selected_history_hash(&mut self) {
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

    fn open_commit_detail_modal(&mut self) {
        let Ok(repo) = Repository::open(".") else {
            self.status_msg = "Not a git repository".into();
            return;
        };
        self.open_commit_detail_modal_from_repo(&repo);
    }

    fn open_commit_detail_modal_from_repo(&mut self, repo: &Repository) {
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
    }

    fn open_repo_in_browser(&mut self) {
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

    fn open_selected_history_commit(&mut self) {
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

    fn select_file(&mut self, idx: usize) {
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

    fn start_diff_load_async(&mut self, reset_scroll: bool, clear_loading_status: bool) {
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

    fn poll_pending_diff_load(&mut self) -> bool {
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

    fn update_diff_for_selected(&mut self, reset_scroll: bool) {
        let selected = self.files.get(self.selected_file).map(|f| f.path.as_str());
        self.diff_lines = get_git_diff(&self.settings, selected);
        if reset_scroll {
            self.reset_diff_scroll();
        } else {
            self.clamp_diff_scroll();
        }
    }

    fn diff_rendered_line_count(&self) -> usize {
        if self.diff_wrap && self.diff_viewport_width > 0 {
            wrapped_lines_row_count(&self.diff_lines, self.diff_viewport_width)
        } else {
            self.diff_lines.len()
        }
    }

    fn diff_max_vertical_scroll(&self) -> u16 {
        max_vertical_scroll(self.diff_rendered_line_count(), self.diff_viewport_height)
    }

    fn diff_max_horizontal_scroll(&self) -> u16 {
        if self.diff_wrap {
            0
        } else {
            max_horizontal_scroll(&self.diff_lines, self.diff_viewport_width)
        }
    }

    fn reset_diff_scroll(&mut self) {
        self.diff_scroll = 0;
        self.diff_h_scroll = 0;
    }

    fn clamp_diff_scroll(&mut self) {
        self.diff_scroll = self.diff_scroll.min(self.diff_max_vertical_scroll());
        self.diff_h_scroll = self.diff_h_scroll.min(self.diff_max_horizontal_scroll());
    }

    fn scroll_diff_down(&mut self, lines: u16) {
        let max_scroll = self.diff_max_vertical_scroll();
        self.diff_scroll = self.diff_scroll.saturating_add(lines).min(max_scroll);
    }

    fn scroll_diff_left(&mut self, cols: u16) {
        if self.diff_wrap {
            return;
        }
        self.diff_h_scroll = self.diff_h_scroll.saturating_sub(cols);
    }

    fn scroll_diff_right(&mut self, cols: u16) {
        if self.diff_wrap {
            return;
        }
        let max_scroll = self.diff_max_horizontal_scroll();
        self.diff_h_scroll = self.diff_h_scroll.saturating_add(cols).min(max_scroll);
    }

    fn toggle_diff_wrap(&mut self) {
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

    fn scroll_editor_down(&mut self, lines: u16, viewport_height: u16) {
        let line_count = self.editor_buf.split('\n').count();
        let max_scroll = max_vertical_scroll(line_count, viewport_height);
        self.editor_scroll.0 = self.editor_scroll.0.saturating_add(lines).min(max_scroll);
    }

    fn create_commit_all_in_repo(repo_path: &Path, msg: &str) -> Result<String, String> {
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

    fn submit_commit_popup(&mut self) {
        self.commit_popup = false;
        if self.commit_msg.trim().is_empty() {
            self.commit_msg.clear();
            self.status_msg = "Commit message cannot be empty".into();
            return;
        }
        self.git_commit_all();
    }

    fn git_commit_all(&mut self) {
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

    fn poll_pending_git_commit(&mut self) -> bool {
        let Some(rx) = self.pending_git_commit.take() else {
            return false;
        };
        match rx.try_recv() {
            Ok(Ok(hash)) => {
                let push_after = self.pending_commit_push;
                self.pending_commit_push = false;
                self.commit_msg.clear();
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

    fn run_git_cmd(&mut self, args: &[&str]) {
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

    fn poll_pending_git_cmd(&mut self) -> bool {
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

const GIT_CLI_MISSING_MSG: &str = "git CLI is not installed (push/pull/worktrees unavailable)";

fn is_git_cli_available() -> bool {
    Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn format_git_spawn_error(action: &str, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        "git CLI is not installed".to_string()
    } else {
        format!("{action}: {err}")
    }
}

fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    if normalize_path(a) == normalize_path(b) {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn is_worktree_dirty(path: &Path) -> bool {
    let Ok(repo) = Repository::open(path) else {
        return false;
    };
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return false;
    };
    statuses
        .iter()
        .any(|entry| entry.status() != Status::CURRENT && !entry.status().is_ignored())
}

fn parse_worktree_list_porcelain(output: &str, current_root: &Path) -> Vec<WorktreeEntry> {
    let mut entries = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut head_short = String::new();
    let mut branch: Option<String> = None;
    let mut branch_ref: Option<String> = None;
    let mut is_bare = false;
    let mut is_detached = false;
    let mut is_locked = false;
    let mut is_prunable = false;

    let flush_entry = |entries: &mut Vec<WorktreeEntry>,
                       path: &mut Option<PathBuf>,
                       head_short: &mut String,
                       branch: &mut Option<String>,
                       branch_ref: &mut Option<String>,
                       is_bare: &mut bool,
                       is_detached: &mut bool,
                       is_locked: &mut bool,
                       is_prunable: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = entries.is_empty();
            let is_current = !*is_bare && paths_refer_to_same_dir(&p, current_root);
            let branch_label = if *is_bare {
                "(bare)".to_string()
            } else if let Some(b) = branch.take() {
                b
            } else if *is_detached {
                if head_short.is_empty() {
                    "(detached)".to_string()
                } else {
                    format!("detached ({head_short})")
                }
            } else {
                "(unknown)".to_string()
            };
            entries.push(WorktreeEntry {
                path: p,
                branch: branch_label,
                branch_ref: branch_ref.take(),
                head_short: std::mem::take(head_short),
                is_main,
                is_current,
                is_dirty: false,
                is_locked: *is_locked,
                is_prunable: *is_prunable,
            });
        }
        head_short.clear();
        *branch = None;
        *branch_ref = None;
        *is_bare = false;
        *is_detached = false;
        *is_locked = false;
        *is_prunable = false;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            flush_entry(
                &mut entries,
                &mut path,
                &mut head_short,
                &mut branch,
                &mut branch_ref,
                &mut is_bare,
                &mut is_detached,
                &mut is_locked,
                &mut is_prunable,
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            flush_entry(
                &mut entries,
                &mut path,
                &mut head_short,
                &mut branch,
                &mut branch_ref,
                &mut is_bare,
                &mut is_detached,
                &mut is_locked,
                &mut is_prunable,
            );
            path = Some(normalize_path(Path::new(rest)));
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head_short = rest.chars().take(7).collect();
        } else if let Some(rest) = line.strip_prefix("branch ") {
            let short = rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string();
            branch = Some(short.clone());
            branch_ref = Some(short);
        } else if line == "bare" {
            is_bare = true;
        } else if line == "detached" {
            is_detached = true;
        } else if line == "locked" || line.starts_with("locked ") {
            is_locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            is_prunable = true;
        }
    }

    flush_entry(
        &mut entries,
        &mut path,
        &mut head_short,
        &mut branch,
        &mut branch_ref,
        &mut is_bare,
        &mut is_detached,
        &mut is_locked,
        &mut is_prunable,
    );

    entries
}

fn list_git_worktrees_fast() -> Result<Vec<WorktreeEntry>, String> {
    let output = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|e| format_git_spawn_error("Failed to run git worktree list", &e))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(err
            .lines()
            .next()
            .unwrap_or("git worktree list failed")
            .to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let current_root = resolve_repo_root();
    Ok(parse_worktree_list_porcelain(&stdout, &current_root))
}

fn remove_git_worktree(
    path: &Path,
    force: bool,
    delete_branch: Option<&str>,
) -> WorktreeDeleteOutcome {
    let path_str = path.to_string_lossy().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path_str);

    let out = match Command::new("git").args(&args).output() {
        Ok(out) => out,
        Err(e) => {
            return WorktreeDeleteOutcome::Failed {
                error: format_git_spawn_error("Failed to run git worktree remove", &e),
            };
        }
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return WorktreeDeleteOutcome::Failed {
            error: err
                .lines()
                .next()
                .unwrap_or("git worktree remove failed")
                .to_string(),
        };
    }

    if let Some(branch) = delete_branch {
        let branch_flag = if force { "-D" } else { "-d" };
        let branch_out = match Command::new("git")
            .args(["branch", branch_flag, branch])
            .output()
        {
            Ok(out) => out,
            Err(e) => {
                return WorktreeDeleteOutcome::RemovedBranchFailed {
                    message: format!(
                        "Worktree removed, but failed to delete branch {branch}: {}",
                        format_git_spawn_error("git branch", &e)
                    ),
                };
            }
        };
        if !branch_out.status.success() {
            let err = String::from_utf8_lossy(&branch_out.stderr);
            return WorktreeDeleteOutcome::RemovedBranchFailed {
                message: format!(
                    "Worktree removed, but branch '{branch}' not deleted: {}",
                    err.lines().next().unwrap_or("failed")
                ),
            };
        }
        return WorktreeDeleteOutcome::Removed {
            note: format!("Removed worktree {} and branch '{branch}'", path.display()),
        };
    }

    WorktreeDeleteOutcome::Removed {
        note: format!("Removed worktree {}", path.display()),
    }
}

fn compute_per_file_diff_stats(repo: &Repository) -> std::collections::HashMap<String, DiffStats> {
    let mut map = std::collections::HashMap::new();
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let Ok(mut diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))
    else {
        return map;
    };
    let _ = diff.find_similar(None);
    for (idx, delta) in diff.deltas().enumerate() {
        let Some(path) = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().to_string())
        else {
            continue;
        };
        if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, idx)
            && let Ok((_, ins, del)) = patch.line_stats()
        {
            map.insert(
                path,
                DiffStats {
                    insertions: ins,
                    deletions: del,
                },
            );
        }
    }
    map
}

fn get_modified_files() -> Vec<FileEntry> {
    let Ok(repo) = Repository::open(".") else {
        return vec![];
    };
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return vec![];
    };
    let per_file_stats = compute_per_file_diff_stats(&repo);
    statuses
        .iter()
        .filter_map(|entry| {
            let path = entry.path().ok()?;
            if path.ends_with('/') || Path::new(path).is_dir() {
                return None;
            }
            let stats = per_file_stats.get(path).copied().unwrap_or_default();
            Some(FileEntry {
                path: path.to_string(),
                status: FileStatus::from_git2(entry.status()),
                stats,
            })
        })
        .collect()
}

fn remove_worktree_entry(workdir: &Path, rel_path: &str) -> Result<(), String> {
    let full_path = workdir.join(rel_path.trim_end_matches('/'));
    if full_path.is_dir() {
        std::fs::remove_dir_all(&full_path).map_err(|e| e.to_string())
    } else if full_path.exists() {
        std::fs::remove_file(&full_path).map_err(|e| e.to_string())
    } else {
        Ok(())
    }
}

fn revert_file(path: &str) -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    revert_file_in_repo(&repo, path)
}

fn revert_file_in_repo(repo: &Repository, path: &str) -> Result<(), String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "repository has no working directory".to_string())?;
    let status = repo
        .status_file(Path::new(path))
        .map_err(|e| e.message().to_string())?;

    let head_commit = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    let in_head = head_commit
        .as_ref()
        .and_then(|c| c.tree().ok())
        .map(|tree| tree.get_path(Path::new(path)).is_ok())
        .unwrap_or(false);

    if !in_head && (status.contains(Status::WT_NEW) || status.contains(Status::INDEX_NEW)) {
        if status.contains(Status::INDEX_NEW) {
            let mut idx = repo.index().map_err(|e| e.message().to_string())?;
            let _ = idx.remove_path(Path::new(path));
            idx.write().map_err(|e| e.message().to_string())?;
        }
        return remove_worktree_entry(workdir, path);
    }

    if let Some(ref commit) = head_commit {
        let _ = repo.reset_default(Some(commit.as_object()), [path]);
    }
    let mut checkout_opts = git2::build::CheckoutBuilder::new();
    checkout_opts.path(path).force();
    repo.checkout_head(Some(&mut checkout_opts))
        .map_err(|e| e.message().to_string())
}

fn revert_all() -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    revert_all_in_repo(&repo)
}

fn revert_all_in_repo(repo: &Repository) -> Result<(), String> {
    let workdir = repo
        .workdir()
        .ok_or_else(|| "repository has no working directory".to_string())?;

    let mut untracked_paths = Vec::new();
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    if let Ok(statuses) = repo.statuses(Some(&mut opts)) {
        for entry in statuses.iter() {
            if entry.status().contains(Status::WT_NEW)
                && let Ok(path) = entry.path()
            {
                untracked_paths.push(path.to_string());
            }
        }
    }

    match repo.head().and_then(|h| h.peel_to_commit()) {
        Ok(head_commit) => {
            repo.reset(head_commit.as_object(), git2::ResetType::Hard, None)
                .map_err(|e| e.message().to_string())?;
        }
        _ => {
            if let Ok(mut idx) = repo.index() {
                let _ = idx.clear();
                idx.write().map_err(|e| e.message().to_string())?;
            }
        }
    }

    for path in untracked_paths {
        remove_worktree_entry(workdir, &path)?;
    }
    Ok(())
}

fn reset_to_commit(hash: &str, reset_type: git2::ResetType) -> Result<(), String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    reset_to_commit_in_repo(&repo, hash, reset_type)
}

fn reset_to_commit_in_repo(
    repo: &Repository,
    hash: &str,
    reset_type: git2::ResetType,
) -> Result<(), String> {
    let oid = git2::Oid::from_str(hash).map_err(|e| e.message().to_string())?;
    let commit = repo.find_commit(oid).map_err(|e| e.message().to_string())?;
    repo.reset(commit.as_object(), reset_type, None)
        .map_err(|e| e.message().to_string())
}

fn create_tag_in_repo(
    repo_path: &Path,
    hash: &str,
    tag_name: &str,
    tag_message: Option<&str>,
) -> Result<(), String> {
    let repo = Repository::open(repo_path).map_err(|e| e.message().to_string())?;
    let oid = git2::Oid::from_str(hash).map_err(|e| e.message().to_string())?;
    let obj = repo
        .find_object(oid, None)
        .map_err(|e| e.message().to_string())?;
    let msg = tag_message.map(str::trim).filter(|s| !s.is_empty());
    if let Some(message) = msg {
        let sig = repo.signature().map_err(|e| e.message().to_string())?;
        repo.tag(tag_name, &obj, &sig, message, false)
            .map_err(|e| e.message().to_string())?;
    } else {
        repo.tag_lightweight(tag_name, &obj, false)
            .map_err(|e| e.message().to_string())?;
    }
    Ok(())
}

fn find_last_annotated_tag(repo_path: &Path) -> Option<String> {
    let repo = Repository::open(repo_path).ok()?;
    let opts = git2::DescribeOptions::new();
    if let Ok(desc) = repo.describe(&opts) {
        let mut fmt = git2::DescribeFormatOptions::new();
        fmt.abbreviated_size(0);
        if let Ok(name) = desc.format(Some(&fmt))
            && !name.is_empty()
        {
            return Some(name);
        }
    }
    let refs = repo.references_glob("refs/tags/*").ok()?;
    let mut best: Option<(i64, String)> = None;
    for r in refs.flatten() {
        let Ok(obj) = r.peel(git2::ObjectType::Tag) else {
            continue;
        };
        let Some(tag) = obj.as_tag() else {
            continue;
        };
        let Ok(name) = tag.name() else {
            continue;
        };
        let ts = tag.tagger().map(|t| t.when().seconds()).unwrap_or(0);
        if best.as_ref().is_none_or(|(best_ts, _)| ts > *best_ts) {
            best = Some((ts, name.to_string()));
        }
    }
    best.map(|(_, name)| name)
}

fn resolve_git_remote(repo_path: &Path) -> String {
    let Ok(repo) = Repository::open(repo_path) else {
        return "origin".to_string();
    };
    if let Ok(head) = repo.head()
        && let Ok(branch_ref) = head.name()
        && let Ok(remote_buf) = repo.branch_upstream_remote(branch_ref)
        && let Ok(remote) = remote_buf.as_str()
        && !remote.is_empty()
    {
        return remote.to_string();
    }
    if let Ok(remotes) = repo.remotes() {
        let names: Vec<&str> = (0..remotes.len())
            .filter_map(|i| remotes.get(i).ok().flatten())
            .collect();
        if names.contains(&"origin") {
            return "origin".to_string();
        }
        if let Some(first) = names.first() {
            return (*first).to_string();
        }
    }
    "origin".to_string()
}

fn compute_repo_diff_stats(repo: &Repository) -> DiffStats {
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let Ok(mut diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts))
    else {
        return DiffStats::default();
    };
    let _ = diff.find_similar(None);
    match diff.stats() {
        Ok(stats) => DiffStats {
            insertions: stats.insertions(),
            deletions: stats.deletions(),
        },
        Err(_) => DiffStats::default(),
    }
}

fn get_git_diff_stats() -> DiffStats {
    let Ok(repo) = Repository::open(".") else {
        return DiffStats::default();
    };
    compute_repo_diff_stats(&repo)
}

fn resolve_default_base_branch(repo: &Repository) -> Option<(String, git2::Oid)> {
    if let Ok(origin_head) = repo.find_reference("refs/remotes/origin/HEAD")
        && let Ok(Some(target_ref)) = origin_head.symbolic_target()
    {
        if let Some(short) = target_ref.strip_prefix("refs/remotes/origin/")
            && let Ok(local_ref) = repo.find_reference(&format!("refs/heads/{short}"))
            && let Some(oid) = local_ref.target()
        {
            return Some((short.to_string(), oid));
        }
        if let Ok(remote_ref) = repo.find_reference(target_ref)
            && let Some(oid) = remote_ref.target()
        {
            let display = target_ref
                .strip_prefix("refs/remotes/")
                .unwrap_or(target_ref);
            return Some((display.to_string(), oid));
        }
    }

    for candidate in ["main", "master", "develop", "dev", "trunk"] {
        if let Ok(local_ref) = repo.find_reference(&format!("refs/heads/{candidate}"))
            && let Some(oid) = local_ref.target()
        {
            return Some((candidate.to_string(), oid));
        }
        if let Ok(remote_ref) = repo.find_reference(&format!("refs/remotes/origin/{candidate}"))
            && let Some(oid) = remote_ref.target()
        {
            return Some((format!("origin/{candidate}"), oid));
        }
    }

    None
}

fn resolve_parent_branch(repo: &Repository) -> Option<(String, git2::Oid)> {
    let head = repo.head().ok()?;
    let head_oid = head.peel_to_commit().ok()?.id();
    let current_branch = if head.is_branch() {
        head.shorthand().ok().map(str::to_string)
    } else {
        None
    };

    let (default_name, default_oid) = resolve_default_base_branch(repo)?;
    if current_branch.as_deref() == Some(default_name.as_str()) {
        return None;
    }

    let default_merge_base = repo.merge_base(head_oid, default_oid).ok()?;
    let mut best_name = default_name.clone();
    let mut best_base = default_merge_base;

    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for branch_res in branches {
            let Ok((branch, _)) = branch_res else {
                continue;
            };
            let Ok(Some(name)) = branch.name() else {
                continue;
            };
            if current_branch.as_deref() == Some(name) || name == default_name {
                continue;
            }
            let Some(cand_oid) = branch.get().target() else {
                continue;
            };
            if cand_oid == head_oid {
                continue;
            }
            let Ok(mb) = repo.merge_base(head_oid, cand_oid) else {
                continue;
            };
            if mb == cand_oid
                && mb != best_base
                && repo.graph_descendant_of(mb, best_base).unwrap_or(false)
            {
                best_name = name.to_string();
                best_base = mb;
            }
        }
    }

    Some((best_name, best_base))
}

fn compute_parent_diff_stats(repo: &Repository) -> Option<ParentDiffStats> {
    let (base_branch, merge_base_oid) = resolve_parent_branch(repo)?;
    let base_tree = repo.find_commit(merge_base_oid).ok()?.tree().ok()?;
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true);
    let mut diff = repo
        .diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut opts))
        .ok()?;
    let _ = diff.find_similar(None);
    let stats = diff.stats().ok()?;
    Some(ParentDiffStats {
        base_branch,
        files_changed: stats.files_changed(),
        stats: DiffStats {
            insertions: stats.insertions(),
            deletions: stats.deletions(),
        },
    })
}

fn get_parent_diff_stats() -> Option<ParentDiffStats> {
    let repo = Repository::open(".").ok()?;
    compute_parent_diff_stats(&repo)
}

fn max_vertical_scroll(line_count: usize, viewport_height: u16) -> u16 {
    let visible = usize::from(viewport_height.max(1));
    u16::try_from(line_count.saturating_sub(visible)).unwrap_or(u16::MAX)
}

fn max_horizontal_scroll(lines: &[Line<'_>], viewport_width: u16) -> u16 {
    let max_width = lines.iter().map(Line::width).max().unwrap_or(0);
    let visible = usize::from(viewport_width.max(1));
    u16::try_from(max_width.saturating_sub(visible)).unwrap_or(u16::MAX)
}

fn wrapped_lines_row_count(lines: &[Line<'_>], viewport_width: u16) -> usize {
    let w = usize::from(viewport_width.max(1));
    lines
        .iter()
        .map(|line| line.width().max(1).div_ceil(w))
        .sum()
}

fn simplify_hunk_header(text: &str, col_width: usize) -> String {
    let bar = "─".repeat(col_width * 2 + 1);
    if let Some(rest) = text.strip_prefix("@@")
        && let Some(end) = rest.find("@@")
    {
        let ctx = rest[end + 2..].trim();
        return if ctx.is_empty() {
            bar
        } else {
            format!("{bar} │ {ctx}")
        };
    }
    text.to_string()
}

fn diff_lineno_col_width(max_lineno: u32) -> usize {
    max_lineno.max(1).to_string().len().max(4)
}

fn format_diff_line_with_width(
    origin: char,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    text: &str,
    tab_size: usize,
    theme: &Theme,
    col_width: usize,
) -> Option<Line<'static>> {
    match origin {
        'F' => return None,
        'H' | '@' => {
            return Some(Line::from(Span::styled(
                simplify_hunk_header(text, col_width),
                Style::default().fg(theme.diff_hunk_color),
            )));
        }
        'B' => {
            return Some(Line::from(Span::styled(
                text.to_string(),
                Style::default().fg(theme.muted_color),
            )));
        }
        _ => {}
    }

    let color = match origin {
        '+' => theme.diff_add_color,
        '-' => theme.diff_del_color,
        _ => Color::Reset,
    };
    let expanded = text.replace('\t', &" ".repeat(tab_size));
    let content_span = Span::styled(format!("{origin}{expanded}"), Style::default().fg(color));
    if old_lineno.is_none() && new_lineno.is_none() {
        return Some(Line::from(content_span));
    }
    let old_col = old_lineno.map_or_else(
        || " ".repeat(col_width),
        |n| format!("{n:>width$}", width = col_width),
    );
    let new_col = new_lineno.map_or_else(
        || " ".repeat(col_width),
        |n| format!("{n:>width$}", width = col_width),
    );
    let gutter_span = Span::styled(
        format!("{old_col} {new_col} │ "),
        Style::default().fg(theme.muted_color),
    );
    Some(Line::from(vec![gutter_span, content_span]))
}

#[cfg(test)]
fn format_diff_line(
    origin: char,
    old_lineno: Option<u32>,
    new_lineno: Option<u32>,
    text: &str,
    tab_size: usize,
    theme: &Theme,
) -> Option<Line<'static>> {
    let max_lineno = old_lineno.unwrap_or(0).max(new_lineno.unwrap_or(0));
    format_diff_line_with_width(
        origin,
        old_lineno,
        new_lineno,
        text,
        tab_size,
        theme,
        diff_lineno_col_width(max_lineno),
    )
}

fn format_diff_lines(
    raw_lines: &[(char, Option<u32>, Option<u32>, String)],
    tab_size: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let max_lineno = raw_lines
        .iter()
        .filter_map(|(_, old_l, new_l, _)| (*old_l).max(*new_l))
        .max()
        .unwrap_or(0);
    let col_width = diff_lineno_col_width(max_lineno);
    raw_lines
        .iter()
        .filter_map(|(origin, old_l, new_l, text)| {
            format_diff_line_with_width(*origin, *old_l, *new_l, text, tab_size, theme, col_width)
        })
        .collect()
}

fn compute_git_diff(
    repo: &Repository,
    settings: &Settings,
    selected_path: Option<&str>,
) -> Vec<Line<'static>> {
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .show_untracked_content(true)
        .context_lines(settings.diff_context_lines)
        .ignore_whitespace(settings.diff_ignore_whitespace);
    if let Some(path) = selected_path {
        opts.pathspec(path);
    }
    let Ok(diff) = repo.diff_tree_to_workdir_with_index(head_tree.as_ref(), Some(&mut opts)) else {
        return vec![Line::from("No changes")];
    };
    let mut raw_lines = Vec::new();
    let _ = diff.print(DiffFormat::Patch, |_, _, line| {
        let text = String::from_utf8_lossy(line.content())
            .trim_end()
            .to_string();
        raw_lines.push((line.origin(), line.old_lineno(), line.new_lineno(), text));
        true
    });
    let mut lines = format_diff_lines(&raw_lines, settings.tab_size, &settings.theme);
    if lines.is_empty() {
        if let Some(path) = selected_path {
            lines.push(Line::from(Span::styled(
                format!("No diff for {path}"),
                Style::default().fg(settings.theme.muted_color),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "Clean working tree",
                Style::default().fg(settings.theme.muted_color),
            )));
        }
    }
    lines
}

fn get_git_diff(settings: &Settings, selected_path: Option<&str>) -> Vec<Line<'static>> {
    let Ok(repo) = Repository::open(".") else {
        return vec![Line::from("Not a Git repository")];
    };
    compute_git_diff(&repo, settings, selected_path)
}

fn list_git_branches_for_diff(repo: &Repository) -> Vec<String> {
    let mut local_branches = Vec::new();
    let mut remote_branches = Vec::new();
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for (branch, _) in branches.flatten() {
            if let Ok(Some(name)) = branch.name() {
                local_branches.push(name.to_string());
            }
        }
    }
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Remote)) {
        for (branch, _) in branches.flatten() {
            if let Ok(Some(name)) = branch.name()
                && !name.ends_with("/HEAD")
            {
                remote_branches.push(name.to_string());
            }
        }
    }
    local_branches.sort();
    remote_branches.sort();

    let default_name = resolve_default_base_branch(repo).map(|(n, _)| n);
    let mut result = Vec::new();
    if let Some(ref def) = default_name {
        result.push(def.clone());
    }
    for b in local_branches {
        if !result.contains(&b) {
            result.push(b);
        }
    }
    for b in remote_branches {
        if !result.contains(&b) {
            result.push(b);
        }
    }
    result
}

fn resolve_branch_target_oid(repo: &Repository, target: &str) -> Result<git2::Oid, String> {
    if let Ok(branch) = repo.find_branch(target, git2::BranchType::Local)
        && let Ok(commit) = branch.get().peel_to_commit()
    {
        return Ok(commit.id());
    }
    if let Ok(branch) = repo.find_branch(target, git2::BranchType::Remote)
        && let Ok(commit) = branch.get().peel_to_commit()
    {
        return Ok(commit.id());
    }
    repo.revparse_single(target)
        .and_then(|obj| obj.peel_to_commit())
        .map(|c| c.id())
        .map_err(|e| format!("Could not resolve target '{target}': {}", e.message()))
}

fn collect_branch_diff_files(
    diff: &git2::Diff,
    settings: &Settings,
) -> (Vec<BranchDiffFileEntry>, usize, usize) {
    let mut files = Vec::new();
    let mut total_insertions = 0usize;
    let mut total_deletions = 0usize;

    for (idx, delta) in diff.deltas().enumerate() {
        let path = delta
            .new_file()
            .path()
            .or_else(|| delta.old_file().path())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let badge = match delta.status() {
            git2::Delta::Added | git2::Delta::Untracked => 'A',
            git2::Delta::Deleted => 'D',
            git2::Delta::Modified => 'M',
            git2::Delta::Renamed => 'R',
            git2::Delta::Copied => 'C',
            git2::Delta::Typechange => 'T',
            _ => '?',
        };

        let mut insertions = 0usize;
        let mut deletions = 0usize;
        let mut raw_lines = Vec::new();
        if let Ok(Some(mut patch)) = git2::Patch::from_diff(diff, idx) {
            if let Ok((_, ins, del)) = patch.line_stats() {
                insertions = ins;
                deletions = del;
            }
            let _ = patch.print(&mut |_, _, line| {
                let text = String::from_utf8_lossy(line.content())
                    .trim_end()
                    .to_string();
                raw_lines.push((line.origin(), line.old_lineno(), line.new_lineno(), text));
                true
            });
        }
        total_insertions += insertions;
        total_deletions += deletions;

        let mut diff_lines = format_diff_lines(&raw_lines, settings.tab_size, &settings.theme);
        if diff_lines.is_empty() {
            diff_lines.push(Line::from(Span::styled(
                "Binary file or no text diff",
                Style::default().fg(settings.theme.muted_color),
            )));
        }

        files.push(BranchDiffFileEntry {
            path,
            badge,
            insertions,
            deletions,
            diff_lines,
        });
    }

    (files, total_insertions, total_deletions)
}

fn build_diff_modal_from_diff(
    source: DiffPreviewSource,
    current_branch: impl Into<String>,
    target_branch: impl Into<String>,
    diff: &mut git2::Diff,
    settings: &Settings,
) -> BranchDiffModalState {
    let _ = diff.find_similar(None);
    let (files, total_insertions, total_deletions) = collect_branch_diff_files(diff, settings);
    BranchDiffModalState {
        source,
        current_branch: current_branch.into(),
        target_branch: target_branch.into(),
        files,
        selected_file: 0,
        focus: BranchDiffFocus::Files,
        diff_scroll_y: 0,
        diff_scroll_x: 0,
        diff_wrap: settings.diff_wrap,
        total_insertions,
        total_deletions,
        diff_viewport_height: 0,
        diff_viewport_width: 0,
        files_list_state: ListState::default(),
        error: None,
        mode: BranchDiffModalMode::View,
    }
}

fn build_branch_diff_modal_state(
    repo: &Repository,
    target_branch: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let head = match repo.head() {
        Ok(h) => h,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                "HEAD",
                target_branch,
                settings.diff_wrap,
                format!("No HEAD commit: {}", e.message()),
            );
        }
    };
    let head_commit = match head.peel_to_commit() {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                "HEAD",
                target_branch,
                settings.diff_wrap,
                format!("Could not read HEAD: {}", e.message()),
            );
        }
    };
    let head_oid = head_commit.id();
    let current_branch = if head.is_branch() {
        head.shorthand().unwrap_or("HEAD").to_string()
    } else {
        format!("{:.7}", head_oid)
    };

    let target_oid = match resolve_branch_target_oid(repo, target_branch) {
        Ok(oid) => oid,
        Err(err) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                err,
            );
        }
    };

    let base_oid = repo.merge_base(head_oid, target_oid).unwrap_or(target_oid);
    let base_tree = match repo.find_commit(base_oid).and_then(|c| c.tree()) {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                format!("Could not read base tree: {}", e.message()),
            );
        }
    };

    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true)
        .context_lines(settings.diff_context_lines);

    let mut diff = match repo.diff_tree_to_workdir_with_index(Some(&base_tree), Some(&mut opts)) {
        Ok(d) => d,
        Err(e) => {
            return BranchDiffModalState::with_error(
                DiffPreviewSource::BranchVsTarget,
                current_branch,
                target_branch,
                settings.diff_wrap,
                format!("Diff failed: {}", e.message()),
            );
        }
    };

    build_diff_modal_from_diff(
        DiffPreviewSource::BranchVsTarget,
        current_branch,
        target_branch,
        &mut diff,
        settings,
    )
}

fn build_commit_parent_diff_modal_state(
    repo: &Repository,
    hash: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let source = DiffPreviewSource::CommitVsParent {
        hash: hash.to_string(),
    };
    let short_hash: String = hash.chars().take(7).collect();
    let oid = match git2::Oid::from_str(hash) {
        Ok(oid) => oid,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Invalid commit hash: {}", e.message()),
            );
        }
    };
    let commit = match repo.find_commit(oid) {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Could not load commit: {}", e.message()),
            );
        }
    };
    let commit_tree = match commit.tree() {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "parent",
                settings.diff_wrap,
                format!("Could not read commit tree: {}", e.message()),
            );
        }
    };
    let parent_tree = match commit.parent(0) {
        Ok(parent) => match parent.tree() {
            Ok(t) => Some(t),
            Err(e) => {
                return BranchDiffModalState::with_error(
                    source,
                    short_hash,
                    "parent",
                    settings.diff_wrap,
                    format!("Could not read parent tree: {}", e.message()),
                );
            }
        },
        Err(_) => None,
    };

    let mut opts = DiffOptions::new();
    opts.ignore_submodules(true)
        .ignore_whitespace(settings.diff_ignore_whitespace)
        .context_lines(settings.diff_context_lines);

    let mut diff =
        match repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&commit_tree), Some(&mut opts)) {
            Ok(d) => d,
            Err(e) => {
                return BranchDiffModalState::with_error(
                    source,
                    short_hash,
                    "parent",
                    settings.diff_wrap,
                    format!("Diff failed: {}", e.message()),
                );
            }
        };

    build_diff_modal_from_diff(source, short_hash, "parent", &mut diff, settings)
}

fn build_commit_working_tree_diff_modal_state(
    repo: &Repository,
    hash: &str,
    settings: &Settings,
) -> BranchDiffModalState {
    let source = DiffPreviewSource::CommitVsWorkingTree {
        hash: hash.to_string(),
    };
    let short_hash: String = hash.chars().take(7).collect();
    let oid = match git2::Oid::from_str(hash) {
        Ok(oid) => oid,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Invalid commit hash: {}", e.message()),
            );
        }
    };
    let commit = match repo.find_commit(oid) {
        Ok(c) => c,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Could not load commit: {}", e.message()),
            );
        }
    };
    let commit_tree = match commit.tree() {
        Ok(t) => t,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Could not read commit tree: {}", e.message()),
            );
        }
    };

    let mut opts = DiffOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .show_untracked_content(true)
        .ignore_submodules(true)
        .ignore_whitespace(settings.diff_ignore_whitespace)
        .context_lines(settings.diff_context_lines);

    let mut diff = match repo.diff_tree_to_workdir_with_index(Some(&commit_tree), Some(&mut opts)) {
        Ok(d) => d,
        Err(e) => {
            return BranchDiffModalState::with_error(
                source,
                short_hash,
                "working tree",
                settings.diff_wrap,
                format!("Diff failed: {}", e.message()),
            );
        }
    };

    build_diff_modal_from_diff(source, short_hash, "working tree", &mut diff, settings)
}

const HISTORY_PAGE_SIZE: usize = 25;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommitLocation {
    LocalOnly,
    RemoteOnly,
    Both,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct HistoryEntry {
    hash: String,
    summary: String,
    has_body: bool,
    branch: String,
    date: String,
    author: String,
    location: CommitLocation,
    on_current_branch: bool,
}

fn format_git_time(time: &git2::Time) -> String {
    let local_secs = time.seconds() + (time.offset_minutes() as i64) * 60;
    let days = local_secs.div_euclid(86_400);
    let secs_of_day = local_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

fn normalize_ssh_web_host(host: &str) -> String {
    let trimmed = host.trim();
    for prefix in ["ssh.", "altssh."] {
        if let Some(rest) = trimmed
            .get(..prefix.len())
            .filter(|p| p.eq_ignore_ascii_case(prefix))
            .and_then(|_| trimmed.get(prefix.len()..))
            && rest.contains('.')
        {
            return rest.to_string();
        }
    }
    trimmed.to_string()
}

fn resolve_ssh_hostname_from_config(host: &str) -> Option<String> {
    if host.is_empty() || host.starts_with('-') {
        return None;
    }
    let output = Command::new("ssh")
        .args(["-G", host])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        if let Some(resolved) = line.strip_prefix("hostname ") {
            let resolved = resolved.trim();
            if !resolved.is_empty() {
                return Some(resolved.to_string());
            }
        }
    }
    None
}

fn repo_web_url_from_remote_with_resolver<F>(
    remote_url: &str,
    resolve_ssh_host: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let trimmed = remote_url.trim().trim_end_matches('/');
    let without_git = trimmed
        .strip_suffix(".git")
        .unwrap_or(trimmed)
        .trim_end_matches('/');

    if let Some((scheme, rest)) = without_git
        .strip_prefix("https://")
        .map(|r| ("https://", r))
        .or_else(|| without_git.strip_prefix("http://").map(|r| ("http://", r)))
    {
        let (authority, path) = match rest.split_once('/') {
            Some((auth, p)) => (auth, Some(p)),
            None => (rest, None),
        };
        let host_port = authority
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(authority);
        if host_port.is_empty() {
            return None;
        }
        return match path {
            Some(p) if !p.is_empty() => Some(format!("{scheme}{host_port}/{p}")),
            _ => Some(format!("{scheme}{host_port}")),
        };
    }

    if let Some(rest) = without_git.strip_prefix("ssh://") {
        let host_and_path = rest.split_once('@').map(|(_, rhs)| rhs).unwrap_or(rest);
        let (host_port, path) = host_and_path.split_once('/')?;
        let host = host_port
            .split_once(':')
            .map(|(h, _)| h)
            .unwrap_or(host_port);
        if host.is_empty() || path.is_empty() {
            return None;
        }
        let resolved = resolve_ssh_host(host).unwrap_or_else(|| host.to_string());
        let web_host = normalize_ssh_web_host(&resolved);
        Some(format!("https://{web_host}/{path}"))
    } else if let Some((left, path)) = without_git.split_once(':') {
        let host = left.split_once('@').map(|(_, h)| h).unwrap_or(left);
        if host.is_empty() || path.is_empty() {
            return None;
        }
        let resolved = resolve_ssh_host(host).unwrap_or_else(|| host.to_string());
        let web_host = normalize_ssh_web_host(&resolved);
        Some(format!("https://{web_host}/{path}"))
    } else {
        None
    }
}

fn commit_web_url_from_base(base: &str, hash: &str) -> String {
    let host = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
        .and_then(|s| s.split('/').next())
        .unwrap_or("")
        .to_ascii_lowercase();

    if host.contains("gitlab") {
        format!("{base}/-/commit/{hash}")
    } else if host.contains("bitbucket") {
        format!("{base}/commits/{hash}")
    } else {
        format!("{base}/commit/{hash}")
    }
}

fn commit_web_url_from_remote_with_resolver<F>(
    remote_url: &str,
    hash: &str,
    resolve_ssh_host: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let base = repo_web_url_from_remote_with_resolver(remote_url, resolve_ssh_host)?;
    Some(commit_web_url_from_base(&base, hash))
}

#[cfg(test)]
fn commit_web_url_from_remote(remote_url: &str, hash: &str) -> Option<String> {
    commit_web_url_from_remote_with_resolver(remote_url, hash, |_| None)
}

fn get_repo_remote_url() -> Result<String, String> {
    let repo = Repository::open(".").map_err(|e| e.message().to_string())?;
    let upstream_remote = repo
        .head()
        .ok()
        .and_then(|h| h.name().ok().map(str::to_string))
        .and_then(|refname| repo.branch_upstream_remote(&refname).ok())
        .and_then(|buf| buf.as_str().ok().map(str::to_string));

    let remote_name = upstream_remote
        .or_else(|| {
            repo.find_remote("origin")
                .ok()
                .map(|_| "origin".to_string())
        })
        .or_else(|| {
            repo.remotes()
                .ok()
                .and_then(|r| r.get(0).ok().flatten().map(str::to_string))
        })
        .ok_or_else(|| "no git remote configured".to_string())?;

    let remote = repo
        .find_remote(&remote_name)
        .map_err(|e| e.message().to_string())?;
    let url = remote
        .url()
        .ok()
        .ok_or_else(|| format!("remote '{remote_name}' has no URL"))?;
    Ok(url.to_string())
}

fn get_repo_web_url() -> Result<String, String> {
    let url = get_repo_remote_url()?;
    repo_web_url_from_remote_with_resolver(&url, resolve_ssh_hostname_from_config)
        .ok_or_else(|| format!("unsupported remote URL: {url}"))
}

fn get_commit_web_url(hash: &str) -> Result<String, String> {
    let url = get_repo_remote_url()?;
    commit_web_url_from_remote_with_resolver(&url, hash, resolve_ssh_hostname_from_config)
        .ok_or_else(|| format!("unsupported remote URL: {url}"))
}

fn format_custom_commit_url(template: &str, hash: &str) -> String {
    let trimmed = template.trim();
    if trimmed.contains("{hash}") {
        trimmed.replace("{hash}", hash)
    } else {
        format!("{}/{hash}", trimmed.trim_end_matches('/'))
    }
}

fn resolve_repo_web_url<F>(custom_repo_url: Option<&str>, fallback: F) -> Result<String, String>
where
    F: FnOnce() -> Result<String, String>,
{
    if let Some(url) = custom_repo_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(url.trim_end_matches('/').to_string());
    }
    fallback()
}

fn resolve_commit_web_url<F>(
    custom_repo_url: Option<&str>,
    custom_commit_url: Option<&str>,
    hash: &str,
    fallback: F,
) -> Result<String, String>
where
    F: FnOnce(&str) -> Result<String, String>,
{
    if let Some(template) = custom_commit_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(format_custom_commit_url(template, hash));
    }
    if let Some(repo_url) = custom_repo_url.map(str::trim).filter(|u| !u.is_empty()) {
        return Ok(commit_web_url_from_base(
            repo_url.trim_end_matches('/'),
            hash,
        ));
    }
    fallback(hash)
}

fn open_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn format_history_status(entry: &HistoryEntry) -> String {
    format!("{} · {} · {}", entry.branch, entry.date, entry.author)
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbcopy", &[])];
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[("cmd", &["/C", "clip"])];
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    let mut last_err = "no clipboard tool available".to_string();
    for (cmd, args) in candidates {
        match Command::new(cmd)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                match child.wait() {
                    Ok(status) if status.success() => return Ok(()),
                    Ok(status) => last_err = format!("{cmd} exited with {status}"),
                    Err(err) => last_err = err.to_string(),
                }
            }
            Err(err) => last_err = err.to_string(),
        }
    }
    Err(last_err)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionTarget {
    ScreenOnly,
    Editor,
    Diff,
    LocalPty,
    RemotePty,
    AgentPty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PanelSelection {
    panel_rect: Rect,
    target: SelectionTarget,
    /// Anchor in content coordinates `(scroll_x + rel_col, scroll_y + rel_row)`.
    anchor: (isize, isize),
    /// Cursor in content coordinates `(scroll_x + rel_col, scroll_y + rel_row)`.
    cursor: (isize, isize),
    is_dragging: bool,
}

impl PanelSelection {
    #[cfg(test)]
    fn screen_only(panel_rect: Rect, anchor: (u16, u16), cursor: (u16, u16)) -> Self {
        let a = clamp_pos_to_rect(anchor.0, anchor.1, panel_rect);
        let c = clamp_pos_to_rect(cursor.0, cursor.1, panel_rect);
        Self {
            panel_rect,
            target: SelectionTarget::ScreenOnly,
            anchor: screen_to_content(a, panel_rect, (0, 0)),
            cursor: screen_to_content(c, panel_rect, (0, 0)),
            is_dragging: false,
        }
    }

    fn start(
        panel_rect: Rect,
        target: SelectionTarget,
        col: u16,
        row: u16,
        scroll: (isize, isize),
    ) -> Self {
        let clamped = clamp_pos_to_rect(col, row, panel_rect);
        let content_pos = screen_to_content(clamped, panel_rect, scroll);
        Self {
            panel_rect,
            target,
            anchor: content_pos,
            cursor: content_pos,
            is_dragging: true,
        }
    }
}

fn clamp_pos_to_rect(col: u16, row: u16, rect: Rect) -> (u16, u16) {
    if rect.width == 0 || rect.height == 0 {
        return (rect.x, rect.y);
    }
    let max_x = rect.right().saturating_sub(1);
    let max_y = rect.bottom().saturating_sub(1);
    (col.clamp(rect.x, max_x), row.clamp(rect.y, max_y))
}

fn screen_to_content(pos: (u16, u16), rect: Rect, scroll: (isize, isize)) -> (isize, isize) {
    (
        scroll.0 + (pos.0 as isize - rect.x as isize),
        scroll.1 + (pos.1 as isize - rect.y as isize),
    )
}

fn content_to_screen(pos: (isize, isize), rect: Rect, scroll: (isize, isize)) -> (isize, isize) {
    (
        rect.x as isize + (pos.0 - scroll.0),
        rect.y as isize + (pos.1 - scroll.1),
    )
}

fn normalized_content_bounds(sel: &PanelSelection) -> ((isize, isize), (isize, isize)) {
    if (sel.anchor.1, sel.anchor.0) <= (sel.cursor.1, sel.cursor.0) {
        (sel.anchor, sel.cursor)
    } else {
        (sel.cursor, sel.anchor)
    }
}

fn selection_col_range_for_row(
    rect: Rect,
    start: (isize, isize),
    end: (isize, isize),
    row: u16,
) -> Option<(u16, u16)> {
    let row_i = row as isize;
    if rect.width == 0 || rect.height == 0 || row_i < start.1 || row_i > end.1 {
        return None;
    }
    let min_x = rect.x as isize;
    let max_x = rect.right().saturating_sub(1) as isize;
    let c_start = if row_i == start.1 {
        start.0.max(min_x)
    } else {
        min_x
    };
    let c_end = if row_i == end.1 {
        end.0.min(max_x)
    } else {
        max_x
    };
    if c_start <= c_end && c_start <= max_x && c_end >= min_x {
        Some((c_start as u16, c_end as u16))
    } else {
        None
    }
}

fn highlight_panel_selection(
    buf: &mut ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
) {
    if sel.anchor == sel.cursor || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return;
    }
    let (c_start, c_end) = normalized_content_bounds(sel);
    let start = content_to_screen(c_start, sel.panel_rect, scroll);
    let end = content_to_screen(c_end, sel.panel_rect, scroll);
    let buf_area = buf.area;
    let y_min = (sel.panel_rect.top() as isize).max(buf_area.top() as isize);
    let y_max = (sel.panel_rect.bottom().saturating_sub(1) as isize)
        .min(buf_area.bottom().saturating_sub(1) as isize);
    let y_start = start.1.max(y_min);
    let y_end = end.1.min(y_max);
    if y_start > y_end {
        return;
    }
    for y in (y_start as u16)..=(y_end as u16) {
        if let Some((col_start, col_end)) =
            selection_col_range_for_row(sel.panel_rect, start, end, y)
        {
            let x_start = col_start.max(buf_area.left());
            let x_end = col_end.min(buf_area.right().saturating_sub(1));
            for x in x_start..=x_end {
                buf[(x, y)].modifier.insert(Modifier::REVERSED);
            }
        }
    }
}

fn extract_panel_selection_text(
    buf: &ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
) -> String {
    if sel.anchor == sel.cursor || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (c_start, c_end) = normalized_content_bounds(sel);
    let start = content_to_screen(c_start, sel.panel_rect, scroll);
    let end = content_to_screen(c_end, sel.panel_rect, scroll);
    let buf_area = buf.area;
    let y_min = (sel.panel_rect.top() as isize).max(buf_area.top() as isize);
    let y_max = (sel.panel_rect.bottom().saturating_sub(1) as isize)
        .min(buf_area.bottom().saturating_sub(1) as isize);
    let y_start = start.1.max(y_min);
    let y_end = end.1.min(y_max);
    if y_start > y_end {
        return String::new();
    }
    let mut lines = Vec::new();
    for y in (y_start as u16)..=(y_end as u16) {
        if let Some((col_start, col_end)) =
            selection_col_range_for_row(sel.panel_rect, start, end, y)
        {
            let x_start = col_start.max(buf_area.left());
            let x_end = col_end.min(buf_area.right().saturating_sub(1));
            let mut line = String::new();
            for x in x_start..=x_end {
                line.push_str(buf[(x, y)].symbol());
            }
            lines.push(line.trim_end_matches(' ').to_string());
        }
    }
    lines.join("\n")
}

fn slice_str_by_cols(s: &str, start_col: usize, end_col: Option<usize>) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx < start_col {
            continue;
        }
        if let Some(end) = end_col
            && idx > end
        {
            break;
        }
        out.push(ch);
    }
    out.trim_end_matches(' ').to_string()
}

fn extract_line_range_selection_text<I, S>(
    lines_iter: I,
    start: (isize, isize),
    end: (isize, isize),
) -> String
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    let start_row = start.1.max(0) as usize;
    let end_row = end.1.max(0) as usize;
    if end.1 < 0 || start_row > end_row {
        return String::new();
    }
    let start_col = start.0.max(0) as usize;
    let end_col = end.0.max(0) as usize;
    let mut out = Vec::new();
    for (row_idx, line) in lines_iter.enumerate().skip(start_row) {
        if row_idx > end_row {
            break;
        }
        let s = line.as_ref();
        let c_start = if row_idx == start_row { start_col } else { 0 };
        let c_end = if row_idx == end_row {
            Some(end_col)
        } else {
            None
        };
        out.push(slice_str_by_cols(s, c_start, c_end));
    }
    out.join("\n")
}

fn extract_editor_selection_text(
    editor_buf: &str,
    tab_size: usize,
    sel: &PanelSelection,
) -> String {
    if sel.anchor == sel.cursor || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    let tab_spaces = " ".repeat(tab_size);
    extract_line_range_selection_text(
        editor_buf.split('\n').map(|l| l.replace('\t', &tab_spaces)),
        start,
        end,
    )
}

fn extract_diff_selection_text(
    diff_lines: &[Line<'static>],
    diff_wrap: bool,
    sel: &PanelSelection,
) -> String {
    if sel.anchor == sel.cursor || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    if !diff_wrap {
        return extract_line_range_selection_text(
            diff_lines.iter().map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            }),
            start,
            end,
        );
    }
    let start_row = start.1.max(0) as usize;
    let end_row = end.1.max(0) as usize;
    if end.1 < 0 || start_row > end_row {
        return String::new();
    }
    let total_rows = (end_row - start_row + 1).min(4096) as u16;
    let tmp_area = Rect::new(0, 0, sel.panel_rect.width, total_rows);
    let mut tmp_buf = ratatui::buffer::Buffer::empty(tmp_area);
    let widget = Paragraph::new(diff_lines.to_vec())
        .wrap(Wrap { trim: false })
        .scroll((start_row.min(u16::MAX as usize) as u16, 0));
    ratatui::widgets::Widget::render(widget, tmp_area, &mut tmp_buf);
    let mut out = Vec::new();
    for rel_y in 0..total_rows {
        let abs_y = start_row + rel_y as usize;
        let c_start = if abs_y == start_row {
            (start.0.max(0) as u16).min(sel.panel_rect.width.saturating_sub(1))
        } else {
            0
        };
        let c_end = if abs_y == end_row {
            (end.0.max(0) as u16).min(sel.panel_rect.width.saturating_sub(1))
        } else {
            sel.panel_rect.width.saturating_sub(1)
        };
        if c_start <= c_end {
            let mut line = String::new();
            for x in c_start..=c_end {
                line.push_str(tmp_buf[(x, rel_y)].symbol());
            }
            out.push(line.trim_end_matches(' ').to_string());
        }
    }
    out.join("\n")
}

fn extract_pty_selection_text(parser: &Arc<Mutex<Parser>>, sel: &PanelSelection) -> String {
    if sel.anchor == sel.cursor || sel.panel_rect.width == 0 || sel.panel_rect.height == 0 {
        return String::new();
    }
    let (start, end) = normalized_content_bounds(sel);
    let mut parser = parser.lock().unwrap();
    let orig_sb = parser.screen().scrollback();
    let (rows, cols) = parser.screen().size();
    if rows == 0 || cols == 0 {
        return String::new();
    }
    let max_col = cols.saturating_sub(1);
    let start_y = start.1;
    let end_y = end.1;
    let mut out = Vec::new();
    for cy in start_y..=end_y {
        let cur_sb = parser.screen().scrollback() as isize;
        let mut r = cy + cur_sb;
        if r < 0 || r >= rows as isize {
            let target_sb = if cy < 0 { (-cy) as usize } else { 0 };
            parser.screen_mut().set_scrollback(target_sb);
            let actual_sb = parser.screen().scrollback() as isize;
            r = cy + actual_sb;
        }
        if r >= 0 && (r as u16) < rows {
            let c_start = if cy == start_y {
                (start.0.max(0) as u16).min(max_col)
            } else {
                0
            };
            let c_end = if cy == end_y {
                (end.0.max(0) as u16).min(max_col)
            } else {
                max_col
            };
            if c_start <= c_end {
                let mut line = String::new();
                for c in c_start..=c_end {
                    if let Some(cell) = parser.screen().cell(r as u16, c) {
                        if cell.is_wide_continuation() {
                            continue;
                        }
                        let text = cell.contents();
                        if text.is_empty() {
                            line.push(' ');
                        } else {
                            line.push_str(text);
                        }
                    } else {
                        line.push(' ');
                    }
                }
                out.push(line.trim_end_matches(' ').to_string());
            }
        }
    }
    parser.screen_mut().set_scrollback(orig_sb);
    out.join("\n")
}

fn selection_scroll_offset(
    target: SelectionTarget,
    app: &App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) -> (isize, isize) {
    match target {
        SelectionTarget::ScreenOnly => (0, 0),
        SelectionTarget::Editor => (app.editor_scroll.1 as isize, app.editor_scroll.0 as isize),
        SelectionTarget::Diff => (
            if app.diff_wrap {
                0
            } else {
                app.diff_h_scroll as isize
            },
            app.diff_scroll as isize,
        ),
        SelectionTarget::LocalPty => (
            0,
            -(main_pty.parser.lock().unwrap().screen().scrollback() as isize),
        ),
        SelectionTarget::RemotePty => (
            0,
            remote_pty
                .map(|p| -(p.parser.lock().unwrap().screen().scrollback() as isize))
                .unwrap_or(0),
        ),
        SelectionTarget::AgentPty => (
            0,
            agent_pty
                .map(|p| -(p.parser.lock().unwrap().screen().scrollback() as isize))
                .unwrap_or(0),
        ),
    }
}

fn scroll_selection_target_vertically(
    sel: PanelSelection,
    up: bool,
    lines: u16,
    app: &mut App,
    main_pty: &mut PtySession,
    remote_pty: Option<&mut PtySession>,
    agent_pty: Option<&mut PtySession>,
) {
    let target = sel.target;
    let panel_rect = sel.panel_rect;
    let scroll_pty_if_normal = |pty: &mut PtySession| {
        let mut parser = pty.parser.lock().unwrap();
        let screen = parser.screen();
        if screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
            && !screen.alternate_screen()
        {
            let cur = screen.scrollback();
            let next = if up {
                cur.saturating_add(lines as usize)
            } else {
                cur.saturating_sub(lines as usize)
            };
            parser.screen_mut().set_scrollback(next);
        }
    };
    match target {
        SelectionTarget::ScreenOnly => {}
        SelectionTarget::Editor => {
            if up {
                app.editor_scroll.0 = app.editor_scroll.0.saturating_sub(lines);
            } else {
                app.scroll_editor_down(lines, panel_rect.height);
            }
        }
        SelectionTarget::Diff => {
            if up {
                app.diff_scroll = app.diff_scroll.saturating_sub(lines);
            } else {
                app.scroll_diff_down(lines);
            }
        }
        SelectionTarget::LocalPty => scroll_pty_if_normal(main_pty),
        SelectionTarget::RemotePty => {
            if let Some(pty) = remote_pty {
                scroll_pty_if_normal(pty);
            }
        }
        SelectionTarget::AgentPty => {
            if let Some(pty) = agent_pty {
                scroll_pty_if_normal(pty);
            }
        }
    }
}

fn update_panel_selection_on_drag(
    mouse_col: u16,
    mouse_row: u16,
    app: &mut App,
    main_pty: &mut PtySession,
    mut remote_pty: Option<&mut PtySession>,
    mut agent_pty: Option<&mut PtySession>,
) {
    let Some(sel) = app.panel_selection else {
        return;
    };
    if mouse_row < sel.panel_rect.top() {
        let lines = (sel.panel_rect.top() - mouse_row).min(3);
        scroll_selection_target_vertically(
            sel,
            true,
            lines,
            app,
            main_pty,
            remote_pty.as_deref_mut(),
            agent_pty.as_deref_mut(),
        );
    } else if mouse_row >= sel.panel_rect.bottom() {
        let lines = (mouse_row - sel.panel_rect.bottom() + 1).min(3);
        scroll_selection_target_vertically(
            sel,
            false,
            lines,
            app,
            main_pty,
            remote_pty.as_deref_mut(),
            agent_pty.as_deref_mut(),
        );
    }
    let scroll = selection_scroll_offset(
        sel.target,
        app,
        main_pty,
        remote_pty.as_deref(),
        agent_pty.as_deref(),
    );
    let clamped = clamp_pos_to_rect(mouse_col, mouse_row, sel.panel_rect);
    if let Some(ref mut s) = app.panel_selection {
        s.cursor = screen_to_content(clamped, s.panel_rect, scroll);
        s.is_dragging = true;
    }
}

fn update_dragging_selection_cursor(
    mouse_col: u16,
    mouse_row: u16,
    app: &mut App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) {
    let Some(sel) = app.panel_selection else {
        return;
    };
    if !sel.is_dragging {
        return;
    }
    let scroll = selection_scroll_offset(sel.target, app, main_pty, remote_pty, agent_pty);
    let clamped = clamp_pos_to_rect(mouse_col, mouse_row, sel.panel_rect);
    if let Some(ref mut s) = app.panel_selection {
        s.cursor = screen_to_content(clamped, s.panel_rect, scroll);
    }
}

fn extract_panel_selection_text_with_sources(
    buf: &ratatui::buffer::Buffer,
    sel: &PanelSelection,
    scroll: (isize, isize),
    app: &App,
    main_pty: &PtySession,
    remote_pty: Option<&PtySession>,
    agent_pty: Option<&PtySession>,
) -> String {
    let (start, end) = normalized_content_bounds(sel);
    let fits_viewport = start.1 >= scroll.1 && end.1 < scroll.1 + sel.panel_rect.height as isize;
    match sel.target {
        SelectionTarget::ScreenOnly => extract_panel_selection_text(buf, sel, scroll),
        SelectionTarget::Editor if !fits_viewport => {
            extract_editor_selection_text(&app.editor_buf, app.settings.tab_size, sel)
        }
        SelectionTarget::Diff if !fits_viewport => {
            extract_diff_selection_text(&app.diff_lines, app.diff_wrap, sel)
        }
        SelectionTarget::LocalPty if !fits_viewport => {
            extract_pty_selection_text(&main_pty.parser, sel)
        }
        SelectionTarget::RemotePty if !fits_viewport => remote_pty
            .map(|p| extract_pty_selection_text(&p.parser, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        SelectionTarget::AgentPty if !fits_viewport => agent_pty
            .map(|p| extract_pty_selection_text(&p.parser, sel))
            .unwrap_or_else(|| extract_panel_selection_text(buf, sel, scroll)),
        _ => extract_panel_selection_text(buf, sel, scroll),
    }
}

fn copy_panel_selection_status(text: &str) -> String {
    if text.is_empty() {
        return "Nothing selected to copy".to_string();
    }
    match copy_to_clipboard(text) {
        Ok(()) => {
            let line_count = text.lines().count().max(1);
            let noun = if line_count == 1 { "line" } else { "lines" };
            format!("Copied {line_count} {noun} from panel")
        }
        Err(err) => format!("Copy failed: {err}"),
    }
}

fn get_git_history(limit: usize, branch_only: bool) -> (Vec<HistoryEntry>, bool, usize) {
    let Ok(repo) = Repository::open(".") else {
        return (vec![], false, 0);
    };
    get_git_history_from_repo(&repo, limit, branch_only)
}

fn get_git_history_from_repo(
    repo: &Repository,
    limit: usize,
    branch_only: bool,
) -> (Vec<HistoryEntry>, bool, usize) {
    let Ok(head) = repo.head() else {
        return (vec![], false, 0);
    };
    let Some(head_oid) = head.target() else {
        return (vec![], false, 0);
    };

    let head_branch = head.shorthand().ok().unwrap_or("HEAD").to_string();
    let parent_base_oid = resolve_parent_branch(repo).map(|(_, oid)| oid);
    let mut upstream_name: Option<String> = None;
    let upstream_oid = if head.is_branch() {
        head.shorthand()
            .ok()
            .and_then(|name| repo.find_branch(name, git2::BranchType::Local).ok())
            .and_then(|branch| branch.upstream().ok())
            .and_then(|upstream| {
                upstream_name = upstream.name().ok().flatten().map(|s| s.to_string());
                upstream.get().target()
            })
    } else {
        None
    };

    let mut local_branches: Vec<(String, git2::Oid)> = Vec::new();
    if let Ok(branches) = repo.branches(Some(git2::BranchType::Local)) {
        for (branch, _) in branches.flatten() {
            if let (Ok(Some(name)), Some(oid)) = (branch.name(), branch.get().target()) {
                local_branches.push((name.to_string(), oid));
            }
        }
    }
    let default_base_name = resolve_default_base_branch(repo).map(|(name, _)| name);
    local_branches.sort_by(|(name_a, tip_a), (name_b, tip_b)| {
        if tip_a != tip_b {
            if repo.graph_descendant_of(*tip_b, *tip_a).unwrap_or(false) {
                return std::cmp::Ordering::Less;
            }
            if repo.graph_descendant_of(*tip_a, *tip_b).unwrap_or(false) {
                return std::cmp::Ordering::Greater;
            }
        }
        let a_is_default = default_base_name.as_deref() == Some(name_a.as_str());
        let b_is_default = default_base_name.as_deref() == Some(name_b.as_str());
        b_is_default
            .cmp(&a_is_default)
            .then_with(|| name_a.cmp(name_b))
    });

    let remote_tips: Vec<git2::Oid> = if let Some(u_oid) = upstream_oid {
        vec![u_oid]
    } else {
        match repo.branches(Some(git2::BranchType::Remote)) {
            Ok(branches) => branches
                .filter_map(|b| b.ok().and_then(|(branch, _)| branch.get().target()))
                .collect(),
            _ => {
                vec![]
            }
        }
    };

    let branch_commit_count = repo
        .revwalk()
        .ok()
        .map(|mut rw| {
            let _ = rw.push(head_oid);
            if let Some(base_oid) = parent_base_oid {
                let _ = rw.hide(base_oid);
            }
            rw.filter_map(Result::ok).count()
        })
        .unwrap_or(0);

    let Ok(mut revwalk) = repo.revwalk() else {
        return (vec![], false, branch_commit_count);
    };
    let _ = revwalk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME);
    let _ = revwalk.push(head_oid);
    if let Some(u_oid) = upstream_oid {
        let _ = revwalk.push(u_oid);
    }
    if branch_only && let Some(base_oid) = parent_base_oid {
        let _ = revwalk.hide(base_oid);
    }

    let take_count = limit.saturating_add(1);
    let mut commits: Vec<(git2::Oid, git2::Commit)> = revwalk
        .take(take_count)
        .filter_map(|oid| {
            let oid = oid.ok()?;
            let commit = repo.find_commit(oid).ok()?;
            Some((oid, commit))
        })
        .collect();

    let has_more = commits.len() > limit;
    if has_more {
        commits.truncate(limit);
    }
    if commits.is_empty() {
        return (vec![], has_more, branch_commit_count);
    }

    let target_set: HashSet<git2::Oid> = commits.iter().map(|(oid, _)| *oid).collect();
    let min_time = commits
        .iter()
        .map(|(_, c)| c.time().seconds())
        .min()
        .unwrap_or(0);

    let local_reachable: Option<HashSet<git2::Oid>> =
        upstream_oid.map(|_| walk_reachable_targets(repo, &[head_oid], &target_set, min_time));
    let remote_reachable = walk_reachable_targets(repo, &remote_tips, &target_set, min_time);
    let base_reachable: Option<HashSet<git2::Oid>> = if branch_only {
        None
    } else {
        parent_base_oid
            .map(|base_oid| walk_reachable_targets(repo, &[base_oid], &target_set, min_time))
    };

    let branch_reachable: Vec<(&str, HashSet<git2::Oid>)> = local_branches
        .iter()
        .map(|(name, tip)| {
            (
                name.as_str(),
                walk_reachable_targets(repo, &[*tip], &target_set, min_time),
            )
        })
        .collect();

    let entries: Vec<HistoryEntry> = commits
        .into_iter()
        .map(|(oid, commit)| {
            let hash = commit.id().to_string();
            let summary = commit.summary().ok().flatten().unwrap_or("").to_string();
            let has_body = commit
                .body()
                .ok()
                .flatten()
                .is_some_and(|b| !b.trim().is_empty());
            let author = commit.author().name().unwrap_or("unknown").to_string();
            let date = format_git_time(&commit.time());
            let in_local = local_reachable
                .as_ref()
                .is_none_or(|set| set.contains(&oid));
            let in_remote = remote_reachable.contains(&oid);
            let location = match (in_local, in_remote) {
                (true, true) => CommitLocation::Both,
                (true, false) => CommitLocation::LocalOnly,
                (false, true) => CommitLocation::RemoteOnly,
                (false, false) => CommitLocation::LocalOnly,
            };
            let on_current_branch = base_reachable
                .as_ref()
                .is_none_or(|set| !set.contains(&oid));
            let matching_branches: Vec<&str> = branch_reachable
                .iter()
                .filter(|(_, set)| set.contains(&oid))
                .map(|(name, _)| *name)
                .collect();
            let branch = if !matching_branches.is_empty() {
                if matching_branches.len() <= 3 {
                    matching_branches.join(", ")
                } else {
                    format!(
                        "{} +{}",
                        matching_branches[..3].join(", "),
                        matching_branches.len() - 3
                    )
                }
            } else if location == CommitLocation::RemoteOnly {
                upstream_name.clone().unwrap_or_else(|| head_branch.clone())
            } else {
                head_branch.clone()
            };
            HistoryEntry {
                hash,
                summary,
                has_body,
                branch,
                date,
                author,
                location,
                on_current_branch,
            }
        })
        .collect();

    (entries, has_more, branch_commit_count)
}

fn walk_reachable_targets(
    repo: &Repository,
    tips: &[git2::Oid],
    targets: &HashSet<git2::Oid>,
    min_target_time: i64,
) -> HashSet<git2::Oid> {
    let mut found = HashSet::new();
    if tips.is_empty() || targets.is_empty() {
        return found;
    }
    let Ok(mut rw) = repo.revwalk() else {
        return found;
    };
    let _ = rw.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME);
    for &tip in tips {
        let _ = rw.push(tip);
    }
    let cutoff = min_target_time.saturating_sub(86_400 * 30);
    for oid in rw.flatten() {
        if targets.contains(&oid) {
            found.insert(oid);
            if found.len() == targets.len() {
                break;
            }
        }
        if let Ok(commit) = repo.find_commit(oid)
            && commit.time().seconds() < cutoff
        {
            break;
        }
    }
    found
}

fn history_entry_badge(entry: &HistoryEntry, theme: &Theme) -> (&'static str, Color) {
    if !entry.on_current_branch {
        return ("  ", theme.status_color);
    }
    match entry.location {
        CommitLocation::LocalOnly => ("↑ ", theme.accent_color),
        CommitLocation::RemoteOnly => ("↓ ", theme.diff_hunk_color),
        CommitLocation::Both => ("✓ ", theme.diff_add_color),
    }
}

fn wrap_words_to_width(text: &str, max_width: usize) -> Vec<String> {
    let width = max_width.max(1);
    if text.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;

    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if current.is_empty() {
            if word_len <= width {
                current.push_str(word);
                current_len = word_len;
            } else {
                for ch in word.chars() {
                    if current_len == width {
                        lines.push(std::mem::take(&mut current));
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += 1;
                }
            }
        } else if current_len + 1 + word_len <= width {
            current.push(' ');
            current.push_str(word);
            current_len += 1 + word_len;
        } else {
            lines.push(std::mem::take(&mut current));
            current_len = 0;
            if word_len <= width {
                current.push_str(word);
                current_len = word_len;
            } else {
                for ch in word.chars() {
                    if current_len == width {
                        lines.push(std::mem::take(&mut current));
                        current_len = 0;
                    }
                    current.push(ch);
                    current_len += 1;
                }
            }
        }
    }

    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

fn format_history_selected_lines<'a>(
    entry: &'a HistoryEntry,
    theme: &Theme,
    content_width: u16,
    focused: bool,
) -> Vec<Line<'a>> {
    let (badge, badge_color) = history_entry_badge(entry, theme);
    let summary_color = if entry.on_current_branch {
        theme.fg_color
    } else {
        theme.status_color
    };
    let text_width = usize::from(content_width.saturating_sub(2)).max(1);
    let display_summary: std::borrow::Cow<'a, str> = if entry.has_body {
        std::borrow::Cow::Owned(format!("{} …", entry.summary))
    } else {
        std::borrow::Cow::Borrowed(entry.summary.as_str())
    };
    let wrapped = wrap_words_to_width(&display_summary, text_width);
    wrapped
        .into_iter()
        .enumerate()
        .map(|(idx, chunk)| {
            if focused {
                let prefix = if idx == 0 { badge } else { "  " };
                Line::from(format!("{prefix}{chunk}"))
            } else if idx == 0 {
                Line::from(vec![
                    Span::styled(badge, Style::default().fg(badge_color)),
                    Span::styled(chunk, Style::default().fg(summary_color)),
                ])
            } else {
                Line::from(vec![
                    Span::raw("  "),
                    Span::styled(chunk, Style::default().fg(summary_color)),
                ])
            }
        })
        .collect()
}

fn build_list_row_to_item_map(
    item_heights: &[usize],
    offset: usize,
    viewport_height: u16,
) -> Vec<usize> {
    let cap = usize::from(viewport_height);
    let mut row_items = Vec::with_capacity(cap);
    for (idx, &h) in item_heights.iter().enumerate().skip(offset) {
        for _ in 0..h.max(1) {
            if row_items.len() >= cap {
                return row_items;
            }
            row_items.push(idx);
        }
    }
    row_items
}

fn format_history_line<'a>(entry: &'a HistoryEntry, theme: &Theme) -> Line<'a> {
    let (badge, badge_color) = history_entry_badge(entry, theme);
    let summary_color = if entry.on_current_branch {
        theme.fg_color
    } else {
        theme.status_color
    };
    let mut spans = vec![
        Span::styled(badge, Style::default().fg(badge_color)),
        Span::styled(entry.summary.as_str(), Style::default().fg(summary_color)),
    ];
    if entry.has_body {
        spans.push(Span::styled(" …", Style::default().fg(theme.accent_color)));
    }
    Line::from(spans)
}

fn render_pty_screen(
    f: &mut ratatui::Frame,
    area: Rect,
    screen: &vt100::Screen,
    is_focused: bool,
    allow_real_cursor: bool,
    unfocused_cursor_bg: Color,
) {
    let mut use_real_cursor = false;
    let cursor_pos = if !screen.hide_cursor() && screen.scrollback() == 0 {
        let (c_row, c_col) = screen.cursor_position();
        if c_row < area.height && c_col < area.width {
            Some(Position::new(area.x + c_col, area.y + c_row))
        } else {
            None
        }
    } else {
        None
    };
    if is_focused
        && allow_real_cursor
        && let Some(pos) = cursor_pos
    {
        f.set_cursor_position(pos);
        use_real_cursor = true;
    }
    // Never let tui-term write a block glyph ('█', '▁', '▏') into the buffer:
    // selecting/copying from the terminal would copy that glyph instead of the
    // underlying character or space. Highlight the unfocused cursor cell with
    // a subtle underline instead of a solid background so it is clearly distinct
    // from the active native cursor on both light and dark themes.
    let widget =
        PseudoTerminal::new(screen).cursor(tui_term::widget::Cursor::default().visibility(false));
    f.render_widget(widget, area);
    if !use_real_cursor
        && let Some(pos) = cursor_pos
        && let Some(cell) = f.buffer_mut().cell_mut(pos)
    {
        if cell.symbol() == " " {
            cell.set_fg(unfocused_cursor_bg);
        }
        cell.set_style(cell.style().add_modifier(Modifier::UNDERLINED));
    }
}

fn render_pty_widget(
    f: &mut ratatui::Frame,
    area: Rect,
    pty: &mut PtySession,
    is_focused: bool,
    allow_real_cursor: bool,
    unfocused_cursor_bg: Color,
) {
    pty.resize_if_needed(area.height, area.width);
    let parser = pty.parser.lock().unwrap();
    render_pty_screen(
        f,
        area,
        parser.screen(),
        is_focused,
        allow_real_cursor,
        unfocused_cursor_bg,
    );
}

fn diff_panel_title(ignore_whitespace: bool, diff_wrap: bool) -> &'static str {
    match (ignore_whitespace, diff_wrap) {
        (true, true) => "GIT DIFF [ignore-ws, wrap]",
        (true, false) => "GIT DIFF [ignore-ws]",
        (false, true) => "GIT DIFF [wrap]",
        (false, false) => "GIT DIFF",
    }
}

fn diff_modal_title(
    source: &DiffPreviewSource,
    current_branch: &str,
    target_branch: &str,
    ignore_whitespace: bool,
) -> String {
    match source {
        DiffPreviewSource::BranchVsTarget => {
            format!("BRANCH DIFF: {current_branch} vs {target_branch}")
        }
        DiffPreviewSource::CommitVsParent { .. } => {
            if ignore_whitespace {
                format!("COMMIT DIFF: {current_branch} vs parent [ignore-ws]")
            } else {
                format!("COMMIT DIFF: {current_branch} vs parent")
            }
        }
        DiffPreviewSource::CommitVsWorkingTree { .. } => {
            if ignore_whitespace {
                format!("COMMIT DIFF: {current_branch} vs working tree [ignore-ws]")
            } else {
                format!("COMMIT DIFF: {current_branch} vs working tree")
            }
        }
    }
}

fn split_panel_with_header(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    hint: Option<&str>,
    active: bool,
    theme: &Theme,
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
                    .fg(theme.accent_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(theme.accent_color)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ),
        ]
    } else {
        vec![
            Span::raw("  "),
            Span::styled(title, Style::default().fg(theme.muted_color)),
        ]
    };

    if let Some(h) = hint {
        spans.push(Span::styled(
            format!("  {h}"),
            Style::default().fg(theme.muted_color),
        ));
    }

    f.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);
    chunks[1]
}

fn render_terminal_header(
    f: &mut ratatui::Frame,
    area: Rect,
    title: &str,
    active: bool,
    right_action: Option<(&str, Color)>,
    min_tab_label: Option<&str>,
    theme: &Theme,
) -> (Rect, Rect, Rect) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Fill(1)])
        .split(area);
    let header_rect = chunks[0];
    let body_rect = chunks[1];

    let title_w = if active {
        title.chars().count() as u16 + 4
    } else {
        title.chars().count() as u16 + 2
    };

    let min_text = min_tab_label.map(|l| format!("▾ {l}"));
    let min_w = min_text
        .as_ref()
        .map(|t| t.chars().count() as u16)
        .unwrap_or(0);

    let mut right_cursor = header_rect.x + header_rect.width;
    let mut min_tab_rect = Rect::default();
    if min_w > 0 && header_rect.width > title_w + min_w + 3 {
        right_cursor -= min_w;
        min_tab_rect = Rect::new(right_cursor, header_rect.y, min_w, 1);
    }

    let mut right_rect = Rect::default();
    if let Some((label, _)) = right_action {
        let rw = label.chars().count() as u16;
        let gap = if min_tab_rect.width > 0 { 2 } else { 0 };
        let used_right = (header_rect.x + header_rect.width) - right_cursor;
        if header_rect.width > title_w + used_right + gap + rw + 3 {
            right_cursor -= gap + rw;
            right_rect = Rect::new(right_cursor, header_rect.y, rw, 1);
        }
    }

    let left_reserved = (header_rect.x + header_rect.width) - right_cursor;
    let left_w = header_rect.width.saturating_sub(if left_reserved > 0 {
        left_reserved + 2
    } else {
        0
    });

    let spans = if active {
        vec![
            Span::styled(
                "▶ ",
                Style::default()
                    .fg(theme.accent_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {title} "),
                Style::default()
                    .fg(theme.accent_color)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            ),
        ]
    } else {
        vec![
            Span::raw("  "),
            Span::styled(title, Style::default().fg(theme.muted_color)),
        ]
    };

    if left_w > 0 {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(header_rect.x, header_rect.y, left_w, 1),
        );
    }
    if let Some((label, color)) = right_action
        && right_rect.width > 0
    {
        f.render_widget(
            Paragraph::new(Span::styled(label, Style::default().fg(color))),
            right_rect,
        );
    }
    if let Some(text) = min_text
        && min_tab_rect.width > 0
    {
        f.render_widget(
            Paragraph::new(Span::styled(text, Style::default().fg(theme.muted_color))),
            min_tab_rect,
        );
    }

    (body_rect, min_tab_rect, right_rect)
}

fn dim_background(f: &mut ratatui::Frame) {
    let area = f.area();
    let buf = f.buffer_mut();
    let dim = Style::default().add_modifier(Modifier::DIM);
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                cell.set_style(dim);
            }
        }
    }
}

fn push_git_args(force_with_lease: bool) -> &'static [&'static str] {
    if force_with_lease {
        &["push", "--force-with-lease"]
    } else {
        &["push"]
    }
}

fn popup_block<'a>(
    title: &'a str,
    hint: Option<&'a str>,
    accent: Color,
    muted: Color,
) -> Block<'a> {
    let spans = vec![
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
    let mut block = Block::default()
        .title(Line::from(spans))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .padding(Padding::new(2, 2, 1, 1));
    if let Some(h) = hint {
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {h} "),
            Style::default().fg(muted),
        )));
    }
    block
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

fn centered_fixed_rect(max_width: u16, height: u16, r: Rect) -> Rect {
    let w = max_width.min(r.width.saturating_sub(2).max(1)).min(r.width);
    let h = height.min(r.height.saturating_sub(2).max(1)).min(r.height);
    let x = r.x + r.width.saturating_sub(w) / 2;
    let y = r.y + r.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

fn wrapped_text_height(text: &str, max_width: u16) -> u16 {
    let w = max_width.saturating_sub(6).max(1) as usize;
    let mut total = 0u16;
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            total = total.saturating_add(1);
            continue;
        }
        let mut line_count = 1u16;
        let mut cur = 0usize;
        for word in raw_line.split_inclusive(' ') {
            let word_len = word.chars().count();
            if cur > 0 && cur + word_len > w {
                line_count = line_count.saturating_add(1);
                cur = 0;
            }
            if word_len > w {
                let extra = (word_len - 1) / w;
                line_count = line_count.saturating_add(extra as u16);
                cur = word_len % w;
                if cur == 0 {
                    cur = w;
                }
            } else {
                cur += word_len;
            }
        }
        total = total.saturating_add(line_count);
    }
    total.max(1)
}

fn wrapped_lines_height(lines: &[Line<'_>], max_width: u16) -> u16 {
    let joined = lines
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    wrapped_text_height(&joined, max_width)
}

fn line_col_from_offset(buf: &str, offset: usize, tab_size: usize) -> (usize, usize) {
    let mut clamped = offset.min(buf.len());
    while clamped > 0 && !buf.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let before = &buf[..clamped];
    let line = before.matches('\n').count();
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = before[line_start..]
        .chars()
        .map(|c| if c == '\t' { tab_size } else { 1 })
        .sum();
    (line, col)
}

fn offset_from_line_col(
    buf: &str,
    target_line: usize,
    target_col: usize,
    tab_size: usize,
) -> usize {
    let mut offset = 0;
    let lines: Vec<&str> = buf.split('\n').collect();
    let line_idx = target_line.min(lines.len().saturating_sub(1));
    for line in &lines[..line_idx] {
        offset += line.len() + 1;
    }
    let line = lines[line_idx];
    let mut col = 0;
    let mut col_bytes = line.len();
    for (idx, c) in line.char_indices() {
        let w = if c == '\t' { tab_size } else { 1 };
        if col + w > target_col {
            col_bytes = idx;
            break;
        }
        col += w;
    }
    offset + col_bytes
}

fn prev_char_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    if pos == 0 {
        return 0;
    }
    pos -= 1;
    while pos > 0 && !buf.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn next_char_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    if pos >= buf.len() {
        return buf.len();
    }
    pos += 1;
    while pos < buf.len() && !buf.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_word_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    while pos > 0 {
        let ch = buf[..pos].chars().next_back().unwrap();
        if is_word_char(ch) {
            break;
        }
        pos -= ch.len_utf8();
    }
    while pos > 0 {
        let ch = buf[..pos].chars().next_back().unwrap();
        if !is_word_char(ch) {
            break;
        }
        pos -= ch.len_utf8();
    }
    pos
}

fn next_word_boundary(buf: &str, offset: usize) -> usize {
    let mut pos = offset.min(buf.len());
    while pos < buf.len() {
        let ch = buf[pos..].chars().next().unwrap();
        if is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    while pos < buf.len() {
        let ch = buf[pos..].chars().next().unwrap();
        if !is_word_char(ch) {
            break;
        }
        pos += ch.len_utf8();
    }
    pos
}

/// Maps a viewport-relative row in a variable-height list to the item index.
fn queue_item_index_at_row(offset: usize, heights: &[u16], rel_row: u16) -> Option<usize> {
    let mut y = 0u16;
    for (idx, &h) in heights.iter().enumerate().skip(offset) {
        let next_y = y.saturating_add(h.max(1));
        if rel_row < next_y {
            return Some(idx);
        }
        y = next_y;
    }
    None
}

/// Computes the total height (including border and optional input row) for `LOCAL QUEUE`.
fn desired_agent_queue_height(
    queue: &[String],
    selected: usize,
    editing: Option<&AgentQueueEditMode>,
    agent_inner_width: u16,
    agent_inner_height: u16,
) -> u16 {
    if agent_inner_height < 5 {
        return 0;
    }
    let editing_h: u16 = if matches!(editing, Some(AgentQueueEditMode::Adding)) {
        1
    } else {
        0
    };
    let list_h: u16 = if queue.is_empty() {
        if editing_h > 0 { 0 } else { 1 }
    } else {
        let sel = selected.min(queue.len() - 1);
        let is_editing_item = matches!(editing, Some(AgentQueueEditMode::Editing(_)));
        let sel_lines = if editing_h == 0 && !is_editing_item {
            let content_width = usize::from(agent_inner_width.saturating_sub(2)).max(1);
            let prefix_w = format!("[{}] ", sel + 1).chars().count();
            let body_width = content_width.saturating_sub(prefix_w).max(1);
            wrap_words_to_width(&queue[sel], body_width).len() as u16
        } else {
            1
        };
        let other_items = (queue.len().saturating_sub(1) as u16).min(4);
        other_items.saturating_add(sel_lines)
    };
    let desired_queue_h = 2 + editing_h + list_h;
    let max_queue_h = agent_inner_height.saturating_sub(4).max(3);
    desired_queue_h.min(max_queue_h)
}

struct AgentQueueListParams<'a> {
    sel: usize,
    is_adding: bool,
    editing_idx: Option<usize>,
    edit_input: &'a str,
    edit_cursor: usize,
    list_width: u16,
    list_height: u16,
    q_active: bool,
    theme: &'a Theme,
}

/// Builds `Local Queue` list items, wrapping only the selected item and truncating others.
fn build_agent_queue_list_items(
    queue: &[String],
    params: &AgentQueueListParams<'_>,
) -> Vec<ListItem<'static>> {
    let AgentQueueListParams {
        sel,
        is_adding,
        editing_idx,
        edit_input,
        edit_cursor,
        list_width,
        list_height,
        q_active,
        theme,
    } = *params;
    let content_width = usize::from(list_width.saturating_sub(2)).max(1);
    let max_lines = usize::from(list_height.max(1));
    queue
        .iter()
        .enumerate()
        .map(|(i, msg)| {
            let prefix = format!("[{}] ", i + 1);
            let prefix_w = prefix.chars().count();
            if editing_idx == Some(i) {
                ListItem::new(build_queue_input_line(
                    &format!("[{}] ✎ ", i + 1),
                    edit_input,
                    edit_cursor,
                    list_width.saturating_sub(2),
                    q_active,
                    theme.accent_color,
                ))
            } else if i == sel && !is_adding && editing_idx.is_none() {
                let body_width = content_width.saturating_sub(prefix_w).max(1);
                let mut wrapped = wrap_words_to_width(msg, body_width);
                if wrapped.len() > max_lines {
                    let tail = wrapped.split_off(max_lines - 1).join(" ");
                    wrapped.push(truncate_with_ellipsis(&tail, body_width));
                }
                let indent = " ".repeat(prefix_w);
                let lines: Vec<Line<'static>> = wrapped
                    .into_iter()
                    .enumerate()
                    .map(|(line_idx, part)| {
                        if line_idx == 0 {
                            if q_active {
                                Line::from(format!("{prefix}{part}"))
                            } else {
                                Line::from(vec![
                                    Span::styled(
                                        prefix.clone(),
                                        Style::default().fg(theme.accent_color),
                                    ),
                                    Span::raw(part),
                                ])
                            }
                        } else {
                            Line::from(format!("{indent}{part}"))
                        }
                    })
                    .collect();
                ListItem::new(lines)
            } else {
                let body_width = content_width.saturating_sub(prefix_w);
                let truncated = truncate_with_ellipsis(msg, body_width);
                ListItem::new(Line::from(vec![
                    Span::styled(prefix, Style::default().fg(theme.muted_color)),
                    Span::raw(truncated),
                ]))
            }
        })
        .collect()
}

/// Maximum `ListState` item offset that still fills `viewport_height` from the bottom.
fn max_list_offset(items: &[ListItem], viewport_height: u16) -> usize {
    let avail = viewport_height as usize;
    if items.is_empty() || avail == 0 {
        return 0;
    }
    let mut used = 0usize;
    let mut first_fit = items.len();
    for (i, item) in items.iter().enumerate().rev() {
        let h = item.height();
        if used + h > avail && first_fit < items.len() {
            break;
        }
        used += h;
        first_fit = i;
        if used >= avail {
            break;
        }
    }
    first_fit
}

fn build_queue_input_line(
    prefix: &str,
    input: &str,
    cursor: usize,
    width: u16,
    active: bool,
    accent_color: Color,
) -> Line<'static> {
    let prefix_w = prefix.chars().count();
    let avail_w = (width as usize).saturating_sub(prefix_w + 1);
    let cursor_byte = cursor.min(input.len());
    let before_chars: Vec<char> = input[..cursor_byte].chars().collect();
    let after_chars: Vec<char> = input[cursor_byte..].chars().collect();
    let scroll_chars = if avail_w == 0 {
        before_chars.len()
    } else {
        before_chars.len().saturating_sub(avail_w.saturating_sub(1))
    };
    let vis_before: String = before_chars[scroll_chars..].iter().collect();
    let (cursor_ch, rest_start) = if let Some(&ch) = after_chars.first() {
        (ch.to_string(), 1)
    } else {
        (" ".to_string(), 0)
    };
    let rem_w = avail_w.saturating_sub(before_chars.len() - scroll_chars + 1);
    let vis_after: String = after_chars[rest_start..].iter().take(rem_w).collect();

    Line::from(vec![
        Span::styled(
            prefix.to_string(),
            Style::default()
                .fg(accent_color)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(vis_before),
        Span::styled(
            cursor_ch,
            if active {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            },
        ),
        Span::raw(vis_after),
    ])
}

fn editor_gutter_width(total_lines: usize) -> u16 {
    let digits = total_lines.max(1).to_string().len();
    (digits + 2) as u16
}

fn find_next_match(buf: &str, query: &str, start: usize) -> Option<usize> {
    if query.is_empty() || buf.len() < query.len() {
        return None;
    }
    let b = buf.as_bytes();
    let q = query.as_bytes();
    let max_start = buf.len() - q.len();
    let mut clamped = start.min(buf.len());
    while clamped > 0 && !buf.is_char_boundary(clamped) {
        clamped -= 1;
    }
    for idx in (clamped..=max_start).chain(0..clamped.min(max_start + 1)) {
        if buf.is_char_boundary(idx) && b[idx..idx + q.len()].eq_ignore_ascii_case(q) {
            return Some(idx);
        }
    }
    None
}

fn highlight_editor_line(line: &str, query: &str, tab_size: usize, theme: &Theme) -> Line<'static> {
    let tab_spaces = " ".repeat(tab_size);
    if query.is_empty() || line.len() < query.len() {
        return Line::from(line.replace('\t', &tab_spaces));
    }
    let b = line.as_bytes();
    let q = query.as_bytes();
    let mut spans = Vec::new();
    let mut pos = 0;
    while pos + q.len() <= line.len() {
        if line.is_char_boundary(pos) && b[pos..pos + q.len()].eq_ignore_ascii_case(q) {
            let matched = &line[pos..pos + q.len()];
            spans.push(Span::styled(
                matched.replace('\t', &tab_spaces),
                Style::default()
                    .bg(theme.accent_color)
                    .fg(Color::Black)
                    .add_modifier(Modifier::BOLD),
            ));
            pos += q.len();
        } else {
            let next = next_char_boundary(line, pos);
            if let Some(Span { content, style }) = spans.last_mut()
                && *style == Style::default()
            {
                let ch = &line[pos..next];
                if ch == "\t" {
                    content.to_mut().push_str(&tab_spaces);
                } else {
                    content.to_mut().push_str(ch);
                }
                pos = next;
                continue;
            }
            let ch = &line[pos..next];
            spans.push(Span::raw(if ch == "\t" {
                tab_spaces.clone()
            } else {
                ch.to_string()
            }));
            pos = next;
        }
    }
    if pos < line.len() {
        spans.push(Span::raw(line[pos..].replace('\t', &tab_spaces)));
    }
    Line::from(spans)
}

fn ensure_editor_cursor_visible(
    buf: &str,
    cursor: usize,
    scroll: &mut (u16, u16),
    viewport: Rect,
    tab_size: usize,
) {
    if viewport.width == 0 || viewport.height == 0 {
        return;
    }
    let (row, col) = line_col_from_offset(buf, cursor, tab_size);
    let vh = viewport.height as usize;
    let vw = viewport.width as usize;

    let mut sy = scroll.0 as usize;
    if row < sy {
        sy = row;
    } else if row >= sy + vh {
        sy = row - vh + 1;
    }

    let mut sx = scroll.1 as usize;
    if col < sx {
        sx = col;
    } else if col >= sx + vw {
        sx = col - vw + 1;
    }

    scroll.0 = sy as u16;
    scroll.1 = sx as u16;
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

    let relevant_slice = if after_git.first().and_then(|s| s.to_str()) == Some("worktrees") {
        // Linked worktrees store their state under .git/worktrees/<name>/{index,HEAD,MERGE_HEAD,refs}
        after_git.get(2..)
    } else {
        Some(after_git.as_slice())
    };

    matches!(
        relevant_slice
            .and_then(|s| s.first())
            .and_then(|s| s.to_str()),
        Some("index" | "HEAD" | "MERGE_HEAD" | "refs" | "packed-refs")
    )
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
        if let Ok(event) = res
            && is_relevant_git_event(&event)
        {
            dirty_clone.store(true, Ordering::Relaxed);
        }
    })
    .ok()?;

    watcher
        .watch(Path::new("."), RecursiveMode::Recursive)
        .ok()?;

    // In linked worktrees, `.git` is a file pointing outside `.` (to `<main>/.git/worktrees/<name>`),
    // so commits/stage changes won't emit events under `.`. Watch the worktree gitdir and shared refs too.
    if let Ok(repo) = Repository::open(".") {
        let cwd = std::env::current_dir()
            .ok()
            .and_then(|p| std::fs::canonicalize(p).ok());
        let git_dir =
            std::fs::canonicalize(repo.path()).unwrap_or_else(|_| repo.path().to_path_buf());
        let common_dir = std::fs::canonicalize(repo.commondir())
            .unwrap_or_else(|_| repo.commondir().to_path_buf());
        let inside_cwd = cwd.as_ref().is_some_and(|c| git_dir.starts_with(c));
        if !inside_cwd {
            let _ = watcher.watch(&git_dir, RecursiveMode::Recursive);
        }
        if common_dir != git_dir {
            let refs_dir = common_dir.join("refs");
            if refs_dir.exists() {
                let _ = watcher.watch(&refs_dir, RecursiveMode::Recursive);
            }
            let _ = watcher.watch(&common_dir, RecursiveMode::NonRecursive);
        }
    }

    Some((watcher, dirty))
}

const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";
const SYNC_MAX_BYTES: usize = 256 * 1024;
const SYNC_MAX_DURATION: Duration = Duration::from_millis(50);

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn trailing_prefix_len(data: &[u8], needle: &[u8]) -> usize {
    let max_len = data.len().min(needle.len().saturating_sub(1));
    for len in (1..=max_len).rev() {
        if data[data.len() - len..] == needle[..len] {
            return len;
        }
    }
    0
}

fn trailing_incomplete_escape_len(data: &[u8]) -> usize {
    let start = data.len().saturating_sub(64);
    let tail = &data[start..];
    let Some(rel_esc) = tail.iter().rposition(|&b| b == 0x1b) else {
        return 0;
    };
    let esc_pos = start + rel_esc;
    if esc_pos + 1 == data.len() {
        return 1;
    }
    if data[esc_pos + 1] == b'['
        && data[esc_pos + 2..]
            .iter()
            .all(|&b| matches!(b, 0x20..=0x3f))
    {
        return data.len() - esc_pos;
    }
    0
}

fn sgr_needs_normalization(params: &[u8]) -> bool {
    if params.contains(&b':') {
        return true;
    }
    params
        .split(|&b| b == b';')
        .any(|p| p == b"58" || p == b"59")
}

fn csi_cursor_alias(final_byte: u8) -> Option<u8> {
    match final_byte {
        b'`' => Some(b'G'), // HPA -> CHA
        b'a' => Some(b'C'), // HPR -> CUF
        b'e' => Some(b'B'), // VPR -> CUD
        b'f' => Some(b'H'), // HVP -> CUP
        b'j' => Some(b'D'), // HPB -> CUB
        b'k' => Some(b'A'), // VPB -> CUU
        _ => None,
    }
}

fn needs_vt100_normalization(data: &[u8]) -> bool {
    let mut i = 0;
    while i + 1 < data.len() {
        if data[i] == 0x1b && data[i + 1] == b'[' {
            if i + 2 < data.len() && (data[i + 2] == b's' || data[i + 2] == b'u') {
                return true;
            }
            let mut j = i + 2;
            while j < data.len() && matches!(data[j], b'0'..=b'9' | b';' | b':') {
                j += 1;
            }
            if j < data.len() {
                if data[j] == b'm' && sgr_needs_normalization(&data[i + 2..j]) {
                    return true;
                }
                if csi_cursor_alias(data[j]).is_some() && !data[i + 2..j].contains(&b':') {
                    return true;
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

fn push_rgb_sgr(out: &mut Vec<String>, code: &str, r: &str, g: &str, b: &str) {
    out.push(code.to_string());
    out.push("2".to_string());
    out.push(if r.is_empty() { "0" } else { r }.to_string());
    out.push(if g.is_empty() { "0" } else { g }.to_string());
    out.push(if b.is_empty() { "0" } else { b }.to_string());
}

fn normalize_sgr_params(params: &[u8], out: &mut Vec<u8>) {
    let s = std::str::from_utf8(params).unwrap_or("");
    let parts: Vec<&str> = s.split(';').collect();
    let mut normalized: Vec<String> = Vec::with_capacity(parts.len());
    let mut idx = 0;
    while idx < parts.len() {
        let p = parts[idx];
        if p.contains(':') {
            let sub: Vec<&str> = p.split(':').collect();
            match sub.as_slice() {
                ["38", "2", _, r, g, b] | ["38", "2", r, g, b] => {
                    push_rgb_sgr(&mut normalized, "38", r, g, b);
                }
                ["48", "2", _, r, g, b] | ["48", "2", r, g, b] => {
                    push_rgb_sgr(&mut normalized, "48", r, g, b);
                }
                ["38", "5", n] => {
                    normalized.push("38".to_string());
                    normalized.push("5".to_string());
                    normalized.push(if n.is_empty() { "0" } else { n }.to_string());
                }
                ["48", "5", n] => {
                    normalized.push("48".to_string());
                    normalized.push("5".to_string());
                    normalized.push(if n.is_empty() { "0" } else { n }.to_string());
                }
                ["4", "0"] => normalized.push("24".to_string()),
                ["4", "1" | "2" | "3" | "4" | "5"] => normalized.push("4".to_string()),
                ["58", ..] => {}
                _ => normalized.push(p.to_string()),
            }
            idx += 1;
        } else if p == "58" {
            if idx + 4 < parts.len() && parts[idx + 1] == "2" {
                idx += 5;
            } else if idx + 2 < parts.len() && parts[idx + 1] == "5" {
                idx += 3;
            } else {
                idx += 1;
            }
        } else if p == "59" {
            idx += 1;
        } else {
            normalized.push(p.to_string());
            idx += 1;
        }
    }
    if !normalized.is_empty() {
        out.extend_from_slice(b"\x1b[");
        out.extend_from_slice(normalized.join(";").as_bytes());
        out.push(b'm');
    }
}

fn normalize_vt100_sequences(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    if !needs_vt100_normalization(data) {
        return std::borrow::Cow::Borrowed(data);
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if i + 1 < data.len() && data[i] == 0x1b && data[i + 1] == b'[' {
            if i + 2 < data.len() && data[i + 2] == b's' {
                out.extend_from_slice(b"\x1b7");
                i += 3;
                continue;
            }
            if i + 2 < data.len() && data[i + 2] == b'u' {
                out.extend_from_slice(b"\x1b8");
                i += 3;
                continue;
            }
            let mut j = i + 2;
            while j < data.len() && matches!(data[j], b'0'..=b'9' | b';' | b':') {
                j += 1;
            }
            if j < data.len() && data[j] == b'm' && sgr_needs_normalization(&data[i + 2..j]) {
                normalize_sgr_params(&data[i + 2..j], &mut out);
                i = j + 1;
                continue;
            }
            if j < data.len()
                && !data[i + 2..j].contains(&b':')
                && let Some(mapped) = csi_cursor_alias(data[j])
            {
                out.extend_from_slice(&data[i..j]);
                out.push(mapped);
                i = j + 1;
                continue;
            }
        }
        out.push(data[i]);
        i += 1;
    }
    std::borrow::Cow::Owned(out)
}

#[derive(Default)]
struct Vt100StreamState {
    insert_mode: bool,
}

/// Process PTY output through `normalize_vt100_sequences` and emulate ANSI
/// sequences that `vt100` 0.16 ignores (`CBT`/`CHT` tab stops and `IRM` insert mode).
#[cfg(test)]
fn process_vt100_bytes(parser: &mut Parser, data: &[u8]) {
    let mut state = Vt100StreamState::default();
    process_vt100_bytes_with_state(parser, &mut state, data);
}

fn process_vt100_bytes_with_state(parser: &mut Parser, state: &mut Vt100StreamState, data: &[u8]) {
    let normalized = normalize_vt100_sequences(data);
    let bytes = normalized.as_ref();
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    let mut j = i + 2;
                    while j < bytes.len() && matches!(bytes[j], 0x30..=0x3f) {
                        j += 1;
                    }
                    let params_end = j;
                    while j < bytes.len() && matches!(bytes[j], 0x20..=0x2f) {
                        j += 1;
                    }
                    if j < bytes.len() && matches!(bytes[j], 0x40..=0x7e) {
                        let params = &bytes[i + 2..params_end];
                        let has_intermediates = params_end != j;
                        let final_byte = bytes[j];
                        if !has_intermediates
                            && matches!(final_byte, b'Z' | b'I')
                            && params.iter().all(|b| b.is_ascii_digit())
                        {
                            if i > last {
                                parser.process(&bytes[last..i]);
                            }
                            let param = std::str::from_utf8(params)
                                .ok()
                                .and_then(|s| {
                                    if s.is_empty() {
                                        Some(1usize)
                                    } else {
                                        s.parse::<usize>().ok()
                                    }
                                })
                                .unwrap_or(1)
                                .max(1);
                            let (_, col) = parser.screen().cursor_position();
                            let col = col as usize;
                            let (_, cols) = parser.screen().size();
                            let target_col = if final_byte == b'Z' {
                                if col == 0 {
                                    0
                                } else {
                                    ((col - 1) / 8).saturating_sub(param - 1).saturating_mul(8)
                                }
                            } else {
                                (col / 8)
                                    .saturating_add(param)
                                    .saturating_mul(8)
                                    .min((cols as usize).saturating_sub(1))
                            };
                            let cha = format!("\x1b[{}G", target_col + 1);
                            parser.process(cha.as_bytes());
                            last = j + 1;
                            i = last;
                            continue;
                        }
                        if !has_intermediates
                            && matches!(final_byte, b'h' | b'l')
                            && params.iter().all(|b| b.is_ascii_digit() || *b == b';')
                            && params.split(|&b| b == b';').any(|p| p == b"4")
                        {
                            if i > last {
                                parser.process(&bytes[last..i]);
                            }
                            state.insert_mode = final_byte == b'h';
                            if params == b"4" {
                                last = j + 1;
                                i = last;
                                continue;
                            }
                            parser.process(&bytes[i..=j]);
                            last = j + 1;
                            i = last;
                            continue;
                        }
                        i = j + 1;
                        continue;
                    }
                    i += 2;
                    continue;
                }
                b']' | b'P' | b'^' | b'_' | b'X' => {
                    let mut j = i + 2;
                    while j < bytes.len() {
                        if bytes[j] == 0x07 || bytes[j] == 0x9c {
                            j += 1;
                            break;
                        }
                        if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                            j += 2;
                            break;
                        }
                        j += 1;
                    }
                    i = j;
                    continue;
                }
                _ => {
                    let mut j = i + 1;
                    while j < bytes.len() && matches!(bytes[j], 0x20..=0x2f) {
                        j += 1;
                    }
                    if j < bytes.len() {
                        if j == i + 1 && bytes[j] == b'c' {
                            if i > last {
                                parser.process(&bytes[last..i]);
                            }
                            state.insert_mode = false;
                            parser.process(&bytes[i..=j]);
                            last = j + 1;
                            i = last;
                            continue;
                        }
                        i = j + 1;
                        continue;
                    }
                    i += 1;
                    continue;
                }
            }
        }
        if state.insert_mode && bytes[i] >= 0x20 && bytes[i] != 0x7f {
            if i > last {
                parser.process(&bytes[last..i]);
            }
            let (char_len, width) = if bytes[i] < 0x80 {
                (1, 1)
            } else if let Ok(s) = std::str::from_utf8(&bytes[i..]) {
                let ch = s.chars().next().unwrap();
                let len = ch.len_utf8();
                let w = ratatui::text::Span::raw(&s[..len]).width();
                (len, w)
            } else {
                // Decode up to 4 bytes in case valid UTF-8 starts with a multi-byte char
                // followed by non-UTF-8 later in the slice.
                let max_len = (bytes.len() - i).min(4);
                let mut found = (1, 1);
                for len in 2..=max_len {
                    if let Ok(s) = std::str::from_utf8(&bytes[i..i + len])
                        && let Some(ch) = s.chars().next()
                        && ch.len_utf8() == len
                    {
                        found = (len, ratatui::text::Span::raw(s).width());
                        break;
                    }
                }
                found
            };
            if width == 1 {
                parser.process(b"\x1b[@");
            } else if width > 1 {
                let ich = format!("\x1b[{width}@");
                parser.process(ich.as_bytes());
            }
            parser.process(&bytes[i..i + char_len]);
            last = i + char_len;
            i = last;
            continue;
        }
        i += 1;
    }
    if last < bytes.len() {
        parser.process(&bytes[last..]);
    }
}

/// Buffers PTY output between synchronized-update markers (`CSI ? 2026 h` / `l`)
/// so `vt100` processes complete TUI redraws atomically without mid-frame tearing.
struct SyncOutputBuffer {
    buf: Vec<u8>,
    in_sync: bool,
    sync_started: Instant,
}

impl SyncOutputBuffer {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            in_sync: false,
            sync_started: Instant::now(),
        }
    }

    fn push(&mut self, data: &[u8], mut emit: impl FnMut(&[u8])) {
        self.buf.extend_from_slice(data);
        loop {
            if !self.in_sync {
                if let Some(pos) = find_subslice(&self.buf, SYNC_BEGIN) {
                    if pos > 0 {
                        emit(&self.buf[..pos]);
                    }
                    self.buf.drain(..pos + SYNC_BEGIN.len());
                    self.in_sync = true;
                    self.sync_started = Instant::now();
                } else {
                    let keep = trailing_prefix_len(&self.buf, SYNC_BEGIN)
                        .max(trailing_incomplete_escape_len(&self.buf));
                    let emit_len = self.buf.len() - keep;
                    if emit_len > 0 {
                        emit(&self.buf[..emit_len]);
                        self.buf.drain(..emit_len);
                    }
                    break;
                }
            } else if let Some(pos) = find_subslice(&self.buf, SYNC_END) {
                if pos > 0 {
                    emit(&self.buf[..pos]);
                }
                self.buf.drain(..pos + SYNC_END.len());
                self.in_sync = false;
            } else {
                if self.buf.len() >= SYNC_MAX_BYTES
                    || self.sync_started.elapsed() >= SYNC_MAX_DURATION
                {
                    if !self.buf.is_empty() {
                        emit(&self.buf);
                        self.buf.clear();
                    }
                    self.in_sync = false;
                }
                break;
            }
        }
    }
}

/// Detects standalone BEL (`0x07`) bytes across chunked PTY reads while ignoring
/// `0x07` used as the string terminator for OSC/DCS/SOS/PM/APC sequences.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum BelDetectorState {
    #[default]
    Normal,
    Esc,
    InString,
    InStringEsc,
}

#[derive(Default)]
struct StandaloneBelDetector {
    state: BelDetectorState,
}

impl StandaloneBelDetector {
    fn feed_byte(&mut self, b: u8) -> bool {
        match (self.state, b) {
            (BelDetectorState::Normal, 0x1b) => {
                self.state = BelDetectorState::Esc;
                false
            }
            (BelDetectorState::Normal, 0x07) => true,
            (BelDetectorState::Normal, _) => false,
            (BelDetectorState::Esc, b']' | b'P' | b'^' | b'_' | b'X') => {
                self.state = BelDetectorState::InString;
                false
            }
            (BelDetectorState::Esc, 0x1b) => false,
            (BelDetectorState::Esc, 0x07) => {
                self.state = BelDetectorState::Normal;
                true
            }
            (BelDetectorState::Esc, _) => {
                self.state = BelDetectorState::Normal;
                false
            }
            (BelDetectorState::InString, 0x07 | 0x18 | 0x1a) => {
                self.state = BelDetectorState::Normal;
                false
            }
            (BelDetectorState::InString, 0x1b) => {
                self.state = BelDetectorState::InStringEsc;
                false
            }
            (BelDetectorState::InString, _) => false,
            (BelDetectorState::InStringEsc, b'\\' | 0x07 | 0x18 | 0x1a) => {
                self.state = BelDetectorState::Normal;
                false
            }
            (BelDetectorState::InStringEsc, 0x1b) => false,
            (BelDetectorState::InStringEsc, _) => {
                self.state = BelDetectorState::InString;
                false
            }
        }
    }

    #[cfg(test)]
    fn feed(&mut self, bytes: &[u8]) -> bool {
        let mut seen = false;
        for &b in bytes {
            if self.feed_byte(b) {
                seen = true;
            }
        }
        seen
    }
}

struct PtySession {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    parser: Arc<Mutex<Parser>>,
    reader_done: Arc<AtomicBool>,
    output_seq: Arc<AtomicU64>,
    bel_seen: Arc<AtomicBool>,
    size: (u16, u16),
}

fn process_cwd(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("lsof")
            .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            if let Some(path_str) = line.strip_prefix('n') {
                let path = PathBuf::from(path_str);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        fs::read_link(format!("/proc/{pid}/cwd"))
            .ok()
            .filter(|p| p.is_dir())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

fn outer_supports_truecolor() -> bool {
    static SUPPORTS_TRUECOLOR: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTS_TRUECOLOR.get_or_init(|| {
        if let Ok(ct) = std::env::var("COLORTERM") {
            let ct = ct.trim().to_ascii_lowercase();
            if ct == "truecolor" || ct == "24bit" {
                return true;
            }
        }
        if let Ok(term) = std::env::var("TERM")
            && (term.contains("direct") || term.contains("truecolor"))
        {
            return true;
        }
        if let Ok(tp) = std::env::var("TERM_PROGRAM") {
            if tp == "Apple_Terminal" {
                return false;
            }
            if matches!(
                tp.as_str(),
                "iTerm.app"
                    | "WezTerm"
                    | "ghostty"
                    | "Alacritty"
                    | "vscode"
                    | "Hyper"
                    | "Tabby"
                    | "WarpTerminal"
            ) {
                return true;
            }
        }
        std::env::var_os("KITTY_WINDOW_ID").is_some()
            || std::env::var_os("WT_SESSION").is_some()
            || std::env::var_os("KONSOLE_VERSION").is_some()
    })
}

fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
    const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest_cube_axis = |v: u8| -> u8 {
        let mut best_i = 0u8;
        let mut best_d = u16::MAX;
        for (i, &c) in CUBE.iter().enumerate() {
            let d = v.abs_diff(c) as u16;
            if d < best_d {
                best_d = d;
                best_i = i as u8;
            }
        }
        best_i
    };
    let ri = nearest_cube_axis(r);
    let gi = nearest_cube_axis(g);
    let bi = nearest_cube_axis(b);
    let cube_idx = 16 + 36 * ri + 6 * gi + bi;
    let sq = |a: u8, b: u8| -> u32 {
        let d = a.abs_diff(b) as u32;
        d * d
    };
    let cube_dist = sq(r, CUBE[ri as usize]) + sq(g, CUBE[gi as usize]) + sq(b, CUBE[bi as usize]);

    let avg = ((r as u16 + g as u16 + b as u16) / 3) as u8;
    let gray_step = avg.saturating_sub(8).saturating_add(5) / 10;
    let gray_step = gray_step.min(23);
    let gv = 8 + 10 * gray_step;
    let gray_idx = 232 + gray_step;
    let gray_dist = sq(r, gv) + sq(g, gv) + sq(b, gv);

    if gray_dist < cube_dist {
        gray_idx
    } else {
        cube_idx
    }
}

fn quantize_color_to_256(c: Color) -> Color {
    match c {
        Color::Rgb(r, g, b) => Color::Indexed(rgb_to_xterm256(r, g, b)),
        other => other,
    }
}

fn quantize_buffer_rgb_to_256(buf: &mut ratatui::buffer::Buffer) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            cell.fg = quantize_color_to_256(cell.fg);
            cell.bg = quantize_color_to_256(cell.bg);
        }
    }
}

impl PtySession {
    fn spawn(command: Option<&str>, size: (u16, u16)) -> Result<Self, Box<dyn std::error::Error>> {
        Self::spawn_in_dir(command, size, None)
    }

    fn spawn_in_dir(
        command: Option<&str>,
        size: (u16, u16),
        cwd: Option<&Path>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let shell_cmd = default_shell();
        let mut cmd = if let Some(command_str) = command {
            #[cfg(windows)]
            {
                let mut c = CommandBuilder::new("cmd.exe");
                c.args(["/D", "/C", command_str]);
                c
            }
            #[cfg(not(windows))]
            {
                let mut c = CommandBuilder::new(&shell_cmd);
                c.args(["-lc", command_str]);
                c
            }
        } else {
            CommandBuilder::new(&shell_cmd)
        };
        let target_cwd = match cwd {
            Some(dir) if dir.is_dir() => dir.to_path_buf(),
            _ => std::env::current_dir()?,
        };
        cmd.cwd(target_cwd);
        Self::spawn_builder(cmd, size)
    }

    fn current_cwd(&self) -> Option<PathBuf> {
        self.child.process_id().and_then(process_cwd)
    }

    fn spawn_ssh(host: &str, size: (u16, u16)) -> Result<Self, Box<dyn std::error::Error>> {
        let mut cmd = CommandBuilder::new("ssh");
        cmd.arg(host);
        cmd.cwd(std::env::current_dir()?);
        Self::spawn_builder(cmd, size)
    }

    fn spawn_builder(
        mut cmd: CommandBuilder,
        size: (u16, u16),
    ) -> Result<Self, Box<dyn std::error::Error>> {
        // Emulate a standard xterm-256color environment so child TUI agents do not
        // enable outer-terminal protocols (Kitty keyboard, proprietary queries, etc.)
        // that vt100::Parser does not support.
        cmd.env("TERM", "xterm-256color");
        if outer_supports_truecolor() {
            cmd.env("COLORTERM", "truecolor");
        } else {
            cmd.env_remove("COLORTERM");
        }
        for var in [
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
            "KITTY_WINDOW_ID",
            "KITTY_PID",
            "KITTY_PUBLIC_KEY",
            "WEZTERM_PANE",
            "WEZTERM_EXECUTABLE",
            "GHOSTTY_RESOURCES_DIR",
            "GHOSTTY_BIN_DIR",
            "ITERM_SESSION_ID",
            "ITERM_PROFILE",
            "KONSOLE_VERSION",
            "ALACRITTY_SOCKET",
            "ALACRITTY_LOG",
            "WT_SESSION",
        ] {
            cmd.env_remove(var);
        }

        let pty_system = native_pty_system();
        let rows = size.0.max(1);
        let cols = size.1.max(1);
        let portable_pty::PtyPair { master, slave } = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let child = slave.spawn_command(cmd)?;
        drop(slave);

        let mut reader = master.try_clone_reader()?;
        let writer = Arc::new(Mutex::new(master.take_writer()?));
        let writer_clone = Arc::clone(&writer);
        const PTY_SCROLLBACK_LEN: usize = 10_000;
        let parser = Arc::new(Mutex::new(Parser::new(rows, cols, PTY_SCROLLBACK_LEN)));
        let parser_clone = Arc::clone(&parser);
        let reader_done = Arc::new(AtomicBool::new(false));
        let reader_done_clone = Arc::clone(&reader_done);
        let output_seq = Arc::new(AtomicU64::new(0));
        let output_seq_clone = Arc::clone(&output_seq);
        let bel_seen = Arc::new(AtomicBool::new(false));
        let bel_seen_clone = Arc::clone(&bel_seen);

        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut dsr_state: u8 = 0;
            let mut bel_detector = StandaloneBelDetector::default();
            let mut sync_buf = SyncOutputBuffer::new();
            let mut vt_state = Vt100StreamState::default();
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut dsr_requests = 0usize;
                for &b in &buf[..n] {
                    if bel_detector.feed_byte(b) {
                        bel_seen_clone.store(true, Ordering::Release);
                    }
                    dsr_state = match (dsr_state, b) {
                        (_, 0x1b) => 1,
                        (1, b'[') => 2,
                        (2, b'6') => 3,
                        (3, b'n') => {
                            dsr_requests += 1;
                            0
                        }
                        _ => 0,
                    };
                }
                let mut emitted = false;
                sync_buf.push(&buf[..n], |chunk| {
                    if !chunk.is_empty() {
                        process_vt100_bytes_with_state(
                            &mut parser_clone.lock().unwrap(),
                            &mut vt_state,
                            chunk,
                        );
                        emitted = true;
                    }
                });
                if emitted {
                    output_seq_clone.fetch_add(1, Ordering::Release);
                }
                if dsr_requests > 0 {
                    let (row, col) = parser_clone.lock().unwrap().screen().cursor_position();
                    if let Ok(mut w) = writer_clone.lock() {
                        for _ in 0..dsr_requests {
                            let _ = write!(w, "\x1b[{};{}R", row + 1, col + 1);
                        }
                        let _ = w.flush();
                    }
                }
            }
            reader_done_clone.store(true, Ordering::Release);
        });

        Ok(Self {
            master,
            writer,
            child,
            parser,
            reader_done,
            output_seq,
            bel_seen,
            size: (rows, cols),
        })
    }

    fn output_seq(&self) -> u64 {
        self.output_seq.load(Ordering::Acquire)
    }

    fn take_bel_seen(&self) -> bool {
        self.bel_seen.swap(false, Ordering::AcqRel)
    }

    fn try_wait_exit(&mut self) -> Option<portable_pty::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    fn has_exited(&mut self) -> bool {
        self.try_wait_exit().is_some()
    }

    /// Wait briefly for the PTY reader thread to flush trailing error output, then return non-empty lines.
    fn collect_output_summary(&self) -> String {
        let start = Instant::now();
        while !self.reader_done.load(Ordering::Acquire)
            && start.elapsed() < Duration::from_millis(50)
        {
            thread::sleep(Duration::from_millis(5));
        }
        let screen = self.parser.lock().unwrap();
        let contents = screen.screen().contents();
        let lines: Vec<&str> = contents
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect();
        let keep = lines.len().saturating_sub(6);
        lines[keep..].join("\n")
    }

    fn send_cd(&self, path: &Path) {
        #[cfg(windows)]
        let cmd = format!(
            "cd /d \"{}\"\r",
            path.to_string_lossy().replace('"', "\"\"")
        );
        #[cfg(not(windows))]
        let cmd = format!(" cd {}\r", shell_quote_path(path));
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(cmd.as_bytes());
            let _ = w.flush();
        }
    }

    fn resize_if_needed(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if (rows, cols) != self.size {
            self.size = (rows, cols);
            let _ = self.master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
            self.parser
                .lock()
                .unwrap()
                .screen_mut()
                .set_size(rows, cols);
        }
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
    }

    fn write_key(&mut self, key: &crossterm::event::KeyEvent) {
        let app_cursor = {
            let mut parser = self.parser.lock().unwrap();
            parser.screen_mut().set_scrollback(0);
            parser.screen().application_cursor()
        };
        if let Ok(mut w) = self.writer.lock() {
            write_key_to_writer_with_mode(&mut **w, key, app_cursor);
            let _ = w.flush();
        }
    }

    fn write_paste(&mut self, text: &str) {
        self.parser.lock().unwrap().screen_mut().set_scrollback(0);
        if let Ok(mut w) = self.writer.lock() {
            let _ = write!(w, "\x1b[200~{text}\x1b[201~");
            let _ = w.flush();
        }
    }

    fn write_command(&mut self, command: &str) {
        self.parser.lock().unwrap().screen_mut().set_scrollback(0);
        if let Ok(mut w) = self.writer.lock() {
            let _ = write!(w, "{command}\r");
            let _ = w.flush();
        }
    }

    /// Scroll the PTY viewport like a terminal: forward mouse-wheel events when
    /// the child enabled mouse reporting, send arrow keys in alternate-screen
    /// pagers, or adjust the vt100 scrollback buffer in normal screen mode.
    fn scroll_mouse(&mut self, up: bool, lines: usize, area: Rect, col: u16, row: u16) {
        scroll_pty_mouse(&self.parser, &self.writer, up, lines, area, col, row);
    }
}

fn scroll_pty_mouse(
    parser: &Arc<Mutex<Parser>>,
    writer: &Arc<Mutex<Box<dyn Write + Send>>>,
    up: bool,
    lines: usize,
    area: Rect,
    col: u16,
    row: u16,
) {
    enum Action {
        None,
        ForwardSgr { btn: u8, cx: u16, cy: u16 },
        ForwardLegacy { btn: u8, cx: u16, cy: u16 },
        SendArrows { seq: &'static str, count: usize },
    }

    let action = {
        let mut parser = parser.lock().unwrap();
        let screen = parser.screen();
        let mode = screen.mouse_protocol_mode();
        if mode != vt100::MouseProtocolMode::None {
            let cx = col.saturating_sub(area.x) + 1;
            let cy = row.saturating_sub(area.y) + 1;
            let btn = if up { 64 } else { 65 };
            if screen.mouse_protocol_encoding() == vt100::MouseProtocolEncoding::Sgr {
                Action::ForwardSgr { btn, cx, cy }
            } else {
                Action::ForwardLegacy { btn, cx, cy }
            }
        } else if screen.alternate_screen() {
            let seq = match (up, screen.application_cursor()) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            Action::SendArrows { seq, count: lines }
        } else {
            let cur = screen.scrollback();
            let next = if up {
                cur.saturating_add(lines)
            } else {
                cur.saturating_sub(lines)
            };
            parser.screen_mut().set_scrollback(next);
            Action::None
        }
    };

    match action {
        Action::None => {}
        Action::ForwardSgr { btn, cx, cy } => {
            if let Ok(mut w) = writer.lock() {
                let _ = write!(w, "\x1b[<{btn};{cx};{cy}M");
                let _ = w.flush();
            }
        }
        Action::ForwardLegacy { btn, cx, cy } => {
            if cx <= 223
                && cy <= 223
                && let Ok(mut w) = writer.lock()
            {
                let _ =
                    w.write_all(&[0x1b, b'[', b'M', btn + 32, (cx as u8) + 32, (cy as u8) + 32]);
                let _ = w.flush();
            }
        }
        Action::SendArrows { seq, count } => {
            if let Ok(mut w) = writer.lock() {
                for _ in 0..count {
                    let _ = w.write_all(seq.as_bytes());
                }
                let _ = w.flush();
            }
        }
    }
}

fn xterm_modifier(mods: KeyModifiers) -> u8 {
    let mut m = 1u8;
    if mods.contains(KeyModifiers::SHIFT) {
        m += 1;
    }
    if mods.contains(KeyModifiers::ALT) {
        m += 2;
    }
    if mods.contains(KeyModifiers::CONTROL) {
        m += 4;
    }
    m
}

fn write_csi_letter(writer: &mut dyn Write, m: u8, final_byte: char) {
    if m > 1 {
        let _ = write!(writer, "\x1b[1;{m}{final_byte}");
    } else {
        let _ = write!(writer, "\x1b[{final_byte}");
    }
}

fn write_csi_tilde(writer: &mut dyn Write, code: u8, m: u8) {
    if m > 1 {
        let _ = write!(writer, "\x1b[{code};{m}~");
    } else {
        let _ = write!(writer, "\x1b[{code}~");
    }
}

fn write_csi_or_ss3(writer: &mut dyn Write, m: u8, final_byte: char, application_cursor: bool) {
    if application_cursor && m == 1 {
        let _ = write!(writer, "\x1bO{final_byte}");
    } else {
        write_csi_letter(writer, m, final_byte);
    }
}

#[cfg(test)]
fn write_key_to_writer(writer: &mut dyn Write, key: &crossterm::event::KeyEvent) {
    write_key_to_writer_with_mode(writer, key, false);
}

fn write_key_to_writer_with_mode(
    writer: &mut dyn Write,
    key: &crossterm::event::KeyEvent,
    application_cursor: bool,
) {
    let m = xterm_modifier(key.modifiers);
    match key.code {
        KeyCode::Char(c) => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                let ctrl = match c {
                    ' ' | '@' => Some(0x00u8),
                    'a'..='z' => Some(c as u8 - b'a' + 1),
                    'A'..='Z' => Some(c as u8 - b'A' + 1),
                    '[' => Some(0x1bu8),
                    '\\' => Some(0x1cu8),
                    ']' => Some(0x1du8),
                    '^' | '6' => Some(0x1eu8),
                    '_' | '/' => Some(0x1fu8),
                    _ => None,
                };
                if let Some(byte) = ctrl {
                    if key.modifiers.contains(KeyModifiers::ALT) {
                        let _ = writer.write_all(&[0x1b, byte]);
                    } else {
                        let _ = writer.write_all(&[byte]);
                    }
                    return;
                }
            }
            if key.modifiers.contains(KeyModifiers::ALT) {
                let _ = write!(writer, "\x1b{c}");
            } else {
                let _ = write!(writer, "{c}");
            }
        }
        KeyCode::Enter => {
            if key.modifiers.contains(KeyModifiers::ALT) {
                let _ = write!(writer, "\x1b\r");
            } else {
                let _ = write!(writer, "\r");
            }
        }
        KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => {
            let _ = write!(writer, "\x1b[Z");
        }
        KeyCode::Tab => {
            if key.modifiers.contains(KeyModifiers::ALT) {
                let _ = write!(writer, "\x1b\t");
            } else {
                let _ = write!(writer, "\t");
            }
        }
        KeyCode::BackTab => {
            let _ = write!(writer, "\x1b[Z");
        }
        KeyCode::Backspace => {
            if key.modifiers.contains(KeyModifiers::ALT) {
                let _ = write!(writer, "\x1b\x7f");
            } else if key.modifiers.contains(KeyModifiers::CONTROL) {
                let _ = write!(writer, "\x08");
            } else {
                let _ = write!(writer, "\x7f");
            }
        }
        KeyCode::Up => write_csi_or_ss3(writer, m, 'A', application_cursor),
        KeyCode::Down => write_csi_or_ss3(writer, m, 'B', application_cursor),
        KeyCode::Right => write_csi_or_ss3(writer, m, 'C', application_cursor),
        KeyCode::Left => write_csi_or_ss3(writer, m, 'D', application_cursor),
        KeyCode::Home => write_csi_or_ss3(writer, m, 'H', application_cursor),
        KeyCode::End => write_csi_or_ss3(writer, m, 'F', application_cursor),
        KeyCode::Insert => write_csi_tilde(writer, 2, m),
        KeyCode::Delete => write_csi_tilde(writer, 3, m),
        KeyCode::PageUp => write_csi_tilde(writer, 5, m),
        KeyCode::PageDown => write_csi_tilde(writer, 6, m),
        KeyCode::F(n) => match n {
            1..=4 => {
                let ch = (b'P' + (n - 1)) as char;
                if m > 1 {
                    let _ = write!(writer, "\x1b[1;{m}{ch}");
                } else {
                    let _ = write!(writer, "\x1bO{ch}");
                }
            }
            5..=12 => {
                const F_CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
                write_csi_tilde(writer, F_CODES[(n - 5) as usize], m);
            }
            _ => {}
        },
        KeyCode::Esc => {
            let _ = write!(writer, "\x1b");
        }
        _ => {}
    }
}

fn cycle_index(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let current = current.min(len - 1);
    if forward {
        (current + 1) % len
    } else if current == 0 {
        len - 1
    } else {
        current - 1
    }
}

fn wrapped_line_count(text: &str, width: u16) -> u16 {
    let w = width.max(1) as usize;
    text.lines()
        .map(|line| {
            let len = line.chars().count();
            if len == 0 { 1 } else { len.div_ceil(w) as u16 }
        })
        .sum::<u16>()
        .max(1)
}

fn resolve_terminal_default_dir(spec: &str, base_dir: Option<&Path>) -> PathBuf {
    let trimmed = spec.trim();
    if trimmed == "~" {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/").or({
        #[cfg(windows)]
        {
            trimmed.strip_prefix("~\\")
        }
        #[cfg(not(windows))]
        {
            None
        }
    }) && let Some(home) =
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        return path;
    }
    if let Some(base) = base_dir {
        return base.join(path);
    }
    path
}

fn apply_global_terminal_default_dir() -> Option<String> {
    let global_path = global_settings_file_path()?;
    if !global_path.exists() {
        return None;
    }
    let (settings, _) = Settings::load_from_file(&global_path).ok()?;
    let raw = settings.terminal_default_dir?;
    let dir = resolve_terminal_default_dir(&raw, None);
    if !dir.is_dir() {
        return Some(format!(
            "Warning: terminal_default_dir not found: {}",
            dir.display()
        ));
    }
    if let Err(err) = std::env::set_current_dir(&dir) {
        return Some(format!(
            "Warning: failed to open terminal_default_dir {}: {err}",
            dir.display()
        ));
    }
    None
}

fn apply_startup_dir(arg_dir: Option<PathBuf>) -> bool {
    let env_dir = std::env::var_os("MICRO_IDE_CWD").map(PathBuf::from);
    // FIXME: Audit that the environment access only happens in single-threaded code.
    unsafe { std::env::remove_var("MICRO_IDE_CWD") };
    for candidate in [arg_dir, env_dir].into_iter().flatten() {
        if candidate.is_dir() && std::env::set_current_dir(&candidate).is_ok() {
            return true;
        }
    }
    false
}

#[derive(Debug, PartialEq, Eq)]
enum CliCommand {
    Run,
    PrintHelp,
    PrintVersion,
}

#[derive(Debug, PartialEq, Eq)]
struct CliArgs {
    command: CliCommand,
    startup_dir: Option<PathBuf>,
}

fn version_output() -> &'static str {
    concat!("micro-ide ", env!("CARGO_PKG_VERSION"))
}

fn help_output() -> String {
    format!(
        "{version}\nLightweight terminal IDE for Git workflows and AI coding agents\n\nUSAGE:\n  micro-ide [OPTIONS] [PATH]\n\nARGS:\n  [PATH]          Directory to open on startup (defaults to terminal_default_dir or current directory)\n\nOPTIONS:\n  -h, --help      Print this help message and exit\n  -V, --version   Print version information and exit",
        version = version_output()
    )
}

fn parse_cli_args<I, S>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut command = CliCommand::Run;
    let mut startup_dir: Option<PathBuf> = None;
    let mut positional_only = false;

    for raw in args {
        let os = raw.as_ref();
        if !positional_only {
            if os == "--" {
                positional_only = true;
                continue;
            }
            if os == "-h" || os == "--help" {
                command = CliCommand::PrintHelp;
                continue;
            }
            if os == "-V" || os == "--version" {
                command = CliCommand::PrintVersion;
                continue;
            }
            if let Some(s) = os.to_str()
                && s.starts_with('-')
                && s != "-"
            {
                return Err(format!("Unknown option: {s}"));
            }
        }

        if startup_dir.is_some() {
            return Err(format!("Unexpected argument: {}", os.to_string_lossy()));
        }
        startup_dir = Some(PathBuf::from(os));
    }

    Ok(CliArgs {
        command,
        startup_dir,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = match parse_cli_args(std::env::args_os().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("{err}\nTry 'micro-ide --help' for more information.");
            std::process::exit(2);
        }
    };

    match cli.command {
        CliCommand::PrintHelp => {
            println!("{}", help_output());
            return Ok(());
        }
        CliCommand::PrintVersion => {
            println!("{}", version_output());
            return Ok(());
        }
        CliCommand::Run => {}
    }

    let startup_warning = if apply_startup_dir(cli.startup_dir) {
        None
    } else {
        apply_global_terminal_default_dir()
    };
    let mut app = App::new();
    if let Some(warn) = startup_warning
        && app.status_msg == "Ready"
    {
        app.status_msg = warn;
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
    let mut push_force_checkbox_hit = Rect::default();
    let mut tag_push_checkbox_hit = Rect::default();
    let mut tag_name_field_hit = Rect::default();
    let mut tag_message_field_hit = Rect::default();
    let mut agent_quick_hits: Vec<(Rect, Option<usize>)> = Vec::new();
    let mut agent_queue_area = Rect::default();
    let mut agent_queue_list_area = Rect::default();
    let mut agent_queue_item_heights: Vec<u16> = Vec::new();
    let mut editor_inner_area = Rect::default();
    let mut last_selected_text: Option<String> = None;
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
                app.agent_error = None;
                app.clear_agent_done_notify();
                app.clear_agent_turn_pending();
                app.status_msg = "Agent command stopped".into();
            }
        }
        if let Some((idx, resume_override)) = app.agent_pending_launch.take() {
            needs_redraw = true;
            if let Some(launcher) = app.settings.agent_launchers.get(idx).cloned() {
                if let Some(mut old) = agent_pty.take() {
                    old.kill();
                }
                let launch_cwd = main_pty
                    .current_cwd()
                    .or_else(|| std::env::current_dir().ok());
                if let Some(ref cwd) = launch_cwd {
                    app.local_term_cwd = Some(cwd.clone());
                }
                let resume_last = resume_override.unwrap_or(launcher.auto_resume);
                let launch_cmd = resolve_agent_launch_command(&launcher.command, resume_last);
                match PtySession::spawn_in_dir(
                    Some(&launch_cmd),
                    agent_last_size,
                    launch_cwd.as_deref(),
                ) {
                    Ok(pty) => {
                        agent_pty = Some(pty);
                        app.agent_active_launcher = Some(idx);
                        app.agent_launch_cwd = launch_cwd;
                        app.agent_error = None;
                        app.clear_agent_done_notify();
                        app.clear_agent_turn_pending();
                        app.status_msg = format!("Launched {} ({})", launcher.name, launch_cmd);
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
        if let Some(target_dir) = app.pending_terminal_cd.take() {
            if app.focus == Focus::RemoteTerm
                && app.remote_term_state == RemoteTermState::Local
                && let Some(ref mut pty) = remote_pty
            {
                pty.send_cd(&target_dir);
                app.status_msg = format!("Changed auxiliary terminal to {}", target_dir.display());
            } else {
                main_pty.send_cd(&target_dir);
                app.local_term_cwd = Some(target_dir.clone());
                pending_worktree_sync = Some(target_dir.clone());
                app.status_msg = format!("Changed terminal to {}", target_dir.display());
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
            terminal.draw(|f| {
            let base_style = Style::default()
                .bg(app.settings.theme.bg_color)
                .fg(app.settings.theme.fg_color);
            if app.settings.theme.bg_color != Color::Reset
                || app.settings.theme.fg_color != Color::Reset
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
                let w = app.settings.agent_panel_width_percent;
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
                .border_style(Style::default().fg(app.settings.theme.divider_color))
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
                        Style::default().fg(app.settings.theme.accent_color),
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
                    Style::default().fg(app.settings.theme.muted_color),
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
            f.render_stateful_widget(files_widget, files_body, &mut app.files_list_state);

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
                            Style::default().fg(app.settings.theme.accent_color),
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
                        Style::default().fg(app.settings.theme.status_color),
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
            f.render_stateful_widget(history_widget, history_body, &mut app.history_list_state);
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
            let mut diff_widget = Paragraph::new(app.diff_lines.clone()).scroll((
                app.diff_scroll,
                if app.diff_wrap { 0 } else { app.diff_h_scroll },
            ));
            if app.diff_wrap {
                diff_widget = diff_widget.wrap(Wrap { trim: false });
            }
            f.render_widget(diff_widget, diff_body);

            // 2. Integrated terminals (Local + Remote split 50/50, or maximized with bottom tab)
            let term_block = Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(app.settings.theme.divider_color))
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
                    Some(("↗ External", app.settings.theme.accent_color)),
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
                    app.settings.theme.muted_color,
                );
            } else {
                term_body_area = Rect::default();
            }

            remote_body_area = Rect::default();
            if let Some(remote_rect) = opt_remote_rect {
                let remote_inner = if app.terminal_maximized == TerminalMaximized::None {
                    let r_block = Block::default()
                        .borders(Borders::LEFT)
                        .border_style(Style::default().fg(app.settings.theme.divider_color))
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
                    .then_some(("exit to return", app.settings.theme.muted_color));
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
                        app.settings.theme.muted_color,
                    );
                } else {
                    match &app.remote_term_state {
                        RemoteTermState::Exited { host, code } => {
                            let lines = vec![
                                Line::from(Span::styled(
                                    format!("[Disconnected] {host} (exit {code})"),
                                    Style::default()
                                        .fg(app.settings.theme.stop_color)
                                        .add_modifier(Modifier::BOLD),
                                )),
                                Line::from(Span::styled(
                                    "Press Enter to reconnect or Esc to close",
                                    Style::default().fg(app.settings.theme.muted_color),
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
                                    Style::default().fg(app.settings.theme.accent_color),
                                ),
                                Span::styled(
                                    app.remote_custom_host.as_str(),
                                    Style::default().add_modifier(Modifier::BOLD),
                                ),
                            ];
                            if !host_focused {
                                host_spans.push(Span::styled(
                                    " ",
                                    Style::default().bg(app.settings.theme.muted_color),
                                ));
                            }
                            let lines = vec![
                                Line::from(host_spans),
                                Line::from(Span::styled(
                                    "Enter to connect · Esc to go back",
                                    Style::default().fg(app.settings.theme.muted_color),
                                )),
                            ];
                            f.render_widget(
                                Paragraph::new(lines).wrap(Wrap { trim: false }),
                                remote_body,
                            );
                            if host_focused && remote_body.width > 0 {
                                let total_chars = prefix.chars().count()
                                    + app.remote_custom_host.chars().count();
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
                                            Style::default().fg(app.settings.theme.stop_color),
                                        )),
                                        Line::from(Span::styled(
                                            "Esc to dismiss",
                                            Style::default().fg(app.settings.theme.muted_color),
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
                                            Style::default().fg(app.settings.theme.muted_color),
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
                                    Style::default().fg(app.settings.theme.status_color),
                                ))));
                            }

                            let local_idx = app.remote_hosts.len() + 1;
                            hits_order.push(RemoteHostHit::Local);
                            if focused && sel == local_idx {
                                items.push(ListItem::new("+ Aux terminal"));
                            } else {
                                items.push(ListItem::new(Line::from(Span::styled(
                                    "+ Aux terminal",
                                    Style::default().fg(app.settings.theme.status_color),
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
            push_force_checkbox_hit = Rect::default();
            tag_push_checkbox_hit = Rect::default();
            tag_name_field_hit = Rect::default();
            tag_message_field_hit = Rect::default();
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
                    .border_style(Style::default().fg(app.settings.theme.divider_color))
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
                            .fg(app.settings.theme.accent_color)
                            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color)
                    };
                    f.render_widget(
                        Paragraph::new(Span::styled(pass_label, pass_style)),
                        header_cols[1],
                    );
                    agent_passthrough_hit = header_cols[1];
                    f.render_widget(
                        Paragraph::new(Span::styled(
                            stop_label,
                            Style::default().fg(app.settings.theme.stop_color),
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
                            app.settings.theme.muted_color,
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
                            .border_style(Style::default().fg(app.settings.theme.stop_color))
                            .title(Span::styled(
                                " Error (Esc to dismiss) ",
                                Style::default()
                                    .fg(app.settings.theme.stop_color)
                                    .add_modifier(Modifier::BOLD),
                            ));
                        let err_para = Paragraph::new(err_msg.as_str())
                            .block(err_block)
                            .style(Style::default().fg(app.settings.theme.stop_color))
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
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                            list_area,
                        );
                    } else if active_launchers.is_empty() {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                "  No active agent_launchers (set \"active\": true in settings.json)",
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                            list_area,
                        );
                    } else {
                        let selected = app
                            .agent_selected_launcher
                            .min(active_launchers.len() - 1);
                        let items: Vec<ListItem> = active_launchers
                            .iter()
                            .enumerate()
                            .map(|(vis_idx, (real_idx, launcher))| {
                                let row_y = list_area.y.saturating_add(vis_idx as u16);
                                if row_y < list_area.bottom() {
                                    agent_quick_hits.push((
                                        Rect::new(list_area.x, row_y, list_area.width, 1),
                                        Some(*real_idx),
                                    ));
                                }
                                let available = app
                                    .agent_launcher_available
                                    .get(*real_idx)
                                    .copied()
                                    .unwrap_or(true);
                                let resume_tag = if launcher.auto_resume {
                                    ""
                                } else {
                                    "  [no-resume]"
                                };
                                let avail_tag = if available { "" } else { "  [not found]" };
                                if vis_idx == selected && app.focus == Focus::Agent {
                                    ListItem::new(format!(
                                        "[{}] {}  ({}){}{}",
                                        vis_idx + 1,
                                        launcher.name,
                                        launcher.command,
                                        resume_tag,
                                        avail_tag
                                    ))
                                } else {
                                    let mut spans = vec![
                                        Span::styled(
                                            format!("[{}] ", vis_idx + 1),
                                            Style::default().fg(app.settings.theme.accent_color),
                                        ),
                                        Span::raw(launcher.name.as_str()),
                                        Span::styled(
                                            format!("  ({})", launcher.command),
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ),
                                    ];
                                    if !launcher.auto_resume {
                                        spans.push(Span::styled(
                                            "  [no-resume]",
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    if !available {
                                        spans.push(Span::styled(
                                            "  [not found]",
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    ListItem::new(Line::from(spans))
                                }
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
                    }
                }

                if diff_h > 0
                    && let Some(ref diff_text) = folder_diff {
                        f.render_widget(
                            Paragraph::new(Span::styled(
                                diff_text.as_str(),
                                Style::default().fg(app.settings.theme.accent_color),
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
                        .border_style(Style::default().fg(q_border_color));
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
                            if app.agent_queue.is_empty() {
                                f.render_widget(
                                    Paragraph::new(Span::styled(
                                        "  Empty",
                                        Style::default().fg(app.settings.theme.muted_color),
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
                                f.render_stateful_widget(
                                    q_list,
                                    q_list_area,
                                    &mut app.agent_queue_list_state,
                                );
                            }
                        }

                        // Inline input bar at the bottom when adding
                        if show_bottom_input && q_input_area.height > 0 {
                            let input_line = build_queue_input_line(
                                "+ ",
                                &app.agent_queue_input,
                                app.agent_queue_cursor,
                                q_input_area.width,
                                q_active,
                                app.settings.theme.accent_color,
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
                    .fg(app.settings.theme.accent_color)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD)
            } else if app.agent_done_notify {
                Style::default()
                    .fg(app.settings.theme.accent_color)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(app.settings.theme.status_color)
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
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                let bottom_info = format!(
                    " Ln {}/{total_lines}, Col {}  ·  {indent_label} ",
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
                            .fg(app.settings.theme.stop_color)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if is_settings_file {
                    (
                        " Settings OK · Ctrl+S: save | Ctrl+F: find | Ctrl+G: line ".to_string(),
                        Style::default().fg(app.settings.theme.muted_color),
                    )
                } else {
                    (
                        " Ctrl+F: find | F3: next | Ctrl+G: line ".to_string(),
                        Style::default().fg(app.settings.theme.muted_color),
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
                        Style::default().fg(app.settings.theme.muted_color),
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
                                .fg(app.settings.theme.stop_color)
                                .add_modifier(Modifier::BOLD)
                        } else if idx == cur_row {
                            Style::default()
                                .fg(app.settings.theme.accent_color)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(app.settings.theme.muted_color)
                        };
                        Line::from(Span::styled(
                            format!(" {:>width$} ", idx + 1, width = digits),
                            style,
                        ))
                    })
                    .collect();
                let gutter = Paragraph::new(gutter_lines).scroll((app.editor_scroll.0, 0));
                f.render_widget(gutter, gutter_area);

                let editor_lines: Vec<Line> = app
                    .editor_buf
                    .split('\n')
                    .enumerate()
                    .map(|(idx, line)| {
                        let has_error = app
                            .editor_validation_errors
                            .iter()
                            .any(|e| e.line == idx + 1);
                        let rendered = highlight_editor_line(
                            line,
                            &app.editor_search_query,
                            tab_size,
                            &app.settings.theme,
                        );
                        if has_error {
                            rendered.style(Style::default().fg(app.settings.theme.stop_color))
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
                    let prompt_line = Line::from(vec![
                        Span::styled(
                            prefix,
                            Style::default()
                                .fg(app.settings.theme.accent_color)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(app.editor_prompt_input.as_str()),
                    ]);
                    f.render_widget(Paragraph::new(prompt_line), p_area);
                    let px = p_area.x
                        + (prefix.chars().count() + app.editor_prompt_input.chars().count()) as u16;
                    if cursor_visible && px < p_area.right() {
                        f.set_cursor_position(Position::new(px, p_area.y));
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
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                    let char_count = app.commit_msg.chars().count();
                    let cur_row = char_count / w;
                    let cur_col = char_count % w;
                    let scroll_y = cur_row.saturating_sub(h.saturating_sub(1));

                    let input = Paragraph::new(app.commit_msg.as_str())
                        .wrap(Wrap { trim: false })
                        .scroll((scroll_y as u16, 0));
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Push after commit",
                                Style::default().fg(app.settings.theme.muted_color),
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
                let h = (4 + wrapped_text_height(&prompt_text, 56)).max(7);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(56, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                let h = (4 + wrapped_text_height(&prompt_text, 60)).max(8);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(60, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                    Style::default().fg(app.settings.theme.muted_color),
                )))
                .wrap(Wrap { trim: false });
                let last_tag_h: u16 = if modal.last_annotated_tag.is_some() { 1 } else { 0 };
                let area = centered_fixed_rect(64, 10 + commit_h + last_tag_h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                                    Style::default().fg(app.settings.theme.muted_color),
                                ),
                                Span::styled(
                                    last_tag.as_str(),
                                    Style::default().fg(app.settings.theme.accent_color),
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
                            .fg(app.settings.theme.accent_color)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color)
                    };
                    let name_prefix_w = name_prefix.chars().count() as u16;
                    let max_name_w = name_area.width.saturating_sub(name_prefix_w).max(1) as usize;
                    let name_chars = modal.tag_name.chars().count();
                    let name_scroll_x =
                        name_chars.saturating_sub(max_name_w.saturating_sub(1)) as u16;
                    f.render_widget(
                        Paragraph::new(Line::from(vec![
                            Span::styled(name_prefix, name_prefix_style),
                            Span::raw(modal.tag_name.as_str()),
                        ]))
                        .scroll((0, name_scroll_x)),
                        name_area,
                    );

                    let msg_prefix = "Message (optional): ";
                    let msg_prefix_style = if modal.active_field == TagModalField::Message {
                        Style::default()
                            .fg(app.settings.theme.accent_color)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(app.settings.theme.muted_color)
                    };
                    let msg_prefix_w = msg_prefix.chars().count() as u16;
                    let max_msg_w = msg_area.width.saturating_sub(msg_prefix_w).max(1) as usize;
                    let msg_chars = modal.tag_message.chars().count();
                    let msg_scroll_x =
                        msg_chars.saturating_sub(max_msg_w.saturating_sub(1)) as u16;
                    f.render_widget(
                        Paragraph::new(Line::from(vec![
                            Span::styled(msg_prefix, msg_prefix_style),
                            Span::raw(modal.tag_message.as_str()),
                        ]))
                        .scroll((0, msg_scroll_x)),
                        msg_area,
                    );

                    if !app.palette_open {
                        let (cx, cy, rect) = match modal.active_field {
                            TagModalField::Name => (
                                name_area.x
                                    + name_prefix_w
                                    + (name_chars as u16).saturating_sub(name_scroll_x),
                                name_area.y,
                                name_area,
                            ),
                            TagModalField::Message => (
                                msg_area.x
                                    + msg_prefix_w
                                    + (msg_chars as u16).saturating_sub(msg_scroll_x),
                                msg_area.y,
                                msg_area,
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Push tag to remote",
                                Style::default().fg(app.settings.theme.muted_color),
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
                let area = centered_fixed_rect(64, (4 + prompt_h + 2).max(8), f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                                    .fg(app.settings.theme.stop_color)
                                    .add_modifier(Modifier::BOLD),
                            )
                        } else {
                            (
                                "[ ] Force push (--force-with-lease)",
                                Style::default().fg(app.settings.theme.muted_color),
                            )
                        };
                        f.render_widget(
                            Paragraph::new(Line::from(Span::styled(mark, style))),
                            cb_area,
                        );
                    }
                }
            }

            // History reset confirmation popup
            if let Some(ref target) = app.confirm_history_reset {
                let area = centered_fixed_rect(60, 6, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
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
                let confirm_box = Paragraph::new(prompt_text)
                    .wrap(Wrap { trim: false })
                    .block(popup_block(
                        title,
                        Some("y / Enter: confirm | n / Esc: cancel"),
                        border_color,
                        app.settings.theme.muted_color,
                    ));
                f.render_widget(confirm_box, area);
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
                let h = (4 + wrapped_text_height(&prompt_text, 56)).max(7);
                let confirm_p = Paragraph::new(prompt_text).wrap(Wrap { trim: false });
                let area = centered_fixed_rect(56, h, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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

            // History reset confirmation popup
            if let Some(ref target) = app.confirm_history_reset {
                let area = centered_fixed_rect(60, 6, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
                {
                    f.render_widget(Block::default().style(base_style), area);
                }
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
                let confirm_box = Paragraph::new(prompt_text)
                    .wrap(Wrap { trim: false })
                    .block(popup_block(
                        title,
                        Some("y / Enter: confirm | n / Esc: cancel"),
                        border_color,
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
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color),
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
                                Style::default().fg(app.settings.theme.muted_color),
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
                                                .fg(app.settings.theme.accent_color)
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    } else if entry.is_main {
                                        spans.push(Span::styled(
                                            "[MAIN] ",
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        entry.branch.clone(),
                                        Style::default().add_modifier(Modifier::BOLD),
                                    ));
                                    if entry.is_dirty {
                                        spans.push(Span::styled(
                                            " [dirty]",
                                            Style::default().fg(app.settings.theme.stop_color),
                                        ));
                                    }
                                    if entry.is_locked {
                                        spans.push(Span::styled(
                                            " [locked]",
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    if entry.is_prunable {
                                        spans.push(Span::styled(
                                            " [prunable]",
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        format!("  {}", entry.path.display()),
                                        Style::default().fg(app.settings.theme.muted_color),
                                    ));
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg)
                                    .fg(app.settings.theme.palette_select_fg)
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
                                Style::default().fg(app.settings.theme.stop_color),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        }
                    }
                    WorktreeModalMode::ConfirmUnsavedSwitch { target_path } => {
                        let area = centered_rect(60, 22, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                        ];
                        if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color),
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
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                        ];
                        if target.is_dirty {
                            lines.push(Line::from(Span::styled(
                                "Warning: worktree has uncommitted changes!",
                                Style::default().fg(app.settings.theme.stop_color),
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
                                Style::default().fg(app.settings.theme.accent_color),
                            )));
                        } else if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color),
                            )));
                        }
                        let max_w = 64u16.min(f.area().width.saturating_sub(2).max(1));
                        let inner_w = max_w.saturating_sub(2).max(1);
                        let content_rows: u16 = lines
                            .iter()
                            .map(|line| {
                                let text: String =
                                    line.spans.iter().map(|s| s.content.as_ref()).collect();
                                wrapped_line_count(&text, inner_w)
                            })
                            .sum();
                        let area = centered_fixed_rect(64, (content_rows + 2).max(7), f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
            if let Some(ref mut modal) = app.branch_diff_modal {
                match &modal.mode {
                    BranchDiffModalMode::View => {
                        let area = centered_rect(90, 82, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                        let (hints, empty_msg) = match modal.source {
                            DiffPreviewSource::BranchVsTarget => (
                                format!("Tab: pane | t: target branch | r: refresh | {wrap_hint}"),
                                "  No changes vs target branch",
                            ),
                            DiffPreviewSource::CommitVsParent { .. } => (
                                format!("Tab: pane | r: refresh | {wrap_hint}"),
                                "  No changes in commit",
                            ),
                            DiffPreviewSource::CommitVsWorkingTree { .. } => (
                                format!("Tab: pane | r: refresh | {wrap_hint}"),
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
                                    Style::default().fg(app.settings.theme.stop_color),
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
                            .border_style(Style::default().fg(app.settings.theme.divider_color))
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
                                Style::default().fg(app.settings.theme.muted_color),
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
                                                    .fg(badge_color)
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
                        f.render_stateful_widget(
                            files_list,
                            left_chunks[1],
                            &mut modal.files_list_state,
                        );

                        // Right pane: selected file diff (minimalist, no box border or duplicate header)
                        let right_container = Block::default().padding(Padding::new(1, 0, 0, 0));
                        let right_inner = right_container.inner(panes[1]);
                        f.render_widget(right_container, panes[1]);
                        modal.diff_viewport_height = right_inner.height;
                        modal.diff_viewport_width = right_inner.width;
                        modal.clamp_diff_scroll();

                        let diff_lines = modal
                            .selected_entry()
                            .map(|e| e.diff_lines.clone())
                            .unwrap_or_else(|| {
                                vec![Line::from(Span::styled(
                                    "Select a file to inspect its diff",
                                    Style::default().fg(app.settings.theme.muted_color),
                                ))]
                            });
                        let mut diff_para = Paragraph::new(diff_lines)
                            .scroll((modal.diff_scroll_y, modal.diff_scroll_x));
                        if modal.diff_wrap {
                            diff_para = diff_para.wrap(Wrap { trim: false });
                        }
                        f.render_widget(diff_para, right_inner);
                    }
                    BranchDiffModalMode::SelectTarget {
                        query,
                        branches,
                        selected,
                    } => {
                        let area = centered_rect(60, 55, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color),
                            ),
                        );
                        f.render_widget(query_widget, chunks[0]);

                        let filtered =
                            BranchDiffModalState::filtered_target_branches(query, branches);
                        let items: Vec<ListItem> = if filtered.is_empty() {
                            vec![ListItem::new(Span::styled(
                                "  No matching branches",
                                Style::default().fg(app.settings.theme.muted_color),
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
                                                .fg(app.settings.theme.accent_color)
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    }
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };
                        let list = List::new(items).highlight_style(
                            Style::default()
                                .bg(app.settings.theme.palette_select_bg)
                                .fg(app.settings.theme.palette_select_fg)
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
            if let Some(ref mut modal) = app.commit_detail_modal {
                let area = centered_rect(72, 65, f.area());
                f.render_widget(Clear, area);
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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

                let meta_lines = vec![
                    Line::from(vec![
                        Span::styled(
                            "Author: ",
                            Style::default().fg(app.settings.theme.status_color),
                        ),
                        Span::styled(
                            modal.author.as_str(),
                            Style::default().fg(app.settings.theme.fg_color),
                        ),
                        Span::styled(
                            "   Date: ",
                            Style::default().fg(app.settings.theme.status_color),
                        ),
                        Span::styled(
                            modal.date.as_str(),
                            Style::default().fg(app.settings.theme.fg_color),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled(
                            "Branch: ",
                            Style::default().fg(app.settings.theme.status_color),
                        ),
                        Span::styled(
                            modal.branch.as_str(),
                            Style::default().fg(app.settings.theme.accent_color),
                        ),
                        Span::styled(
                            "   Hash: ",
                            Style::default().fg(app.settings.theme.status_color),
                        ),
                        Span::styled(
                            modal.hash.as_str(),
                            Style::default().fg(app.settings.theme.fg_color),
                        ),
                    ]),
                ];
                let meta_widget = Paragraph::new(meta_lines).block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(app.settings.theme.divider_color)),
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
                    .style(Style::default().fg(app.settings.theme.fg_color))
                    .scroll((modal.scroll_y, modal.scroll_x));
                if modal.wrap {
                    msg_widget = msg_widget.wrap(Wrap { trim: false });
                }
                f.render_widget(msg_widget, chunks[1]);
            }

            // Projects modal popup
            if let Some(ref modal) = app.project_modal {
                match &modal.mode {
                    ProjectModalMode::List => {
                        let area = centered_rect(72, 60, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
                        {
                            f.render_widget(Block::default().style(base_style), area);
                        }
                        let block = popup_block(
                            "PROJECTS",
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color),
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
                                Style::default().fg(app.settings.theme.muted_color),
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
                                                .fg(app.settings.theme.palette_color)
                                                .add_modifier(Modifier::BOLD),
                                        ));
                                    }
                                    if entry.is_current {
                                        spans.push(Span::styled(
                                            "[CURRENT] ",
                                            Style::default()
                                                .fg(app.settings.theme.accent_color)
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
                                            Style::default().fg(app.settings.theme.stop_color),
                                        ));
                                    }
                                    spans.push(Span::styled(
                                        format!("  {}", entry.path.display()),
                                        Style::default().fg(app.settings.theme.muted_color),
                                    ));
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg)
                                    .fg(app.settings.theme.palette_select_fg)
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
                                Style::default().fg(app.settings.theme.stop_color),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        } else if let Some(ref status) = modal.status {
                            let status_line = Paragraph::new(Span::styled(
                                status.as_str(),
                                Style::default().fg(app.settings.theme.muted_color),
                            ));
                            f.render_widget(status_line, chunks[2]);
                        }
                    }
                    ProjectModalMode::ConfirmUnsavedSwitch { target_path } => {
                        let area = centered_rect(60, 22, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                        ];
                        if let Some(ref err) = modal.error {
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color),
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
                                Style::default().fg(app.settings.theme.muted_color),
                            )),
                        ];
                        let h = (4 + wrapped_lines_height(&lines, 58)).max(7);
                        let confirm_p = Paragraph::new(lines).wrap(Wrap { trim: false });
                        let area = centered_fixed_rect(58, h, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                                    .fg(app.settings.theme.accent_color)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(modal.query.as_str()),
                        ]))
                        .block(
                            Block::default().borders(Borders::BOTTOM).border_style(
                                Style::default().fg(app.settings.theme.divider_color),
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
                                Style::default().fg(app.settings.theme.muted_color),
                            ))]
                        } else {
                            filtered
                                .iter()
                                .map(|(idx, cmd)| {
                                    let mut spans = vec![
                                        Span::styled(
                                            format!("[{idx}] "),
                                            Style::default().fg(app.settings.theme.palette_color),
                                        ),
                                        Span::styled(
                                            cmd.name.clone(),
                                            Style::default().add_modifier(Modifier::BOLD),
                                        ),
                                    ];
                                    if cmd.name != cmd.command {
                                        spans.push(Span::styled(
                                            format!("  {}", cmd.command),
                                            Style::default().fg(app.settings.theme.muted_color),
                                        ));
                                    }
                                    ListItem::new(Line::from(spans))
                                })
                                .collect()
                        };

                        let list = List::new(items)
                            .highlight_style(
                                Style::default()
                                    .bg(app.settings.theme.palette_select_bg)
                                    .fg(app.settings.theme.palette_select_fg)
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
                                Style::default().fg(app.settings.theme.stop_color),
                            ))
                            .wrap(Wrap { trim: false });
                            f.render_widget(err_line, chunks[2]);
                        } else if let Some(ref status) = modal.status {
                            let status_line = Paragraph::new(Span::styled(
                                status.as_str(),
                                Style::default().fg(app.settings.theme.muted_color),
                            ));
                            f.render_widget(status_line, chunks[2]);
                        }
                    }
                    TerminalCommandsModalMode::Form {
                        editing_index,
                        command,
                        alias,
                        focus_alias,
                    } => {
                        let area = centered_rect(64, 28, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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

                        let cmd_label_style = if !*focus_alias {
                            Style::default()
                                .fg(app.settings.theme.accent_color)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(app.settings.theme.muted_color)
                        };
                        let alias_label_style = if *focus_alias {
                            Style::default()
                                .fg(app.settings.theme.accent_color)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(app.settings.theme.muted_color)
                        };

                        let mut lines = vec![
                            Line::from(vec![
                                Span::styled("Command:          ", cmd_label_style),
                                Span::raw(command.as_str()),
                                if !*focus_alias {
                                    Span::styled(
                                        "▎",
                                        Style::default().fg(app.settings.theme.accent_color),
                                    )
                                } else {
                                    Span::raw("")
                                },
                            ]),
                            Line::from(""),
                            Line::from(vec![
                                Span::styled("Alias (optional): ", alias_label_style),
                                Span::raw(alias.as_str()),
                                if *focus_alias {
                                    Span::styled(
                                        "▎",
                                        Style::default().fg(app.settings.theme.accent_color),
                                    )
                                } else {
                                    Span::raw("")
                                },
                            ]),
                        ];
                        if let Some(ref err) = modal.error {
                            lines.push(Line::from(""));
                            lines.push(Line::from(Span::styled(
                                err.as_str(),
                                Style::default().fg(app.settings.theme.stop_color),
                            )));
                        }
                        let form = Paragraph::new(lines).wrap(Wrap { trim: false });
                        f.render_widget(form, inner);
                    }
                    TerminalCommandsModalMode::ConfirmDelete { name, command, .. } => {
                        let mut lines = vec![Line::from(format!(
                            "Delete favorite command \"{name}\"?"
                        ))];
                        if command != name {
                            lines.push(Line::from(Span::styled(
                                command.as_str(),
                                Style::default().fg(app.settings.theme.muted_color),
                            )));
                        }
                        let h = (4 + wrapped_lines_height(&lines, 58)).max(7);
                        let confirm_p = Paragraph::new(lines).wrap(Wrap { trim: false });
                        let area = centered_fixed_rect(58, h, f.area());
                        f.render_widget(Clear, area);
                        if app.settings.theme.bg_color != Color::Reset
                            || app.settings.theme.fg_color != Color::Reset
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
                if app.settings.theme.bg_color != Color::Reset
                    || app.settings.theme.fg_color != Color::Reset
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
                            .fg(app.settings.theme.palette_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(app.palette_query.as_str()),
                ]))
                .block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .border_style(Style::default().fg(app.settings.theme.divider_color)),
                );
                f.render_widget(query_widget, chunks[0]);

                let item_width = usize::from(chunks[1].width.saturating_sub(2));
                let matches = app.filtered_context_palette_entries();
                let items: Vec<ListItem> = if matches.is_empty() {
                    vec![ListItem::new(Span::styled(
                        "  No matching commands",
                        Style::default().fg(app.settings.theme.muted_color),
                    ))]
                } else {
                    matches
                        .iter()
                        .map(|item| {
                            ListItem::new(format_palette_item_line(
                                &item.label,
                                &item.shortcut,
                                item_width,
                                app.settings.theme.muted_color,
                            ))
                        })
                        .collect()
                };
                let list = List::new(items)
                    .highlight_style(
                        Style::default()
                            .bg(app.settings.theme.palette_select_bg)
                            .fg(app.settings.theme.palette_select_fg)
                            .add_modifier(Modifier::BOLD),
                    )
                    .highlight_symbol("› ");
                let mut state = ListState::default();
                if !matches.is_empty() {
                    state.select(Some(app.palette_selected.min(matches.len() - 1)));
                }
                f.render_stateful_widget(list, chunks[1], &mut state);
            }
            if !app.has_modal_open() {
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
                }
            } else {
                last_selected_text = None;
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
                    if app.commit_detail_modal.is_some()
                        && !app.commit_popup
                        && app.tag_modal.is_none()
                        && !app.palette_open
                        && app.worktree_modal.is_none()
                        && app.project_modal.is_none()
                        && app.terminal_commands_modal.is_none()
                        && app.branch_diff_modal.is_none()
                    {
                        if let Some(ref mut modal) = app.commit_detail_modal {
                            match mouse.kind {
                                MouseEventKind::ScrollUp => {
                                    if mouse.modifiers.contains(KeyModifiers::SHIFT) {
                                        if !modal.wrap {
                                            modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                        }
                                    } else {
                                        modal.scroll_y = modal.scroll_y.saturating_sub(3);
                                    }
                                }
                                MouseEventKind::ScrollDown => {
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
                                MouseEventKind::ScrollLeft => {
                                    if !modal.wrap {
                                        modal.scroll_x = modal.scroll_x.saturating_sub(4);
                                    }
                                }
                                MouseEventKind::ScrollRight if !modal.wrap => {
                                    modal.scroll_x =
                                        modal.scroll_x.saturating_add(4).min(modal.max_scroll_x);
                                }
                                _ => {}
                            }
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
                        if let Some(ref mut modal) = app.branch_diff_modal
                            && matches!(modal.mode, BranchDiffModalMode::View)
                        {
                            match mouse.kind {
                                MouseEventKind::Down(MouseButton::Left) => {
                                    if branch_diff_files_area.contains(pos) {
                                        modal.focus = BranchDiffFocus::Files;
                                        if branch_diff_list_area.contains(pos) {
                                            let clicked = modal.files_list_state.offset()
                                                + (mouse.row - branch_diff_list_area.y) as usize;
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
                                    }
                                }
                                MouseEventKind::ScrollUp => {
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
                                        modal.selected_file = modal.selected_file.saturating_sub(1);
                                        modal.diff_scroll_y = 0;
                                        modal.diff_scroll_x = 0;
                                    }
                                }
                                MouseEventKind::ScrollDown => {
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
                                            modal.diff_scroll_y =
                                                modal.diff_scroll_y.saturating_add(3).min(max_y);
                                        }
                                    } else if branch_diff_files_area.contains(pos)
                                        && !modal.files.is_empty()
                                    {
                                        modal.selected_file = (modal.selected_file + 1)
                                            .min(modal.files.len().saturating_sub(1));
                                        modal.diff_scroll_y = 0;
                                        modal.diff_scroll_x = 0;
                                    }
                                }
                                MouseEventKind::ScrollLeft
                                    if branch_diff_pane_area.contains(pos) && !modal.diff_wrap =>
                                {
                                    modal.diff_scroll_x = modal.diff_scroll_x.saturating_sub(4);
                                }
                                MouseEventKind::ScrollRight
                                    if branch_diff_pane_area.contains(pos) && !modal.diff_wrap =>
                                {
                                    let max_x = modal.max_diff_horizontal_scroll();
                                    modal.diff_scroll_x =
                                        modal.diff_scroll_x.saturating_add(4).min(max_x);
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
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.panel_selection = None;
                                if editor_inner_area.contains(pos) {
                                    let scroll = selection_scroll_offset(
                                        SelectionTarget::Editor,
                                        &app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                    app.panel_selection = Some(PanelSelection::start(
                                        editor_inner_area,
                                        SelectionTarget::Editor,
                                        mouse.column,
                                        mouse.row,
                                        scroll,
                                    ));
                                    let clicked_row = app.editor_scroll.0 as usize
                                        + (mouse.row - editor_inner_area.y) as usize;
                                    let clicked_col = app.editor_scroll.1 as usize
                                        + (mouse.column - editor_inner_area.x) as usize;
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        clicked_row,
                                        clicked_col,
                                        app.settings.tab_size,
                                    );
                                    app.editor_cursor_blink = std::time::Instant::now();
                                    ensure_editor_cursor_visible(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        &mut app.editor_scroll,
                                        editor_inner_area,
                                        app.settings.tab_size,
                                    );
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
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
                        if let MouseEventKind::Down(MouseButton::Left) = mouse.kind
                            && commit_push_checkbox_hit.contains(pos)
                        {
                            app.commit_and_push = !app.commit_and_push;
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
                                app.editor_cursor_blink = std::time::Instant::now();
                            } else if tag_message_field_hit.contains(pos) {
                                modal.active_field = TagModalField::Message;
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
                    {
                        let pos = Position::new(mouse.column, mouse.row);
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.panel_selection = None;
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
                                    let scroll = selection_scroll_offset(
                                        target,
                                        &app,
                                        &main_pty,
                                        remote_pty.as_ref(),
                                        agent_pty.as_ref(),
                                    );
                                    app.panel_selection = Some(PanelSelection::start(
                                        rect,
                                        target,
                                        mouse.column,
                                        mouse.row,
                                        scroll,
                                    ));
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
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
                                        pty.scroll_mouse(
                                            up,
                                            3,
                                            agent_body_area,
                                            mouse.column,
                                            mouse.row,
                                        );
                                    }
                                } else if term_body_area.contains(pos) {
                                    main_pty.scroll_mouse(
                                        up,
                                        3,
                                        term_body_area,
                                        mouse.column,
                                        mouse.row,
                                    );
                                } else if remote_body_area.contains(pos) {
                                    if let Some(ref mut pty) = remote_pty {
                                        pty.scroll_mouse(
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
                        let is_palette_toggle = app.settings.shortcuts.palette.matches(&key);
                        if is_palette_toggle || key.code == KeyCode::Esc {
                            app.palette_open = false;
                            app.palette_query.clear();
                            app.palette_selected = 0;
                            continue;
                        }

                        let matches = app.filtered_context_palette_entries();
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
                                if let Some(item) = matches
                                    .get(app.palette_selected.min(matches.len().saturating_sub(1)))
                                {
                                    let action = item.action;
                                    app.palette_open = false;
                                    app.palette_query.clear();
                                    app.palette_selected = 0;
                                    app.execute_palette_action_with_viewport(
                                        action,
                                        editor_inner_area,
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
                                    editor_inner_area,
                                );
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
                    if !app.is_agent_passthrough_active()
                        && app.settings.shortcuts.palette.matches(&key)
                    {
                        app.palette_open = true;
                        app.palette_query.clear();
                        app.palette_selected = 0;
                        continue;
                    }
                    // 0. If the worktree modal is open
                    if let Some(mode) = app.worktree_modal.as_ref().map(|m| m.mode.clone()) {
                        let is_worktree_toggle = app.settings.shortcuts.worktrees.matches(&key);
                        match mode {
                            WorktreeModalMode::List => {
                                if is_worktree_toggle || key.code == KeyCode::Esc {
                                    app.worktree_modal = None;
                                    continue;
                                }
                                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                                match key.code {
                                    KeyCode::Down => {
                                        if let Some(ref mut modal) = app.worktree_modal {
                                            let len = modal.filtered_entries().len();
                                            modal.selected = cycle_index(modal.selected, len, true);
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
                                        let target = app.worktree_modal.as_ref().and_then(|m| {
                                            m.selected_entry().map(|e| e.path.clone())
                                        });
                                        if let Some(path) = target {
                                            app.request_switch_worktree(path);
                                        }
                                    }
                                    KeyCode::Char('o') | KeyCode::Char('O') if ctrl => {
                                        let target = app.worktree_modal.as_ref().and_then(|m| {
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
                    // 0b2. If the commit detail modal is open
                    if app.commit_detail_modal.is_some() {
                        match key.code {
                            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                app.commit_detail_modal = None;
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
                            KeyCode::PageUp => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.scroll_y = modal.scroll_y.saturating_sub(10);
                                }
                            }
                            KeyCode::PageDown => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.scroll_y =
                                        modal.scroll_y.saturating_add(10).min(modal.max_scroll_y);
                                }
                            }
                            KeyCode::Char('w') | KeyCode::Char('W') => {
                                if let Some(ref mut modal) = app.commit_detail_modal {
                                    modal.wrap = !modal.wrap;
                                    if modal.wrap {
                                        modal.scroll_x = 0;
                                    }
                                }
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
                            BranchDiffModalMode::View => match key.code {
                                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                    app.branch_diff_modal = None;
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
                                }
                                KeyCode::PageDown => {
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        let max_y = modal.max_diff_vertical_scroll();
                                        modal.diff_scroll_y =
                                            modal.diff_scroll_y.saturating_add(10).min(max_y);
                                    }
                                }
                                KeyCode::PageUp => {
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        modal.diff_scroll_y =
                                            modal.diff_scroll_y.saturating_sub(10);
                                    }
                                }
                                KeyCode::Left => {
                                    if let Some(ref mut modal) = app.branch_diff_modal
                                        && modal.focus == BranchDiffFocus::Diff
                                    {
                                        modal.diff_scroll_x = modal.diff_scroll_x.saturating_sub(4);
                                    }
                                }
                                KeyCode::Right => {
                                    if let Some(ref mut modal) = app.branch_diff_modal
                                        && modal.focus == BranchDiffFocus::Diff
                                    {
                                        let max_x = modal.max_diff_horizontal_scroll();
                                        modal.diff_scroll_x =
                                            modal.diff_scroll_x.saturating_add(4).min(max_x);
                                    }
                                }
                                KeyCode::Enter => {
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        modal.focus = BranchDiffFocus::Diff;
                                    }
                                }
                                KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                                    if let Some(ref mut modal) = app.branch_diff_modal {
                                        match modal.focus {
                                            BranchDiffFocus::Files => {
                                                let len = modal.files.len();
                                                if len > 0 {
                                                    modal.selected_file =
                                                        cycle_index(modal.selected_file, len, true);
                                                    modal.diff_scroll_y = 0;
                                                    modal.diff_scroll_x = 0;
                                                }
                                            }
                                            BranchDiffFocus::Diff => {
                                                let max_y = modal.max_diff_vertical_scroll();
                                                modal.diff_scroll_y = modal
                                                    .diff_scroll_y
                                                    .saturating_add(1)
                                                    .min(max_y);
                                            }
                                        }
                                    }
                                }
                                KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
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
                                                }
                                            }
                                            BranchDiffFocus::Diff => {
                                                modal.diff_scroll_y =
                                                    modal.diff_scroll_y.saturating_sub(1);
                                            }
                                        }
                                    }
                                }
                                _ if ctrl => {}
                                _ => {}
                            },
                            BranchDiffModalMode::SelectTarget { .. } => match key.code {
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
                                        let len = BranchDiffModalState::filtered_target_branches(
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
                                        let len = BranchDiffModalState::filtered_target_branches(
                                            query, branches,
                                        )
                                        .len();
                                        *selected = cycle_index(*selected, len, false);
                                    }
                                }
                                KeyCode::Enter => {
                                    let chosen = app.branch_diff_modal.as_ref().and_then(|m| {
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
                                                .get(
                                                    (*selected)
                                                        .min(filtered.len().saturating_sub(1)),
                                                )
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
                            },
                        }
                        continue;
                    }
                    // 0b. If the project modal is open
                    if let Some(mode) = app.project_modal.as_ref().map(|m| m.mode.clone()) {
                        match mode {
                            ProjectModalMode::List => {
                                if key.code == KeyCode::Esc {
                                    app.project_modal = None;
                                    continue;
                                }
                                let filtered_len = app
                                    .project_modal
                                    .as_ref()
                                    .map(|m| filtered_project_entries(m).len())
                                    .unwrap_or(0);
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
                                            modal.selected =
                                                cycle_index(modal.selected, filtered_len, false);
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
                        let is_toggle = app.settings.shortcuts.terminal_commands.matches(&key);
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
                                            modal.selected =
                                                cycle_index(modal.selected, filtered_len, false);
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
                                        if let Some(ref mut modal) = app.terminal_commands_modal {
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
                                        if let Some(ref mut modal) = app.terminal_commands_modal {
                                            modal.query.push(c);
                                            modal.selected = 0;
                                            modal.error = None;
                                            modal.status = None;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            TerminalCommandsModalMode::Form { .. } => match key.code {
                                KeyCode::Esc => {
                                    if let Some(ref mut modal) = app.terminal_commands_modal {
                                        modal.mode = TerminalCommandsModalMode::List;
                                        modal.error = None;
                                    }
                                }
                                KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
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
                                KeyCode::Backspace => {
                                    if let Some(ref mut modal) = app.terminal_commands_modal
                                        && let TerminalCommandsModalMode::Form {
                                            ref mut command,
                                            ref mut alias,
                                            focus_alias,
                                            ..
                                        } = modal.mode
                                    {
                                        if focus_alias {
                                            alias.pop();
                                        } else {
                                            command.pop();
                                        }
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
                                    if let Some(ref mut modal) = app.terminal_commands_modal
                                        && let TerminalCommandsModalMode::Form {
                                            ref mut command,
                                            ref mut alias,
                                            focus_alias,
                                            ..
                                        } = modal.mode
                                    {
                                        if focus_alias {
                                            alias.push(c);
                                        } else {
                                            command.push(c);
                                        }
                                        modal.error = None;
                                    }
                                }
                                _ => {}
                            },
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
                        app.editor_cursor_blink = std::time::Instant::now();
                        if app.editor_prompt == EditorPrompt::ConfirmSave {
                            match key.code {
                                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                                    app.save_and_close_editor(&path);
                                }
                                KeyCode::Char('n') | KeyCode::Char('N') => {
                                    app.editing_file = None;
                                    app.editor_prompt = EditorPrompt::None;
                                    app.editor_prompt_input.clear();
                                    app.editor_validation_errors.clear();
                                    app.status_msg = "Edit canceled".into();
                                }
                                KeyCode::Esc => {
                                    app.editor_prompt = EditorPrompt::None;
                                    app.editor_prompt_input.clear();
                                }
                                _ => {}
                            }
                        } else if app.editor_prompt != EditorPrompt::None {
                            match key.code {
                                KeyCode::Esc => {
                                    app.editor_prompt = EditorPrompt::None;
                                    app.editor_prompt_input.clear();
                                }
                                KeyCode::Enter => {
                                    let input = app.editor_prompt_input.trim().to_string();
                                    match app.editor_prompt {
                                        EditorPrompt::GotoLine => {
                                            if let Ok(line_num) = input.parse::<usize>() {
                                                app.editor_goto_line(line_num, editor_inner_area);
                                            } else if !input.is_empty() {
                                                app.status_msg =
                                                    format!("Invalid line number: {input}");
                                            }
                                        }
                                        EditorPrompt::Search => {
                                            app.editor_search_query =
                                                app.editor_prompt_input.clone();
                                            if !app.editor_search_query.is_empty() {
                                                app.editor_find_next(false, editor_inner_area);
                                            }
                                        }
                                        EditorPrompt::None | EditorPrompt::ConfirmSave => {}
                                    }
                                    app.editor_prompt = EditorPrompt::None;
                                    app.editor_prompt_input.clear();
                                }
                                KeyCode::Backspace => {
                                    app.editor_prompt_input.pop();
                                }
                                KeyCode::Char(c)
                                    if !key
                                        .modifiers
                                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                                        && (app.editor_prompt != EditorPrompt::GotoLine
                                            || c.is_ascii_digit()) =>
                                {
                                    app.editor_prompt_input.push(c);
                                }
                                _ => {}
                            }
                        } else if key.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
                        {
                            app.save_and_close_editor(&path);
                        } else if key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('g')
                        {
                            app.editor_prompt = EditorPrompt::GotoLine;
                            app.editor_prompt_input.clear();
                        } else if key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('f')
                        {
                            app.editor_prompt = EditorPrompt::Search;
                            app.editor_prompt_input.clear();
                        } else if key.code == KeyCode::F(3)
                            || (key.modifiers.contains(KeyModifiers::CONTROL)
                                && key.code == KeyCode::Char('n'))
                        {
                            if app.editor_search_query.is_empty() {
                                app.editor_prompt = EditorPrompt::Search;
                                app.editor_prompt_input.clear();
                            } else {
                                app.editor_find_next(true, editor_inner_area);
                            }
                        } else {
                            let tab_size = app.settings.tab_size;
                            let mut moved_or_edited = true;
                            match key.code {
                                KeyCode::Esc => {
                                    if app.editor_buf != app.editor_orig_buf {
                                        app.editor_prompt = EditorPrompt::ConfirmSave;
                                        app.editor_prompt_input.clear();
                                    } else {
                                        app.editing_file = None;
                                        app.editor_prompt = EditorPrompt::None;
                                        app.editor_prompt_input.clear();
                                        app.status_msg = "Editor closed".into();
                                    }
                                    moved_or_edited = false;
                                }
                                KeyCode::Left => {
                                    app.editor_cursor =
                                        prev_char_boundary(&app.editor_buf, app.editor_cursor);
                                }
                                KeyCode::Right => {
                                    app.editor_cursor =
                                        next_char_boundary(&app.editor_buf, app.editor_cursor);
                                }
                                KeyCode::Up => {
                                    let (row, col) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        row.saturating_sub(1),
                                        col,
                                        tab_size,
                                    );
                                }
                                KeyCode::Down => {
                                    let (row, col) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        row + 1,
                                        col,
                                        tab_size,
                                    );
                                }
                                KeyCode::Home => {
                                    let (row, _) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    app.editor_cursor =
                                        offset_from_line_col(&app.editor_buf, row, 0, tab_size);
                                }
                                KeyCode::End => {
                                    let (row, _) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        row,
                                        usize::MAX,
                                        tab_size,
                                    );
                                }
                                KeyCode::PageUp => {
                                    let (row, col) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    let step =
                                        editor_inner_area.height.saturating_sub(1).max(1) as usize;
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        row.saturating_sub(step),
                                        col,
                                        tab_size,
                                    );
                                }
                                KeyCode::PageDown => {
                                    let (row, col) = line_col_from_offset(
                                        &app.editor_buf,
                                        app.editor_cursor,
                                        tab_size,
                                    );
                                    let step =
                                        editor_inner_area.height.saturating_sub(1).max(1) as usize;
                                    app.editor_cursor = offset_from_line_col(
                                        &app.editor_buf,
                                        row + step,
                                        col,
                                        tab_size,
                                    );
                                }
                                KeyCode::Char(c)
                                    if !key
                                        .modifiers
                                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                                {
                                    app.editor_buf.insert(app.editor_cursor, c);
                                    app.editor_cursor += c.len_utf8();
                                }
                                KeyCode::Enter => {
                                    app.editor_buf.insert(app.editor_cursor, '\n');
                                    app.editor_cursor += 1;
                                }
                                KeyCode::Tab => {
                                    if app.settings.insert_spaces {
                                        let spaces = " ".repeat(tab_size);
                                        app.editor_buf.insert_str(app.editor_cursor, &spaces);
                                        app.editor_cursor += spaces.len();
                                    } else {
                                        app.editor_buf.insert(app.editor_cursor, '\t');
                                        app.editor_cursor += 1;
                                    }
                                }
                                KeyCode::Backspace => {
                                    if app.editor_cursor > 0 {
                                        let prev =
                                            prev_char_boundary(&app.editor_buf, app.editor_cursor);
                                        app.editor_buf.drain(prev..app.editor_cursor);
                                        app.editor_cursor = prev;
                                    }
                                }
                                KeyCode::Delete => {
                                    if app.editor_cursor < app.editor_buf.len() {
                                        let next =
                                            next_char_boundary(&app.editor_buf, app.editor_cursor);
                                        app.editor_buf.drain(app.editor_cursor..next);
                                    }
                                }
                                _ => {
                                    moved_or_edited = false;
                                }
                            }
                            if moved_or_edited {
                                app.refresh_editor_validation();
                                ensure_editor_cursor_visible(
                                    &app.editor_buf,
                                    app.editor_cursor,
                                    &mut app.editor_scroll,
                                    editor_inner_area,
                                    tab_size,
                                );
                            }
                        }
                        continue;
                    }

                    // 2. If the commit popup is open
                    if app.commit_popup {
                        match key.code {
                            KeyCode::Enter => {
                                app.submit_commit_popup();
                            }
                            KeyCode::F(8) => {
                                app.commit_and_push = !app.commit_and_push;
                            }
                            KeyCode::Esc => {
                                app.commit_popup = false;
                                app.commit_msg.clear();
                            }
                            KeyCode::Char(c) => {
                                app.commit_msg.push(c);
                                app.editor_cursor_blink = std::time::Instant::now();
                            }
                            KeyCode::Backspace => {
                                app.commit_msg.pop();
                                app.editor_cursor_blink = std::time::Instant::now();
                            }
                            _ => {}
                        }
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
                        match key.code {
                            KeyCode::Enter => {
                                app.submit_tag_modal();
                            }
                            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                                if let Some(ref mut modal) = app.tag_modal {
                                    modal.active_field = match modal.active_field {
                                        TagModalField::Name => TagModalField::Message,
                                        TagModalField::Message => TagModalField::Name,
                                    };
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            KeyCode::F(8) => {
                                if let Some(ref mut modal) = app.tag_modal {
                                    modal.push_tag = !modal.push_tag;
                                }
                            }
                            KeyCode::Esc => {
                                app.cancel_tag_modal();
                            }
                            KeyCode::Char(c) => {
                                if !key.modifiers.intersects(
                                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                                ) && let Some(ref mut modal) = app.tag_modal
                                {
                                    match modal.active_field {
                                        TagModalField::Name => modal.tag_name.push(c),
                                        TagModalField::Message => modal.tag_message.push(c),
                                    }
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            KeyCode::Backspace => {
                                if let Some(ref mut modal) = app.tag_modal {
                                    match modal.active_field {
                                        TagModalField::Name => {
                                            modal.tag_name.pop();
                                        }
                                        TagModalField::Message => {
                                            modal.tag_message.pop();
                                        }
                                    }
                                    app.editor_cursor_blink = std::time::Instant::now();
                                }
                            }
                            _ => {}
                        }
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
                        app.handle_agent_queue_input_key(&key);
                        continue;
                    }

                    if app
                        .settings
                        .shortcuts
                        .toggle_agent_passthrough
                        .matches(&key)
                    {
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
                            app.handle_agent_queue_key(&key);
                            continue;
                        }
                        if app.handle_global_focus_shortcut(&key) {
                            continue;
                        }
                        if app.settings.shortcuts.focus_prev.matches(&key) {
                            app.focus_prev();
                            continue;
                        }
                        if app.settings.shortcuts.focus_next.matches(&key) {
                            app.focus_next();
                            continue;
                        }
                        if app.settings.shortcuts.quit.matches(&key) {
                            break;
                        }
                        if app.settings.shortcuts.commit.matches(&key) {
                            app.commit_popup = true;
                            continue;
                        }
                        if app.settings.shortcuts.push.matches(&key) {
                            app.request_push();
                            continue;
                        }
                        if app.settings.shortcuts.pull.matches(&key) {
                            app.run_git_cmd(&["pull"]);
                            continue;
                        }
                        if app.settings.shortcuts.toggle_mouse.matches(&key) {
                            app.toggle_mouse();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_agent.matches(&key) {
                            app.toggle_agent_panel();
                            continue;
                        }
                        if app.settings.shortcuts.worktrees.matches(&key) {
                            app.open_worktree_modal();
                            continue;
                        }
                        if app.settings.shortcuts.terminal_commands.matches(&key) {
                            app.open_terminal_commands_modal();
                            continue;
                        }
                        if app.settings.shortcuts.toggle_term_maximize.matches(&key) {
                            app.toggle_term_maximize();
                            continue;
                        }
                    }

                    // 4. Controls for the active panel
                    match app.focus {
                        Focus::Files => {
                            if app.settings.shortcuts.open_folder.matches(&key) {
                                app.open_repo_folder();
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
                                    _ => {}
                                }
                            }
                        }
                        Focus::Diff => {
                            if app.settings.shortcuts.open_folder.matches(&key) {
                                app.open_repo_folder();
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
                                    KeyCode::Char('o')
                                        if !key.modifiers.intersects(
                                            KeyModifiers::CONTROL | KeyModifiers::ALT,
                                        ) =>
                                    {
                                        app.open_selected_file_in_app();
                                    }
                                    KeyCode::Char('w') => app.toggle_diff_wrap(),
                                    KeyCode::Char('r') => app.request_git_refresh(),
                                    _ => {}
                                }
                            }
                        }
                        Focus::Term => {
                            main_pty.write_key(&key);
                        }
                        Focus::RemoteTerm => {
                            if let Some(ref mut pty) = remote_pty {
                                pty.write_key(&key);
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
                                    RemoteTermState::EnteringHost => match key.code {
                                        KeyCode::Esc => {
                                            app.remote_term_state = RemoteTermState::Selecting;
                                        }
                                        KeyCode::Enter => {
                                            let target = app.remote_custom_host.trim().to_string();
                                            if !target.is_empty() {
                                                app.remote_pending_connect = Some(target);
                                            }
                                        }
                                        KeyCode::Backspace => {
                                            app.remote_custom_host.pop();
                                        }
                                        KeyCode::Char(c)
                                            if !key.modifiers.intersects(
                                                KeyModifiers::CONTROL | KeyModifiers::ALT,
                                            ) =>
                                        {
                                            app.remote_custom_host.push(c);
                                        }
                                        _ => {}
                                    },
                                    RemoteTermState::Selecting => {
                                        if key.code == KeyCode::Esc && app.remote_error.is_some() {
                                            app.remote_error = None;
                                        } else {
                                            let total = app.remote_hosts.len() + 2;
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
                                    RemoteTermState::Connected { .. } | RemoteTermState::Local => {}
                                }
                            }
                        }
                        Focus::Agent => {
                            if let Some(ref mut pty) = agent_pty {
                                pty.write_key(&key);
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
                                    match key.code {
                                        KeyCode::Down | KeyCode::Char('k') => {
                                            app.agent_selected_launcher =
                                                cycle_index(app.agent_selected_launcher, len, true);
                                        }
                                        KeyCode::Up | KeyCode::Char('j') => {
                                            app.agent_selected_launcher =
                                                cycle_index(app.agent_selected_launcher, len, false);
                                        }
                                        KeyCode::Enter => {
                                            let vis_idx = app.agent_selected_launcher.min(len - 1);
                                            let real_idx = active[vis_idx].0;
                                            app.request_launch_agent(real_idx);
                                        }
                                        KeyCode::Char('n') => {
                                            let vis_idx = app.agent_selected_launcher.min(len - 1);
                                            let real_idx = active[vis_idx].0;
                                            app.request_launch_agent_with_resume(
                                                real_idx,
                                                Some(false),
                                            );
                                        }
                                        KeyCode::Char('r') => {
                                            let vis_idx = app.agent_selected_launcher.min(len - 1);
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
                                        _ => {}
                                    }
                                }
                            }
                        }
                        Focus::AgentQueue => app.handle_agent_queue_key(&key),
                        Focus::History => match key.code {
                            KeyCode::Char('r') => app.request_git_refresh(),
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
                            KeyCode::PageUp => {
                                let step = (app.history_viewport_height as usize).max(1);
                                app.select_history(app.selected_history.saturating_sub(step));
                            }
                            KeyCode::PageDown => {
                                let step = (app.history_viewport_height as usize).max(1);
                                app.select_history(app.selected_history + step);
                            }
                            _ => {}
                        },
                    }
                }
                Event::Paste(text) => {
                    needs_redraw = true;
                    if let Some(ref mut modal) = app.tag_modal {
                        let sanitized: String =
                            text.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
                        match modal.active_field {
                            TagModalField::Name => modal.tag_name.push_str(sanitized.trim()),
                            TagModalField::Message => modal.tag_message.push_str(&sanitized),
                        }
                        app.editor_cursor_blink = std::time::Instant::now();
                    } else if app.focus == Focus::AgentQueue && app.agent_queue_editing.is_some() {
                        let sanitized: String = text
                            .chars()
                            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
                            .collect();
                        let cursor = app.agent_queue_cursor.min(app.agent_queue_input.len());
                        app.agent_queue_input.insert_str(cursor, &sanitized);
                        app.agent_queue_cursor = cursor + sanitized.len();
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

    drop(_cleanup_guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AgentLauncher, AgentPanelPosition, App, CommitLocation, DiffStats, EditorPrompt, FileEntry,
        FileStatus, Focus, FolderOpenSpec, OPEN_FOLDER_PALETTE_LABEL, PALETTE_ITEMS, PaletteAction,
        ParentDiffStats, Settings, ShortcutsConfig, Theme, WorktreeEntry, WorktreeModalMode,
        WorktreeModalState, build_external_terminal_spec, build_new_instance_spec,
        build_open_file_spec, build_open_folder_spec, commit_web_url_from_remote,
        commit_web_url_from_remote_with_resolver, compute_parent_diff_stats,
        compute_repo_diff_stats, editor_gutter_width, ensure_editor_cursor_visible,
        expand_folder_command_template, files_open_button_label, files_panel_rows,
        files_summary_line, filtered_palette_items, find_next_match, format_diff_line,
        format_diff_lines, format_git_time, format_history_line, format_history_status,
        format_palette_item_line, get_git_history_from_repo, highlight_editor_line,
        is_relevant_git_event, is_relevant_path, is_worktree_dirty, line_col_from_offset,
        max_vertical_scroll, next_char_boundary, normalize_path, offset_from_line_col,
        parent_summary_line, parse_color, parse_worktree_list_porcelain, prev_char_boundary,
        resolve_commit_web_url, resolve_repo_root, resolve_repo_web_url, revert_all_in_repo,
        revert_file_in_repo, spawn_open_folder,
    };
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use git2::{IndexAddOption, Repository, Signature, Status};
    use notify::Event;
    use notify::event::{AccessKind, CreateKind, EventKind};
    use ratatui::layout::Rect;
    use ratatui::style::Color;
    use std::path::{Path, PathBuf};

    fn test_app() -> App {
        App {
            files: Vec::new(),
            files_diff_stats: DiffStats::default(),
            parent_diff_stats: None,
            selected_file: 0,
            files_list_state: ratatui::widgets::ListState::default(),
            diff_lines: Vec::new(),
            history: Vec::new(),
            selected_history: 0,
            history_list_state: ratatui::widgets::ListState::default(),
            history_limit: 25,
            history_has_more: false,
            history_branch_only: false,
            history_branch_commit_count: 0,
            focus: Focus::Term,
            status_msg: String::new(),
            commit_popup: false,
            commit_msg: String::new(),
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
            pending_worktree_cd: None,
            pending_terminal_cd: None,
            pending_worktree_refresh: None,
            editing_file: None,
            editor_buf: String::new(),
            editor_orig_buf: String::new(),
            editor_validation_errors: Vec::new(),
            editor_cursor: 0,
            editor_scroll: (0, 0),
            editor_prompt: EditorPrompt::None,
            editor_prompt_input: String::new(),
            editor_search_query: String::new(),
            editor_cursor_blink: std::time::Instant::now(),
            diff_scroll: 0,
            diff_h_scroll: 0,
            diff_wrap: false,
            diff_viewport_height: 0,
            diff_viewport_width: 0,
            history_viewport_height: 0,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            mouse_enabled: true,
            panel_selection: None,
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
            agent_queue_list_state: ratatui::widgets::ListState::default(),
            agent_queue_editing: None,
            agent_queue_input: String::new(),
            agent_queue_cursor: 0,
            agent_queue_pending_send: None,
            terminal_maximized: super::TerminalMaximized::None,
            remote_hosts: Vec::new(),
            remote_selected_host: 0,
            remote_custom_host: String::new(),
            remote_term_state: super::RemoteTermState::Selecting,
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
        assert_eq!(parse_color("yellow").unwrap(), Color::Yellow);
        assert_eq!(parse_color("DarkGray").unwrap(), Color::DarkGray);
        assert_eq!(parse_color("#ff8800").unwrap(), Color::Rgb(255, 136, 0));
        assert_eq!(parse_color("42").unwrap(), Color::Indexed(42));
        assert!(parse_color("notacolor").is_err());
    }

    #[test]
    fn parses_theme_json_and_preserves_terminal_defaults() {
        let json = r##"{
            "accent_color": "#00d7ff",
            "divider_color": "blue"
        }"##;
        let t = Theme::from_json_str(json).unwrap();
        assert_eq!(t.bg_color, Color::Reset);
        assert_eq!(t.fg_color, Color::Reset);
        assert_eq!(t.accent_color, Color::Rgb(0, 215, 255));
        assert_eq!(t.divider_color, Color::Blue);
        assert_eq!(t.palette_color, Color::Cyan);

        let full_json = r##"{
            "bg_color": "#1e1e2e",
            "fg_color": "#cdd6f4"
        }"##;
        let ft = Theme::from_json_str(full_json).unwrap();
        assert_eq!(ft.bg_color, Color::Rgb(30, 30, 46));
        assert_eq!(ft.fg_color, Color::Rgb(205, 214, 244));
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
        assert_eq!(loaded.theme.bg_color, Color::Rgb(17, 17, 27));
        assert_eq!(loaded.theme.fg_color, Color::Reset);
        assert_eq!(loaded.theme.accent_color, Color::Rgb(243, 139, 168));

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
        ensure_editor_cursor_visible(buf, cursor_line5, &mut scroll, viewport, 4);
        assert_eq!(scroll, (3, 0));

        let cursor_line1 = offset_from_line_col(buf, 1, 0, 4);
        ensure_editor_cursor_visible(buf, cursor_line1, &mut scroll, viewport, 4);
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
                { "name": "Antigravity", "command": "agy", "active": false, "auto_resume": false }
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
                },
                AgentLauncher {
                    name: "Antigravity".into(),
                    command: "agy".into(),
                    active: false,
                    auto_resume: false,
                },
            ]
        );
        assert_eq!(s.active_agent_launchers().len(), 1);
        assert_eq!(s.active_agent_launchers()[0].0, 0);

        assert!(Settings::from_json_str(r#"{ "agent_panel_position": "top" }"#).is_err());
        assert!(Settings::from_json_str(r#"{ "agent_launchers": "claude" }"#).is_err());
        assert!(
            Settings::from_json_str(r#"{ "agent_launchers": [{ "name": "OnlyName" }] }"#).is_err()
        );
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
        assert!(Settings::from_json_str(r#"{ "agent_panel_open": "yes" }"#).is_err());

        let updated =
            super::upsert_json_bool(Settings::default_json(), "agent_panel_open", false).unwrap();
        assert!(!Settings::from_json_str(&updated).unwrap().agent_panel_open);

        let added =
            super::upsert_json_bool(r#"{ "tab_size": 4 }"#, "agent_panel_open", false).unwrap();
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
            app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.start_agent_queue_add();
        for c in "second task".chars() {
            app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second task"]);
        assert_eq!(app.agent_queue_selected, 1);

        // Cancel add does not modify queue
        app.start_agent_queue_add();
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second task"]);

        // Edit selected item
        app.start_agent_queue_edit();
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);

        // Move up
        app.move_agent_queue_selected(true);
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        // Reorder via keyboard shortcuts (Shift+Up/Down, Opt/Alt+Up/Down, K/J)
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT));
        assert_eq!(app.agent_queue, vec!["second tass", "first task"]);
        assert_eq!(app.agent_queue_selected, 0);

        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT));
        assert_eq!(app.agent_queue, vec!["first task", "second tass"]);
        assert_eq!(app.agent_queue_selected, 1);

        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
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
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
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
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(app.confirm_agent_queue_delete.is_some());
        assert_eq!(app.agent_queue, vec!["only"]);
        app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
        assert!(app.confirm_agent_queue_delete.is_none());
        assert_eq!(app.agent_queue, vec!["only"]);
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        assert!(app.confirm_agent_queue_delete.is_some());
        app.execute_palette_action(PaletteAction::AgentQueueDeleteConfirm);
        assert!(app.confirm_agent_queue_delete.is_none());
        assert!(app.agent_queue.is_empty());

        app.agent_queue = vec!["a".into(), "b".into()];
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('C'), KeyModifiers::SHIFT));
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        assert!(app.confirm_agent_queue_delete.is_none());
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT));
        assert!(matches!(
            app.confirm_agent_queue_delete,
            Some(super::AgentQueueDeleteTarget::All(2))
        ));
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        app.execute_palette_action(PaletteAction::AgentQueueDeleteCancel);
        assert_eq!(app.agent_queue, vec!["a", "b"]);
        app.execute_palette_action(PaletteAction::AgentQueueClear);
        assert!(matches!(
            app.confirm_agent_queue_delete,
            Some(super::AgentQueueDeleteTarget::All(2))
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
        app.agent_queue_path = super::project_agent_queue_path(&proj_a);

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
            super::load_agent_queue_from_file(&queue_a_file),
            vec!["fix \"quoted\" \\ path\nnext line", "second item"]
        );

        // Reorder persists
        app.move_agent_queue_selected(true);
        assert_eq!(
            super::load_agent_queue_from_file(&queue_a_file),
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
        assert!(super::load_agent_queue_from_file(&queue_a_file).is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn agent_queue_word_navigation() {
        let mut app = test_app();
        app.start_agent_queue_add();
        app.agent_queue_input = "fix src/main.rs now".to_string();
        app.agent_queue_cursor = app.agent_queue_input.len();

        // Alt+Left moves backward by word
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 16); // "now"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 13); // "rs"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 8); // "main"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 4); // "src"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 0); // "fix"

        // Alt+Right / Ctrl+Right / Alt+f moves forward by word
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 3); // after "fix"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_cursor, 7); // after "src"
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 12); // after "main"

        // Ctrl+E / End / Super+Right go to end; Ctrl+A / Home / Super+Left go to start
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_cursor, 0);
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Right, KeyModifiers::SUPER));
        assert_eq!(app.agent_queue_cursor, app.agent_queue_input.len());
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Left, KeyModifiers::SUPER));
        assert_eq!(app.agent_queue_cursor, 0);

        // Word and line deletions (Alt+d, Ctrl+w, Ctrl+k, Ctrl+u)
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT));
        assert_eq!(app.agent_queue_input, " src/main.rs now");
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, " src/main.rs ");
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, " src");
        app.handle_agent_queue_input_key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.agent_queue_input, "");
    }

    #[test]
    fn wrapped_line_count_accounts_for_newlines_and_wrapping() {
        assert_eq!(super::wrapped_line_count("short", 20), 1);
        assert_eq!(super::wrapped_line_count("1234567890", 4), 3);
        assert_eq!(super::wrapped_line_count("line1\n\nline3", 10), 3);
    }

    #[cfg(not(windows))]
    #[test]
    fn nonexistent_agent_command_reports_failure_and_output() {
        let mut pty = super::PtySession::spawn(Some("micro_ide_nonexistent_cmd_99999"), (24, 80))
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
        let merged = super::merge_missing_default_settings(old, Settings::default_json())
            .expect("missing keys should be added");
        let parsed = Settings::from_json_str(&merged).expect("merged JSON should be valid");
        assert_eq!(parsed.theme_path.as_deref(), Some("themes/custom.json"));
        assert_eq!(parsed.tab_size, 4);
        assert_eq!(parsed.agent_launchers, Settings::default().agent_launchers);
        assert!(super::merge_missing_default_settings(&merged, Settings::default_json()).is_none());
    }

    #[test]
    fn cycle_index_wraps_around_in_both_directions() {
        assert_eq!(super::cycle_index(0, 0, true), 0);
        assert_eq!(super::cycle_index(0, 0, false), 0);
        assert_eq!(super::cycle_index(0, 1, true), 0);
        assert_eq!(super::cycle_index(0, 1, false), 0);
        assert_eq!(super::cycle_index(0, 3, true), 1);
        assert_eq!(super::cycle_index(2, 3, true), 0);
        assert_eq!(super::cycle_index(0, 3, false), 2);
        assert_eq!(super::cycle_index(2, 3, false), 1);
    }

    #[test]
    fn file_status_maps_git2_flags_to_badges_and_colors() {
        let theme = Theme::default();

        assert_eq!(FileStatus::from_git2(Status::WT_NEW), FileStatus::New);
        assert_eq!(FileStatus::from_git2(Status::INDEX_NEW), FileStatus::New);
        assert_eq!(FileStatus::New.badge(), "A");
        assert_eq!(FileStatus::New.color(&theme), theme.diff_add_color);

        assert_eq!(
            FileStatus::from_git2(Status::WT_MODIFIED),
            FileStatus::Modified
        );
        assert_eq!(
            FileStatus::from_git2(Status::INDEX_MODIFIED),
            FileStatus::Modified
        );
        assert_eq!(FileStatus::Modified.badge(), "M");
        assert_eq!(FileStatus::Modified.color(&theme), theme.accent_color);

        assert_eq!(
            FileStatus::from_git2(Status::WT_DELETED),
            FileStatus::Deleted
        );
        assert_eq!(
            FileStatus::from_git2(Status::INDEX_DELETED),
            FileStatus::Deleted
        );
        assert_eq!(FileStatus::Deleted.badge(), "D");
        assert_eq!(FileStatus::Deleted.color(&theme), theme.diff_del_color);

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

        app.editor_goto_line(3, viewport);
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (2, 0)
        );
        app.editor_goto_line(99, viewport);
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (3, 0)
        );

        app.editor_cursor = 0;
        app.editor_search_query = "alpha".into();
        assert!(app.editor_find_next(false, viewport));
        assert_eq!(app.editor_cursor, 0);

        assert!(app.editor_find_next(true, viewport));
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (1, 5)
        );

        assert!(app.editor_find_next(true, viewport));
        assert_eq!(
            line_col_from_offset(&app.editor_buf, app.editor_cursor, 4),
            (3, 0)
        );

        assert!(app.editor_find_next(true, viewport));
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

        let escaped_cfg = Settings::from_json_str(
            r#"{ "open_folder_command": "open -a \"Visual Studio Code\" ." }"#,
        )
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
            let file_spec_custom =
                build_open_file_spec(Some("code ."), root, Path::new("src/main.rs"));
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
        assert_eq!(empty.spans[0].style.fg, Some(theme.status_color));
        assert_eq!(empty.spans[2].style.fg, Some(theme.muted_color));
        assert_eq!(empty.spans[4].style.fg, Some(theme.muted_color));

        let single_add = files_summary_line(
            1,
            DiffStats {
                insertions: 7,
                deletions: 0,
            },
            &theme,
        );
        assert_eq!(single_add.to_string(), "  1 file · +7 -0");
        assert_eq!(single_add.spans[0].style.fg, Some(theme.status_color));
        assert_eq!(single_add.spans[2].style.fg, Some(theme.diff_add_color));
        assert_eq!(single_add.spans[4].style.fg, Some(theme.muted_color));

        let mixed = files_summary_line(
            3,
            DiffStats {
                insertions: 120,
                deletions: 45,
            },
            &theme,
        );
        assert_eq!(mixed.to_string(), "  3 files · +120 -45");
        assert_eq!(mixed.spans[0].style.fg, Some(theme.status_color));
        assert_eq!(mixed.spans[2].style.fg, Some(theme.diff_add_color));
        assert_eq!(mixed.spans[4].style.fg, Some(theme.diff_del_color));
    }

    #[test]
    fn files_panel_rows_reserves_summary_row_when_tall_enough() {
        let (header, parent, local, body) = files_panel_rows(Rect::new(2, 4, 30, 8), false);
        assert_eq!(header, Rect::new(2, 4, 30, 1));
        assert_eq!(parent, None);
        assert_eq!(local, Some(Rect::new(2, 5, 30, 1)));
        assert_eq!(body, Rect::new(2, 6, 30, 6));

        let (header_pr, parent_pr, local_pr, body_pr) =
            files_panel_rows(Rect::new(2, 4, 30, 8), true);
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
        assert_eq!(line_empty.spans[0].style.fg, Some(theme.status_color));
        assert_eq!(line_empty.spans[2].style.fg, Some(theme.muted_color));
        assert_eq!(line_empty.spans[4].style.fg, Some(theme.muted_color));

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
        assert_eq!(line_active.spans[0].style.fg, Some(theme.status_color));
        assert_eq!(line_active.spans[2].style.fg, Some(theme.diff_add_color));
        assert_eq!(line_active.spans[4].style.fg, Some(theme.diff_del_color));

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
        let dir =
            std::env::temp_dir().join(format!("micro-ide-git-diff-test-{}", std::process::id()));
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
        let line_text = |lines: &[ratatui::text::Line<'_>]| -> String {
            lines
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        // Unstaged modification
        std::fs::write(dir.join("file.txt"), "line1\nunstaged\n").unwrap();
        let unstaged = line_text(&super::compute_git_diff(&repo, &settings, Some("file.txt")));
        assert!(unstaged.contains("+unstaged"), "got: {unstaged}");

        // Staged modification (index == workdir, HEAD != index)
        {
            let mut idx = repo.index().unwrap();
            idx.add_path(std::path::Path::new("file.txt")).unwrap();
            idx.write().unwrap();
        }
        let staged = line_text(&super::compute_git_diff(&repo, &settings, Some("file.txt")));
        assert!(staged.contains("+unstaged"), "got: {staged}");

        // Untracked file
        std::fs::write(dir.join("new.txt"), "hello\n").unwrap();
        let untracked = line_text(&super::compute_git_diff(&repo, &settings, Some("new.txt")));
        assert!(untracked.contains("+hello"), "got: {untracked}");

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
        assert_eq!(ctx.spans[0].content.as_ref(), "  10   12 │ ");
        assert_eq!(ctx.spans[0].style.fg, Some(theme.muted_color));
        assert_eq!(ctx.spans[1].content.as_ref(), " unchanged");
        assert_eq!(ctx.spans[1].style.fg, Some(Color::Reset));

        let add = format_diff_line('+', None, Some(13), "\tadded", 4, &theme).unwrap();
        assert_eq!(add.spans[0].content.as_ref(), "       13 │ ");
        assert_eq!(add.spans[1].content.as_ref(), "+    added");
        assert_eq!(add.spans[1].style.fg, Some(theme.diff_add_color));

        let del = format_diff_line('-', Some(11), None, "removed", 2, &theme).unwrap();
        assert_eq!(del.spans[0].content.as_ref(), "  11      │ ");
        assert_eq!(del.spans[1].content.as_ref(), "-removed");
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
            hdr.spans[0].content.as_ref(),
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
        assert_eq!(hdr_no_ctx.spans[0].content.as_ref(), "─────────");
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
            lines[0].spans[0].content.as_ref(),
            "─────────── │ fn big_file()"
        );
        assert_eq!(lines[1].spans[0].content.as_ref(), " 9999  9999 │ ");
        assert_eq!(lines[2].spans[0].content.as_ref(), "10000       │ ");
        assert_eq!(lines[3].spans[0].content.as_ref(), "      10000 │ ");
        assert_eq!(lines[4].spans[0].content.as_ref(), "      10001 │ ");
    }

    #[test]
    fn diff_scroll_clamps_to_last_visible_line() {
        assert_eq!(max_vertical_scroll(0, 10), 0);
        assert_eq!(max_vertical_scroll(8, 10), 0);
        assert_eq!(max_vertical_scroll(10, 10), 0);
        assert_eq!(max_vertical_scroll(25, 10), 15);

        let mut app = test_app();
        app.diff_lines = (0..20)
            .map(|i| ratatui::text::Line::from(format!("line {i}")))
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
            ratatui::text::Line::from("short"),
            ratatui::text::Line::from("012345678901234567890123456789"), // 30 chars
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
        app.diff_lines = vec![ratatui::text::Line::from("01234567890123456789")];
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
        assert_eq!(super::diff_panel_title(false, false), "GIT DIFF");
        assert_eq!(super::diff_panel_title(false, true), "GIT DIFF [wrap]");
        assert_eq!(super::diff_panel_title(true, false), "GIT DIFF [ignore-ws]");
        assert_eq!(
            super::diff_panel_title(true, true),
            "GIT DIFF [ignore-ws, wrap]"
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

        let combo =
            format_palette_item_line("Editor: Find Next", "F3, Ctrl+N", 40, Color::DarkGray);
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
        assert_eq!(cfg.push.display, format!("{}+P", super::ALT_MOD_LABEL));
        assert_eq!(cfg.pull.display, format!("{}+L", super::ALT_MOD_LABEL));
        assert_eq!(cfg.focus_files.display, "F3");
        assert_eq!(cfg.quit.display, "");

        // Mod+P matches both Ctrl+P and Super+P.
        assert!(
            cfg.palette
                .matches(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL))
        );
        assert!(
            cfg.palette
                .matches(&KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SUPER))
        );
        assert!(
            !cfg.palette
                .matches(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::ALT))
        );

        // Unbound shortcut never matches.
        assert!(
            !cfg.quit
                .matches(&KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL))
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
            format!("{}+C, F10", super::ALT_MOD_LABEL)
        );
        assert_eq!(linux_cfg.push.display, "F11");
        assert!(
            linux_cfg
                .commit
                .matches(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::ALT))
        );
        assert!(
            linux_cfg
                .commit
                .matches(&KeyEvent::new(KeyCode::F(10), KeyModifiers::NONE))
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

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::RemoteTerm);

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Files);

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::History);

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Diff);

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Agent);
        assert!(app.agent_panel_open);

        app.agent_panel_open = false;
        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(7), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::AgentQueue);
        assert!(app.agent_panel_open);

        assert!(
            app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE))
        );
        assert_eq!(app.focus, Focus::Term);
    }

    #[test]
    fn directional_and_alt_jk_focus_navigation_and_palette_actions() {
        let mut app = test_app();
        assert_eq!(
            app.settings.shortcuts.focus_prev.display,
            format!("{}+J", super::ALT_MOD_LABEL)
        );
        assert_eq!(
            app.settings.shortcuts.focus_next.display,
            format!("{}+K", super::ALT_MOD_LABEL)
        );
        assert_eq!(app.settings.shortcuts.focus_agent_queue.display, "F7");
        assert_eq!(app.settings.shortcuts.toggle_mouse.display, "");

        // Alt+arrow keys are never bound to global focus so PTY apps receive Option/Alt+arrow word motions.
        assert!(
            !app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::Left, KeyModifiers::ALT))
        );
        assert!(
            !app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::Right, KeyModifiers::ALT))
        );
        assert!(!app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::Up, KeyModifiers::ALT)));
        assert!(
            !app.handle_global_focus_shortcut(&KeyEvent::new(KeyCode::Down, KeyModifiers::ALT))
        );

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
        let parsed_default =
            ShortcutsConfig::from_json_val(ShortcutsConfig::default_json()).unwrap();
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

        let bar = super::format_status_bar_right(
            &settings.shortcuts,
            &settings.theme,
            Focus::Diff,
            false,
            false,
            false,
        );
        let rendered: String = bar.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(rendered.contains(&format!("{}+Space Palette", super::ALT_MOD_LABEL)));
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
        let dir =
            std::env::temp_dir().join(format!("micro-ide-history-test-{}", std::process::id()));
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
        assert_eq!(local_line.spans[0].style.fg, Some(theme.accent_color));
        assert_eq!(local_line.spans[1].content.as_ref(), "local only commit");
        assert_eq!(local_line.spans[1].style.fg, Some(theme.fg_color));

        let inherited_entry = all_feat_entries
            .iter()
            .find(|e| e.summary == "base commit")
            .unwrap();
        let inherited_line = format_history_line(inherited_entry, &theme);
        assert_eq!(inherited_line.spans[0].content.as_ref(), "  ");
        assert_eq!(inherited_line.spans[1].style.fg, Some(theme.status_color));

        let remote_line = format_history_line(remote_entry, &theme);
        assert_eq!(remote_line.spans[0].content.as_ref(), "↓ ");
        assert_eq!(remote_line.spans[0].style.fg, Some(theme.diff_hunk_color));
        assert_eq!(remote_line.spans[1].content.as_ref(), "remote only commit");

        let both_line = format_history_line(both_entry, &theme);
        assert_eq!(both_line.spans[0].content.as_ref(), "✓ ");
        assert_eq!(both_line.spans[0].style.fg, Some(theme.diff_add_color));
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
            commit_web_url_from_remote_with_resolver(
                "git@work-bb:team/repo.git",
                "abc1234",
                |host| (host == "work-bb").then(|| "bitbucket.org".to_string())
            )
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
        let entry = super::HistoryEntry {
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
        let lines = super::format_history_selected_lines(&entry, &theme, 22, true);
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

        let row_map = super::build_list_row_to_item_map(&heights, state.offset(), 5);
        assert_eq!(row_map.len(), 5);
        assert_eq!(row_map.last().copied(), Some(4));
        assert!(state.offset() > 0);
    }

    #[test]
    fn revert_file_and_revert_all_discard_tracked_staged_and_untracked_changes() {
        let dir =
            std::env::temp_dir().join(format!("micro-ide-revert-test-{}", std::process::id()));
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
        super::reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Soft).unwrap();
        assert_eq!(repo.head().unwrap().target().unwrap(), c1);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v2\n");
        let status = repo.status_file(Path::new("a.txt")).unwrap();
        assert!(status.contains(Status::INDEX_MODIFIED));

        // Hard reset to c1: working tree & index are restored to v1
        super::reset_to_commit_in_repo(&repo, &c1.to_string(), git2::ResetType::Hard).unwrap();
        assert_eq!(repo.head().unwrap().target().unwrap(), c1);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "v1\n");
        assert!(repo.statuses(None).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_reset_palette_and_confirm_state() {
        let mut app = test_app();
        app.focus = Focus::History;

        app.request_history_reset(super::HistoryResetMode::Soft);
        assert!(app.confirm_history_reset.is_none());
        assert_eq!(app.status_msg, "No commit selected");

        app.history.push(super::HistoryEntry {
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
            Some(super::HistoryResetTarget {
                hash: "1234567890abcdef".to_string(),
                summary: "test commit".to_string(),
                mode: super::HistoryResetMode::Soft,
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
            Some(super::HistoryResetMode::Hard)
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

        // Failed outcome keeps ConfirmDelete open and surfaces the error.
        let mut app = test_app();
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
        app.apply_worktree_delete_outcome(super::WorktreeDeleteOutcome::Failed {
            error: "dirty worktree".into(),
        });
        let modal = app.worktree_modal.as_ref().unwrap();
        assert!(matches!(
            modal.mode,
            WorktreeModalMode::ConfirmDelete { .. }
        ));
        assert_eq!(modal.error.as_deref(), Some("dirty worktree"));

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
        app.apply_worktree_delete_outcome(super::WorktreeDeleteOutcome::RemovedBranchFailed {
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
        tx.send(super::WorktreeDeleteOutcome::Removed {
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
        tx.send(super::WorktreeListUpdate::Entries(Ok(vec![
            wt1.clone(),
            wt2.clone(),
        ])))
        .unwrap();
        tx.send(super::WorktreeListUpdate::DirtyFlags(vec![(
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
        let files_entries = app.context_palette_entries();
        assert_eq!(files_entries[0].action, PaletteAction::EditSelected);
        assert_eq!(files_entries[1].action, PaletteAction::OpenSelectedInApp);
        assert_eq!(files_entries[2].action, PaletteAction::OpenFolder);
        assert_eq!(files_entries[3].action, PaletteAction::RevertSelectedFile);
        assert_eq!(files_entries[4].action, PaletteAction::RevertAllChanges);
        assert_eq!(files_entries.len(), PALETTE_ITEMS.len());

        app.focus = Focus::History;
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
        assert_eq!(history_entries[3].action, PaletteAction::GitRefresh);
        assert_eq!(history_entries[4].action, PaletteAction::OpenRepoInBrowser);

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
        assert_eq!(agent_entries[3].action, PaletteAction::StopAgent);
    }

    #[test]
    fn palette_hides_non_contextual_panel_shortcuts() {
        let mut app = test_app();
        let shortcut_for = |entries: &[super::PaletteEntry], action: PaletteAction| -> String {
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
            "r"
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
        assert_eq!(super::push_git_args(false), &["push"]);
        assert_eq!(super::push_git_args(true), &["push", "--force-with-lease"]);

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
        let hosts = super::parse_ssh_config_str(cfg);
        assert_eq!(
            hosts,
            vec![
                super::SshHostEntry {
                    alias: "prod-api".into(),
                    detail: Some("deploy@10.0.0.5".into()),
                },
                super::SshHostEntry {
                    alias: "staging".into(),
                    detail: Some("bast.example.com".into()),
                },
                super::SshHostEntry {
                    alias: "bastion".into(),
                    detail: Some("bast.example.com".into()),
                },
            ]
        );
    }

    #[test]
    fn terminal_maximize_toggles_and_restores_on_focus() {
        let mut app = test_app();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Maximizing when focused on Term maximizes Local (minimizing Remote)
        app.focus = Focus::Term;
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);

        // Alt+K / Alt+J (focus_next / focus_prev) skip minimized RemoteTerm
        app.focus_next();
        assert_eq!(app.focus, Focus::Files);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);
        app.focus_prev();
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Local);

        // With agent panel open, focus_next / focus_prev also skip minimized RemoteTerm
        app.agent_panel_open = true;
        app.focus_next();
        assert_eq!(app.focus, Focus::Agent);
        app.focus_prev();
        assert_eq!(app.focus, Focus::Term);
        app.agent_panel_open = false;

        // Focusing RemoteTerm directly auto-restores split
        app.focus_remote_term();
        assert_eq!(app.focus, Focus::RemoteTerm);
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);

        // Maximizing when focused on RemoteTerm maximizes Remote
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::Remote);

        // Toggling again restores 50/50 split
        app.toggle_term_maximize();
        assert_eq!(app.terminal_maximized, super::TerminalMaximized::None);
    }

    #[test]
    fn persists_and_loads_terminal_maximized_and_agent_panel_position() {
        assert_eq!(
            Settings::from_json_str(Settings::default_json())
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::None
        );
        assert_eq!(
            Settings::from_json_str(r#"{ "terminal_maximized": "local" }"#)
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::Local
        );
        assert_eq!(
            Settings::from_json_str(r#"{ "terminal_maximized": "remote" }"#)
                .unwrap()
                .terminal_maximized,
            super::TerminalMaximized::Remote
        );
        assert!(Settings::from_json_str(r#"{ "terminal_maximized": "both" }"#).is_err());

        let tmp =
            std::env::temp_dir().join(format!("micro_ide_layout_persist_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let settings_path = tmp.join("settings.json");
        std::fs::write(&settings_path, Settings::default_json()).unwrap();

        let mut app = test_app();
        app.settings_path = settings_path.clone();

        app.focus = Focus::Term;
        app.toggle_term_maximize();
        app.toggle_agent_position();

        let (reloaded, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(reloaded.terminal_maximized, super::TerminalMaximized::Local);
        assert_eq!(reloaded.agent_panel_position, AgentPanelPosition::Left);

        app.focus_remote_term();
        let (reloaded_after_focus, _) = Settings::load_from_file(&settings_path).unwrap();
        assert_eq!(
            reloaded_after_focus.terminal_maximized,
            super::TerminalMaximized::None
        );

        let _ = std::fs::remove_dir_all(&tmp);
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
            super::TerminalCommand {
                name: "Status".into(),
                command: "git status".into(),
            },
            super::TerminalCommand {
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
            super::TerminalCommand {
                name: "Status".into(),
                command: "git status".into(),
            },
            super::TerminalCommand {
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
            modal.mode = super::TerminalCommandsModalMode::Form {
                editing_index: None,
                command: "npm run dev".into(),
                alias: String::new(),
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
            super::TerminalCommandsModalMode::Form {
                editing_index: Some(0),
                ref alias,
                ..
            } if alias.is_empty()
        ));
        if let Some(ref mut modal) = app.terminal_commands_modal {
            modal.mode = super::TerminalCommandsModalMode::Form {
                editing_index: Some(0),
                command: "cargo build --release".into(),
                alias: "Build".into(),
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
            super::TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
        ));
        assert_eq!(app.settings.terminal_commands.len(), 1);
        app.execute_palette_action(PaletteAction::TerminalCommandCancelSubmode);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::List
        ));
        assert_eq!(app.settings.terminal_commands.len(), 1);

        app.execute_palette_action(PaletteAction::TerminalCommandDeleteSelected);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::ConfirmDelete { index: 0, .. }
        ));
        app.execute_palette_action(PaletteAction::TerminalCommandConfirmDelete);
        assert!(matches!(
            app.terminal_commands_modal.as_ref().unwrap().mode,
            super::TerminalCommandsModalMode::List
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
            super::TerminalCommand {
                name: "First".into(),
                command: "echo 1".into(),
            },
            super::TerminalCommand {
                name: "Second".into(),
                command: "echo 2".into(),
            },
            super::TerminalCommand {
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

        let updated = super::upsert_json_value(
            raw,
            "projects",
            "[\n    \"/tmp/alpha\",\n    \"/tmp/delta\"\n  ]",
        )
        .unwrap();
        let reparsed = Settings::from_json_str(&updated).unwrap();
        assert_eq!(reparsed.projects, vec!["/tmp/alpha", "/tmp/delta"]);
        assert_eq!(reparsed.last_project.as_deref(), Some("/tmp/gamma"));

        let updated_last = super::upsert_json_value(&updated, "last_project", "null").unwrap();
        let reparsed2 = Settings::from_json_str(&updated_last).unwrap();
        assert_eq!(reparsed2.last_project, None);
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
        assert_eq!(modal.entries[0].path, super::normalize_path(&dir_last));
        assert_eq!(modal.entries[1].path, super::normalize_path(&dir_new));
        assert_eq!(modal.entries[2].path, super::normalize_path(&dir_old));

        // Text filtering matches name or path case-insensitively
        let mut filtered_modal = modal.clone();
        filtered_modal.query = "ZETA".to_string();
        let filtered = super::filtered_project_entries(&filtered_modal);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].path, super::normalize_path(&dir_new));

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
                super::escape_json_string(&project_a.to_string_lossy()),
                super::escape_json_string(&project_a.to_string_lossy()),
            ),
        )
        .unwrap();
        std::fs::write(
            &global_settings,
            format!(
                r#"{{ "tab_size": 2, "projects": [{}], "last_project": null }}"#,
                super::escape_json_string(&project_b.to_string_lossy()),
            ),
        )
        .unwrap();

        let (loaded, _) =
            super::load_settings_with_global_projects(&local_settings, &global_settings).unwrap();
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
                .any(|p| super::paths_refer_to_same_dir(Path::new(p), &project_a))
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
            super::ProjectModalMode::ConfirmDelete { .. }
        ));
        assert_eq!(app.settings.projects.len(), 1);
        app.execute_palette_action(PaletteAction::ProjectCancelSubmode);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::List
        ));
        assert_eq!(app.settings.projects.len(), 1);

        app.execute_palette_action(PaletteAction::ProjectDeleteSelected);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::ConfirmDelete { .. }
        ));
        app.execute_palette_action(PaletteAction::ProjectConfirmDelete);
        assert!(matches!(
            app.project_modal.as_ref().unwrap().mode,
            super::ProjectModalMode::List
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
        assert!(super::paths_refer_to_same_dir(
            Path::new(&app.settings.projects[0]),
            &term_dir
        ));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn settings_palette_offers_global_and_local_editors() {
        assert!(
            super::PALETTE_ITEMS
                .iter()
                .any(|i| i.action == PaletteAction::EditSettingsGlobal)
        );
        assert!(
            super::PALETTE_ITEMS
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
            super::format_git_spawn_error("Error", &not_found),
            "git CLI is not installed"
        );

        let perm = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            super::format_git_spawn_error("Error", &perm),
            "Error: denied"
        );
    }

    #[test]
    fn write_key_forwards_shift_tab_as_backtab_escape() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut buf = Vec::new();
        super::write_key_to_writer(
            &mut buf,
            &KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        );
        assert_eq!(buf, b"\x1b[Z");

        buf.clear();
        super::write_key_to_writer(&mut buf, &KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT));
        assert_eq!(buf, b"\x1b[Z");

        buf.clear();
        super::write_key_to_writer(&mut buf, &KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(buf, b"\t");
    }

    #[test]
    fn write_key_forwards_ctrl_alt_and_modified_navigation_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let encode = |code, mods| {
            let mut buf = Vec::new();
            super::write_key_to_writer(&mut buf, &KeyEvent::new(code, mods));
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
            super::write_key_to_writer_with_mode(&mut buf, &KeyEvent::new(code, mods), true);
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
        let mut detector = super::StandaloneBelDetector::default();

        // OSC title updates (e.g. Claude spinner) terminated with BEL must not trigger.
        assert!(!detector.feed(b"\x1b]0;\xe2\xa0\x8b Thinking...\x07"));
        assert!(
            !detector.feed(b"\x1b]2;Working\x07\x1b]8;;https://example.com\x07link\x1b]8;;\x07")
        );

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
        let base =
            std::env::temp_dir().join(format!("micro_ide_folder_diff_{}", std::process::id()));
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
        let mut pty = super::PtySession::spawn_in_dir(Some("sleep 5"), (24, 80), Some(&dir))
            .expect("spawn_in_dir should succeed");
        let observed = pty.current_cwd().expect("current_cwd should resolve");
        assert!(
            super::paths_refer_to_same_dir(&observed, &dir),
            "expected {}, got {}",
            dir.display(),
            observed.display()
        );
        pty.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_terminal_cwd_refreshes_panels_on_repo_change() {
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
        assert!(super::paths_refer_to_same_dir(
            app.local_term_cwd.as_deref().unwrap(),
            &repo_a.join("sub")
        ));

        // Moving to a different repo updates cwd and refreshes files/panels
        assert!(app.sync_terminal_cwd(repo_b.clone()));
        assert!(super::paths_refer_to_same_dir(
            &std::env::current_dir().unwrap(),
            &repo_b
        ));
        let start = std::time::Instant::now();
        while app.pending_git_refresh.is_some()
            && start.elapsed() < std::time::Duration::from_secs(5)
        {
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
    fn sync_output_buffer_batches_frames_across_split_chunks() {
        let mut sync = super::SyncOutputBuffer::new();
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
        let mut parser = vt100::Parser::new(5, 20, 0);
        let raw = b"> /\x1b[s\r\n  /help\r\n  /clear\x1b[uc";
        let norm = super::normalize_vt100_sequences(raw);
        parser.process(&norm);
        assert_eq!(parser.screen().contents().lines().next(), Some("> /c"));
        assert_eq!(parser.screen().cursor_position(), (0, 4));
    }

    #[test]
    fn normalize_vt100_sequences_handles_colon_truecolor_underline_and_underline_color() {
        let mut parser = vt100::Parser::new(3, 30, 0);
        // Colon-separated truecolor fg+bg + curly underline, then underline color 58;2;0;128;255
        // (which without normalization would trigger dim=2 and reset=0 in vt100 0.16), then 4:0.
        let raw = b"\x1b[38:2::100:150:200;48:2::20:30:40;4:3mA\x1b[58;2;0;128;255mB\x1b[4:0;59mC";
        let norm = super::normalize_vt100_sequences(raw);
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
            super::normalize_vt100_sequences(plain),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn rgb_to_xterm256_quantizes_colors_and_buffer() {
        assert_eq!(super::rgb_to_xterm256(0, 0, 0), 16);
        assert_eq!(super::rgb_to_xterm256(255, 255, 255), 231);
        assert_eq!(super::rgb_to_xterm256(255, 0, 0), 196);
        assert_eq!(super::rgb_to_xterm256(128, 128, 128), 244);

        let mut buf = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
        buf[(0, 0)].fg = Color::Rgb(255, 0, 0);
        buf[(0, 0)].bg = Color::Rgb(0, 0, 0);
        buf[(1, 0)].fg = Color::Indexed(33);
        super::quantize_buffer_rgb_to_256(&mut buf);
        assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
        assert_eq!(buf[(0, 0)].bg, Color::Indexed(16));
        assert_eq!(buf[(1, 0)].fg, Color::Indexed(33));
    }

    #[test]
    fn normalize_vt100_sequences_maps_ecma48_cursor_aliases() {
        let mut parser = vt100::Parser::new(4, 30, 0);
        // Write "auto mode", then use HPA (`) + EL (K) to replace the line, and HVP (f) to move.
        let raw = b"auto mode\x1b[1`\x1b[2Kplan mode\x1b[2;3fhi\x1b[2e\x1b[1k\x1b[4a\x1b[2j!";
        let norm = super::normalize_vt100_sequences(raw);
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
        let mut parser = vt100::Parser::new(4, 30, 0);
        // Write 23 chars (cursor at col 23), then CBT 3 (\x1b[3Z) -> 23 -> 16 -> 8 -> 0.
        super::process_vt100_bytes(&mut parser, b"> ok esto es una preuba\x1b[3Z");
        assert_eq!(parser.screen().cursor_position(), (0, 0));

        // CHT 2 (\x1b[2I) from col 0 -> col 16, then CBT 1 (\x1b[Z) -> col 8.
        super::process_vt100_bytes(&mut parser, b"\x1b[2I");
        assert_eq!(parser.screen().cursor_position(), (0, 16));
        super::process_vt100_bytes(&mut parser, b"\x1b[Z");
        assert_eq!(parser.screen().cursor_position(), (0, 8));

        // CHT from col 20 clamps at last column (29).
        super::process_vt100_bytes(&mut parser, b"\x1b[21G\x1b[5I");
        assert_eq!(parser.screen().cursor_position(), (0, 29));
    }

    #[test]
    fn process_vt100_bytes_emulates_irm_insert_mode_for_nano() {
        let mut parser = vt100::Parser::new(4, 30, 0);
        let mut state = super::Vt100StreamState::default();

        // Initial text on row 0: "hola mundo"
        super::process_vt100_bytes_with_state(&mut parser, &mut state, b"hola mundo");
        // Move cursor to col 5 ("m") and insert "gran " using IRM (\x1b[4h ... \x1b[4l) like nano.
        super::process_vt100_bytes_with_state(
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
        super::process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[1;1H\x1b[4h");
        assert!(state.insert_mode);
        super::process_vt100_bytes_with_state(&mut parser, &mut state, "¡".as_bytes());
        super::process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4l");
        assert!(!state.insert_mode);
        assert_eq!(
            parser.screen().contents().lines().next(),
            Some("¡hola gran mundo")
        );

        // RIS (\x1bc) resets insert mode.
        super::process_vt100_bytes_with_state(&mut parser, &mut state, b"\x1b[4h\x1bc");
        assert!(!state.insert_mode);
    }

    #[test]
    fn sync_output_buffer_holds_split_csi_sequences_for_normalization() {
        let mut sync = super::SyncOutputBuffer::new();
        let mut parser = vt100::Parser::new(4, 20, 0);

        // Split "\x1b[s" and "\x1b[u" across read chunks.
        for chunk in [
            b"abc\x1b[".as_slice(),
            b"s\r\nstream\x1b[".as_slice(),
            b"ud".as_slice(),
        ] {
            sync.push(chunk, |c| {
                let norm = super::normalize_vt100_sequences(c);
                parser.process(&norm);
            });
        }
        assert_eq!(parser.screen().contents().lines().next(), Some("abcd"));
        assert_eq!(parser.screen().cursor_position(), (0, 4));
    }

    #[test]
    fn panel_selection_clamps_to_panel_and_extracts_only_panel_text() {
        use super::{
            PanelSelection, clamp_pos_to_rect, extract_panel_selection_text,
            highlight_panel_selection,
        };
        use ratatui::style::{Modifier, Style};

        let mut buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 4));
        buf.set_string(0, 0, "LEFT_0   |AGENT_0   ", Style::default());
        buf.set_string(0, 1, "LEFT_1   |AGENT_1   ", Style::default());
        buf.set_string(0, 2, "LEFT_2   |AGENT_2   ", Style::default());
        buf.set_string(0, 3, "LEFT_3   |AGENT_3   ", Style::default());

        let agent_rect = Rect::new(10, 0, 10, 4);
        // Drag starts inside agent_rect at (12, 0) and goes outside to the left (2, 2).
        let clamped_end = clamp_pos_to_rect(2, 2, agent_rect);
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
        use super::{PanelSelection, clamp_pos_to_rect, extract_panel_selection_text};

        let buf = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 10, 2));
        let sel = PanelSelection::screen_only(Rect::new(0, 0, 10, 2), (3, 1), (3, 1));
        assert_eq!(extract_panel_selection_text(&buf, &sel, (0, 0)), "");
        assert_eq!(clamp_pos_to_rect(5, 5, Rect::default()), (0, 0));
    }

    #[test]
    fn unfocused_pty_render_uses_underline_without_cursor_glyph() {
        use super::{PanelSelection, extract_panel_selection_text, render_pty_screen};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::style::{Color, Modifier};

        let mut parser = vt100::Parser::new(4, 20, 0);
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
        use super::PanelSelection;

        let dir =
            std::env::temp_dir().join(format!("micro-ide-autocopy-test-{}", std::process::id()));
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
        use super::{
            PanelSelection, SelectionTarget, extract_diff_selection_text,
            extract_editor_selection_text, highlight_panel_selection,
        };
        use ratatui::style::{Modifier, Style};
        use ratatui::text::Line;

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

        let diff_lines: Vec<Line<'static>> = (0..8)
            .map(|i| Line::styled(format!("diff_line_{i}"), Style::default()))
            .collect();
        let diff_sel = PanelSelection {
            panel_rect: rect,
            target: SelectionTarget::Diff,
            anchor: (5, 1),
            cursor: (8, 5),
            is_dragging: false,
        };
        assert_eq!(
            extract_diff_selection_text(&diff_lines, false, &diff_sel),
            "line_1\ndiff_line_2\ndiff_line_3\ndiff_line_4\ndiff_line"
        );
    }

    #[test]
    fn panel_selection_extracts_across_pty_scrollback_and_restores_scrollback() {
        use super::{PanelSelection, SelectionTarget, extract_pty_selection_text};
        use std::sync::{Arc, Mutex};

        let mut parser = vt100::Parser::new(3, 20, 50);
        for i in 0..8 {
            parser.process(format!("row_{i}\r\n").as_bytes());
        }
        // Scroll back 3 lines; visible screen is rows 3..6, while row_0..row_2 are in scrollback.
        parser.screen_mut().set_scrollback(3);
        let parser = Arc::new(Mutex::new(parser));

        // Select from scrollback (virtual row -4) to live area (virtual row 0).
        let sel = PanelSelection {
            panel_rect: Rect::new(0, 0, 20, 3),
            target: SelectionTarget::LocalPty,
            anchor: (0, -4),
            cursor: (4, 0),
            is_dragging: false,
        };
        let extracted = extract_pty_selection_text(&parser, &sel);
        assert_eq!(extracted, "row_2\nrow_3\nrow_4\nrow_5\nrow_6");
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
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

        let dir =
            std::env::temp_dir().join(format!("micro-ide-diff-wrap-test-{}", std::process::id()));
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
            format!("{}+A", super::ALT_MOD_LABEL)
        );
        assert!(
            defaults
                .toggle_agent_passthrough
                .matches(&KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT))
        );

        let custom =
            ShortcutsConfig::from_json_val(r#"{"toggle_agent_passthrough": "F11"}"#).unwrap();
        assert_eq!(custom.toggle_agent_passthrough.primary_display(), "F11");

        let theme = Theme::default();
        let line_text = |focus: Focus, pass: bool, running: bool, editing: bool| -> String {
            super::format_status_bar_right(&defaults, &theme, focus, pass, running, editing)
                .spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect()
        };

        let normal_text = line_text(Focus::Files, false, false, false);
        assert!(normal_text.contains("Enter Edit"));
        assert!(normal_text.contains("r Revert"));
        assert!(normal_text.contains(&format!("{} Revert All", super::REVERT_ALL_SHORTCUT)));
        assert!(normal_text.contains("Palette"));
        assert!(!normal_text.contains("Quit"));
        assert!(!normal_text.contains("PASSTHROUGH ON"));

        let agent_idle = line_text(Focus::Agent, false, false, false);
        assert!(agent_idle.contains("Enter Launch"));
        assert!(agent_idle.contains("n New"));
        assert!(agent_idle.contains("r Resume"));
        assert!(agent_idle.contains("Queue"));
        assert!(agent_idle.contains("Palette"));

        let agent_running = line_text(Focus::Agent, false, true, false);
        assert!(agent_running.contains(&format!("{}+A Passthrough", super::ALT_MOD_LABEL)));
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
        assert!(pass_text.contains(&format!("{}+A Exit", super::ALT_MOD_LABEL)));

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
        let writer: Arc<Mutex<Box<dyn Write + Send>>> =
            Arc::new(Mutex::new(Box::new(shared.clone())));
        let parser = Arc::new(Mutex::new(vt100::Parser::new(4, 20, 100)));
        {
            let mut p = parser.lock().unwrap();
            for i in 1..=10 {
                p.process(format!("line {i}\r\n").as_bytes());
            }
        }

        let area = Rect::new(10, 5, 20, 4);
        // 1. Normal screen: scrolling up adjusts vt100 scrollback and hides cursor.
        super::scroll_pty_mouse(&parser, &writer, true, 3, area, 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 3);
        {
            let backend = TestBackend::new(20, 4);
            let mut terminal = Terminal::new(backend).unwrap();
            let p = parser.lock().unwrap();
            terminal
                .draw(|f| {
                    super::render_pty_screen(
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

        super::scroll_pty_mouse(&parser, &writer, false, 2, area, 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 1);
        super::scroll_pty_mouse(&parser, &writer, false, 5, area, 12, 6);
        assert_eq!(parser.lock().unwrap().screen().scrollback(), 0);

        // 2. Alternate screen without mouse protocol sends Up/Down arrow keys.
        parser.lock().unwrap().process(b"\x1b[?1049h");
        super::scroll_pty_mouse(&parser, &writer, true, 2, area, 12, 6);
        assert_eq!(shared.0.lock().unwrap().as_slice(), b"\x1b[A\x1b[A");
        shared.0.lock().unwrap().clear();

        // 3. Mouse protocol enabled (SGR): forwards SGR wheel sequence with relative coords.
        parser.lock().unwrap().process(b"\x1b[?1000h\x1b[?1006h");
        super::scroll_pty_mouse(&parser, &writer, false, 3, area, 12, 6);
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
            super::resolve_agent_launch_command("claude", true),
            "claude --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("/usr/local/bin/agy --model pro", true),
            "/usr/local/bin/agy --model pro --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("opencode", true),
            "opencode --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("opencode -s abc", true),
            "opencode -s abc"
        );
        assert_eq!(
            super::resolve_agent_launch_command("pi", true),
            "pi --continue"
        );
        assert_eq!(
            super::resolve_agent_launch_command("pi --no-session", true),
            "pi --no-session"
        );
        assert_eq!(
            super::resolve_agent_launch_command("claude --resume abc", true),
            "claude --resume abc"
        );
        assert_eq!(
            super::resolve_agent_launch_command("codex", true),
            "codex resume --last"
        );
        assert_eq!(
            super::resolve_agent_launch_command("codex resume --all", true),
            "codex resume --all"
        );
        assert_eq!(
            super::resolve_agent_launch_command("my-custom-agent", true),
            "my-custom-agent"
        );
        assert_eq!(
            super::resolve_agent_launch_command("claude", false),
            "claude"
        );
        assert_eq!(super::resolve_agent_launch_command("codex", false), "codex");
        assert_eq!(
            super::resolve_agent_launch_command("opencode", false),
            "opencode"
        );
        assert_eq!(super::resolve_agent_launch_command("pi", false), "pi");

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
        let migrated =
            super::migrate_settings_json(legacy, Settings::default_json(), true).unwrap();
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
                },
                AgentLauncher {
                    name: "Codex".into(),
                    command: "codex".into(),
                    active: true,
                    auto_resume: true,
                },
            ]
        );
        assert!(!migrated.contains("agent_resume_last_conversation"));
        assert!(super::migrate_settings_json(&migrated, Settings::default_json(), true).is_none());
    }

    #[test]
    fn agent_launcher_availability_checks_paths_and_commands() {
        assert_eq!(
            super::extract_agent_executable("FOO=1 BAR=baz \"/tmp/my agent\" --flag").as_deref(),
            Some("/tmp/my agent")
        );
        assert_eq!(
            super::extract_agent_executable("claude --model sonnet").as_deref(),
            Some("claude")
        );
        assert_eq!(super::extract_agent_executable("   "), None);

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
            },
            AgentLauncher {
                name: "MissingPath".into(),
                command: missing_path.display().to_string(),
                active: true,
                auto_resume: true,
            },
            AgentLauncher {
                name: "MissingCmd".into(),
                command: "definitely_nonexistent_agent_binary_xyz_123".into(),
                active: true,
                auto_resume: true,
            },
            AgentLauncher {
                name: "NonExec".into(),
                command: non_exec_path.display().to_string(),
                active: true,
                auto_resume: true,
            },
        ];

        let avail = super::check_agent_launchers_available(&launchers);
        assert!(avail[0]);
        assert!(!avail[1]);
        assert!(!avail[2]);
        #[cfg(unix)]
        assert!(!avail[3]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agent_queue_scroll_offset_clamps_after_removing_items() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::widgets::{List, ListItem};

        let items: Vec<ListItem> = (1..=6)
            .map(|i| ListItem::new(format!("{i}. item")))
            .collect();
        assert_eq!(super::max_list_offset(&items, 4), 2);
        assert_eq!(super::max_list_offset(&items[..3], 4), 0);

        let multi_line = vec![
            ListItem::new("1. a"),
            ListItem::new("2. b"),
            ListItem::new("3. c\nd\ne"),
        ];
        assert_eq!(super::max_list_offset(&multi_line, 4), 1);

        // Simulate a 4-row queue scrolled to offset=3, then removing the bottom item so 5 remain.
        let mut state = ratatui::widgets::ListState::default();
        *state.offset_mut() = 3;
        state.select(Some(4));
        let remaining: Vec<ListItem> = (1..=5)
            .map(|i| ListItem::new(format!("{i}. item")))
            .collect();
        let max_offset = super::max_list_offset(&remaining, 4);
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
        app.remote_term_state = super::RemoteTermState::Selecting;

        let selecting_entries = app.context_palette_entries();
        assert_eq!(selecting_entries[0].action, PaletteAction::ReloadSshHosts);
        assert_eq!(selecting_entries[0].shortcut, "r");
        assert_eq!(
            selecting_entries[1].action,
            PaletteAction::ToggleTermMaximize
        );

        app.remote_term_state = super::RemoteTermState::Connected {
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

        app.remote_term_state = super::RemoteTermState::Local;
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
        let items = super::build_agent_queue_list_items(
            &queue,
            &super::AgentQueueListParams {
                sel: 0,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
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
        assert_eq!(super::queue_item_index_at_row(0, &heights, 0), Some(0));
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] - 1),
            Some(0)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0]),
            Some(1)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] + 1),
            Some(2)
        );
        assert_eq!(
            super::queue_item_index_at_row(0, &heights, heights[0] + 2),
            None
        );

        // max_list_offset accounts for the expanded selected item's height.
        let items_sel_last = super::build_agent_queue_list_items(
            &queue,
            &super::AgentQueueListParams {
                sel: 2,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
                list_width: 18,
                list_height: 5,
                q_active: true,
                theme: &theme,
            },
        );
        assert_eq!(items_sel_last[0].height(), 1);
        assert_eq!(items_sel_last[2].height(), 1);
        assert_eq!(super::max_list_offset(&items, 3), 1);

        // A selected item longer than list_height is capped to list_height so Ratatui List never drops it.
        let long_queue = vec![
            "short".to_string(),
            "one two three four five six seven eight nine ten eleven twelve".to_string(),
        ];
        let capped_items = super::build_agent_queue_list_items(
            &long_queue,
            &super::AgentQueueListParams {
                sel: 1,
                is_adding: false,
                editing_idx: None,
                edit_input: "",
                edit_cursor: 0,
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
            super::desired_agent_queue_height(&single_short, 0, None, 18, 20),
            3 // 2 (border+header) + 1 line
        );
        let single_long = vec!["alpha beta gamma delta epsilon zeta".to_string()];
        // width=18 -> body_width=12 -> wraps to 3 lines => 2 + 3 = 5
        assert_eq!(
            super::desired_agent_queue_height(&single_long, 0, None, 18, 20),
            5
        );
        // Clamps to agent_inner_height.saturating_sub(4).max(3) when panel is short.
        assert_eq!(
            super::desired_agent_queue_height(&single_long, 0, None, 18, 7),
            3
        );

        // Pressing '2' in AgentQueue selects and inserts item #2 into the agent input.
        let mut app = test_app();
        app.focus = Focus::AgentQueue;
        app.agent_active_launcher = Some(0);
        app.agent_queue = vec!["first".to_string(), "second".to_string()];
        app.handle_agent_queue_key(&KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
        let pending = app.agent_queue_pending_send.as_ref().unwrap();
        assert_eq!(pending.text, "second");
        assert!(!pending.submit);
        assert_eq!(app.agent_queue, vec!["first".to_string()]);
        assert_eq!(app.focus, Focus::Agent);
    }

    #[test]
    fn branch_diff_preview_in_files_and_history_context_palette() {
        use super::{
            BranchDiffFocus, BranchDiffModalMode, BranchDiffModalState, DiffPreviewSource,
        };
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
            files_list_state: ratatui::widgets::ListState::default(),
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
        let vs_main = super::build_branch_diff_modal_state(&repo, "main", &settings);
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
        let parent_stats = super::compute_parent_diff_stats(&repo).unwrap();
        let vs_dev =
            super::build_branch_diff_modal_state(&repo, &parent_stats.base_branch, &settings);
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
        assert!(app.handle_global_focus_shortcut(&f1));
        assert_eq!(app.focus, Focus::Term);
        assert_eq!(app.status_msg, "");

        // Switching to History shows commit status, and leaving History clears it.
        app.history.push(super::HistoryEntry {
            hash: "1234567890abcdef".into(),
            summary: "feat: test commit".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
            on_current_branch: true,
        });
        app.selected_history = 0;
        app.status_msg = "Old terminal message".into();
        let f4 = KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE);
        assert!(app.handle_global_focus_shortcut(&f4));
        assert_eq!(app.focus, Focus::History);
        assert_eq!(app.status_msg, "main · 2026-01-01 · Tester");

        app.focus_next();
        assert_eq!(app.focus, Focus::Diff);
        assert_eq!(app.status_msg, "");
    }

    #[test]
    fn format_terminal_title_uses_folder_or_root() {
        assert_eq!(
            super::format_terminal_title(Path::new("/tmp/my-repo")),
            "micro-ide — my-repo"
        );
        assert_eq!(
            super::format_terminal_title(Path::new("/")),
            "micro-ide — /"
        );
    }

    #[test]
    fn format_osc7_sequence_percent_encodes_path() {
        assert_eq!(
            super::format_osc7_sequence(Path::new("/Users/test/my repo"), "localhost"),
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

        let (loaded, warn) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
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
        let (loaded2, warn2) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert!(loaded2.diff_wrap);
        let w2 = warn2.expect("expected global error warning");
        assert!(w2.contains("[global]"), "got: {w2}");
        assert!(w2.contains("L2:"), "got: {w2}");

        // Invalid value in local returns Err tagged with [local]
        std::fs::write(&local_path, "{\n  \"diff_wrap\": \"nope\"\n}\n").unwrap();
        let err = super::load_settings_with_global_projects(&local_path, &global_path)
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
        super::ensure_local_settings_file(&local_path);
        let content = std::fs::read_to_string(&local_path).unwrap();
        assert_eq!(content, "{\n}\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminal_default_dir_layers_local_over_global_and_palette_action() {
        let parsed_default = Settings::from_json_str(Settings::default_json()).unwrap();
        assert_eq!(parsed_default.terminal_default_dir, None);

        let parsed_set =
            Settings::from_json_str(r#"{ "terminal_default_dir": " ~/Developer " }"#).unwrap();
        assert_eq!(
            parsed_set.terminal_default_dir.as_deref(),
            Some("~/Developer")
        );
        let parsed_win =
            Settings::from_json_str(r#"{ "terminal_default_dir": "C:\\Users\\dev\\workspace" }"#)
                .unwrap();
        assert_eq!(
            parsed_win.terminal_default_dir.as_deref(),
            Some(r"C:\Users\dev\workspace")
        );
        let parsed_empty = Settings::from_json_str(r#"{ "terminal_default_dir": "  " }"#).unwrap();
        assert_eq!(parsed_empty.terminal_default_dir, None);
        assert!(Settings::from_json_str(r#"{ "terminal_default_dir": 123 }"#).is_err());

        // Local settings override global terminal_default_dir; absent local falls back to global.
        let dir = std::env::temp_dir().join(format!(
            "micro-ide-term-default-dir-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let target_dir = dir.join("workspace");
        let other_dir = dir.join("other");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();
        let global_path = dir.join("global.json");
        let local_path = dir.join("local.json");
        std::fs::write(
            &global_path,
            format!(
                r#"{{ "terminal_default_dir": "{}" }}"#,
                target_dir.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        std::fs::write(&local_path, "{}\n").unwrap();

        let (inherited, _) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(
            inherited.terminal_default_dir.as_deref(),
            Some(target_dir.to_string_lossy().as_ref())
        );

        std::fs::write(
            &local_path,
            format!(
                r#"{{ "terminal_default_dir": "{}" }}"#,
                other_dir.to_string_lossy().replace('\\', "\\\\")
            ),
        )
        .unwrap();

        let (overridden, _) =
            super::load_settings_with_global_projects(&local_path, &global_path).unwrap();
        assert_eq!(
            overridden.terminal_default_dir.as_deref(),
            Some(other_dir.to_string_lossy().as_ref())
        );

        let mut app = test_app();
        app.execute_palette_action(PaletteAction::TerminalGoToDefaultDir);
        assert_eq!(app.pending_terminal_cd, None);
        assert!(app.status_msg.contains("No terminal_default_dir"));

        app.settings.terminal_default_dir = Some(target_dir.to_string_lossy().to_string());
        app.execute_palette_action(PaletteAction::TerminalGoToDefaultDir);
        assert_eq!(
            app.pending_terminal_cd.as_deref(),
            Some(target_dir.as_path())
        );

        let missing = dir.join("does-not-exist");
        app.pending_terminal_cd = None;
        app.settings.terminal_default_dir = Some(missing.to_string_lossy().to_string());
        app.execute_palette_action(PaletteAction::TerminalGoToDefaultDir);
        assert_eq!(app.pending_terminal_cd, None);
        assert!(app.status_msg.contains("Default folder not found"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_terminal_default_dir_expands_tilde_and_relative_base() {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home_dir) = home {
            assert_eq!(super::resolve_terminal_default_dir("~", None), home_dir);
            assert_eq!(
                super::resolve_terminal_default_dir("~/projects", None),
                home_dir.join("projects")
            );
        }
        let abs = std::env::temp_dir();
        assert_eq!(
            super::resolve_terminal_default_dir(abs.to_string_lossy().as_ref(), None),
            abs
        );
        assert_eq!(
            super::resolve_terminal_default_dir("apps/web", Some(abs.as_path())),
            abs.join("apps/web")
        );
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

        let (entries, _, _) = super::get_git_history_from_repo(&repo, 10, false);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].summary, "fix: multi-line commit");
        assert!(entries[0].has_body);
        assert_eq!(entries[1].summary, "feat: single line");
        assert!(!entries[1].has_body);

        let theme = Theme::default();
        assert!(
            super::format_history_line(&entries[0], &theme)
                .to_string()
                .ends_with(" …")
        );
        assert!(
            !super::format_history_line(&entries[1], &theme)
                .to_string()
                .ends_with(" …")
        );
        let selected_lines = super::format_history_selected_lines(&entries[0], &theme, 40, true);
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
        let c2_modal =
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(c2_modal.error.is_none());
        assert_eq!(
            c2_modal.source,
            super::DiffPreviewSource::CommitVsParent {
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
        let c1_modal =
            super::build_commit_parent_diff_modal_state(&repo, &c1_oid.to_string(), &settings);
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
            super::HistoryEntry {
                hash: c2_oid.to_string(),
                summary: "c2".into(),
                has_body: false,
                branch: "main".into(),
                date: "2026-01-01 00:00".into(),
                author: "Tester".into(),
                location: super::CommitLocation::LocalOnly,
                on_current_branch: true,
            },
            super::HistoryEntry {
                hash: c1_oid.to_string(),
                summary: "c1".into(),
                has_body: false,
                branch: "main".into(),
                date: "2026-01-01 00:00".into(),
                author: "Tester".into(),
                location: super::CommitLocation::LocalOnly,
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
            super::DiffPreviewSource::CommitVsWorkingTree {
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
        use super::{
            BranchDiffFocus, BranchDiffModalMode, BranchDiffModalState, DiffPreviewSource,
        };

        let mut app = App::new();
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
            files_list_state: ratatui::widgets::ListState::default(),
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
            super::diff_modal_title(
                &super::DiffPreviewSource::CommitVsParent {
                    hash: "1234567".into(),
                },
                "1234567",
                "parent",
                true,
            ),
            "COMMIT DIFF: 1234567 vs parent [ignore-ws]"
        );
        assert_eq!(
            super::diff_modal_title(
                &super::DiffPreviewSource::CommitVsWorkingTree {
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
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(parent_ignored.error.is_none());
        assert_eq!(parent_ignored.total_insertions, 0);
        assert_eq!(parent_ignored.total_deletions, 0);

        let wt_ignored = super::build_commit_working_tree_diff_modal_state(
            &repo,
            &c1_oid.to_string(),
            &settings,
        );
        assert!(wt_ignored.error.is_none());
        assert_eq!(wt_ignored.total_insertions, 0);
        assert_eq!(wt_ignored.total_deletions, 0);

        settings.diff_ignore_whitespace = false;
        let parent_shown =
            super::build_commit_parent_diff_modal_state(&repo, &c2_oid.to_string(), &settings);
        assert!(parent_shown.total_insertions > 0 || parent_shown.total_deletions > 0);

        let wt_shown = super::build_commit_working_tree_diff_modal_state(
            &repo,
            &c1_oid.to_string(),
            &settings,
        );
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
        app.history = vec![super::HistoryEntry {
            hash: "1234567890abcdef".into(),
            summary: "feat: initial".into(),
            has_body: false,
            branch: "main".into(),
            date: "2026-01-01".into(),
            author: "Tester".into(),
            location: super::CommitLocation::Both,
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

        assert_eq!(super::find_last_annotated_tag(&dir), None);

        // Lightweight tag (empty/None message)
        super::create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", Some("   ")).unwrap();
        let tag_ref = repo.find_reference("refs/tags/v1.0.0").unwrap();
        assert_eq!(tag_ref.target(), Some(c1_oid));
        // Lightweight tag is not reported as an annotated tag
        assert_eq!(super::find_last_annotated_tag(&dir), None);

        // Annotated tag (non-empty message)
        super::create_tag_in_repo(&dir, &_c2_oid.to_string(), "v1.1.0", Some("Release v1.1.0"))
            .unwrap();
        let ann_ref = repo.find_reference("refs/tags/v1.1.0").unwrap();
        let ann_obj = ann_ref.peel(git2::ObjectType::Tag).unwrap();
        let ann_tag = ann_obj.as_tag().expect("annotated tag object");
        assert_eq!(ann_tag.message(), Ok(Some("Release v1.1.0")));
        assert_eq!(
            super::find_last_annotated_tag(&dir),
            Some("v1.1.0".to_string())
        );

        assert!(super::create_tag_in_repo(&dir, &c1_oid.to_string(), "v1.0.0", None).is_err());
        assert!(super::create_tag_in_repo(&dir, &c1_oid.to_string(), "bad tag", None).is_err());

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
        use super::{CliArgs, CliCommand, parse_cli_args};
        use std::path::PathBuf;

        assert_eq!(
            parse_cli_args(Vec::<&str>::new()),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: None,
            })
        );
        assert_eq!(
            parse_cli_args(["."]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: Some(PathBuf::from(".")),
            })
        );
        assert_eq!(
            parse_cli_args(["--help"]),
            Ok(CliArgs {
                command: CliCommand::PrintHelp,
                startup_dir: None,
            })
        );
        assert_eq!(
            parse_cli_args(["-h"]),
            Ok(CliArgs {
                command: CliCommand::PrintHelp,
                startup_dir: None,
            })
        );
        assert_eq!(
            parse_cli_args(["--version"]),
            Ok(CliArgs {
                command: CliCommand::PrintVersion,
                startup_dir: None,
            })
        );
        assert_eq!(
            parse_cli_args(["-V"]),
            Ok(CliArgs {
                command: CliCommand::PrintVersion,
                startup_dir: None,
            })
        );
        assert_eq!(
            parse_cli_args(["--", "-weird-dir"]),
            Ok(CliArgs {
                command: CliCommand::Run,
                startup_dir: Some(PathBuf::from("-weird-dir")),
            })
        );
        assert!(parse_cli_args(["--unknown"]).is_err());
        assert!(parse_cli_args(["-v"]).is_err());
        assert!(parse_cli_args(["dir1", "dir2"]).is_err());
        assert_eq!(
            super::version_output(),
            format!("micro-ide {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(super::help_output().contains("--help"));
        assert!(super::help_output().contains("--version"));
    }
}
