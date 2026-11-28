# Three-minute walkthrough

A timed demonstration of the whole product, from brief 04. Start from a fresh profile and the network off:

```powershell
$env:GOR_HOME = "$env:TEMP\gor-demo"; Remove-Item -Recurse -Force $env:GOR_HOME -ErrorAction SilentlyContinue
.\gor.exe
```

> Indicative simulation - fictional profiles and authored outages - not validated for operational planning.

**Honesty column.** "Automated" means a script on the build laptop drove the beat through the real window (clicks injected at the
widgets' positions, screenshots captured) and passed. `first_milestone.script` and `full_story.script` are the two scripts; the
registry lane read their steps and inspected their captures on 2026-11-28. No person has performed the walkthrough, and nobody has
timed it. The button labels below are the ones `full_story.script` clicks in the current build.

| Time | Do this (exact clicks / labels) | What the audience can verify | Automated check |
| --- | --- | --- | --- |
| **0:00-0:30** | Start screen: click **Open the regional atlas**. Look at the relief legend and the source/date line. Click **Back** (**Fit region** is optional and not scripted). Click **Open Ridge Road**. | The map names its source and date (Natural Earth 5.1.2, 2022-05-13; Copernicus DEM GLO-90 relief, 60 arcsecond overview). The exercise names its fictional location and carries the "indicative, not validated" label. | **Yes, except two text checks**: `first_milestone.script` and `full_story.script` click the atlas, Back and Open Ridge Road and wait for "Tick 0 / 900". The capture `out/first-milestone/atlas.png` (inspected) shows "Version 5.1.2, dated 2022-05-13" and the relief label; the fictional-location line is visible in `out/full-story/10-run-after-storm.png`. Neither text is asserted by a script. |
| **0:30-1:15** | Click the tower on the map (the entity list also works), then **Topple**. Click **Close segment**, then click the road at 41.5 km (segment `seg-041`, Valley Yard). **Save as revision...**, give it a name (e.g. "After storm"), **Save**. Toggle **2D** / **3D** / **Split**. | The 2D and 3D views both show the toppled tower. The change list names the closed segment. The revision appears in the revision list. | **Mostly**: `full_story.script` topples `vy-tower`, removes the vacant house, adds debris, closes `seg-041`, raises terrain, saves "After storm" and reopens Baseline and After storm. The save dialog lists the closed segment. It does **not** compare the toppled tower in 2D and 3D in the editor; `expect-3d match` is asserted on the run view. |
| **1:15-2:05** | **Mode: Profiles**, **Edit profile ridge-camera-v1**, **Duplicate profile**; set its outage behaviour (buffer observations / pause until restored) and **Save version**. **Mode: Run setup**: add the vehicle, assign the profile, **Schedule telemetry outage**; **Run**, then **Resume**. | The time scrubber shows when observations were captured, delivered or lost; the outage interval is shaded. | **Yes**: `full_story.script` does all of this in the window (outage ticks 200-420, run to tick 2400); `out/full-story/10-run-after-storm.png` (inspected) shows the shaded outage and the captured/delivered table. UI event digests equal the headless run-manifest digests. |
| **2:05-3:00** | **Mode: Compare**: pick the After storm run and the baseline run (matched inputs are locked). Click a metric to jump to its tick; read the road segment and first blocked tick for the unfinished stop; **Answers**. **Bundle**, **Export bundle**, **Import bundle** (same or a fresh profile), **Rerun**. | A metric difference traces to an event; the bundle's replay opens without re-running; "reproduced" appears only after a rerun. | **Yes**: `full_story.script` compares (cause `seg-041`, tick 838), opens Answers, exports a 1.34 MiB bundle, imports it ("Checksums verified") and reruns ("Reproduced"). Clicking a metric to jump to its tick is covered by UI tests, not by the script. Import was into the same profile, with the network on. |

Total time to perform: the plan asserts <= 180 s for a scripted run (A4-17). **Not measured**; the full-story script is not the timed walkthrough.

## Integrator checklist (fill in after running it)

| Beat | Done by | Date | Build / commit | Result | Notes |
| --- | --- | --- | --- | --- | --- |
| 0:00-0:30 atlas and Ridge Road | [x] script (`first_milestone.script`, `full_story.script`) / [ ] person | 2026-11-28 | working tree, debug build (before the fix lanes) | PASS; source/date and fictional-location text seen in captures only | out/first-milestone, out/full-story |
| 0:30-1:15 topple, close, save, toggle views | [x] script (`full_story.script`) / [ ] person | 2026-11-28 | same | PASS for edit, save, reopen, view switch; 2D/3D agreement of the edited tower not scripted | out/full-story 03-07 |
| 1:15-2:05 duplicate profile, outage, run | [x] script (`full_story.script`) / [ ] person | 2026-11-28 | same | PASS; digests equal headless | out/full-story 08-11 |
| 2:05-3:00 compare, export, reopen | [x] script (`full_story.script`) / [ ] person | 2026-11-28 | same | PASS (import into the same profile, network on) | out/full-story 12-15 |
| Whole demo within 180 s | [ ] | | | not measured | |

Re-run both scripts after the fix lanes land; the results above predate them.

## Running the part that is automated

```powershell
.\gor.exe --ui-script selftest\first_milestone.script --capture-dir captures --no-3d
```

Exit code 0 means every `expect-*`, `wait-*` and `click-label` passed; `captures\` then holds `start.png`, `atlas.png`,
`exercise.png` and `state.json`. Drop `--no-3d` to include the 3D view (or its honest "unavailable" panel).
`scripts\verify_package.ps1` runs this for you from a clean directory.

## If something goes wrong on stage

* 3D shows "unavailable": carry on in 2D (`--no-3d` demonstrates this on purpose).
* The profile looks stale: start again with an empty `GOR_HOME`.
