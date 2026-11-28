//! Shared fixture: a small Ridge Road with a Valley Yard.
//!
//! * Terrain: chunks of 8 x 8 cells at 16 m (128 m per chunk), stored in 0.1 m
//!   quanta, heights between -100 m and +500 m. Chunk `(cx, 0)` for `cx` in
//!   `0..chunks`, so two chunks are 256 m x 128 m and share the seam at x = 128 m.
//! * Road: 43 one-kilometre segments `seg-000` .. `seg-042` running east along
//!   `y = road_y`. Vertex 41 is at x = 0, so `seg-041` covers x = 0 ..= 1000 m
//!   and chainage 41.000 ..= 42.000 km; it adjoins the whole terrain.
//! * Objects: the utility tower and the vacant house of Valley Yard, plus a barrier.

#![allow(dead_code)]

use gor_core::canon::sha256_hex;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::PointMm;
use gor_core::ids::{CommandId, EntityId, ExerciseId, RevisionId, RouteId, SegmentId};
use gor_core::route::{RouteData, RouteSegment};
use gor_core::terrain::{Chunk, ChunkIx, ChunkSpec, Terrain};
use gor_core::world::{ExerciseKind, ExerciseRef, World, WorldData};
use gor_scenario::{Brush, EditCommand, Falloff, plan_brush};

pub const CELL_MM: i64 = 16_000;
pub const CELLS: i64 = 8;
pub const CHUNK_MM: i64 = CELL_MM * CELLS;
pub const Z_MIN_Q: i16 = -1_000;
pub const Z_MAX_Q: i16 = 5_000;

pub fn spec() -> ChunkSpec {
    ChunkSpec {
        cells_per_side: CELLS as u32,
        cell_mm: CELL_MM,
        z_quantum_mm: 100,
        z_min_mm: -100_000,
        z_max_mm: 500_000,
    }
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
pub fn rid(s: &str) -> RevisionId {
    RevisionId::new(s).unwrap()
}

/// Gently rolling heights around 20 m.
pub fn rolling(i: i64, j: i64) -> i16 {
    200 + ((i * 13 + j * 7) % 25) as i16
}

/// A world of `chunks` chunks along x, a road at `road_y_mm`, and the Valley Yard objects.
pub fn build(chunks: i32, road_y_mm: i64, height: impl Fn(i64, i64) -> i16) -> World {
    let spec = spec();
    let mut terrain = Terrain::new(spec).unwrap();
    for cx in 0..chunks {
        let ix = ChunkIx::new(cx, 0);
        let o = spec.chunk_origin_sample(ix);
        let mut heights = Vec::new();
        for lj in 0..=CELLS {
            for li in 0..=CELLS {
                heights.push(height(o.i + li, o.j + lj));
            }
        }
        terrain
            .insert_chunk(ix, Chunk { heights_q: heights })
            .unwrap();
    }
    let vertices: Vec<PointMm> = (0..=43)
        .map(|k| PointMm::new((-41_000 + 1_000 * k) * 1_000, road_y_mm))
        .collect();
    let segments: Vec<RouteSegment> = (0..43)
        .map(|k| RouteSegment {
            id: sid(&format!("seg-{k:03}")),
            first_vertex: k as u32,
            last_vertex: k as u32 + 1,
        })
        .collect();
    let entities = vec![
        Entity {
            id: eid("tower-valley-yard"),
            kind: EntityKind::UtilityTower,
            name: "Valley Yard tower".into(),
            pos: PointMm::from_m(100, 80),
            yaw_mdeg: 0,
            shape: Shape::Mast {
                height_mm: 30_000,
                radius_mm: 400,
            },
            status: EntityStatus::Standing,
        },
        Entity {
            id: eid("vy-vacant-house"),
            kind: EntityKind::Building,
            name: "Vacant house".into(),
            pos: PointMm::from_m(160, 96),
            yaw_mdeg: 90_000,
            shape: Shape::Box {
                length_mm: 10_000,
                width_mm: 8_000,
                height_mm: 6_000,
            },
            status: EntityStatus::Intact,
        },
        Entity {
            id: eid("barrier-yard"),
            kind: EntityKind::Barrier,
            name: "Yard barrier".into(),
            pos: PointMm::from_m(120, 40),
            yaw_mdeg: 0,
            shape: Shape::Box {
                length_mm: 6_000,
                width_mm: 300,
                height_mm: 1_000,
            },
            status: EntityStatus::Intact,
        },
    ];
    let data = WorldData {
        routes: vec![RouteData {
            id: RouteId::new("ridge-road").unwrap(),
            name: "Ridge Road".into(),
            vertices,
            segments,
        }],
        entities,
        ..WorldData::default()
    };
    World::from_parts(
        ExerciseRef {
            exercise_id: ExerciseId::new("ridge-road").unwrap(),
            base_hash: sha256_hex(b"ridge-road base pack"),
            revision_id: None,
        },
        "Ridge Road / Baseline".into(),
        ExerciseKind::Authored,
        terrain,
        data,
    )
    .unwrap()
}

/// Two adjacent chunks, road through the middle.
pub fn reference_world() -> World {
    build(2, 64_000, rolling)
}

/// Terrain at one height everywhere.
pub fn flat_world(q: i16) -> World {
    build(2, 64_000, move |_, _| q)
}

pub fn brush(id: &str, center: PointMm, radius_mm: i64, delta_mm: i64, falloff: Falloff) -> Brush {
    Brush {
        command_id: cid(id),
        center,
        radius_mm,
        delta_mm,
        falloff,
    }
}

pub fn plan(
    world: &World,
    id: &str,
    center: PointMm,
    radius_mm: i64,
    delta_mm: i64,
    falloff: Falloff,
) -> EditCommand {
    plan_brush(world, &brush(id, center, radius_mm, delta_mm, falloff)).unwrap()
}

pub fn set_status(id: &str, entity: &str, status: EntityStatus) -> EditCommand {
    EditCommand::SetEntityStatus {
        command_id: cid(id),
        entity_id: eid(entity),
        status,
    }
}

pub fn remove(id: &str, entity: &str) -> EditCommand {
    EditCommand::RemoveEntity {
        command_id: cid(id),
        entity_id: eid(entity),
    }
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

pub fn move_to(id: &str, entity: &str, pos: PointMm, yaw_mdeg: Option<i32>) -> EditCommand {
    EditCommand::MoveEntity {
        command_id: cid(id),
        entity_id: eid(entity),
        pos,
        yaw_mdeg,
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

/// The reference edits at Valley Yard, in order: topple the tower, delete the
/// vacant house, add one debris pile, close the adjoining segment, raise a
/// smooth hill centred on the chunk seam.
pub fn after_storm(world: &World) -> Vec<EditCommand> {
    vec![
        set_status("c-001", "tower-valley-yard", EntityStatus::Fallen),
        remove("c-002", "vy-vacant-house"),
        debris("c-003", "debris-1", PointMm::from_m(110, 72)),
        close("c-004", "seg-041"),
        plan(
            world,
            "c-005",
            PointMm::from_m(128, 64),
            48_000,
            1_500,
            Falloff::Smooth,
        ),
    ]
}
