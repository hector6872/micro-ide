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

- **Modified files (`git status`)**: navigable list with per-file diff stats (`+N -M`) to open any changed file in the floating quick editor or in your configured app, open the repo folder, or revert changes (single file or all, with confirmation).
- **Commit history (`git log`)**: navigable and paginated commit list with local/remote indicators (`↑` local only, `↓` remote only, `✓` synced) on the current branch, `…` indicator for commits with a message body, on-demand full commit message modal (`i` with copy hash and wrap toggle), commit diff vs parent (`d`) and compare commit with working tree (`w`) previews (inheriting `diff_ignore_whitespace` as `[ignore-ws]` and `diff_wrap` from `GIT DIFF`), branch-only filter (`b`), bottom info bar details (branch, date, author), commit hash copy (`c`), opening the repo or commits in the browser (`o` / `Enter` / `F9`), creating Git tags (`t` / `Git: Add Tag to Commit`, with optional push), and soft/hard reset to the selected commit via Command Palette (`Git: Soft Reset to Commit`, `Git: Hard Reset to Commit`, with confirmation).
- **Live Git Diff**: displays the diff for the selected file in `FILES` (including staged vs `HEAD` and untracked file contents) with aligned line numbers, vertical/horizontal scrolling, optional line wrap, `[ignore-ws]` / `[wrap]` title indicators, and syntax coloring.
- **Branch Diff / PR Preview (`Git: Branch Diff / PR Preview` in Command Palette)**: contextual modal (prioritized when `Files`, `History`, or `Diff` is focused) to review all changed files and diffs of the current branch against a selectable target branch (defaulting to `main`) with per-file `+N -M` stats, live branch search, line wrap toggle (inherited from `diff_wrap`), and Diff-pane horizontal scrolling (`←`/`→`, `Shift + Mouse Wheel`, or trackpad horizontal scroll).
- **Automatic & async Git refresh**: watches the repository (including linked worktrees' gitdir and shared refs) with `notify` (debounced) and runs Git/worktree operations asynchronously so the UI stays responsive while preserving your diff scroll position.
- **Command Palette**: filter and run Git, navigation, and app commands from any panel (including the integrated terminal), with context-aware actions for the active panel or modal and in-memory `[LAST]` command pinning (tracked separately for the global palette and each modal's contextual palette).
- **Floating quick editor**: fast inline editing for the selected file with text selection (keyboard `Shift`, mouse drag, double-click, `Ctrl+A`), word navigation/deletion, clipboard copy/cut/paste (including bracketed paste), undo/redo (`Ctrl+Z`/`Ctrl+Y`), search, go-to-line, configurable indentation, and automatic diff refresh on save.
- **Markdown Preview modal (`p`, `File: Preview README.md`, or `File: Browse Markdown Files`)**: terminal-styled preview for `.md` / `.markdown` / `.mdx` files from `FILES`, `DIFF`, any file list modal (`Branch Diff`, `Commit Diff`, `Compare with Working Tree`, reading commit snapshots directly from Git), or the recursive 3-pane Markdown browser (`Files | Summary | Preview`), featuring a persisted left **Summary** heading outline (`s`, `Tab` / click to jump, synced on scroll), responsive GFM tables, syntax-highlighted fenced code blocks, GitHub alerts, clickable links (open in browser, preview relative `.md`, or copy URL), source line numbers, search (`Ctrl+F` / `F3`), go-to-line (`Ctrl+G`), persisted line wrap (`w`) and link text/URL (`u`) toggles, mouse text selection, quick jump to edit (`e`), and open in app (`o`).
- **Split Local & Remote terminals**: launches your system's default shell (`$SHELL` on macOS/Linux or `%COMSPEC%`/`cmd.exe` on Windows) side-by-side with a lazy-loaded SSH / auxiliary local (`AUX`) terminal (auto-discovering hosts from `~/.ssh/config` or custom `user@host`), with mouse wheel scrollback, a **Favorite Terminal Commands** modal (`Terminal: Favorite Commands`), opening the current working directory in an external OS terminal (`Terminal: Open External` or `↗ External`), and maximizing either terminal while minimizing the other to a bottom tab.
- **Agent panel**: collapsible side PTY panel on the right or left to launch AI CLI agents (`Claude`, `Antigravity`, `Codex`, `OpenCode`, `Pi`, or custom `agent_launchers` with per-agent `active` visibility, `auto_resume` options, optional `width_percent` overrides, local-only `agent_auto_launch` on startup/project switch with an `Alt+S` status-bar prompt shortcut and Command Palette toggle, and `[not found]` availability detection), force a new or resumed session, stop them anytime, view launch/exit errors inline, scroll PTY history with the mouse wheel, queue/draft/edit/reorder messages in the persistent **Local Queue**, toggle **Passthrough Mode** to send all keys straight to the agent, get warned when the terminal working directory differs from the agent's folder, and receive turn-completion notifications (via terminal BEL `\x07` or output quiescence) with automatic terminal bell and UI blinking when `micro-ide` does not have focus.
- **Minimalist borderless UI**: clean single-line dividers between panels, theme-adaptive active panel headers, panel-scoped mouse text selection (drag and double-click word selection) with scroll/auto-scroll support (and configurable auto-copy), launching additional windows (`App: New Instance`), and a dedicated bottom status bar with contextual panel hints.
- **Configurable `settings.json`, keybindings & themes**: customize UI/diff colors (`themes/*.json`), keyboard shortcuts (`keybindings.json` with per-OS overrides), panel proportions, and layered global or per-repo (`.micro-ide/settings.json`) overrides (`Default → Global → Local`), edit `settings.json` inline via the Command Palette with live line-by-line validation (highlighting syntax errors, invalid values, and misspelled keys in red and blocking invalid saves), or reload external edits via `Settings: Reload` (reporting `[global]`/`[local]` and the offending line `L<n>`).
- **Quick Git actions**: Commit All (with optional **Commit & Push**), Git Push (with confirmation and optional `--force-with-lease`), Git Pull, Revert File / Revert All (with confirmation), and manual Refresh (see [Keyboard Shortcuts & Mouse](docs/SHORTCUTS.md) for all keybindings).
- **Git Worktrees (`Git: Worktrees` in Command Palette)**: list repository worktrees asynchronously (with `[CURRENT]`, `[MAIN]`, and `[dirty]` indicators), switch worktrees in the same window (prompting to save/discard unsaved editor changes and updating the integrated terminal), open a worktree in a new window, or delete linked worktrees (with optional `--force` and branch deletion).
- **Projects & Recents (`Project: Switch / Manage` in Command Palette)**: manage and switch between repositories with live search, modification-time sorting, `[LAST]` previous-project tracking, automatic **Recents** modal on startup (`open_recents_on_startup`, overridable with `-r`/`-R`), and an `Alt+B` startup status-bar shortcut to add unconfigured folders directly for future visits.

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
