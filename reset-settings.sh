#!/usr/bin/env bash
set -euo pipefail

# Reset micro-ide settings.json, keybindings.json, and themes/default.json so they
# regenerate with the latest built-in defaults on next launch (or Settings: Reload).

removed=0

reset_dir() {
  local dir="$1"
  local files=(
    "$dir/settings.json"
    "$dir/keybindings.json"
    "$dir/themes/default.json"
  )
  for file in "${files[@]}"; do
    if [ -f "$file" ]; then
      rm -f "$file"
      echo "Removed: $file"
      removed=$((removed + 1))
    fi
  done
}

mode="${1:-all}"

case "$mode" in
  --local)
    reset_dir ".micro-ide"
    ;;
  --global)
    if [ -n "${HOME:-}" ]; then
      reset_dir "$HOME/.config/micro-ide"
    fi
    if [ -n "${APPDATA:-}" ]; then
      reset_dir "$APPDATA/micro-ide"
    fi
    ;;
  all|--all)
    reset_dir ".micro-ide"
    if [ -n "${HOME:-}" ]; then
      reset_dir "$HOME/.config/micro-ide"
    fi
    if [ -n "${APPDATA:-}" ]; then
      reset_dir "$APPDATA/micro-ide"
    fi
    ;;
  -h|--help)
    echo "Usage: ./reset-settings.sh [--all | --local | --global]"
    exit 0
    ;;
  *)
    echo "Unknown option: $mode" >&2
    echo "Usage: ./reset-settings.sh [--all | --local | --global]" >&2
    exit 1
    ;;
esac

if [ "$removed" -eq 0 ]; then
  echo "No settings files found to reset."
else
  echo "Done. Launch micro-ide (or run 'Settings: Reload') to regenerate defaults."
fi
