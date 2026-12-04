# Configuration (`settings.json`)

`micro-ide` looks for `.micro-ide/settings.json` in the current repository first, and otherwise creates and uses:
- **macOS / Linux**: `~/.config/micro-ide/settings.json`
- **Windows**: `%APPDATA%\micro-ide\settings.json`

Changes saved from the built-in editor (`Ctrl+S`) apply immediately. When editing `settings.json` from an external editor, run `Settings: Reload` in the Command Palette (`Ctrl+P`) when you're ready to apply them. Any new default keys introduced in updates are automatically added to existing `settings.json` files without overwriting your settings.

## Default Configuration

```json
{
  "theme": "themes/default.json",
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
  "agent_launchers": [
    { "name": "Claude", "command": "claude" },
    { "name": "Antigravity", "command": "agy" },
    { "name": "Codex", "command": "codex" }
  ],
  "open_folder_command": null,
  "tab_size": 2,
  "insert_spaces": true,
  "shortcuts": {
    "palette": "Mod+P",
    "commit": "F2",
    "push": "F3",
    "pull": "F4",
    "focus_prev": "Mod+J, F5",
    "focus_next": "Mod+K, F6",
    "toggle_mouse": "F7",
    "toggle_agent": "F8",
    "open_folder": "F9",
    "quit": "Mod+Q"
  }
}
```

## Options

- **Theme**: set `"theme"` to a theme JSON file path — see [Theme Configuration](THEME.md) for details and color keys.
- **Layout percentages**: `top_height_percent`, `sidebar_width_percent`, `files_height_percent`, `status_left_width_percent`, and `agent_panel_width_percent` are clamped to `20`–`80` (popups `editor_*`, `commit_*`, `palette_*` are clamped to `10`–`95`).
- **Agent panel**: `agent_panel_open` (`true`/`false`), `agent_panel_position` (`"right"` or `"left"`, also switchable via `Agent: Toggle Position` in the Command Palette), and `agent_launchers` (array of `{ "name": "...", "command": "..." }` entries executed in your shell).
- **Open folder command**: `open_folder_command` (`null` by default) opens the repository root using the OS file manager (`open` on macOS, `explorer` on Windows, `xdg-open` on Linux). Set it to any custom shell command (e.g. `"code ."`, `"cursor ."`, or `"open -a \"Visual Studio Code\" {path}"`) to open the repository root in another app; it runs with the repository root as the working directory and optionally expands `{path}`.
- **Editor indentation**: `tab_size` is clamped to `1`–`16`, and `insert_spaces` controls whether `Tab` inserts spaces (`true`) or a literal `\t` (`false`).
- **Shortcuts**: customize global shortcuts under `"shortcuts"`, and they update automatically in both the bottom status bar and the Command Palette (`Ctrl+P`).
  - Use `Mod` (portable primary modifier: `Ctrl` on all platforms, plus `Cmd`/`Super` if forwarded by your terminal), `Ctrl`, `Alt`, `Shift`, or `Super`/`Cmd`, combined with letters, named keys (`Enter`, `Esc`, `Tab`, `Space`, `Up`/`Down`/`Left`/`Right`, `PageUp`/`PageDown`, `Home`/`End`, `Backspace`, `Del`, `Ins`), or `F1`–`F24`.
  - Separate multiple aliases with commas (e.g. `"Mod+J, F5"`), or set `""` / `"none"` to unbind an action.
  - Add optional `"mac"`, `"linux"`, or `"windows"` objects inside `"shortcuts"` to override specific bindings per OS while sharing the same `settings.json`.
