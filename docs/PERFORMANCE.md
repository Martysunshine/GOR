# Performance record

Targets (D-19): cached startup <= 30 s; 2D/3D view switch <= 1 s. A miss is shown, explained and listed as an
outstanding failure in `RELEASE_NOTES.md`. Peak memory and jump timings are recorded without a threshold.
Everything below was measured on the demo laptop by `gor.exe --perf-script`; raw files are in `release/perf-release/`.

## How it was measured

```powershell
# unzip the package into a fresh folder, fresh profile (--profile-dir), then, three times:
.\gor.exe --perf-script --capture-dir <dir> --perf-out <dir>\perf.json --profile-dir <fresh>
.\gor.exe --no-3d --perf-script ...      # 2D-only fallback, once
```

`--perf-script` runs the built-in script (`crates/gor-app/scripts/perf.script`): start screen, map/atlas, back, Ridge Road,
2D/3D/split switches, jumps to **20 / 41.5 / 79.9 km** (the built-in script's three points; not literally 0 / 40 / 80 km).
`perf.json` is written when the window closes. Peak working sets are the values the app reads for itself and for the worker
(`peak_working_set_bytes`); a 200 ms poller of `PeakWorkingSet64` agreed to within 5 % (504 / 419 MiB, it misses the very peak).
"Cached" means a fresh profile on an unpacked package that has already been started once on the machine (assets on disk and
in the OS file cache); there is no network use.

## Record

| Field | Value |
| --- | --- |
| Build | **release** (`cargo build --release --locked`, profile `release` with line-tables-only debuginfo), version 0.1.0 |
| Source | **the working tree on 2026-11-29, not the tag `v0.1.0-rc1`** (see "Which source" below) |
| Package | `gor-0.1.0-windows-x64.zip`, 20,128,877 bytes, SHA-256 `062675de053f38080bdf4d96b26e00b023cb35514406a4b935986d5dbc947d4d` |
| OS | Windows 11 Home 10.0.26300 (x64) |
| CPU | 12th Gen Intel Core i7-1260P (12 cores / 16 threads), other agents were compiling Rust at the same time (CPU load about 25 % at start) |
| RAM | 15.6 GB (shared with those agents) |
| GPU / driver | Intel Iris Xe Graphics, driver 31.0.101.4255; 2D renderer wgpu Vulkan; 3D worker OpenGL |
| Machine | ASUS Zenbook UX3402ZA |
| Fixture | Ridge Road, 80 km, 900 ticks |
| Date / person | 2026-11-29, automated by the release-verification lane |

## Results (3 runs, packaged `gor.exe`, release)

| Measurement | Target | Run 1 | Run 2 | Run 3 | Pass / fail |
| --- | --- | --- | --- | --- | --- |
| Cached startup: process start to first frame | <= 30 s | 26.41 s | 26.53 s | 27.45 s | **pass, narrowly (see the regression note)** |
| Then main start to map/atlas screen | (part of the above) | 144 ms | 158 ms | 168 ms | - |
| Then atlas -> Ridge Road open | (part of the above) | 107 ms | 116 ms | 135 ms | - |
| Cached startup to Ridge Road open (sum) | <= 30 s | about 26.7 s | about 26.8 s | about 27.8 s | **pass, narrowly** |
| 2D -> 3D, first (worker already started, picture of the tick showing) | <= 1 s | 1.1 ms | 0.8 ms | 0.8 ms | pass |
| 2D -> 3D, warm | <= 1 s | 1.4 ms | 1.0 ms | 1.0 ms | pass |
| 3D -> 2D | <= 1 s | 0.8 ms | 1.0 ms | 0.9 ms | pass |
| 3D worker first picture (cold worker) | none | 27.3 s | 26.9 s | 26.7 s (on the same clock as startup: about 0.9 s after the first frame) | - |
| Jump to 20 km | none | 0.9 ms | 0.9 ms | 0.9 ms | - |
| Jump to 41.5 km | none | 1.3 ms | 1.0 ms | 0.9 ms | - |
| Jump to 79.9 km | none | 0.9 ms | 0.9 ms | 1.1 ms | - |
| Peak working set, `gor.exe` | none | 504 MiB (528.4 MB) | 504 MiB | 504 MiB | - |
| Peak working set, `gor-view3d.exe` | none | 419 MiB (439.3 MB) | 419 MiB | 419 MiB | - |

2D-only fallback (`--no-3d`), one run: first frame 28.35 s (the script then reports the expected "3D view did not settle"; every
2D step is fast). Fallback shown when 3D is unavailable: the 2D view with the "3D view unavailable" panel (A4-7d).

## Regression found by this measurement (needs the UI/app lane)

The 26-28 s is **not** the release profile and **not** the 3D worker. On the same laptop and the same day:

| Binary | `--no-3d --perf-script`: process start to first frame |
| --- | --- |
| Package built 2026-11-28 20:28 (release, before the 3D `terrain_tex` fix and before the map work) | **1.31 s** |
| Debug build `target-app` (2026-11-28 21:06) | 1.27 s |
| Release build of the 2026-11-29 working tree (this package) | **27.7 s** (also 28.4 s with `WGPU_BACKEND=dx12`, 27.2 s with `gl`: not the graphics backend) |
| `gor.exe --help` of that same build | 1.4 s (so not the loader or antivirus; Defender real-time protection is off) |

While the app sits in those seconds it uses about 0.2 of one core and about 470-490 MiB, i.e. it is waiting or doing slow I/O,
not computing. Something between process start and the first painted frame of the working-tree build (uncommitted
`gor-ui` map screen / `gor-area` work, with `with_fields_dir` in `AppCore::new`) takes about 26 s. Cause not found; it needs a
profile of `AppCore::new` and the first `update`. Until it is fixed, a release built from this tree meets the 30 s target by only
2.5 s on a loaded laptop, and a fresh clone of the tag (which does not contain that work) should be re-measured; the older
package's 1.3 s shows what the tag is expected to do, but **the tagged source itself was not measured** (see below).

## Which source was measured

`git worktree` and other git commands were not allowed in this lane, so the exact tagged tree (`v0.1.0-rc1` = `0add96f`) could not
be extracted. The tree was copied with `robocopy` (excluding `target*`, `dist`, `out`, `third_party`) into the scratchpad while
other lanes had **uncommitted edits** in `gor-ui` (new `map_ui`, the "Open Ukraine map" start-screen label), `gor-area`,
`gor-app` and `Cargo.toml`/`Cargo.lock`. The package is therefore **the working tree of 2026-11-29**, not the tag. In the copy only
`crates/gor-app/scripts/*.script` were changed (the label "Open the regional atlas" became "Open Ukraine map" in the working-tree UI;
the scripts still used the old one and failed at line 14). The 3D fix, the packaging and every script run below are real; the
claim "tag rc1 verified" is **not** made.

## Debug vs release, warm vs cold

* Earlier debug numbers (`out/perf3/perf.json`): start to atlas 2.4-2.7 s, 2D/3D switch 4.5-7 ms warm, first 3D picture 2.5 s
  after worker start. They described an older tree and a debug build and are superseded by the table above for the release question.
* "Cold" here is a fresh unpacked folder and a fresh profile; the Windows file cache was warm from the preceding runs. A
  first-ever start after a reboot was not measured.
* The 2D <-> 3D "switch" times are the time to show an existing picture (the split view starts the worker when the exercise opens);
  the cold first picture is the row "3D worker first picture".

## Raw files

`release/perf-release/perf-run{1,2,3}.json`, `peak-run{1,2,3}.txt`, `perf-no3d.json`, and the five `verify-attempt*.log`
files of the package verification.
