//! Shared fixtures: a small Ridge Road with a Valley Yard, revisions built from
//! it, and a tiny engine run. gor-core's and gor-scenario's own test helpers are
//! private, so the worlds are built here with `World::from_parts`.

#![allow(dead_code)]

use gor_core::canon::sha256_hex;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::*;
use gor_core::route::{RouteData, RouteSegment};
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, Terrain};
use gor_core::world::{AirPathData, ExerciseKind, ExerciseRef, Stop, Waypoint, World, WorldData};
use gor_profiles::{ProfileRegistry, VehicleProfile};
use gor_scenario::{Brush, EditCommand, Falloff, REVISION_SCHEMA_VERSION, Revision, plan_brush};
use gor_sim::{
    Engine, RunManifest, RunPlan, RunRecord, Task, TimedEvent, TimedEventKind, VehicleAssignment,
    Weather,
};
use gor_store::{FaultInjector, Store};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const EXERCISE: &str = "ridge-road";

pub fn base_hash() -> String {
    sha256_hex(b"ridge-road base pack")
}

/// A temp profile directory and a store open on it.
pub fn sandbox() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_with(dir.path().join("profile"), FaultInjector::none()).unwrap();
    (dir, store)
}

pub fn rid(s: &str) -> RevisionId {
    RevisionId::new(s).unwrap()
}
pub fn cid(s: &str) -> CommandId {
    CommandId::new(s).unwrap()
}
pub fn eid(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}
pub fn sid(s: &str) -> SegmentId {
    SegmentId::new(s).unwrap()
}

// ---------------------------------------------------------------------------
// The Ridge Road world and edits
// ---------------------------------------------------------------------------

const CELL_MM: i64 = 16_000;
const CELLS: i64 = 8;

fn spec() -> ChunkSpec {
    ChunkSpec {
        cells_per_side: CELLS as u32,
        cell_mm: CELL_MM,
        z_quantum_mm: 100,
        z_min_mm: -100_000,
        z_max_mm: 500_000,
    }
}

pub fn ridge_world() -> World {
    let spec = spec();
    let mut terrain = Terrain::new(spec).unwrap();
    for cx in 0..2 {
        let ix = ChunkIx::new(cx, 0);
        let o = spec.chunk_origin_sample(ix);
        let mut heights = Vec::new();
        for lj in 0..=CELLS {
            for li in 0..=CELLS {
                heights.push(200 + (((o.i + li) * 13 + (o.j + lj) * 7) % 25) as i16);
            }
        }
        terrain
            .insert_chunk(ix, Chunk { heights_q: heights })
            .unwrap();
    }
    let vertices: Vec<PointMm> = (0..=43)
        .map(|k| PointMm::new((-41_000 + 1_000 * k) * 1_000, 64_000))
        .collect();
    let segments: Vec<RouteSegment> = (0..43)
        .map(|k| RouteSegment {
            id: sid(&format!("seg-{k:03}")),
            first_vertex: k as u32,
            last_vertex: k as u32 + 1,
        })
        .collect();
    let entity = |id: &str, kind, name: &str, pos, shape, status| Entity {
        id: eid(id),
        kind,
        name: name.into(),
        pos,
        yaw_mdeg: 0,
        shape,
        status,
    };
    let data = WorldData {
        routes: vec![RouteData {
            id: RouteId::new("ridge-road").unwrap(),
            name: "Ridge Road".into(),
            vertices,
            segments,
        }],
        entities: vec![
            entity(
                "tower-valley-yard",
                EntityKind::UtilityTower,
                "Valley Yard tower",
                PointMm::from_m(100, 80),
                Shape::Mast {
                    height_mm: 30_000,
                    radius_mm: 400,
                },
                EntityStatus::Standing,
            ),
            entity(
                "vy-vacant-house",
                EntityKind::Building,
                "Vacant house",
                PointMm::from_m(160, 96),
                Shape::Box {
                    length_mm: 10_000,
                    width_mm: 8_000,
                    height_mm: 6_000,
                },
                EntityStatus::Intact,
            ),
        ],
        ..WorldData::default()
    };
    World::from_parts(
        ExerciseRef {
            exercise_id: ExerciseId::new(EXERCISE).unwrap(),
            base_hash: base_hash(),
            revision_id: None,
        },
        "Ridge Road / Baseline".into(),
        ExerciseKind::Authored,
        terrain,
        data,
    )
    .unwrap()
}

pub fn close(id: &str, segment: &str) -> EditCommand {
    EditCommand::CloseSegment {
        command_id: cid(id),
        segment_id: sid(segment),
    }
}

pub fn reopen(id: &str, segment: &str) -> EditCommand {
    EditCommand::ReopenSegment {
        command_id: cid(id),
        segment_id: sid(segment),
    }
}

pub fn debris(command: &str, entity: &str, pos: PointMm) -> EditCommand {
    EditCommand::AddEntity {
        command_id: cid(command),
        entity: Entity {
            id: eid(entity),
            kind: EntityKind::Debris,
            name: "Debris pile".into(),
            pos,
            yaw_mdeg: 0,
            shape: Shape::Pile {
                radius_mm: 2_000,
                height_mm: 1_500,
            },
            status: EntityStatus::Present,
        },
    }
}

/// The reference edits at Valley Yard: topple the tower, delete the vacant
/// house, add one debris pile, close the adjoining segment, raise a patch that
/// touches both chunks.
pub fn after_storm_commands(world: &World) -> Vec<EditCommand> {
    let patch = plan_brush(
        world,
        &Brush {
            command_id: cid("c-005"),
            center: PointMm::from_m(128, 64),
            radius_mm: 32_000,
            delta_mm: 1_500,
            falloff: Falloff::Smooth,
        },
    )
    .unwrap();
    vec![
        EditCommand::SetEntityStatus {
            command_id: cid("c-001"),
            entity_id: eid("tower-valley-yard"),
            status: EntityStatus::Fallen,
        },
        EditCommand::RemoveEntity {
            command_id: cid("c-002"),
            entity_id: eid("vy-vacant-house"),
        },
        debris("c-003", "debris-1", PointMm::from_m(110, 72)),
        close("c-004", "seg-041"),
        patch,
    ]
}

pub fn revision(
    id: &str,
    parent: Option<&str>,
    label: &str,
    commands: Vec<EditCommand>,
) -> Revision {
    Revision {
        schema_version: REVISION_SCHEMA_VERSION,
        revision_id: rid(id),
        parent: parent.map(rid),
        base_hash: base_hash(),
        label: label.into(),
        commands,
    }
}

/// The reference revision "After storm" (no parent: made from the baseline).
pub fn after_storm() -> Revision {
    revision(
        "after-storm",
        None,
        "After storm",
        after_storm_commands(&ridge_world()),
    )
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/legacy")
        .join(name)
}

pub fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn sha(path: &Path) -> String {
    sha256_hex(&read(path))
}

/// Every file under `dir` (relative, `/`-separated, sorted), temp files included.
pub fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.push(format!("{rel}/"));
                walk(root, &path, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

pub fn temps_in(dir: &Path) -> Vec<String> {
    tree(dir)
        .into_iter()
        .filter(|p| p.contains(".tmp-"))
        .collect()
}

// ---------------------------------------------------------------------------
// A tiny engine run (the pattern of gor-sim's own test fixtures)
// ---------------------------------------------------------------------------

const M: i64 = 1_000_000;

fn stop(id: &str, route: &str, chainage_m: i64, dwell: u32) -> Stop {
    Stop {
        id: StopId::new(id).unwrap(),
        name: id.to_string(),
        route_id: RouteId::new(route).unwrap(),
        chainage_um: chainage_m * M,
        dwell_ticks: dwell,
    }
}

/// One 1.6 km chunk, a three-segment road with two stops, and a closed-loop air path.
pub fn sim_world(closed: &[&str]) -> Arc<World> {
    let spec = ChunkSpec {
        cells_per_side: 16,
        cell_mm: 100_000,
        z_quantum_mm: 100,
        z_min_mm: -100_000,
        z_max_mm: 1_000_000,
    };
    let mut terrain = Terrain::new(spec).unwrap();
    let heights: Vec<i16> = (0..17)
        .flat_map(|_| (0..17).map(|i| 10 * i as i16))
        .collect();
    terrain
        .insert_chunk(ChunkIx::new(0, 0), Chunk { heights_q: heights })
        .unwrap();
    let seg = |id: &str, a, b| RouteSegment {
        id: sid(id),
        first_vertex: a,
        last_vertex: b,
    };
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
            segments: vec![seg("seg-a", 0, 1), seg("seg-b", 1, 2), seg("seg-c", 2, 3)],
        }],
        air_paths: vec![AirPathData {
            id: AirPathId::new("loop").unwrap(),
            name: "Loop".into(),
            waypoints: vec![
                Waypoint {
                    pos: PosMm::from_m(100, 100, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
                Waypoint {
                    pos: PosMm::from_m(140, 100, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
                Waypoint {
                    pos: PosMm::from_m(140, 140, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
                Waypoint {
                    pos: PosMm::from_m(100, 140, 50),
                    stop_id: None,
                    dwell_ticks: 0,
                },
            ],
            closed: true,
        }],
        entities: vec![],
        stops: vec![stop("stop-0", "road", 0, 2), stop("stop-1", "road", 200, 3)],
        landmarks: vec![],
        closed_segments: closed.iter().map(|s| sid(s)).collect(),
    };
    let exercise = ExerciseRef {
        exercise_id: ExerciseId::new("test").unwrap(),
        base_hash: "0".repeat(64),
        revision_id: None,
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

pub fn rover() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(1)
}

pub fn camera() -> VehicleProfile {
    gor_profiles::builtin_profiles().remove(0)
}

/// A finished 25-tick run: a rover inspecting two stops, a looping camera, one outage.
pub fn run_plan(world: &World, registry: &mut ProfileRegistry) -> RunPlan {
    let rover_version = registry.add(rover());
    let camera_version = registry.add(camera());
    let vid = |s: &str| VehicleId::new(s).unwrap();
    RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("storm-check").unwrap(),
        title: "Storm check".into(),
        exercise: world.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: 25,
        seed: 42,
        weather: Weather::Clear,
        vehicles: vec![
            VehicleAssignment {
                vehicle_id: vid("rover-1"),
                name: "Rover".into(),
                profile_id: rover().profile_id,
                profile_hash: rover_version.hash,
                depart_tick: Some(1),
                task: Task::Road {
                    route_id: RouteId::new("road").unwrap(),
                    start_um: 0,
                    end_um: 400 * M,
                    stops: vec![
                        StopId::new("stop-0").unwrap(),
                        StopId::new("stop-1").unwrap(),
                    ],
                },
            },
            VehicleAssignment {
                vehicle_id: vid("cam-1"),
                name: "Camera".into(),
                profile_id: camera().profile_id,
                profile_hash: camera_version.hash,
                depart_tick: Some(0),
                task: Task::AirPath {
                    path_id: AirPathId::new("loop").unwrap(),
                    laps: 1,
                },
            },
        ],
        events: vec![TimedEvent {
            id: EventId::new("outage-1").unwrap(),
            kind: TimedEventKind::TelemetryOutage,
            start_tick: 10,
            end_tick: 15,
        }],
    }
}

pub fn run_record_for(closed: &[&str], plan_title: &str) -> RunRecord {
    let world = sim_world(closed);
    let mut registry = ProfileRegistry::new();
    let mut plan = run_plan(&world, &mut registry);
    plan.title = plan_title.into();
    let manifest = RunManifest::compile(&world, &plan, &registry)
        .unwrap_or_else(|e| panic!("plan does not compile: {e:?}"));
    let mut engine = Engine::new(Arc::clone(&world), manifest).unwrap();
    engine.run_to_end();
    RunRecord::from_engine(&engine)
}

pub fn run_record() -> RunRecord {
    run_record_for(&[], "Storm check")
}
