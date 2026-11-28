//! Synthetic worlds and neighbourhoods shared by the integration tests.
#![allow(dead_code)]

use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::ids::{EntityId, ExerciseId, RouteId, SegmentId};
use gor_core::route::{RouteData, RouteSegment};
use gor_core::scene3d::{RoutePolyline, SceneNeighbourhood, VehicleBody};
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, HeightPatch, SampleIx, Terrain};
use gor_core::world::{ExerciseKind, ExerciseRef, World, WorldData};

pub const CELL_MM: i64 = 16_000;
pub const QUANTUM_MM: i64 = 100;
pub const Z_MIN_MM: i64 = -100_000;
pub const Z_MAX_MM: i64 = 400_000;

pub fn chunk_spec() -> ChunkSpec {
    ChunkSpec {
        cells_per_side: 16,
        cell_mm: CELL_MM,
        z_quantum_mm: QUANTUM_MM,
        z_min_mm: Z_MIN_MM,
        z_max_mm: Z_MAX_MM,
    }
}

/// SplitMix64: a tiny deterministic generator (no dependency, same numbers everywhere).
pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as i64
    }
}

/// A gentle rolling base with a hill 64 m north-east and a valley 64 m south-west of `(cx, cy)`
/// (metres). Smooth enough that a triangulated cell differs from a bilinear one by less than one
/// stored height increment (0.1 m).
pub fn ridge_m(x_m: f64, y_m: f64, cx: f64, cy: f64) -> f64 {
    let g = |x0: f64, y0: f64, s: f64| {
        (-((x_m - x0).powi(2) + (y_m - y0).powi(2)) / (2.0 * s * s)).exp()
    };
    30.0 + 3.0 * ((x_m - cx) / 70.0).sin() * ((y_m - cy) / 90.0).cos()
        + 24.0 * g(cx + 64.0, cy + 64.0, 110.0)
        - 12.0 * g(cx - 64.0, cy - 64.0, 110.0)
}

/// Height in 0.1 m quanta of the lattice sample `(i, j)` for a world whose hill and valley are
/// centred on lattice sample `(ci, cj)`.
pub fn ridge_q(i: i64, j: i64, ci: i64, cj: i64) -> i16 {
    let m = |v: i64| (v * CELL_MM) as f64 / 1000.0;
    (ridge_m(m(i), m(j), m(ci), m(cj)) * 10.0).round() as i16
}

/// A patch of `cols x rows` samples whose south-west sample is `origin`.
pub fn patch_with(
    origin: SampleIx,
    cols: u32,
    rows: u32,
    f: impl Fn(i64, i64) -> i16,
) -> HeightPatch {
    let mut heights_q = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            heights_q.push(f(origin.i + i64::from(c), origin.j + i64::from(r)));
        }
    }
    HeightPatch {
        origin,
        cols,
        rows,
        heights_q,
    }
}

/// Middle sample of a patch as an exercise-wide point: the scene origin `neighbourhood_for` picks.
pub fn middle_of(p: &HeightPatch) -> PointMm {
    PointMm::new(
        (p.origin.i + i64::from(p.cols / 2)) * CELL_MM,
        (p.origin.j + i64::from(p.rows / 2)) * CELL_MM,
    )
}

/// A neighbourhood around a hill/valley patch with the given entities.
pub fn neighbourhood(
    origin: SampleIx,
    cols: u32,
    rows: u32,
    entities: Vec<Entity>,
) -> SceneNeighbourhood {
    let (ci, cj) = (
        origin.i + i64::from(cols / 2),
        origin.j + i64::from(rows / 2),
    );
    let terrain = patch_with(origin, cols, rows, |i, j| ridge_q(i, j, ci, cj));
    SceneNeighbourhood {
        revision: 7,
        origin: middle_of(&terrain),
        cell_mm: CELL_MM,
        z_quantum_mm: QUANTUM_MM,
        z_min_mm: Z_MIN_MM,
        z_max_mm: Z_MAX_MM,
        terrain,
        entities,
        routes: Vec::new(),
        vehicles: Vec::new(),
    }
}

pub fn entity(
    id: &str,
    kind: EntityKind,
    pos: PointMm,
    yaw_mdeg: i32,
    shape: Shape,
    status: EntityStatus,
) -> Entity {
    Entity {
        id: EntityId::new(id).unwrap(),
        kind,
        name: String::new(),
        pos,
        yaw_mdeg,
        shape,
        status,
    }
}

pub fn tower(id: &str, pos: PointMm, status: EntityStatus) -> Entity {
    entity(
        id,
        EntityKind::UtilityTower,
        pos,
        0,
        Shape::Mast {
            height_mm: 30_000,
            radius_mm: 400,
        },
        status,
    )
}

pub fn house(id: &str, pos: PointMm) -> Entity {
    entity(
        id,
        EntityKind::Building,
        pos,
        0,
        Shape::Box {
            length_mm: 10_000,
            width_mm: 8_000,
            height_mm: 6_000,
        },
        EntityStatus::Intact,
    )
}

pub fn barrier(id: &str, pos: PointMm, status: EntityStatus) -> Entity {
    entity(
        id,
        EntityKind::Barrier,
        pos,
        90_000,
        Shape::Box {
            length_mm: 6_000,
            width_mm: 300,
            height_mm: 1_000,
        },
        status,
    )
}

pub fn debris(id: &str, pos: PointMm) -> Entity {
    entity(
        id,
        EntityKind::Debris,
        pos,
        0,
        Shape::Pile {
            radius_mm: 2_500,
            height_mm: 1_500,
        },
        EntityStatus::Present,
    )
}

pub fn vehicle(id: &str, motion: MotionKind) -> VehicleBody {
    VehicleBody {
        id: id.to_string(),
        motion,
    }
}

pub fn polyline(id: &str, points: &[(i64, i64)], closed_spans: Vec<(u32, u32)>) -> RoutePolyline {
    RoutePolyline {
        id: id.to_string(),
        points: points.iter().map(|&(x, y)| PointMm::from_m(x, y)).collect(),
        closed_spans,
    }
}

/// A world of `n x n` chunks of 16 x 16 cells (`n * 256` m a side) from the origin, hills and
/// valleys centred on the middle of the square.
pub fn square_world(n: i32) -> World {
    let mid = i64::from(n) * 8;
    world_from_chunks(
        (0..n)
            .flat_map(|cx| (0..n).map(move |cy| (cx, cy)))
            .collect::<Vec<_>>()
            .as_slice(),
        |i, j| ridge_q(i, j, mid, mid),
        WorldData::default(),
    )
}

pub fn world_from_chunks(
    chunks: &[(i32, i32)],
    f: impl Fn(i64, i64) -> i16,
    data: WorldData,
) -> World {
    let spec = chunk_spec();
    let mut terrain = Terrain::new(spec).unwrap();
    for &(cx, cy) in chunks {
        let ix = ChunkIx::new(cx, cy);
        let o = spec.chunk_origin_sample(ix);
        let mut heights_q = Vec::new();
        for lj in 0..=16 {
            for li in 0..=16 {
                heights_q.push(f(o.i + li, o.j + lj));
            }
        }
        terrain.insert_chunk(ix, Chunk { heights_q }).unwrap();
    }
    World::from_parts(
        ExerciseRef {
            exercise_id: ExerciseId::new("test").unwrap(),
            base_hash: "0".repeat(64),
            revision_id: None,
        },
        "Test".into(),
        ExerciseKind::Authored,
        terrain,
        data,
    )
    .unwrap()
}

pub fn route_data(
    id: &str,
    vertices: &[(i64, i64)],
    segment_ids: &[&str],
    vertices_per_segment: u32,
) -> RouteData {
    let n = vertices.len() as u32;
    let mut segments = Vec::new();
    let mut first = 0;
    for (k, sid) in segment_ids.iter().enumerate() {
        let last = if k + 1 == segment_ids.len() {
            n - 1
        } else {
            first + vertices_per_segment
        };
        segments.push(RouteSegment {
            id: SegmentId::new(*sid).unwrap(),
            first_vertex: first,
            last_vertex: last,
        });
        first = last;
    }
    RouteData {
        id: RouteId::new(id).unwrap(),
        name: id.to_string(),
        vertices: vertices
            .iter()
            .map(|&(x, y)| PointMm::from_m(x, y))
            .collect(),
        segments,
    }
}
