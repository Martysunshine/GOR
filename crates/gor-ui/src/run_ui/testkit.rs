//! Fixtures for the run-UI tests: a world, profiles and runs built through the real `gor-sim`
//! and `gor-profiles` (the pattern is copied from `crates/gor-sim/tests/common/mod.rs`).
//!
//! The test world (frame: x east, y north, z up):
//!
//! * terrain: one 1.6 km chunk, 100 m cells, ground height `x / 100`;
//! * route `road`: (0,200) - (300,200) - (600,200) - (1000,200), segments `seg-a`, `seg-b`,
//!   `seg-c`; stops on `road`: `stop-0` at 0 m, `stop-z` at 100 m, `stop-1` at 200 m, `stop-2` at
//!   450 m, `stop-3` at 800 m;
//! * route `side`: (0,800) - (400,800) with `side-stop` at 100 m;
//! * air paths `loop` (closed, 40 m square) and `line` (open, 800 m).

use super::run_view::RunData;
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::*;
use gor_core::route::{RouteData, RouteSegment};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, Terrain};
use gor_core::world::{AirPathData, ExerciseKind, ExerciseRef, Stop, Waypoint, World, WorldData};
use gor_profiles::{OutageBehaviour, ProfileRegistry, VehicleProfile};
use gor_sim::{Engine, RunManifest, RunPlan, RunRecord, Task, TimedEvent, TimedEventKind, VehicleAssignment, Weather};
use std::sync::Arc;

pub const M: i64 = 1_000_000;

pub fn vid(s: &str) -> VehicleId {
    VehicleId::new(s).unwrap()
}
pub fn sid(s: &str) -> StopId {
    StopId::new(s).unwrap()
}

fn route_seg(id: &str, first: u32, last: u32) -> RouteSegment {
    RouteSegment { id: SegmentId::new(id).unwrap(), first_vertex: first, last_vertex: last }
}

fn stop(id: &str, route: &str, chainage_m: i64, dwell: u32) -> Stop {
    Stop {
        id: sid(id),
        name: format!("Stop {id}"),
        route_id: RouteId::new(route).unwrap(),
        chainage_um: chainage_m * M,
        dwell_ticks: dwell,
    }
}

/// The test world with the named segments closed, as revision `revision`.
pub fn world_rev(closed: &[&str], revision: Option<&str>) -> Arc<World> {
    let spec = ChunkSpec { cells_per_side: 16, cell_mm: 100_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 };
    let mut terrain = Terrain::new(spec).unwrap();
    let heights: Vec<i16> = (0..17).flat_map(|_row| (0..17).map(|i| 10 * i as i16)).collect();
    terrain.insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: heights }).unwrap();
    let wp = |x, y, z| Waypoint { pos: PosMm::from_m(x, y, z), stop_id: None, dwell_ticks: 0 };
    let data = WorldData {
        routes: vec![
            RouteData {
                id: RouteId::new("road").unwrap(),
                name: "Road".into(),
                vertices: vec![PointMm::from_m(0, 200), PointMm::from_m(300, 200), PointMm::from_m(600, 200), PointMm::from_m(1_000, 200)],
                segments: vec![route_seg("seg-a", 0, 1), route_seg("seg-b", 1, 2), route_seg("seg-c", 2, 3)],
            },
            RouteData {
                id: RouteId::new("side").unwrap(),
                name: "Side road".into(),
                vertices: vec![PointMm::from_m(0, 800), PointMm::from_m(400, 800)],
                segments: vec![route_seg("side-1", 0, 1)],
            },
        ],
        air_paths: vec![
            AirPathData {
                id: AirPathId::new("loop").unwrap(),
                name: "Loop".into(),
                waypoints: vec![wp(100, 100, 50), wp(140, 100, 50), wp(140, 140, 50), wp(100, 140, 50)],
                closed: true,
            },
            AirPathData {
                id: AirPathId::new("line").unwrap(),
                name: "Line".into(),
                waypoints: vec![wp(100, 100, 50), wp(900, 100, 50)],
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
        closed_segments: closed.iter().map(|s| SegmentId::new(*s).unwrap()).collect(),
    };
    let exercise = ExerciseRef {
        exercise_id: ExerciseId::new("test").unwrap(),
        base_hash: "0".repeat(64),
        revision_id: revision.map(|r| RevisionId::new(r).unwrap()),
    };
    Arc::new(World::from_parts(exercise, "Test Ridge".into(), ExerciseKind::Authored, terrain, data).unwrap())
}

/// The baseline test world.
pub fn world() -> Arc<World> {
    world_rev(&[], None)
}

/// Stationary equipment: 60 W idle draw, plenty of charge.
pub fn equipment(period: u32, buffer_limit: u32) -> VehicleProfile {
    let p = VehicleProfile {
        schema_version: 1,
        profile_id: ProfileId::new("test-equipment").unwrap(),
        display_name: "Test equipment".into(),
        motion: MotionKind::GroundRoad,
        cruise_mm_per_s: 1_000,
        battery_mwh: 10_000,
        active_draw_mw: 100_000,
        idle_draw_mw: 60_000,
        on_service_outage: OutageBehaviour::BufferObservations,
        observation_period_ticks: period,
        buffer_limit,
        provenance: "test fixture".into(),
    };
    p.validate().unwrap();
    p
}

pub fn camera() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(0)
}

pub fn rover() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(1)
}

pub fn outage(id: &str, start_tick: u64, end_tick: u64) -> TimedEvent {
    TimedEvent { id: EventId::new(id).unwrap(), kind: TimedEventKind::TelemetryOutage, start_tick, end_tick }
}

pub fn assignment(
    registry: &mut ProfileRegistry,
    profile: &VehicleProfile,
    vehicle: &str,
    depart: Option<u64>,
    task: Task,
) -> VehicleAssignment {
    let version = registry.add(profile.clone());
    VehicleAssignment {
        vehicle_id: vid(vehicle),
        name: format!("Vehicle {vehicle}"),
        profile_id: profile.profile_id.clone(),
        profile_hash: version.hash,
        depart_tick: depart,
        task,
    }
}

pub fn plan(world: &World, duration: u64, vehicles: Vec<VehicleAssignment>, events: Vec<TimedEvent>) -> RunPlan {
    RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("test-plan").unwrap(),
        title: "Test plan".into(),
        exercise: world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: duration,
        seed: 42,
        weather: Weather::Clear,
        vehicles,
        events,
    }
}

/// Compile a plan and run it to the end, like the host does.
pub fn run_to_end(world: &Arc<World>, registry: &ProfileRegistry, plan: &RunPlan) -> Engine {
    let manifest = RunManifest::compile(world, plan, registry).unwrap_or_else(|e| panic!("plan does not compile: {e:?}"));
    let mut engine = Engine::new(Arc::clone(world), manifest).unwrap();
    engine.run_to_end();
    engine
}

pub fn data_of(engine: &Engine) -> RunData {
    RunData::new(RunRecord::from_engine(engine))
}

/// F1 of `docs/TICK_SEMANTICS.md`: stationary equipment, period 5, buffer 2, outage `[10, 25)`,
/// 25 ticks. Captured 0, 5, 10, 15, 20, 25; delivered 0 and 5 at once, 10 and 15 at 25, 20 lost,
/// 25 at once.
pub fn f1_data() -> RunData {
    let w = world();
    let mut registry = ProfileRegistry::new();
    let eq = assignment(&mut registry, &equipment(5, 2), "eq-1", None, Task::Stationary);
    let p = plan(&w, 25, vec![eq], vec![outage("outage-1", 10, 25)]);
    data_of(&run_to_end(&w, &registry, &p))
}

/// A busy run: a rover on `road` (with `seg-c` closed, so it blocks), a pausing camera on `line`,
/// equipment, and an outage `[20, 45)`. 200 ticks.
pub fn busy_data() -> RunData {
    let w = world_rev(&["seg-c"], Some("after-storm"));
    let mut registry = ProfileRegistry::new();
    let rover_task = Task::Road {
        route_id: RouteId::new("road").unwrap(),
        start_um: 0,
        end_um: 1_000 * M,
        stops: vec![sid("stop-0"), sid("stop-1"), sid("stop-2"), sid("stop-3")],
    };
    let r = assignment(&mut registry, &rover(), "rover-1", Some(3), rover_task);
    let mut pausing = camera().duplicate(ProfileId::new("ridge-camera-pause").unwrap(), "Ridge camera (pause)");
    pausing.on_service_outage = OutageBehaviour::PauseUntilRestored;
    let c = assignment(&mut registry, &pausing, "cam-1", Some(0), Task::AirPath { path_id: AirPathId::new("line").unwrap(), laps: 1 });
    let e = assignment(&mut registry, &equipment(10, 3), "eq-1", None, Task::Stationary);
    let p = plan(&w, 200, vec![r, c, e], vec![outage("outage-1", 20, 45)]);
    data_of(&run_to_end(&w, &registry, &p))
}

/// A harness builder at `size` with the theme applied and a panic on any glyph no font can draw.
pub fn builder<S>(size: egui::Vec2) -> egui_kittest::HarnessBuilder<S> {
    egui_kittest::Harness::builder().with_size(size).with_context_setup(|ctx| {
        crate::theme::apply(ctx);
        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Panic);
    })
}
