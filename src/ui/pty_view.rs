//! Ratatui rendering and crossterm input adapters for `domain::pty::PtySession`.

use crossterm::event as ct;
use ratatui::{
    layout::{Position, Rect},
    style::{Color, Modifier, Style},
};

use crate::domain::pty::PtySession;
use crate::ui::mapper::from_crossterm_key_event;

pub trait PtyCrosstermExt {
    fn write_crossterm_key(&mut self, key: &ct::KeyEvent);
    fn scroll_mouse_rect(&mut self, up: bool, lines: usize, area: Rect, col: u16, row: u16);
}

impl PtyCrosstermExt for PtySession {
    fn write_crossterm_key(&mut self, key: &ct::KeyEvent) {
        if let Some(ev) = from_crossterm_key_event(key) {
            self.write_key(&ev);
        }
    }

    fn scroll_mouse_rect(&mut self, up: bool, lines: usize, area: Rect, col: u16, row: u16) {
        self.scroll_mouse(up, lines, area.into(), col, row);
    }
}

pub fn rgb_to_xterm256(r: u8, g: u8, b: u8) -> u8 {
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

pub fn quantize_color_to_256(c: Color) -> Color {
    match c {
        Color::Rgb(r, g, b) => Color::Indexed(rgb_to_xterm256(r, g, b)),
        other => other,
    }
}

pub fn quantize_buffer_rgb_to_256(buf: &mut ratatui::buffer::Buffer) {
    let area = buf.area;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buf[(x, y)];
            cell.fg = quantize_color_to_256(cell.fg);
            cell.bg = quantize_color_to_256(cell.bg);
        }
    }
}


pub fn map_vt100_color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

pub fn draw_vt100_screen(screen: &vt100::Screen, area: Rect, buf: &mut ratatui::buffer::Buffer) {
    for row in 0..area.height {
        for col in 0..area.width {
            let Some(screen_cell) = screen.cell(row, col) else {
                continue;
            };
            let buf_cell = &mut buf[(area.x + col, area.y + row)];
            if screen_cell.has_contents() {
                buf_cell.set_symbol(screen_cell.contents());
            }
            let mut modifier = Modifier::empty();
            if screen_cell.bold() {
                modifier |= Modifier::BOLD;
            }
            if screen_cell.italic() {
                modifier |= Modifier::ITALIC;
            }
            if screen_cell.underline() {
                modifier |= Modifier::UNDERLINED;
            }
            if screen_cell.inverse() {
                modifier |= Modifier::REVERSED;
            }
            if screen_cell.dim() {
                modifier |= Modifier::DIM;
            }
            buf_cell.set_style(
                Style::reset()
                    .fg(map_vt100_color(screen_cell.fgcolor()))
                    .bg(map_vt100_color(screen_cell.bgcolor()))
                    .add_modifier(modifier),
            );
        }
    }
}

pub fn render_pty_screen(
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
    // Never write a block glyph ('█', '▁', '▏') into the buffer:
    // selecting/copying from the terminal would copy that glyph instead of the
    // underlying character or space. Highlight the unfocused cursor cell with
    // a subtle underline instead of a solid background so it is clearly distinct
    // from the active native cursor on both light and dark themes.
    draw_vt100_screen(screen, area, f.buffer_mut());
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


pub fn render_pty_widget(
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

