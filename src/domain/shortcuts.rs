//! Keyboard shortcut configuration and platform-specific overrides.

use crate::domain::{
    input::ShortcutBinding,
    json::{parse_json_string, split_json_key_value, split_json_top_level, unquote_json},
    palette::PaletteAction,
};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShortcutsConfig {
    pub palette: ShortcutBinding,
    pub focus_term: ShortcutBinding,
    pub focus_remote_term: ShortcutBinding,
    pub focus_files: ShortcutBinding,
    pub focus_history: ShortcutBinding,
    pub focus_diff: ShortcutBinding,
    pub focus_agent: ShortcutBinding,
    pub focus_agent_queue: ShortcutBinding,
    pub commit: ShortcutBinding,
    pub push: ShortcutBinding,
    pub pull: ShortcutBinding,
    pub focus_prev: ShortcutBinding,
    pub focus_next: ShortcutBinding,
    pub toggle_mouse: ShortcutBinding,
    pub toggle_agent: ShortcutBinding,
    pub toggle_agent_passthrough: ShortcutBinding,
    pub set_agent_auto_launch: ShortcutBinding,
    pub add_project: ShortcutBinding,
    pub open_folder: ShortcutBinding,
    pub worktrees: ShortcutBinding,
    pub terminal_commands: ShortcutBinding,
    pub toggle_term_maximize: ShortcutBinding,
    pub toggle_panel_zoom: ShortcutBinding,
    pub quit: ShortcutBinding,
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
            set_agent_auto_launch: ShortcutBinding::parse("Alt+S").expect("valid default"),
            add_project: ShortcutBinding::parse("Alt+B").expect("valid default"),
            open_folder: ShortcutBinding::parse("F9").expect("valid default"),
            worktrees: ShortcutBinding::parse("none").expect("valid default"),
            terminal_commands: ShortcutBinding::parse("none").expect("valid default"),
            toggle_term_maximize: ShortcutBinding::parse("Alt+M").expect("valid default"),
            toggle_panel_zoom: ShortcutBinding::parse("F12").expect("valid default"),
            quit: ShortcutBinding::parse("Mod+Q").expect("valid default"),
        }
    }
}

impl ShortcutsConfig {
    pub fn default_json() -> &'static str {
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
  "set_agent_auto_launch": "Alt+S",
  "add_project": "Alt+B",
  "open_folder": "F9",
  "worktrees": "none",
  "terminal_commands": "none",
  "toggle_term_maximize": "Alt+M",
  "toggle_panel_zoom": "F12",
  "quit": "Mod+Q"
}
"#
    }

    pub fn current_platform_key() -> &'static str {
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

    pub fn apply_field(&mut self, key: &str, val: &str) -> Result<(), String> {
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
            "set_agent_auto_launch" => self.set_agent_auto_launch = binding,
            "add_project" => self.add_project = binding,
            "open_folder" => self.open_folder = binding,
            "worktrees" => self.worktrees = binding,
            "terminal_commands" => self.terminal_commands = binding,
            "toggle_term_maximize" => self.toggle_term_maximize = binding,
            "toggle_panel_zoom" => self.toggle_panel_zoom = binding,
            "quit" => self.quit = binding,
            _ => {}
        }
        Ok(())
    }

    pub fn from_json_val(val: &str) -> Result<Self, String> {
        Self::from_json_val_for_platform(val, Self::current_platform_key())
    }

    pub fn from_json_val_for_platform(val: &str, platform: &str) -> Result<Self, String> {
        let trimmed = val.trim();
        let inner = trimmed
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or_else(|| "Expected JSON object for shortcuts".to_string())?;

        let mut cfg = Self::default();
        let mut platform_overrides: Option<&str> = None;
        let mut has_toggle_panel_zoom = false;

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
                _ => {
                    if key == "toggle_panel_zoom" {
                        has_toggle_panel_zoom = true;
                    }
                    cfg.apply_field(key, v)?;
                }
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
                if sk == "toggle_panel_zoom" {
                    has_toggle_panel_zoom = true;
                }
                cfg.apply_field(sk, sv_raw.trim())?;
            }
        }

        // Legacy keybindings.json files created before `toggle_panel_zoom` existed had
        // `"toggle_term_maximize": "F12"`. Migrate that collision so F12 performs 100%
        // panel zoom and Alt+M toggles the terminal split unless the user explicitly
        // configured `toggle_panel_zoom`.
        if !has_toggle_panel_zoom && cfg.toggle_term_maximize == cfg.toggle_panel_zoom {
            cfg.toggle_term_maximize = ShortcutBinding::parse("Alt+M").expect("valid default");
        }

        Ok(cfg)
    }

    pub fn palette_shortcut(&self, action: PaletteAction, fallback: &str) -> String {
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
            PaletteAction::TogglePanelZoom => self.toggle_panel_zoom.display.clone(),
            PaletteAction::ToggleAgentPanel => self.toggle_agent.display.clone(),
            PaletteAction::ToggleAgentPassthrough => self.toggle_agent_passthrough.display.clone(),
            PaletteAction::SetAgentAutoLaunch => self.set_agent_auto_launch.display.clone(),
            PaletteAction::ProjectAddCurrent => self.add_project.display.clone(),
            PaletteAction::ToggleMouse => self.toggle_mouse.display.clone(),
            PaletteAction::Worktrees => self.worktrees.display.clone(),
            PaletteAction::TerminalCommands => self.terminal_commands.display.clone(),
            PaletteAction::Quit => self.quit.display.clone(),
            _ => fallback.to_string(),
        }
    }
}
