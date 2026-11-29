# Known limits

What this build does **not** do, or does only approximately. Read it before drawing conclusions from any result.
The release evidence establishes software correctness on the named fixtures; real-world equipment effectiveness is
outside those measurements.

## Scope and labelling

* **Indicative, not validated.** Results are indicative and not validated for operational planning (requirement LEG-003,
  D-23). The label appears on every screen, report and bundle.
* **Fictional profiles and authored outages.** Vehicle profiles (an aerial inspection drone, a ground maintenance rover)
  are fictional. A telemetry outage is a scheduled time interval that someone wrote down.
* **Out of scope by design:** radio propagation, jammer placement, countermeasures, military platforms or threat
  modelling, and barrier-breach simulation. No such concept is in the product text (X-25).
* **Not in this release (future product decisions):** multiplayer, telemetry upload, reinforcement learning, Steam
  distribution.

## Data

* **Relief overview resolution.** The regional atlas shows a **60-arcsecond relief overview** (about 1.85 km in
  latitude), resampled from a 3-arcsecond surface model. It is for orientation, not for terrain analysis.
* **Surface model, not bare earth.** Copernicus DEM includes vegetation and buildings. Heights are canopy/roof heights where
  those exist.
* **Natural Earth, May 2022 (version 5.1.2).** Country outlines are simplified and follow the chosen boundary convention:
  three layers are bundled (`ukr`, `pol`, `defacto`) and the application shows **`ukr`** (Natural Earth's Ukraine point of
  view, Crimea shown as part of Ukraine) by default; see `assets/atlas/ukraine-region/ATTRIBUTION.md`. The data is from
  May 2022 and has not been updated (for example the Kakhovka Reservoir, drained in June 2023, is still drawn). Because of the
  simplification, **Sevastopol and some coastal places fall inside no country polygon.** The `adm0name` attribute is
  unreliable and is **not used**.
* **Ridge Road is fictional**: no real building shapes, no real road network; its terrain is authored.
* **Atlas relief has gaps.** 426 of the 448 expected Copernicus GLO-90 tiles are in the atlas relief (22 are absent, e.g. N43 E029-E038 over the Black Sea and N55-N56 E016-E019 on the Baltic coast); those cells are masked, never zero-filled (`manifest.json` `tiles_missing`).
* **Real-terrain sample (Fastiv power line)** is real data under its own licences (Copernicus GLO-30 via AWS, OpenStreetMap ODbL); it is *not* fictional and is labelled so in the UI. The owner has not yet confirmed those licence readings (see `STATUS.md`).
* **Attribution and licences** of data and software are in `THIRD_PARTY.md` (repository root) and each pack's `ATTRIBUTION.md`; the `LICENSES/` folder exists only inside the packaged zip, not in the source tree.

## Platforms and verification

* **The package is verified only on one Windows 11 x64 laptop** (build 26300, Intel Iris Xe graphics, driver 31.0.101.4255, which also has VC++ runtime 14.50 installed system-wide). The packaged **3D self-test and the packaged 3D first-milestone script passed** on the rebuilt package (3D read-back delta 0 mm, two clean runs; see `STATUS.md`), but that package was built from the working tree of 2026-11-29, not from the tag. **The Visual C++ runtime is an install requirement, not part of the package**: Microsoft Visual C++ Redistributable 2015-2022 x64, **14.40 or newer**, must be installed first (`mujoco.dll` imports VCRUNTIME140_1/MSVCP140 and fails on older runtimes; `INSTALL.md` says how to check and install it). The "all non-system DLLs are inside the package" audit therefore reports the VC++ runtime as outside the package by design. This was **not** verified on a machine without the runtime. No other Windows version, GPU or
  OS has been tested. "Fresh install" is approximated by a clean directory, a fresh profile and a stripped PATH - Windows 11 Home
  has no Windows Sandbox - and is **not** a clean machine.
* **Linux exists only as the headless container** (`gor-headless`, no window, no MuJoCo). Run with `--network none`: `smoke`, `pack verify`, `golden check` and `state --tick 100` (byte-identical to the host), and a bundle round trip (plan, two runs, `bundle export`, `bundle import`, `bundle rerun` = Reproduced, with the same event digests as on Windows; a bundle written by the Windows desktop UI also imports and reproduces in the container). The generator check `gen-ridge-road --check` and the physics tests have **not** been run on Linux, and the optional `physics-tests` image target was not run.
* **Determinism across platforms is by construction** (integer state, canonical JSON, sorted walks, SplitMix64). The
  Windows host and the Linux container agree byte for byte on `state --tick 100`, `golden check` and `smoke`; nothing else has been compared across platforms.
* **Checksums detect damage, not forgery.** Only a successful rerun establishes "reproduced"; an imported replay never does.
* **Unsigned binaries.** Windows SmartScreen will warn.

## 3D view

* The 3D view runs in a separate worker process (`gor-view3d`) and needs an **OpenGL compatibility-profile (3.3+) context**.
  When none is available - or the worker faults, times out or is missing - the app shows "3D unavailable" and the
  **2D views keep working**. Where 3D is unverified, 2D is the verified fallback (A4-22).
* **MuJoCo 3.17.0 is pinned**; the Rust wrapper (`mujoco-rs` 7.1.0) trails upstream 4.x. Upgrading is a deliberate change.
* **Picking by clicking in the live 3D panel is not verified**; the worker's pick is tested at several pixel ratios, and a vehicle selection is shown in 2D and 3D, but no scripted click in the 3D panel of a live window has run.
* **Faults.** Forced `abort`, `timeout`, `bad-gl` and a missing worker program were run in a real window ("3D unavailable", 2D keeps working). A genuinely missing `mujoco.dll` was not run, and there is no `GOR_3D_FAULT=missing-dll` value.
* **Whole-field height-field re-upload.** Editing terrain re-uploads the entire height field to the 3D worker; on large
  terrain edits this costs noticeable time. Measured numbers belong in `PERFORMANCE.md` and are `n/a` until measured.

## Resources

* **Memory use of long runs.** Recording keeps every snapshot of a run (every tick, whatever the playback speed), so
  memory and disk grow with run length.
* **Performance numbers are from a debug build** (start to atlas 2.4-2.7 s, atlas to exercise 1.2-1.9 s, warm 2D/3D switch 4.5-7 ms, jump to a km about 6-10 ms, peak working set about 520 MB app plus 404 MB worker; the Fastiv pack peaks near 596 MB plus 799 MB). **Release-build numbers have not been measured**, and `perf.json` records the 30 s / 1 s targets without evaluating them. Memory is high for a 16 GB laptop with other work open.
* **Known open defects.** An independent validator reported defects D1-D8 (`out/validate/`); fixes were in progress when this was written. See `STATUS.md` for their state.
* **UI-authored After storm differs from the headless reference.** The full-story script's edit (debris placed by a click) gives state hash 4377b1c4... whereas `gor-headless revision create-after-storm` gives 965e1109...; both raise the same 89 samples in two chunks and close seg-041. The full-story run digests were compared with a headless run of the same compiled manifest (they match), but the two revisions are not interchangeable.

## Licence flag

* `mujoco-rs` 7.1.0 is MIT OR Apache-2.0 **with an added clause** reserving rights against text/data mining and AI training.
  Using it as a dependency is unaffected; it is **flagged for the owner's own licence review**.

## Slow first launch of a freshly copied or unpacked build (antivirus)

On the demo laptop a newly copied or unzipped `gor.exe` (or `gor-view3d.exe`) can take 12-27 s to reach `main()`
when started from some folders (for example a fresh temp directory), while the same file started from the build
folder starts in about 0.5 s. The delay happens in the Windows process launch, before any GOR code runs, and it also
affects the older package. Avast was running on the laptop; Defender real-time protection was off. The cause is
therefore not proven to be the antivirus, only consistent with it.

Consequences: the release performance record (`docs/PERFORMANCE.md`) shows a "process start to first frame" of 26-27 s
for the unzipped package and about 0.4-0.6 s from the build folder. The 30 s target is met in both cases, but the
package case only just. If your antivirus scans new executables aggressively, expect a pause on the first launch of
each new copy; adding the install folder to the antivirus exclusions removes it. The app itself does not block on
startup (see the regression test `area_mode::tests::a_slow_map_tool_does_not_delay_startup_or_the_start_screen`).
