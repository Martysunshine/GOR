//! Fixtures for the gor-analysis tests, built through `gor-sim` itself. The
//! pattern is copied from `crates/gor-sim/tests/common/mod.rs`.
//!
//! The test world (frame: x east, y north, z up):
//!
//! * terrain: one 1.6 km chunk, 100 m cells, ground height `x / 100` (so
//!   `z_mm = x_mm / 100`);
//! * route `road`: (0,200) - (300,200) - (600,200) - (1000,200), segments
//!   `seg-a` [0,300), `seg-b` [300,600), `seg-c` [600,1000];
//! * stops on `road`: `stop-0` at 0 m (dwell 2), `stop-z` at 100 m (dwell 0),
//!   `stop-1` at 200 m (dwell 3), `stop-2` at 450 m (dwell 2), `stop-3` at
//!   800 m (dwell 4);
//! * air path `line`: open, (100,100,50) to (900,100,50), 800 m.

#![allow(dead_code)]

use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::*;
use gor_core::route::{RouteData, RouteSegment};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, Terrain};
use gor_core::world::{AirPathData, ExerciseKind, ExerciseRef, Stop, Waypoint, World, WorldData};
use gor_profiles::{OutageBehaviour, ProfileRegistry, VehicleProfile};
use gor_sim::{
    Engine, RunManifest, RunPlan, RunRecord, Task, TimedEvent, TimedEventKind, VehicleAssignment,
    Weather,
};
use std::sync::Arc;

/// Micrometres per metre.
pub const M: i64 = 1_000_000;

pub fn vid(s: &str) -> VehicleId {
    VehicleId::new(s).unwrap()
}
pub fn sid(s: &str) -> StopId {
    StopId::new(s).unwrap()
}
pub fn seg(s: &str) -> SegmentId {
    SegmentId::new(s).unwrap()
}

fn route_seg(id: &str, first: u32, last: u32) -> RouteSegment {
    RouteSegment {
        id: seg(id),
        first_vertex: first,
        last_vertex: last,
    }
}

fn stop(id: &str, route: &str, chainage_m: i64, dwell: u32) -> Stop {
    Stop {
        id: sid(id),
        name: id.to_string(),
        route_id: RouteId::new(route).unwrap(),
        chainage_um: chainage_m * M,
        dwell_ticks: dwell,
    }
}

/// The test world with the named segments closed, recorded as `revision`.
pub fn world(closed: &[&str], revision: Option<&str>) -> Arc<World> {
    let exercise = ExerciseRef {
        exercise_id: ExerciseId::new("test").unwrap(),
        base_hash: "0".repeat(64),
        revision_id: revision.map(|r| RevisionId::new(r).unwrap()),
    };
    let spec = ChunkSpec {
        cells_per_side: 16,
        cell_mm: 100_000,
        z_quantum_mm: 100,
        z_min_mm: -100_000,
        z_max_mm: 1_000_000,
    };
    let mut terrain = Terrain::new(spec).unwrap();
    let heights: Vec<i16> = (0..17)
        .flat_map(|_row| (0..17).map(|i| 10 * i as i16))
        .collect();
    terrain
        .insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: heights })
        .unwrap();
    let data = WorldData {
        routes: vec![RouteData {
            id: RouteId::new("road").unwrap(),
            name: "Road".into(),
            vertices: vec![
                PointMm::from_m(0, 200),
                PointMm::from_m(300, 200),
                PointMm::from_m(600, 200),
                PointMm::from_m(1_000, 200),
            ],
            segments: vec![
                route_seg("seg-a", 0, 1),
                route_seg("seg-b", 1, 2),
                route_seg("seg-c", 2, 3),
            ],
        }],
        air_paths: vec![AirPathData {
            id: AirPathId::new("line").unwrap(),
            name: "Line".into(),
            waypoints: vec![
                Waypoint {
                    pos: PosMm::from_m(100, 100, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
                Waypoint {
                    pos: PosMm::from_m(900, 100, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
            ],
            closed: false,
        }],
        entities: vec![],
        stops: vec![
            stop("stop-0", "road", 0, 2),
            stop("stop-z", "road", 100, 0),
            stop("stop-1", "road", 200, 3),
            stop("stop-2", "road", 450, 2),
            stop("stop-3", "road", 800, 4),
        ],
        landmarks: vec![],
        closed_segments: closed.iter().map(|s| seg(s)).collect(),
    };
    Arc::new(
        World::from_parts(
            exercise,
            "Test".into(),
            ExerciseKind::Authored,
            terrain,
            data,
        )
        .unwrap(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn profile(
    id: &str,
    motion: MotionKind,
    cruise_mm_per_s: i64,
    battery_mwh: i64,
    active_draw_mw: i64,
    idle_draw_mw: i64,
    behaviour: OutageBehaviour,
    period: u32,
    buffer_limit: u32,
) -> VehicleProfile {
    let p = VehicleProfile {
        schema_version: 1,
        profile_id: ProfileId::new(id).unwrap(),
        display_name: format!("Test profile {id}"),
        motion,
        cruise_mm_per_s,
        battery_mwh,
        active_draw_mw,
        idle_draw_mw,
        on_service_outage: behaviour,
        observation_period_ticks: period,
        buffer_limit,
        provenance: "test fixture".into(),
    };
    p.validate().unwrap();
    p
}

/// Stationary equipment: 10 Wh, idle draw 60 W.
pub fn equipment(period: u32, buffer_limit: u32) -> VehicleProfile {
    profile(
        "test-equipment",
        MotionKind::GroundRoad,
        1_000,
        10_000,
        100_000,
        60_000,
        OutageBehaviour::BufferObservations,
        period,
        buffer_limit,
    )
}

/// The built-in drone: 120 Wh, 8 m/s, 160 W active, 40 W idle, period 5, buffer 20.
pub fn camera() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(0)
}

/// The built-in rover: 900 Wh, 6 m/s, 350 W active, 60 W idle, period 10, buffer 50.
pub fn rover() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(1)
}

pub fn assign(
    registry: &mut ProfileRegistry,
    profile: &VehicleProfile,
    vehicle: &str,
    depart_tick: Option<u64>,
    task: Task,
) -> VehicleAssignment {
    let version = registry.add(profile.clone());
    VehicleAssignment {
        vehicle_id: vid(vehicle),
        name: format!("Vehicle {vehicle}"),
        profile_id: profile.profile_id.clone(),
        profile_hash: version.hash,
        depart_tick,
        task,
    }
}

pub fn road_task(start_m: i64, end_m: i64, stops: &[&str]) -> Task {
    Task::Road {
        route_id: RouteId::new("road").unwrap(),
        start_um: start_m * M,
        end_um: end_m * M,
        stops: stops.iter().map(|s| sid(s)).collect(),
    }
}

pub fn air_task(path: &str, laps: u32) -> Task {
    Task::AirPath {
        path_id: AirPathId::new(path).unwrap(),
        laps,
    }
}

pub fn outage(id: &str, start_tick: u64, end_tick: u64) -> TimedEvent {
    TimedEvent {
        id: EventId::new(id).unwrap(),
        kind: TimedEventKind::TelemetryOutage,
        start_tick,
        end_tick,
    }
}

pub fn plan(
    world: &World,
    duration_ticks: u64,
    vehicles: Vec<VehicleAssignment>,
    events: Vec<TimedEvent>,
) -> RunPlan {
    RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("test-plan").unwrap(),
        title: "Test plan".into(),
        exercise: world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks,
        seed: 42,
        weather: Weather::Clear,
        vehicles,
        events,
    }
}

pub fn compile(world: &World, registry: &ProfileRegistry, plan: &RunPlan) -> RunManifest {
    RunManifest::compile(world, plan, registry)
        .unwrap_or_else(|errors| panic!("plan does not compile: {errors:?}"))
}

pub fn engine(world: &Arc<World>, registry: &ProfileRegistry, plan: &RunPlan) -> Engine {
    Engine::new(Arc::clone(world), compile(world, registry, plan)).unwrap()
}

/// Run `plan` to its end and record it.
pub fn record_of(world: &Arc<World>, registry: &ProfileRegistry, plan: &RunPlan) -> RunRecord {
    let mut e = engine(world, registry, plan);
    e.run_to_end();
    let record = RunRecord::from_engine(&e);
    record
        .validate()
        .expect("an engine record is internally consistent");
    record
}

/// Run `plan` for `ticks` ticks, then stop early.
pub fn truncated_record_of(
    world: &Arc<World>,
    registry: &ProfileRegistry,
    plan: &RunPlan,
    ticks: u64,
) -> RunRecord {
    let mut e = engine(world, registry, plan);
    while e.tick() < ticks {
        e.advance().unwrap();
    }
    e.stop_early();
    let record = RunRecord::from_engine(&e);
    record
        .validate()
        .expect("an engine record is internally consistent");
    record
}

/// F1: stationary equipment (idle 60 W, 10 Wh), period 5, buffer limit 2,
/// outage `[10, 25)`, duration 25.
pub fn f1_record() -> RunRecord {
    let w = world(&[], None);
    let mut registry = ProfileRegistry::new();
    let eq = assign(
        &mut registry,
        &equipment(5, 2),
        "eq-1",
        None,
        Task::Stationary,
    );
    record_of(
        &w,
        &registry,
        &plan(&w, 25, vec![eq], vec![outage("outage-1", 10, 25)]),
    )
}

/// F3: the rover on a world with `closed` segments closed, recorded as `revision`.
pub fn rover_record(closed: &[&str], revision: Option<&str>) -> RunRecord {
    let w = world(closed, revision);
    let mut registry = ProfileRegistry::new();
    let r = assign(
        &mut registry,
        &rover(),
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    record_of(&w, &registry, &plan(&w, 200, vec![r], vec![]))
}

/// The combined demonstration scenario: rover (F3 stops) plus the drone flying
/// the 800 m `line` at 8 m/s from tick 0 (buffering, period 5), with the
/// telemetry outage `[60, 80)`, over 200 ticks. `closed` segments are closed
/// in the world; `revision` is recorded in the plan.
pub fn combined_record(closed: &[&str], revision: Option<&str>) -> RunRecord {
    let w = world(closed, revision);
    let mut registry = ProfileRegistry::new();
    let r = assign(
        &mut registry,
        &rover(),
        "rover-1",
        Some(0),
        road_task(0, 1_000, &["stop-1", "stop-2", "stop-3"]),
    );
    let d = assign(
        &mut registry,
        &camera(),
        "drone-1",
        Some(0),
        air_task("line", 1),
    );
    record_of(
        &w,
        &registry,
        &plan(&w, 200, vec![r, d], vec![outage("outage-1", 60, 80)]),
    )
}

pub fn event_seq(record: &RunRecord, tick: u64, kind: &str, entity: &str) -> u64 {
    let hits: Vec<u64> = record
        .events
        .iter()
        .filter(|e| e.tick == tick && e.kind.key() == kind && e.entity == entity)
        .map(|e| e.seq)
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "expected exactly one {kind} for {entity} at tick {tick}, found {hits:?}"
    );
    hits[0]
}
