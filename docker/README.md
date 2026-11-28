# Headless container

A Linux image that runs `gor-headless` (no window, no MuJoCo, no network). It is the **headless container path** of
the release; the desktop app and 3D view are Windows-only in this build.

Status in this repository: see `docs/RELEASE_NOTES.md` ("Container") for whether the image was actually built and run.
The Dockerfile has been written against the repository layout; treat anything not recorded there as **unverified**.

## Build and run

From the repository root (the build context must be the root):

```powershell
docker build -f docker/Dockerfile -t gor-headless .
docker run --rm --network none gor-headless                         # default command: smoke
docker run --rm --network none gor-headless pack verify
docker run --rm --network none gor-headless golden check
docker run --rm --network none gor-headless state --tick 100 --format json
```

Or all of it, with host/container comparison of `state --tick 100`: `pwsh scripts/docker.ps1 [-StartDaemon]` (Windows) or
`scripts/docker.sh` (Linux).

## What is in the image

* Stage 1: `rust:1.99.1-slim-bookworm` builds `gor-headless` with `cargo build --release --locked -p gor-cli`
  (needs `Cargo.lock`). Only `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/` and `crates/` are copied.
* Stage 2 (default target `runtime`): `debian:bookworm-slim`, non-root user `gor` (uid 10001),
  `/opt/gor/bin/gor-headless`, `/opt/gor/assets`, `/opt/gor/fixtures/golden`. No MuJoCo, no windowing libraries.
  `ENTRYPOINT ["gor-headless"]`, `CMD ["smoke"]`. Profile data goes to `/home/gor/data` (`GOR_HOME`), inside the container.
* Build needs the network (base images, crates). **Running** needs none: use `--network none`.

To keep run results, mount a volume: `docker run --rm --network none -v gor-data:/home/gor/data gor-headless run ...`.

## Optional: MuJoCo physics tests on Linux

```powershell
docker build -f docker/Dockerfile --target physics-tests -t gor-physics-tests .
docker run --rm gor-physics-tests          # cargo test --locked -p gor-physics
```

Downloads MuJoCo 3.17.0 (Linux x86-64) and checks its SHA-256 (`b3246fc6...e3e4`, first observed 2026-11-28; unlike the
Windows archive it was not pinned from an independent source). This target is **not part of the release check** and is
unverified unless `RELEASE_NOTES.md` records a run.
