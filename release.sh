#!/usr/bin/env bash
set -euo pipefail

# Ensure ~/.cargo/bin is in PATH if rustup was installed in a non-login shell
if [ -f "$HOME/.cargo/env" ]; then
  # shellcheck source=/dev/null
  source "$HOME/.cargo/env"
fi

confirm() {
  local prompt="$1"
  if [ ! -t 0 ]; then
    return 1
  fi
  printf "%s [y/N] " "$prompt"
  read -r reply
  case "${reply:-N}" in
    [Yy]|[Yy][Ee][Ss]) return 0 ;;
    *) return 1 ;;
  esac
}

get_current_tag() {
  git describe --tags --abbrev=0 2>/dev/null \
    || git tag --sort=-v:refname | head -n 1 \
    || true
}

get_cargo_version() {
  awk -F'"' '/^version = "/ { print $2; exit }' Cargo.toml
}

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "Error: must be run inside a git repository." >&2
  exit 1
fi

current_tag="$(get_current_tag)"
current_cargo_version="$(get_cargo_version)"

if [ $# -eq 0 ]; then
  echo "Current tag:        ${current_tag:-<none>}"
  echo "Cargo.toml version: ${current_cargo_version:-<unknown>}"
  echo "Usage: ./release.sh <version> (e.g., 1.2.0 or v1.2.0)"
  exit 0
fi

case "$1" in
  -h|--help)
    echo "Usage: ./release.sh [<version>]"
    echo "  Without arguments: shows the current git tag and Cargo.toml version."
    echo "  With <version>:    updates Cargo.toml/Cargo.lock, commits, creates tag v<version>, and optionally pushes."
    exit 0
    ;;
esac

if [ $# -ne 1 ]; then
  echo "Error: expected at most 1 argument." >&2
  echo "Usage: ./release.sh <version> (e.g., 1.2.0 or v1.2.0)" >&2
  exit 1
fi

raw_input="$1"
version="${raw_input#v}"
tag="v${version}"

if [[ ! "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: invalid version '$raw_input'. Expected semver like 1.2.0 or v1.2.0." >&2
  exit 1
fi

if [ -n "$(git status --porcelain)" ]; then
  echo "Error: working tree has uncommitted changes. Commit or stash them before releasing." >&2
  exit 1
fi

if git rev-parse -q --verify "refs/tags/$tag" >/dev/null 2>&1; then
  echo "Error: tag '$tag' already exists." >&2
  exit 1
fi

echo "Current tag:        ${current_tag:-<none>}"
echo "Cargo.toml version: ${current_cargo_version:-<unknown>}"
echo "Target release:     $tag (Cargo.toml -> $version)"
echo

if ! confirm "Update Cargo.toml/Cargo.lock, commit, and create tag '$tag'?"; then
  echo "Aborted. No changes made."
  exit 0
fi

awk -v ver="$version" '
  !done && /^version = "/ {
    print "version = \"" ver "\""
    done = 1
    next
  }
  { print }
' Cargo.toml > Cargo.toml.tmp
mv Cargo.toml.tmp Cargo.toml

if command -v cargo >/dev/null 2>&1; then
  cargo update -p micro-ide --offline >/dev/null 2>&1 \
    || cargo metadata --offline >/dev/null 2>&1 \
    || true
fi

git add Cargo.toml
if [ -f Cargo.lock ]; then
  git add Cargo.lock
fi

git commit -m "Bump version $tag"
git tag -a "$tag" -m "$tag"

echo
echo "Created commit and tag '$tag' locally."

if confirm "Push commit and tag '$tag' to origin?"; then
  branch="$(git symbolic-ref --short HEAD 2>/dev/null || echo HEAD)"
  git push origin "$branch"
  git push origin "$tag"
  echo "Pushed '$branch' and '$tag' to origin."
else
  echo "Skipped push. Push later with:"
  echo "  git push origin HEAD && git push origin $tag"
fi
