# Performance record

Targets (D-19): cached startup <= 30 s; 2D/3D view switch <= 1 s. A miss is shown, explained and listed as an
outstanding failure in `RELEASE_NOTES.md`. Peak memory and jump timings are recorded without a threshold.
Everything is `n/a` until it has been measured on the demo laptop; nothing here is estimated.

## How to measure

```powershell
# packaged build, fresh profile, network irrelevant
$env:GOR_HOME = "$env:TEMP\gor-perf"; Remove-Item -Recurse -Force $env:GOR_HOME -ErrorAction SilentlyContinue
.\gor.exe --perf-script --perf-out perf.json
```

`--perf-script` runs the built-in script (start, atlas, back, Ridge Road, 2D/3D/split switches, jumps to 20 / 41.5 / 79.9 km;
the same steps as `crates\gor-app\scripts\perf.script`) and writes `perf.json` when the window closes. Repeat with `--no-3d`
for the 2D-only fallback. Peak memory: read "Peak working set" for `gor.exe` and `gor-view3d.exe` in Task Manager or
`Get-Process gor | Select PeakWorkingSet64` while the script runs.

## Record

| Field | Value |
| --- | --- |
| Build (version, tag, package SHA-256) | n/a |
| OS | n/a |
| CPU | n/a |
| RAM | n/a |
| GPU / driver | n/a |
| Fixture | n/a (Ridge Road, 80 km, 900 ticks) |
| Date / person | n/a |

| Measurement | Target | Actual | Pass / fail | Fallback shown |
| --- | --- | --- | --- | --- |
| Cached startup (to Ridge Road open) | <= 30 s | n/a | n/a | n/a |
| 2D to 3D switch | <= 1 s | n/a | n/a | n/a |
| 3D to 2D switch | <= 1 s | n/a | n/a | n/a |
| Peak memory, `gor.exe` | none | n/a | - | - |
| Peak memory, `gor-view3d.exe` | none | n/a | - | - |
| Jump to 0 km | none | n/a | - | - |
| Jump to 40 km | none | n/a | - | - |
| Jump to 80 km | none | n/a | - | - |
| Repeated jumps (0/40/80, N times) | none | n/a | - | - |
