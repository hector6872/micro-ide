# Keyboard Shortcuts & Mouse

*(Global shortcuts below are the defaults and can be customized in [`keybindings.json`](../keybindings.json) via `"keybindings"` in [`settings.json`](SETTINGS.md) — changes appear dynamically in the bottom bar and Command Palette. Use `Ctrl` / `Mod` on all platforms, including macOS, since macOS terminal emulators intercept `Cmd+K` / `Cmd+P` at the window level. Note: `Alt` shortcuts are displayed as `Opt` on macOS.)*

| Shortcut / Action | Description |
| --- | --- |
| `Left Click` (on any panel) | Switch focus to the clicked panel (`Files`, `History`, `Diff`, `Local Terminal`, `Remote Terminal`, or `Agent`), select a file in `Files` or a commit in `History`, connect to an SSH host or `AUX` local shell in `Remote Terminal`, click the minimized terminal tab at the bottom to restore the 50/50 split, click `↗ External` in the `Local Terminal` header to open the current working directory in an external OS terminal, click `↗ Finder` / `↗ Explorer` / `↗ Open` in the `Files` header to open the repo folder, click `↗ Open` in the `History` header to open the repo in the browser, click `Passthrough` in the `Agent` header (or `PASSTHROUGH ON` in the status bar) to toggle Passthrough Mode, or launch/stop an agent in `Agent` |
| `Left Drag` / `Double Click` (in any panel or Editor) / `Alt+C` | Select text scoped to that panel (drag past the top/bottom edge or scroll with the mouse wheel to extend across off-screen lines in Editor, Diff, and terminal/agent panels; double-click selects the word under the cursor). Copies automatically on release when `auto_copy_selection` is `true` (default); when `false`, keeps the selection highlighted until you press `Alt+C` (or `Ctrl+C` in the Editor; toggle via `View: Toggle Auto-Copy Selection` in the Command Palette) |
| `Mouse Wheel` (in `Diff` / `Files` / `History` / `Local Terminal` / `Remote Terminal` / `Agent`) | Scroll the Git Diff vertically (or horizontally via `ScrollLeft`/`ScrollRight` or `Shift + Mouse Wheel`), move through `Files` / `History` (automatically paginating `History` at the bottom), or scroll back/forward through PTY history in `Local Terminal`, `Remote Terminal`, and `Agent` |
| `Ctrl+P` | Open or close the Command Palette (works from any panel, including Terminal and Agent; pins the last used command in memory as `[LAST]`, tracked separately for the global palette and each modal's contextual palette) |
| `Alt+K` | Switch focus to the next panel (`Files` → `History` → `Diff` → `Local Terminal` → `Remote Terminal` → `Agent` → `Agent Queue` if open) |
| `Alt+J` | Switch focus to the previous panel (`Files` ← `History` ← `Diff` ← `Local Terminal` ← `Remote Terminal` ← `Agent` ← `Agent Queue` if open) |
| `F1` | Focus the `Local Terminal` panel |
| `F2` | Focus the `Remote Terminal` panel |
| `F3` | Focus the `Files` panel |
| `F4` | Focus the `History` panel |
| `F5` | Focus the `Git Diff` panel |
| `F6` | Focus the `Agent` panel (opens it if hidden) |
| `F7` | Focus the `Agent Queue` panel (opens the Agent side panel if hidden) |
| `Tab` (in Terminal / Agent) | Send `Tab` to the active PTY |
| `↑` / `↓` or `j` / `k` | Navigate lists (`Files`, `History`, `Remote SSH`, `Agent` launchers, Command Palette `↑` / `↓`), or scroll the Git Diff vertically (`j` = up, `k` = down) |
| `←` / `→` or `h` / `l` (in `Diff`) | Scroll the Git Diff horizontally (when line wrap is off) |
| `w` (in `Diff`) | Toggle line wrap ON/OFF in `Git Diff` (off by default; also available as `Diff: Toggle Line Wrap` in the Command Palette) |
| `PageUp` / `PageDown` (macOS: `Fn+↑`/`↓`, `Shift+Fn+↑`/`↓`, or `Opt+↑`/`↓`) | Jump a page up/down in scrollable panels (`Files`, `History` with auto-load, `Git Diff`, `Agent Queue`, `Remote SSH` & `Agent` selectors), the floating Editor, Command Palette, and modals (`Commit Message`, `Markdown Preview`, `Branch Diff / PR Preview`, `Worktrees`, `Projects`, `Terminal Commands`). Note: `Opt+↑`/`↓` is kept for reordering in `Agent Queue` and `Terminal Commands` |
| `Shift+PageUp` / `Shift+PageDown` or `Alt+PageUp` / `Alt+PageDown` (macOS: `Shift+Fn+↑`/`↓` or `Opt+Fn+↑`/`↓`, in Terminal / Agent) | Scroll a page up/down through PTY scrollback in `Local Terminal`, `Remote Terminal`, and `Agent` (normal screen mode; plain `PageUp`/`PageDown` passes through to apps inside the PTY) |
| `i` (in `History`) | Open the **Commit Message** modal to view the full commit message on demand (`↑`/`↓`/`j`/`k`/`PageUp`/`PageDown` or mouse wheel: scroll vertically, `c`: copy hash, `w`: toggle line wrap [on by default], `←`/`→`/`h`/`l` or `Shift + Mouse Wheel` when wrap is off: scroll horizontally, `Esc`/`q`: close) |
| `d` (in `History`) | Open **Commit Diff (vs Parent)** modal (`Git: Commit Diff (vs Parent)`) to inspect the selected commit's changes against its parent (or empty tree for root commits); inherits `diff_ignore_whitespace` (`[ignore-ws]` in title) and `diff_wrap` |
| `w` (in `History`) | Open **Compare Commit with Working Tree** modal (`Git: Compare Commit with Working Tree`) to diff the selected commit against your current working tree + index; inherits `diff_ignore_whitespace` (`[ignore-ws]` in title) and `diff_wrap` |
| `c` (in `History`) | Copy the selected commit's full hash to the clipboard |
| `o` or `Enter` (in `History`) | Open the selected commit in the web browser (when present on remote) |
| `F9` (in `History`) | Open the repository in the web browser |
| `b` (in `History`) | Toggle between current branch commits only and all commits |
| *(unbound — via Command Palette)* | Soft reset (`Git: Soft Reset to Commit`) or hard reset (`Git: Hard Reset to Commit`) `HEAD` to the selected commit in `History` (with confirmation) |
| `1`–`9` (in `Agent`) | Quick-launch the corresponding active agent from `agent_launchers` when no agent is running (uses each launcher's `auto_resume` setting) |
| `n` / `r` (in `Agent`) | Launch the selected agent forcing a **new** session (`n`, without resume flags) or **resume** (`r`, with `--continue` / `resume --last`), overriding the launcher's `auto_resume` setting |
| `0`–`9` (in Command Palette, when focused on a Terminal) | Run the corresponding predefined command from `terminal_commands` in the active terminal (`Local` or `Remote`) |
| *(unbound — via Command Palette)* | Open the **Terminal: Favorite Commands** modal (type to filter, `Enter`: run in `Local Terminal`, `Ctrl+A`: add, `Ctrl+E`: edit, `Del`/`Ctrl+D`: delete with confirmation, `Shift+↑`/`↓`: reorder, `Esc`: close; or bind `"terminal_commands"` in `keybindings.json`) |
| `a`/`+`/`n`, `e`, `d`/`Del`/`Backspace`, `Alt+X`, `Enter`, `1`–`9`, `Alt+Enter`/`s`, `c`, `j`/`k` / `Shift+↑`/`↓` / `Alt+↑`/`↓` (in `Agent Queue`) | Add, edit, remove (with confirmation), clear all (with confirmation), insert into agent input (`Enter` or `1`–`9`), send to agent and focus it (`Alt+Enter`/`s`), copy, or reorder queued messages in `LOCAL QUEUE` (`j` = up, `k` = down) |
| `Enter` | Open the floating quick editor (in `Files` / `Diff`, also `e`), open the commit in the web browser (in `History`), connect/reconnect SSH (in `Remote Terminal`), launch the selected agent (in `Agent`), run the selected command (in Command Palette), or confirm commit |
| `Ctrl+S` (in Editor) | Save changes and close the floating editor |
| `Ctrl+A` / `Shift+Arrows` / `Shift+Home`/`End` / `Shift+PageUp`/`PageDown` / `Shift+Click` / `Left Drag` / `Double Click` (in Editor) | Select all, select a word (double-click), or extend text selection (typing, `Backspace`, `Delete`, or pasting replaces the selection; `Esc` clears selection first) |
| `Alt+←`/`→` or `Ctrl+←`/`→` / `Alt+Backspace`/`Delete` / `Ctrl+W` (in Editor, Commit Popup, and Agent Queue) | Navigate or delete by word (add `Shift` to extend selection) |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` or terminal paste (in Editor, Commit Popup, and Agent Queue) | Copy, cut, or paste via system clipboard (in Editor, copies/cuts the current line when nothing is selected; bracketed paste also works in modals and search/go-to-line prompts) |
| `Ctrl+Z` / `Ctrl+Y` or `Ctrl+Shift+Z` (in Editor) | Undo and redo edits |
| `Ctrl+F` (in Editor) | Open the search prompt to find text (case-insensitive) |
| `F3` or `Ctrl+N` (in Editor) | Jump to the next search match (wraps around) |
| `Ctrl+G` (in Editor) | Open the go-to-line prompt |
| `Esc` | Close the floating editor (prompts `y`/`Enter`: yes, `n`: no, `Esc`: cancel if modified), Command Palette, Worktrees or Projects modal, commit popup, revert confirmation, or search/go-to-line prompt, or dismiss an Agent/Remote error |
| `Alt+C` | Open the `Commit All` message popup |
| `Alt+P` | Run `git push` (with confirmation) |
| `Alt+L` | Run `git pull` |
| *(unbound — via Command Palette)* | Toggle mouse capture ON/OFF (`View: Toggle Mouse Capture` — disable to select/copy text natively without holding `Fn`/`Option`/`Shift`, or bind `"toggle_mouse"` in `keybindings.json`) |
| `F8` | Show or hide the Agent panel (persisted to `.micro-ide/settings.json`) |
| `Alt+A` (in `Agent`) | Toggle **Agent Passthrough Mode** ON/OFF (disables all other `micro-ide` global shortcuts while the `Agent` panel is focused so keys pass straight to the agent; also clickable via `Passthrough` in the Agent header or `PASSTHROUGH ON` in the status bar) |
| `Alt+S` (while prompted in the status bar after launching an agent) | Toggle the currently running agent as `agent_auto_launch` in the local `.micro-ide/settings.json` (also available anytime via `Agent: Toggle Active as Auto-Launch` in the Command Palette) |
| `Alt+B` (while prompted in the status bar) | Add the current path to `projects` in your global `settings.json` for future visits (shown on startup / after Recents when the folder is not yet in `projects`; also available anytime via `Project: Add Current Path` in the Command Palette) |
| `o` (in `Files` / `Diff`) | Open the selected file with the configured app (`open_folder_command` from `settings.json`, or the OS default app) |
| `p` (in `Files` / `Diff` / `Branch Diff` / `Commit Diff` modals) | Open the **Markdown Preview** modal for the selected `.md`/`.markdown`/`.mdx` file (`↑`/`↓`/`j`/`k`/`PageUp`/`PageDown` or mouse wheel: scroll, `Left Click` on any link: prompt to open in browser / preview relative `.md` / copy URL, `Ctrl+F`: find, `F3`/`Ctrl+N`: find next, `Ctrl+G`: go to line, `s`: toggle persisted left **Summary** heading outline [`Tab` / click to jump], `u`: toggle links between text and URL, `w`: toggle wrap `[on]`/`[off]`, `←`/`→`/`h`/`l` or `Shift + Mouse Wheel` when wrap is off: horizontal scroll, `e`: edit working-tree file, `o`: open in app, `Esc`/`q`: close; also via `File: Preview Markdown (.md)` / `File: Preview README.md` / `File: Browse Markdown Files` in Command Palette) |
| `F9` (in `Files` / `Diff`) | Open the repository root folder in Finder / Explorer / File Manager (or custom `open_folder_command` from `settings.json`) |
| *(unbound — via Command Palette)* | Open the **Git Worktrees** modal (type to filter, `Enter`: switch in same window, `Ctrl+O`: open in new window, `Ctrl+D`/`Delete`: delete worktree with `[f]` `--force` and `[b]` delete branch toggles, `Ctrl+R`: refresh, `Esc`: close) |
| *(unbound — via Command Palette)* | Open the **Branch Diff / PR Preview** modal (`Git: Branch Diff / PR Preview`, prioritized when `Files`, `History`, or `Diff` is focused) to review changes between the current branch and a target branch (`Tab` or `Enter`: switch to/between Files and Diff panes, `t`: change target branch with live filter, `r`: refresh, `w`: toggle line wrap `[on]`/`[off]` inherited from `diff_wrap`, `p`: preview selected `.md` file, `↑`/`↓` or `j`/`k`: navigate files or scroll diff, `PageUp`/`PageDown`: scroll diff, `←`/`→` when Diff pane is focused or `Shift + Mouse Wheel` / `ScrollLeft` / `ScrollRight` over Diff pane when wrap is off: scroll horizontally, `Esc`/`q`: close; mouse click & wheel also supported) |
| `F12` | Toggle 100% zoom on the currently focused panel (`Files`, `History`, `Diff`, `Local Terminal`, `Remote Terminal`, `Agent`, or `Agent Queue`; also via `Layout: Toggle Panel Zoom` in the Command Palette; switching focus to another panel restores the layout) |
| `Alt+M` (in `Local` / `Remote Terminal`) | Maximize or restore the active terminal (`Terminal: Toggle Maximize` — expands `Local` or `Remote` while minimizing the other to a clickable bottom tab, or restores the 50/50 split; persisted to `terminal_maximized` in `.micro-ide/settings.json`) |
| *(unbound — via Command Palette)* | Enter **Layout: Resize Mode** (`←`/`→`/`↑`/`↓` or `h`/`j`/`k`/`l`: resize the active panel in 5% steps, hold `Shift` for 1% fine steps, `Tab`/`Shift+Tab` or `F1`–`F7`: switch panel, `=`/`0`/`r`: reset defaults, `Esc`/`Enter`/`q`: exit and optionally confirm saving in the `SAVE LAYOUT` modal). Also available directly in the Command Palette: **Layout: Save** and **Layout: Reset** |
| *(unbound — via Command Palette)* | Open the current `Local Terminal` working directory in an external OS terminal (`Terminal: Open External`, or click `↗ External` in the `Local Terminal` header) |
| `r` (in `Files`) | Revert (discard) changes in the selected file (with confirmation) |
| `Alt+R` (in `Files`) | Revert (discard) all working tree changes (with confirmation) |
| *(unbound — via Command Palette)* | Manually refresh Git status, diff, and history (`Git: Refresh`) |
| `r` (in `Remote Terminal` selector) | Reload `~/.ssh/config` hosts (also available as `Terminal: Reload SSH Hosts` in the Command Palette) |
| *(unbound — via Command Palette)* | Check for updates (`App: Check for Updates`, or click `[↑ vX.Y.Z]` in the status bar when an update is available; modal keys: `o`: open release notes, `c`: copy update command, `d`: ignore version, `Esc`/`q`: close) |
| *(unbound — via Command Palette)* | Open the `micro-ide` GitHub project page in the browser (`App: micro-ide Home`) |
| `Ctrl+Q` (or `exit` in Local Terminal) | Quit `micro-ide` |

> **Tip (native terminal selection):** While mouse capture is ON, dragging or double-clicking selects text inside the active panel (`micro-ide` copies on release by default, or on `Alt+C` if `auto_copy_selection` is `false`). To use your terminal's native selection instead, hold `Fn` (Terminal.app) / `Option` (iTerm2) / `Shift` (VS Code, Ghostty, Linux) while dragging, or run `View: Toggle Mouse Capture` from the Command Palette (`Ctrl+P`).

> **Note (macOS `Cmd` shortcuts in editors):** Standard macOS terminal emulators (Terminal.app, iTerm2, Ghostty, VS Code, etc.) intercept `Cmd+C`, `Cmd+X`, `Cmd+A`, and `Cmd+Z` at the window/menu level before `micro-ide` receives them. Use `Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `Ctrl+A`, and `Ctrl+Z`/`Ctrl+Y` inside the floating Editor, Commit Message popup, and Agent Queue editor. Native `Cmd+V` works directly via bracketed paste (`Event::Paste`), and `Cmd+C`/`X`/`A`/`Z` also work if your terminal is configured to forward `Cmd` (`Super`) keys.

> **Note (macOS `Option` key & non-US keyboard layouts):** Enabling **Use Option as Meta key** in Terminal.app turns *both* `Option` keys into `Alt`/`Meta` shortcuts, which prevents typing `Option`-composed symbols on non-US layouts (such as `#`, `@`, `|`, `~`, `{`, `}`, `[`, `]` on Spanish/European keyboards). In terminals that support per-side configuration, set only **Left Option** as Meta and leave **Right Option** as Normal (e.g., `macos-option-as-alt = left` in Ghostty, or *Left Option = Esc+* and *Right Option = Normal* in iTerm2) — or rebind `Alt+...` shortcuts in [`keybindings.json`](../keybindings.json).

---

## Customizing Keybindings (`keybindings.json`)

Set `"keybindings"` in [`settings.json`](SETTINGS.md) to a JSON file path (absolute, `~/...`, or relative to `settings.json`). On first run, `micro-ide` creates `keybindings.json` next to `settings.json` (and a reference copy is included in [`keybindings.json`](../keybindings.json)). If `"keybindings"` is omitted, `null`, empty, or fails to load, built-in defaults are used.

```json
{
  "palette": "Mod+P",
  "focus_term": "F1",
  "focus_remote_term": "F2",
  "focus_files": "F3",
  "focus_history": "F4",
  "focus_diff": "F5",
  "focus_agent": "F6",
  "focus_agent_queue": "F7",
  "commit": "Alt+C",
  "push": "Alt+P",
  "pull": "Alt+L",
  "focus_prev": "Alt+J",
  "focus_next": "Alt+K",
  "toggle_mouse": "none",
  "toggle_agent": "F8",
  "toggle_agent_passthrough": "Alt+A",
  "set_agent_auto_launch": "Alt+S",
  "add_project": "Alt+B",
  "open_folder": "F9",
  "worktrees": "none",
  "terminal_commands": "none",
  "toggle_term_maximize": "Alt+M",
  "toggle_panel_zoom": "F12",
  "quit": "Mod+Q"
}
```

- **Portable `Mod` modifier**: `Mod` (or `CmdOrCtrl` / `Primary`) displays as `Ctrl` and matches `Ctrl` on all platforms, plus `Cmd`/`Super` if your terminal forwards it.
- **Supported modifiers & keys**: `Mod`, `Ctrl`, `Alt` (`Opt`/`Meta`), `Shift`, `Super` (`Cmd`/`Win`), combined with letters, `F1`–`F24`, or named keys (`Enter`, `Esc`, `Tab`, `Space`, `Up`/`Down`/`Left`/`Right`, `PageUp`/`PageDown`, `Home`/`End`, `Backspace`, `Del`, `Ins`).
- **Multiple aliases & unbinding**: separate aliases with commas (e.g. `"Mod+J, F5"`), or set `""` / `"none"` to unbind an action.
- **Per-OS overrides**: add optional `"mac"`, `"linux"`, or `"windows"` objects inside `keybindings.json` to override specific actions per OS while sharing the same config across machines:
  ```json
  {
    "commit": "F2",
    "mac": { "commit": "Ctrl+G" },
    "linux": { "open_folder": "F11" }
  }
  ```
