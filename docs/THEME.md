# Theme Configuration

Set `"theme"` in [`settings.json`](SETTINGS.md) to a JSON file path (absolute, `~/...`, or relative to `settings.json`). On first run, `micro-ide` also creates `themes/default.json` next to `settings.json` (and a reference copy is included in [`themes/default.json`](../themes/default.json)). If `"theme"` is omitted, empty, or fails to load, built-in default colors are used.

- By default `bg_color` and `fg_color` are `"reset"` (inheriting the terminal's background and foreground), and any color defined in the theme JSON overrides the default. `muted_color` is used for secondary/placeholder text as well as the unfocused terminal cursor background.
- Supports standard terminal names (`yellow`, `cyan`, `darkgray`, `reset`, etc.), `#RRGGBB` hex values, or 256-color indices (`"0"`–`"255"`).

## Default Theme (`themes/default.json`)

```json
{
  "bg_color": "reset",
  "fg_color": "reset",
  "accent_color": "yellow",
  "palette_color": "cyan",
  "palette_select_bg": "darkgray",
  "palette_select_fg": "white",
  "divider_color": "darkgray",
  "status_color": "darkgray",
  "muted_color": "darkgray",
  "stop_color": "red",
  "diff_add_color": "green",
  "diff_del_color": "red",
  "diff_hunk_color": "cyan"
}
```
