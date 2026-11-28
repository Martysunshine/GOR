# Build status

Updated 2026-11-28, during Stage 0 / Stage 1, after the first parallel wave was interrupted by a usage
limit (resets 21:00 Europe/Berlin). Written so the work can be resumed without any chat history.

**Next unfinished acceptance test:** `A1-1a` in [`ACCEPTANCE.md`](ACCEPTANCE.md) (fresh offline launch: atlas
opens). Nothing in Stage 1 has reached `pass` yet; every row there is `unverified`.

**Branch:** work is on `stage1`. `main` still holds only the bootstrap commit and is fast-forwarded at each
verified stage gate. `main` is therefore always the last state that built and passed.

## What exists and was verified

| Piece | State | Evidence |
| --- | --- | --- |
| Root: workspace, pinned toolchain 1.99.1, MuJoCo 3.17.0 setup script (SHA-256 pinned), `.gitattributes`, docs | done | `scripts/setup.ps1` ran; MuJoCo present at `third_party/mujoco-3.17.0` |
| `gor-core` — the frozen contract (units, IDs, canonical JSON, terrain, routes, entities, world, snapshot, events, pack manifests, 3D message types) | done | `cargo test -p gor-core`: 70 passed; clippy `-D warnings` clean |
| Atlas data pack `assets/atlas/ukraine-region` (Natural Earth 5.1.2, Copernicus DEM GLO-90 60″ overview) | done | 10 files, 5.65 MB, content hash `58629ab8…ce8c`; four rebuilds byte-identical; QA render inspected (north up, relief registers with borders, Crimea per the Ukraine layer) |
| `gor-atlas` — loader, integrity checks, projection, shaded relief | done | 19 unit + 7 real-pack tests pass; real pack opens in ~0.2 s (debug) |
| `docs/TICK_SEMANTICS.md`, `DECISIONS.md`, `ACCEPTANCE.md` (367 rows, all `unverified`) | done | — |
| `gor-profiles` — profile schema, validation, drafts, registry | written | 20 tests pass |
| 3D spike (`spikes/g0-view3d`) — eframe host + MuJoCo worker process over pipes | smoke-verified | see below |

### 3D spike result so far (this laptop: i7-1260P, Intel Iris Xe, Windows 11 build 26300)

Observed in `spikes/g0-view3d/out/g0_report_smoke.json` and the captured window screenshot:
- Worker reports OpenGL 4.6 (Build 31.0.101.4255), **compatibility profile**, MuJoCo 3.17.0, height field 193×193.
- ~74 FPS at 1280×800 over the pipe (round trip mean 12 ms, p95 17 ms); host UI frame ~1.5 ms.
- Drone position sent vs read back from MuJoCo: bit-identical in 198 of 198 frames (max difference 0).
- Picking the image centre returns body `drone`; verified in a window at 2.0 pixels-per-point.
- **Not yet verified** (agent was cut off): fault injection (`abort`, `timeout`, `bad-gl`, missing DLL), height-field edit and
  scene-rebuild timings, `cargo test` finding `mujoco.dll` from a clean target, behaviour on real MuJoCo errors,
  worker exit when the host dies. The spike's written report was not delivered.

Verdict so far: the "eframe window + MuJoCo worker process" architecture works on this hardware. It is not yet
a full pass of the G0 exit criteria.

## In progress when interrupted (working tree, not yet passing)

| Lane | Crate(s) | State |
| --- | --- | --- |
| Exercise pack | `gor-exercise`, `assets/exercises/ridge-road`, `fixtures/orientation` | barely started: manifest declares a `gen-ridge-road` binary whose source does not exist yet, so this crate does not build |
| Engine | `gor-sim` | compiles, 0 tests; run-plan / manifest compiler partly written, engine and golden fixtures not yet |
| UI | `gor-ui` | ~3,400 lines written; does not build yet (declares modules `atlas_screen` etc. that are not written) |
| CLI | `gor-cli` | `assets.rs` (asset-root discovery) written; no commands yet |

## Resume plan

1. Re-run the four lane agents (exercise, engine, UI, 3D spike) from where they stopped; they have their briefs and saved work.
2. Merge, then build the desktop host `gor-app` and the worker `gor-view3d` from the spike's protocol.
3. Run Stage 1 acceptance (`A1-*`), update `ACCEPTANCE.md`, review, commit, fast-forward `main`, tag `stage-1`, push.

## Known facts to keep

- Build lanes with `--offline` (not `--locked`) and their own `CARGO_TARGET_DIR`; only the integrator edits root `Cargo.toml`.
- The Docker daemon was stopped at the start; container checks (`L4`) stay `unverified` until it is running.
- Natural Earth `adm0name` for Crimean towns says Russia (de facto source); the UI must derive country by point-in-polygon
  against the active boundary layer (`AtlasPack::place_country`), never show `adm0name`.
