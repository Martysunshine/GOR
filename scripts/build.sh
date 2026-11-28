#!/usr/bin/env bash
# Linux/macOS twin of build.ps1 for the headless runner (gor-app and gor-view3d are only built on Windows).
#   scripts/build.sh [--release]
set -euo pipefail
cd "$(dirname "$0")/.."
flags=()
[ "${1:-}" = "--release" ] && flags=(--release --locked)
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
echo "\$ cargo build -p gor-cli ${flags[*]:-}"
cargo build -p gor-cli ${flags[@]+"${flags[@]}"}
echo "BUILD OK (gor-headless only; the desktop app and 3D worker are built on Windows)"
