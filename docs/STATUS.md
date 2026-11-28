# Build status

Written 2026-11-28 by the acceptance-registry lane, from the evidence files named below. Nothing here comes from reading code
alone. The fix lanes for the validator's defects were still running when this was written, so every number describes the
tree **before** those fixes (except where stated).

**Next unfinished acceptance test:** `A1-1c` in [`ACCEPTANCE.md`](ACCEPTANCE.md): cached startup measured on the demo laptop in
seconds against the 30-second target. The only measurement is from a **debug** build; a release-build `--perf-script` run
produces the missing evidence. (`A1-1a`, `A1-1b`, `U-2a` have all the agent-producible levels and wait only on manual step C1.)

## Acceptance summary (367 rows)

| Section | Rows | pass | unverified | fail |
| --- | --- | --- | --- | --- |
| A1 brief 01 acceptance | 18 | 6 | 12 | 0 |
| B1 brief 01 build steps | 41 | 26 | 15 | 0 |
| A2 brief 02 acceptance | 32 | 22 | 10 | 0 |
| B2 brief 02 build steps | 51 | 39 | 12 | 0 |
| A3 brief 03 acceptance | 22 | 20 | 2 | 0 |
| B3 brief 03 build steps | 40 | 40 | 0 | 0 |
| A4 brief 04 acceptance | 66 | 37 | 29 | 0 |
| B4 brief 04 build steps | 15 | 12 | 1 | 2 |
| U owner requirements | 27 | 15 | 12 | 0 |
| R realism track | 21 | 10 | 11 | 0 |
| X cross-cutting rules | 34 | 22 | 12 | 0 |
| **Total** | **367** | **249** | **116** | **2** |

Before this update all 367 were `unverified`. By stage gate: Stage 1 (A1, B1, U-1/U-2, X S1 rows, R-1) is largely credited except
the manual rows and release-build performance; Stage 2 (A2, B2) lacks the live-3D edit checks and the UI-vs-reference state hash;
Stage 3 (A3, B3, U-3) is almost fully credited (A3-6d needs a container bundle run, A3-6f needs Linux physics);
Stage 4 (A4, B4, U-4) is held back by performance (release build), the timed demo, regenerated release notes, container bundle
import, and the two package failures below.

**Two rows are `fail`:** `B4-5a` and `B4-5b`. The package does not contain the app-local Visual C++ runtime (the only one on the
build machine, 14.29, is older than the 14.40 that `mujoco.dll` needs), so the package audit finds a non-system DLL outside the
package. It is documented as an install requirement (`INSTALL.md`, `KNOWN_LIMITS.md`). Either ship a 14.40+ runtime app-locally or
the owner accepts and re-words the requirement.

How levels were credited is written at the top of `ACCEPTANCE.md`. In short: L1 = a test that passed in `out/full-test.log`
(every test name in the registry was checked against that log); L2 = kittest, AppCore test or a real-window script that clicks the
widgets; L3 = real-window scripted run with captures; L4 = container run. Document rows (`L1 (record)`) stay `unverified` because no
automated check reads those files.

## What is built (by stage)

| Stage | Contents | State |
| --- | --- | --- |
| 0 | Workspace, pinned toolchain 1.99.1, MuJoCo 3.17.0 (SHA-256 pinned), `gor-core` contract, atlas pack, `gor-wire`, 3D spike | built |
| 1 | `gor-atlas`, `gor-exercise` (Ridge Road generator and pack), `gor-sim`, `gor-ui` atlas / start / exercise screens, `gor-physics`, `gor-view3d` worker, `gor-app` window host with scripted self-test, `gor-cli` (`gor-headless`) | built, first milestone passed in a real window |
| 2 | `gor-scenario` (edit commands, brush, undo/redo, revisions), `gor-store` (atomic saves, drafts, migration), editor UI | built, After storm authored in the real window |
| 3 | `gor-profiles`, engine behaviours and golden fixtures F1-F5, profile / run-setup / replay UI | built, full story passed in a real window |
| 4 | `gor-analysis` (metrics, comparison, causes), `gor-bundle` (portable run bundles, `report.html`), compare UI, package, container, offline check | built; package and container verified as listed below |
| R | Navigable atlas; real-terrain Fastiv power-line pack (`assets/exercises/ukraine-fastiv-power`, 203 tower/pole entities, 2,154 buildings) | built |

## Commands, exactly as run

Windows 11 Home build 26300, ASUS Zenbook-class laptop (i7-1260P, Intel Iris Xe), `CARGO_BUILD_JOBS=2`, PowerShell 7 and Git Bash.

```powershell
pwsh scripts/test.ps1                      # out/full-test.log: 1048 tests passed, 0 failed; clippy -D warnings clean;
                                           #   pack verify, smoke, golden check OK; four dependency audits PASS (722.6 s)
pwsh scripts/package.ps1                   # dist/gor-0.1.0-windows-x64.zip (19.8 MB, SHA-256 in release/package-info.json)
pwsh scripts/verify_package.ps1 dist/gor-0.1.0-windows-x64.zip   # fresh dir, fresh profile, stripped PATH (see below: 2 checks failed)
pwsh scripts/offline_check.ps1             # PASS (automated parts only)
pwsh scripts/docker.ps1 -StartDaemon       # image gor-headless:0.1.0 (146 MB), docker run --network none: PASS
crates/gor-app/scripts/run_first_milestone.ps1   # PASSED, out/first-milestone
crates/gor-app/scripts/run_full_story.ps1        # PASSED, out/full-story
gor.exe --perf-script ... --perf-out ...         # out/perf3/perf.json (debug build)
CARGO_TARGET_DIR=target-registry cargo test -p gor-physics --offline   # clean target dir: 46 passed (registry lane)
CARGO_TARGET_DIR=target-registry cargo test -p gor-cli --offline --test preview_any_exercise   # 2 passed (registry lane)
```

Launch: `gor.exe`, `gor.exe --no-3d`, `gor.exe --probe-3d`, `gor-headless.exe smoke`. Self-test:
`gor.exe --ui-script crates\gor-app\scripts\first_milestone.script --capture-dir out\fm` (see `crates/gor-app/SELFTEST.md`).
`gor-headless golden check`, `pack verify` and `state --tick N --format json` run the same way from the package or the container.

## Evidence in hand

* **Full suite**: `out/full-test.log` (1048 passed / 0 failed), `release/test-summary.json`. Produced before the latest fix lanes.
* **First milestone, real window** (`out/first-milestone`): drone-1 at tick 1: headless == 2D inspector == 3D MuJoCo read-back at
  29647192 / 17976818 / 224000 mm (delta 0 mm), 3D frame digest equals the snapshot digest.
* **Fault runs** (`out/fault-abort`, `-timeout`, `-bad-gl`, `-missing*`): "3D view unavailable" with the reason, 2D usable.
* **Full story** (`out/full-story`, 15 PNGs): edit After storm, save, reopen both, duplicate profile (speed 6, battery 90,
  pause_until_restored), run both variants to tick 2400, compare (rover blocked at tick 838 on seg-041, event #455), answers (a)(b)(c),
  export 1.34 MiB bundle, import, rerun "Reproduced"; UI event digests equal the headless run-manifest digests (baseline d5fa1993...,
  after-storm 8ac226d0...).
* **Independent validator** (`out/validate`, scripts in `crates/gor-app/scripts/validate/`): real Fastiv pack opens and runs
  (warm open 364 ms, 3D first picture 2.94 s, peak about 596 MB app + 799 MB worker, debug); editor tools, undo across the chunk
  seam, field errors, Save as branch, crash recovery after `Stop-Process -Force`, map waypoints with an outage pause, kill-worker and
  Retry, corrupt pack names the asset with the installed tree unchanged, truncated run file and schema 99 revision refused with bytes
  unchanged, 20 view switches, 800x500 cramped but alive, headless parity.
* **Container**: `smoke`, `pack verify`, `golden check` pass with `--network none`; `state --tick 100 --format json` is byte-identical
  host vs container. Optional `physics-tests` target not run.
* **Package**: SHA256SUMS (396 files), `pack verify`, `smoke`, `golden check` and the `--no-3d` first milestone PASSED in a fresh
  dir and profile. **The packaged 3D self-test and with-3D first milestone FAILED** (texture error); fixed in source and confirmed
  by the visual lane in a clean temp folder, but the **package was not rebuilt or re-verified**.
* **Offline**: no network crates (gor-app 355, gor-cli 71 crates), packaged smoke with a dead proxy passes.
* **Performance (debug build only)**: startup to atlas 2.4-2.7 s, atlas to exercise 1.2-1.9 s, 2D/3D switch 4.5-7 ms warm, jump to km
  6-10 ms, peak working set about 520 MB app + 404 MB worker. **Release numbers and the 30 s / 1 s targets are not measured.**

## Platforms actually verified

* **Windows 11 Home build 26300 laptop** (i7-1260P, Intel Iris Xe, OpenGL 4.6 compatibility profile, wgpu Vulkan for 2D): everything
  marked L3 above. No other Windows version, GPU or clean machine.
* **Linux: only the headless container** (no window, no MuJoCo). Native 3D on any other host is `unverified`; the 2D views are the
  verified fallback.

## Open defects from the independent validator

The validator reported defects **D1-D8** (see `out/validate/`). They were being fixed by other lanes when this was written, so all are
recorded as **open** and no row they affect has been credited on the strength of a fix. The detail text of D1-D8 was not
supplied to the registry lane: the integrator should paste it here when the fixes land and re-run the affected scripts.
Registry-lane findings that need an owner decision or a fix:

* **UI-authored After storm differs from the reference.** Full-story state hash 4377b1c4... vs `gor-headless revision create-after-storm`
  965e1109... (the debris is placed at a click offset by the script, at +4 m / +3 m by the reference). Blocks `A2-7e` and `B2-6h`.
  Align the script (or the reference) and compare hashes.
* **Package lacks the VC++ runtime** (`B4-5a`, `B4-5b` fail) and the packaged 3D has not been re-verified after the texture fix.
* **`docs/RELEASE_NOTES.md` is stale** (records a quick-mode run with one failed suite and the failed 3D package check); regenerate it with
  `scripts/release_notes.ps1` after the final runs. `README.md`'s stage table still says stages 2-4 "not started"; it is a root file and
  was not edited by this lane.
* **No `GOR_3D_FAULT=missing-dll`** value exists (the missing-worker case stands in); a truly missing `mujoco.dll` was not run (`X-19`).
* **Atlas relief lacks 22 of 448 GLO-90 tiles** (masked, documented in `KNOWN_LIMITS.md`).
* **Legacy-fixture wording**: the requirement says v1 -> v2 migration; the shipped migration is v0 -> v1 (`B1-1b`, `A4-2c`).

## What is unverified, and why

* Native launch with the network physically off (M, C1); a host without OpenGL (M, C2); a clean-OS install (M, C3); any non-Windows
  native run (M, C4).
* Release-build performance and the 30 s / 1 s targets (`A1-1c`, `A4-7a-d`).
* Picking by clicking in the 3D panel of a live window (`B1-D3c`), fps inside the panel (`B1-D3b`), landmark readback and hill/valley
  sides in the live 3D view (`A1-2a-c`), edit consistency in a live 3D window (`A2-2a-e`, `B2-3a`, `B2-3e`).
* Linux `gen-ridge-road --check`, Linux physics tests (`A3-6f`, `A4-3b`), bundle import in the container (`A3-6d`, `A4-11b`, `U-4d`, `A4-6a`).
* The timed three-minute demo (`A4-17`) and a tagged candidate (`A4-18`).
* Every document row (`L1 (record)`: README, release notes, INSTALL, scope scans X-25/U-5c, repository-process rows X-30 to X-33): no
  automated check reads them. Adding small assertion tests for them would flip a large group of rows.
* Interactive human click-through.

## Manual checklist for the owner

1. **C1**: airplane mode and cable unplugged; start `gor.exe` from the unzipped package; atlas opens, open Ridge Road; import the exported
   bundle into a fresh profile (`GOR_HOME`) and replay it. Rows: A1-1a, A1-1b, U-2a, A4-6a.
2. **C2**: on a machine or VM without a working OpenGL driver start `gor.exe`; 3D panel says "3D unavailable" with a reason, atlas and 2D
   respond; `gor-headless smoke` exits 0. Rows: A1-4a, A1-4b.
3. **C3**: on a Windows 11 machine that never had GOR, Rust, MuJoCo or the VC++ runtime, follow only `INSTALL.md` (install the VC++
   Redistributable 14.40+ first), open the sample exercise, then go offline and import and replay the bundle; a second person edits a
   scenario, adds a vehicle, compares two runs and reopens the bundle. Rows: A4-6a, A4-12a, B4-0a.
4. **C4**: any other OS natively: record it as `unverified` for 3D.
5. After the fix lanes: rebuild the package, re-run `verify_package.ps1`, `run_first_milestone.ps1`, `run_full_story.ps1`, a **release**
   `--perf-script`, `scripts/test.ps1`, `scripts/docker.ps1`, then regenerate the release notes.

## Licence and wording questions for the owner

* **Copernicus GLO-30 via AWS Open Data** (Fastiv real-terrain pack, `tools/area-prep`) and GLO-90 (atlas relief): is redistribution
  inside the package allowed under the Full, Free and Open licence, with the notices in `ATTRIBUTION.md` and `THIRD_PARTY.md`?
* **OpenStreetMap / ODbL** for the Fastiv pack: is the pack a "Produced Work" (attribution only) or a derivative database that triggers
  share-alike? `ATTRIBUTION.md` carries the notice, but the status is a legal reading.
* **`mujoco-rs` 7.1.0** is MIT OR Apache-2.0 with an added clause reserving rights against text/data mining and AI training: confirm that
  using it as a dependency is acceptable.
* **Product title**: the window title and README use "GOR - Game of Robots - Bullet Proof". Confirm the "Bullet Proof" wording is wanted
  for a civilian-inspection product.

## Next steps

1. Land the D1-D8 fixes; re-run the scripts above on the fixed build; update the affected rows.
2. Fix the UI-vs-reference After storm mismatch (`A2-7e`, `B2-6h`).
3. Decide on the VC++ runtime (ship app-locally or accept the install requirement) and rebuild and re-verify the package.
4. Release-build perf run (`A1-1c`, `A4-7a-d`); container bundle import; time the walkthrough (`A4-17`).
5. Add assertion tests for document and scan rows (X-25, U-5, record rows) and regenerate `RELEASE_NOTES.md`.
