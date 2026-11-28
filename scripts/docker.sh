#!/usr/bin/env bash
# Build the headless image and run the headless checks in it with no network. Non-zero exit on failure.
#   scripts/docker.sh [--physics-tests]
set -euo pipefail
cd "$(dirname "$0")/.."
ver=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p}' Cargo.toml | head -n1)
[ -n "$ver" ] || { echo "FAILED: cannot read the workspace version" >&2; exit 1; }
image="gor-headless:$ver"
run() { echo "\$ $*"; "$@"; }

docker info >/dev/null 2>&1 || { echo "FAILED: the Docker daemon is not running" >&2; exit 1; }
echo "== build $image"
run docker build -f docker/Dockerfile -t "$image" .
for args in "smoke" "pack verify" "golden check"; do
  echo "== docker run --network none: $args"
  # shellcheck disable=SC2086
  run docker run --rm --network none "$image" $args
done
echo "== docker run --network none: state --tick 100 --format json"
run docker run --rm --network none "$image" state --tick 100 --format json
if [ "${1:-}" = "--physics-tests" ]; then
  echo "== physics-tests target"
  run docker build -f docker/Dockerfile --target physics-tests -t "gor-physics-tests:$ver" .
  run docker run --rm "gor-physics-tests:$ver"
fi
echo "CONTAINER CHECKS PASSED"
