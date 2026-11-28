//! Edit consistency and in-place terrain updates.

mod common;

use common::*;
use gor_core::entity::{Entity, EntityStatus};
use gor_core::geom::{PointMm, PosMm};
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{HeightPatch, MISSING_Q, SampleIx};
use gor_core::world::{World, WorldData};
use gor_physics::{PhysicsError, PhysicsScene, RayTarget, neighbourhood_for};
use mujoco_rs::prelude::MjtObjBase;

const GROUND_MM: i64 = 10_000; // the flat test terrain is 100 quanta = 10 m everywhere

/// A flat 512 m world (2 x 2 chunks) with the given entities.
fn flat_world(entities: Vec<Entity>) -> World {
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

fn scene_of(world: &World) -> PhysicsScene {
    let n = neighbourhood_for(world, PointMm::from_m(256, 256), 256_000, 1, &[]);
    PhysicsScene::build(&n).unwrap()
}

fn base_entities() -> Vec<Entity> {
    vec![
        tower("tower", PointMm::from_m(64, 128), EntityStatus::Standing),
        house("house", PointMm::from_m(160, 64)),
        barrier("barrier", PointMm::from_m(100, 200), EntityStatus::Intact),
        barrier("barrier-open", PointMm::from_m(60, 30), EntityStatus::Open),
        debris("debris", PointMm::from_m(200, 200)),
    ]
}

fn obstacle_ids(world: &World) -> Vec<String> {
    let mut ids: Vec<String> = world
        .entities
        .values()
        .filter(|e| e.is_obstacle())
        .map(|e| e.id.to_string())
        .collect();
    ids.sort();
    ids
}

fn all_ids(world: &World) -> Vec<String> {
    let mut ids: Vec<String> = world.entities.keys().map(|id| id.to_string()).collect();
    ids.sort();
    ids
}

fn solid_down(scene: &mut PhysicsScene, x_mm: i64, y_mm: i64) -> gor_physics::RayHit {
    scene
        .cast_ray(PosMm::new(x_mm, y_mm, 100_000), [0.0, 0.0, -1.0], true)
        .expect("a ray from above always hits")
}

#[test]
fn colliders_are_exactly_the_obstacles_and_a_removed_house_leaves_no_ghost() {
    let mut world = flat_world(base_entities());
    let mut scene = scene_of(&world);

    // Every entity is drawn; only the obstacles collide. The open barrier is drawn and has no collision geometry.
    assert_eq!(scene.entity_ids(), all_ids(&world));
    assert_eq!(scene.collider_entity_ids(), obstacle_ids(&world));
    assert!(scene.entity_ids().contains(&"barrier-open".to_string()));
    assert!(
        !scene
            .collider_entity_ids()
            .contains(&"barrier-open".to_string())
    );
    assert_eq!(scene.stats().entity_count, 5);

    // The house is hit from above, on its roof; a ray over bare ground hits terrain.
    let (hx, hy) = (160_000, 64_000);
    let hit = solid_down(&mut scene, hx, hy);
    assert_eq!(hit.target, RayTarget::Entity("house".into()));
    assert!(
        (hit.point.z_mm - (GROUND_MM + 6_000)).abs() <= 1,
        "roof at 6 m above the ground: {hit:?}"
    );
    assert_eq!(
        solid_down(&mut scene, 400_000, 400_000).target,
        RayTarget::Terrain
    );

    // Remove the house and rebuild: gone from the drawn list, the collider list and every ray.
    world.entities.retain(|id, _| id.as_str() != "house");
    let mut after = scene_of(&world);
    assert_eq!(after.entity_ids(), all_ids(&world));
    assert_eq!(after.collider_entity_ids(), obstacle_ids(&world));
    assert!(
        !after.entity_ids().contains(&"house".to_string()),
        "no drawn house"
    );
    assert!(
        !after.collider_entity_ids().contains(&"house".to_string()),
        "no invisible collider"
    );
    assert_eq!(solid_down(&mut after, hx, hy).target, RayTarget::Terrain);
    assert_eq!(
        after
            .cast_ray(PosMm::new(hx, hy, 100_000), [0.0, 0.0, -1.0], false)
            .unwrap()
            .target,
        RayTarget::Terrain
    );
    let model = after.model();
    assert!(
        model
            .name_to_id(MjtObjBase::mjOBJ_BODY, "entity:house")
            .is_none()
    );
    assert!(
        model
            .name_to_id(MjtObjBase::mjOBJ_GEOM, "entity:house")
            .is_none()
    );
    assert_eq!(after.stats().entity_count, 4);
}

#[test]
fn an_open_barrier_is_drawn_but_has_no_collision() {
    let mut world = flat_world(base_entities());
    let mut scene = scene_of(&world);
    // A downward ray over each barrier's centre.
    let (bx, by) = (100_000, 200_000);
    assert_eq!(
        solid_down(&mut scene, bx, by).target,
        RayTarget::Entity("barrier".into())
    );
    let (ox, oy) = (60_000, 30_000);
    assert_eq!(
        solid_down(&mut scene, ox, oy).target,
        RayTarget::Terrain,
        "an open barrier does not block"
    );
    // A ray that includes visual geometry still sees it, so it is drawn.
    let seen = scene
        .cast_ray(PosMm::new(ox, oy, 100_000), [0.0, 0.0, -1.0], false)
        .unwrap();
    assert_eq!(seen.target, RayTarget::Entity("barrier-open".into()));

    // Opening the barrier removes it from the colliders and keeps it drawn.
    world
        .entities
        .get_mut(&gor_core::ids::EntityId::new("barrier").unwrap())
        .unwrap()
        .status = EntityStatus::Open;
    let mut opened = scene_of(&world);
    assert_eq!(opened.collider_entity_ids(), obstacle_ids(&world));
    assert!(opened.entity_ids().contains(&"barrier".to_string()));
    assert!(
        !opened
            .collider_entity_ids()
            .contains(&"barrier".to_string())
    );
    assert_eq!(solid_down(&mut opened, bx, by).target, RayTarget::Terrain);
}

/// First thing hit by a horizontal ray, as (target, coordinate along the ray's axis in mm).
fn horizontal(scene: &mut PhysicsScene, from: PosMm, dir: [f64; 3]) -> Option<(RayTarget, i64)> {
    scene.cast_ray(from, dir, true).map(|h| {
        (
            h.target,
            if dir[0] != 0.0 {
                h.point.x_mm
            } else {
                h.point.y_mm
            },
        )
    })
}

#[test]
fn a_fallen_tower_lies_along_x_and_a_standing_one_does_not() {
    let base = PointMm::from_m(64, 128);
    let standing_world = flat_world(vec![tower("tower", base, EntityStatus::Standing)]);
    let mut standing = scene_of(&standing_world);
    let fallen_world = flat_world(vec![tower("tower", base, EntityStatus::Fallen)]);
    let mut fallen = scene_of(&fallen_world);

    // A horizontal ray 0.4 m above the ground, coming in from the east along -x.
    let from = PosMm::new(base.x_mm + 40_000, base.y_mm, GROUND_MM + 400);
    let west = [-1.0, 0.0, 0.0];
    let (target, x) = horizontal(&mut standing, from, west).expect("the standing mast is hit");
    assert_eq!(target, RayTarget::Entity("tower".into()));
    assert!(
        (x - (base.x_mm + 400)).abs() <= 2,
        "standing: the mast's surface is its radius from the base, got x = {x}"
    );
    let (target, x) = horizontal(&mut fallen, from, west).expect("the fallen mast is hit");
    assert_eq!(target, RayTarget::Entity("tower".into()));
    assert!(
        (x - (base.x_mm + 30_000)).abs() <= 2,
        "fallen: the mast's free end is its height from the base, got x = {x}"
    );

    // It lies on the ground: 0.8 m tall, so a ray 1.5 m up passes over it, while the standing mast is still in the way.
    let high = PosMm::new(base.x_mm + 40_000, base.y_mm, GROUND_MM + 1_500);
    assert_eq!(horizontal(&mut fallen, high, west), None);
    assert!(horizontal(&mut standing, high, west).is_some());

    // The footprint matches `Shape::local_footprint_mm`: strip from the base, 30 m long, 0.8 m wide.
    for (scene, along_x) in [(&fallen, true), (&standing, false)] {
        let m = scene.model();
        let gid = m
            .name_to_id(MjtObjBase::mjOBJ_GEOM, "entity:tower")
            .unwrap();
        let size = m.geom_size()[gid];
        assert!(
            (size[0] - 0.4).abs() < 1e-9 && (size[1] - 15.0).abs() < 1e-9,
            "radius 0.4 m, half length 15 m: {size:?}"
        );
        let axis = {
            let r = scene.data().geom_xmat()[gid];
            [r[2], r[5], r[8]] // the geom's local z axis, the cylinder axis
        };
        let centre = scene.data().geom_xpos()[gid];
        if along_x {
            assert!((axis[0].abs() - 1.0).abs() < 1e-9, "axis {axis:?}");
            assert!(
                (centre[0]
                    - (base.x_mm as f64 / 1000.0 - scene.origin().x_mm as f64 / 1000.0 + 15.0))
                    .abs()
                    < 1e-9
            );
        } else {
            assert!((axis[2].abs() - 1.0).abs() < 1e-9, "axis {axis:?}");
        }
    }

    // Yaw 90 degrees turns the fallen mast to lie along +y.
    let mut turned_world = flat_world(vec![tower("tower", base, EntityStatus::Fallen)]);
    turned_world
        .entities
        .get_mut(&gor_core::ids::EntityId::new("tower").unwrap())
        .unwrap()
        .yaw_mdeg = 90_000;
    let mut turned = scene_of(&turned_world);
    let from = PosMm::new(base.x_mm, base.y_mm + 40_000, GROUND_MM + 400);
    let (target, y) = horizontal(&mut turned, from, [0.0, -1.0, 0.0]).unwrap();
    assert_eq!(target, RayTarget::Entity("tower".into()));
    assert!((y - (base.y_mm + 30_000)).abs() <= 2, "got y = {y}");
}

#[test]
fn entities_stand_on_the_surface_mujoco_ray_casts_see() {
    // On sloping terrain the body origin sits on the triangulated surface at the entity's position.
    let n = neighbourhood(
        SampleIx::new(0, 0),
        17,
        17,
        vec![debris("pile", PointMm::new(100_000, 140_000))],
    );
    let mut scene = PhysicsScene::build(&n).unwrap();
    let gid = scene
        .model()
        .name_to_id(MjtObjBase::mjOBJ_BODY, "entity:pile")
        .unwrap();
    let body_z_mm = (scene.data().xpos()[gid][2] * 1000.0).round() as i64;
    assert_eq!(body_z_mm, scene.ground_z_mm(100_000, 140_000).unwrap());
    // The dome rises 1.5 m above its base.
    let hit = solid_down(&mut scene, 100_000, 140_000);
    assert_eq!(hit.target, RayTarget::Entity("pile".into()));
    assert!((hit.point.z_mm - (body_z_mm + 1_500)).abs() <= 2);
}

// ---------------------------------------------------------------------------------------------
// Terrain updates
// ---------------------------------------------------------------------------------------------

const ORIGIN: SampleIx = SampleIx { i: 96, j: -48 };

fn node_xy(c: u32, r: u32) -> (i64, i64) {
    (
        (ORIGIN.i + i64::from(c)) * CELL_MM,
        (ORIGIN.j + i64::from(r)) * CELL_MM,
    )
}

/// Terrain plus a house in the middle, a tower outside the block that gets raised, a route that
/// crosses the block and a vehicle.
fn edited_scene_input() -> SceneNeighbourhood {
    let (hx, hy) = node_xy(8, 8);
    let (tx, ty) = node_xy(2, 2);
    let mut n = neighbourhood(
        ORIGIN,
        17,
        17,
        vec![
            house("house", PointMm::new(hx, hy)),
            tower("tower", PointMm::new(tx, ty), EntityStatus::Standing),
        ],
    );
    n.routes = vec![polyline(
        "road",
        &[(1600, -800), (1700, -700), (1820, -640)],
        vec![(1, 2)],
    )];
    n.vehicles = vec![vehicle("drone-1", MotionKind::AerialWaypoints)];
    n
}

/// The 5 x 5 block of samples (6..=10, 6..=10) raised by 100 quanta (10 m).
fn raised_block(n: &SceneNeighbourhood) -> HeightPatch {
    let origin = SampleIx::new(ORIGIN.i + 6, ORIGIN.j + 6);
    patch_with(origin, 5, 5, |i, j| {
        let (c, r) = ((i - ORIGIN.i) as u32, (j - ORIGIN.j) as u32);
        n.terrain.get(c, r).unwrap() + 100
    })
}

fn apply_block(n: &SceneNeighbourhood, block: &HeightPatch) -> SceneNeighbourhood {
    let mut edited = n.clone();
    for r in 0..block.rows {
        for c in 0..block.cols {
            let (gc, gr) = (
                (block.origin.i - ORIGIN.i) as u32 + c,
                (block.origin.j - ORIGIN.j) as u32 + r,
            );
            edited.terrain.heights_q[gr as usize * 17 + gc as usize] = block.get(c, r).unwrap();
        }
    }
    edited
}

fn all_nodes(scene: &PhysicsScene) -> Vec<Option<i64>> {
    (0..17)
        .flat_map(|r| (0..17).map(move |c| (c, r)))
        .map(|(c, r)| {
            let (x, y) = node_xy(c, r);
            scene.ground_z_mm(x, y)
        })
        .collect()
}

#[test]
fn update_terrain_changes_the_patch_and_nothing_else() {
    let n = edited_scene_input();
    let mut scene = PhysicsScene::build(&n).unwrap();
    let before = all_nodes(&scene);
    let hfield_before = scene.model().hfield_data().to_vec();
    let size_before = scene.model().hfield_size()[0];
    assert_eq!(scene.terrain_generation(), 0);

    let block = raised_block(&n);
    assert_eq!(
        scene.update_terrain(&block).unwrap(),
        25,
        "25 samples changed"
    );
    assert_eq!(scene.terrain_generation(), 1);
    let after = all_nodes(&scene);

    let mut inside = 0;
    for r in 0..17u32 {
        for c in 0..17u32 {
            let k = (r * 17 + c) as usize;
            if (6..=10).contains(&c) && (6..=10).contains(&r) {
                inside += 1;
                let rise = after[k].unwrap() - before[k].unwrap();
                assert!((rise - 10_000).abs() <= 1, "node ({c},{r}) rose {rise} mm");
            } else {
                assert_eq!(
                    after[k], before[k],
                    "node ({c},{r}) outside the patch must not change"
                );
            }
        }
    }
    assert_eq!(inside, 25);

    // Same normalisation: the field's size and every sample outside the block are bit-identical.
    assert_eq!(scene.model().hfield_size()[0], size_before);
    let hfield_after = scene.model().hfield_data();
    let changed = hfield_before
        .iter()
        .zip(hfield_after)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, 25);

    // Writing the same values again changes nothing and does not ask for a re-upload.
    assert_eq!(scene.update_terrain(&block).unwrap(), 0);
    assert_eq!(scene.terrain_generation(), 1);
}

#[test]
fn an_updated_scene_equals_a_scene_built_from_the_edited_terrain() {
    let n = edited_scene_input();
    let block = raised_block(&n);
    let edited = apply_block(&n, &block);

    let mut updated = PhysicsScene::build(&n).unwrap();
    updated.update_terrain(&block).unwrap();
    let rebuilt = PhysicsScene::build(&edited).unwrap();

    // The text, the heights, and every body and geom: entities and route pieces were re-seated.
    assert_eq!(updated.model_xml(), rebuilt.model_xml());
    assert_eq!(updated.model().hfield_data(), rebuilt.model().hfield_data());
    let (a, b) = (updated.model(), rebuilt.model());
    assert_eq!(a.ffi().ngeom, b.ffi().ngeom);
    let close = |x: &[f64], y: &[f64], what: &str, i: usize| {
        for (p, q) in x.iter().zip(y) {
            assert!((p - q).abs() < 1e-9, "{what}[{i}]: {x:?} vs {y:?}");
        }
    };
    for (i, (p, q)) in a.body_pos().iter().zip(b.body_pos()).enumerate() {
        close(p, q, "body_pos", i);
    }
    for i in 0..a.ffi().ngeom as usize {
        close(&a.geom_pos()[i], &b.geom_pos()[i], "geom_pos", i);
        close(&a.geom_quat()[i], &b.geom_quat()[i], "geom_quat", i);
        close(&a.geom_size()[i], &b.geom_size()[i], "geom_size", i);
        close(&a.geom_aabb()[i], &b.geom_aabb()[i], "geom_aabb", i);
        close(
            &[a.geom_rbound()[i]],
            &[b.geom_rbound()[i]],
            "geom_rbound",
            i,
        );
        close(
            &updated.data().geom_xpos()[i],
            &rebuilt.data().geom_xpos()[i],
            "geom_xpos",
            i,
        );
    }
    assert_eq!(all_nodes(&updated), all_nodes(&rebuilt));

    // The house moved up with the ground it stands on; the tower, outside the block, did not.
    let z = |s: &PhysicsScene, name: &str| {
        let id = s.model().name_to_id(MjtObjBase::mjOBJ_BODY, name).unwrap();
        s.data().xpos()[id][2]
    };
    let original = PhysicsScene::build(&n).unwrap();
    assert!((z(&updated, "entity:house") - z(&original, "entity:house") - 10.0).abs() < 2e-3);
    assert_eq!(z(&updated, "entity:tower"), z(&original, "entity:tower"));
}

#[test]
fn a_rejected_update_leaves_the_scene_untouched() {
    let n = edited_scene_input();
    let mut scene = PhysicsScene::build(&n).unwrap();
    let (xml, hfield) = (
        scene.model_xml().to_string(),
        scene.model().hfield_data().to_vec(),
    );

    let mut missing = raised_block(&n);
    missing.heights_q[3] = MISSING_Q;
    missing.heights_q[7] = MISSING_Q;
    assert!(matches!(
        scene.update_terrain(&missing),
        Err(PhysicsError::MissingSamples {
            missing: 2,
            total: 25
        })
    ));

    let mut too_high = raised_block(&n);
    too_high.heights_q[0] = i16::MAX;
    assert!(matches!(
        scene.update_terrain(&too_high),
        Err(PhysicsError::HeightOutOfRange { count: 1, .. })
    ));

    let mut outside = raised_block(&n);
    outside.origin = SampleIx::new(ORIGIN.i + 14, ORIGIN.j + 6); // sticks out past the east edge
    let err = scene.update_terrain(&outside).unwrap_err();
    assert!(
        matches!(err, PhysicsError::UpdateOutsideGrid { .. }),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("not inside the scene's height field"),
        "{err}"
    );

    let mut short = raised_block(&n);
    short.heights_q.pop();
    assert!(matches!(
        scene.update_terrain(&short),
        Err(PhysicsError::PatchSizeMismatch {
            expected: 25,
            found: 24,
            ..
        })
    ));
    let empty = HeightPatch {
        origin: ORIGIN,
        cols: 0,
        rows: 0,
        heights_q: vec![],
    };
    assert!(scene.update_terrain(&empty).is_err());

    assert_eq!(scene.model_xml(), xml);
    assert_eq!(scene.model().hfield_data(), hfield.as_slice());
    assert_eq!(scene.terrain_generation(), 0);

    // A single-sample brush is a legitimate update (unlike a 1 x 1 scene).
    let one = patch_with(SampleIx::new(ORIGIN.i + 3, ORIGIN.j + 3), 1, 1, |_, _| 150);
    assert_eq!(scene.update_terrain(&one).unwrap(), 1);
    let (x, y) = node_xy(3, 3);
    assert!((scene.ground_z_mm(x, y).unwrap() - 15_000).abs() <= 1);
}
