# 04 · Run comparison, product testing and release

**Build outcome.** A second person can install GOR on a laptop, edit a scenario, add a fictional inspection vehicle, compare two runs and reopen the exact evidence behind the comparison while offline.

**Prerequisite.** Stages 1–3 deliver a regional reference atlas, a fictional 80 km corridor, persistent edits, a profile registry and a headless runner. This stage validates the infrastructure-resilience sandbox and its stated assumptions.

## Deliver the comparison workflow

1. **Implement paired runs.** Pick two scenario revisions and one common profile version, schedule, seed and run duration. Lock common inputs by default. Display every changed input, including map and model versions. Allow unmatched runs to be viewed side by side with a clear list of differences. Use the same metrics implementation for the UI and export.
2. **Define metrics before drawing charts.** Summarize completed inspections as completed/assigned unique stop IDs, battery use as starting minus ending Wh per vehicle, unavailable-service time as the union of clipped outage intervals, and delayed observations as delivered observations with delivery tick greater than capture tick. Show undelivered and overflow counts separately. Use zero counts and an explicit “no assigned inspections” value when the denominator is zero.
3. **Make results inspectable.** Clicking a metric filters the event list and moves the replay cursor to the relevant tick. Show the scenario revision and profile version beside the timeline. When comparing baseline and storm runs, show the road segment and first blocked tick that account for an unfinished stop. Only claim a cause when a matching reason event exists.
4. **Export and import a portable run bundle.** Include the versioned scenario and profile snapshots, required exercise assets or their bundled content-addressed copies, manifest, event log, metrics CSV, assumptions, source attribution and checksums. Include a format version, units, step duration and engine build ID. Import into a fresh offline profile, validate hashes and schema compatibility, and display replay from the recorded state. Reserve “reproduced” for a successful rerun under compatible conditions.
5. **Package the release.** Provide a native launch path for every OS actually tested and a headless container path. Separate initial install requirements from offline use. The sample exercise opens from the start screen. Publish install instructions, a three-minute walkthrough and a known-limits sheet with the build. Build and test scripts must return nonzero on failure.

## Verification matrix

| Layer | Fixture or action | Release evidence |
| --- | --- | --- |
| Unit | Coordinate conversion, route chainage, height boundaries, Wh arithmetic, event order, observation counters | Known expected values pass, including empty or exhausted inputs. |
| Persistence | Undo/redo, interrupted save, legacy fixture migration and an unknown future schema | Known fixtures reopen or migrate with operator-visible results. Unknown formats produce actionable errors and retain their original bytes. |
| Integration | Same-build UI and CLI runs with the same immutable inputs, a service restoration and a blocked road | Canonical domain-event digests match. Numeric physics differences, if present between supported builds, use explicit tested tolerances. |
| Paired experiment | Compare identical revisions first, then compare “Baseline” with “After storm.” | All deltas are zero in the control pair. For the changed pair the unfinished rover inspection traces to the closure event. |
| End to end | A tester opens the atlas, enters Ridge Road, edits a tower and a road, creates a new profile, runs, compares, exports and reopens. | All steps succeed through the product UI on a fresh local user profile. Collect failures with exact reproduction steps. |
| Offline and recovery | Disable network, import into a fresh installation, replay, then corrupt a copy of one asset. | The original bundle replays offline. The damaged copy identifies the failed asset without loading a partial run. |
| Performance | On the declared demo laptop, measure cached startup, 2D/3D view switch, peak memory and repeated jumps to 0/40/80 km. | Record build, OS, CPU, RAM, fixture and actual timings. Target cached startup ≤30 s and view switch ≤1 s from the existing requirements. Show pass/fail and any fallback. |

## Three-minute product demonstration

| Time | User action | What the audience can verify |
| --- | --- | --- |
| 0:00–0:30 | Open the regional atlas, inspect the relief source, enter Ridge Road. | The map identifies its source and date. The exercise identifies its fictional location. |
| 0:30–1:15 | Topple the tower, close the Valley Yard segment, save a revision and toggle views. | Both views agree on the edited object. The change list names the segment. |
| 1:15–2:05 | Duplicate an inspection vehicle profile, choose its outage behaviour and run the scheduled event. | The time scrubber shows when observations were captured, delivered or lost. |
| 2:05–3:00 | Compare the revised run to a matched baseline and reopen an exported bundle. | A reviewer can trace a metric difference to an event and independently inspect the saved run. |

## Release decision and agent handoff

Run the complete matrix against a tagged candidate. Record actual commands, results, supported hosts, outstanding failures and package hashes in the repository's release notes. Treat data loss, an unopenable bundled exercise, contradictory metrics, missing offline assets or an incorrect saved replay as release blockers. Distinguish tests run on physical laptops from CI-only checks. Keep an available 2D fallback visible beside any unverified 3D platform.

The exercised scope ends at reproducible civilian inspection and outage experiments. Steam distribution, multiplayer, telemetry uploads and reinforcement learning are future product decisions. The release evidence establishes software correctness on the named fixtures. Real-world equipment effectiveness is outside those measurements.
