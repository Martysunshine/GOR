//! A tiny built-in world: a rolling 512 m square with a hill and a valley, a tower, a house and
//! one drone. Used by `gor-view3d --self-test` and by the integration tests, so that the same
//! scene that proves "the 3D probe works" on a user's machine is the one the tests render.
//!
//! Exercise-wide coordinates: the patch's south-west corner is the exercise origin, so the
//! patch spans `0..512 m` in x and y.

use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{EntityId, ExerciseId, ProfileId, VehicleId};
use gor_core::scene3d::{SceneNeighbourhood, VehicleBody};
use gor_core::snapshot::{MotionKind, VehicleMode, VehicleState, WorldSnapshot};
use gor_core::terrain::{HeightPatch, SampleIx};
use gor_core::world::ExerciseRef;

pub const CELL_MM: i64 = 16_000;
pub const QUANTUM_MM: i64 = 100;
pub const Z_MIN_MM: i64 = -100_000;
pub const Z_MAX_MM: i64 = 400_000;
/// Samples per side of the demo patch (32 cells = 512 m).
pub const SIDE: u32 = 33;

/// The demo vehicle's ID.
pub const DRONE_ID: &str = "selftest-drone";
/// Where the demo drone is posed unless a test says otherwise (exercise-wide, millimetres).
pub const DRONE_POS: PosMm = PosMm {
    x_mm: 250_123,
    y_mm: 262_456,
    z_mm: 61_789,
};
/// Where the demo tower stands (exercise-wide, horizontal).
pub const TOWER_AT: PointMm = PointMm {
    x_mm: 128_000,
    y_mm: 352_000,
};
/// Where the demo house stands (exercise-wide, horizontal).
pub const HOUSE_AT: PointMm = PointMm {
    x_mm: 352_000,
    y_mm: 144_000,
};

/// Height in metres at exercise-wide metres `(x, y)`: gentle rolls, a hill north-east and a valley
/// south-west, so a flipped or transposed field is visible.
pub fn ground_m(x: f64, y: f64) -> f64 {
    let g =
        |cx: f64, cy: f64, s: f64| (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * s * s)).exp();
    30.0 + 3.0 * (x / 70.0).sin() * (y / 90.0).cos() + 24.0 * g(384.0, 384.0, 70.0)
        - 12.0 * g(128.0, 128.0, 70.0)
}

pub fn demo_patch() -> HeightPatch {
    let mut heights_q = Vec::with_capacity((SIDE * SIDE) as usize);
    for j in 0..SIDE {
        for i in 0..SIDE {
            let (x, y) = (f64::from(i) * 16.0, f64::from(j) * 16.0);
            heights_q.push((ground_m(x, y) * 10.0).round() as i16);
        }
    }
    HeightPatch {
        origin: SampleIx::new(0, 0),
        cols: SIDE,
        rows: SIDE,
        heights_q,
    }
}

fn entity(id: &str, kind: EntityKind, pos: PointMm, shape: Shape, status: EntityStatus) -> Entity {
    Entity {
        id: EntityId::new(id).expect("valid id"),
        kind,
        name: String::new(),
        pos,
        yaw_mdeg: 0,
        shape,
        status,
    }
}

/// The demo neighbourhood with the given `revision`.
pub fn demo_neighbourhood(revision: u64) -> SceneNeighbourhood {
    let terrain = demo_patch();
    let middle = PointMm::new(i64::from(SIDE / 2) * CELL_MM, i64::from(SIDE / 2) * CELL_MM);
    SceneNeighbourhood {
        revision,
        origin: middle,
        cell_mm: CELL_MM,
        z_quantum_mm: QUANTUM_MM,
        z_min_mm: Z_MIN_MM,
        z_max_mm: Z_MAX_MM,
        terrain,
        entities: vec![
            entity(
                "tower-1",
                EntityKind::UtilityTower,
                TOWER_AT,
                Shape::Mast {
                    height_mm: 30_000,
                    radius_mm: 400,
                },
                EntityStatus::Standing,
            ),
            entity(
                "house-1",
                EntityKind::Building,
                HOUSE_AT,
                Shape::Box {
                    length_mm: 10_000,
                    width_mm: 8_000,
                    height_mm: 6_000,
                },
                EntityStatus::Intact,
            ),
        ],
        routes: Vec::new(),
        vehicles: vec![VehicleBody {
            id: DRONE_ID.to_owned(),
            motion: MotionKind::AerialWaypoints,
        }],
    }
}

/// A snapshot that places each `(id, position)` vehicle.
pub fn snapshot_with(tick: u64, vehicles: &[(&str, PosMm)]) -> WorldSnapshot {
    WorldSnapshot {
        exercise: ExerciseRef {
            exercise_id: ExerciseId::new("selftest").expect("valid id"),
            base_hash: "0".repeat(64),
            revision_id: None,
        },
        world_hash: "1".repeat(64),
        tick,
        tick_ms: 1_000,
        service_available: true,
        vehicles: vehicles
            .iter()
            .map(|&(id, pos)| VehicleState {
                id: VehicleId::new(id).expect("valid id"),
                name: id.to_owned(),
                motion: MotionKind::AerialWaypoints,
                profile_id: ProfileId::new("selftest-profile").expect("valid id"),
                profile_hash: "2".repeat(64),
                progress_um: 0,
                pos,
                mode: VehicleMode::Moving,
                energy_uj: 100,
                capacity_uj: 200,
                buffered: 0,
                overflowed: 0,
                blocked_segment: None,
                at_stop: None,
            })
            .collect(),
    }
}

/// The demo snapshot: the drone at [`DRONE_POS`].
pub fn demo_snapshot(tick: u64) -> WorldSnapshot {
    snapshot_with(tick, &[(DRONE_ID, DRONE_POS)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_scene_is_internally_consistent() {
        let n = demo_neighbourhood(1);
        assert_eq!(n.terrain.heights_q.len(), (SIDE * SIDE) as usize);
        assert_eq!(n.terrain.present_count(), (SIDE * SIDE) as usize);
        // The drone hovers above the ground everywhere near it.
        let ground_mm = (ground_m(250.0, 262.0) * 1000.0) as i64;
        assert!(DRONE_POS.z_mm > ground_mm + 20_000, "{ground_mm}");
        // Hill north-east, valley south-west.
        assert!(ground_m(384.0, 384.0) > ground_m(128.0, 128.0) + 20.0);
    }

    #[test]
    fn the_demo_snapshot_serialises_and_has_a_stable_digest() {
        let a = demo_snapshot(3);
        let json = serde_json::to_string(&a).unwrap();
        let b: WorldSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.digest(), b.digest());
        assert_ne!(a.digest(), demo_snapshot(4).digest());
        assert_eq!(a.digest().len(), 64);
    }
}
