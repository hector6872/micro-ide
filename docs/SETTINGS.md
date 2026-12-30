# Configuration (`settings.json`)

`micro-ide` uses a layered configuration (**Default → Global → Local**):
1. Built-in defaults.
2. Global `settings.json` (created automatically if missing):
   - **macOS / Linux**: `~/.config/micro-ide/settings.json`
   - **Windows**: `%APPDATA%\micro-ide\settings.json`
3. Optional per-repository overrides in `.micro-ide/settings.json` (only keys defined in the local file override the global configuration; missing keys fall back to global, then built-in defaults). Switching projects, folders (via terminal `cd`), or Git worktrees automatically reloads settings for the new directory.

> **Tip:** Runtime UI/layout changes (such as maximizing a terminal, toggling the Agent panel, diff wrap, mouse capture, auto-copy selection, or favorite terminal commands) are persisted to the local `.micro-ide/settings.json` when possible, leaving the global `settings.json` as read-only defaults (only `projects`, `last_project`, and explicit edits via `Settings: Edit Global` modify the global file). Because `micro-ide` also persists per-project state inside `.micro-ide/` (such as `.micro-ide/queue.json` for the Agent Local Queue), it is recommended to add `.micro-ide/` to your `.gitignore`.

Changes saved from the built-in editor (`Ctrl+S`) apply immediately — you can choose between `Settings: Edit Global (settings.json)` and `Settings: Edit Local (.micro-ide/settings.json)` in the Command Palette (`Ctrl+P`). Creating a local file via `Settings: Edit Local` initializes an empty `{}` object so you only override what you need, while any new default keys introduced in updates are automatically added to your global `settings.json` without overwriting existing settings.

### Live Validation & Error Reporting

- **In the built-in editor**: `settings.json` is validated live as you type. Syntax errors, invalid values, and unknown/misspelled keys (with *"did you mean ...?"* suggestions) are highlighted in red on their exact line and shown in the editor footer (`L<n>: ...`). Saving is blocked until errors are resolved.
- **On startup & `Settings: Reload`**: both `[global]` and `[local]` files are validated; any error or warning in the bottom status bar identifies `[global]` or `[local]` and the first offending line (`L<n>`).

### Automatic Migration

On startup and `Settings: Reload`, `micro-ide` automatically migrates both global (`settings.json`) and local (`.micro-ide/settings.json`) configuration files without overwriting your existing values:
- **New default keys** introduced in updates are added automatically to the global `settings.json` (local `.micro-ide/settings.json` keeps only your explicit overrides).
- **Deprecated keys** (such as the legacy global `agent_resume_last_conversation`) are removed automatically from both global and local files, migrating their values into the new structure when applicable (for example, populating per-launcher `"active"` and `"auto_resume"` fields in `agent_launchers`).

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
  "agent_launchers": [
    { "name": "Claude", "command": "claude", "active": true, "auto_resume": true },
    { "name": "Antigravity", "command": "agy", "active": true, "auto_resume": true },
    { "name": "Codex", "command": "codex", "active": true, "auto_resume": true },
    { "name": "OpenCode", "command": "opencode", "active": true, "auto_resume": true },
    { "name": "Pi", "command": "pi", "active": true, "auto_resume": true }
  ],
  "terminal_commands": [],
  "open_folder_command": null,
  "projects": [],
  "last_project": null,
  "open_recents_on_startup": true,
  "check_for_updates": true,
  "tab_size": 2,
  "insert_spaces": true,
  "diff_ignore_whitespace": true,
  "diff_context_lines": 3,
  "diff_wrap": false,
  "markdown_preview_summary": true,
  "markdown_preview_wrap": true,
  "markdown_preview_link_urls": false,
  "auto_copy_selection": true,
  "mouse_capture": true
}
```

## Options

- **Theme**: set `"theme"` to a theme JSON file path — see [Theme Configuration](THEME.md) for details and color keys.
- **Layout percentages**: `top_height_percent`, `sidebar_width_percent`, `files_height_percent`, `status_left_width_percent`, and `agent_panel_width_percent` are clamped to `20`–`80` (popups `editor_*`, `commit_*`, `palette_*` are clamped to `10`–`95`). Workspace percentages can also be adjusted interactively with `Layout: Resize Mode`, persisted with `Layout: Save`, or restored with `Layout: Reset`.
- **Agent panel**: `agent_panel_open`, `agent_panel_position`, `agent_panel_width_percent`, `agent_auto_launch` (local-only), and `agent_launchers` (including per-agent `active`, `auto_resume`, and optional `width_percent` override) — see [Agents](#agents) below for how to add, remove, hide, and configure agents.
- **Terminal layout**: `terminal_maximized` (`"none"`, `"local"`, or `"remote"`) persists which terminal is expanded while minimizing the other to a bottom tab (updated automatically via `Terminal: Toggle Maximize`).
- **Terminal commands**: `terminal_commands` (array of `{ "name": "...", "command": "..." }` entries) can be managed from the `Terminal: Favorite Commands` modal in the Command Palette (filter, run in `Local Terminal`, add, edit, delete, and reorder). The first 10 entries also appear in the Command Palette when `Local Terminal` or `Remote Terminal` is focused and can be executed immediately with `0`–`9` (or `Enter`) in the active terminal.
- **Open folder command**: `open_folder_command` (`null` by default) opens the repository root using the OS file manager (`open` on macOS, `explorer` on Windows, `xdg-open` on Linux) when pressing `F9` in `Files` / `Diff` (or clicking `↗ Finder` / `↗ Explorer` / `↗ Open`). Set it to any custom shell command (e.g. `"code ."`, `"cursor ."`, or `"open -a \"Visual Studio Code\" {path}"`) to open the repository root in another app; it runs with the repository root as the working directory and optionally expands `{path}`. It is also used when pressing `o` (`File: Open Selected in App`) in `Files` / `Diff` to open the selected file (expanding `{path}` to the file path, appending the file path if `{path}` is omitted, or using the OS default app when `null`).
- **Git web URL overrides (optional)**: when automatic remote-to-URL resolution doesn't match a custom or self-hosted Git server, you can set `git_repo_url` and/or `git_commit_url` (typically in `.micro-ide/settings.json`). `git_repo_url` overrides the repository URL opened in the browser (and is also used as the base URL for commits if `git_commit_url` is not set). `git_commit_url` overrides the commit URL template and replaces `{hash}` with the commit hash (or appends `/{hash}` if omitted). Example:
  ```json
  {
    "git_repo_url": "https://git.example.com/group/repo",
    "git_commit_url": "https://git.example.com/group/repo/-/commit/{hash}"
  }
  ```
- **Projects & Recents**: `projects` (array of folder paths) stores predefined projects accessible via `Project: Switch / Manage` in the Command Palette (sorted by last modification time, with live text search, add current path, and remove). `last_project` automatically tracks the last visited folder (any folder, even if not listed in `projects` or a Git repository) across terminal `cd` changes, project/worktree switches, and exit, and appears as a `[LAST]` entry when different from the current directory. Both `projects` and `last_project` are always read from and saved to your global `settings.json`, even when a local `.micro-ide/settings.json` is active. `open_recents_on_startup` (`true` by default) automatically opens the **Recents** modal on startup when no explicit path is passed and at least one project or `last_project` entry is available, if the startup directory is a parent folder of configured projects, or is neither a configured project nor contains a `.micro-ide` directory. You can override this per launch from the CLI with `-r` / `--recents` (always open) or `-R` / `--no-recents` (never open). When opening (or dismissing **Recents** into) a folder that is not yet in `projects`, the status bar hints the `add_project` shortcut (`Alt+B` by default, active while prompted) to add it directly for future visits.
- **Update checks**: `check_for_updates` (`true` by default) performs a non-blocking background check against GitHub Releases on startup (cached for 24 hours in `update-check.json` next to your global `settings.json`) and displays a clickable `[↑ vX.Y.Z]` badge in the bottom status bar when a newer release is available. Set to `false` (or set `MICRO_IDE_NO_UPDATE_CHECK=1` in your environment) to disable automatic checks; you can still check manually anytime via `App: Check for Updates` in the Command Palette or `micro-ide --check-update`.
- **Editor indentation**: `tab_size` is clamped to `1`–`16`, and `insert_spaces` controls whether `Tab` inserts spaces (`true`) or a literal `\t` (`false`).
- **Git diff viewer**: tabs in diff lines expand using `tab_size`; `diff_ignore_whitespace` (`true` by default) hides whitespace-only changes, `diff_context_lines` (`3` by default, clamped to `0`–`100`) sets the number of unchanged context lines around each hunk, and `diff_wrap` (`false` by default) enables or disables line wrapping and persists changes made with `w` or `Diff: Toggle Line Wrap`.
- **Markdown preview**: `markdown_preview_summary` (`true` by default) shows or hides the left **Summary** heading outline (`s`), `markdown_preview_wrap` (`true` by default) controls line wrapping (`w`), and `markdown_preview_link_urls` (`false` by default) switches Markdown links between link text and raw URLs (`u`); all three persist changes locally to `.micro-ide/settings.json`.
- **Auto-copy selection**: `auto_copy_selection` (`true` by default) automatically copies mouse-dragged or double-clicked word selections inside a panel or the Editor when you release the mouse button; set to `false` to keep the highlight until you press `Alt+C` (or `Ctrl+C` in the Editor) manually (also toggleable via `View: Toggle Auto-Copy Selection` in the Command Palette).
- **Mouse capture**: `mouse_capture` (`true` by default) enables or disables mouse capture on startup and persists changes made via `View: Toggle Mouse Capture` in the Command Palette (or `"toggle_mouse"` in `keybindings.json`).
- **Keybindings**: set `"keybindings"` to a keybindings JSON file path (default `"keybindings.json"`, resolved relative to `settings.json`, `~/...`, or absolute) — see [Keyboard Shortcuts & `keybindings.json`](SHORTCUTS.md) for all actions, `Mod`, and per-OS overrides.

## Agents

The **Agent** side panel runs CLI coding agents inside a dedicated PTY. Agent entries and panel behavior are configured in `settings.json` (globally in `~/.config/micro-ide/settings.json` / `%APPDATA%\micro-ide\settings.json`, or per-repository in `.micro-ide/settings.json`).

You can edit your configuration directly inside `micro-ide` via the Command Palette (`Ctrl+P`):
- `Settings: Edit Global (settings.json)` — opens the global config with live validation (`Ctrl+S` saves and applies immediately).
- `Settings: Edit Local (.micro-ide/settings.json)` — creates or opens a repository-specific override.
- `Settings: Reload` — reloads changes if you edited `settings.json` in an external editor.

### Adding, Hiding, Removing, and Reordering Agents (`agent_launchers`)

The `"agent_launchers"` key is a JSON array of objects, where each entry requires a non-empty `"name"` (label shown in the UI) and `"command"` (shell command executed in your current working directory), plus optional `"active"` (`true` by default), `"auto_resume"` (`true` by default), and `"width_percent"` (optional per-agent panel width override, clamped to `20`–`80`; falls back to `agent_panel_width_percent` when omitted or `null`):

```json
{
  "agent_launchers": [
    { "name": "Claude", "command": "claude", "active": true, "auto_resume": true },
    { "name": "Antigravity", "command": "agy", "active": true, "auto_resume": true },
    { "name": "Codex", "command": "codex", "active": true, "auto_resume": true },
    { "name": "OpenCode", "command": "opencode", "active": true, "auto_resume": true },
    { "name": "Pi", "command": "pi", "active": true, "auto_resume": true }
  ]
}
```

- **Add an agent**: append a new `{ "name": "...", "command": "..." }` object to `"agent_launchers"` (`"active"` and `"auto_resume"` default to `true` when omitted). You can include flags or custom wrappers in `"command"`, for example:
  ```json
  { "name": "Claude (Sonnet)", "command": "claude --model sonnet", "active": true, "auto_resume": false }
  ```
- **Hide / show an agent**: set `"active": false` to hide an entry from the Agent panel without deleting it, or `"active": true` to show it again. If no entries are active, the Agent panel displays `No active agent_launchers (set "active": true in settings.json)`.
- **Per-agent auto-resume**: set `"auto_resume": true` (default) or `"auto_resume": false` on each entry. When `true`, built-in launchers automatically append their resume flag (`--continue` for `claude`, `agy`, `opencode`, and `pi`; `resume --last` for `codex`) unless a session/resume flag is already present in `command`. Launchers with `"auto_resume": false` display `[no-resume]` in the list.
- **Per-agent width override**: set `"width_percent"` (e.g. `"width_percent": 50`, clamped to `20`–`80`) on an entry to override `agent_panel_width_percent` while that agent is running. When the agent exits or is stopped, the panel returns to `agent_panel_width_percent`.
- **Remove an agent**: delete its object from the `"agent_launchers"` array. If `"agent_launchers"` is empty (`[]`), the Agent panel displays `No agent_launchers configured in settings.json`.
- **Reorder agents**: the array order of active entries controls the list order in the Agent panel as well as the `1`–`9` quick-launch shortcuts.
- **Per-repository override**: defining `"agent_launchers"` in `.micro-ide/settings.json` replaces the entire global `agent_launchers` list for that repository (entries are not merged).

### Dedicated Agent Settings

| Setting | Default | Description |
| --- | --- | --- |
| `agent_panel_open` | `true` | Shows or hides the Agent side panel on startup. Also updated automatically when toggling with `F8` or `Agent: Toggle Side Panel`. |
| `agent_panel_position` | `"right"` | Side where the Agent panel is docked (`"right"` or `"left"`). Also switchable and persisted via `Agent: Toggle Position (Left/Right)` in the Command Palette. |
| `agent_panel_width_percent` | `32` | Default width of the Agent side panel as a percentage of the terminal width (clamped to `20`–`80`). Can be overridden per launcher via `width_percent`. |
| `agent_auto_launch` | `null` | **Local-only** (`.micro-ide/settings.json`; rejected in global `settings.json`). Name of an active entry in `agent_launchers` (case-insensitive) to launch automatically on startup and when switching to the project, only if `agent_panel_open` is `true`. When switching to a project with `agent_auto_launch` configured, any previously running agent is stopped first; if the configured name is not found or is inactive, an error is shown. Launching an agent hints the `set_agent_auto_launch` shortcut (`Alt+S` by default) in the status bar to set or disable it locally. |
| `agent_launchers` | `Claude`, `Antigravity`, `Codex`, `OpenCode`, `Pi` | Array of `{ "name", "command", "active"?, "auto_resume"?, "width_percent"? }` entries available in the Agent panel. |

### Launching & Controlling Agents

- **Focus & launch**: press `F6` to focus the Agent panel (opens it if hidden), navigate with `↑`/`↓` or `j`/`k`, and press `Enter` (or press `1`–`9` directly when no agent is running, or click an entry).
- **Command availability check**: on startup and `Settings: Reload`, `micro-ide` checks whether each configured launcher's command resolves (without ever executing the agent itself). Explicit paths (including `~/...` and quoted paths with spaces) are checked directly on disk, and command names are resolved via your login shell (`$SHELL -lc` with `command -v` on macOS/Linux, `where` on Windows). Unresolved entries are marked `[not found]` in the Agent panel, while still remaining launchable.
- **Launch without auto-resume (or force resume)**: in the Agent panel, press `n` (`Agent: Launch Selected (New Session)`) to launch a fresh session without resume flags, or `r` (`Agent: Launch Selected (Resume Last)`) to force resuming the last conversation regardless of the launcher's `auto_resume` setting.
- **Auto-launch (local-only)**: set `"agent_auto_launch": "<name>"` in `.micro-ide/settings.json`, press `Alt+S` while prompted in the status bar after launching an agent, or run `Agent: Toggle Active as Auto-Launch` from the Command Palette anytime an agent is running to automatically launch that agent on startup and when switching projects whenever `agent_panel_open` is `true` (and toggle it off the same way).
- **Stop an agent**: run `Agent: Stop Active Command` from the Command Palette (`Ctrl+P`) or click Stop in the panel.
- **Passthrough Mode**: press `Alt+A` (or `Agent: Toggle Passthrough Mode`) to forward all keys directly to the running agent.
- **Local Queue**: press `F7` to open/focus `LOCAL QUEUE` (persisted in `.micro-ide/queue.json`) to draft, edit, reorder, and send prompts to the active agent.
