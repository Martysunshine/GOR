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
* **Attribution and licences** of data and software are in `docs/THIRD_PARTY.md` and `LICENSES/`.

## Platforms and verification

* **The package is verified only on one Windows 11 x64 laptop** (Intel Iris Xe graphics). No other Windows version, GPU or
  OS has been tested. "Fresh install" is approximated by a clean directory, a fresh profile and a stripped PATH - Windows 11 Home
  has no Windows Sandbox - and is **not** a clean machine.
* **Linux exists only as the headless container** (`gor-headless`, no window, no MuJoCo), and only the runs recorded in
  `RELEASE_NOTES.md` count; if that section says the container was not run, it was not.
* **Determinism across platforms is by construction** (integer state, canonical JSON, sorted walks, SplitMix64). Only
  Windows runs have been compared with each other, plus the container if recorded.
* **Checksums detect damage, not forgery.** Only a successful rerun establishes "reproduced"; an imported replay never does.
* **Unsigned binaries.** Windows SmartScreen will warn.

## 3D view

* The 3D view runs in a separate worker process (`gor-view3d`) and needs an **OpenGL compatibility-profile (3.3+) context**.
  When none is available - or the worker faults, times out or is missing - the app shows "3D unavailable" and the
  **2D views keep working**. Where 3D is unverified, 2D is the verified fallback (A4-22).
* **MuJoCo 3.17.0 is pinned**; the Rust wrapper (`mujoco-rs` 7.1.0) trails upstream 4.x. Upgrading is a deliberate change.
* **Whole-field height-field re-upload.** Editing terrain re-uploads the entire height field to the 3D worker; on large
  terrain edits this costs noticeable time. Measured numbers belong in `PERFORMANCE.md` and are `n/a` until measured.

## Resources

* **Memory use of long runs.** Recording keeps every snapshot of a run (every tick, whatever the playback speed), so
  memory and disk grow with run length.
* Performance targets (cached startup <= 30 s, 2D/3D switch <= 1 s) are reported as pass/fail in `perf.json`; a miss is shown,
  not hidden.

## Licence flag

* `mujoco-rs` 7.1.0 is MIT OR Apache-2.0 **with an added clause** reserving rights against text/data mining and AI training.
  Using it as a dependency is unaffected; it is **flagged for the owner's own licence review**.
