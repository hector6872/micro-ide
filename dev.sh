#!/usr/bin/env bash
set -euo pipefail

cargo build --release
exec ./target/release/micro-ide "$@"
