//! `ASSUMPTIONS.md` and `ATTRIBUTION.md`: plain text that travels with the evidence.

use gor_core::INDICATIVE_LABEL;
use gor_core::pack::ExerciseManifest;
use gor_core::world::ExerciseKind;
use gor_profiles::VehicleProfile;
use gor_scenario::Revision;
use gor_sim::RunRecord;
use std::fmt::Write as _;

/// The model assumptions behind the recorded runs.
pub fn assumptions_md(
    runs: &[(&str, &RunRecord)],
    revisions: &[Revision],
    profiles: &[&VehicleProfile],
    model_version: &str,
    tick_ms: u32,
) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Model assumptions\n\n**{INDICATIVE_LABEL}**\n");
    let _ = writeln!(
        s,
        "This bundle records simulated runs. Nothing in it was measured on real equipment, and nothing in it \
         is validated for operational planning. Read every figure as: \"given these authored inputs and this \
         model, this is what the model recorded\".\n"
    );
    let _ = writeln!(s, "## Time\n");
    let _ = writeln!(
        s,
        "* Model version `{model_version}`. Time is a whole number of ticks; one tick lasts {tick_ms} ms. A run of \
         `D` ticks records the states of ticks `0..=D`.\n\
         * Outage intervals `[start, end)` include their start tick and exclude their end tick.\n\
         * Wall-clock time never enters a run. The bundle contains no timestamps.\n\
         * Motion consumes whole steps (cruise speed times tick length) along the path and halts early, \
         discarding the rest of the step, at a dwell point, the entry of a closed road segment, or the end of the \
         path. A ground vehicle that meets a closed segment stays blocked for the rest of the run.\n\
         * Observations are captured every `observation_period_ticks` ticks (the first at tick 0). While the \
         telemetry service is unavailable a vehicle that buffers keeps up to `buffer_limit` observations on \
         board; the newest observation is lost when the buffer is full. Buffered observations are delivered, \
         in capture order, at the tick the service is restored.\n"
    );
    let _ = writeln!(s, "## Authored inputs\n");
    for (role, r) in runs {
        let m = &r.manifest;
        let label = m
            .plan
            .exercise
            .revision_id
            .as_ref()
            .map_or_else(|| "installed baseline".to_string(), |id| {
                revisions
                    .iter()
                    .find(|rev| &rev.revision_id == id)
                    .map_or_else(|| format!("revision {id}"), |rev| format!("revision {} (\"{}\")", rev.revision_id, rev.label))
            });
        let _ = writeln!(s, "### Run `{role}`: {label}\n");
        let _ = writeln!(
            s,
            "* Plan `{}`, seed {} (nothing in the current model is random), duration {} ticks.",
            m.plan.plan_id, m.plan.seed, m.plan.duration_ticks
        );
        let _ = writeln!(
            s,
            "* Weather: `{}`. {}",
            m.plan.weather.key(),
            match m.plan.weather {
                gor_sim::Weather::Clear => "No weather effect.",
                gor_sim::Weather::Rain =>
                    "Fictional assumption: every inspection dwells ceil(3 x base / 2) ticks instead of base.",
            }
        );
        if m.events.is_empty() {
            let _ = writeln!(s, "* Authored outages: none.");
        }
        for e in &m.events {
            let _ = writeln!(
                s,
                "* Authored telemetry outage `{}`: unavailable from tick {} up to, not including, tick {}. This is a \
                 scheduled input, not a prediction.",
                e.id, e.start_tick, e.end_tick
            );
        }
        for v in &m.plan.vehicles {
            let _ = writeln!(s, "* Vehicle `{}`: profile `{}` ({}), task `{}`.", v.vehicle_id, v.profile_id, &v.profile_hash[..12.min(v.profile_hash.len())], v.task.key());
        }
        let _ = writeln!(s);
    }
    let _ = writeln!(s, "## Vehicle profiles\n");
    let _ = writeln!(
        s,
        "All vehicle profiles are fictional exercise values chosen for teaching, not data sheets of real products.\n"
    );
    for p in profiles {
        let _ = writeln!(
            s,
            "* `{}` ({}): {} m/s cruise ({} mm/s), {} mWh battery, {} mW active, {} mW idle, outage behaviour `{}`, \
             observation every {} ticks, buffer limit {}. Provenance: {}.",
            p.profile_id,
            p.display_name,
            p.cruise_mm_per_s / 1000,
            p.cruise_mm_per_s,
            p.battery_mwh,
            p.active_draw_mw,
            p.idle_draw_mw,
            p.on_service_outage.key(),
            p.observation_period_ticks,
            p.buffer_limit,
            p.provenance
        );
    }
    let _ = writeln!(s, "\n## What is not modelled\n");
    let _ = writeln!(
        s,
        "* **No radio propagation.** The telemetry service is simply available or unavailable at each tick, as \
         authored. There is no signal strength, range, terrain shadowing or interference.\n\
         * **No countermeasures, adversaries or hostile action** of any kind. Outages are scheduled inputs.\n\
         * No wind, battery ageing, temperature, payload or terrain-dependent speed. Speed is the profile's \
         constant cruise speed; energy is a constant draw per mode.\n\
         * No traffic, no other vehicles than those listed, no repairs. A closed segment stays closed.\n\
         * Terrain edits change the heights vehicles sit on; they do not change an aerial path (heights are \
         absolute) or a ground path (the authored route).\n"
    );
    let _ = writeln!(s, "## The word \"reproduced\"\n");
    let _ = writeln!(
        s,
        "Opening this bundle checks that its files are intact and consistent. A result is called *reproduced* only \
         when the runs are re-executed from the bundled exercise, revisions and profiles by the same model \
         version and every event, observation and state matches. Under any other model version the evidence can \
         be inspected but is not re-run."
    );
    s
}

/// Where the exercise comes from.
pub fn attribution_md(exercise: &ExerciseManifest) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Attribution and sources\n");
    let _ = writeln!(s, "**{INDICATIVE_LABEL}**\n");
    let _ = writeln!(s, "## Exercise\n");
    let _ = writeln!(s, "* `{}`: {}.", exercise.exercise_id, exercise.title);
    let _ = writeln!(s, "* {}", exercise.description);
    let _ = writeln!(s, "* Frame: {}.", exercise.frame);
    let _ = writeln!(s, "* Generator: {}.\n", exercise.generator);
    match (&exercise.kind, &exercise.geo_source) {
        (ExerciseKind::Authored, None) => {
            let _ = writeln!(
                s,
                "This exercise is **fictional and authored**: its terrain, road, stops and objects were generated \
                 by the program named above. It is not derived from any real place or third-party dataset and \
                 carries no geographic transformation, so no external source needs crediting."
            );
        }
        (_, Some(geo)) => {
            let _ = writeln!(s, "This exercise is derived from real-terrain data. Credit:\n");
            let _ = writeln!(s, "* Attribution: {}", geo.attribution);
            let _ = writeln!(s, "* Elevation source: {}", geo.elevation_source);
            let _ = writeln!(s, "* Buildings source: {}", geo.buildings_source);
            let _ = writeln!(s, "* Retrieved: {}", geo.retrieved);
        }
        (_, None) => {
            let _ = writeln!(s, "This exercise declares real terrain but names no source; treat its provenance as unknown.");
        }
    }
    let _ = writeln!(
        s,
        "\n## Vehicles\n\nAll vehicle profiles in this bundle are fictional exercise values; no manufacturer's data \
         was used."
    );
    s
}
