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

* **The package is verified only on one Windows 11 x64 laptop** (build 26300, Intel Iris Xe graphics). The packaged **3D self-test failed** when last run (a texture error, since fixed in source and confirmed in a clean temp folder, but the package was **not rebuilt and re-verified**), so 3D inside the packaged build is unverified; the packaged `--no-3d` path passed. The package does **not** ship the Visual C++ runtime: Microsoft Visual C++ Redistributable x64 **14.40 or newer** must be installed first (`mujoco.dll` fails on older runtimes). No other Windows version, GPU or
  OS has been tested. "Fresh install" is approximated by a clean directory, a fresh profile and a stripped PATH - Windows 11 Home
  has no Windows Sandbox - and is **not** a clean machine.
* **Linux exists only as the headless container** (`gor-headless`, no window, no MuJoCo). Run with `--network none`: `smoke`, `pack verify`, `golden check` and `state --tick 100` (byte-identical to the host). Bundle export/import, the generator check `gen-ridge-road --check` and the physics tests have **not** been run on Linux, and the optional `physics-tests` image target was not run. `RELEASE_NOTES.md` is stale and must be regenerated.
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
