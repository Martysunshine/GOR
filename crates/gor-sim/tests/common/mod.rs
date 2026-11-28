//! Shared fixtures for the gor-sim integration tests.
//!
//! gor-core's own test helpers are private, so the worlds are built here with
//! `World::from_parts`. Distances are metres unless a name says otherwise.
//!
//! The test world (frame: x east, y north, z up):
//!
//! * terrain: one 1.6 km chunk, 100 m cells, ground height `x / 100` (1 m of
//!   height per 100 m east), so `z_mm = x_mm / 100`;
//! * route `road`: (0,200) - (300,200) - (600,200) - (1000,200), segments
//!   `seg-a` [0,300), `seg-b` [300,600), `seg-c` [600,1000];
//! * route `side`: (0,800) - (400,800), segment `side-1`;
//! * route `far`: (2000,200) - (2400,200), segment `far-1`, outside the terrain;
//! * stops on `road`: `stop-0` at 0 m (dwell 2), `stop-z` at 100 m (dwell 0),
//!   `stop-1` at 200 m (dwell 3), `stop-2` at 450 m (dwell 2), `stop-3` at
//!   800 m (dwell 4); on `side`: `side-stop` at 100 m (dwell 1);
//! * air path `loop`: closed square of 40 m sides at 50 m height, 160 m long;
//! * air path `line`: open, (100,100,50) to (900,100,50), 800 m.

#![allow(dead_code)]

use gor_core::event::Event;
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::*;
use gor_core::route::{RouteData, RouteSegment};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, Terrain};
use gor_core::world::{AirPathData, ExerciseKind, ExerciseRef, Stop, Waypoint, World, WorldData};
use gor_profiles::{OutageBehaviour, ProfileRegistry, VehicleProfile};
use gor_sim::{Engine, RunManifest, RunPlan, Task, TimedEvent, TimedEventKind, VehicleAssignment, Weather};
use std::sync::Arc;

/// Micrometres per metre.
pub const M: i64 = 1_000_000;

// ---------------------------------------------------------------------------
// A fixed-seed generator (SplitMix64), for tests only.
// ---------------------------------------------------------------------------

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A value in `0..n` (`n > 0`).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
    /// A value in `lo..=hi`.
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    pub fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.below(denominator) < numerator
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

// ---------------------------------------------------------------------------
// Ids and the world
// ---------------------------------------------------------------------------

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
    RouteSegment { id: seg(id), first_vertex: first, last_vertex: last }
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

pub fn exercise_ref() -> ExerciseRef {
    ExerciseRef { exercise_id: ExerciseId::new("test").unwrap(), base_hash: "0".repeat(64), revision_id: None }
}

/// The test world with the named segments closed.
pub fn world(closed: &[&str]) -> Arc<World> {
    let spec = ChunkSpec { cells_per_side: 16, cell_mm: 100_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 };
    let mut terrain = Terrain::new(spec).unwrap();
    let heights: Vec<i16> = (0..17).flat_map(|_row| (0..17).map(|i| 10 * i as i16)).collect();
    terrain.insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: heights }).unwrap();
    let data = WorldData {
        routes: vec![
            RouteData {
                id: RouteId::new("road").unwrap(),
                name: "Road".into(),
                vertices: vec![
                    PointMm::from_m(0, 200),
                    PointMm::from_m(300, 200),
                    PointMm::from_m(600, 200),
                    PointMm::from_m(1_000, 200),
                ],
                segments: vec![route_seg("seg-a", 0, 1), route_seg("seg-b", 1, 2), route_seg("seg-c", 2, 3)],
            },
            RouteData {
                id: RouteId::new("side").unwrap(),
                name: "Side road".into(),
                vertices: vec![PointMm::from_m(0, 800), PointMm::from_m(400, 800)],
                segments: vec![route_seg("side-1", 0, 1)],
            },
            // Outside the loaded terrain chunk (which ends at 1600 m).
            RouteData {
                id: RouteId::new("far").unwrap(),
                name: "Far road".into(),
                vertices: vec![PointMm::from_m(2_000, 200), PointMm::from_m(2_400, 200)],
                segments: vec![route_seg("far-1", 0, 1)],
            },
        ],
        air_paths: vec![
            AirPathData {
                id: AirPathId::new("loop").unwrap(),
                name: "Loop".into(),
                waypoints: vec![
                    Waypoint { pos: PosMm::from_m(100, 100, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(140, 100, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(140, 140, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(100, 140, 50), stop_id: None, dwell_ticks: 0 },
                ],
                closed: true,
            },
            AirPathData {
                id: AirPathId::new("line").unwrap(),
                name: "Line".into(),
                waypoints: vec![
                    Waypoint { pos: PosMm::from_m(100, 100, 50), stop_id: None, dwell_ticks: 0 },
                    Waypoint { pos: PosMm::from_m(900, 100, 50), stop_id: None, dwell_ticks: 0 },
                ],
                closed: false,
            },
        ],
        entities: vec![],
        stops: vec![
            stop("stop-0", "road", 0, 2),
            stop("stop-z", "road", 100, 0),
            stop("stop-1", "road", 200, 3),
            stop("stop-2", "road", 450, 2),
            stop("stop-3", "road", 800, 4),
            stop("side-stop", "side", 100, 1),
        ],
        landmarks: vec![],
        closed_segments: closed.iter().map(|s| seg(s)).collect(),
    };
    Arc::new(World::from_parts(exercise_ref(), "Test".into(), ExerciseKind::Authored, terrain, data).unwrap())
}

/// A position on the road at `chainage_m`, on the terrain.
pub fn road_pos(chainage_m: i64) -> PosMm {
    // Ground height is x / 100 millimetres for x in millimetres.
    let x_mm = chainage_m * 1_000;
    PosMm::new(x_mm, 200_000, x_mm / 100)
}

// ---------------------------------------------------------------------------
// Profiles and plans
// ---------------------------------------------------------------------------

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

/// Stationary equipment: idle draw 60 W, plenty of charge.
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

pub fn camera() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(0)
}

pub fn rover() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(1)
}

/// `camera()` with the outage behaviour switched to pause-until-restored.
pub fn camera_pausing() -> VehicleProfile {
    let mut p = camera().duplicate(ProfileId::new("ridge-camera-pause").unwrap(), "Ridge camera (pause on outage)");
    p.on_service_outage = OutageBehaviour::PauseUntilRestored;
    p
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
    Task::AirPath { path_id: AirPathId::new(path).unwrap(), laps }
}

pub fn outage(id: &str, start_tick: u64, end_tick: u64) -> TimedEvent {
    TimedEvent { id: EventId::new(id).unwrap(), kind: TimedEventKind::TelemetryOutage, start_tick, end_tick }
}

pub fn plan(world: &World, duration_ticks: u64, vehicles: Vec<VehicleAssignment>, events: Vec<TimedEvent>) -> RunPlan {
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
    RunManifest::compile(world, plan, registry).unwrap_or_else(|errors| panic!("plan does not compile: {errors:?}"))
}

pub fn engine(world: &Arc<World>, registry: &ProfileRegistry, plan: &RunPlan) -> Engine {
    Engine::new(Arc::clone(world), compile(world, registry, plan)).unwrap()
}

/// Build and run to the end: one vehicle, optional outages.
pub fn run_one(
    world: &Arc<World>,
    profile: &VehicleProfile,
    depart_tick: Option<u64>,
    task: Task,
    duration: u64,
    events: Vec<TimedEvent>,
) -> Engine {
    let mut registry = ProfileRegistry::new();
    let vehicle = assign(&mut registry, profile, "veh", depart_tick, task);
    let plan = plan(world, duration, vec![vehicle], events);
    let mut e = engine(world, &registry, &plan);
    e.run_to_end();
    e
}

// ---------------------------------------------------------------------------
// Reading results
// ---------------------------------------------------------------------------

/// One line per event: `tick kind entity reason [stop=] [seg=] [obs=] [cap=]
/// [del=] [src=] [delay=]`. Progress and energy are asserted separately.
pub fn render(e: &Event) -> String {
    let mut s = format!("{} {} {} {}", e.tick, e.kind.key(), e.entity, e.reason.key());
    if let Some(v) = &e.stop_id {
        s += &format!(" stop={v}");
    }
    if let Some(v) = &e.segment_id {
        s += &format!(" seg={v}");
    }
    if let Some(v) = &e.observation_id {
        s += &format!(" obs={v}");
    }
    if let Some(v) = e.capture_tick {
        s += &format!(" cap={v}");
    }
    if let Some(v) = e.delivery_tick {
        s += &format!(" del={v}");
    }
    if let Some(v) = &e.source_event_id {
        s += &format!(" src={v}");
    }
    if let Some(v) = e.delay_ticks {
        s += &format!(" delay={v}");
    }
    s
}

pub fn lines(engine: &Engine) -> Vec<String> {
    engine.events().events().iter().map(render).collect()
}

/// The rendered events of one entity (a vehicle ID, `run` or `service:telemetry`).
pub fn lines_of(engine: &Engine, entity: &str) -> Vec<String> {
    engine.events().events().iter().filter(|e| e.entity == entity).map(render).collect()
}

/// The rendered events whose kind starts with `prefix` (e.g. `vehicle.`).
pub fn lines_of_kind(engine: &Engine, prefix: &str) -> Vec<String> {
    engine.events().events().iter().filter(|e| e.kind.key().starts_with(prefix)).map(render).collect()
}

/// Compare an event sequence with a hand-derived one, line by line.
#[track_caller]
pub fn assert_lines(actual: &[String], expected: &[&str]) {
    let want: Vec<String> = expected.iter().map(|s| (*s).to_string()).collect();
    assert_eq!(actual.join("\n"), want.join("\n"));
}

pub fn vehicle_at(engine: &Engine, tick: u64, id: &str) -> gor_core::snapshot::VehicleState {
    engine.recording()[tick as usize].vehicle(&vid(id)).unwrap().clone()
}

// ---------------------------------------------------------------------------
// A busy multi-vehicle manifest
// ---------------------------------------------------------------------------

/// A busy manifest: rover with stops (one inside a closure), a looping camera,
/// a pausing camera, equipment, two overlapping outages, rain.
pub fn busy_manifest() -> (Arc<World>, RunManifest) {
    let w = world(&["seg-c"]);
    let mut registry = ProfileRegistry::new();
    let rover = assign(&mut registry, &rover(), "rover-1", Some(3), road_task(0, 1_000, &["stop-0", "stop-1", "stop-2", "stop-3"]));
    let looper = assign(&mut registry, &camera(), "cam-loop", Some(0), air_task("loop", 3));
    let pauser = assign(&mut registry, &camera_pausing(), "cam-pause", Some(7), air_task("line", 1));
    let eq = assign(&mut registry, &equipment(4, 3), "eq-1", None, Task::Stationary);
    let mut p = plan(
        &w,
        400,
        vec![rover, looper, pauser, eq],
        vec![outage("out-a", 20, 45), outage("out-b", 40, 60), outage("out-c", 200, 230)],
    );
    p.weather = Weather::Rain;
    (Arc::clone(&w), compile(&w, &registry, &p))
}

