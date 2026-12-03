# micro-ide

[![CI](https://github.com/hector6872/micro-ide/actions/workflows/ci.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/ci.yml)
[![Security Audit](https://github.com/hector6872/micro-ide/actions/workflows/audit.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/audit.yml)
[![Release](https://github.com/hector6872/micro-ide/actions/workflows/release.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/hector6872/micro-ide)](https://github.com/hector6872/micro-ide/releases/latest)
[![License: MIT](https://img.shields.io/github/license/hector6872/micro-ide)](LICENSE.md)

A lightweight, cross-platform (macOS, Linux, and Windows) TUI written in Rust (~15–25 MB RAM) to review Git changes, make quick edits, and use an integrated terminal in a single binary.

## Features

- **Modified files (`git status`)**: navigable list to open any changed file in the floating quick editor.
- **Commit history (`git log`)**: displays the latest 25 commits in the repository.
- **Live Git Diff**: displays the diff for the selected file in `FILES` (including untracked file contents) with scrolling and syntax coloring.
- **Automatic Git refresh**: watches the repository with `notify` (debounced) to automatically update modified files, diff, and history while preserving your diff scroll position.
- **Command Palette**: press `Ctrl+P` or `Cmd+P` from any panel (including the integrated terminal) to filter and run Git, navigation, and app commands.
- **Floating quick editor**: fast inline editing for the selected file (`Ctrl+S` saves and refreshes the diff).
- **Integrated terminal**: launches the system's default shell (`$SHELL` on macOS/Linux or `%COMSPEC%`/`cmd.exe` on Windows) with dynamic resizing and normal `Tab` autocompletion.
- **Minimalist borderless UI**: clean single-line dividers between panels, theme-adaptive active panel headers, and a dedicated bottom status & shortcut bar.
- **Configurable `settings.json`**: customize UI/diff colors and panel proportions, edit `settings.json` inline via the Command Palette (auto-reloaded on `Ctrl+S`), or reload external edits via `Settings: Reload` in the Command Palette.
- **Quick Git actions**: Commit All (`F2`), Git Push (`F3`), Git Pull (`F4`), and manual Refresh (`r`).

---

## Requirements & Installing Rust

You need **Rust** (`cargo` and `rustc`) and a C compiler (to statically compile `libgit2` into the binary).

### macOS

1. Install Xcode Command Line Tools (if not already installed):
   ```bash
   xcode-select --install
   ```
2. Install Rust with **Homebrew** or **rustup**:
   ```bash
   # Option A: Homebrew
   brew install rust

   # Option B: rustup (recommended for managing toolchains)
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

### Linux

1. Make sure you have a C compiler (`gcc` or `clang`) and `pkg-config` (e.g., on Debian/Ubuntu):
   ```bash
   sudo apt update && sudo apt install -y build-essential pkg-config
   ```
2. Install Rust with `rustup`:
   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

### Windows

1. Install **Microsoft C++ Build Tools** (Visual Studio Build Tools with the *Desktop development with C++* workload).
2. Install Rust by downloading and running `rustup-init.exe` from [rustup.rs](https://rustup.rs/) or via `winget`:
   ```powershell
   winget install Rustlang.Rustup
   ```

---

## Building & Installing

Clone or enter the project directory and build in release mode:

```bash
cargo build --release
```

The compiled binary will be located at:
- **macOS / Linux**: `target/release/micro-ide`
- **Windows**: `target\release\micro-ide.exe`

### Global installation

**macOS / Linux:**
```bash
sudo cp target/release/micro-ide /usr/local/bin/
```
*(Alternative without `sudo` using Cargo: `cargo install --path .`, provided `~/.cargo/bin` is in your `PATH`.)*

**Windows:**
```powershell
cargo install --path .
```

---

## Usage

Navigate to any Git repository in your terminal and run:

```bash
micro-ide
```

### Keyboard Shortcuts & Mouse

*(Use `Ctrl` on all platforms, including macOS, since macOS terminal emulators intercept `Cmd+K` / `Cmd+P` at the window level.)*

| Shortcut / Action | Description |
| --- | --- |
| `Left Click` (on any panel) | Switch focus to the clicked panel (`Files`, `History`, `Diff`, or `Terminal`) and select a file in `Files` (updating `Git Diff`) |
| `Mouse Wheel` (in `Diff` / `Files`) | Scroll the Git Diff or move through the modified files list (updating `Git Diff`) |
| `Ctrl+P` | Open or close the Command Palette (works from any panel, including Terminal) |
| `Ctrl+K` or `F6` | Switch focus to the next panel (Files → History → Diff → Terminal) |
| `Ctrl+J` or `F5` | Switch focus to the previous panel (Files ← History ← Diff ← Terminal) |
| `Tab` (in Terminal) | Send `Tab` to the shell for command autocompletion |
| `↑` / `↓` or `j` / `k` | Navigate the file list, scroll the Git Diff, or navigate Command Palette results (`↑` / `↓`) |
| `Enter` | Open the floating quick editor (in Files), run the selected command (in Command Palette), or confirm commit |
| `Ctrl+S` (in Editor) | Save changes, close the editor, and refresh the diff |
| `Esc` | Cancel and close the Command Palette, floating editor, or commit popup |
| `F2` | Open the `Commit All` message popup |
| `F3` | Run `git push` |
| `F4` | Run `git pull` |
| `F7` | Toggle mouse capture ON/OFF (disable to select/copy text freely without holding `Fn`/`Option`/`Shift`) |
| `r` (in Files / Diff) | Manually refresh status, diff, and history (resets diff scroll) |
| `Ctrl+Q` (or `exit` in Terminal) | Quit `micro-ide` |

> **Tip (selecting text with the mouse):** While mouse capture is ON, hold `Fn` (Terminal.app) / `Option` (iTerm2) / `Shift` (VS Code, Ghostty, Linux) while dragging to select and copy text, or press **`F7`** to temporarily turn mouse capture OFF.

---

## Configuration (`settings.json`)

`micro-ide` looks for `.micro-ide/settings.json` in the current repository first, and otherwise creates and uses:
- **macOS / Linux**: `~/.config/micro-ide/settings.json`
- **Windows**: `%APPDATA%\micro-ide\settings.json`

Changes saved from the built-in editor (`Ctrl+S`) apply immediately. When editing `settings.json` from an external editor, run `Settings: Reload` in the Command Palette (`Ctrl+P`) when you're ready to apply them.

Default configuration:

```json
{
  "theme": "themes/default.json",
  "top_height_percent": 65,
  "sidebar_width_percent": 32,
  "files_height_percent": 45,
  "tab_size": 2,
  "insert_spaces": true
}
```

- **Theme**: set `"theme"` to a JSON file path (absolute, `~/...`, or relative to `settings.json`). On first run, `micro-ide` also creates `themes/default.json` next to `settings.json` (and a reference copy is included in [`themes/default.json`](themes/default.json)). If `"theme"` is omitted, empty, or fails to load, built-in default colors are used.
  - By default `bg_color` and `fg_color` are `"reset"` (inheriting the terminal's background and foreground), and any color defined in the theme JSON overrides the default.
  - Supports standard terminal names (`yellow`, `cyan`, `darkgray`, `reset`, etc.), `#RRGGBB` hex values, or 256-color indices (`"0"`–`"255"`).

Default theme (`themes/default.json`):

```json
{
  "bg_color": "reset",
  "fg_color": "reset",
  "accent_color": "yellow",
  "palette_color": "cyan",
  "palette_select_bg": "darkgray",
  "palette_select_fg": "white",
  "divider_color": "darkgray",
  "status_color": "gray",
  "muted_color": "darkgray",
  "stop_color": "red",
  "diff_add_color": "green",
  "diff_del_color": "red",
  "diff_hunk_color": "cyan"
}
```
- **Layout percentages**: `top_height_percent`, `sidebar_width_percent`, and `files_height_percent` are clamped to `20`–`80`.
- **Editor indentation**: `tab_size` is clamped to `1`–`16`, and `insert_spaces` controls whether `Tab` inserts spaces (`true`) or a literal `\t` (`false`).

---

## License

This project is licensed under the MIT License — see [LICENSE.md](LICENSE.md) for details.
