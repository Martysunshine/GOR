# Tick semantics

This is the contract for how simulated time advances. The engine (`gor-sim`) implements it, the
UI and the headless runner only observe it, and the golden tests in `crates/gor-sim/tests/` are
derived from it by hand. If the code and this page disagree, the code is wrong.

Model version: `gor-model-1` (`gor_core::MODEL_VERSION`). Any change that can alter a canonical
event trace bumps it.

## 1. Time

* Time is an integer **tick** `T = 0, 1, 2, ...`. One tick lasts `tick_ms` milliseconds
  (default 1000), stored in every run manifest.
* A run of duration `D` ticks produces the states for ticks `0..=D`: `reset` produces tick 0, then
  `advance` is called exactly `D` times. The run is **finished** after tick `D`.
* External event intervals are **start-inclusive, end-exclusive**: an outage `[s, e)` is in effect
  at ticks `s, s+1, ..., e-1`.
* Wall-clock time never enters the engine. Playback speed only changes how many `advance` calls the
  UI makes per frame. Pausing playback is not a domain event and is never recorded.

## 2. Phases

### `reset` → tick 0

1. Emit `run.started`.
2. **Phase 1** for `T = 0`, with the service treated as available before the run.
3. **Initialise vehicles**, in vehicle-ID order: a vehicle with `depart_tick = 0` becomes `moving` and
   emits `vehicle.departed`. Any other vehicle is `waiting`. No motion and no energy are used.
4. **Phase 3** for `T = 0`.
5. **Phase 4**: emit the tick-0 snapshot.

### `advance` → tick `T` (T ≥ 1)

| Phase | What happens | Order inside the phase |
| --- | --- | --- |
| **1. External changes** | Recompute service availability at `T` from the union of outage intervals. Emit `service.unavailable` / `service.restored` only on a net change from `T-1`. | One event at most. `source_event_id` = smallest event ID among intervals starting (or ending) at `T`. |
| **1b. Restoration flush** | Only if phase 1 changed the service from unavailable to available: every vehicle delivers its whole on-board buffer **once, in capture order**, with `delivery_tick = T`. | Vehicle-ID order, then capture order. |
| **2. Motion and energy** | Each vehicle integrates the interval `[T-1, T)`: departure, motion, dwell, blocking, pausing, energy. See §3–§5. | Vehicle-ID order. |
| **3. Observations** | Each vehicle that is due captures an observation, then delivers it, queues it or loses it. See §6. | Vehicle-ID order. |
| **4. Emit state** | The tick-`T` snapshot is recorded. If `T = D`, emit `run.finished` (reason `duration_reached`). | — |

Back-to-back outages `[10, 20)` and `[20, 30)` leave the service unavailable at tick 20, so there is
no restore and no flush at 20.

## 3. Departure and motion

* `depart_tick = k > 0`: in phase 2 of tick `k` the vehicle becomes `moving` and emits
  `vehicle.departed`; the interval `[k-1, k)` is still spent waiting (idle draw, no displacement).
  The first displacement is visible at tick `k+1`. With `depart_tick = 0` the same holds: departed at
  tick 0, first displacement at tick 1.
* `depart_tick = none`: the vehicle never departs (stationary equipment). It stays `waiting`.
* A moving vehicle's step is `cruise_mm_per_s × tick_ms` micrometres, exact.
* Motion consumes the step along the vehicle's path and **halts early**, discarding the rest of
  the step, at the first of:
  1. a point where it must dwell (a waypoint with `dwell_ticks > 0`, or an assigned stop);
  2. the entry of a closed road segment in the direction of travel (ground vehicles);
  3. the end of the path.
  Waypoints without dwell are passed through without stopping.
* **Ground vehicles** follow an authored route from `start_um` to `end_um` (forward when
  `end_um > start_um`). Closures come from the scenario revision and are fixed for the run.
  If the entry of the first closed segment ahead lies within the step, progress is set to exactly
  that entry, the vehicle becomes `blocked`, and `vehicle.blocked` is emitted **once**, at this tick
  (the *first blocked tick*), with `segment_id` and `progress_um`, reason `segment_closed`.
  A blocked vehicle stays blocked for the rest of the run. Position `z` is the terrain height
  under the vehicle.
* **Aerial vehicles** fly their waypoints at the **absolute** heights given. Terrain edits never
  change their path. A closed path repeats for `laps` laps.
* Reaching the end of the path: the vehicle becomes `finished` and emits `vehicle.finished`
  (reason `path_end`).

## 4. Dwell and inspections

* Arriving at a dwell point at tick `T`: emit `vehicle.arrived` (with `stop_id` if any), then
  `inspection.started`; the vehicle becomes `inspecting` with a dwell counter of `d` ticks.
* Weather `rain` (fictional, documented assumption): `d = ceil(3 × base / 2)`. When this adds
  ticks, emit `delay.assumption` at `T` with reason `weather_rain` and `delay_ticks = d − base`.
* Each later phase 2 decrements the counter. When it reaches 0 at tick `T + d`, emit
  `inspection.completed` (with `stop_id` if any) and the vehicle becomes `moving`; it moves again
  from tick `T + d + 1`. With `d = 0`, `inspection.started` and `inspection.completed` are both at
  `T`.
* A stop counts as **completed** only through an `inspection.completed` event carrying its
  `stop_id`. **Assigned** stops are the stop IDs in the vehicle's assignment.

## 5. Outages, pausing and energy

* Behaviour `pause_until_restored`: while the service is unavailable the vehicle is
  `paused_outage` — no displacement, the dwell counter is frozen, no observations. It emits
  `vehicle.paused` (reason `service_outage`) in phase 2 of the first tick it is paused and
  `vehicle.resumed` (reason `service_restored`) in phase 2 of the tick the service is back, and it
  moves during that same interval.
  With an outage `[10, 25)`, positions at ticks 9 … 24 are equal and tick 25 is the first tick with
  a new position: 15 intervals (ticks 10 … 24) are spent paused.
* Behaviour `buffer_observations`: the outage does not affect motion; see §6.
* **Energy** for the interval `[T-1, T)` uses the mode the vehicle is in when phase 2 starts:
  `moving` and `inspecting` draw `active_draw`; `waiting`, `blocked`, `paused_outage` and
  `finished` draw `idle_draw`; `exhausted` draws nothing. Energy used is
  `draw_mw × tick_ms` microjoules, exact.
* **Exhaustion.** If the remaining energy is less than this interval's draw, the vehicle does not
  move, its energy becomes 0 and it is `exhausted`. If it is exactly enough, the interval happens
  normally and the energy becomes 0; it is then `exhausted`. Either way `energy.exhausted` is
  emitted once, at that tick, and from then on the vehicle neither moves nor captures. Energy is
  never negative.

## 6. Observations

* A vehicle is **due** at tick `T` when `T mod observation_period_ticks = 0` (so the first
  observation is at tick 0) and it is not `paused_outage` and not `exhausted`.
* A due vehicle captures one observation: ID `<vehicle>.obs-<nnnn>` (per-vehicle counter from 0,
  four digits), position, the stop being inspected (if any), remaining energy. Emit
  `observation.captured` (reason `periodic`).
* Then, in the same phase:
  * service available → `observation.delivered` with `delivery_tick = T`, reason `immediate`;
  * service unavailable and fewer than `buffer_limit` observations on board → `observation.queued`;
  * service unavailable and the buffer is full → `observation.overflow` (reason `buffer_full`).
    The **newest** observation is the one lost; queued observations are kept.
* Queued observations are delivered only by the phase 1b flush, so an observation queued at tick
  `c` is delivered at the restoration tick `r > c`: it is **delayed** (`delivery_tick > capture_tick`).
* Observations still on board when the run finishes are **undelivered**.

## 7. Worked fixtures (golden tests)

### F1 — buffer, outage `[10, 25)`, buffer limit 2, period 5, duration 25

| Tick | Phase 1 / 1b | Phase 3 |
| --- | --- | --- |
| 0 | — | capture `obs-0000` → delivered at 0 |
| 5 | — | capture `obs-0001` → delivered at 5 |
| 10 | `service.unavailable` | capture `obs-0002` → queued (1/2) |
| 15 | — | capture `obs-0003` → queued (2/2) |
| 20 | — | capture `obs-0004` → **overflow** |
| 25 | `service.restored`; flush: `obs-0002` delivered at 25, then `obs-0003` delivered at 25 | capture `obs-0005` → delivered at 25 |

Totals: captured 6, delivered 5, delayed 2 (`obs-0002`, `obs-0003`), overflow 1 (`obs-0004`),
undelivered 0. The two flushed deliveries precede the tick-25 capture in the event log.

### F2 — energy, stationary equipment, idle draw 60 W, tick 1000 ms, duration 120

Phase 2 runs for ticks 1 … 120: 120 intervals × 60 W × 1 s = 7200 J = **exactly 2 Wh**
(7 200 000 000 µJ). Tolerance: zero. Energy never goes below 0.

### F3 — rover, same profile and seed on "Baseline" and "After storm"

On Baseline the rover passes the Valley Yard segment. On After storm, where that segment is closed,
it stops at the segment's entry, emits one `vehicle.blocked` with that `segment_id` at the first
blocked tick, and never completes the stops beyond it.

### F4 — pause on outage `[10, 25)`

Positions at ticks 9 … 24 are equal; tick 25 is the first to change. `vehicle.paused` at 10,
`vehicle.resumed` at 25. No observations are captured at ticks 10, 15 or 20.

### F5 — UI and CLI

The same compiled run manifest gives the same canonical event digest through the UI (at any playback
speed, with any pauses and single steps) and through `gor-headless`.

## 8. What is canonical

The event log, the per-tick snapshots and the observation list are canonical: integer-only, written
with `gor_core::canon`, digested with SHA-256. Excluded from every digest: wall-clock timestamps, the
build ID, camera and view state, screenshots, playback speed. Nothing read back from MuJoCo enters
canonical state; the 3D view only displays it.

## 9. Clarifications adopted from the engine implementation

These readings fill gaps in §1–§8. The golden tests assert them; changing one bumps `MODEL_VERSION`.

1. **Pause before energy.** Pause and resume are resolved before the interval's energy draw. With an outage `[10, 25)` the intervals ending at ticks 10 … 24 draw idle power and the resume interval (ending at 25) draws active power. A departing vehicle's interval `[k-1, k)` is idle (§3).
2. **Who can pause.** Only `moving` and `inspecting` vehicles. A vehicle that departs during an outage departs normally and pauses at the next tick. At reset there is no phase 2, so a vehicle under an outage that starts at tick 0 is still `moving` at tick 0 (and captures, queued) and pauses at tick 1.
3. **Dwell points.** A stop at chainage 0, or a first waypoint with a dwell or stop, is reached in the first moving interval at distance 0. Arriving exactly at the end of a step counts as reached in that tick. An *assigned* stop always halts the vehicle even with dwell 0 (`inspection.started` and `inspection.completed` at the same tick). A waypoint with dwell 0 and no stop is a pass-through. Aerial dwell uses the waypoint's own `dwell_ticks`; its `stop_id` only names what is completed.
4. **Tie order at one point.** A dwell point wins over a closure entry, which wins over the end of the path. A closure whose entry is exactly the end of the path does not block. A stop at the end of the path is inspected first; `vehicle.finished` follows in the first moving interval after completion.
5. **Exhaustion.** Exactly enough energy: motion events first, then `energy.exhausted`, and the vehicle ends `exhausted` even if it also finished that tick. Not enough: the interval is skipped (a pause event for that tick still precedes the exhaustion event). Exhausted vehicles still receive the restoration flush.
6. **Observations** are due for `waiting`, `blocked` and `finished` vehicles too; only `paused_outage` and `exhausted` skip them.
7. **Reasons not fixed above.** `vehicle.departed`: `scheduled`. `inspection.started` / `.completed`: `none`. `vehicle.arrived`: `waypoint_reached`. `observation.queued`: `service_outage`. `service.unavailable` / `.restored`: `scheduled`, with `source_event_id` the smallest event ID among intervals starting (or ending) at that tick. `delay.assumption` carries the stop if any and follows `inspection.started`.
8. **Progress** (`VehicleState.progress_um`, `Event.progress_um`) is **distance travelled** from the path start, not chainage: a backward road run counts up from 0 and laps accumulate.
9. **`outage_ticks`** is the length of the union of `[start, end)` intervals clipped to `[0, final_tick)`. A truncated run clips at its last tick.
10. **Positions without terrain.** Ground `z` is `Terrain::height_mm_at`; if a point has no loaded terrain the vehicle keeps its previous `z`. Stationary vehicles sit at the origin.
11. **Validation vs reproduction.** `RunRecord::from_files` checks internal consistency only; a forger who edits an event *and* recomputes the summary passes it. Only `RunRecord::reproduce` (an actual re-run) may be called "reproduced".
