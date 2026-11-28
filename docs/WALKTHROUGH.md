# Three-minute walkthrough

A timed demonstration of the whole product, from brief 04. Start from a fresh profile and the network off:

```powershell
$env:GOR_HOME = "$env:TEMP\gor-demo"; Remove-Item -Recurse -Force $env:GOR_HOME -ErrorAction SilentlyContinue
.\gor.exe
```

> Indicative simulation - fictional profiles and authored outages - not validated for operational planning.

**Honesty column.** "Automated" means a script on the build laptop drove the beat through the app's own paths and passed.
Everything else is **not yet verified**; the integrator ticks the boxes below after a person (or a new script) has done it.
Button labels are those in the shipped UI; a label shown as *(confirm)* was not checked against the final build.

| Time | Do this (exact clicks / labels) | What the audience can verify | Automated check |
| --- | --- | --- | --- |
| **0:00-0:30** | Start screen: click **Open the regional atlas**. Look at the relief legend and the source/date line. Click **Fit region**, then **Back**. Click **Open Ridge Road**. | The map names its source and date (Natural Earth 5.1.2, 2022-05-13; Copernicus DEM GLO-90 relief, 60 arcsecond overview). The exercise names its fictional location and carries the "indicative, not validated" label. | **Partly**: `selftest\first_milestone.script` clicks the atlas, Back and Open Ridge Road and waits for "Tick 0 / 900". Source/date and fictional-location text are **not yet asserted**. |
| **0:30-1:15** | Select the tower (click it on the map, or the entity list), **Topple**. Select the segment named *Valley Yard* and click **Close segment**. **Save as revision...**, give it a name. Toggle **2D** / **3D** / split. | The 2D and 3D views both show the toppled tower. The change list names the closed segment. The revision appears in the revision list. | **No** (the editing and revision beats are not in any script yet). `--ui-script` can switch views (`set-view`) and check that 2D and 3D agree to 1 mm (`expect-3d match`). |
| **1:15-2:05** | **Duplicate profile** on an inspection vehicle profile; set its outage behaviour (buffer observations / pause until restored); add **Schedule telemetry outage**; start the run (**Resume**). | The time scrubber shows when observations were captured, delivered or lost; the outage interval is shaded. | **No**. `gor-headless profile duplicate ... --outage ...` and `run` do the same through the CLI (headless parity only). |
| **2:05-3:00** | Open **Compare runs**: baseline vs the revised run (matched inputs are locked). Click a metric to jump to its tick; read the road segment and first blocked tick for the unfinished stop. **Export bundle**, then **Import bundle** into the same or a fresh profile and inspect the replay. | A metric difference traces to an event; the bundle's replay opens without re-running; "reproduced" appears only after a rerun. | **No** in the UI. `gor-headless compare`, `bundle` and `golden check` cover the same data headlessly. |

Total time to perform: the plan asserts <= 180 s for a scripted run (A4-17). **Not yet measured.**

## Integrator checklist (fill in after running it)

| Beat | Done by | Date | Build / commit | Result | Notes |
| --- | --- | --- | --- | --- | --- |
| 0:00-0:30 atlas and Ridge Road | [ ] script / [ ] person | | | | |
| 0:30-1:15 topple, close, save, toggle views | [ ] script / [ ] person | | | | |
| 1:15-2:05 duplicate profile, outage, run | [ ] script / [ ] person | | | | |
| 2:05-3:00 compare, export, reopen | [ ] script / [ ] person | | | | |
| Whole demo within 180 s | [ ] | | | | |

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
