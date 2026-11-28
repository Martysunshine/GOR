# 03 · Civilian vehicle profiles and repeatable runs

**Build outcome.** A scenario author adds a new inspection vehicle through a form, runs it on the edited corridor, schedules a service outage and replays the vehicle's response. The results show which inspections finished, when a vehicle paused and what information reached the dashboard.

**Prerequisite.** Stage 2 delivers versioned exercise revisions, stable object IDs and road closures. Use fictional civilian air and ground vehicles with authored behaviour. Service events are time intervals in the exercise. The model describes inspection work and telemetry availability. It does not estimate radio propagation, countermeasure performance or the behaviour of military aircraft.

## Smallest profile that supports a new vehicle

Start with an aerial camera inspector and a wheeled maintenance rover. Use a versioned, declarative registry. A new variant with a different speed, battery or supported offline behaviour should require only a new profile. A genuinely new behaviour requires an explicit engine implementation, a schema change when needed and a behavioural test. Show that limitation in the profile editor so authors can tell what the simulation can evaluate.

```json
{
  "schema_version": 1,
  "profile_id": "ridge-camera-v1",
  "display_name": "Ridge camera inspector",
  "motion": "aerial_waypoints",
  "cruise_m_per_s": 8,
  "battery_wh": 120,
  "active_draw_w": 160,
  "idle_draw_w": 40,
  "on_service_outage": "buffer_observations",
  "observation_period_ticks": 5,
  "buffer_limit": 20,
  "provenance": "fictional exercise values"
}
```

The numbers define a test fixture. Validate finite positive speed, usable capacity, draw and observation period. Validate nonnegative bounded integer buffer size and supported motion/behaviour IDs. For a source with unknown characteristics store a draft labelled “unknown.” Keep drafts editable and return field-level validation errors when someone attempts to run them.

## Execution contract

1. **Compile immutable inputs.** Resolve the exercise revision, route or waypoint list, profile content hashes, weather preset, ordered event list, seed, model version and tick duration into a run manifest. Editing a profile later creates a new version. An old run must still resolve its original inputs.
2. **Use one owner of simulation time.** Implement reset, advance-one-tick, pause, resume and finish in the headless engine. The UI subscribes to snapshots. At each tick apply scheduled external changes, update motion and energy, record observations, then emit state. Use object ID and event ID as tie-breakers within each phase. Express external event intervals as start-inclusive and end-exclusive.
3. **Implement the two vehicle behaviours.** Ground movement follows the authored road. At a closed segment the rover stops at its entry and records a blocked reason. The aerial inspector follows fixed inspection waypoints on the exercise. Use Stage 1's height field for the visual scene. Keep route progression tied to simulation time at every render speed. Record task completion by stop ID.
4. **Model service interruptions.** Users can schedule a telemetry service as unavailable over an interval. A buffering inspector records observations locally until its buffer is full, counts overflow, then flushes once in capture order on restoration. A pause-on-outage inspector waits until service returns. Show observation time and delivery time separately. This is a service-failure exercise with authored timing.
5. **Add energy and weather.** Integrate Wh from draw in watts and elapsed simulation hours. Apply the idle draw while waiting. At exhaustion stop motion and log the first exhausted tick. Give the weather preset a documented, fictional effect, such as longer inspection dwell time during rain. Log which assumption caused a delay.
6. **Deliver the authoring loop.** Add Duplicate profile, Validate, Save version, Assign to vehicle and Schedule event. Show unsupported properties directly. Record the event log with tick, kind, entity, reason and sequence number. The replay scrubber reads recorded state so it can show exactly what the user saw.

## Acceptance fixtures

| Given | Expected result |
| --- | --- |
| First observation at tick 0, then every 5 ticks. Service unavailable on [10, 25), buffer size 2. | Captures at 10 and 15 queue, the capture at 20 overflows, the queued entries deliver once at 25 before the new tick-25 observation. |
| Stationary test equipment draws a constant 60 W for 120 simulated seconds with sufficient charge. | Consumption is 2 Wh within the declared numeric tolerance. Energy never becomes negative. |
| Same profile and seed on “Baseline” and “After storm.” The rover's route crosses the closed segment. | The baseline rover proceeds. The edited run stops at the closure and records the segment ID. |
| Duplicate the aerial profile, select pause-on-outage, assign it and run. | The user sees a new version in the registry. Movement pauses during the interval and resumes on restoration. Original runs retain their original profile. |
| Repeat an identical run through UI and CLI at different playback speeds on the same pinned build. | Canonical domain events agree, including order. Screenshots, wall-clock timestamps and camera state are excluded from the comparison. |

**Pass to Stage 4:** runnable paired scenarios, two sample profile behaviours, an author-created variant, an offline run bundle and a golden event trace with expected counts. Report any physics variability separately from deterministic authored events.
