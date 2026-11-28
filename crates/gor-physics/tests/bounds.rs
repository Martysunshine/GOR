//! The neighbourhood is bounded, `neighbourhood_for` cuts it correctly, and bad input is an error.

mod common;

use common::*;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::SegmentId;
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{MISSING_Q, SampleIx};
use gor_core::world::{World, WorldData};
use gor_physics::{PhysicsError, PhysicsScene, SceneOptions, limits, neighbourhood_for};
use mujoco_rs::prelude::MjtObjBase;

const VEHICLES: [(&str, MotionKind); 2] = [
    ("drone-1", MotionKind::AerialWaypoints),
    ("rover-1", MotionKind::GroundRoad),
];

fn vehicles() -> Vec<(String, MotionKind)> {
    VEHICLES
        .iter()
        .map(|(id, m)| (id.to_string(), *m))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Bounded scenes
// ---------------------------------------------------------------------------------------------

/// 24 x 24 chunks = 6144 m square, a house or a pile every 300 m, and one road across it.
fn big_world() -> World {
    let mut entities = Vec::new();
    for ix in 0..20 {
        for iy in 0..20 {
            let pos = PointMm::from_m(150 + 300 * ix, 150 + 300 * iy);
            let id = format!("obj-{ix:02}-{iy:02}");
            entities.push(if (ix + iy) % 2 == 0 {
                house(&id, pos)
            } else {
                debris(&id, pos)
            });
        }
    }
    let road = route_data(
        "road",
        &[(0, 3000), (2000, 3200), (4000, 2800), (6100, 3000)],
        &["seg-0", "seg-1", "seg-2"],
        1,
    );
    let mid = 24 * 8;
    let chunks: Vec<(i32, i32)> = (0..24)
        .flat_map(|cx| (0..24).map(move |cy| (cx, cy)))
        .collect();
    world_from_chunks(
        &chunks,
        |i, j| ridge_q(i, j, mid, mid),
        WorldData {
            entities,
            routes: vec![road],
            ..WorldData::default()
        },
    )
}

#[test]
fn scene_cost_scales_with_the_neighbourhood_not_the_world() {
    let world = big_world();
    let world_samples = 385usize * 385;
    let centre = PointMm::from_m(3072, 3072);

    let small = PhysicsScene::build(&neighbourhood_for(&world, centre, 512_000, 1, &vehicles()))
        .unwrap()
        .stats();
    let large = PhysicsScene::build(&neighbourhood_for(
        &world,
        centre,
        2_048_000,
        1,
        &vehicles(),
    ))
    .unwrap()
    .stats();
    println!("1,024 m neighbourhood: {small:?}");
    println!("4,096 m neighbourhood: {large:?}");
    println!(
        "whole world would be {world_samples} height samples, {} entities",
        world.entities.len()
    );

    // 1,024 m at 16 m spacing is 65 x 65 samples; the bounds below are asserted, not hoped for.
    assert_eq!(
        (small.hfield_rows, small.hfield_cols, small.hfield_samples),
        (65, 65, 4_225)
    );
    assert!(small.n_geoms <= 260, "geoms {}", small.n_geoms);
    assert!(small.n_bodies <= 40, "bodies {}", small.n_bodies);
    assert!(small.entity_count <= 30, "entities {}", small.entity_count);
    assert_eq!(small.vehicle_count, 2);
    // About 750 KB of every model is the two textures (sky and the baked ground colours, now six texels per cell instead of four); the rest grows with the scene. Entities carry decorative geoms (pylon lattices, roofs, rubble).
    assert!(
        small.mjmodel_bytes <= 1_000_000,
        "bytes {}",
        small.mjmodel_bytes
    );

    // Four times the side is sixteen times the samples (257 x 257), and everything else follows
    // the area it covers, still a fraction of the world.
    assert_eq!(
        (large.hfield_rows, large.hfield_cols, large.hfield_samples),
        (257, 257, 66_049)
    );
    assert!(
        large.hfield_samples >= 15 * small.hfield_samples
            && large.hfield_samples <= 16 * small.hfield_samples
    );
    assert!(
        large.n_geoms > small.n_geoms && large.n_geoms <= 2_000,
        "geoms {}",
        large.n_geoms
    );
    assert!(large.entity_count > small.entity_count && large.entity_count <= 220);
    assert!(
        large.mjmodel_bytes > small.mjmodel_bytes && large.mjmodel_bytes <= 5_000_000,
        "bytes {}",
        large.mjmodel_bytes
    );
    assert!(
        small.hfield_samples * 30 < world_samples,
        "a neighbourhood is a small part of the world"
    );
    assert!(small.entity_count * 10 < world.entities.len());
    assert!(large.hfield_samples < world_samples);

    // The model carries the same size (what a renderer would allocate for).
    let scene =
        PhysicsScene::build(&neighbourhood_for(&world, centre, 512_000, 1, &vehicles())).unwrap();
    assert_eq!(scene.model().nhfielddata(), 4_225);
    assert_eq!(scene.model().size(), small.mjmodel_bytes);
}

/// An 80 km road with only three islands of terrain loaded, as when the editor jumps along it.
fn corridor_world() -> World {
    let mut chunks = Vec::new();
    let mut centres = Vec::new();
    for x_km in [0i64, 40, 80] {
        let ci = x_km * 1000 / 16; // sample index of the island centre
        let cx = (ci / 16) as i32;
        centres.push(ci);
        for dx in -4..=4 {
            for dy in -4..=3 {
                chunks.push((cx + dx, dy));
            }
        }
    }
    let vertices: Vec<(i64, i64)> = (0..=80).map(|k| (k * 1000, 0)).collect();
    let ids: Vec<String> = (0..80).map(|k| format!("seg-{k:03}")).collect();
    let id_refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut entities = Vec::new();
    for km in 0..=80 {
        entities.push(house(
            &format!("house-{km:02}"),
            PointMm::from_m(km * 1000 + 50, 60),
        ));
    }
    let data = WorldData {
        routes: vec![route_data("ridge-road", &vertices, &id_refs, 1)],
        closed_segments: vec![SegmentId::new("seg-040").unwrap()],
        entities,
        ..WorldData::default()
    };
    world_from_chunks(&chunks, |i, j| ridge_q(i, j, 40_000 / 16, 0), data)
}

#[test]
fn an_eighty_kilometre_road_never_becomes_one_scene() {
    let world = corridor_world();
    let route = &world.routes[&gor_core::ids::RouteId::new("ridge-road").unwrap()];
    assert_eq!(route.length_um(), 80_000_000_000, "an 80 km road");

    let mut stats = Vec::new();
    for km in [0i64, 40, 80] {
        let n = neighbourhood_for(
            &world,
            PointMm::from_m(km * 1000, 0),
            512_000,
            km as u64,
            &vehicles(),
        );
        assert_eq!((n.terrain.cols, n.terrain.rows), (65, 65));
        assert_eq!(
            n.terrain.present_count(),
            65 * 65,
            "island at {km} km is fully loaded"
        );
        // Only the part of the road inside the square is handed over, never the 81 vertices.
        let pts: usize = n.routes.iter().map(|r| r.points.len()).sum();
        assert!(pts <= 4, "{pts} route points at {km} km");
        for p in n.routes.iter().flat_map(|r| &r.points) {
            assert!(
                (p.x_mm - km * 1_000_000).abs() <= 520_000,
                "point {p:?} is far from the neighbourhood at {km} km"
            );
        }
        let scene = PhysicsScene::build(&n).unwrap();
        stats.push(scene.stats());
    }
    println!("jump to 0, 40 and 80 km: {:?}", stats);
    for s in &stats {
        assert_eq!(s.hfield_samples, 65 * 65);
        assert!(s.n_geoms <= 260 && s.mjmodel_bytes <= 1_000_000, "{s:?}");
    }

    // The closure at 40 km is drawn red, the open road is not.
    let n = neighbourhood_for(&world, PointMm::from_m(40_500, 0), 512_000, 1, &[]);
    assert_eq!(n.routes.len(), 1);
    assert_eq!(n.routes[0].closed_spans.len(), 1);
    let scene = PhysicsScene::build(&n).unwrap();
    let model = scene.model();
    let (mut red, mut plain) = (0, 0);
    for g in 0..model.ffi().ngeom as usize {
        if model
            .id_to_name(MjtObjBase::mjOBJ_GEOM, g)
            .is_some_and(|name| name.starts_with("route:"))
        {
            if model.geom_rgba()[g][0] > 0.8 && model.geom_rgba()[g][1] < 0.2 {
                red += 1
            } else {
                plain += 1
            }
        }
    }
    assert!(red > 0 && plain > 0, "red {red}, plain {plain}");

    // Asking for the whole corridor does not allocate an enormous patch: it is cut down to the
    // bound and then refused, because the samples between the islands are not loaded.
    let huge = neighbourhood_for(&world, PointMm::from_m(40_000, 0), 40_000_000, 1, &[]);
    assert!(
        huge.terrain.cols <= limits::MAX_SAMPLES_PER_SIDE
            && huge.terrain.rows <= limits::MAX_SAMPLES_PER_SIDE
    );
    let err = PhysicsScene::build(&huge).unwrap_err();
    assert!(matches!(err, PhysicsError::MissingSamples { .. }), "{err}");
    assert!(err.to_string().contains("missing"), "{err}");
}

// ---------------------------------------------------------------------------------------------
// neighbourhood_for
// ---------------------------------------------------------------------------------------------

#[test]
fn the_patch_is_centred_complete_and_shares_the_worlds_heights() {
    let world = square_world(4); // 1024 m, 65 x 65 samples
    let n = neighbourhood_for(&world, PointMm::from_m(512, 512), 256_000, 9, &vehicles());
    assert_eq!((n.terrain.cols, n.terrain.rows), (33, 33));
    assert_eq!(n.terrain.origin, SampleIx::new(16, 16));
    assert_eq!(
        n.origin,
        PointMm::from_m(512, 512),
        "the origin is the patch's middle sample"
    );
    assert_eq!(n.revision, 9);
    assert_eq!(
        (n.cell_mm, n.z_quantum_mm, n.z_min_mm, n.z_max_mm),
        (CELL_MM, QUANTUM_MM, Z_MIN_MM, Z_MAX_MM)
    );
    for (c, r) in [(0, 0), (32, 0), (0, 32), (32, 32), (11, 20)] {
        let s = SampleIx::new(16 + i64::from(c), 16 + i64::from(r));
        assert_eq!(
            i64::from(n.terrain.get(c, r).unwrap()) * QUANTUM_MM,
            world.terrain.height_mm(s).unwrap()
        );
    }
    assert_eq!(n.vehicles.len(), 2);

    // The scene built from it agrees with the world's own bilinear height on every node.
    let scene = PhysicsScene::build(&n).unwrap();
    for (c, r) in [(0, 0), (32, 32), (7, 13), (20, 5)] {
        let (x, y) = ((16 + i64::from(c)) * CELL_MM, (16 + i64::from(r)) * CELL_MM);
        let ray = scene.ground_z_mm(x, y).unwrap();
        let stored = world.ground_z_mm(PointMm::new(x, y)).unwrap();
        assert!(
            (ray - stored).abs() <= 1,
            "({c},{r}): ray {ray}, stored {stored}"
        );
    }
}

#[test]
fn near_the_edge_of_the_world_the_window_slides_and_never_has_holes() {
    let world = square_world(4);
    for centre in [
        PointMm::from_m(0, 0),
        PointMm::from_m(1024, 1024),
        PointMm::from_m(-500, 300),
        PointMm::from_m(100, 5000),
    ] {
        let n = neighbourhood_for(&world, centre, 256_000, 1, &[]);
        assert_eq!((n.terrain.cols, n.terrain.rows), (33, 33), "{centre:?}");
        assert_eq!(
            n.terrain.present_count(),
            33 * 33,
            "{centre:?} would produce missing samples"
        );
        assert!(PhysicsScene::build(&n).is_ok());
    }
    // Nonsense centres and sizes neither panic nor allocate without bound.
    for (centre, half) in [
        (PointMm::new(i64::MAX, i64::MIN), i64::MAX),
        (PointMm::new(i64::MIN, i64::MAX), 1),
    ] {
        let n = neighbourhood_for(&world, centre, half, 1, &[]);
        assert!(n.terrain.cols <= 65 && n.terrain.rows <= 65);
        assert!(PhysicsScene::build(&n).is_ok());
    }
    let corner = neighbourhood_for(&world, PointMm::from_m(0, 0), 256_000, 1, &[]);
    assert_eq!(corner.terrain.origin, SampleIx::new(0, 0));

    // A request bigger than the whole world shrinks to the world.
    let all = neighbourhood_for(&world, PointMm::from_m(512, 512), 900_000_000, 1, &[]);
    assert_eq!((all.terrain.cols, all.terrain.rows), (65, 65));
    assert_eq!(all.terrain.present_count(), 65 * 65);
    // A non-positive size still gives a valid (minimal) scene.
    let tiny = neighbourhood_for(&world, PointMm::from_m(512, 512), -5, 1, &[]);
    assert_eq!((tiny.terrain.cols, tiny.terrain.rows), (2, 2));
    assert!(PhysicsScene::build(&tiny).is_ok());
}

#[test]
fn entities_are_taken_by_bounding_radius_and_the_builder_accepts_them() {
    // The square is x, y in 0..=512 m (centre 256 m, half 256 m). The standing tower (0.4 m radius)
    // 25 m east of it is out; the same tower lying down (30 m long) reaches in by its bounding circle.
    let outside = PointMm::from_m(537, 256);
    let world = world_with_entities(vec![
        tower("far-standing", outside, EntityStatus::Standing),
        tower(
            "far-fallen",
            PointMm::from_m(537, 300),
            EntityStatus::Fallen,
        ),
        house("inside", PointMm::from_m(100, 100)),
        house("edge", PointMm::from_m(512, 512)),
        house("miles-away", PointMm::from_m(5000, 5000)),
    ]);
    let n = neighbourhood_for(&world, PointMm::from_m(256, 256), 256_000, 1, &[]);
    let mut ids: Vec<String> = n.entities.iter().map(|e| e.id.to_string()).collect();
    ids.sort();
    assert_eq!(ids, vec!["edge", "far-fallen", "inside"]);
    let scene = PhysicsScene::build(&n).unwrap();
    assert_eq!(scene.entity_ids(), ids);
}

fn world_with_entities(entities: Vec<Entity>) -> World {
    let chunks = [(0, 0), (1, 0), (0, 1), (1, 1)];
    world_from_chunks(
        &chunks,
        |_, _| 100,
        WorldData {
            entities,
            ..WorldData::default()
        },
    )
}

#[test]
fn routes_are_clipped_to_the_square_with_their_closed_spans() {
    let road = route_data(
        "road",
        &[
            (-200, 128),
            (100, 128),
            (300, 128),
            (500, 128),
            (900, 128),
            (1300, 128),
        ],
        &["seg-0", "seg-1", "seg-2", "seg-3", "seg-4"],
        1,
    );
    let uturn = route_data(
        "uturn",
        &[(100, 100), (100, 700), (300, 700), (300, 100)],
        &["u-0", "u-1", "u-2"],
        1,
    );
    let data = WorldData {
        routes: vec![road, uturn],
        closed_segments: vec![
            SegmentId::new("seg-3").unwrap(),
            SegmentId::new("seg-1").unwrap(),
        ],
        ..WorldData::default()
    };
    let world = world_from_chunks(&[(0, 0), (1, 0), (0, 1), (1, 1)], |_, _| 100, data);
    let n = neighbourhood_for(&world, PointMm::from_m(256, 256), 256_000, 1, &[]);

    let by_id = |id: &str| {
        n.routes
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("no polyline {id}"))
    };
    let road = by_id("road");
    let x_m: Vec<i64> = road.points.iter().map(|p| p.x_mm / 1000).collect();
    assert_eq!(
        x_m,
        vec![0, 100, 300, 500, 512],
        "cut exactly at the west and east edges"
    );
    assert!(road.points.iter().all(|p| p.y_mm == 128_000));
    // seg-1 (vertices 1-2: x 100..300) is closed and so is seg-3 (x 500..900, cut at 512).
    assert_eq!(road.closed_spans, vec![(1, 2), (3, 4)]);

    // A route that leaves and comes back is two polylines, so no segment is drawn across the gap.
    let first = by_id("uturn");
    let second = by_id("uturn#2");
    assert_eq!(
        first.points,
        vec![PointMm::from_m(100, 100), PointMm::from_m(100, 512)]
    );
    assert_eq!(
        second.points,
        vec![PointMm::from_m(300, 512), PointMm::from_m(300, 100)]
    );
    assert!(first.closed_spans.is_empty() && second.closed_spans.is_empty());
    assert_eq!(n.routes.len(), 3);
    PhysicsScene::build(&n).unwrap();
}

// ---------------------------------------------------------------------------------------------
// Bad input
// ---------------------------------------------------------------------------------------------

fn good() -> SceneNeighbourhood {
    neighbourhood(
        SampleIx::new(0, 0),
        17,
        17,
        vec![house("house", PointMm::from_m(100, 100))],
    )
}

fn message(n: &SceneNeighbourhood) -> (PhysicsError, String) {
    let err = PhysicsScene::build(n).expect_err("this input must be refused");
    let text = err.to_string();
    (err, text)
}

#[test]
fn bad_terrain_is_an_error_that_names_what_is_wrong() {
    assert!(PhysicsScene::build(&good()).is_ok());

    let mut n = good();
    n.terrain.heights_q[5] = MISSING_Q;
    n.terrain.heights_q[100] = MISSING_Q;
    n.terrain.heights_q[200] = MISSING_Q;
    let (err, text) = message(&n);
    assert_eq!(
        err,
        PhysicsError::MissingSamples {
            missing: 3,
            total: 289
        }
    );
    assert!(text.contains("3 of 289 samples missing"), "{text}");

    let mut n = good();
    n.terrain = patch_with(SampleIx::new(0, 0), 1, 1, |_, _| 0);
    let (err, text) = message(&n);
    assert_eq!(err, PhysicsError::PatchTooSmall { cols: 1, rows: 1 });
    assert!(text.contains("at least 2 x 2"), "{text}");

    let mut n = good();
    n.terrain = patch_with(SampleIx::new(0, 0), 0, 0, |_, _| 0);
    assert!(matches!(
        message(&n).0,
        PhysicsError::PatchTooSmall { cols: 0, rows: 0 }
    ));
    n.terrain = patch_with(SampleIx::new(0, 0), 2, 0, |_, _| 0);
    assert!(matches!(message(&n).0, PhysicsError::PatchTooSmall { .. }));

    let mut n = good();
    n.terrain.heights_q.pop();
    assert!(matches!(
        message(&n).0,
        PhysicsError::PatchSizeMismatch {
            expected: 289,
            found: 288,
            ..
        }
    ));

    let mut n = good();
    n.terrain.heights_q[0] = i16::MAX; // 3276.7 m, above the pack range
    n.terrain.heights_q[1] = -5000;
    let (err, text) = message(&n);
    assert!(
        matches!(
            err,
            PhysicsError::HeightOutOfRange {
                count: 2,
                first_col: 0,
                first_row: 0,
                ..
            }
        ),
        "{err:?}"
    );
    assert!(text.contains("2 terrain samples lie outside"), "{text}");

    // Larger than any scene may be: refused before anything is allocated for it.
    let mut n = good();
    n.terrain = patch_with(SampleIx::new(0, 0), 2000, 2, |_, _| 0);
    let (err, text) = message(&n);
    assert!(
        matches!(
            err,
            PhysicsError::PatchTooLarge {
                cols: 2000,
                rows: 2,
                ..
            }
        ),
        "{err:?}"
    );
    assert!(text.contains("never loaded whole"), "{text}");
    n.terrain = patch_with(SampleIx::new(0, 0), 1025, 1025, |_, _| 0);
    assert!(
        PhysicsScene::build(&n).is_ok(),
        "exactly at the bound is fine"
    );
    n.terrain = patch_with(SampleIx::new(0, 0), 1026, 1025, |_, _| 0);
    assert!(matches!(message(&n).0, PhysicsError::PatchTooLarge { .. }));
}

#[test]
fn bad_numbers_never_reach_mujoco() {
    let mut cases: Vec<(&str, SceneNeighbourhood)> = Vec::new();
    for (name, edit) in [
        (
            "zero cell",
            Box::new(|n: &mut SceneNeighbourhood| n.cell_mm = 0)
                as Box<dyn Fn(&mut SceneNeighbourhood)>,
        ),
        ("negative cell", Box::new(|n| n.cell_mm = -16_000)),
        ("huge cell", Box::new(|n| n.cell_mm = 5_000_000)),
        ("zero quantum", Box::new(|n| n.z_quantum_mm = 0)),
        ("empty z range", Box::new(|n| n.z_max_mm = n.z_min_mm)),
        (
            "inverted z range",
            Box::new(|n| n.z_max_mm = n.z_min_mm - 1000),
        ),
        (
            "z range too wide for f32",
            Box::new(|n| n.z_max_mm = 100_000_000),
        ),
        (
            "origin out of range",
            Box::new(|n| n.origin = PointMm::new(i64::MAX, 0)),
        ),
        (
            "terrain out of range",
            Box::new(|n| n.terrain.origin = SampleIx::new(i64::MAX / 2, 0)),
        ),
        (
            "negative far terrain",
            Box::new(|n| n.terrain.origin = SampleIx::new(i64::MIN / 2, 0)),
        ),
    ] {
        let mut n = good();
        edit(&mut n);
        cases.push((name, n));
    }
    for (name, n) in cases {
        let err = PhysicsScene::build(&n).expect_err(name);
        assert!(!err.to_string().is_empty(), "{name}");
        println!("{name}: {err}");
    }
}

#[test]
fn bad_entities_vehicles_and_routes_are_named() {
    // A vehicle with an empty ID.
    let mut n = good();
    n.vehicles = vec![vehicle("", MotionKind::AerialWaypoints)];
    let (err, text) = message(&n);
    assert!(
        matches!(err, PhysicsError::InvalidVehicleId { .. }),
        "{err:?}"
    );
    assert!(text.contains("must not be empty"), "{text}");
    // Not an identifier.
    n.vehicles = vec![vehicle("Drone 1", MotionKind::AerialWaypoints)];
    assert!(matches!(
        message(&n).0,
        PhysicsError::InvalidVehicleId { .. }
    ));
    // Twice.
    n.vehicles = vec![
        vehicle("a", MotionKind::AerialWaypoints),
        vehicle("a", MotionKind::GroundRoad),
    ];
    assert!(matches!(
        message(&n).0,
        PhysicsError::Duplicate {
            what: "vehicle",
            ..
        }
    ));
    // Too many.
    n.vehicles = (0..65)
        .map(|k| vehicle(&format!("v{k}"), MotionKind::GroundRoad))
        .collect();
    assert!(message(&n).1.contains("at most 64"));

    let mut n = good();
    n.entities.push(house("house", PointMm::from_m(50, 50)));
    assert!(matches!(
        message(&n).0,
        PhysicsError::Duplicate { what: "entity", .. }
    ));

    let mut n = good();
    n.entities[0].shape = Shape::Box {
        length_mm: 0,
        width_mm: 8_000,
        height_mm: 6_000,
    };
    let (err, text) = message(&n);
    assert!(matches!(err, PhysicsError::InvalidEntity { .. }));
    assert!(
        text.contains("house") && text.contains("shape.length_mm"),
        "{text}"
    );

    let mut n = good();
    n.entities[0].status = EntityStatus::Fallen; // a building cannot be fallen
    assert!(message(&n).1.contains("status"));

    let mut n = good();
    n.entities.push(entity(
        "lost",
        EntityKind::Building,
        PointMm::from_m(9000, 9000),
        0,
        Shape::Box {
            length_mm: 1000,
            width_mm: 1000,
            height_mm: 1000,
        },
        EntityStatus::Intact,
    ));
    let (err, text) = message(&n);
    assert!(matches!(err, PhysicsError::EntityOutsideTerrain { .. }));
    assert!(
        text.contains("lost") && text.contains("outside the terrain patch"),
        "{text}"
    );

    let mut n = good();
    n.routes = vec![polyline("", &[(1, 1), (2, 2)], vec![])];
    assert!(matches!(message(&n).0, PhysicsError::InvalidRoute { .. }));
    n.routes = vec![polyline("bad id", &[(1, 1), (2, 2)], vec![])];
    assert!(matches!(message(&n).0, PhysicsError::InvalidRoute { .. }));
    n.routes = vec![polyline("r", &[(1, 1), (2, 2)], vec![(1, 1)])];
    assert!(message(&n).1.contains("closed span"));
    n.routes = vec![polyline("r", &[(1, 1), (2, 2)], vec![(0, 5)])];
    assert!(message(&n).1.contains("closed span"));
    n.routes = vec![
        polyline("r", &[(1, 1), (2, 2)], vec![]),
        polyline("r", &[(3, 3), (4, 4)], vec![]),
    ];
    assert!(matches!(
        message(&n).0,
        PhysicsError::Duplicate { what: "route", .. }
    ));
    n.routes = vec![polyline("r", &[(1, 1), (2_000_000, 2)], vec![])];
    assert!(message(&n).1.contains("outside"));

    // A route with a single point, or none, is simply nothing to draw.
    n.routes = vec![
        polyline("r", &[(10, 10)], vec![]),
        polyline("s", &[], vec![]),
    ];
    let scene = PhysicsScene::build(&n).unwrap();
    // The terrain, the house's collision box (or the lower wall that replaces it), its stone skirt,
    // a closed gable roof and, for some houses, extra wall height and a chimney.
    let n = scene.stats().n_geoms;
    assert!((1 + 3..=1 + 6).contains(&n), "terrain and the dressed house: {n}");

    // Options.
    let bad = SceneOptions {
        offscreen_width: 0,
        ..SceneOptions::default()
    };
    assert!(PhysicsScene::build_with(&good(), &bad).is_err());
}

#[test]
fn queries_with_nonsense_do_not_abort() {
    let mut n = good();
    n.vehicles = vec![vehicle("rover-1", MotionKind::GroundRoad)];
    let mut scene = PhysicsScene::build(&n).unwrap();
    let from = PosMm::new(100_000, 100_000, 100_000);
    assert_eq!(scene.cast_ray(from, [f64::NAN, 0.0, -1.0], true), None);
    assert_eq!(scene.cast_ray(from, [0.0, 0.0, 0.0], true), None);
    assert_eq!(scene.cast_ray(from, [f64::INFINITY, 0.0, 0.0], false), None);
    assert_eq!(scene.ground_z_mm(i64::MAX, i64::MIN), None);
    assert_eq!(scene.ground_z_mm(-1, -1), None);
    assert!(!scene.set_vehicle_pos("", PosMm::new(0, 0, 0)));
    assert!(
        scene.set_vehicle_pos(
            "rover-1",
            PosMm::new(i64::MAX / 4, i64::MIN / 4, i64::MAX / 4)
        ),
        "huge but legal numbers are just numbers"
    );
    let _ = scene.vehicle_pos("rover-1");
    // Absurd update origins are refused, not wrapped around.
    let wild = gor_core::terrain::HeightPatch {
        origin: SampleIx::new(i64::MAX, i64::MIN),
        cols: 3,
        rows: 3,
        heights_q: vec![0; 9],
    };
    assert!(matches!(
        scene.update_terrain(&wild),
        Err(PhysicsError::UpdateOutsideGrid { .. })
    ));
    // The scene still works afterwards.
    assert!(scene.ground_z_mm(100_000, 100_000).is_some());
}

#[test]
fn the_documented_limits_are_the_ones_enforced() {
    assert_eq!(limits::MAX_SAMPLES_PER_SIDE, 1025);
    assert_eq!(limits::MAX_HFIELD_SAMPLES, 1025 * 1025);
    // An 80 km road at 16 m spacing is 5001 samples per side: far beyond one scene.
    assert!(80_000_000 / CELL_MM + 1 > i64::from(limits::MAX_SAMPLES_PER_SIDE));
}
