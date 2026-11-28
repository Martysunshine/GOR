#!/usr/bin/env bash
# Fetch the pinned MuJoCo 3.17.0 Linux library into third_party/. Non-zero exit on any failure.
# (Linux twin of setup.ps1.) The SHA-256 is of the archive as first observed on 2026-11-28 (trust on first
# use; setup.ps1 pins the Windows archive from the release page). A changed archive fails loudly.
set -euo pipefail
cd "$(dirname "$0")/.."
ver=3.17.0
sha=b3246fc698ca27e05ce36047fe2b6866fe23c9e95a26b3a84dd48f011b85e3e4
dest=third_party/mujoco-$ver
if ls "$dest"/lib/libmujoco.so* >/dev/null 2>&1; then echo "MuJoCo $ver already present"; exit 0; fi
mkdir -p third_party
tgz=third_party/mujoco-$ver-linux-x86_64.tar.gz
curl -fsSL -o "$tgz" "https://github.com/google-deepmind/mujoco/releases/download/$ver/mujoco-$ver-linux-x86_64.tar.gz"
echo "$sha  $tgz" | sha256sum -c - || { rm -f "$tgz"; echo "FAILED: SHA-256 mismatch; the download was deleted" >&2; exit 1; }
tar -xzf "$tgz" -C third_party
rm "$tgz"
echo "MuJoCo $ver installed at $dest (sha256 verified)"
