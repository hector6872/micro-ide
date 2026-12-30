//! Mappers translating between presentation-agnostic `domain` types and `ratatui`/`crossterm`.

use crossterm::event as ct;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::domain::git::FileStatus;
use crate::domain::input::{
    KeyCode as DomainKeyCode, KeyEvent as DomainKeyEvent, KeyModifiers as DomainKeyModifiers,
};
use crate::domain::style::{
    DomainColor, ListSelection, StyledLine, StyledSpan, TextModifier, TextStyle, ViewportRect,
};
use crate::domain::theme::Theme;

pub fn to_ratatui_list_state(sel: &ListSelection) -> ratatui::widgets::ListState {
    ratatui::widgets::ListState::default()
        .with_offset(sel.offset())
        .with_selected(sel.selected())
}

pub fn sync_from_ratatui_list_state(
    sel: &mut ListSelection,
    state: &ratatui::widgets::ListState,
) {
    sel.select(state.selected());
    *sel.offset_mut() = state.offset();
}

pub trait FileStatusUiExt {
    fn color(self, theme: &Theme) -> Color;
}

impl FileStatusUiExt for FileStatus {
    fn color(self, theme: &Theme) -> Color {
        self.domain_color(theme).into()
    }
}

impl From<ratatui::layout::Rect> for ViewportRect {
    fn from(rect: ratatui::layout::Rect) -> Self {
        Self::new(rect.x, rect.y, rect.width, rect.height)
    }
}

impl From<DomainColor> for Color {
    fn from(color: DomainColor) -> Self {
        to_ratatui_color(color)
    }
}

pub fn to_ratatui_color(color: DomainColor) -> Color {
    match color {
        DomainColor::Reset => Color::Reset,
        DomainColor::Black => Color::Black,
        DomainColor::Red => Color::Red,
        DomainColor::Green => Color::Green,
        DomainColor::Yellow => Color::Yellow,
        DomainColor::Blue => Color::Blue,
        DomainColor::Magenta => Color::Magenta,
        DomainColor::Cyan => Color::Cyan,
        DomainColor::Gray => Color::Gray,
        DomainColor::DarkGray => Color::DarkGray,
        DomainColor::LightRed => Color::LightRed,
        DomainColor::LightGreen => Color::LightGreen,
        DomainColor::LightYellow => Color::LightYellow,
        DomainColor::LightBlue => Color::LightBlue,
        DomainColor::LightMagenta => Color::LightMagenta,
        DomainColor::LightCyan => Color::LightCyan,
        DomainColor::White => Color::White,
        DomainColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
        DomainColor::Indexed(idx) => Color::Indexed(idx),
    }
}

#[allow(dead_code)]
pub fn to_ratatui_modifier(modifier: TextModifier) -> Modifier {
    let mut out = Modifier::empty();
    if modifier.contains(TextModifier::BOLD) {
        out |= Modifier::BOLD;
    }
    if modifier.contains(TextModifier::DIM) {
        out |= Modifier::DIM;
    }
    if modifier.contains(TextModifier::ITALIC) {
        out |= Modifier::ITALIC;
    }
    if modifier.contains(TextModifier::UNDERLINED) {
        out |= Modifier::UNDERLINED;
    }
    if modifier.contains(TextModifier::REVERSED) {
        out |= Modifier::REVERSED;
    }
    if modifier.contains(TextModifier::CROSSED_OUT) {
        out |= Modifier::CROSSED_OUT;
    }
    out
}

#[allow(dead_code)]
pub fn to_ratatui_style(style: TextStyle) -> Style {
    let mut out = Style::default();
    if let Some(fg) = style.fg {
        out = out.fg(to_ratatui_color(fg));
    }
    if let Some(bg) = style.bg {
        out = out.bg(to_ratatui_color(bg));
    }
    if !style.modifiers.is_empty() {
        out = out.add_modifier(to_ratatui_modifier(style.modifiers));
    }
    out
}

#[allow(dead_code)]
pub fn to_ratatui_span(span: &StyledSpan) -> Span<'static> {
    Span::styled(span.text.clone(), to_ratatui_style(span.style))
}

pub fn to_ratatui_line(line: &StyledLine) -> Line<'static> {
    Line::from(line.spans.iter().map(to_ratatui_span).collect::<Vec<_>>())
}

pub fn to_ratatui_lines(lines: &[StyledLine]) -> Vec<Line<'static>> {
    lines.iter().map(to_ratatui_line).collect()
}

pub fn from_crossterm_modifiers(modifiers: ct::KeyModifiers) -> DomainKeyModifiers {
    let mut out = DomainKeyModifiers::NONE;
    if modifiers.contains(ct::KeyModifiers::SHIFT) {
        out |= DomainKeyModifiers::SHIFT;
    }
    if modifiers.contains(ct::KeyModifiers::CONTROL) {
        out |= DomainKeyModifiers::CONTROL;
    }
    if modifiers.contains(ct::KeyModifiers::ALT) {
        out |= DomainKeyModifiers::ALT;
    }
    if modifiers.contains(ct::KeyModifiers::SUPER) {
        out |= DomainKeyModifiers::SUPER;
    }
    out
}

pub fn from_crossterm_key_code(code: ct::KeyCode) -> Option<DomainKeyCode> {
    match code {
        ct::KeyCode::Backspace => Some(DomainKeyCode::Backspace),
        ct::KeyCode::Enter => Some(DomainKeyCode::Enter),
        ct::KeyCode::Left => Some(DomainKeyCode::Left),
        ct::KeyCode::Right => Some(DomainKeyCode::Right),
        ct::KeyCode::Up => Some(DomainKeyCode::Up),
        ct::KeyCode::Down => Some(DomainKeyCode::Down),
        ct::KeyCode::Home => Some(DomainKeyCode::Home),
        ct::KeyCode::End => Some(DomainKeyCode::End),
        ct::KeyCode::PageUp => Some(DomainKeyCode::PageUp),
        ct::KeyCode::PageDown => Some(DomainKeyCode::PageDown),
        ct::KeyCode::Tab => Some(DomainKeyCode::Tab),
        ct::KeyCode::BackTab => Some(DomainKeyCode::BackTab),
        ct::KeyCode::Delete => Some(DomainKeyCode::Delete),
        ct::KeyCode::Insert => Some(DomainKeyCode::Insert),
        ct::KeyCode::F(n) => Some(DomainKeyCode::F(n)),
        ct::KeyCode::Char(c) => Some(DomainKeyCode::Char(c)),
        ct::KeyCode::Esc => Some(DomainKeyCode::Esc),
        ct::KeyCode::Null => Some(DomainKeyCode::Null),
        _ => None,
    }
}

pub fn from_crossterm_key_event(key: &ct::KeyEvent) -> Option<DomainKeyEvent> {
    let code = from_crossterm_key_code(key.code)?;
    Some(DomainKeyEvent::new(
        code,
        from_crossterm_modifiers(key.modifiers),
    ))
}

pub trait ShortcutMatchExt {
    fn matches_crossterm(&self, key: &ct::KeyEvent) -> bool;
}

impl ShortcutMatchExt for crate::domain::input::ShortcutBinding {
    fn matches_crossterm(&self, key: &ct::KeyEvent) -> bool {
        from_crossterm_key_event(key).is_some_and(|ev| self.matches(&ev))
    }
}

impl ShortcutMatchExt for crate::domain::input::KeyChord {
    fn matches_crossterm(&self, key: &ct::KeyEvent) -> bool {
        from_crossterm_key_event(key).is_some_and(|ev| self.matches(&ev))
    }
}

pub fn is_text_input_char_ct(key: &ct::KeyEvent, c: char) -> bool {
    from_crossterm_key_event(key)
        .is_some_and(|ev| crate::domain::input::is_text_input_char(&ev, c))
}

#[cfg(test)]
pub fn option_as_meta_panel_hint_ct(key: &ct::KeyEvent) -> Option<String> {
    from_crossterm_key_event(key)
        .and_then(|ev| crate::domain::input::option_as_meta_panel_hint(&ev))
}

#[cfg(test)]
pub fn option_meta_symbol_hint_ct(key: &ct::KeyEvent) -> Option<String> {
    from_crossterm_key_event(key)
        .and_then(|ev| crate::domain::input::option_meta_symbol_hint(&ev))
}

pub fn page_nav_direction_ct(
    key: &ct::KeyEvent,
    allow_alt_arrows: bool,
) -> Option<crate::domain::editor::PageDir> {
    from_crossterm_key_event(key)
        .and_then(|ev| crate::domain::input::page_nav_direction(&ev, allow_alt_arrows))
}

pub fn pty_scrollback_page_dir_ct(key: &ct::KeyEvent) -> Option<crate::domain::editor::PageDir> {
    from_crossterm_key_event(key)
        .and_then(|ev| crate::domain::input::pty_scrollback_page_dir(&ev))
}

pub fn macos_option_meta_hint_ct(key: &ct::KeyEvent) -> Option<String> {
    from_crossterm_key_event(key).and_then(|ev| crate::domain::input::macos_option_meta_hint(&ev))
}

pub fn handle_single_line_input_key_ct(
    buf: &mut String,
    cursor: &mut usize,
    key: &ct::KeyEvent,
    digits_only: bool,
) -> bool {
    from_crossterm_key_event(key).is_some_and(|ev| {
        crate::domain::input::handle_single_line_input_key(buf, cursor, &ev, digits_only)
    })
}

pub trait AppCrosstermExt {
    fn handle_editor_key_ct(
        &mut self,
        key: &ct::KeyEvent,
        path: &str,
        editor_inner_area: ratatui::layout::Rect,
    );
    fn matches_agent_passthrough_shortcut_ct(&self, key: &ct::KeyEvent) -> bool;
    fn handle_agent_queue_key_ct(&mut self, key: &ct::KeyEvent);
    fn handle_agent_queue_input_key_ct(&mut self, key: &ct::KeyEvent);
    fn maybe_hint_macos_option_as_meta_ct(&mut self, key: &ct::KeyEvent);
    fn handle_global_focus_shortcut_ct(&mut self, key: &ct::KeyEvent) -> bool;
    fn handle_tag_modal_key_ct(&mut self, key: &ct::KeyEvent);
    #[cfg(test)]
    fn handle_commit_popup_key_ct(&mut self, key: &ct::KeyEvent);
    fn handle_commit_popup_key_with_width_ct(&mut self, key: &ct::KeyEvent, wrap_width: usize);
}

impl AppCrosstermExt for crate::domain::app::App {
    fn handle_editor_key_ct(
        &mut self,
        key: &ct::KeyEvent,
        path: &str,
        editor_inner_area: ratatui::layout::Rect,
    ) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_editor_key(&ev, path, editor_inner_area.into());
        }
    }

    fn matches_agent_passthrough_shortcut_ct(&self, key: &ct::KeyEvent) -> bool {
        from_crossterm_key_event(key)
            .is_some_and(|ev| self.matches_agent_passthrough_shortcut(&ev))
    }

    fn handle_agent_queue_key_ct(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_agent_queue_key(&ev);
        }
    }

    fn handle_agent_queue_input_key_ct(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_agent_queue_input_key(&ev);
        }
    }

    fn maybe_hint_macos_option_as_meta_ct(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.maybe_hint_macos_option_as_meta(&ev);
        }
    }

    fn handle_global_focus_shortcut_ct(&mut self, key: &ct::KeyEvent) -> bool {
        from_crossterm_key_event(key).is_some_and(|ev| self.handle_global_focus_shortcut(&ev))
    }

    fn handle_tag_modal_key_ct(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_tag_modal_key(&ev);
        }
    }

    #[cfg(test)]
    fn handle_commit_popup_key_ct(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_commit_popup_key(&ev);
        }
    }

    fn handle_commit_popup_key_with_width_ct(&mut self, key: &ct::KeyEvent, wrap_width: usize) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.handle_commit_popup_key_with_width(&ev, wrap_width);
        }
    }
}
