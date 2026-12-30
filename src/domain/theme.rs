//! Theme model and JSON parser using presentation-agnostic `DomainColor`.

use crate::domain::json::{split_json_key_value, split_json_top_level, unquote_json};
use crate::domain::style::{DomainColor, parse_color};

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Theme {
    pub bg_color: DomainColor,
    pub fg_color: DomainColor,
    pub accent_color: DomainColor,
    pub palette_color: DomainColor,
    pub palette_select_bg: DomainColor,
    pub palette_select_fg: DomainColor,
    pub divider_color: DomainColor,
    pub status_color: DomainColor,
    pub muted_color: DomainColor,
    pub stop_color: DomainColor,
    pub diff_add_color: DomainColor,
    pub diff_del_color: DomainColor,
    pub diff_hunk_color: DomainColor,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            bg_color: DomainColor::Reset,
            fg_color: DomainColor::Reset,
            accent_color: DomainColor::Yellow,
            palette_color: DomainColor::Cyan,
            palette_select_bg: DomainColor::DarkGray,
            palette_select_fg: DomainColor::White,
            divider_color: DomainColor::DarkGray,
            status_color: DomainColor::DarkGray,
            muted_color: DomainColor::DarkGray,
            stop_color: DomainColor::Red,
            diff_add_color: DomainColor::Green,
            diff_del_color: DomainColor::Red,
            diff_hunk_color: DomainColor::Cyan,
        }
    }
}

impl Theme {
    pub fn default_json() -> &'static str {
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

    pub fn from_json_str(raw: &str) -> Result<Self, String> {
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
