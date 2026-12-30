//! OS, path, shell, and external-app launching helpers (presentation-agnostic).

use git2::Repository;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

pub fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
    }
}

pub fn shell_display_name(shell_path: &str) -> String {
    Path::new(shell_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(shell_path)
        .to_string()
}

pub fn default_file_manager_name() -> &'static str {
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

pub fn files_open_button_label(custom_command: Option<&str>) -> &'static str {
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
pub struct FolderOpenSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

pub fn normalize_path(path: &Path) -> PathBuf {
    path.components().collect()
}

pub fn resolve_repo_root_from(dir: &Path) -> PathBuf {
    if let Ok(repo) = Repository::discover(dir)
        && let Some(workdir) = repo.workdir()
    {
        return normalize_path(workdir);
    }
    normalize_path(dir)
}

pub fn resolve_repo_root() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_repo_root_from(&cwd)
}

pub fn format_terminal_title(root: &Path) -> String {
    let name = root
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .map(|n| n.to_string())
        .unwrap_or_else(|| root.display().to_string());
    format!("micro-ide — {name}")
}

pub fn is_apple_terminal() -> bool {
    std::env::var("TERM_PROGRAM").is_ok_and(|tp| tp == "Apple_Terminal")
}

pub fn percent_encode_osc7_path(path: &Path) -> String {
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

pub fn format_osc7_sequence(root: &Path, host: &str) -> String {
    let encoded = percent_encode_osc7_path(root);
    format!("\x1b]7;file://{host}{encoded}\x07")
}


pub fn expand_project_path(raw: &str) -> PathBuf {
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

pub fn project_display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}


pub fn shell_quote_path(path: &Path) -> String {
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

pub fn expand_folder_command_template(template: &str, root: &Path) -> String {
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

pub fn build_open_folder_spec(custom_command: Option<&str>, root: &Path) -> FolderOpenSpec {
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

pub fn build_open_file_spec(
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

pub fn build_new_instance_spec(exe: &Path, root: &Path) -> FolderOpenSpec {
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

pub fn build_external_terminal_spec(dir: &Path) -> FolderOpenSpec {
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

pub fn spawn_open_folder(spec: &FolderOpenSpec) -> Result<(), String> {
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

pub fn open_url(url: &str) -> Result<(), String> {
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


pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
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

pub fn read_from_clipboard() -> Result<String, String> {
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbpaste", &[])];
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] =
        &[("powershell", &["-NoProfile", "-Command", "Get-Clipboard"])];
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-selection", "clipboard", "-o"]),
        ("xsel", &["--clipboard", "--output"]),
    ];

    let mut last_err = "no clipboard tool available".to_string();
    for (cmd, args) in candidates {
        match Command::new(cmd)
            .args(*args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                #[cfg(target_os = "windows")]
                let text = text
                    .strip_suffix("\r\n")
                    .or_else(|| text.strip_suffix('\n'))
                    .unwrap_or(&text)
                    .to_string();
                return Ok(text);
            }
            Ok(output) => last_err = format!("{cmd} exited with {}", output.status),
            Err(err) => last_err = err.to_string(),
        }
    }
    Err(last_err)
}
