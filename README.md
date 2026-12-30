# micro-ide

[![CI](https://github.com/hector6872/micro-ide/actions/workflows/ci.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/ci.yml)
[![Security Audit](https://github.com/hector6872/micro-ide/actions/workflows/audit.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/audit.yml)
[![Release](https://github.com/hector6872/micro-ide/actions/workflows/release.yml/badge.svg)](https://github.com/hector6872/micro-ide/actions/workflows/release.yml)
[![Latest Release](https://img.shields.io/github/v/release/hector6872/micro-ide)](https://github.com/hector6872/micro-ide/releases/latest)
[![License: MIT](https://img.shields.io/github/license/hector6872/micro-ide)](LICENSE.md)

A lightweight, cross-platform (macOS, Linux, and Windows) TUI written in Rust built around AI coding agents — run CLI agents, review their Git changes live, make quick edits, and use an integrated terminal in a single binary.

> [!NOTE]
> **Pre-built binaries** for macOS, Linux, and Windows are available on the [GitHub Releases](https://github.com/hector6872/micro-ide/releases) page ([latest release](https://github.com/hector6872/micro-ide/releases/latest)) — download and run the binary directly without installing Rust or building from source.

<p align="center">
  <img src="docs/images/micro-ide-main.png" alt="micro-ide workspace" width="49%" />
  <img src="docs/images/micro-ide-palette.png" alt="micro-ide Command Palette" width="49%" />
</p>

<p align="center"><sub>Screenshots from version <code>1.0.0</code>.</sub></p>

## Features

### Git & Diff
- **Modified files (`git status`)**: per-file `+N -M` diff stats, quick edit, open in app/folder, and single-file or full revert.
- **Live Git Diff**: staged, unstaged, and untracked file diffs with syntax coloring, line numbers, horizontal scroll, line wrap, and ignore-whitespace mode.
- **Commit history (`git log`)**: paginated log with sync indicators (`↑`/`↓`/`✓`), branch-only filter, full commit message modal, commit diff vs parent, compare with working tree, copy hash, open in browser, tags (with optional push), and soft/hard reset.
- **Branch Diff / PR Preview**: review all changed files and diffs against any target branch (default `main`) with live branch search.
- **Quick Git actions**: Commit All (with optional Commit & Push), Push (with `--force-with-lease` option), Pull, and manual Refresh.
- **Git Worktrees**: list, switch in place, open in a new window, or delete linked worktrees (with `--force` and branch deletion options).
- **Automatic & async refresh**: file-system watcher (including worktrees) and background Git operations so the UI never blocks.

### AI Agents & Terminals
- **AI Agent side panel**: collapsible left/right PTY panel for `Claude`, `Antigravity`, `Codex`, `OpenCode`, `Pi`, or custom launchers, with new/resume session, per-project auto-launch (`Alt+S` prompt), folder-mismatch warning, and turn-completion notifications (bell + blink when unfocused).
- **Agent Local Queue**: persistent per-project queue to draft, edit, reorder, copy, insert, or send prompts to the active agent.
- **Agent Passthrough Mode**: forward all keystrokes straight to the running agent.
- **Split Local & Remote terminals**: local shell side-by-side with SSH (auto-discovered from `~/.ssh/config`) or auxiliary local (`AUX`) shell, mouse scrollback, favorite commands modal, external OS terminal launch, and maximize/restore toggle.

### Editor & Markdown
- **Floating quick editor**: inline editing with text selection (keyboard/mouse/double-click), word navigation, clipboard copy/cut/paste, undo/redo, search, go-to-line, and configurable indentation.
- **Markdown Preview & Browser**: terminal-styled `.md` viewer (from files, diffs, commits, or recursive 3-pane browser) with synced heading outline, GFM tables, syntax-highlighted code blocks, GitHub alerts, clickable links, search, wrap/URL toggles, and quick jump to edit.

### Workspace & Customization
- **Dynamic layout**: 100% zoom on any focused panel, interactive `Layout: Resize Mode` (with optional `SAVE LAYOUT` confirmation modal on exit), plus `Layout: Save` and `Layout: Reset` commands.
- **Projects & Recents**: project switcher with live search, modification-time sorting, `[LAST]` tracking, automatic startup Recents modal (`-r`/`-R`), and `Alt+B` status-bar prompt to save new folders.
- **Command Palette**: fuzzy-filterable global and modal-contextual commands with `[LAST]` action pinning.
- **Mouse & multi-window**: panel-scoped drag/double-click text selection (with auto-copy toggle), wheel scrolling, and `App: New Instance`.
- **Layered configuration**: `Default → Global → Local` (`.micro-ide/settings.json`) with inline editor & live validation, custom keybindings (`keybindings.json` with per-OS overrides), and custom themes (`themes/*.json`).
- **Update notifications & self-update**: non-blocking startup check (24h cache, toggleable via `check_for_updates`) with a clickable `[↑ vX.Y.Z]` status-bar badge, `App: Check for Updates` in the Command Palette, and in-place CLI updates via `micro-ide update` (with SHA-256 checksum verification).

> See [Keyboard Shortcuts & Mouse](docs/SHORTCUTS.md), [Configuration](docs/SETTINGS.md), and [Themes](docs/THEME.md) for full details.

---

## Pre-built Binaries

Download the latest binary from [GitHub Releases](https://github.com/hector6872/micro-ide/releases/latest), or install via terminal:

**macOS (Apple Silicon):**
```bash
curl -fsSL https://github.com/hector6872/micro-ide/releases/latest/download/micro-ide-macos-arm64.tar.gz | tar -xz
sudo mv micro-ide /usr/local/bin/
```

**macOS (Intel):**
```bash
curl -fsSL https://github.com/hector6872/micro-ide/releases/latest/download/micro-ide-macos-x86_64.tar.gz | tar -xz
sudo mv micro-ide /usr/local/bin/
```

**Linux (x86_64):**
```bash
curl -fsSL https://github.com/hector6872/micro-ide/releases/latest/download/micro-ide-linux-x86_64.tar.gz | tar -xz
sudo mv micro-ide /usr/local/bin/
```

> [!NOTE]
> **macOS Gatekeeper (`Apple could not verify "micro-ide"...`):** Installing with `curl` above avoids macOS quarantine attributes. If you downloaded the archive through a web browser instead, macOS will block the unsigned binary on first launch. Remove the quarantine attribute or allow it in System Settings:
> ```bash
> xattr -d com.apple.quarantine /path/to/micro-ide
> ```
> Or go to **System Settings → Privacy & Security** and click **Open Anyway**.

### Updating

If you installed a pre-built binary, update it in place at its current location (e.g. `~/bin/micro-ide` or `/usr/local/bin/micro-ide`):

```bash
micro-ide update           # Downloads the latest GitHub release, verifies SHA-256, and replaces the binary
micro-ide --check-update   # Checks if a newer release is available without modifying anything
```

If the binary is installed in a root-owned directory such as `/usr/local/bin`, run `sudo micro-ide update`. Inside the TUI, `micro-ide` also checks for updates in the background once every 24 hours (configurable via `check_for_updates` in `settings.json` or `MICRO_IDE_NO_UPDATE_CHECK=1`) and shows a clickable `[↑ vX.Y.Z]` badge in the status bar — or run `App: Check for Updates` from the Command Palette (`Ctrl+P`).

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

You can also pass a target directory or CLI flags:

```bash
micro-ide [PATH]              # Open a specific directory (defaults to current directory)
micro-ide update              # Download and install the latest release in place (also: --update)
micro-ide --check-update      # Check if a newer release is available and exit
micro-ide --recents           # or: -r — always open the Recents modal on startup
micro-ide --no-recents        # or: -R — do not open the Recents modal on startup
micro-ide --help              # or: -h — show CLI usage and exit
micro-ide --version           # or: -V — print installed version and exit
```

> **Tip:** `micro-ide` stores per-project state (such as local settings in `.micro-ide/settings.json` and the Agent Local Queue in `.micro-ide/queue.json`) inside `.micro-ide/`. Adding `.micro-ide/` to your repository's `.gitignore` (or global gitignore) is recommended so these files are not tracked by Git.

> **Tip (macOS):** If you launch `micro-ide` by double-clicking the binary in Finder, `Terminal.app` keeps the window open (`[Process completed]`) after you quit. To close it automatically, go to **Terminal → Settings → Profiles → Shell → When the shell exits** and select **Close if the shell exited cleanly** (or **Close the window**). Also, `micro-ide` updates the terminal window title to `micro-ide — <repo-or-folder>` whenever you switch projects, worktrees, or folders; in `Terminal.app`, you can customize which extra details appear alongside it (such as active process name or dimensions) under **Terminal → Settings → Profiles → Window → Title**.

- [Keyboard Shortcuts & Mouse](docs/SHORTCUTS.md) — panel navigation, Git actions, Command Palette, editor, and Agent panel controls.

---

## Configuration & Themes

- [Configuration (`settings.json`)](docs/SETTINGS.md) — panel proportions, agent launchers, editor indentation, and reload behavior.
- [Keyboard Shortcuts & `keybindings.json`](docs/SHORTCUTS.md) — default shortcuts and custom keybindings configuration.
- [Theme Configuration](docs/THEME.md) — custom color schemes via `themes/default.json`.

---

## License

This project is licensed under the MIT License — see [LICENSE.md](LICENSE.md) for details.
