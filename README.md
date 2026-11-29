# GOR (Game of Robots) — Bullet Proof

A local-first 2D/3D sandbox for exploring how terrain, infrastructure damage, power limits and
telemetry outages affect civilian inspection vehicles — an aerial inspection drone and a ground
maintenance rover. You open a real reference atlas of Ukraine and its neighbours, enter the
fictional 80 km **Ridge Road** exercise, change it (topple a tower, remove a building, close a
road, reshape terrain), run the same inspection scenario before and after, and compare the
evidence.

> **Indicative simulation — fictional profiles and authored outages — not validated for
> operational planning.** Vehicle profiles are fictional; outages are scheduled time intervals.
> Radio propagation, jammer placement, military threat modelling and barrier-breach simulation are
> outside the scope of this software.

## Status

All four stages (`docs/briefs/01…04`) are implemented and validated on one Windows 11 laptop; a
release candidate is not tagged until the open items in `docs/STATUS.md` are closed. The live state of
every acceptance condition is in [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) (rows are `pass` only with
evidence); verified platforms, open defects and the manual checklist are in `docs/STATUS.md`.

| Stage | Brief | State |
| --- | --- | --- |
| 1 | Regional atlas and 3D foundation | implemented, first milestone verified on the demo laptop |
| 2 | Corridor and scenario editor | implemented; "After storm" authored through the UI |
| 3 | Vehicle profiles and repeatable runs | implemented; golden traces and UI/CLI parity verified |
| 4 | Comparison, testing and release | implemented; container verified; release candidate pending |

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/gor-core` | The frozen contract: units, IDs, canonical JSON, terrain, routes, entities, world snapshot, events, pack manifests |
| `crates/gor-atlas`, `crates/gor-exercise` | Independent loaders for the atlas pack and exercise packs; Ridge Road generator |
| `crates/gor-sim`, `crates/gor-profiles` | The simulation engine (single owner of simulation time) and vehicle profiles |
| `crates/gor-scenario`, `crates/gor-store` | Edit commands, revisions, persistence |
| `crates/gor-analysis`, `crates/gor-bundle` | Metrics, comparison, portable run bundles |
| `crates/gor-physics`, `crates/gor-view3d` | MuJoCo scene building; the 3D worker process |
| `crates/gor-ui`, `crates/gor-app` | egui screens; the desktop application `gor` |
| `crates/gor-cli` | The headless runner `gor-headless` |
| `assets/` | Bundled atlas and exercise packs (byte-exact, hash-verified) |
| `docs/` | Briefs, design background, acceptance registry, tick semantics, decisions |
| `tools/` | One-time dataset preparation (Python; the only parts that use the network) |

## Quick start (one command)

From the repository root on Windows, with Rust, MSVC Build Tools and PowerShell 7 installed:

```
dev                # build what changed and launch the desktop app
dev -No3d          # launch without the 3D view (2D only)
dev -Release       # optimised build (slower to build, faster to run)
dev -Smoke         # headless smoke test instead of the GUI
dev -SkipBuild     # launch the last build without building
```

`dev.cmd` runs `scripts/dev.ps1`. It fetches MuJoCo once if it is missing (the only step that needs
the network), builds `gor.exe`, the 3D worker `gor-view3d.exe` and `gor-headless.exe`, and starts the app.
Re-running is fast when nothing changed.

## Disk space

The sources, assets and docs are under 1 GB. Almost everything else is rebuildable compiler output in `target/`
(about 6 GB for the three apps). If disk is tight: `pwsh scripts/clean.ps1` deletes all build output (`-KeepTarget`
keeps the main `target/`). Use one shared `target/` for day-to-day work; extra `CARGO_TARGET_DIR` folders each cost
several GB. Street-level map data is cached on demand, capped at 2 GB by default (`--cache-max-mb`) and clearable
from the app's "Map data" panel; nothing is downloaded for places you never open.

## Setup (Windows)

Requirements for the initial install: Rust via `rustup` (the pinned toolchain 1.99.1 installs
automatically from `rust-toolchain.toml`), Visual Studio Build Tools (MSVC), PowerShell 7, and
network access once to fetch crates and MuJoCo. After that everything runs offline.

```powershell
pwsh scripts/setup.ps1          # fetch MuJoCo 3.17.0 (SHA-256 pinned) into third_party/
cargo test -p gor-core          # the contract crate's test suite
```

## Pinned versions

Pinned model, fixture and asset versions (a test, `crates/gor-cli/tests/records.rs`, compares these with the files):

| Item | Version |
| --- | --- |
| Rust toolchain | 1.99.1 (`rust-toolchain.toml`) |
| MuJoCo | 3.17.0 (SHA-256 pinned in `scripts/setup.ps1`) |
| Simulation model | `gor-model-1` (`MODEL_VERSION` in `gor-core`) |
| Golden fixture | `stage3` (`fixtures/golden/stage3`, F1-F5 traces) |
| Orientation fixture | `fixture_version` 1 (`fixtures/orientation/valley-yard.json`) |
| Atlas pack | `ukraine-region` 2026.11.29 (Natural Earth 5.1.2, Copernicus DEM GLO-90 relief) |
| Exercise packs | `ridge-road` 2026.11.28, `ukraine-fastiv-power` 2026.11.28 |

## Build, test, package, run

All scripts are PowerShell 7, set `$ErrorActionPreference = 'Stop'`, print each command they run and exit
non-zero on any failure. `*.sh` twins exist for the headless runner (`build.sh`, `test.sh`, `setup.sh`, `docker.sh`).
Status of each command as run on the build laptop (Windows 11 x64, `CARGO_BUILD_JOBS=2`) is recorded in
`docs/RELEASE_NOTES.md`; a command listed below with "not yet run" has never been executed.

```powershell
pwsh scripts/setup.ps1                      # MuJoCo 3.17.0, once (network)
pwsh scripts/build.ps1 [-Release]           # gor.exe, gor-view3d.exe, gor-headless.exe
pwsh scripts/test.ps1 [-Quick]              # tests, clippy, pack verify, smoke, golden check, dependency audits
pwsh scripts/package.ps1                    # dist/gor-<version>-windows-x64.zip + SHA-256 + PE import audit
pwsh scripts/verify_package.ps1 dist/gor-<version>-windows-x64.zip   # fresh dir, fresh profile, stripped PATH
pwsh scripts/offline_check.ps1              # no network crates; smoke with a dead proxy
pwsh scripts/docker.ps1 [-StartDaemon]      # headless container, --network none  (see docker/README.md)
pwsh scripts/release_notes.ps1              # docs/RELEASE_NOTES.md skeleton with real values
```

Launch (from a build tree or the unzipped package): `gor.exe`, `gor.exe --no-3d`, `gor.exe --probe-3d`,
`gor-headless.exe smoke`. Self-test: `gor.exe --ui-script crates\gor-app\scripts\first_milestone.script --capture-dir out\fm`
(see `crates/gor-app/SELFTEST.md`). A source build needs `third_party/mujoco-3.17.0` from `setup.ps1` and a committed
`Cargo.lock` (release builds use `--locked`).

Install instructions, the three-minute walkthrough and the known-limits sheet:
[`docs/INSTALL.md`](docs/INSTALL.md), [`docs/WALKTHROUGH.md`](docs/WALKTHROUGH.md), [`docs/KNOWN_LIMITS.md`](docs/KNOWN_LIMITS.md);
performance record: [`docs/PERFORMANCE.md`](docs/PERFORMANCE.md).

## Key documents

- [`docs/MAP_HANDOFF.md`](docs/MAP_HANDOFF.md) — the real-terrain Kharkiv fields (map layers, satellite imagery,
  bare-earth terrain): what is committed, how to open them, how to rebuild the data.
- [`docs/TICK_SEMANTICS.md`](docs/TICK_SEMANTICS.md) — how simulated time advances; the golden fixtures.
- [`docs/DECISIONS.md`](docs/DECISIONS.md) — values and readings the briefs left open.
- [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) — every acceptance condition, its evidence and status.
- [`THIRD_PARTY.md`](THIRD_PARTY.md) — licences of software and data.
