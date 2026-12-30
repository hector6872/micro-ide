//! Presentation-agnostic keyboard input and shortcut matching primitives.

use std::ops::{BitOr, BitOrAssign};

#[cfg(target_os = "macos")]
pub const ALT_MOD_LABEL: &str = "Opt";
#[cfg(not(target_os = "macos"))]
pub const ALT_MOD_LABEL: &str = "Alt";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[allow(dead_code)]
pub enum KeyCode {
    Backspace,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Tab,
    BackTab,
    Delete,
    Insert,
    F(u8),
    Char(char),
    Esc,
    Null,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1 << 0);
    pub const CONTROL: Self = Self(1 << 1);
    pub const ALT: Self = Self(1 << 2);
    pub const SUPER: Self = Self(1 << 3);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for KeyModifiers {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyEvent {
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> Self {
        Self { code, modifiers }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KeyChord {
    pub modifiers: KeyModifiers,
    pub allow_super_as_mod: bool,
    pub code: KeyCode,
    pub display: String,
}

impl KeyChord {
    pub fn parse(raw: &str) -> Result<Self, String> {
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

    pub fn matches(&self, key: &KeyEvent) -> bool {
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

pub fn parse_shortcut_key(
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
pub struct ShortcutBinding {
    pub chords: Vec<KeyChord>,
    pub display: String,
}

impl ShortcutBinding {
    pub fn parse(spec: &str) -> Result<Self, String> {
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

    pub fn matches(&self, key: &KeyEvent) -> bool {
        self.chords.iter().any(|c| c.matches(key))
    }

    pub fn primary_display(&self) -> &str {
        self.chords
            .first()
            .map(|c| c.display.as_str())
            .unwrap_or("")
    }
}
