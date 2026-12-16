# Configuration (`settings.json`)

`micro-ide` uses a layered configuration (**Default → Global → Local**):
1. Built-in defaults.
2. Global `settings.json` (created automatically if missing):
   - **macOS / Linux**: `~/.config/micro-ide/settings.json`
   - **Windows**: `%APPDATA%\micro-ide\settings.json`
3. Optional per-repository overrides in `.micro-ide/settings.json` (only keys defined in the local file override the global configuration; missing keys fall back to global, then built-in defaults).

> **Tip:** Because `micro-ide` also persists per-project state inside `.micro-ide/` (such as `.micro-ide/queue.json` for the Agent Local Queue), it is recommended to add `.micro-ide/` to your `.gitignore`.

Changes saved from the built-in editor (`Ctrl+S`) apply immediately — you can choose between `Settings: Edit Global (settings.json)` and `Settings: Edit Local (.micro-ide/settings.json)` in the Command Palette (`Ctrl+P`). Creating a local file via `Settings: Edit Local` initializes an empty `{}` object so you only override what you need, while any new default keys introduced in updates are automatically added to your global `settings.json` without overwriting existing settings.

### Live Validation & Error Reporting

- **In the built-in editor**: `settings.json` is validated live as you type. Syntax errors, invalid values, and unknown/misspelled keys (with *"did you mean ...?"* suggestions) are highlighted in red on their exact line and shown in the editor footer (`L<n>: ...`). Saving is blocked until errors are resolved.
- **On startup & `Settings: Reload`**: both `[global]` and `[local]` files are validated; any error or warning in the bottom status bar identifies `[global]` or `[local]` and the first offending line (`L<n>`).

## Default Configuration

```json
{
  "theme": "themes/default.json",
  "keybindings": "keybindings.json",
  "top_height_percent": 65,
  "sidebar_width_percent": 32,
  "files_height_percent": 45,
  "status_left_width_percent": 45,
  "editor_width_percent": 75,
  "editor_height_percent": 70,
  "commit_width_percent": 50,
  "commit_height_percent": 15,
  "palette_width_percent": 55,
  "palette_height_percent": 45,
  "agent_panel_open": true,
  "agent_panel_width_percent": 32,
  "agent_panel_position": "right",
  "terminal_maximized": "none",
  "terminal_default_dir": null,
  "agent_resume_last_conversation": true,
  "agent_launchers": [
    { "name": "Claude", "command": "claude" },
    { "name": "Antigravity", "command": "agy" },
    { "name": "Codex", "command": "codex" }
  ],
  "terminal_commands": [],
  "open_folder_command": null,
  "projects": [],
  "last_project": null,
  "tab_size": 2,
  "insert_spaces": true,
  "diff_ignore_whitespace": true,
  "diff_context_lines": 3,
  "diff_wrap": false,
  "auto_copy_selection": true,
  "mouse_capture": true
}
```

## Options

- **Theme**: set `"theme"` to a theme JSON file path — see [Theme Configuration](THEME.md) for details and color keys.
- **Layout percentages**: `top_height_percent`, `sidebar_width_percent`, `files_height_percent`, `status_left_width_percent`, and `agent_panel_width_percent` are clamped to `20`–`80` (popups `editor_*`, `commit_*`, `palette_*` are clamped to `10`–`95`).
- **Agent panel**: `agent_panel_open` (`true`/`false`), `agent_panel_position` (`"right"` or `"left"`, also switchable via `Agent: Toggle Position` in the Command Palette), `agent_resume_last_conversation` (`true` by default; when enabled, built-in launchers automatically resume the most recent conversation using `--continue` for `claude`/`agy` and `resume --last` for `codex` — can be overridden per launch with `n`/`r` in the `Agent` panel), and `agent_launchers` (array of `{ "name": "...", "command": "..." }` entries executed in your shell).
- **Terminal layout**: `terminal_maximized` (`"none"`, `"local"`, or `"remote"`) persists which terminal is maximized (also updated automatically when toggling with `F12`).
- **Terminal default folder**: `terminal_default_dir` (`null` by default) sets a default folder (supports `~` / `~/...`, absolute paths, or paths relative to the repository root). On startup without an explicit directory argument or `MICRO_IDE_CWD`, `micro-ide` and the integrated terminal open directly in the global `terminal_default_dir`. You can also override `terminal_default_dir` per-repository in `.micro-ide/settings.json` and jump to it anytime from the Command Palette via `Terminal: Go to Default Folder`.
- **Terminal commands**: `terminal_commands` (array of `{ "name": "...", "command": "..." }` entries) can be managed from the `Terminal: Favorite Commands` modal in the Command Palette (filter, run in `Local Terminal`, add, edit, delete, and reorder). The first 10 entries also appear in the Command Palette when `Local Terminal` or `Remote Terminal` is focused and can be executed immediately with `0`–`9` (or `Enter`) in the active terminal.
- **Open folder command**: `open_folder_command` (`null` by default) opens the repository root using the OS file manager (`open` on macOS, `explorer` on Windows, `xdg-open` on Linux) when pressing `F9` in `Files` / `Diff` (or clicking `↗ Finder` / `↗ Explorer` / `↗ Open`). Set it to any custom shell command (e.g. `"code ."`, `"cursor ."`, or `"open -a \"Visual Studio Code\" {path}"`) to open the repository root in another app; it runs with the repository root as the working directory and optionally expands `{path}`. It is also used when pressing `o` (`File: Open Selected in App`) in `Files` / `Diff` to open the selected file (expanding `{path}` to the file path, appending the file path if `{path}` is omitted, or using the OS default app when `null`).
- **Git web URL overrides (optional)**: when automatic remote-to-URL resolution doesn't match a custom or self-hosted Git server, you can set `git_repo_url` and/or `git_commit_url` (typically in `.micro-ide/settings.json`). `git_repo_url` overrides the repository URL opened in the browser (and is also used as the base URL for commits if `git_commit_url` is not set). `git_commit_url` overrides the commit URL template and replaces `{hash}` with the commit hash (or appends `/{hash}` if omitted). Example:
  ```json
  {
    "git_repo_url": "https://git.example.com/group/repo",
    "git_commit_url": "https://git.example.com/group/repo/-/commit/{hash}"
  }
  ```
- **Projects**: `projects` (array of folder paths) stores predefined projects accessible via `Project: Switch / Manage` in the Command Palette (sorted by last modification time, with live text search, add current path, and remove). `last_project` automatically tracks the previous folder you switched from and appears as a `[LAST]` entry when different from the current directory. Both `projects` and `last_project` are always read from and saved to your global `settings.json`, even when a local `.micro-ide/settings.json` is active.
- **Editor indentation**: `tab_size` is clamped to `1`–`16`, and `insert_spaces` controls whether `Tab` inserts spaces (`true`) or a literal `\t` (`false`).
- **Git diff viewer**: tabs in diff lines expand using `tab_size`; `diff_ignore_whitespace` (`true` by default) hides whitespace-only changes, `diff_context_lines` (`3` by default, clamped to `0`–`100`) sets the number of unchanged context lines around each hunk, and `diff_wrap` (`false` by default) enables or disables line wrapping and persists changes made with `w` or `Diff: Toggle Line Wrap`.
- **Auto-copy selection**: `auto_copy_selection` (`true` by default) automatically copies mouse-dragged text inside a panel when you release the mouse button; set to `false` to keep the highlight until you press `Alt+C` manually (also toggleable via `View: Toggle Auto-Copy Selection` in the Command Palette).
- **Mouse capture**: `mouse_capture` (`true` by default) enables or disables mouse capture on startup and persists changes made via `View: Toggle Mouse Capture` in the Command Palette (or `"toggle_mouse"` in `keybindings.json`).
- **Keybindings**: set `"keybindings"` to a keybindings JSON file path (default `"keybindings.json"`, resolved relative to `settings.json`, `~/...`, or absolute) — see [Keyboard Shortcuts & `keybindings.json`](SHORTCUTS.md) for all actions, `Mod`, and per-OS overrides.
