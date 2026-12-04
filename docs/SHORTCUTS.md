# Keyboard Shortcuts & Mouse

*(Global shortcuts below are the defaults and can be customized in [`settings.json`](SETTINGS.md#options) under `"shortcuts"` — changes appear dynamically in the bottom bar and Command Palette. Use `Ctrl` / `Mod` on all platforms, including macOS, since macOS terminal emulators intercept `Cmd+K` / `Cmd+P` at the window level.)*

| Shortcut / Action | Description |
| --- | --- |
| `Left Click` (on any panel) | Switch focus to the clicked panel (`Files`, `History`, `Diff`, `Terminal`, or `Agent`), select a file in `Files`, click `↗ Finder` / `↗ Explorer` / `↗ Open` in the `Files` header to open the repo folder, or launch/stop an agent in `Agent` |
| `Mouse Wheel` (in `Diff` / `Files`) | Scroll the Git Diff or move through the modified files list (updating `Git Diff`) |
| `Ctrl+P` | Open or close the Command Palette (works from any panel, including Terminal and Agent) |
| `Ctrl+K` or `F6` | Switch focus to the next panel (`Files` → `History` → `Diff` → `Terminal` → `Agent` if open) |
| `Ctrl+J` or `F5` | Switch focus to the previous panel (`Files` ← `History` ← `Diff` ← `Terminal` ← `Agent` if open) |
| `Tab` (in Terminal / Agent) | Send `Tab` to the active PTY |
| `↑` / `↓` or `j` / `k` | Navigate lists cyclically (`Files`, `Agent` launchers, Command Palette `↑` / `↓`), or scroll the Git Diff |
| `1`–`9` (in `Agent`) | Quick-launch the corresponding agent from `agent_launchers` when no agent is running |
| `Enter` | Open the floating quick editor (in `Files`), launch the selected agent (in `Agent`), run the selected command (in Command Palette), or confirm commit |
| `Ctrl+F` (in Editor) | Open the search prompt to find text (case-insensitive) |
| `F3` or `Ctrl+N` (in Editor) | Jump to the next search match (wraps around) |
| `Ctrl+G` (in Editor) | Open the go-to-line prompt |
| `Esc` | Close the floating editor (prompts to save `y`/`n` if modified), Command Palette, commit popup, or search/go-to-line prompt, or dismiss an Agent error |
| `F2` | Open the `Commit All` message popup |
| `F3` | Run `git push` |
| `F4` | Run `git pull` |
| `F7` | Toggle mouse capture ON/OFF (disable to select/copy text freely without holding `Fn`/`Option`/`Shift`) |
| `F8` | Show or hide the Agent panel (persisted to `settings.json`) |
| `F9` or `o` (in `Files`) | Open the repository root folder in Finder / Explorer / File Manager (or custom `open_folder_command` from `settings.json`) |
| `r` (in Files / Diff) | Manually refresh status, diff, and history (resets diff scroll) |
| `Ctrl+Q` (or `exit` in Terminal) | Quit `micro-ide` |

> **Tip (selecting text with the mouse):** While mouse capture is ON, hold `Fn` (Terminal.app) / `Option` (iTerm2) / `Shift` (VS Code, Ghostty, Linux) while dragging to select and copy text, or press **`F7`** to temporarily turn mouse capture OFF.
