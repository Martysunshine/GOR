//! Shared fixtures for the unit and kittest tests.

use crate::playback::PlaybackStatus;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{AirPathId, EntityId, ExerciseId, LandmarkId, ProfileId, RouteId, SegmentId, StopId, VehicleId};
use gor_core::route::{RouteData, RouteSegment};
use gor_core::snapshot::{MotionKind, VehicleMode, VehicleState, WorldSnapshot};
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, SampleIx, Terrain};
use gor_core::world::{AirPathData, ExerciseKind, ExerciseRef, Landmark, Stop, Waypoint, World, WorldData};

/// 4 cells of 100 m per chunk side, 0.1 m height increment, fixed range -100 m..1000 m.
pub fn fixture_spec() -> ChunkSpec {
    ChunkSpec { cells_per_side: 4, cell_mm: 100_000, z_quantum_mm: 100, z_min_mm: -100_000, z_max_mm: 1_000_000 }
}

/// Stored height (quanta) of sample `(i, j)`: rises to the north-east.
pub fn fixture_height_q(i: i64, j: i64) -> i16 {
    (1_000 + 3 * i * i + 2 * j * j + i * j) as i16
}

/// 2 x 2 chunks covering 0..800 m in both directions.
pub fn fixture_terrain() -> Terrain {
    let spec = fixture_spec();
    let mut t = Terrain::new(spec).unwrap();
    for cx in 0..2 {
        for cy in 0..2 {
            let c = ChunkIx::new(cx, cy);
            let o = spec.chunk_origin_sample(c);
            let mut h = Vec::new();
            for lj in 0..=4 {
                for li in 0..=4 {
                    h.push(fixture_height_q(o.i + li, o.j + lj));
                }
            }
            t.insert_chunk(c, Chunk { heights_q: h }).unwrap();
        }
    }
    t.verify_seams().unwrap();
    t
}

fn seg(id: &str, a: u32, b: u32) -> RouteSegment {
    RouteSegment { id: SegmentId::new(id).unwrap(), first_vertex: a, last_vertex: b }
}

/// The fixture world:
/// * road `road` through (50,150) (250,150) (450,150) (650,250) (750,250) m with
///   segments `seg-0` (vertices 0..1), `seg-1` (1..2) and `seg-2` (2..4, **closed**);
/// * stop `valley-yard` at chainage 300 m = (350, 150) m;
/// * landmarks `mast-hill` on sample (6, 6) = (600, 600) m and `low-valley` on (1, 4) = (100, 400) m;
/// * a standing tower at (300, 500) m, a fallen tower at (500, 450) m lying north,
///   a building at (200, 300) m;
/// * a closed square air path `loop` at 150 m.
pub fn fixture_world() -> World {
    let data = WorldData {
        routes: vec![RouteData {
            id: RouteId::new("road").unwrap(),
            name: "Ridge Road".into(),
            vertices: vec![
                PointMm::from_m(50, 150),
                PointMm::from_m(250, 150),
                PointMm::from_m(450, 150),
                PointMm::from_m(650, 250),
                PointMm::from_m(750, 250),
            ],
            segments: vec![seg("seg-0", 0, 1), seg("seg-1", 1, 2), seg("seg-2", 2, 4)],
        }],
        air_paths: vec![AirPathData {
            id: AirPathId::new("loop").unwrap(),
            name: "Survey loop".into(),
            waypoints: vec![
                Waypoint { pos: PosMm::from_m(100, 100, 150), stop_id: None, dwell_ticks: 0 },
                Waypoint { pos: PosMm::from_m(700, 100, 150), stop_id: None, dwell_ticks: 0 },
                Waypoint { pos: PosMm::from_m(700, 700, 150), stop_id: None, dwell_ticks: 0 },
                Waypoint { pos: PosMm::from_m(100, 700, 150), stop_id: None, dwell_ticks: 0 },
            ],
            closed: true,
        }],
        entities: vec![
            Entity {
                id: EntityId::new("tower-1").unwrap(),
                kind: EntityKind::UtilityTower,
                name: "Yard tower".into(),
                pos: PointMm::from_m(300, 500),
                yaw_mdeg: 0,
                shape: Shape::Mast { height_mm: 30_000, radius_mm: 400 },
                status: EntityStatus::Standing,
            },
            Entity {
                id: EntityId::new("tower-2").unwrap(),
                kind: EntityKind::UtilityTower,
                name: "Fallen tower".into(),
                pos: PointMm::from_m(500, 450),
                yaw_mdeg: 90_000,
                shape: Shape::Mast { height_mm: 30_000, radius_mm: 400 },
                status: EntityStatus::Fallen,
            },
            Entity {
                id: EntityId::new("building-1").unwrap(),
                kind: EntityKind::Building,
                name: "Vacant house".into(),
                pos: PointMm::from_m(200, 300),
                yaw_mdeg: 30_000,
                shape: Shape::Box { length_mm: 12_000, width_mm: 8_000, height_mm: 6_000 },
                status: EntityStatus::Damaged,
            },
        ],
        stops: vec![Stop {
            id: StopId::new("valley-yard").unwrap(),
            name: "Valley Yard".into(),
            route_id: RouteId::new("road").unwrap(),
            chainage_um: 300_000_000,
            dwell_ticks: 3,
        }],
        landmarks: vec![
            Landmark { id: LandmarkId::new("mast-hill").unwrap(), name: "Mast Hill".into(), sample: SampleIx::new(6, 6) },
            Landmark { id: LandmarkId::new("low-valley").unwrap(), name: "Low Valley".into(), sample: SampleIx::new(1, 4) },
        ],
        closed_segments: vec![SegmentId::new("seg-2").unwrap()],
    };
    World::from_parts(
        ExerciseRef { exercise_id: ExerciseId::new("ridge-road").unwrap(), base_hash: "ab".repeat(32), revision_id: None },
        "Ridge Road".into(),
        ExerciseKind::Authored,
        fixture_terrain(),
        data,
    )
    .unwrap()
}

/// Drone progress along `loop`: 400.257 m from (100, 100) heading east → x = 500.257 m.
pub const DRONE_PROGRESS_UM: i64 = 400_257_000;

/// A snapshot at tick 1 with `drone-1` on the air path and `rover-1` on the road at 100 m.
pub fn fixture_snapshot(world: &World) -> WorldSnapshot {
    let path = &world.air_paths[&AirPathId::new("loop").unwrap()];
    let route = &world.routes[&RouteId::new("road").unwrap()];
    let rover_xy = route.point_at(100_000_000);
    WorldSnapshot {
        exercise: world.exercise.clone(),
        world_hash: world.state_hash(),
        tick: 1,
        tick_ms: 1_000,
        service_available: true,
        vehicles: vec![
            VehicleState {
                id: VehicleId::new("drone-1").unwrap(),
                name: "Ridge camera".into(),
                motion: MotionKind::AerialWaypoints,
                profile_id: ProfileId::new("ridge-camera-v1").unwrap(),
                profile_hash: "0123456789abcdef".repeat(4),
                progress_um: DRONE_PROGRESS_UM,
                pos: path.point_at(DRONE_PROGRESS_UM),
                mode: VehicleMode::Moving,
                energy_uj: 90_000_000_000,
                capacity_uj: 180_000_000_000,
                buffered: 2,
                overflowed: 0,
                blocked_segment: None,
                at_stop: None,
            },
            VehicleState {
                id: VehicleId::new("rover-1").unwrap(),
                name: "Valley rover".into(),
                motion: MotionKind::GroundRoad,
                profile_id: ProfileId::new("valley-rover-v1").unwrap(),
                profile_hash: "fedcba9876543210".repeat(4),
                progress_um: 100_000_000,
                pos: rover_xy.with_z(world.ground_z_mm(rover_xy).unwrap()),
                mode: VehicleMode::Moving,
                energy_uj: 50_000_000_000,
                capacity_uj: 200_000_000_000,
                buffered: 0,
                overflowed: 1,
                blocked_segment: None,
                at_stop: None,
            },
        ],
    }
}

/// A run controller stand-in.
#[derive(Clone, Debug)]
pub struct FakePlayback {
    pub tick: u64,
    pub duration: u64,
    pub tick_ms: u32,
    pub paused: bool,
    pub finished: bool,
    pub tpf: u32,
}

impl FakePlayback {
    pub fn paused_at_1() -> Self {
        Self { tick: 1, duration: 900, tick_ms: 1_000, paused: true, finished: false, tpf: 1 }
    }
    pub fn running() -> Self {
        Self { paused: false, ..Self::paused_at_1() }
    }
}

impl PlaybackStatus for FakePlayback {
    fn tick(&self) -> u64 {
        self.tick
    }
    fn duration_ticks(&self) -> u64 {
        self.duration
    }
    fn tick_ms(&self) -> u32 {
        self.tick_ms
    }
    fn is_paused(&self) -> bool {
        self.paused
    }
    fn is_finished(&self) -> bool {
        self.finished
    }
    fn ticks_per_frame(&self) -> u32 {
        self.tpf
    }
}
