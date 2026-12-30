//! Presentation-agnostic colors and styled text primitives.
//!
//! Frontends (ratatui today, iced or others in the future) map these types to their own
//! rendering primitives via `ui::mapper`.

use std::ops::{BitOr, BitOrAssign};

use crate::domain::editor::char_display_width;

pub fn str_display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum DomainColor {
    #[default]
    Reset,
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
    Gray,
    DarkGray,
    LightRed,
    LightGreen,
    LightYellow,
    LightBlue,
    LightMagenta,
    LightCyan,
    White,
    Rgb(u8, u8, u8),
    Indexed(u8),
}

pub fn parse_color(spec: &str) -> Result<DomainColor, String> {
    let s = spec.trim().to_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            let g = u8::from_str_radix(&hex[2..4], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            let b = u8::from_str_radix(&hex[4..6], 16).map_err(|_| format!("Bad hex: {spec}"))?;
            return Ok(DomainColor::Rgb(r, g, b));
        }
        return Err(format!("Expected #RRGGBB hex color: {spec}"));
    }
    if let Ok(idx) = s.parse::<u8>() {
        return Ok(DomainColor::Indexed(idx));
    }
    match s.as_str() {
        "black" => Ok(DomainColor::Black),
        "red" => Ok(DomainColor::Red),
        "green" => Ok(DomainColor::Green),
        "yellow" => Ok(DomainColor::Yellow),
        "blue" => Ok(DomainColor::Blue),
        "magenta" => Ok(DomainColor::Magenta),
        "cyan" => Ok(DomainColor::Cyan),
        "gray" | "grey" => Ok(DomainColor::Gray),
        "darkgray" | "darkgrey" | "dark_gray" => Ok(DomainColor::DarkGray),
        "lightred" | "light_red" => Ok(DomainColor::LightRed),
        "lightgreen" | "light_green" => Ok(DomainColor::LightGreen),
        "lightyellow" | "light_yellow" => Ok(DomainColor::LightYellow),
        "lightblue" | "light_blue" => Ok(DomainColor::LightBlue),
        "lightmagenta" | "light_magenta" => Ok(DomainColor::LightMagenta),
        "lightcyan" | "light_cyan" => Ok(DomainColor::LightCyan),
        "white" => Ok(DomainColor::White),
        "reset" | "default" => Ok(DomainColor::Reset),
        _ => Err(format!("Unknown color: {spec}")),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct TextModifier(u8);

#[allow(dead_code)]
impl TextModifier {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const DIM: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const UNDERLINED: Self = Self(1 << 3);
    pub const REVERSED: Self = Self(1 << 4);
    pub const CROSSED_OUT: Self = Self(1 << 5);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for TextModifier {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for TextModifier {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct TextStyle {
    pub fg: Option<DomainColor>,
    pub bg: Option<DomainColor>,
    pub modifiers: TextModifier,
}

#[allow(dead_code)]
impl TextStyle {
    pub const fn new() -> Self {
        Self {
            fg: None,
            bg: None,
            modifiers: TextModifier::NONE,
        }
    }

    pub const fn fg(mut self, color: DomainColor) -> Self {
        self.fg = Some(color);
        self
    }

    pub const fn bg(mut self, color: DomainColor) -> Self {
        self.bg = Some(color);
        self
    }

    pub fn add_modifier(mut self, modifier: TextModifier) -> Self {
        self.modifiers |= modifier;
        self
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StyledSpan {
    pub text: String,
    pub style: TextStyle,
}

#[allow(dead_code)]
impl StyledSpan {
    pub fn raw(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
        }
    }

    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    pub fn width(&self) -> usize {
        str_display_width(&self.text)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ViewportRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[allow(dead_code)]
impl ViewportRect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn left(self) -> u16 {
        self.x
    }

    pub const fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }

    pub const fn top(self) -> u16 {
        self.y
    }

    pub const fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ListSelection {
    selected: Option<usize>,
    offset: usize,
}

#[allow(dead_code)]
impl ListSelection {
    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index;
        if index.is_none() {
            self.offset = 0;
        }
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn offset_mut(&mut self) -> &mut usize {
        &mut self.offset
    }

    pub fn with_selected(mut self, index: Option<usize>) -> Self {
        self.select(index);
        self
    }

    pub fn with_offset(mut self, offset: usize) -> Self {
        self.offset = offset;
        self
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct StyledLine {
    pub spans: Vec<StyledSpan>,
}

#[allow(dead_code)]
impl StyledLine {
    pub fn from_spans(spans: Vec<StyledSpan>) -> Self {
        Self { spans }
    }

    pub fn raw(text: impl Into<String>) -> Self {
        Self {
            spans: vec![StyledSpan::raw(text)],
        }
    }

    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            spans: vec![StyledSpan::styled(text, style)],
        }
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(StyledSpan::width).sum()
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }
}

impl std::fmt::Display for StyledLine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for span in &self.spans {
            f.write_str(&span.text)?;
        }
        Ok(())
    }
}
