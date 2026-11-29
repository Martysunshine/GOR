# Build status

Written 2026-11-28 by the acceptance-registry lane, from the evidence files named below. Nothing here comes from reading code
alone. The fix lanes for the validator's defects were still running when this was written, so every number describes the
tree **before** those fixes (except where stated).

**Next unfinished acceptance test:** `A1-2a` in [`ACCEPTANCE.md`](ACCEPTANCE.md): a landmark selected in a live window shows the same selection in 2D and 3D (only a vehicle selection has L3). `A1-1c` and `A4-7a-d` were credited on 2026-11-29 by the release-verification lane from a release-build `--perf-script` run ([`PERFORMANCE.md`](PERFORMANCE.md)); `A1-1a`, `A1-1b`, `U-2a` still wait only on manual step C1.

## Acceptance summary (367 rows)

Updated 2026-11-29 by the release-verification lane: seven rows moved to `pass` (`A1-1c`, `A4-7a`-`A4-7d` from the release performance run; `A3-6d`, `U-4d` from the container bundle round trip). Package evidence is from a package built from the **2026-11-29 working tree, not the tag `v0.1.0-rc1`** (see below).

| Section | Rows | pass | unverified | fail |
| --- | --- | --- | --- | --- |
| A1 brief 01 acceptance | 18 | 7 | 11 | 0 |
| B1 brief 01 build steps | 41 | 26 | 15 | 0 |
| A2 brief 02 acceptance | 32 | 22 | 10 | 0 |
| B2 brief 02 build steps | 51 | 39 | 12 | 0 |
| A3 brief 03 acceptance | 22 | 21 | 1 | 0 |
| B3 brief 03 build steps | 40 | 40 | 0 | 0 |
| A4 brief 04 acceptance | 66 | 41 | 25 | 0 |
| B4 brief 04 build steps | 15 | 12 | 1 | 2 |
| U owner requirements | 27 | 16 | 11 | 0 |
| R realism track | 21 | 10 | 11 | 0 |
| X cross-cutting rules | 34 | 22 | 12 | 0 |
| **Total** | **367** | **256** | **109** | **2** |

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
* **Package (rebuilt 2026-11-29, working tree, not the tag)**: `gor-0.1.0-windows-x64.zip` 20,128,877 bytes, SHA-256
  `062675de053f38080bdf4d96b26e00b023cb35514406a4b935986d5dbc947d4d` (`release/package-info.json`). `verify_package.ps1 -Require3d`
  twice in a row, all 8 checks PASS each time: SHA256SUMS (396 files), `pack verify`, `smoke`, `golden check`,
  **`gor-view3d --self-test` PASS (the terrain_tex fix works in the package)**, first milestone `--no-3d` PASS, first milestone **with 3D PASS
  (3D status ready, matches_snapshot true, max_delta_mm 0, tick 1)** (`release/perf-release/verify-attempt4.log`, `-attempt5.log`,
  `release/verify-summary.json`). Three earlier attempts failed and are kept as `verify-attempt1-3.log`: (1) stale script label (the
  working-tree UI says "Open Ukraine map", the scripts said "Open the regional atlas": scripts patched in the copy, not the cause of a defect in the package),
  (2) and (3) a scripted click on "Resume"/"Step" was lost while other lanes were compiling (flaky focus/CPU); `verify_package.ps1` now retries an
  app run up to 3 times (`-AppAttempts`) and prints each attempt. PE-import audit (`release/gor-0.1.0-windows-x64.pe-imports.txt`): every import is system, UCRT or
  VC++ runtime (VCRUNTIME140, VCRUNTIME140_1, MSVCP140, MSVCP140_ATOMIC_WAIT); none missing; VC++ runtime not shipped (install requirement).
* **Full story on the packaged binaries** (`out/pkg-full-story`, `crates/gor-app/scripts/run_full_story.ps1 -PackageDir`): PASSED; UI vs headless run-manifest
  digests equal for both variants (baseline d5fa19938dc3...cd0c3f, after-storm 8ac226d03227...c4cd); 16 PNGs, last `15-reproduced.png` shows the
  comparison, the evidence bundle (1.34 MiB) imported and "Reproduced"; `10b-run-after-storm-3d.png` shows 2D and 3D in agreement ("3D frame: tick 2400 snapshot matches").
* **Release performance** (`PERFORMANCE.md`, `release/perf-release/`): 3 runs; cached startup to first frame 26.4-27.5 s (<= 30 s, narrow), view switches about 1 ms,
  peak 504 MiB app + 419 MiB worker. **A startup regression**: the older package starts in 1.3 s, the working-tree build in 27 s (not the graphics backend, not 3D, not the release profile). Needs the UI/app lane.
* **Container (rebuilt image)**: `docker run --network none`: `smoke`, `pack verify`, `golden check` PASS; **bundle export / import / rerun inside the container PASS ("Reproduced"), same manifest and
  event digests as on the host**; the UI-written `comparison.gorbundle` imports and reproduces in the container; `state --tick 100` byte-identical host vs container
  (`out/docker-rc1.log`, `scripts/docker.ps1` extended).
* **Offline**: no network crates (gor-app 355, gor-cli 71 crates), packaged smoke with a dead proxy passes.
* **Performance, earlier debug build**: startup to atlas 2.4-2.7 s, 2D/3D switch 4.5-7 ms warm, peak about 520 MB app + 404 MB worker (superseded by the release record above).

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
* **Package lacks the VC++ runtime** (`B4-5a`, `B4-5b` stay `fail`): decided and documented as an install requirement (Redistributable 14.40+ x64; `INSTALL.md` has the check and install commands). The rows need an owner re-wording or an app-local 14.40+ runtime. The packaged 3D is now re-verified (above).
* **Startup regression in the working-tree release build** (27 s vs 1.3 s in the earlier package): see `PERFORMANCE.md`.
* **Package not from the tag**: no git commands were allowed in the verification lane, so the working tree (other lanes' uncommitted `gor-ui`/`gor-area`/`gor-app` edits included) was copied and built; `A4-18` (tagged candidate) stays unverified.
* **`docs/RELEASE_NOTES.md`** was regenerated 2026-11-29 with `scripts/release_notes.ps1` (package hash, host matrix); its test-suite section still reflects whatever `release/test-summary.json` held. `README.md`'s stage table still says stages 2-4 "not started"; it is a root file and
  was not edited by this lane.
* **No `GOR_3D_FAULT=missing-dll`** value exists (the missing-worker case stands in); a truly missing `mujoco.dll` was not run (`X-19`).
* **Atlas relief lacks 22 of 448 GLO-90 tiles** (masked, documented in `KNOWN_LIMITS.md`).
* **Legacy-fixture wording**: the requirement says v1 -> v2 migration; the shipped migration is v0 -> v1 (`B1-1b`, `A4-2c`).

## What is unverified, and why

* Native launch with the network physically off (M, C1); a host without OpenGL (M, C2); a clean-OS install (M, C3); any non-Windows
  native run (M, C4).
* Picking by clicking in the 3D panel of a live window (`B1-D3c`), fps inside the panel (`B1-D3b`), landmark readback and hill/valley
  sides in the live 3D view (`A1-2a-c`), edit consistency in a live 3D window (`A2-2a-e`, `B2-3a`, `B2-3e`).
* Linux `gen-ridge-road --check`, Linux physics tests (`A3-6f`, `A4-3b`), bundle import in the container is done (`A3-6d`, `U-4d` pass; `A4-6a` still needs M).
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
3. Owner: accept the VC++ install requirement (re-word `B4-5a/b`) or ship an app-local 14.40+ runtime.
4. Fix the 26 s startup regression, then re-measure on a package built from the tag; time the walkthrough (`A4-17`).
5. Add assertion tests for document and scan rows (X-25, U-5, record rows) and regenerate `RELEASE_NOTES.md`.
