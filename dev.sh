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
  printf "%s [Y/n] " "$prompt"
  read -r reply
  case "${reply:-Y}" in
    [Yy]|[Yy][Ee][Ss]|"") return 0 ;;
    *) return 1 ;;
  esac
}

run_as_root() {
  if [ "${EUID:-$(id -u)}" -eq 0 ]; then
    "$@"
  elif command -v sudo >/dev/null 2>&1; then
    sudo "$@"
  else
    echo "Error: root privileges required to run: $*" >&2
    exit 1
  fi
}

check_system_deps() {
  case "$(uname -s)" in
    Darwin)
      if ! xcode-select -p >/dev/null 2>&1; then
        echo "Xcode Command Line Tools are not installed (required for C compiler / libgit2)." >&2
        if confirm "Run 'xcode-select --install' now?"; then
          xcode-select --install || true
          echo "Complete the installer dialog and re-run ./dev.sh." >&2
        else
          echo "Install them with: xcode-select --install" >&2
        fi
        exit 1
      fi
      ;;
    Linux)
      local has_cc=false
      local has_pkg_config=false
      if command -v cc >/dev/null 2>&1 || command -v gcc >/dev/null 2>&1 || command -v clang >/dev/null 2>&1; then
        has_cc=true
      fi
      if command -v pkg-config >/dev/null 2>&1; then
        has_pkg_config=true
      fi

      if [ "$has_cc" = false ] || [ "$has_pkg_config" = false ]; then
        echo "Missing Linux build dependencies (C compiler and/or pkg-config, required for libgit2)." >&2
        if confirm "Install required system build packages now?"; then
          if command -v apt-get >/dev/null 2>&1; then
            run_as_root apt-get update
            run_as_root apt-get install -y build-essential pkg-config curl git
          elif command -v dnf >/dev/null 2>&1; then
            run_as_root dnf install -y gcc pkgconf-pkg-config curl git
          elif command -v yum >/dev/null 2>&1; then
            run_as_root yum install -y gcc pkgconfig curl git
          elif command -v pacman >/dev/null 2>&1; then
            run_as_root pacman -Sy --noconfirm --needed base-devel pkgconf curl git
          elif command -v zypper >/dev/null 2>&1; then
            run_as_root zypper install -y gcc pkg-config curl git
          elif command -v apk >/dev/null 2>&1; then
            run_as_root apk add --no-cache build-base pkgconf curl git
          else
            echo "Unsupported package manager. Install a C compiler (gcc/clang) and pkg-config manually." >&2
            exit 1
          fi
        else
          echo "Please install a C compiler (gcc/clang) and pkg-config, then re-run ./dev.sh." >&2
          exit 1
        fi
      fi
      ;;
  esac
}

check_rust() {
  if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
    return 0
  fi

  echo "Rust (cargo/rustc) is not installed." >&2
  if command -v curl >/dev/null 2>&1 && confirm "Install Rust via rustup (https://sh.rustup.rs)?"; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    if [ -f "$HOME/.cargo/env" ]; then
      # shellcheck source=/dev/null
      source "$HOME/.cargo/env"
    fi
  else
    echo "Install Rust from https://rustup.rs/ (or: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh) and re-run ./dev.sh." >&2
    exit 1
  fi
}

check_system_deps
check_rust

if ! command -v git >/dev/null 2>&1; then
  echo "Warning: git is not installed; micro-ide requires git at runtime." >&2
fi

cargo build --release
exec ./target/release/micro-ide "$@"
