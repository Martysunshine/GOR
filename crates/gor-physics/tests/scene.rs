//! Headless checks of the compiled scene: determinism, orientation, ray heights, read-back.
//! No window and no OpenGL anywhere. Run with `--nocapture` to see the measured numbers.

mod common;

use common::*;
use gor_core::entity::{Entity, EntityStatus};
use gor_core::geom::{PointMm, PosMm};
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, ChunkIx, SampleIx, Terrain};
use gor_physics::{PhysicsScene, RayTarget, SceneOptions};
use mujoco_rs::prelude::MjtObjBase;

/// 17 x 17 samples (256 m) at a lattice position that is also a chunk, so gor-core's own bilinear
/// `Terrain::height_mm_at` can serve as the reference surface.
const ORIGIN: SampleIx = SampleIx { i: 96, j: -48 };

fn small(entities: Vec<Entity>) -> SceneNeighbourhood {
    neighbourhood(ORIGIN, 17, 17, entities)
}

fn node_xy(c: u32, r: u32) -> (i64, i64) {
    (
        (ORIGIN.i + i64::from(c)) * CELL_MM,
        (ORIGIN.j + i64::from(r)) * CELL_MM,
    )
}

fn stored_mm(n: &SceneNeighbourhood, c: u32, r: u32) -> i64 {
    i64::from(n.terrain.get(c, r).unwrap()) * QUANTUM_MM
}

#[test]
fn model_xml_is_byte_identical_across_builds_and_input_order() {
    let (wx, wy) = node_xy(0, 0);
    let ents = vec![
        tower(
            "tower-a",
            PointMm::new(wx + 40_000, wy + 30_000),
            EntityStatus::Fallen,
        ),
        house("house-b", PointMm::new(wx + 100_000, wy + 90_000)),
        barrier(
            "barrier-c",
            PointMm::new(wx + 60_000, wy + 150_000),
            EntityStatus::Open,
        ),
        debris("debris-d", PointMm::new(wx + 180_000, wy + 40_000)),
    ];
    let mut n = small(ents);
    n.routes = vec![
        polyline(
            "road",
            &[(1600, -800), (1700, -700), (1800, -650)],
            vec![(1, 2)],
        ),
        polyline("path", &[(1650, -790), (1750, -690)], vec![]),
    ];
    n.vehicles = vec![
        vehicle("drone-1", MotionKind::AerialWaypoints),
        vehicle("rover-1", MotionKind::GroundRoad),
    ];

    let a = PhysicsScene::build(&n).unwrap();
    let b = PhysicsScene::build(&n).unwrap();
    assert_eq!(
        a.model_xml(),
        b.model_xml(),
        "two builds from the same input differ"
    );

    let mut shuffled = n.clone();
    shuffled.entities.reverse();
    shuffled.entities.swap(0, 2);
    shuffled.routes.reverse();
    shuffled.vehicles.reverse();
    let c = PhysicsScene::build(&shuffled).unwrap();
    assert_eq!(
        a.model_xml().as_bytes(),
        c.model_xml().as_bytes(),
        "input order changes the model text"
    );

    // Bodies come out in ID order whatever order they went in.
    let xml = a.model_xml();
    let pos = |needle: &str| {
        xml.find(needle)
            .unwrap_or_else(|| panic!("{needle} missing"))
    };
    assert!(pos("name=\"entity:barrier-c\"") < pos("name=\"entity:debris-d\""));
    assert!(pos("name=\"entity:debris-d\"") < pos("name=\"entity:house-b\""));
    assert!(pos("name=\"entity:house-b\"") < pos("name=\"entity:tower-a\""));
    assert!(pos("name=\"vehicle:drone-1\"") < pos("name=\"vehicle:rover-1\""));
    // Fixed-point text only: no NaN, no infinity, no exponent notation such as 1e-5.
    assert!(!xml.contains("NaN") && !xml.contains(" inf") && !xml.contains("-inf"));
    assert!(
        !xml.as_bytes().windows(4).any(|w| w[0].is_ascii_digit()
            && w[1] == b'e'
            && matches!(w[2], b'+' | b'-')
            && w[3].is_ascii_digit()),
        "exponent notation in the model text"
    );

    // Different content is different text, including terrain, which is not in the text itself.
    let mut edited = n.clone();
    edited.terrain.heights_q[40] += 1;
    assert_ne!(PhysicsScene::build(&edited).unwrap().model_xml(), xml);
    assert_eq!(a.revision(), 7);
    assert_eq!(a.origin(), n.origin);
}

#[test]
fn hill_is_north_east_and_valley_south_west() {
    let n = small(vec![]);
    let scene = PhysicsScene::build(&n).unwrap();
    let z = |c: u32, r: u32| {
        let (x, y) = node_xy(c, r);
        scene.ground_z_mm(x, y).unwrap()
    };
    // The hill is centred 4 cells north-east of the middle node (8, 8), the valley 4 cells south-west.
    let (hill, valley) = (z(12, 12), z(4, 4));
    assert!(
        hill > valley + 20_000,
        "hill {hill} mm should tower over valley {valley} mm"
    );

    let mut best = (i64::MIN, (0, 0));
    let mut worst = (i64::MAX, (0, 0));
    for r in 0..17 {
        for c in 0..17 {
            let h = z(c, r);
            if h > best.0 {
                best = (h, (c, r));
            }
            if h < worst.0 {
                worst = (h, (c, r));
            }
        }
    }
    let near =
        |(c, r): (u32, u32), (ec, er): (u32, u32)| c.abs_diff(ec) <= 3 && r.abs_diff(er) <= 3;
    assert!(near(best.1, (12, 12)), "highest sample is at {:?}", best.1);
    assert!(near(worst.1, (4, 4)), "lowest sample is at {:?}", worst.1);
    assert!(
        best.1.0 > 8 && best.1.1 > 8,
        "the highest sample is in the north-east quadrant: {:?}",
        best.1
    );
    assert!(
        worst.1.0 < 8 && worst.1.1 < 8,
        "the lowest sample is in the south-west quadrant: {:?}",
        worst.1
    );

    // Quadrant means: north-east above south-west, and the other two in between.
    let mean = |c0: u32, r0: u32| {
        (0..8)
            .flat_map(|r| (0..8).map(move |c| (c0 + c, r0 + r)))
            .map(|(c, r)| z(c, r))
            .sum::<i64>()
            / 64
    };
    let (ne, sw, nw, se) = (mean(9, 9), mean(0, 0), mean(0, 9), mean(9, 0));
    assert!(
        ne > nw && ne > se && ne > sw,
        "NE {ne}, NW {nw}, SE {se}, SW {sw}"
    );
    assert!(sw < nw && sw < se, "NE {ne}, NW {nw}, SE {se}, SW {sw}");
}

#[test]
fn a_ramp_rises_to_the_east_and_to_the_north_without_transposition() {
    // 10 quanta (1 m) per cell eastwards, 3 quanta (0.3 m) per cell northwards.
    let mut n = small(vec![]);
    n.terrain = patch_with(ORIGIN, 17, 17, |i, j| {
        (10 * (i - ORIGIN.i) + 3 * (j - ORIGIN.j)) as i16
    });
    let scene = PhysicsScene::build(&n).unwrap();
    for (c, r, expect_mm) in [
        (0, 0, 0),
        (16, 0, 16_000),
        (0, 16, 4_800),
        (16, 16, 20_800),
        (5, 9, 7_700),
    ] {
        let (x, y) = node_xy(c, r);
        let got = scene.ground_z_mm(x, y).unwrap();
        assert!(
            (got - expect_mm).abs() <= 1,
            "node ({c},{r}): {got} vs {expect_mm}"
        );
    }
    // Halfway along an edge the surface is the average of the two nodes (a planar ramp).
    let (x, y) = node_xy(4, 4);
    assert!((scene.ground_z_mm(x + CELL_MM / 2, y).unwrap() - (4_000 + 1_200 + 500)).abs() <= 1);
    assert!((scene.ground_z_mm(x, y + CELL_MM / 2).unwrap() - (4_000 + 1_200 + 150)).abs() <= 1);
}

#[test]
fn mujoco_splits_cells_along_the_south_west_to_north_east_diagonal() {
    // Only the south-west node of the first cell is raised, by 10 m.
    let mut n = small(vec![]);
    n.terrain = patch_with(ORIGIN, 3, 3, |i, j| {
        if (i, j) == (ORIGIN.i, ORIGIN.j) {
            100
        } else {
            0
        }
    });
    let scene = PhysicsScene::build(&n).unwrap();
    let (x, y) = node_xy(0, 0);
    let at = |dx: i64, dy: i64| scene.ground_z_mm(x + dx, y + dy).unwrap();
    // Upper-left triangle (SW, NE, NW): h = 10 m * (1 - v) = 2.5 m. A bilinear cell would say 1.875 m.
    assert!((at(CELL_MM / 4, 3 * CELL_MM / 4) - 2_500).abs() <= 1);
    // Lower-right triangle (SW, SE, NE): h = 10 m * (1 - u) = 2.5 m.
    assert!((at(3 * CELL_MM / 4, CELL_MM / 4) - 2_500).abs() <= 1);
    // On the diagonal.
    assert!((at(CELL_MM / 2, CELL_MM / 2) - 5_000).abs() <= 1);
}

/// MuJoCo's triangulated surface in `f64`, independent of the crate's integer implementation.
fn triangulated_mm(n: &SceneNeighbourhood, c: u32, r: u32, u: f64, v: f64) -> f64 {
    let h =
        |dc: u32, dr: u32| (i64::from(n.terrain.get(c + dc, r + dr).unwrap()) * QUANTUM_MM) as f64;
    let (h00, h10, h01, h11) = (h(0, 0), h(1, 0), h(0, 1), h(1, 1));
    if v <= u {
        h00 + u * (h10 - h00) + v * (h11 - h10)
    } else {
        h00 + v * (h01 - h00) + u * (h11 - h01)
    }
}

#[test]
fn ray_heights_match_stored_samples_and_the_triangulated_surface() {
    let n = small(vec![]);
    let scene = PhysicsScene::build(&n).unwrap();

    // Every node of the 17 x 17 patch, edges and corners included.
    let mut worst_node = 0i64;
    for r in 0..17 {
        for c in 0..17 {
            let (x, y) = node_xy(c, r);
            let got = scene
                .ground_z_mm(x, y)
                .unwrap_or_else(|| panic!("no hit at node ({c},{r})"));
            let err = (got - stored_mm(&n, c, r)).abs();
            worst_node = worst_node.max(err);
            assert!(
                err <= 1,
                "node ({c},{r}): ray {got} mm, stored {} mm",
                stored_mm(&n, c, r)
            );
        }
    }

    // Between nodes: 4 x 4 positions inside every cell, against the triangulated surface and
    // against gor-core's bilinear height (the surface the 2D editor reports).
    let mut terrain = Terrain::new(chunk_spec()).unwrap();
    terrain
        .insert_chunk(
            ChunkIx::new(6, -3),
            Chunk {
                heights_q: n.terrain.heights_q.clone(),
            },
        )
        .unwrap();
    let (mut worst_tri, mut worst_bilinear) = (0.0f64, 0.0f64);
    for r in 0..16 {
        for c in 0..16 {
            for iu in 1..=4 {
                for iv in 1..=4 {
                    let (u, v) = (f64::from(iu) / 5.0, f64::from(iv) / 5.0 + 0.013);
                    let (x0, y0) = node_xy(c, r);
                    let (x, y) = (
                        x0 + (u * CELL_MM as f64) as i64,
                        y0 + (v * CELL_MM as f64) as i64,
                    );
                    let (uq, vq) = (
                        (x - x0) as f64 / CELL_MM as f64,
                        (y - y0) as f64 / CELL_MM as f64,
                    );
                    let got = scene.ground_z_mm(x, y).unwrap() as f64;
                    worst_tri = worst_tri.max((got - triangulated_mm(&n, c, r, uq, vq)).abs());
                    let bilinear = terrain.height_mm_at(PointMm::new(x, y)).unwrap() as f64;
                    worst_bilinear = worst_bilinear.max((got - bilinear).abs());
                }
            }
        }
    }
    println!("ray vs stored sample, all 289 nodes: max error {worst_node} mm");
    println!(
        "ray vs MuJoCo triangulated surface, 4096 interior points: max error {worst_tri:.3} mm"
    );
    println!(
        "ray vs gor-core bilinear height, same points: max difference {worst_bilinear:.1} mm (one increment = {QUANTUM_MM} mm)"
    );
    assert!(
        worst_tri <= 1.0,
        "ray disagrees with the triangulated surface by {worst_tri} mm"
    );
    assert!(
        worst_bilinear <= QUANTUM_MM as f64,
        "triangulated and bilinear surfaces differ by {worst_bilinear} mm"
    );

    // The covered area is exactly the sample lattice of the patch (north-east corner inclusive).
    let bounds = scene.terrain_bounds_mm();
    assert_eq!((bounds.min.x_mm, bounds.min.y_mm), node_xy(0, 0));
    assert_eq!((bounds.max.x_mm, bounds.max.y_mm), node_xy(16, 16));

    // Outside the field there is nothing to hit.
    let (west, south) = node_xy(0, 0);
    assert_eq!(scene.ground_z_mm(west - 1, south), None);
    assert_eq!(scene.ground_z_mm(node_xy(16, 16).0 + 1, south), None);
}

#[test]
fn the_widest_allowed_height_range_still_reads_back_to_a_millimetre() {
    // 16 km of range in 250 mm increments: single-precision normalised heights are at their
    // coarsest here, and the bound on the range exists so that this still holds.
    let mut n = small(vec![]);
    n.z_min_mm = -8_000_000;
    n.z_max_mm = 8_000_000;
    n.z_quantum_mm = 250;
    let mut rng = SplitMix64(42);
    for q in n.terrain.heights_q.iter_mut() {
        *q = rng.range(-32_000, 32_000) as i16; // -8000 m ..= 8000 m
    }
    // Make sure the two extremes of the range are present.
    n.terrain.heights_q[0] = -32_000;
    n.terrain.heights_q[1] = 32_000;
    let scene = PhysicsScene::build(&n).unwrap();
    let mut worst = 0i64;
    for r in 0..17 {
        for c in 0..17 {
            let (x, y) = node_xy(c, r);
            let stored = i64::from(n.terrain.get(c, r).unwrap()) * 250;
            worst = worst.max((scene.ground_z_mm(x, y).unwrap() - stored).abs());
        }
    }
    println!("16 km height range, 250 mm increments: max node error {worst} mm");
    assert!(worst <= 1);
    // One millimetre more range is refused.
    n.z_max_mm = 8_000_001;
    assert!(PhysicsScene::build(&n).is_err());
}

#[test]
fn vehicle_read_back_equals_the_position_that_was_set() {
    let mut n = small(vec![]);
    n.vehicles = vec![
        vehicle("drone-1", MotionKind::AerialWaypoints),
        vehicle("rover-1", MotionKind::GroundRoad),
    ];
    n.origin = PointMm::new(41_600_000, -3_200_017); // far down the road, not on a round number
    let mut scene = PhysicsScene::build(&n).unwrap();
    assert_eq!(
        scene.vehicle_ids(),
        vec!["drone-1".to_string(), "rover-1".to_string()]
    );

    let mut rng = SplitMix64(0x5EED_0000_0000_0001);
    let mut worst = 0i64;
    for k in 0..1000 {
        let id = if k % 2 == 0 { "drone-1" } else { "rover-1" };
        let pos = PosMm::new(
            rng.range(-90_000_000, 90_000_000),
            rng.range(-90_000_000, 90_000_000),
            rng.range(-50_000, 3_000_000),
        );
        assert!(scene.set_vehicle_pos(id, pos));
        let back = scene.vehicle_pos(id).unwrap();
        let err = (back.x_mm - pos.x_mm)
            .abs()
            .max((back.y_mm - pos.y_mm).abs())
            .max((back.z_mm - pos.z_mm).abs());
        worst = worst.max(err);
        assert!(err <= 1, "{id}: set {pos:?}, read back {back:?}");
    }
    println!("vehicle read-back over 1000 random positions up to +-90 km: max error {worst} mm");

    // The other vehicle did not move; unknown vehicles are reported, not invented.
    let drone = scene.vehicle_pos("drone-1").unwrap();
    assert!(scene.set_vehicle_pos("rover-1", PosMm::new(0, 0, 0)));
    assert_eq!(scene.vehicle_pos("drone-1").unwrap(), drone);
    assert!(!scene.set_vehicle_pos("ghost", PosMm::new(0, 0, 0)));
    assert!(!scene.set_vehicle_yaw_mdeg("ghost", 0));
    assert_eq!(scene.vehicle_pos("ghost"), None);
}

#[test]
fn yaw_turns_a_vehicle_without_moving_it() {
    let mut n = small(vec![]);
    n.vehicles = vec![vehicle("rover-1", MotionKind::GroundRoad)];
    let mut scene = PhysicsScene::build(&n).unwrap();
    let pos = PosMm::new(1_700_000, -700_000, 30_000);
    assert!(scene.set_vehicle_pos("rover-1", pos));
    assert!(scene.set_vehicle_yaw_mdeg("rover-1", 90_000));
    assert_eq!(scene.vehicle_pos("rover-1"), Some(pos));
    // The chassis geom's local +x axis now points north (+y): column 0 of its rotation matrix.
    let gid = scene
        .model()
        .name_to_id(MjtObjBase::mjOBJ_GEOM, "vehicle:rover-1:chassis")
        .unwrap();
    let m = scene.data().geom_xmat()[gid];
    assert!(
        m[0].abs() < 1e-9 && (m[3] - 1.0).abs() < 1e-9,
        "x axis is ({}, {})",
        m[0],
        m[3]
    );
}

#[test]
fn vehicle_parts_are_built_from_primitives_and_are_findable() {
    let mut n = small(vec![]);
    n.vehicles = vec![
        vehicle("drone-1", MotionKind::AerialWaypoints),
        vehicle("rover-1", MotionKind::GroundRoad),
    ];
    let mut scene = PhysicsScene::build(&n).unwrap();
    let stats = scene.stats();
    assert_eq!(stats.vehicle_count, 2);
    assert_eq!(stats.n_bodies, 1 + 2, "world + two mocap bodies");
    let model = scene.model();
    let id = |name: &str| model.name_to_id(MjtObjBase::mjOBJ_GEOM, name);
    assert!(id("vehicle:drone-1:rotor_ne").is_some() && id("vehicle:drone-1:hub").is_some());
    let beacon = id("vehicle:drone-1:marker_beacon").unwrap();
    let pole = id("vehicle:drone-1:marker_pole").unwrap();
    // A short pole and a small beacon: a tall pole is a vertical line through the sky.
    let pole_top = model.geom_pos()[pole][2] + model.geom_size()[pole][1];
    assert!(
        pole_top > 3.0 && pole_top <= 8.0 + 1e-9,
        "the marker pole reaches {pole_top} m above the drone, at most 8 m"
    );
    assert!(
        model.geom_pos()[beacon][2] <= 8.0 + 1e-9 && model.geom_size()[beacon][0] <= 1.5,
        "the beacon is small and at most 8 m up"
    );
    assert!(id("vehicle:rover-1:chassis").is_some());

    // Posed above the terrain, a downward solid ray finds the drone's hub; the height-field query ignores it.
    let (x, y) = node_xy(8, 8);
    let ground = scene.ground_z_mm(x, y).unwrap();
    assert!(scene.set_vehicle_pos("drone-1", PosMm::new(x, y, ground + 50_000)));
    let hit = scene
        .cast_ray(PosMm::new(x, y, ground + 200_000), [0.0, 0.0, -1.0], true)
        .unwrap();
    assert_eq!(hit.target, RayTarget::Vehicle("drone-1".into()));
    assert!(
        (hit.point.z_mm - (ground + 50_000 + 45)).abs() <= 2,
        "hits the top of the hub: {hit:?}"
    );
    assert_eq!(scene.ground_z_mm(x, y), Some(ground));
    // The visual-only marker is in the way for a ray that includes it.
    let marker = scene
        .cast_ray(PosMm::new(x, y, ground + 200_000), [0.0, 0.0, -1.0], false)
        .unwrap();
    assert_eq!(marker.target, RayTarget::Vehicle("drone-1".into()));
    assert!(
        marker.point.z_mm > hit.point.z_mm + 5_000,
        "the 8 m pole reaches above the hub: {marker:?}"
    );
}

#[test]
fn view_settings_are_explicit_and_scale_with_the_patch() {
    let n = small(vec![]);
    let scene = PhysicsScene::build(&n).unwrap();
    let model = scene.model();
    let extent = model.stat().extent;
    assert!(
        (extent - 256.0).abs() < 1e-6,
        "extent {extent} should be the 256 m side of the patch"
    );
    let (near, far) = (
        f64::from(model.vis().map.znear) * extent,
        f64::from(model.vis().map.zfar) * extent,
    );
    assert!((near - 0.2).abs() < 1e-3, "near plane {near} m");
    assert!(
        far >= 3000.0,
        "far plane {far} m must clear a 3 km overview"
    );
    assert!(model.vis().global.offwidth >= 1920 && model.vis().global.offheight >= 1080);

    // A 4 km patch scales the extent and the far plane with it.
    let big = PhysicsScene::build(&neighbourhood(SampleIx::new(0, 0), 257, 257, vec![])).unwrap();
    let e = big.model().stat().extent;
    assert!((e - 4096.0).abs() < 1e-6);
    assert!(f64::from(big.model().vis().map.zfar) * e >= 16_000.0 - 1.0);

    // Options reach the model.
    let opts = SceneOptions {
        shadows: true,
        msaa_samples: 8,
        offscreen_width: 2560,
        offscreen_height: 1440,
    };
    let custom = PhysicsScene::build_with(&n, &opts).unwrap();
    assert!(custom.model_xml().contains("castshadow=\"true\""));
    assert_eq!(custom.model().vis().global.offwidth, 2560);
    assert_eq!(custom.model().vis().quality.offsamples, 8);
    assert!(!scene.model_xml().contains("castshadow=\"true\""));
}
