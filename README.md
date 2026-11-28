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

Under active construction, in four stages (`docs/briefs/01…04`). The live state of every acceptance
condition is in [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md); stage reports, verified platforms and
the next unfinished acceptance test are in `docs/STATUS.md` (written at each stage gate).

| Stage | Brief | State |
| --- | --- | --- |
| 1 | Regional atlas and 3D foundation | in progress |
| 2 | Corridor and scenario editor | not started |
| 3 | Vehicle profiles and repeatable runs | not started |
| 4 | Comparison, testing and release | not started |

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

## Setup (Windows)

Requirements for the initial install: Rust via `rustup` (the pinned toolchain 1.99.1 installs
automatically from `rust-toolchain.toml`), Visual Studio Build Tools (MSVC), PowerShell 7, and
network access once to fetch crates and MuJoCo. After that everything runs offline.

```powershell
pwsh scripts/setup.ps1          # fetch MuJoCo 3.17.0 (SHA-256 pinned) into third_party/
cargo test -p gor-core          # the contract crate's test suite
```

Launch and test commands for the application and the headless runner are added here as each stage
lands, exactly as they were run.

## Key documents

- [`docs/TICK_SEMANTICS.md`](docs/TICK_SEMANTICS.md) — how simulated time advances; the golden fixtures.
- [`docs/DECISIONS.md`](docs/DECISIONS.md) — values and readings the briefs left open.
- [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) — every acceptance condition, its evidence and status.
- [`THIRD_PARTY.md`](THIRD_PARTY.md) — licences of software and data.
