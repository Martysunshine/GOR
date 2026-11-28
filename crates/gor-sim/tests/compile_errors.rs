//! Run plan compilation: what the manifest contains, and that every invalid
//! input is reported against the field that is wrong.

mod common;

use common::*;
use gor_core::geom::PosMm;
use gor_core::ids::{AirPathId, ExerciseId, RouteId, VehicleId};
use gor_core::world::Waypoint;
use gor_profiles::ProfileRegistry;
use gor_sim::{PlanError, ResolvedPath, RunManifest, RunPlan, Task, Weather};

struct Base {
    world: std::sync::Arc<gor_core::world::World>,
    registry: ProfileRegistry,
    plan: RunPlan,
}

/// A valid plan: camera "cam-1" on the loop, rover "rover-1" on the road with
/// three stops, one outage.
fn base() -> Base {
    let w = world(&["seg-c"]);
    let mut registry = ProfileRegistry::new();
    let cam = assign(&mut registry, &camera(), "cam-1", Some(0), air_task("loop", 1));
    let rov = assign(&mut registry, &rover(), "rover-1", Some(2), road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]));
    let plan = plan(&w, 100, vec![cam, rov], vec![outage("out-1", 10, 20)]);
    Base { world: w, registry, plan }
}

fn compile_errors(b: &Base, plan: &RunPlan) -> Vec<PlanError> {
    RunManifest::compile(&b.world, plan, &b.registry).expect_err("the plan should not compile")
}

#[track_caller]
fn assert_only(errors: &[PlanError], field: &str) {
    let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
    assert_eq!(fields, [field], "{errors:?}");
    assert!(!errors[0].message.is_empty());
}

#[test]
fn a_valid_plan_compiles_into_a_complete_manifest() {
    let b = base();
    let m = RunManifest::compile(&b.world, &b.plan, &b.registry).unwrap();
    assert_eq!(m.format_version, 1);
    assert_eq!(m.model_version, gor_core::MODEL_VERSION);
    assert_eq!(m.world_hash, b.world.state_hash());
    assert_eq!(m.plan, b.plan);
    // The profile snapshot is by content hash.
    let hashes: Vec<&String> = m.profiles.keys().collect();
    assert_eq!(hashes.len(), 2);
    for (hash, p) in &m.profiles {
        assert_eq!(&p.content_hash(), hash);
    }
    // Vehicles are resolved in ID order, whatever the plan's order.
    let ids: Vec<&str> = m.vehicles.iter().map(|v| v.vehicle_id.as_str()).collect();
    assert_eq!(ids, ["cam-1", "rover-1"]);
    assert_eq!(m.vehicles[0].assigned_stops, []);
    assert_eq!(m.vehicles[1].assigned_stops, [sid("stop-1"), sid("stop-2"), sid("stop-3")]);
    match &m.vehicles[1].path {
        ResolvedPath::Road { stops, closed_segments, start_um, end_um, .. } => {
            assert_eq!((*start_um, *end_um), (0, 1_000 * M));
            assert_eq!(stops.iter().map(|s| (s.stop_id.as_str(), s.chainage_um, s.dwell_ticks)).collect::<Vec<_>>(), [
                ("stop-1", 200 * M, 3),
                ("stop-2", 450 * M, 2),
                ("stop-3", 800 * M, 4)
            ]);
            assert_eq!(closed_segments, &[seg("seg-c")], "closures come from the scenario revision");
        }
        other => panic!("expected a road path, got {other:?}"),
    }
    match &m.vehicles[0].path {
        ResolvedPath::Air { path_id, laps, closed, length_um, waypoints } => {
            assert_eq!((path_id.as_ref().map(|p| p.as_str()), *laps, *closed, *length_um, waypoints.len()), (Some("loop"), 1, true, 160 * M, 4));
        }
        other => panic!("expected an air path, got {other:?}"),
    }
}

#[test]
fn stops_are_resolved_in_travel_order_in_either_direction() {
    let mut b = base();
    b.plan.vehicles[1].task = road_task(1_000, 0, &["stop-1", "stop-3", "stop-2"]);
    let m = RunManifest::compile(&b.world, &b.plan, &b.registry).unwrap();
    let ResolvedPath::Road { stops, .. } = &m.vehicles[1].path else { panic!("road") };
    let order: Vec<&str> = stops.iter().map(|s| s.stop_id.as_str()).collect();
    assert_eq!(order, ["stop-3", "stop-2", "stop-1"]);
    // Assigned stops are a sorted set, independent of travel order.
    assert_eq!(m.vehicles[1].assigned_stops, [sid("stop-1"), sid("stop-2"), sid("stop-3")]);
}

#[test]
fn events_are_ordered_by_start_tick_then_id() {
    let mut b = base();
    b.plan.events = vec![outage("z", 5, 9), outage("b", 30, 40), outage("a", 30, 35), outage("c", 1, 2)];
    let m = RunManifest::compile(&b.world, &b.plan, &b.registry).unwrap();
    let order: Vec<&str> = m.events.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(order, ["c", "z", "a", "b"]);
    assert_eq!(m.plan.events.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["z", "b", "a", "c"], "the plan is kept as given");
}

#[test]
fn plan_level_errors_name_their_field() {
    let b = base();
    let mut p = b.plan.clone();
    p.schema_version = 2;
    assert_only(&compile_errors(&b, &p), "schema_version");

    let mut p = b.plan.clone();
    p.exercise.exercise_id = ExerciseId::new("another").unwrap();
    assert_only(&compile_errors(&b, &p), "exercise.exercise_id");

    let mut p = b.plan.clone();
    p.exercise.base_hash = "f".repeat(64);
    assert_only(&compile_errors(&b, &p), "exercise.base_hash");

    for ms in [0, 60_001] {
        let mut p = b.plan.clone();
        p.tick_ms = ms;
        assert_only(&compile_errors(&b, &p), "tick_ms");
    }
    for ticks in [0, 1_000_001] {
        let mut p = b.plan.clone();
        p.duration_ticks = ticks;
        assert_only(&compile_errors(&b, &p), "duration_ticks");
    }
    // The bounds themselves are accepted.
    for (ms, ticks) in [(1, 1), (60_000, 1_000_000)] {
        let mut p = b.plan.clone();
        p.tick_ms = ms;
        p.duration_ticks = ticks;
        p.vehicles[1].depart_tick = Some(0);
        RunManifest::compile(&b.world, &p, &b.registry).unwrap();
    }

    let mut p = b.plan.clone();
    p.vehicles.clear();
    assert_only(&compile_errors(&b, &p), "vehicles");
}

#[test]
fn vehicle_and_profile_errors_name_the_vehicle() {
    let b = base();
    let mut p = b.plan.clone();
    p.vehicles[1].vehicle_id = VehicleId::new("cam-1").unwrap();
    assert_only(&compile_errors(&b, &p), "vehicles[1].vehicle_id");

    let mut p = b.plan.clone();
    p.vehicles[0].profile_hash = "0".repeat(64);
    let errors = compile_errors(&b, &p);
    assert_only(&errors, "vehicles[0].profile_hash");
    assert!(errors[0].message.contains("registry"), "{errors:?}");

    let mut p = b.plan.clone();
    p.vehicles[0].profile_id = gor_core::ids::ProfileId::new("something-else").unwrap();
    assert_only(&compile_errors(&b, &p), "vehicles[0].profile_id");

    // A profile that is in the registry but not valid.
    let mut registry = ProfileRegistry::new();
    let mut bad = camera();
    bad.battery_mwh = 0;
    let hash = registry.add(bad).hash;
    let mut p = b.plan.clone();
    p.vehicles.truncate(1);
    p.vehicles[0].profile_hash = hash;
    let errors = RunManifest::compile(&b.world, &p, &registry).unwrap_err();
    assert_only(&errors, "vehicles[0].profile_hash");
    assert!(errors[0].message.contains("battery_wh"), "{errors:?}");

    // A vehicle ID so long that its observation IDs exceed 64 characters.
    let mut p = b.plan.clone();
    p.vehicles[0].vehicle_id = VehicleId::new("v".repeat(60)).unwrap();
    assert_only(&compile_errors(&b, &p), "vehicles[0].vehicle_id");
}

#[test]
fn a_profile_for_the_wrong_motion_is_refused_but_stationary_may_use_either() {
    let b = base();
    let mut p = b.plan.clone();
    p.vehicles[0].task = road_task(0, 100, &[]);
    assert_only(&compile_errors(&b, &p), "vehicles[0].task");
    let mut p = b.plan.clone();
    p.vehicles[1].task = air_task("loop", 1);
    assert_only(&compile_errors(&b, &p), "vehicles[1].task");
    // Stationary with an aerial or a ground profile.
    for i in [0, 1] {
        let mut p = b.plan.clone();
        p.vehicles[i].task = Task::Stationary;
        p.vehicles[i].depart_tick = None;
        RunManifest::compile(&b.world, &p, &b.registry).unwrap();
    }
}

#[test]
fn departure_errors() {
    let b = base();
    let mut p = b.plan.clone();
    p.vehicles[0].depart_tick = Some(101);
    assert_only(&compile_errors(&b, &p), "vehicles[0].depart_tick");
    let mut p = b.plan.clone();
    p.vehicles[0].depart_tick = Some(100);
    RunManifest::compile(&b.world, &p, &b.registry).unwrap();
    let mut p = b.plan.clone();
    p.vehicles[0].task = Task::Stationary;
    p.vehicles[0].depart_tick = Some(3);
    assert_only(&compile_errors(&b, &p), "vehicles[0].depart_tick");
    // No departure tick on a moving vehicle is allowed: it never departs.
    let mut p = b.plan.clone();
    p.vehicles[0].depart_tick = None;
    RunManifest::compile(&b.world, &p, &b.registry).unwrap();
}

#[test]
fn air_path_errors() {
    let b = base();
    let mut p = b.plan.clone();
    p.vehicles[0].task = Task::AirPath { path_id: AirPathId::new("nope").unwrap(), laps: 1 };
    assert_only(&compile_errors(&b, &p), "vehicles[0].task.path_id");
    for laps in [0, 1_001] {
        let mut p = b.plan.clone();
        p.vehicles[0].task = air_task("loop", laps);
        assert_only(&compile_errors(&b, &p), "vehicles[0].task.laps");
    }
    // An open path is flown once.
    let mut p = b.plan.clone();
    p.vehicles[0].task = air_task("line", 2);
    assert_only(&compile_errors(&b, &p), "vehicles[0].task.laps");
    let mut p = b.plan.clone();
    p.vehicles[0].task = air_task("loop", 1_000);
    RunManifest::compile(&b.world, &p, &b.registry).unwrap();
}

#[test]
fn user_waypoint_errors() {
    let b = base();
    let wp = |x, y, z| Waypoint { pos: PosMm::from_m(x, y, z), stop_id: None, dwell_ticks: 0 };
    let waypoints_task = |waypoints: Vec<Waypoint>, closed, laps| Task::Waypoints { waypoints, closed, laps };
    let with = |task: Task| {
        let mut p = b.plan.clone();
        p.vehicles[0].task = task;
        p
    };

    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0)], false, 1)));
    assert_only(&errors, "vehicles[0].task.waypoints");

    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0), wp(0, 0, 0)], false, 1)));
    assert_only(&errors, "vehicles[0].task.waypoints[1]");

    // A closed path of two distinct points is fine; its closing leg is checked too.
    RunManifest::compile(&b.world, &with(waypoints_task(vec![wp(0, 0, 0), wp(10, 0, 0)], true, 3)), &b.registry).unwrap();
    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0), wp(10, 0, 0), wp(0, 0, 0)], true, 1)));
    assert_only(&errors, "vehicles[0].task.waypoints[0]");

    let mut missing_stop = wp(0, 0, 0);
    missing_stop.stop_id = Some(sid("ghost"));
    let errors = compile_errors(&b, &with(waypoints_task(vec![missing_stop, wp(10, 0, 0)], false, 1)));
    assert_only(&errors, "vehicles[0].task.waypoints[0].stop_id");

    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0), wp(20_000_000, 0, 0)], false, 1)));
    assert_only(&errors, "vehicles[0].task.waypoints[1].pos");

    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0), wp(10, 0, 0)], false, 2)));
    assert_only(&errors, "vehicles[0].task.laps");
    let errors = compile_errors(&b, &with(waypoints_task(vec![wp(0, 0, 0), wp(10, 0, 0)], true, 0)));
    assert_only(&errors, "vehicles[0].task.laps");
}

#[test]
fn road_task_errors_name_the_stop_by_index() {
    let b = base();
    let with = |task: Task| {
        let mut p = b.plan.clone();
        p.vehicles[1].task = task;
        p
    };
    let road = |start: i64, end: i64, stops: &[&str]| road_task(start, end, stops);

    // The lead example: vehicles[1].task.stops[2].
    let errors = compile_errors(&b, &with(road(0, 1_000, &["stop-1", "stop-2", "ghost"])));
    assert_only(&errors, "vehicles[1].task.stops[2]");
    assert!(errors[0].message.contains("does not exist"), "{errors:?}");

    let errors = compile_errors(&b, &with(road(0, 1_000, &["stop-1", "stop-1"])));
    assert_only(&errors, "vehicles[1].task.stops[1]");

    let errors = compile_errors(&b, &with(road(0, 1_000, &["side-stop"])));
    assert_only(&errors, "vehicles[1].task.stops[0]");
    assert!(errors[0].message.contains("not on"), "{errors:?}");

    // stop-3 is at 800 m, past the end of a 0..500 task; stop-1 (200 m) is before a 300..900 start.
    let errors = compile_errors(&b, &with(road(0, 500, &["stop-1", "stop-2", "stop-3"])));
    assert_only(&errors, "vehicles[1].task.stops[2]");
    let errors = compile_errors(&b, &with(road(300, 900, &["stop-1"])));
    assert_only(&errors, "vehicles[1].task.stops[0]");
    // A stop exactly at the start or the end is between them.
    RunManifest::compile(&b.world, &with(road(200, 800, &["stop-1", "stop-3"])), &b.registry).unwrap();
    // Backward: the range is the same.
    RunManifest::compile(&b.world, &with(road(800, 200, &["stop-1", "stop-2", "stop-3"])), &b.registry).unwrap();

    let errors = compile_errors(
        &b,
        &with(Task::Road { route_id: RouteId::new("nowhere").unwrap(), start_um: 0, end_um: M, stops: vec![] }),
    );
    assert_only(&errors, "vehicles[1].task.route_id");

    let errors = compile_errors(&b, &with(Task::Road { route_id: RouteId::new("road").unwrap(), start_um: -1, end_um: 100 * M, stops: vec![] }));
    assert_only(&errors, "vehicles[1].task.start_um");
    let errors = compile_errors(&b, &with(road(0, 1_001, &[])));
    assert_only(&errors, "vehicles[1].task.end_um");
    let errors = compile_errors(&b, &with(road(100, 100, &[])));
    assert_only(&errors, "vehicles[1].task.end_um");

    // The route "far" lies outside the loaded terrain.
    let errors = compile_errors(
        &b,
        &with(Task::Road { route_id: RouteId::new("far").unwrap(), start_um: 0, end_um: 400 * M, stops: vec![] }),
    );
    assert_only(&errors, "vehicles[1].task.route_id");
    assert!(errors[0].message.contains("no terrain"), "{errors:?}");
}

#[test]
fn event_errors() {
    let b = base();
    for (start, end) in [(10, 10), (20, 10)] {
        let mut p = b.plan.clone();
        p.events = vec![outage("out-1", start, end)];
        assert_only(&compile_errors(&b, &p), "events[0].end_tick");
    }
    let mut p = b.plan.clone();
    p.events = vec![outage("same", 1, 5), outage("same", 7, 9)];
    assert_only(&compile_errors(&b, &p), "events[1].id");
    // Intervals beyond the run, or starting at tick 0, are fine.
    let mut p = b.plan.clone();
    p.events = vec![outage("a", 0, 5), outage("b", 90, 5_000)];
    RunManifest::compile(&b.world, &p, &b.registry).unwrap();
}

#[test]
fn every_problem_is_reported_at_once_in_plan_order() {
    let b = base();
    let mut p = b.plan.clone();
    p.tick_ms = 0;
    p.vehicles[0].task = air_task("loop", 0);
    p.vehicles[1].task = road_task(0, 1_000, &["ghost"]);
    p.events = vec![outage("e", 9, 3)];
    let fields: Vec<String> = compile_errors(&b, &p).into_iter().map(|e| e.field).collect();
    assert_eq!(fields, ["tick_ms", "vehicles[0].task.laps", "vehicles[1].task.stops[0]", "events[0].end_tick"]);
}

#[test]
fn plan_errors_display_as_field_and_message() {
    let e = PlanError::new("vehicles[1].task.stops[2]", "stop 'x' does not exist");
    assert_eq!(e.to_string(), "vehicles[1].task.stops[2]: stop 'x' does not exist");
}

// ---------------------------------------------------------------------------
// Manifest JSON
// ---------------------------------------------------------------------------

#[test]
fn manifest_json_round_trip_keeps_the_hash() {
    let b = base();
    let m = RunManifest::compile(&b.world, &b.plan, &b.registry).unwrap();
    let text = m.to_json_pretty();
    assert!(text.ends_with("}\n"));
    let back = RunManifest::from_json(&text).unwrap();
    assert_eq!(back, m);
    assert_eq!(back.manifest_hash(), m.manifest_hash());
    assert_eq!(m.manifest_hash().len(), 64);
    // Writing it again gives the same bytes.
    assert_eq!(back.to_json_pretty(), text);
    // A byte-order mark is tolerated.
    assert_eq!(RunManifest::from_json(&format!("\u{feff}{text}")).unwrap(), m);
    // The hash tracks content: the seed is part of the manifest.
    let mut other = b.plan.clone();
    other.seed += 1;
    assert_ne!(RunManifest::compile(&b.world, &other, &b.registry).unwrap().manifest_hash(), m.manifest_hash());
    other.seed -= 1;
    other.weather = Weather::Rain;
    assert_ne!(RunManifest::compile(&b.world, &other, &b.registry).unwrap().manifest_hash(), m.manifest_hash());
}

#[test]
fn manifest_json_rejects_what_is_not_consistent() {
    let b = base();
    let m = RunManifest::compile(&b.world, &b.plan, &b.registry).unwrap();
    let value = serde_json::to_value(&m).unwrap();
    let read = |v: &serde_json::Value| RunManifest::from_json(&v.to_string());

    assert!(RunManifest::from_json("{").unwrap_err().contains("not readable"));

    let mut v = value.clone();
    v["format_version"] = 2.into();
    assert!(read(&v).unwrap_err().contains("format 2"));

    let mut v = value.clone();
    v["surprise"] = 1.into();
    assert!(read(&v).is_err(), "unknown manifest fields are refused");

    // A profile edited without changing the hash it is stored under.
    let mut v = value.clone();
    let hash = v["profiles"].as_object().unwrap().keys().next().unwrap().clone();
    v["profiles"][&hash]["cruise_mm_per_s"] = 9_999.into();
    assert!(read(&v).unwrap_err().contains("hashes to"));

    // An event list that is not the plan's events in (start_tick, id) order.
    let mut p = b.plan.clone();
    p.events = vec![outage("a", 1, 2), outage("b", 5, 6)];
    let m2 = RunManifest::compile(&b.world, &p, &b.registry).unwrap();
    let mut v = serde_json::to_value(&m2).unwrap();
    v["events"].as_array_mut().unwrap().reverse();
    assert!(read(&v).unwrap_err().contains("ordered by (start_tick, id)"));

    // A resolved vehicle list that does not match the plan.
    let mut v = value.clone();
    v["vehicles"].as_array_mut().unwrap().pop();
    assert!(read(&v).unwrap_err().contains("resolved vehicles"));
}

#[test]
fn plan_json_round_trips_and_refuses_unknown_fields() {
    let b = base();
    let text = serde_json::to_string_pretty(&b.plan).unwrap();
    let back: RunPlan = serde_json::from_str(&text).unwrap();
    assert_eq!(back, b.plan);
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["vehicles"][0]["task"]["extra"] = 1.into();
    assert!(serde_json::from_value::<RunPlan>(v).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["extra"] = 1.into();
    assert!(serde_json::from_value::<RunPlan>(v).is_err());
    // The stationary task refuses extra fields too.
    assert!(serde_json::from_str::<Task>(r#"{"type":"stationary","x":1}"#).is_err());
    assert_eq!(serde_json::from_str::<Task>(r#"{"type":"stationary"}"#).unwrap(), Task::Stationary);
}
