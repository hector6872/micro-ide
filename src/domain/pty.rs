//! Presentation-agnostic PTY session and vt100 terminal emulation engine.

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    num::NonZeroU16,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use std::fs;
use vt100::Parser;

use crate::domain::{
    input::{KeyCode, KeyEvent, KeyModifiers},
    os::{default_shell, shell_quote_path},
    style::ViewportRect,
};

/// Approximate terminal column width of a single Unicode scalar value without depending on `ratatui`.
fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp == 0 || cp < 0x20 || (0x7f..0xa0).contains(&cp) {
        return 0;
    }
    // Common zero-width combining marks and variation selectors
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    // East Asian Wide / Fullwidth and common emoji blocks
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

pub fn vt100_dim(v: u16) -> NonZeroU16 {
    NonZeroU16::new(v).unwrap_or(NonZeroU16::MIN)
}

pub fn new_vt100_parser(rows: u16, cols: u16, scrollback: usize) -> Parser {
    Parser::new(vt100_dim(rows), vt100_dim(cols), scrollback)
}


pub const SYNC_BEGIN: &[u8] = b"\x1b[?2026h";
pub const SYNC_END: &[u8] = b"\x1b[?2026l";
pub const SYNC_MAX_BYTES: usize = 256 * 1024;
pub const SYNC_MAX_DURATION: Duration = Duration::from_millis(50);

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

pub fn needs_vt100_normalization(data: &[u8]) -> bool {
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

pub fn push_rgb_sgr(out: &mut Vec<String>, code: &str, r: &str, g: &str, b: &str) {
    out.push(code.to_string());
    out.push("2".to_string());
    out.push(if r.is_empty() { "0" } else { r }.to_string());
    out.push(if g.is_empty() { "0" } else { g }.to_string());
    out.push(if b.is_empty() { "0" } else { b }.to_string());
}

pub fn normalize_sgr_params(params: &[u8], out: &mut Vec<u8>) {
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

pub fn normalize_vt100_sequences(data: &[u8]) -> std::borrow::Cow<'_, [u8]> {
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
pub struct Vt100StreamState {
    pub insert_mode: bool,
}

/// Process PTY output through `normalize_vt100_sequences` and emulate ANSI
/// sequences that `vt100` 0.16 ignores (`CBT`/`CHT` tab stops and `IRM` insert mode).
#[cfg(test)]
pub fn process_vt100_bytes(parser: &mut Parser, data: &[u8]) {
    let mut state = Vt100StreamState::default();
    process_vt100_bytes_with_state(parser, &mut state, data);
}

pub fn process_vt100_bytes_with_state(parser: &mut Parser, state: &mut Vt100StreamState, data: &[u8]) {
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
                            let cols = cols.get();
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
                let w = char_display_width(ch);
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
                        found = (len, char_display_width(ch));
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
pub struct SyncOutputBuffer {
    pub buf: Vec<u8>,
    pub in_sync: bool,
    pub sync_started: Instant,
}

impl SyncOutputBuffer {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            in_sync: false,
            sync_started: Instant::now(),
        }
    }

    pub fn push(&mut self, data: &[u8], mut emit: impl FnMut(&[u8])) {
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
pub enum BelDetectorState {
    #[default]
    Normal,
    Esc,
    InString,
    InStringEsc,
}

#[derive(Default)]
pub struct StandaloneBelDetector {
    pub state: BelDetectorState,
}

impl StandaloneBelDetector {
    pub fn feed_byte(&mut self, b: u8) -> bool {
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
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        let mut seen = false;
        for &b in bytes {
            if self.feed_byte(b) {
                seen = true;
            }
        }
        seen
    }
}

pub struct PtySession {
    pub master: Box<dyn portable_pty::MasterPty + Send>,
    pub writer: Arc<Mutex<Box<dyn Write + Send>>>,
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    pub parser: Arc<Mutex<Parser>>,
    pub reader_done: Arc<AtomicBool>,
    pub output_seq: Arc<AtomicU64>,
    pub bel_seen: Arc<AtomicBool>,
    pub size: (u16, u16),
}

pub fn process_cwd(pid: u32) -> Option<PathBuf> {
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

pub fn outer_supports_truecolor() -> bool {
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


impl PtySession {
    pub fn spawn(command: Option<&str>, size: (u16, u16)) -> Result<Self, Box<dyn std::error::Error>> {
        Self::spawn_in_dir(command, size, None)
    }

    pub fn spawn_in_dir(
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

    pub fn current_cwd(&self) -> Option<PathBuf> {
        self.child.process_id().and_then(process_cwd)
    }

    pub fn spawn_ssh(host: &str, size: (u16, u16)) -> Result<Self, Box<dyn std::error::Error>> {
        let mut cmd = CommandBuilder::new("ssh");
        cmd.arg(host);
        cmd.cwd(std::env::current_dir()?);
        Self::spawn_builder(cmd, size)
    }

    pub fn spawn_builder(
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
        let parser = Arc::new(Mutex::new(new_vt100_parser(rows, cols, PTY_SCROLLBACK_LEN)));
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

    pub fn output_seq(&self) -> u64 {
        self.output_seq.load(Ordering::Acquire)
    }

    pub fn take_bel_seen(&self) -> bool {
        self.bel_seen.swap(false, Ordering::AcqRel)
    }

    pub fn try_wait_exit(&mut self) -> Option<portable_pty::ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    pub fn has_exited(&mut self) -> bool {
        self.try_wait_exit().is_some()
    }

    /// Wait briefly for the PTY reader thread to flush trailing error output, then return non-empty lines.
    pub fn collect_output_summary(&self) -> String {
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

    pub fn send_cd(&self, path: &Path) {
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

    pub fn resize_if_needed(&mut self, rows: u16, cols: u16) {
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
                .set_size(vt100_dim(rows), vt100_dim(cols));
        }
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }

    pub fn write_key(&mut self, key: &KeyEvent) {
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

    pub fn write_paste(&mut self, text: &str) {
        self.parser.lock().unwrap().screen_mut().set_scrollback(0);
        if let Ok(mut w) = self.writer.lock() {
            let _ = write!(w, "\x1b[200~{text}\x1b[201~");
            let _ = w.flush();
        }
    }

    pub fn write_command(&mut self, command: &str) {
        self.parser.lock().unwrap().screen_mut().set_scrollback(0);
        if let Ok(mut w) = self.writer.lock() {
            let _ = write!(w, "{command}\r");
            let _ = w.flush();
        }
    }

    /// Scroll the PTY viewport like a terminal: forward mouse-wheel events when
    /// the child enabled mouse reporting, send arrow keys in alternate-screen
    /// pagers, or adjust the vt100 scrollback buffer in normal screen mode.
    pub fn scroll_mouse(&mut self, up: bool, lines: usize, area: ViewportRect, col: u16, row: u16) {
        scroll_pty_mouse(&self.parser, &self.writer, up, lines, area, col, row);
    }

    /// Scroll the vt100 scrollback buffer by a page when in normal screen mode
    /// (without mouse reporting). Returns `true` if handled locally, or `false`
    /// if the key should be forwarded to the child PTY instead.
    pub fn scroll_page(&mut self, up: bool, lines: usize) -> bool {
        scroll_pty_page(&self.parser, up, lines)
    }
}

pub fn scroll_pty_page(parser: &Arc<Mutex<Parser>>, up: bool, lines: usize) -> bool {
    let mut parser = parser.lock().unwrap();
    let screen = parser.screen();
    if screen.alternate_screen() || screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None {
        return false;
    }
    let step = lines.max(1);
    let cur = screen.scrollback();
    let next = if up {
        cur.saturating_add(step)
    } else {
        cur.saturating_sub(step)
    };
    parser.screen_mut().set_scrollback(next);
    true
}

pub fn scroll_pty_mouse(
    parser: &Arc<Mutex<Parser>>,
    writer: &Arc<Mutex<Box<dyn Write + Send>>>,
    up: bool,
    lines: usize,
    area: ViewportRect,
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

pub fn xterm_modifier(mods: KeyModifiers) -> u8 {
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

pub fn write_csi_letter(writer: &mut dyn Write, m: u8, final_byte: char) {
    if m > 1 {
        let _ = write!(writer, "\x1b[1;{m}{final_byte}");
    } else {
        let _ = write!(writer, "\x1b[{final_byte}");
    }
}

pub fn write_csi_tilde(writer: &mut dyn Write, code: u8, m: u8) {
    if m > 1 {
        let _ = write!(writer, "\x1b[{code};{m}~");
    } else {
        let _ = write!(writer, "\x1b[{code}~");
    }
}

pub fn write_csi_or_ss3(writer: &mut dyn Write, m: u8, final_byte: char, application_cursor: bool) {
    if application_cursor && m == 1 {
        let _ = write!(writer, "\x1bO{final_byte}");
    } else {
        write_csi_letter(writer, m, final_byte);
    }
}

#[cfg(test)]
pub fn write_key_to_writer(writer: &mut dyn Write, key: &KeyEvent) {
    write_key_to_writer_with_mode(writer, key, false);
}

pub fn write_key_to_writer_with_mode(
    writer: &mut dyn Write,
    key: &KeyEvent,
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

