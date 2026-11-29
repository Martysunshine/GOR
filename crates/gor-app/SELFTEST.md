# gor self-test scripts

`gor` can drive itself from a small script and write real captures of the window, so the
first milestone can be checked without a person at the keyboard.

```text
gor.exe --ui-script crates\gor-app\scripts\first_milestone.script --capture-dir out\first-milestone
```

| Flag | Meaning |
| --- | --- |
| `--ui-script <file>` | run the script; the exit code is 0 only if every `expect-*`, `wait-*` and `click-label` passed |
| `--capture-dir <dir>` | where `capture` and `dump-state` write (default: `captures` in the profile folder) |
| `--auto-exit-secs <n>` | close after `n` seconds; a script that has not finished then counts as failed (exit code 3) |
| `--no-3d` | 2D only: the 3D worker is never started |
| `--profile-dir <dir>` | per-user files (tests and the runner pass a temporary folder) |
| `--worker <file>` | the 3D worker program (default: beside `gor.exe`, or a sibling `target*/<profile>` folder, or `GOR_VIEW3D_EXE`) |
| `--probe-3d` | run the worker's `--self-test`, print `3D probe: OK` or `3D probe: FAULT: ...`, exit |
| `--perf-script` / `--perf-out <file>` | run the built-in performance script / write `perf.json` when the window closes |

Exit codes: `0` passed, `1` a script command failed, `2` the script could not be read or parsed
(each bad line is printed as `file:line: reason`), `3` `--auto-exit-secs` ended an unfinished
script, `4` the window could not be shown.

## How a script drives the app

The runner works through the app's own paths, one step per frame:

* `click-label` finds the widget in egui's accessibility tree and injects a real pointer move,
  press and release at its centre. The real screen emits the real `UiAction`.
* `select` and `set-view` apply the same `UiAction` a click or a view button would.
* `capture` asks the window for a screenshot of what is on screen (`ViewportCommand::Screenshot`)
  and writes it as a PNG.
* `expect-*` and `wait-*` read the app's state or the labels the screens drew.

After every command the runner lets three frames pass so the screens settle. `expect-*` retries
for up to 3 s before it fails; a failure prints `script:LINE: reason` and the script goes on, so
one run lists every problem.

## Commands

One command per line. `#` starts a comment. Text with spaces is in double quotes (`\"` and `\\`
are escapes). File names are plain names (no folders); they are written inside `--capture-dir`.

| Command | Meaning |
| --- | --- |
| `wait <seconds>` | pause the script |
| `click-label "<text>"` | click the widget named exactly `<text>`; fails if none appears within 5 s or it is disabled |
| `select <key>` / `select none` | select `vehicle:ID`, `landmark:ID`, `entity:ID`, `stop:ID` or `segment:ID` (shared by both views) |
| `set-view 2d\|3d\|split` | the view buttons |
| `capture <name>.png` | screenshot of the window |
| `expect-tick <n>` | the run is at tick `n` |
| `expect-text "<text>"` | some widget on screen has a name or text containing `<text>` |
| `expect-no-text "<text>"` | none has |
| `wait-text "<text>" [seconds]` | wait for text to appear (default 10 s); fails on timeout |
| `wait-tick <n> [seconds]` | wait until the run has reached tick `n` (default 30 s) |
| `wait-3d [seconds]` | wait until the 3D view has settled: a picture of the current tick is showing, or it says "unavailable" (default 30 s) |
| `expect-3d ready\|unavailable\|match` | `match`: the picture is of the current snapshot and every vehicle's MuJoCo read-back is within 1 mm of it |
| `dump-state <name>.json` | write the state dump below |
| `jump-km <km>` | centre the 2D map on that chainage (what "Jump to km" does); timed in `perf.json` |
| `zoom <m_per_pt>` | set the 2D zoom in metres per point, keeping the centre |
| `orbit <distance_m> <elevation_deg> <azimuth_deg>` | set the 3D camera's distance and angles, keeping what it looks at (what dragging and scrolling the 3D view do) |
| `click-label-contains "<text>"` | click the widget whose name or text contains `<text>` (long list entries, such as a saved run) |
| `type-label "<field>" "<text>"` | click the text field named `<field>`, select its content and type `<text>`; checks the field now holds it and retries up to 3 times |
| `click-map <x_m> <y_m>` | centre the 2D map on the point (zoom in to at most 1 m per point) and click it with the pointer |
| `click-map-entity <id> [dx dy]`, `click-map-landmark <id> [dx dy]`, `click-map-km <km> [dx dy]` | the same, on an object, a landmark or a distance along the road (offset in metres) |
| `expect-json <path> <value>` / `expect-json-has <path> <text>` | a value of the `dump-state` JSON (dotted path, array index as a number) equals / contains the text; retried for 3 s |
| `wait-json <path> <value> [seconds]` | wait for a `dump-state` value (default 30 s) |
| `exit` | close the window (a script without `exit` closes at its end) |

Every `click-label`/`type-label` first sends AccessKit `ScrollIntoView` for the widget (so a field inside a
scroll area is reachable) and then clicks with a real pointer. Text fields are found by their role
(`TextInput`), buttons before labels. **Combo boxes have no accessible name** (a defect of `gor-ui`: the name set
on the response is lost), so a script clicks the text a combo shows (`buffer_observations`,
`(assign a profile version)`, `Pick a saved run`) and then the entry it wants.

## `dump-state`

```json
{
  "screen": "exercise", "tick": 1, "paused": true, "ticks_per_frame": 1, "view_mode": "Split",
  "selection": "vehicle:drone-1",
  "snapshot_digest": "<sha-256 of the canonical snapshot>",
  "vehicles": [ { "id": "drone-1", "x_mm": 29647192, "y_mm": 17976818, "z_mm": 224000 } ],
  "view2d": {
    "inspector_text": ["x 29647.192 m", "y 17976.818 m", "z 224.000 m"],
    "inspector_mm": { "x_mm": 29647192, "y_mm": 17976818, "z_mm": 224000 }
  },
  "view3d": {
    "status": "ready", "reason": null, "remedy": null, "detail": null,
    "readback": [ { "id": "drone-1", "x_mm": 29647192, "y_mm": 17976818, "z_mm": 224000 } ],
    "frame_tick": 1, "frame_digest": "<the worker's digest of the snapshot it drew>",
    "matches_snapshot": true, "max_delta_mm": 0, "note": ""
  }
}
```

* `vehicles` is the one canonical snapshot: it is what `gor-headless state --tick N --format json`
  prints (`vehicles[].pos`), so equality is exact integer millimetres.
* `view2d` is what the inspector drew, read back from the accessibility tree and parsed exactly.
* `view3d.readback` is where **MuJoCo** put the body in the worker, rounded to the nearest
  millimetre; `matches_snapshot` needs the same snapshot digest and a difference of at most 1 mm
  on every axis. When the worker is unavailable `status` is `unavailable` and `reason`/`detail`
  say why; nothing is faked.

## The first milestone

`scripts\first_milestone.script` is the path launch, start screen, regional atlas, back, "Open
Ridge Road", select the drone, Pause, "Step +1 tick", with captures `start.png`, `atlas.png`,
`exercise.png` and `state.json`. `scripts\run_first_milestone.ps1` builds if needed, runs
`gor-headless state --tick 1 --format json`, runs the app with this script and diffs the
positions: exact for 2D, within 1 mm for 3D. If the 3D view was unavailable it says so and
reports 3D as **not verified** (add `-Require3d` to make that a failure).

## Faults

The worker honours `GOR_3D_FAULT` (`abort`, `timeout`, `bad-gl`, `abort-late`, `timeout-late`).
For any of them the app shows "3D view unavailable" with the 2D view still working, and
`dump-state` reports `"status": "unavailable"`:

```text
set GOR_3D_FAULT=abort
gor.exe --ui-script crates\gor-app\scripts\fault_3d.script --capture-dir out\fault-abort
```

`GOR_3D_TIMEOUT_SECS=<n>` shortens the worker watchdog (default 3 s) for the `timeout` fault.
A missing worker program is the same: `--worker Z:\nowhere\gor-view3d.exe`.

## The whole product story

`scriptsull_story.script` drives the product through the real UI on a fresh profile folder, with `expect-*`
checks and a capture at each step: atlas, Ridge Road, Edit mode (topple the tower, remove the vacant house, add
debris, close seg-041, raise a terrain patch at the gate), save "After storm", reopen the baseline and After storm,
Profiles (duplicate `ridge-camera-v1` as `ridge-camera-pause`, speed 6, battery 90, pause until restored, Save
version), Run setup (drone with the authored loop, outage [200, 420), rover 36 to 47 km with three stops), Run on
After storm and on the Baseline to the end, Save run, Compare (expects `seg-041`, tick `838` and the three
answers), Export bundle, Import, Rerun (expects `Reproduced`).

`scripts
un_full_story.ps1 [-NoBuild] [-Worker <gor-view3d.exe>]` builds if needed, runs the script with a fresh
temporary profile folder, collects `out/full-story/*.png`, the `dump-state` JSON files, `gor.log` and the exit
code, and then runs `gor-headless --profile-dir <that folder> run-manifest <the manifest the UI wrote> --no-store`
for the Baseline and After storm runs and compares the event digest with the UI's (both are printed).

`dump-state` now also carries `mode`, `notice`, `store`, and the sections `edit` (revision, `dirty`, `state_hash`,
history, change summary, fallen objects, closed segments, revisions, recovery and branch offers), `profiles`,
`setup`, `run` (live/finished, tick, cursor, event digest, manifest path, per-vehicle summary, first blocked tick)
and `compare` (causes, answers, export / import / rerun results).
