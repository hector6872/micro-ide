//! Application settings, validation, migrations, agent launchers, and persistence.

use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(not(windows))]
use crate::domain::os::default_shell;
use crate::domain::{
    json::{
        parse_json_string, split_json_key_value, split_json_top_level,
        split_json_top_level_with_offsets, unquote_json,
    },
    os::{normalize_path, resolve_repo_root},
    shortcuts::ShortcutsConfig,
    theme::Theme,
};

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum TerminalMaximized {
    None,
    Local,
    Remote,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentPanelPosition {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentQueueEditMode {
    Adding,
    Editing(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentLauncher {
    pub name: String,
    pub command: String,
    pub active: bool,
    pub auto_resume: bool,
    pub width_percent: Option<u16>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TerminalCommand {
    pub name: String,
    pub command: String,
}

#[derive(Clone)]
pub struct Settings {
    pub theme_path: Option<String>,
    pub theme: Theme,
    pub keybindings_path: Option<String>,
    pub top_height_percent: u16,
    pub sidebar_width_percent: u16,
    pub files_height_percent: u16,
    pub status_left_width_percent: u16,
    pub editor_width_percent: u16,
    pub editor_height_percent: u16,
    pub commit_width_percent: u16,
    pub commit_height_percent: u16,
    pub palette_width_percent: u16,
    pub palette_height_percent: u16,
    pub agent_panel_open: bool,
    pub agent_panel_width_percent: u16,
    pub agent_panel_position: AgentPanelPosition,
    pub agent_auto_launch: Option<String>,
    pub terminal_maximized: TerminalMaximized,
    pub agent_launchers: Vec<AgentLauncher>,
    pub terminal_commands: Vec<TerminalCommand>,
    pub open_folder_command: Option<String>,
    pub git_repo_url: Option<String>,
    pub git_commit_url: Option<String>,
    pub projects: Vec<String>,
    pub last_project: Option<String>,
    pub open_recents_on_startup: bool,
    pub check_for_updates: bool,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub diff_ignore_whitespace: bool,
    pub diff_context_lines: u32,
    pub diff_wrap: bool,
    pub markdown_preview_summary: bool,
    pub markdown_preview_wrap: bool,
    pub markdown_preview_link_urls: bool,
    pub auto_copy_selection: bool,
    pub mouse_capture: bool,
    pub shortcuts: ShortcutsConfig,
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
            agent_auto_launch: None,
            terminal_maximized: TerminalMaximized::None,
            agent_launchers: vec![
                AgentLauncher {
                    name: "Claude".to_string(),
                    command: "claude".to_string(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "Antigravity".to_string(),
                    command: "agy".to_string(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "Codex".to_string(),
                    command: "codex".to_string(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "OpenCode".to_string(),
                    command: "opencode".to_string(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
                AgentLauncher {
                    name: "Pi".to_string(),
                    command: "pi".to_string(),
                    active: true,
                    auto_resume: true,
                    width_percent: None,
                },
            ],
            terminal_commands: Vec::new(),
            open_folder_command: None,
            git_repo_url: None,
            git_commit_url: None,
            projects: Vec::new(),
            last_project: None,
            open_recents_on_startup: true,
            check_for_updates: true,
            tab_size: 2,
            insert_spaces: true,
            diff_ignore_whitespace: true,
            diff_context_lines: 3,
            diff_wrap: false,
            markdown_preview_summary: true,
            markdown_preview_wrap: true,
            markdown_preview_link_urls: false,
            auto_copy_selection: true,
            mouse_capture: true,
            shortcuts: ShortcutsConfig::default(),
        }
    }
}

impl Settings {
    pub fn active_agent_launchers(&self) -> Vec<(usize, &AgentLauncher)> {
        self.agent_launchers
            .iter()
            .enumerate()
            .filter(|(_, l)| l.active)
            .collect()
    }

    pub fn default_json() -> &'static str {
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
  "open_recents_on_startup": true,
  "check_for_updates": true,
  "tab_size": 2,
  "insert_spaces": true,
  "diff_ignore_whitespace": true,
  "diff_context_lines": 3,
  "diff_wrap": false,
  "markdown_preview_summary": true,
  "markdown_preview_wrap": true,
  "markdown_preview_link_urls": false,
  "auto_copy_selection": true,
  "mouse_capture": true
}
"#
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsValidationError {
    pub line: usize,
    pub message: String,
    pub is_unknown_key: bool,
}

pub const KNOWN_SETTING_KEYS: &[&str] = &[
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
    "agent_auto_launch",
    "terminal_maximized",
    "agent_launchers",
    "terminal_commands",
    "open_folder_command",
    "git_repo_url",
    "git_commit_url",
    "projects",
    "last_project",
    "open_recents_on_startup",
    "check_for_updates",
    "tab_size",
    "insert_spaces",
    "diff_ignore_whitespace",
    "diff_context_lines",
    "diff_wrap",
    "markdown_preview_summary",
    "markdown_preview_wrap",
    "markdown_preview_link_urls",
    "auto_copy_selection",
    "mouse_capture",
];

pub fn line_number_at_offset(raw: &str, offset: usize) -> usize {
    raw[..offset.min(raw.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

pub fn levenshtein_distance(a: &str, b: &str) -> usize {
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

pub fn suggest_setting_key(unknown: &str) -> Option<&'static str> {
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
    pub fn from_json_str(raw: &str) -> Result<Self, String> {
        let (settings, errors) = Self::parse_settings_json(raw);
        if let Some(err) = errors.into_iter().find(|e| !e.is_unknown_key) {
            return Err(format!("L{}: {}", err.line, err.message));
        }
        Ok(settings)
    }

    #[cfg(test)]
    pub fn validate_json_str(raw: &str) -> Vec<SettingsValidationError> {
        Self::validate_json_str_for_scope(raw, true)
    }

    pub fn validate_json_str_for_scope(raw: &str, is_local: bool) -> Vec<SettingsValidationError> {
        let mut s = Self::default();
        s.apply_json_into_for_scope(raw, is_local)
    }

    pub fn apply_json_str(&mut self, raw: &str) -> Result<Option<String>, String> {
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

    #[cfg(test)]
    pub fn parse_settings_json(raw: &str) -> (Self, Vec<SettingsValidationError>) {
        let mut s = Self::default();
        let errors = s.apply_json_into(raw);
        (s, errors)
    }

    pub fn apply_json_into(&mut self, raw: &str) -> Vec<SettingsValidationError> {
        self.apply_json_into_for_scope(raw, true)
    }

    pub fn apply_json_into_for_scope(
        &mut self,
        raw: &str,
        is_local: bool,
    ) -> Vec<SettingsValidationError> {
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
                    "agent_auto_launch" => {
                        if !is_local {
                            return Err(
                                "\"agent_auto_launch\" is only allowed in local .micro-ide/settings.json"
                                    .to_string(),
                            );
                        }
                        if val == "null" {
                            self.agent_auto_launch = None;
                        } else {
                            let raw_name = parse_json_string(val)?.trim().to_string();
                            self.agent_auto_launch = if raw_name.is_empty() {
                                None
                            } else {
                                Some(raw_name)
                            };
                        }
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
                    "open_recents_on_startup" => {
                        self.open_recents_on_startup = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for open_recents_on_startup: {val}"
                                ));
                            }
                        };
                    }
                    "check_for_updates" => {
                        self.check_for_updates = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for check_for_updates: {val}"
                                ));
                            }
                        };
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
                    "markdown_preview_summary" => {
                        self.markdown_preview_summary = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for markdown_preview_summary: {val}"
                                ));
                            }
                        };
                    }
                    "markdown_preview_wrap" => {
                        self.markdown_preview_wrap = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for markdown_preview_wrap: {val}"
                                ));
                            }
                        };
                    }
                    "markdown_preview_link_urls" => {
                        self.markdown_preview_link_urls = match val {
                            "true" => true,
                            "false" => false,
                            _ => {
                                return Err(format!(
                                    "Invalid boolean for markdown_preview_link_urls: {val}"
                                ));
                            }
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

    pub fn apply_theme_and_keybindings(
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

    pub fn load_from_file(settings_path: &Path) -> Result<(Self, Option<String>), String> {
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

pub fn parse_optional_path(val: &str) -> Result<Option<String>, String> {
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

pub fn resolve_config_path(settings_path: &Path, spec: &str) -> PathBuf {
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

pub fn parse_agent_launchers(val: &str) -> Result<Vec<AgentLauncher>, String> {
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
        let mut width_percent: Option<u16> = None;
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
                "width_percent" => {
                    if v_trimmed == "null" {
                        width_percent = None;
                    } else {
                        width_percent = Some(parse_percent(v_trimmed, "width_percent")?);
                    }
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
            width_percent,
        });
    }
    Ok(launchers)
}

/// Extracts the executable token from a shell command, skipping leading
/// `KEY=VALUE` environment assignments and expanding a leading `~/`.
pub fn extract_agent_executable(command: &str) -> Option<String> {
    let mut s = command.trim();
    while !s.is_empty() {
        let (token, rest) = if let Some(first) = s.chars().next()
            && (first == '"' || first == '\'')
        {
            let after_quote = &s[first.len_utf8()..];
            if let Some(end) = after_quote.find(first) {
                (
                    &after_quote[..end],
                    after_quote[end + first.len_utf8()..].trim_start(),
                )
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

pub fn expand_home_tilde(path: &str) -> String {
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

pub fn is_executable_path(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Checks whether each configured launcher's command resolves to an existing
/// executable/command without ever executing the agent itself.
pub fn check_agent_launchers_available(launchers: &[AgentLauncher]) -> Vec<bool> {
    let mut results = vec![true; launchers.len()];
    let mut shell_checks: Vec<(usize, String)> = Vec::new();

    for (idx, launcher) in launchers.iter().enumerate() {
        let Some(exe) = extract_agent_executable(&launcher.command) else {
            results[idx] = false;
            continue;
        };
        let is_explicit_path = exe.contains('/') || exe.contains('\\') || exe.starts_with('.');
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
pub fn resolve_agent_launch_command(command: &str, resume_last: bool) -> String {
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

pub fn parse_terminal_commands(val: &str) -> Result<Vec<TerminalCommand>, String> {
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

pub fn parse_string_array(val: &str, key_name: &str) -> Result<Vec<String>, String> {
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

pub fn parse_agent_queue_json(raw: &str) -> Result<Vec<String>, String> {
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

pub fn format_agent_queue_json(queue: &[String]) -> String {
    if queue.is_empty() {
        return "[]\n".to_string();
    }
    let items: Vec<String> = queue
        .iter()
        .map(|s| format!("  {}", escape_json_string(s)))
        .collect();
    format!("[\n{}\n]\n", items.join(",\n"))
}

pub fn project_agent_queue_path(project_root: &Path) -> PathBuf {
    project_root.join(".micro-ide/queue.json")
}

pub fn load_agent_queue_from_file(path: &Path) -> Vec<String> {
    if path.as_os_str().is_empty() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_agent_queue_json(&raw).unwrap_or_default()
}

pub fn escape_json_string(s: &str) -> String {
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

pub fn find_top_level_json_value_span(raw: &str, target_key: &str) -> Option<(usize, usize)> {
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

pub fn upsert_json_value(raw: &str, key: &str, value_json: &str) -> Option<String> {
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
pub fn upsert_json_bool(raw: &str, key: &str, value: bool) -> Option<String> {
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

pub fn parse_percent(val: &str, name: &str) -> Result<u16, String> {
    parse_percent_range(val, name, 20, 80)
}

pub fn parse_percent_range(val: &str, name: &str, min: u16, max: u16) -> Result<u16, String> {
    let n: u16 = val
        .parse()
        .map_err(|_| format!("Invalid number for {name}: {val}"))?;
    Ok(n.clamp(min, max))
}

pub fn global_settings_file_path() -> Option<PathBuf> {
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

pub fn project_settings_path(project_root: &Path) -> PathBuf {
    absolutize_settings_path(project_root.join(".micro-ide/settings.json"))
}

pub fn settings_file_path() -> PathBuf {
    project_settings_path(&resolve_repo_root())
}

pub fn absolutize_settings_path(path: PathBuf) -> PathBuf {
    if path.is_relative() {
        std::env::current_dir()
            .map(|cwd| normalize_path(&cwd.join(&path)))
            .unwrap_or(path)
    } else {
        path
    }
}

pub fn load_settings_with_global_projects(
    settings_path: &Path,
    global_settings_path: &Path,
) -> Result<(Settings, Option<String>), String> {
    let has_distinct_global =
        !global_settings_path.as_os_str().is_empty() && global_settings_path != settings_path;
    if !has_distinct_global {
        ensure_settings_file(settings_path);
        return match Settings::load_from_file(settings_path) {
            Ok((mut s, warn)) => {
                let mut warns = Vec::new();
                if let Some(w) = warn {
                    warns.push(format!("[global] {w}"));
                }
                if s.agent_auto_launch.take().is_some() {
                    warns.push(
                        "[global] \"agent_auto_launch\" is only allowed in local .micro-ide/settings.json (ignored)"
                            .to_string(),
                    );
                }
                let combined = if warns.is_empty() {
                    None
                } else {
                    Some(warns.join("; "))
                };
                Ok((s, combined))
            }
            Err(e) => Err(format!("[global] {e}")),
        };
    }

    ensure_settings_file(global_settings_path);
    let mut warnings = Vec::new();
    let mut global_err: Option<String> = None;
    let mut settings = match Settings::load_from_file(global_settings_path) {
        Ok((mut global, g_warn)) => {
            if let Some(w) = g_warn {
                warnings.push(format!("[global] {w}"));
            }
            if global.agent_auto_launch.take().is_some() {
                warnings.push(
                    "[global] \"agent_auto_launch\" is only allowed in local .micro-ide/settings.json (ignored)"
                        .to_string(),
                );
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

pub const DEPRECATED_SETTING_KEYS: &[&str] = &["agent_resume_last_conversation"];

pub fn migrate_agent_launchers_json(val: &str, default_auto_resume: bool) -> Option<String> {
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
        let obj_inner = item_trimmed
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))?;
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

pub fn migrate_settings_json(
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
            && let Some(updated_launchers) = migrate_agent_launchers_json(val, migrated_auto_resume)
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

pub fn merge_missing_default_settings(raw: &str, defaults_json: &str) -> Option<String> {
    migrate_settings_json(raw, defaults_json, true)
}

pub fn ensure_local_settings_file(path: &Path) {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(path, "{\n}\n");
    }
}

pub fn ensure_settings_file(path: &Path) {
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
