//! A tiny built-in world: a rolling 512 m square with a hill and a valley, a tower, a house and
//! one drone. Used by `gor-view3d --self-test` and by the integration tests, so that the same
//! scene that proves "the 3D probe works" on a user's machine is the one the tests render.
//!
//! Exercise-wide coordinates: the patch's south-west corner is the exercise origin, so the
//! patch spans `0..512 m` in x and y.

use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{EntityId, ExerciseId, ProfileId, VehicleId};
use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass, MapLayers};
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

/// Samples per side of the showcase patch (128 cells = 2.048 km).
pub const SHOWCASE_SIDE: u32 = 129;

/// Height of the showcase terrain at exercise-wide metres: broad hills, a ridge and a valley.
pub fn showcase_ground_m(x: f64, y: f64) -> f64 {
    let g =
        |cx: f64, cy: f64, s: f64| (-((x - cx).powi(2) + (y - cy).powi(2)) / (2.0 * s * s)).exp();
    90.0 + 38.0 * (x / 330.0).sin() * (y / 400.0).cos()
        + 14.0 * (x / 95.0 + 1.0).sin() * (y / 130.0).sin()
        + 120.0 * g(1700.0, 1650.0, 330.0)
        - 40.0 * g(700.0, 600.0, 300.0)
}

/// A 2 km showcase: a hill-and-valley patch with a line of seven pylons, a cluster of houses, a
/// depot, a barrier, rubble, a fallen pylon, a road and the demo drone. For looking at, not for
/// the exact-value tests.
pub fn showcase_neighbourhood(revision: u64) -> SceneNeighbourhood {
    let mut heights_q = Vec::with_capacity((SHOWCASE_SIDE * SHOWCASE_SIDE) as usize);
    for j in 0..SHOWCASE_SIDE {
        for i in 0..SHOWCASE_SIDE {
            let (x, y) = (f64::from(i) * 16.0, f64::from(j) * 16.0);
            heights_q.push((showcase_ground_m(x, y) * 10.0).round() as i16);
        }
    }
    let at = |x: i64, y: i64| PointMm::new(x * 1000, y * 1000);
    let mast = |h: i64| Shape::Mast {
        height_mm: h,
        radius_mm: 400,
    };
    let bx = |l: i64, w: i64, h: i64| Shape::Box {
        length_mm: l,
        width_mm: w,
        height_mm: h,
    };
    let mut entities = Vec::new();
    // Pylons along a straight line towards the north-east, arms across the line.
    let (x0, y0, dx, dy) = (420i64, 520i64, 200i64, 100i64);
    for k in 0..7 {
        let mut e = entity(
            &format!("pylon-{k}"),
            EntityKind::UtilityTower,
            at(x0 + k * dx, y0 + k * dy),
            mast(32_000),
            EntityStatus::Standing,
        );
        // Line direction atan2(100, 200) = 26.6 degrees; the arms run along local y.
        e.yaw_mdeg = 26_565;
        entities.push(e);
    }
    let mut fallen = entity(
        "pylon-down",
        EntityKind::UtilityTower,
        at(x0 + 7 * dx, y0 + 7 * dy),
        mast(32_000),
        EntityStatus::Fallen,
    );
    fallen.yaw_mdeg = 20_000;
    entities.push(fallen);
    for (k, (x, y, yaw, l, w, h, kind)) in [
        (900i64, 760i64, 15_000, 11_000, 8_000, 5_500, EntityKind::Building),
        (935, 800, 100_000, 9_000, 7_000, 5_000, EntityKind::Building),
        (880, 810, 70_000, 12_000, 8_500, 5_800, EntityKind::Building),
        (960, 735, 30_000, 8_000, 6_500, 4_800, EntityKind::Building),
        (1010, 790, 0, 20_000, 12_000, 6_500, EntityKind::Depot),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = entity(
            &format!("house-{k}"),
            kind,
            at(x, y),
            bx(l, w, h),
            EntityStatus::Intact,
        );
        e.yaw_mdeg = yaw;
        entities.push(e);
    }
    // A village in the style of the real packs: a street grid of houses of every size, mostly
    // with the importer's default 6 m height, a few sheds, flats and depots (a fixed formula,
    // never random, so the scene is the same on every build).
    let mut k = 0u32;
    for row in 0..6i64 {
        for col in 0..9i64 {
            k += 1;
            let h = k.wrapping_mul(2_654_435_761).rotate_left(7);
            let (l, w) = (7_000 + i64::from(h % 6) * 1_500, 6_000 + i64::from((h >> 5) % 5) * 1_300);
            let height = match (h >> 9) % 10 {
                0 => 3_000,
                1 => 9_000,
                2 => 15_000,
                _ => 6_000,
            };
            let kind = if (h >> 13).is_multiple_of(14) {
                EntityKind::Depot
            } else {
                EntityKind::Building
            };
            let mut e = entity(
                &format!("bldg-{k:04}"),
                kind,
                at(800 + col * 38 + i64::from((h >> 3) % 9), 640 + row * 34 + i64::from((h >> 7) % 9)),
                bx(l, w, if kind == EntityKind::Depot { 3_000 } else { height }),
                EntityStatus::Intact,
            );
            e.yaw_mdeg = if (h >> 17).is_multiple_of(3) { 0 } else { 18_000 + ((h >> 11) % 9) as i32 * 1_000 };
            entities.push(e);
        }
    }
    // A distribution line of wooden poles along the village street, parallel to the pylons.
    for k in 0..14i64 {
        let mut e = entity(
            &format!("pole-{k:02}"),
            EntityKind::UtilityTower,
            at(760 + k * 30, 620 + k * 12),
            Shape::Mast {
                height_mm: 9_000,
                radius_mm: 150,
            },
            EntityStatus::Standing,
        );
        e.yaw_mdeg = 21_800;
        entities.push(e);
    }
    entities.push(entity(
        "gate",
        EntityKind::Barrier,
        at(800, 700),
        bx(6_000, 300, 1_200),
        EntityStatus::Intact,
    ));
    entities.push(entity(
        "rubble",
        EntityKind::Debris,
        at(1100, 900),
        Shape::Pile {
            radius_mm: 3_000,
            height_mm: 1_600,
        },
        EntityStatus::Present,
    ));
    SceneNeighbourhood {
        revision,
        origin: at(1024, 1024),
        cell_mm: CELL_MM,
        z_quantum_mm: QUANTUM_MM,
        z_min_mm: Z_MIN_MM,
        z_max_mm: Z_MAX_MM,
        terrain: HeightPatch {
            origin: SampleIx::new(0, 0),
            cols: SHOWCASE_SIDE,
            rows: SHOWCASE_SIDE,
            heights_q,
        },
        entities,
        routes: vec![gor_core::scene3d::RoutePolyline {
            id: "road".to_owned(),
            points: [
                (150, 250),
                (600, 500),
                (900, 700),
                (1300, 900),
                (1700, 1150),
                (2000, 1500),
            ]
            .iter()
            .map(|&(x, y)| at(x, y))
            .collect(),
            closed_spans: vec![(4, 5)],
        }],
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

/// Made-up map layers for the demo patch (not a real place), asymmetric on purpose so that a
/// picture shows which way the painted texture lies: a wood with a clearing in the south-west, a
/// lake on the north-east hill, a park in the south-east, a main road east-west at y = 300 m, a
/// railway north-south at x = 470 m, a river from the north-west corner, a power line and three
/// mapped trees by the road.
pub fn demo_layers() -> MapLayers {
    let rect = |x0: i64, y0: i64, x1: i64, y1: i64| {
        vec![PointMm::from_m(x0, y0), PointMm::from_m(x1, y0), PointMm::from_m(x1, y1), PointMm::from_m(x0, y1)]
    };
    let area = |id: &str, class, outer, holes| LayerArea { id: id.to_owned(), class, name: String::new(), outer, holes };
    let line = |id: &str, class, pts: &[(i64, i64)], width_mm| LayerLine {
        id: id.to_owned(),
        class,
        name: String::new(),
        points: pts.iter().map(|&(x, y)| PointMm::from_m(x, y)).collect(),
        width_mm,
    };
    MapLayers {
        areas: vec![
            area("demo-wood", AreaClass::Forest, rect(20, 20, 230, 260), vec![rect(90, 90, 140, 140)]),
            area("demo-lake", AreaClass::Water, rect(340, 360, 450, 450), vec![]),
            area("demo-park", AreaClass::Park, rect(300, 40, 440, 200), vec![]),
            area("demo-houses", AreaClass::Residential, rect(20, 320, 300, 500), vec![]),
            area("demo-fields", AreaClass::Farmland, rect(300, 210, 512, 290), vec![]),
        ],
        lines: vec![
            line("demo-road", LineClass::Primary, &[(0, 300), (512, 300)], 14_000),
            line("demo-street", LineClass::Residential, &[(150, 300), (150, 512)], 8_000),
            line("demo-rail", LineClass::Railway, &[(470, 0), (470, 512)], 5_000),
            line("demo-river", LineClass::River, &[(0, 470), (120, 430), (250, 340)], 18_000),
            line("demo-power", LineClass::PowerLine, &[(0, 10), (512, 10)], 1_000),
        ],
        trees: vec![PointMm::from_m(200, 310), PointMm::from_m(230, 310), PointMm::from_m(260, 310)],
    }
}

/// The `LoadScene` text of the demo neighbourhood with [`demo_layers`] (a `layers` member next to
/// the neighbourhood's own, as the app sends a real-terrain pack's scene).
pub fn demo_scene_json_with_layers(revision: u64) -> String {
    let mut text = serde_json::to_string(&demo_neighbourhood(revision)).expect("serialisable");
    text.pop();
    text.push_str(",\"layers\":");
    text.push_str(&serde_json::to_string(&demo_layers()).expect("serialisable"));
    text.push('}');
    text
}

/// The `LoadScene` text of the demo neighbourhood with [`demo_layers`] and a made-up 8 m
/// "photograph" (not a real image): red in the west half, blue in the east half and a green band
/// along the north edge, so a picture shows whether it lies north up. `satellite` picks the ground.
pub fn demo_scene_json_with_photo(revision: u64, satellite: bool) -> String {
    let (w, h) = (64u32, 64u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for row in 0..h {
        for col in 0..w {
            rgb.extend_from_slice(&if row < 8 {
                [60, 170, 60]
            } else if col < 32 {
                [190, 70, 60]
            } else {
                [60, 80, 190]
            });
        }
    }
    let photo = gor_physics::SceneImagery {
        bounds: gor_core::geom::RectMm { min: PointMm::new(0, 0), max: PointMm::from_m(512, 512) },
        width_px: w,
        height_px: h,
        rgb,
    };
    let ground = gor_physics::GroundLook { satellite, roads_over_photo: true };
    let mut text = demo_scene_json_with_layers(revision);
    text.pop();
    text.push_str(",\"imagery\":");
    text.push_str(&serde_json::to_string(&photo).expect("serialisable"));
    text.push_str(",\"ground\":");
    text.push_str(&serde_json::to_string(&ground).expect("serialisable"));
    text.push('}');
    text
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
    fn the_demo_layers_ride_along_with_the_demo_scene() {
        let (n, extras) = gor_physics::scene_input_from_json(&demo_scene_json_with_layers(4)).unwrap();
        assert_eq!(n, demo_neighbourhood(4));
        let layers = extras.layers;
        assert_eq!(layers, demo_layers());
        let bounds = gor_core::geom::RectMm { min: PointMm::new(0, 0), max: PointMm::from_m(512, 512) };
        layers.validate(bounds).unwrap();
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
