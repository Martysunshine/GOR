#!/usr/bin/env bash
# Linux/macOS twin of test.ps1 for the parts that build without a window or MuJoCo: gor-cli and its dependencies.
# Non-zero exit if any step fails (set -e).   scripts/test.sh [--quick]
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
run() { echo "\$ $*"; "$@"; }
pkgs=(-p gor-core -p gor-atlas -p gor-exercise -p gor-profiles -p gor-sim -p gor-scenario -p gor-store -p gor-analysis -p gor-bundle -p gor-cli)
if [ "${1:-}" = "--quick" ]; then
  run cargo test "${pkgs[@]}" --lib
else
  run cargo test "${pkgs[@]}"
  run cargo clippy "${pkgs[@]}" --all-targets -- -D warnings
fi
run cargo build -p gor-cli
bin="${CARGO_TARGET_DIR:-target}/debug/gor-headless"
run "$bin" pack verify
[ "${1:-}" = "--quick" ] || run "$bin" smoke
run "$bin" golden check
# dependency audit: nothing on the D-20 deny-list and no window/MuJoCo crate in the headless tree
tree=$(cargo tree -p gor-cli -e normal,build --prefix none --offline | awk '{print $1}' | sort -u)
if echo "$tree" | grep -xE 'reqwest|ureq|hyper|curl|isahc|attohttpc|surf|tungstenite|tokio-tungstenite|native-tls|rustls|openssl|winit|eframe|egui|mujoco-rs|mujoco-sys'; then
  echo "FAILED: forbidden crate in the gor-cli tree" >&2
  exit 1
fi
echo "ALL STEPS PASSED"
