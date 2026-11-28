//! Behaviour tests: departure, dwell, weather, motion halts, outages,
//! exhaustion, closures. Every expected value is derived by hand from
//! `docs/TICK_SEMANTICS.md`; the derivation is in the comment above it.

mod common;

use common::*;
use gor_core::geom::PosMm;
use gor_core::ids::ProfileId;
use gor_core::snapshot::{MotionKind, VehicleMode};
use gor_core::world::Waypoint;
use gor_profiles::{OutageBehaviour, ProfileRegistry};
use gor_sim::{Engine, ObservationFate, SimError, Task, Weather};
use std::sync::Arc;

fn wp(x: i64, y: i64, z: i64, dwell: u32, stop: Option<&str>) -> Waypoint {
    Waypoint { pos: PosMm::from_m(x, y, z), stop_id: stop.map(sid), dwell_ticks: dwell }
}

fn non_observation(e: &Engine) -> Vec<String> {
    e.events().events().iter().filter(|ev| !ev.kind.key().starts_with("observation.")).map(render).collect()
}

fn run_with(w: &Arc<gor_core::world::World>, p: &gor_profiles::VehicleProfile, depart: Option<u64>, task: Task, duration: u64, weather: Weather, tick_ms: u32) -> Engine {
    let mut registry = ProfileRegistry::new();
    let v = assign(&mut registry, p, "veh", depart, task);
    let mut pl = plan(w, duration, vec![v], vec![]);
    pl.weather = weather;
    pl.tick_ms = tick_ms;
    let mut e = engine(w, &registry, &pl);
    e.run_to_end();
    e
}

// ---------------------------------------------------------------------------
// Departure
// ---------------------------------------------------------------------------

#[test]
fn departure_at_tick_zero_moves_first_at_tick_one() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(0), air_task("line", 1), 5, vec![]);
    // departed during reset; the vehicle is already moving at tick 0, but has not moved.
    assert_eq!(lines_of_kind(&e, "vehicle."), ["0 vehicle.departed veh scheduled"]);
    assert_eq!(vehicle_at(&e, 0, "veh").mode, VehicleMode::Moving);
    assert_eq!(vehicle_at(&e, 0, "veh").pos, PosMm::from_m(100, 100, 50));
    // 8 m/s, 1 s ticks: 8 m per tick.
    assert_eq!(vehicle_at(&e, 1, "veh").pos, PosMm::from_m(108, 100, 50));
    assert_eq!(vehicle_at(&e, 5, "veh").pos, PosMm::from_m(140, 100, 50));
    assert_eq!(vehicle_at(&e, 1, "veh").progress_um, 8 * M);
}

#[test]
fn departure_after_tick_zero_waits_then_first_displacement_is_one_tick_later() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(4), air_task("line", 1), 8, vec![]);
    assert_eq!(lines_of_kind(&e, "vehicle."), ["4 vehicle.departed veh scheduled"]);
    for t in 0..4 {
        assert_eq!(vehicle_at(&e, t, "veh").mode, VehicleMode::Waiting, "tick {t}");
    }
    for t in 0..=4 {
        assert_eq!(vehicle_at(&e, t, "veh").pos, PosMm::from_m(100, 100, 50), "no displacement up to tick 4 ({t})");
    }
    assert_eq!(vehicle_at(&e, 4, "veh").mode, VehicleMode::Moving);
    assert_eq!(vehicle_at(&e, 5, "veh").pos, PosMm::from_m(108, 100, 50), "first displacement is visible at depart + 1");
    // The interval [k-1, k) is spent waiting: intervals ending at 1..=4 draw 40 W
    // (40 J), the interval ending at 5 draws 160 W.
    let cap = 432_000_000_000i64;
    assert_eq!(vehicle_at(&e, 4, "veh").energy_uj, cap - 4 * 40_000_000);
    assert_eq!(vehicle_at(&e, 5, "veh").energy_uj, cap - 4 * 40_000_000 - 160_000_000);
}

#[test]
fn a_vehicle_with_no_departure_tick_never_departs() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), None, air_task("line", 1), 10, vec![]);
    assert!(lines_of_kind(&e, "vehicle.").is_empty());
    for st in e.recording() {
        assert_eq!((st.vehicles[0].mode, st.vehicles[0].pos), (VehicleMode::Waiting, PosMm::from_m(100, 100, 50)));
    }
    // Waiting draws the idle 40 W: 10 intervals.
    assert_eq!(vehicle_at(&e, 10, "veh").energy_uj, 432_000_000_000 - 10 * 40_000_000);
}

#[test]
fn departing_on_the_last_tick_is_allowed_and_moves_nowhere() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(6), air_task("line", 1), 6, vec![]);
    assert_eq!(lines_of_kind(&e, "vehicle."), ["6 vehicle.departed veh scheduled"]);
    assert_eq!(vehicle_at(&e, 6, "veh").pos, PosMm::from_m(100, 100, 50));
}

#[test]
fn snapshots_carry_the_plan_and_world_identity() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(0), air_task("line", 1), 3, vec![]);
    for (t, s) in e.recording().iter().enumerate() {
        assert_eq!(s.tick, t as u64);
        assert_eq!(s.tick_ms, 1_000);
        assert_eq!(s.exercise, e.manifest().plan.exercise);
        assert_eq!(s.world_hash, e.manifest().world_hash);
        assert_eq!(s.world_hash, w.state_hash());
    }
    let st = &e.snapshot().vehicles[0];
    assert_eq!((st.motion, st.name.as_str(), st.capacity_uj), (MotionKind::AerialWaypoints, "Vehicle veh", 432_000_000_000));
    assert_eq!(st.profile_hash, camera().content_hash());
}

#[test]
fn tick_length_scales_distance_and_energy_exactly() {
    // 500 ms ticks: 8 m/s = 4 m per tick; 160 W for 0.5 s = 80 J.
    let w = world(&[]);
    let e = run_with(&w, &camera(), Some(0), air_task("line", 1), 10, Weather::Clear, 500);
    assert_eq!(vehicle_at(&e, 10, "veh").progress_um, 40 * M);
    assert_eq!(vehicle_at(&e, 10, "veh").energy_uj, 432_000_000_000 - 10 * 80_000_000);
    assert_eq!(e.snapshot().tick_ms, 500);
    assert_eq!(e.snapshot().elapsed_ms(), 5_000);
}

#[test]
fn vehicle_id_order_breaks_ties_within_a_phase() {
    // Both vehicles capture at tick 0 and at 5; "alpha" sorts before "bravo"
    // although the plan lists bravo first. At the restoration tick the flushes
    // come first (alpha's, then bravo's), then the captures (alpha, bravo).
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let b = assign(&mut registry, &equipment(5, 4), "bravo", None, Task::Stationary);
    let a = assign(&mut registry, &equipment(5, 4), "alpha", None, Task::Stationary);
    let p = plan(&w, 10, vec![b, a], vec![outage("out", 3, 10)]);
    let mut e = engine(&w, &registry, &p);
    e.run_to_end();
    assert_lines(
        &lines(&e),
        &[
            "0 run.started run none",
            "0 observation.captured alpha periodic obs=alpha.obs-0000 cap=0",
            "0 observation.delivered alpha immediate obs=alpha.obs-0000 cap=0 del=0",
            "0 observation.captured bravo periodic obs=bravo.obs-0000 cap=0",
            "0 observation.delivered bravo immediate obs=bravo.obs-0000 cap=0 del=0",
            "3 service.unavailable service:telemetry scheduled src=out",
            "5 observation.captured alpha periodic obs=alpha.obs-0001 cap=5",
            "5 observation.queued alpha service_outage obs=alpha.obs-0001 cap=5",
            "5 observation.captured bravo periodic obs=bravo.obs-0001 cap=5",
            "5 observation.queued bravo service_outage obs=bravo.obs-0001 cap=5",
            "10 service.restored service:telemetry scheduled src=out",
            "10 observation.delivered alpha flushed obs=alpha.obs-0001 cap=5 del=10",
            "10 observation.delivered bravo flushed obs=bravo.obs-0001 cap=5 del=10",
            "10 observation.captured alpha periodic obs=alpha.obs-0002 cap=10",
            "10 observation.delivered alpha immediate obs=alpha.obs-0002 cap=10 del=10",
            "10 observation.captured bravo periodic obs=bravo.obs-0002 cap=10",
            "10 observation.delivered bravo immediate obs=bravo.obs-0002 cap=10 del=10",
            "10 run.finished run duration_reached",
        ],
    );
    // Observation counters are per vehicle: each starts at 0000.
    assert!(e.observations().iter().any(|o| o.id.as_str() == "alpha.obs-0000"));
    assert!(e.observations().iter().any(|o| o.id.as_str() == "bravo.obs-0000"));
}

// ---------------------------------------------------------------------------
// Dwell, inspections, weather
// ---------------------------------------------------------------------------

#[test]
fn dwell_at_a_stop_in_clear_weather() {
    // Road 0..300 m with stop-1 (200 m, dwell 3). 6 m/s: tick 34 reaches 200 m
    // (33 x 6 = 198), dwell 3 -> completed at 37, moving again from 38. The
    // remaining 100 m takes 17 intervals (16 x 6 = 96): tick 37 + 17 = 54.
    let w = world(&[]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 300, &["stop-1"]), 70, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "34 vehicle.arrived veh waypoint_reached stop=stop-1",
            "34 inspection.started veh none stop=stop-1",
            "37 inspection.completed veh none stop=stop-1",
            "54 vehicle.finished veh path_end",
            "70 run.finished run duration_reached",
        ],
    );
    // Held at 200 m while inspecting (ticks 34..=36), moving again at 37 (it moves from 38).
    for t in 34..=37 {
        assert_eq!(vehicle_at(&e, t, "veh").pos, road_pos(200), "tick {t}");
    }
    assert_eq!(vehicle_at(&e, 34, "veh").mode, VehicleMode::Inspecting);
    assert_eq!(vehicle_at(&e, 34, "veh").at_stop, Some(sid("stop-1")));
    assert_eq!(vehicle_at(&e, 36, "veh").mode, VehicleMode::Inspecting);
    assert_eq!(vehicle_at(&e, 37, "veh").mode, VehicleMode::Moving);
    assert_eq!(vehicle_at(&e, 37, "veh").at_stop, None);
    assert_eq!(vehicle_at(&e, 38, "veh").progress_um, 206 * M);
    // Inspecting draws the active power: energy over ticks 34..=37 drops by 350 J each.
    assert_eq!(
        vehicle_at(&e, 33, "veh").energy_uj - vehicle_at(&e, 37, "veh").energy_uj,
        4 * 350_000_000
    );
}

#[test]
fn rain_lengthens_the_dwell_and_logs_the_assumption() {
    // Rain: d = ceil(3 x 3 / 2) = 5 for base 3, so delay_ticks = 2. Arrival 34,
    // completed at 34 + 5 = 39, moving from 40; 17 more intervals: tick 39 + 17 = 56.
    let w = world(&[]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 300, &["stop-1"]), 70, Weather::Rain, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "34 vehicle.arrived veh waypoint_reached stop=stop-1",
            "34 inspection.started veh none stop=stop-1",
            "34 delay.assumption veh weather_rain stop=stop-1 delay=2",
            "39 inspection.completed veh none stop=stop-1",
            "56 vehicle.finished veh path_end",
            "70 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 38, "veh").mode, VehicleMode::Inspecting);
    assert_eq!(vehicle_at(&e, 39, "veh").mode, VehicleMode::Moving);
}

#[test]
fn rain_rounds_the_dwell_up() {
    // Dwell 1 -> ceil(1.5) = 2 (delay 1); dwell 4 -> 6 (delay 2); dwell 0 -> 0 (no delay event).
    let w = world(&[]);
    let side = |stops: &[&str], end_m: i64| Task::Road {
        route_id: gor_core::ids::RouteId::new("side").unwrap(),
        start_um: 0,
        end_um: end_m * M,
        stops: stops.iter().map(|s| sid(s)).collect(),
    };
    // side-stop at 100 m: tick 17 (16 x 6 = 96 < 100).
    let clear = run_with(&w, &rover(), Some(0), side(&["side-stop"], 400), 40, Weather::Clear, 1_000);
    assert_lines(
        &lines_of_kind(&clear, "inspection."),
        &["17 inspection.started veh none stop=side-stop", "18 inspection.completed veh none stop=side-stop"],
    );
    let rain = run_with(&w, &rover(), Some(0), side(&["side-stop"], 400), 40, Weather::Rain, 1_000);
    assert_lines(
        &lines_of_kind(&rain, "inspection."),
        &["17 inspection.started veh none stop=side-stop", "19 inspection.completed veh none stop=side-stop"],
    );
    assert_lines(&lines_of_kind(&rain, "delay."), &["17 delay.assumption veh weather_rain stop=side-stop delay=1"]);
    // stop-3 has dwell 4: rain makes it 6, delay 2. 800 m is 134 ticks away; run 140.
    let long = run_with(&w, &rover(), Some(0), road_task(0, 900, &["stop-3"]), 140, Weather::Rain, 1_000);
    assert_lines(&lines_of_kind(&long, "delay."), &["134 delay.assumption veh weather_rain stop=stop-3 delay=2"]);
    assert_lines(
        &lines_of_kind(&long, "inspection."),
        &["134 inspection.started veh none stop=stop-3", "140 inspection.completed veh none stop=stop-3"],
    );
    // Zero base dwell: no delay under rain either (stop-z, dwell 0).
    let zero = run_with(&w, &rover(), Some(0), road_task(0, 200, &["stop-z"]), 40, Weather::Rain, 1_000);
    assert!(lines_of_kind(&zero, "delay.").is_empty());
}

#[test]
fn zero_dwell_starts_and_completes_at_the_arrival_tick_and_discards_the_rest_of_the_step() {
    // stop-z (100 m, dwell 0): tick 16 is at 96 m, tick 17 reaches 100 m using
    // 4 of the 6 m step and discards 2 m. It is moving again from tick 18 at
    // 106 m. The remaining 100 m to 200 m takes 17 intervals: tick 17 + 17 = 34.
    let w = world(&[]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 200, &["stop-z"]), 40, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "17 vehicle.arrived veh waypoint_reached stop=stop-z",
            "17 inspection.started veh none stop=stop-z",
            "17 inspection.completed veh none stop=stop-z",
            "34 vehicle.finished veh path_end",
            "40 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 16, "veh").progress_um, 96 * M);
    assert_eq!(vehicle_at(&e, 17, "veh").progress_um, 100 * M);
    assert_eq!(vehicle_at(&e, 17, "veh").mode, VehicleMode::Moving, "it is never visibly inspecting");
    assert_eq!(vehicle_at(&e, 18, "veh").progress_um, 106 * M, "the discarded 2 m is not recovered");
    assert_eq!(e.summary().vehicles[0].completed_stops, [sid("stop-z")]);
}

#[test]
fn a_stop_at_chainage_zero_is_inspected_at_depart_plus_one() {
    // stop-0 is at 0 m (dwell 2). The vehicle is "at" it from the start and
    // reaches it in its first moving interval: tick 1. Complete at 3, moving
    // from 4; 100 m takes 17 intervals: tick 3 + 17 = 20.
    let w = world(&[]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 100, &["stop-0"]), 30, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "1 vehicle.arrived veh waypoint_reached stop=stop-0",
            "1 inspection.started veh none stop=stop-0",
            "3 inspection.completed veh none stop=stop-0",
            "20 vehicle.finished veh path_end",
            "30 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 1, "veh").pos, road_pos(0));
    assert_eq!(vehicle_at(&e, 2, "veh").mode, VehicleMode::Inspecting);
    assert_eq!(vehicle_at(&e, 4, "veh").progress_um, 6 * M);
    // Departing at tick 5 shifts everything by 5.
    let late = run_with(&w, &rover(), Some(5), road_task(0, 100, &["stop-0"]), 30, Weather::Clear, 1_000);
    assert!(lines_of_kind(&late, "vehicle.").contains(&"6 vehicle.arrived veh waypoint_reached stop=stop-0".to_string()));
}

#[test]
fn a_stop_at_the_end_of_the_road_is_inspected_before_the_vehicle_finishes() {
    // stop-1 at 200 m is also the end. Arrive 34, complete 37; it moves again
    // from 38, with nothing left to travel, so it finishes at 38.
    let w = world(&[]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 200, &["stop-1"]), 50, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "34 vehicle.arrived veh waypoint_reached stop=stop-1",
            "34 inspection.started veh none stop=stop-1",
            "37 inspection.completed veh none stop=stop-1",
            "38 vehicle.finished veh path_end",
            "50 run.finished run duration_reached",
        ],
    );
}

#[test]
fn pass_through_waypoints_keep_the_remainder_of_the_step() {
    // (100,300) -> (184,300) -> (184,384) at 60 m height. 8 m/s. The corner at
    // 84 m has no dwell: tick 11 continues 4 m past it (88 m): (184, 304).
    // The path is 168 m = 21 ticks exactly: finished at 21.
    let w = world(&[]);
    let task = Task::Waypoints {
        waypoints: vec![wp(100, 300, 60, 0, None), wp(184, 300, 60, 0, None), wp(184, 384, 60, 0, None)],
        closed: false,
        laps: 1,
    };
    let e = run_one(&w, &camera(), Some(0), task, 25, vec![]);
    assert_lines(
        &non_observation(&e),
        &["0 run.started run none", "0 vehicle.departed veh scheduled", "21 vehicle.finished veh path_end", "25 run.finished run duration_reached"],
    );
    assert_eq!(vehicle_at(&e, 10, "veh").pos, PosMm::from_m(180, 300, 60));
    assert_eq!(vehicle_at(&e, 11, "veh").pos, PosMm::from_m(184, 304, 60));
    assert_eq!(vehicle_at(&e, 11, "veh").progress_um, 88 * M);
    assert_eq!(vehicle_at(&e, 21, "veh").pos, PosMm::from_m(184, 384, 60));
    assert_eq!(vehicle_at(&e, 21, "veh").mode, VehicleMode::Finished);
    assert_eq!(vehicle_at(&e, 25, "veh").pos, PosMm::from_m(184, 384, 60));
}

#[test]
fn a_waypoint_with_dwell_halts_and_discards_the_rest_of_the_step() {
    // Same path, dwell 3 at the corner. Tick 11 reaches 84 m using 4 of 8 m
    // (the other 4 m are discarded): arrived 11, completed 14, moving from 15 at
    // 92 m. The 84 m after the corner takes 11 intervals (88 >= 84): 14 + 11 = 25.
    let w = world(&[]);
    let path = |dwell, stop: Option<&str>| Task::Waypoints {
        waypoints: vec![wp(100, 300, 60, 0, None), wp(184, 300, 60, dwell, stop), wp(184, 384, 60, 0, None)],
        closed: false,
        laps: 1,
    };
    let e = run_one(&w, &camera(), Some(0), path(3, None), 30, vec![]);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "11 vehicle.arrived veh waypoint_reached",
            "11 inspection.started veh none",
            "14 inspection.completed veh none",
            "25 vehicle.finished veh path_end",
            "30 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 11, "veh").pos, PosMm::from_m(184, 300, 60));
    assert_eq!(vehicle_at(&e, 15, "veh").pos, PosMm::from_m(184, 308, 60));
    // Rain: d = ceil(4.5) = 5, delay 2. Completed 16, moving from 17, finished 16 + 11 = 27.
    let mut registry = ProfileRegistry::new();
    let v = assign(&mut registry, &camera(), "veh", Some(0), path(3, None));
    let mut p = plan(&w, 30, vec![v], vec![]);
    p.weather = Weather::Rain;
    let mut rainy = engine(&w, &registry, &p);
    rainy.run_to_end();
    assert_lines(
        &non_observation(&rainy),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "11 vehicle.arrived veh waypoint_reached",
            "11 inspection.started veh none",
            "11 delay.assumption veh weather_rain delay=2",
            "16 inspection.completed veh none",
            "27 vehicle.finished veh path_end",
            "30 run.finished run duration_reached",
        ],
    );
    // A waypoint that names a stop halts even with dwell 0, and completes it.
    let e = run_one(&w, &camera(), Some(0), path(0, Some("stop-1")), 30, vec![]);
    assert_lines(
        &lines_of_kind(&e, "inspection."),
        &["11 inspection.started veh none stop=stop-1", "11 inspection.completed veh none stop=stop-1"],
    );
    assert_eq!(vehicle_at(&e, 12, "veh").progress_um, 92 * M);
    assert_eq!(e.summary().vehicles[0].assigned_stops, [sid("stop-1")]);
    assert_eq!(e.summary().vehicles[0].completed_stops, [sid("stop-1")]);
}

#[test]
fn laps_on_a_closed_path_repeat_and_end_back_at_the_start() {
    // loop: a 40 m square, 160 m round. 8 m/s: 20 ticks per lap.
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(0), air_task("loop", 2), 50, vec![]);
    assert_lines(
        &non_observation(&e),
        &["0 run.started run none", "0 vehicle.departed veh scheduled", "40 vehicle.finished veh path_end", "50 run.finished run duration_reached"],
    );
    let at = |t| vehicle_at(&e, t, "veh").pos;
    assert_eq!(at(5), PosMm::from_m(140, 100, 50));
    assert_eq!(at(10), PosMm::from_m(140, 140, 50));
    assert_eq!(at(15), PosMm::from_m(100, 140, 50));
    assert_eq!(at(20), PosMm::from_m(100, 100, 50));
    assert_eq!(at(25), PosMm::from_m(140, 100, 50), "second lap");
    assert_eq!(at(39), PosMm::from_m(100, 108, 50));
    assert_eq!(at(40), PosMm::from_m(100, 100, 50));
    assert_eq!(vehicle_at(&e, 40, "veh").progress_um, 320 * M);
    assert_eq!(vehicle_at(&e, 40, "veh").mode, VehicleMode::Finished);
    // One lap ends at 20.
    let one = run_one(&w, &camera(), Some(0), air_task("loop", 1), 50, vec![]);
    assert!(lines_of_kind(&one, "vehicle.").contains(&"20 vehicle.finished veh path_end".to_string()));
}

#[test]
fn dwell_at_the_first_waypoint_of_a_closed_path_recurs_each_lap_and_ends_the_last() {
    // Square with dwell 2 at its first waypoint, 2 laps. The vehicle starts at
    // that waypoint, so it inspects it in its first moving interval (tick 1),
    // completes at 3 and is moving from 4. Lap 1 takes 20 intervals: arrives
    // (progress 160) at 3 + 20 = 23, completes 25. Lap 2: arrives at 25 + 20 =
    // 45 (progress 320, the end), completes 47, then finishes at 48.
    let w = world(&[]);
    let task = Task::Waypoints {
        waypoints: vec![wp(100, 100, 50, 2, None), wp(140, 100, 50, 0, None), wp(140, 140, 50, 0, None), wp(100, 140, 50, 0, None)],
        closed: true,
        laps: 2,
    };
    let e = run_one(&w, &camera(), Some(0), task, 60, vec![]);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "1 vehicle.arrived veh waypoint_reached",
            "1 inspection.started veh none",
            "3 inspection.completed veh none",
            "23 vehicle.arrived veh waypoint_reached",
            "23 inspection.started veh none",
            "25 inspection.completed veh none",
            "45 vehicle.arrived veh waypoint_reached",
            "45 inspection.started veh none",
            "47 inspection.completed veh none",
            "48 vehicle.finished veh path_end",
            "60 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 4, "veh").progress_um, 8 * M);
    assert_eq!(vehicle_at(&e, 45, "veh").progress_um, 320 * M);
}

// ---------------------------------------------------------------------------
// Outages
// ---------------------------------------------------------------------------

fn eq_lines(duration: u64, buffer: u32, events: Vec<gor_sim::TimedEvent>) -> Engine {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let eq = assign(&mut registry, &equipment(5, buffer), "eq-1", None, Task::Stationary);
    let mut e = engine(&w, &registry, &plan(&w, duration, vec![eq], events));
    e.run_to_end();
    e
}

#[test]
fn back_to_back_outages_have_no_restore_or_flush_at_the_join() {
    // [10, 20) + [20, 30): the service is unavailable at 20, so no event at 20.
    let e = eq_lines(40, 10, vec![outage("out-1", 10, 20), outage("out-2", 20, 30)]);
    assert_lines(
        &lines_of_kind(&e, "service."),
        &["10 service.unavailable service:telemetry scheduled src=out-1", "30 service.restored service:telemetry scheduled src=out-2"],
    );
    assert_lines(
        &lines(&e)[5..],
        &[
            "10 service.unavailable service:telemetry scheduled src=out-1",
            "10 observation.captured eq-1 periodic obs=eq-1.obs-0002 cap=10",
            "10 observation.queued eq-1 service_outage obs=eq-1.obs-0002 cap=10",
            "15 observation.captured eq-1 periodic obs=eq-1.obs-0003 cap=15",
            "15 observation.queued eq-1 service_outage obs=eq-1.obs-0003 cap=15",
            "20 observation.captured eq-1 periodic obs=eq-1.obs-0004 cap=20",
            "20 observation.queued eq-1 service_outage obs=eq-1.obs-0004 cap=20",
            "25 observation.captured eq-1 periodic obs=eq-1.obs-0005 cap=25",
            "25 observation.queued eq-1 service_outage obs=eq-1.obs-0005 cap=25",
            "30 service.restored service:telemetry scheduled src=out-2",
            "30 observation.delivered eq-1 flushed obs=eq-1.obs-0002 cap=10 del=30",
            "30 observation.delivered eq-1 flushed obs=eq-1.obs-0003 cap=15 del=30",
            "30 observation.delivered eq-1 flushed obs=eq-1.obs-0004 cap=20 del=30",
            "30 observation.delivered eq-1 flushed obs=eq-1.obs-0005 cap=25 del=30",
            "30 observation.captured eq-1 periodic obs=eq-1.obs-0006 cap=30",
            "30 observation.delivered eq-1 immediate obs=eq-1.obs-0006 cap=30 del=30",
            "35 observation.captured eq-1 periodic obs=eq-1.obs-0007 cap=35",
            "35 observation.delivered eq-1 immediate obs=eq-1.obs-0007 cap=35 del=35",
            "40 observation.captured eq-1 periodic obs=eq-1.obs-0008 cap=40",
            "40 observation.delivered eq-1 immediate obs=eq-1.obs-0008 cap=40 del=40",
            "40 run.finished run duration_reached",
        ],
    );
    let s = e.summary();
    assert_eq!(s.outage_ticks, 20);
    assert_eq!(s.vehicles[0].delayed, 4);
    assert!(!e.recording()[20].service_available);
}

#[test]
fn overlapping_outages_restore_only_when_the_last_one_ends() {
    // [10, 20) "a" and [15, 30) "b": unavailable at 10, no event at 15 or 20,
    // restored at 30 (caused by b, the interval ending at 30).
    let e = eq_lines(35, 10, vec![outage("a", 10, 20), outage("b", 15, 30)]);
    assert_lines(
        &lines_of_kind(&e, "service."),
        &["10 service.unavailable service:telemetry scheduled src=a", "30 service.restored service:telemetry scheduled src=b"],
    );
    let queued: Vec<u64> = e.observations().iter().filter(|o| o.is_delayed()).map(|o| o.capture_tick).collect();
    assert_eq!(queued, [10, 15, 20, 25]);
    // Union length is 20, not 25 (the overlap [15, 20) counts once).
    assert_eq!(e.summary().outage_ticks, 20);
}

#[test]
fn the_smallest_event_id_is_the_source_when_several_intervals_change_at_once() {
    // b-out [10,25), a-out [12,25), c-out [10,18).
    // Tick 10: intervals starting at 10 are b-out and c-out -> src b-out.
    // Tick 12 and 18: no net change. Tick 25: b-out and a-out end -> src a-out.
    let e = eq_lines(30, 10, vec![outage("b-out", 10, 25), outage("a-out", 12, 25), outage("c-out", 10, 18)]);
    assert_lines(
        &lines_of_kind(&e, "service."),
        &["10 service.unavailable service:telemetry scheduled src=b-out", "25 service.restored service:telemetry scheduled src=a-out"],
    );
    // The manifest lists the events ordered by (start_tick, id).
    let order: Vec<&str> = e.manifest().events.iter().map(|ev| ev.id.as_str()).collect();
    assert_eq!(order, ["b-out", "c-out", "a-out"]);
}

#[test]
fn an_outage_at_tick_zero_is_logged_at_tick_zero() {
    let e = eq_lines(10, 10, vec![outage("out-1", 0, 5)]);
    assert_lines(
        &lines(&e),
        &[
            "0 run.started run none",
            "0 service.unavailable service:telemetry scheduled src=out-1",
            "0 observation.captured eq-1 periodic obs=eq-1.obs-0000 cap=0",
            "0 observation.queued eq-1 service_outage obs=eq-1.obs-0000 cap=0",
            "5 service.restored service:telemetry scheduled src=out-1",
            "5 observation.delivered eq-1 flushed obs=eq-1.obs-0000 cap=0 del=5",
            "5 observation.captured eq-1 periodic obs=eq-1.obs-0001 cap=5",
            "5 observation.delivered eq-1 immediate obs=eq-1.obs-0001 cap=5 del=5",
            "10 observation.captured eq-1 periodic obs=eq-1.obs-0002 cap=10",
            "10 observation.delivered eq-1 immediate obs=eq-1.obs-0002 cap=10 del=10",
            "10 run.finished run duration_reached",
        ],
    );
    assert!(!e.recording()[0].service_available);
    assert!(e.recording()[5].service_available);
}

#[test]
fn a_pausing_vehicle_with_an_outage_at_tick_zero_pauses_in_its_first_interval() {
    // There is no phase 2 at tick 0, so the vehicle is still moving when it
    // captures at tick 0 (queued). At tick 1 the service is unavailable: paused.
    // The outage [0, 10) ends at 10: resumed at 10, moving in the interval ending
    // at 10 (8 m), the flush delivers obs-0000 at 10 before the tick-10 capture.
    let w = world(&[]);
    let e = run_one(&w, &camera_pausing(), Some(0), air_task("line", 1), 12, vec![outage("out-1", 0, 10)]);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 service.unavailable service:telemetry scheduled src=out-1",
            "0 vehicle.departed veh scheduled",
            "1 vehicle.paused veh service_outage",
            "10 service.restored service:telemetry scheduled src=out-1",
            "10 vehicle.resumed veh service_restored",
            "12 run.finished run duration_reached",
        ],
    );
    assert_lines(
        &lines_of_kind(&e, "observation."),
        &[
            "0 observation.captured veh periodic obs=veh.obs-0000 cap=0",
            "0 observation.queued veh service_outage obs=veh.obs-0000 cap=0",
            "10 observation.delivered veh flushed obs=veh.obs-0000 cap=0 del=10",
            "10 observation.captured veh periodic obs=veh.obs-0001 cap=10",
            "10 observation.delivered veh immediate obs=veh.obs-0001 cap=10 del=10",
        ],
    );
    for t in 0..=9 {
        assert_eq!(vehicle_at(&e, t, "veh").pos, PosMm::from_m(100, 100, 50), "tick {t}");
    }
    assert_eq!(vehicle_at(&e, 10, "veh").pos, PosMm::from_m(108, 100, 50));
}

#[test]
fn pausing_freezes_the_dwell_counter() {
    // (100,300) -> (180,300) -> (180,380), dwell 4 at the corner. 8 m/s: the
    // corner is reached exactly at tick 10 (inspection 10..14 unpaused). Outage
    // [12, 20): paused at 12 with the counter at 3 (ticks 11 took it from 4 to 3);
    // it stays 3 while paused; resumed at 20, then 20 -> 2, 21 -> 1, 22 -> 0:
    // completed at 22 (= 14 + 8 paused ticks 12..=19). Moving from 23; the last
    // 80 m takes 10 intervals: finished at 22 + 10 = 32.
    let w = world(&[]);
    let task = Task::Waypoints {
        waypoints: vec![wp(100, 300, 60, 0, None), wp(180, 300, 60, 4, None), wp(180, 380, 60, 0, None)],
        closed: false,
        laps: 1,
    };
    let e = run_one(&w, &camera_pausing(), Some(0), task, 40, vec![outage("out-1", 12, 20)]);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "10 vehicle.arrived veh waypoint_reached",
            "10 inspection.started veh none",
            "12 service.unavailable service:telemetry scheduled src=out-1",
            "12 vehicle.paused veh service_outage",
            "20 service.restored service:telemetry scheduled src=out-1",
            "20 vehicle.resumed veh service_restored",
            "22 inspection.completed veh none",
            "32 vehicle.finished veh path_end",
            "40 run.finished run duration_reached",
        ],
    );
    assert_eq!(vehicle_at(&e, 11, "veh").mode, VehicleMode::Inspecting);
    for t in 12..=19 {
        assert_eq!(vehicle_at(&e, t, "veh").mode, VehicleMode::PausedOutage, "tick {t}");
        assert_eq!(vehicle_at(&e, t, "veh").pos, PosMm::from_m(180, 300, 60));
    }
    assert_eq!(vehicle_at(&e, 20, "veh").mode, VehicleMode::Inspecting);
    // Observation at tick 15 is skipped (paused); 20 is taken (resumed).
    let ticks: Vec<u64> = e.observations().iter().map(|o| o.capture_tick).collect();
    assert_eq!(ticks, [0, 5, 10, 20, 25, 30, 35, 40]);
}

#[test]
fn a_buffering_vehicle_is_unaffected_in_motion_by_an_outage() {
    let w = world(&[]);
    let e = run_one(&w, &camera(), Some(0), air_task("line", 1), 30, vec![outage("out-1", 10, 25)]);
    assert!(lines_of_kind(&e, "vehicle.").iter().all(|l| l.contains("departed")));
    for t in 1..=30u64 {
        assert_eq!(vehicle_at(&e, t, "veh").progress_um, 8 * M * t as i64, "tick {t}");
    }
}

#[test]
fn buffer_limit_zero_loses_every_observation_made_during_an_outage() {
    // Period 5, outage [10, 25): captures at 10, 15, 20 overflow at once; the
    // restoration has nothing to flush.
    let e = eq_lines(25, 0, vec![outage("out-1", 10, 25)]);
    assert_lines(
        &lines_of_kind(&e, "observation.")[4..],
        &[
            "10 observation.captured eq-1 periodic obs=eq-1.obs-0002 cap=10",
            "10 observation.overflow eq-1 buffer_full obs=eq-1.obs-0002 cap=10",
            "15 observation.captured eq-1 periodic obs=eq-1.obs-0003 cap=15",
            "15 observation.overflow eq-1 buffer_full obs=eq-1.obs-0003 cap=15",
            "20 observation.captured eq-1 periodic obs=eq-1.obs-0004 cap=20",
            "20 observation.overflow eq-1 buffer_full obs=eq-1.obs-0004 cap=20",
            "25 observation.captured eq-1 periodic obs=eq-1.obs-0005 cap=25",
            "25 observation.delivered eq-1 immediate obs=eq-1.obs-0005 cap=25 del=25",
        ],
    );
    let v = &e.summary().vehicles[0];
    assert_eq!((v.captured, v.delivered, v.delayed, v.overflow, v.undelivered), (6, 3, 0, 3, 0));
    assert!(e.recording().iter().all(|s| s.vehicles[0].buffered == 0));
    assert_eq!(vehicle_at(&e, 20, "eq-1").overflowed, 3);
}

#[test]
fn observations_still_on_board_at_the_end_are_undelivered_and_the_outage_is_clipped() {
    // Outage [10, 100) in a 30-tick run: captures at 10..=30 (5 of them) stay on
    // board; the outage counts 20 ticks ([10, 30)).
    let e = eq_lines(30, 10, vec![outage("out-1", 10, 100)]);
    let s = e.summary();
    let v = &s.vehicles[0];
    assert_eq!((v.captured, v.delivered, v.delayed, v.overflow, v.undelivered), (7, 2, 0, 0, 5));
    assert_eq!(s.outage_ticks, 20);
    assert!(e.observations()[2..].iter().all(|o| o.fate == ObservationFate::OnBoard));
    assert_eq!(vehicle_at(&e, 30, "eq-1").buffered, 5);
    assert!(lines_of_kind(&e, "service.").len() == 1, "no restoration inside the run");
}

// ---------------------------------------------------------------------------
// Energy
// ---------------------------------------------------------------------------

fn tiny(active_mw: i64, idle_mw: i64, period: u32) -> gor_profiles::VehicleProfile {
    // 50 mWh = 180_000_000 uJ.
    profile("tiny", MotionKind::AerialWaypoints, 8_000, 50, active_mw, idle_mw, OutageBehaviour::BufferObservations, period, 5)
}

#[test]
fn exactly_enough_energy_lets_the_last_interval_happen() {
    // 180_000_000 uJ at 60 W (60_000_000 uJ per tick) is exactly three moving
    // intervals. Tick 3: energy 0 after moving, 24 m along, then exhausted.
    let w = world(&[]);
    let e = run_one(&w, &tiny(60_000, 20_000, 3), Some(0), air_task("line", 1), 10, vec![]);
    assert_lines(
        &non_observation(&e),
        &["0 run.started run none", "0 vehicle.departed veh scheduled", "3 energy.exhausted veh battery_exhausted", "10 run.finished run duration_reached"],
    );
    let ev = e.events().events().iter().find(|ev| ev.kind.key() == "energy.exhausted").unwrap();
    assert_eq!((ev.energy_uj, ev.progress_um), (Some(0), Some(24 * M)));
    assert_eq!(vehicle_at(&e, 2, "veh").energy_uj, 60_000_000);
    let at3 = vehicle_at(&e, 3, "veh");
    assert_eq!((at3.energy_uj, at3.progress_um, at3.mode), (0, 24 * M, VehicleMode::Exhausted));
    assert_eq!(e.summary().vehicles[0].first_exhausted_tick, Some(3));
}

#[test]
fn not_enough_energy_means_the_interval_does_not_happen() {
    // 70 W is 70_000_000 uJ per tick: two intervals (140 J) leave 40 J, less
    // than the third interval's draw. At tick 3 the vehicle does not move (16 m),
    // its energy becomes 0 and it is exhausted.
    let w = world(&[]);
    let e = run_one(&w, &tiny(70_000, 20_000, 3), Some(0), air_task("line", 1), 10, vec![]);
    assert_lines(
        &non_observation(&e),
        &["0 run.started run none", "0 vehicle.departed veh scheduled", "3 energy.exhausted veh battery_exhausted", "10 run.finished run duration_reached"],
    );
    assert_eq!(vehicle_at(&e, 2, "veh").energy_uj, 40_000_000);
    let at3 = vehicle_at(&e, 3, "veh");
    assert_eq!((at3.energy_uj, at3.progress_um, at3.mode), (0, 16 * M, VehicleMode::Exhausted));
    assert!(e.events().events().iter().find(|ev| ev.kind.key() == "energy.exhausted").unwrap().progress_um == Some(16 * M));
}

#[test]
fn an_exhausted_vehicle_never_moves_or_captures_again_and_never_logs_exhaustion_twice() {
    // Period 3: observations are due at 0, 3, 6, 9. Tick 0 captures; at tick 3
    // the vehicle has just been exhausted, so it does not.
    let w = world(&[]);
    for p in [tiny(60_000, 20_000, 3), tiny(70_000, 20_000, 3)] {
        let e = run_one(&w, &p, Some(0), air_task("line", 1), 12, vec![]);
        assert_eq!(e.observations().len(), 1);
        assert_eq!(e.observations()[0].capture_tick, 0);
        assert_eq!(e.observations()[0].energy_uj, 180_000_000);
        assert_eq!(lines_of_kind(&e, "energy.").len(), 1);
        let frozen = vehicle_at(&e, 3, "veh");
        for t in 3..=12 {
            let st = vehicle_at(&e, t, "veh");
            assert_eq!((st.pos, st.progress_um, st.energy_uj, st.mode), (frozen.pos, frozen.progress_um, 0, VehicleMode::Exhausted), "tick {t}");
        }
    }
}

#[test]
fn an_exhausted_vehicle_still_delivers_its_buffer_when_the_service_returns() {
    // Stationary, idle 20 W (20_000_000 uJ per tick): 180_000_000 uJ lasts 9
    // intervals exactly: exhausted at tick 9. Period 3, outage [0, 12).
    // Captures at 0, 3, 6 are queued; tick 9 is due but the vehicle is exhausted.
    // At 12 the service returns and the three are flushed; no capture at 12.
    let w = world(&[]);
    let e = run_one(&w, &tiny(60_000, 20_000, 3), None, Task::Stationary, 15, vec![outage("out-1", 0, 12)]);
    assert_lines(
        &lines_of_kind(&e, "energy."),
        &["9 energy.exhausted veh battery_exhausted"],
    );
    let delivered: Vec<String> = lines_of_kind(&e, "observation.delivered");
    assert_lines(
        &delivered,
        &[
            "12 observation.delivered veh flushed obs=veh.obs-0000 cap=0 del=12",
            "12 observation.delivered veh flushed obs=veh.obs-0001 cap=3 del=12",
            "12 observation.delivered veh flushed obs=veh.obs-0002 cap=6 del=12",
        ],
    );
    assert_eq!(e.observations().len(), 3);
}

// ---------------------------------------------------------------------------
// Closed segments and direction of travel
// ---------------------------------------------------------------------------

#[test]
fn backward_travel_stops_at_the_far_entry_of_the_closed_segment() {
    // 1000 m -> 0 m with seg-b [300, 600) closed. Going backward the entry is the
    // segment's far side, 600 m: 400 m of progress. stop-3 (800 m) is 200 m on:
    // arrives at 34 (204 >= 200), dwell 4 -> completed 38, moving from 39. The
    // remaining 200 m takes 34 intervals (33 x 6 = 198): blocked at 38 + 34 = 72.
    let w = world(&["seg-b"]);
    let e = run_with(&w, &rover(), Some(0), road_task(1_000, 0, &["stop-3"]), 100, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "34 vehicle.arrived veh waypoint_reached stop=stop-3",
            "34 inspection.started veh none stop=stop-3",
            "38 inspection.completed veh none stop=stop-3",
            "72 vehicle.blocked veh segment_closed seg=seg-b",
            "100 run.finished run duration_reached",
        ],
    );
    let blocked = vehicle_at(&e, 72, "veh");
    assert_eq!((blocked.progress_um, blocked.pos, blocked.mode), (400 * M, road_pos(600), VehicleMode::Blocked));
    assert_eq!(blocked.blocked_segment, Some(seg("seg-b")));
    // It drives toward decreasing x: 6 m after the start is 994 m.
    assert_eq!(vehicle_at(&e, 1, "veh").pos, PosMm::new(994_000, 200_000, 9_940));
    assert_eq!(e.summary().vehicles[0].first_blocked.as_ref().map(|b| (b.tick, b.segment_id.to_string())), Some((72, "seg-b".to_string())));
}

#[test]
fn a_vehicle_already_inside_a_closed_segment_never_moves() {
    // Start at 350 m, inside seg-b [300, 600). Its first moving interval is the
    // interval ending at tick 1: blocked at tick 1, progress 0.
    let w = world(&["seg-b"]);
    let e = run_with(&w, &rover(), Some(0), road_task(350, 1_000, &[]), 10, Weather::Clear, 1_000);
    assert_lines(
        &non_observation(&e),
        &[
            "0 run.started run none",
            "0 vehicle.departed veh scheduled",
            "1 vehicle.blocked veh segment_closed seg=seg-b",
            "10 run.finished run duration_reached",
        ],
    );
    for t in 1..=10 {
        let st = vehicle_at(&e, t, "veh");
        assert_eq!((st.progress_um, st.pos, st.mode), (0, road_pos(350), VehicleMode::Blocked), "tick {t}");
    }
    // The entry of a closed segment is closed too: starting at 300 going forward,
    // and at 600 going backward.
    let at_entry = run_with(&w, &rover(), Some(0), road_task(300, 1_000, &[]), 5, Weather::Clear, 1_000);
    assert!(lines_of_kind(&at_entry, "vehicle.blocked").contains(&"1 vehicle.blocked veh segment_closed seg=seg-b".to_string()));
    let at_far_entry = run_with(&w, &rover(), Some(0), road_task(600, 0, &[]), 5, Weather::Clear, 1_000);
    assert!(lines_of_kind(&at_far_entry, "vehicle.blocked").contains(&"1 vehicle.blocked veh segment_closed seg=seg-b".to_string()));
    // But 300 going backward leads away from seg-b: no closure ahead. 300 m takes 50 intervals.
    let away = run_with(&w, &rover(), Some(0), road_task(300, 0, &[]), 60, Weather::Clear, 1_000);
    assert!(lines_of_kind(&away, "vehicle.blocked").is_empty());
    assert!(lines_of_kind(&away, "vehicle.finished").contains(&"50 vehicle.finished veh path_end".to_string()));
}

#[test]
fn a_closure_at_the_very_end_of_the_road_does_not_stop_a_vehicle_that_has_arrived() {
    // Road 0..600 m ends exactly where seg-c (closed) begins: the vehicle
    // finishes (100 intervals) rather than being blocked.
    let w = world(&["seg-c"]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 600, &[]), 120, Weather::Clear, 1_000);
    assert!(lines_of_kind(&e, "vehicle.").contains(&"100 vehicle.finished veh path_end".to_string()));
    assert!(lines_of_kind(&e, "vehicle.blocked").is_empty());
    // Continuing into it is blocked at 600 m (100 intervals; the vehicle is blocked, not finished).
    let into = run_with(&w, &rover(), Some(0), road_task(0, 800, &[]), 120, Weather::Clear, 1_000);
    assert!(lines_of_kind(&into, "vehicle.blocked").contains(&"100 vehicle.blocked veh segment_closed seg=seg-c".to_string()));
}

#[test]
fn stops_inside_a_closed_segment_are_assigned_but_never_completed() {
    // seg-b [300, 600) is closed; the task is 0..1000 m with stop-1 (200 m, before the
    // closure) and stop-2 (450 m, inside it), listed in the "wrong" order. The plan
    // orders stops by travel; stop-1 is completed and stop-2 never is. The closure
    // entry (300 m) is reached 17 intervals after stop-1 completes at 37: tick 54.
    let w = world(&["seg-b"]);
    let e = run_with(&w, &rover(), Some(0), road_task(0, 1_000, &["stop-2", "stop-1"]), 80, Weather::Clear, 1_000);
    let s = e.summary();
    assert_eq!(s.vehicles[0].assigned_stops, [sid("stop-1"), sid("stop-2")]);
    assert_eq!(s.vehicles[0].completed_stops, [sid("stop-1")]);
    assert_eq!(s.vehicles[0].first_blocked.as_ref().map(|b| b.tick), Some(54));
}

// ---------------------------------------------------------------------------
// Run control on the engine
// ---------------------------------------------------------------------------

#[test]
fn advance_after_the_duration_is_an_error_and_changes_nothing() {
    let w = world(&[]);
    let mut e = run_one(&w, &camera(), Some(0), air_task("line", 1), 3, vec![]);
    assert!(e.is_finished() && !e.is_truncated());
    let digest = e.events().digest();
    assert_eq!(e.advance().unwrap_err(), SimError::Finished);
    assert_eq!(e.events().digest(), digest);
    assert_eq!(e.recording().len(), 4);
    let last = e.run_to_end().tick;
    assert_eq!(last, 3);
}

#[test]
fn stopping_early_marks_the_run_truncated_and_not_comparable() {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let v = assign(&mut registry, &camera(), "veh", Some(0), air_task("line", 1));
    let mut e = engine(&w, &registry, &plan(&w, 100, vec![v], vec![outage("out-1", 10, 90)]));
    for _ in 0..12 {
        e.advance().unwrap();
    }
    assert!(!e.is_finished());
    e.stop_early();
    assert!(e.is_finished() && e.is_truncated());
    assert_eq!(lines_of(&e, "run").last().unwrap(), "12 run.finished run truncated");
    assert_eq!(e.advance().unwrap_err(), SimError::Finished);
    assert_eq!(e.recording().len(), 13);
    let before = e.events().len();
    e.stop_early();
    assert_eq!(e.events().len(), before, "stopping twice logs nothing more");
    let s = e.summary();
    assert_eq!((s.final_tick, s.finished, s.truncated, s.comparable), (12, true, true, false));
    assert_eq!(s.outage_ticks, 2, "the outage is clipped to the 12 ticks that ran");
    // A run stopped when already finished stays comparable.
    let mut done = run_one(&w, &camera(), Some(0), air_task("line", 1), 3, vec![]);
    done.stop_early();
    assert!(!done.is_truncated());
    assert!(done.summary().comparable);
}

// ---------------------------------------------------------------------------
// Engine::new refuses inputs that are not what they claim to be
// ---------------------------------------------------------------------------

fn good_manifest() -> (Arc<gor_core::world::World>, gor_sim::RunManifest) {
    let w = world(&[]);
    let mut registry = ProfileRegistry::new();
    let v = assign(&mut registry, &rover(), "rover-1", Some(0), road_task(0, 1_000, &["stop-1"]));
    let m = compile(&w, &registry, &plan(&w, 20, vec![v], vec![outage("out-1", 5, 8)]));
    (w, m)
}

#[test]
fn engine_new_accepts_the_compiled_manifest() {
    let (w, m) = good_manifest();
    let e = Engine::new(w, m).unwrap();
    assert_eq!(e.tick(), 0);
    assert_eq!(e.recording().len(), 1);
    assert_eq!(e.events().events()[0].kind.key(), "run.started");
}

#[test]
fn engine_new_refuses_a_different_world() {
    let (_, m) = good_manifest();
    let err = Engine::new(world(&["seg-b"]), m.clone()).unwrap_err();
    assert!(matches!(err, SimError::WorldMismatch { .. }), "{err}");
    assert!(err.to_string().contains("not the world"), "{err}");
}

#[test]
fn engine_new_refuses_another_model_version_and_edited_manifests() {
    let (w, m) = good_manifest();
    let mut other_model = m.clone();
    other_model.model_version = "gor-model-0".into();
    assert!(matches!(Engine::new(Arc::clone(&w), other_model).unwrap_err(), SimError::ModelVersion { .. }));

    // A hand-edited resolved path is not what the plan compiles to.
    let mut edited = m.clone();
    if let gor_sim::ResolvedPath::Road { end_um, .. } = &mut edited.vehicles[0].path {
        *end_um -= M;
    }
    assert!(matches!(Engine::new(Arc::clone(&w), edited).unwrap_err(), SimError::Manifest(_)));

    // A profile whose content does not hash to its key.
    let mut forged = m.clone();
    let (hash, p) = forged.profiles.iter().next().map(|(h, p)| (h.clone(), p.clone())).unwrap();
    let mut p = p;
    p.cruise_mm_per_s += 1;
    forged.profiles.insert(hash, p);
    assert!(matches!(Engine::new(Arc::clone(&w), forged).unwrap_err(), SimError::Manifest(_)));

    // A plan that no longer compiles (zero duration).
    let mut zero = m;
    zero.plan.duration_ticks = 0;
    assert!(matches!(Engine::new(w, zero).unwrap_err(), SimError::Plan(_)));
}

#[test]
fn the_profile_id_type_is_the_one_in_snapshots() {
    // Guard against drifting identifiers: the snapshot carries the profile ID
    // and the content hash of the exact version used.
    let w = world(&[]);
    let e = run_one(&w, &rover(), Some(0), road_task(0, 100, &[]), 2, vec![]);
    let st = &e.snapshot().vehicles[0];
    assert_eq!(st.profile_id, ProfileId::new("valley-rover-v1").unwrap());
    assert_eq!(st.profile_hash, rover().content_hash());
}
