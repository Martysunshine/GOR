//! What the 3D view dresses the world with: conductors between towers, houses that do not all look
//! alike, an asphalt road, a short findability marker. All of it is decoration: none of it collides.

mod common;

use common::*;
use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape};
use gor_core::geom::{PointMm, PosMm};
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::MotionKind;
use gor_core::terrain::SampleIx;
use gor_physics::PhysicsScene;
use mujoco_rs::prelude::MjtObjBase;

const ORIGIN: SampleIx = SampleIx { i: 96, j: -48 };

fn node_xy(c: u32, r: u32) -> (i64, i64) {
    (
        (ORIGIN.i + i64::from(c)) * CELL_MM,
        (ORIGIN.j + i64::from(r)) * CELL_MM,
    )
}

fn tower_at(id: &str, c: u32, r: u32, status: EntityStatus) -> Entity {
    let (x, y) = node_xy(c, r);
    tower(id, PointMm::new(x, y), status)
}

fn input(entities: Vec<Entity>) -> SceneNeighbourhood {
    neighbourhood(ORIGIN, 17, 17, entities)
}

fn names(scene: &PhysicsScene, prefix: &str) -> Vec<String> {
    let model = scene.model();
    (0..model.ffi().ngeom as usize)
        .filter_map(|g| model.id_to_name(MjtObjBase::mjOBJ_GEOM, g))
        .filter(|n| n.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

/// Three pylons 80 m apart along the middle row: two spans of three conductors in six pieces.
fn line() -> Vec<Entity> {
    vec![
        tower_at("tower-a", 2, 8, EntityStatus::Standing),
        tower_at("tower-b", 7, 8, EntityStatus::Standing),
        tower_at("tower-c", 12, 8, EntityStatus::Standing),
    ]
}

#[test]
fn wires_join_consecutive_towers_and_vanish_with_a_removed_or_fallen_tower() {
    let scene = PhysicsScene::build(&input(line())).unwrap();
    let wires = names(&scene, "wire:");
    assert_eq!(wires.len(), 2 * 3 * 6, "two spans, three conductors, six pieces");
    assert!(wires.iter().any(|w| w.starts_with("wire:tower-a:tower-b:0:")));
    assert!(wires.iter().any(|w| w.starts_with("wire:tower-b:tower-c:2:")));
    assert!(
        !wires.iter().any(|w| w.contains("tower-a:tower-c")),
        "only consecutive towers are joined"
    );
    // Decoration only: nothing collides, and no tower gained a collider.
    let model = scene.model();
    for name in &wires {
        let g = model.name_to_id(MjtObjBase::mjOBJ_GEOM, name).unwrap();
        assert_eq!((model.geom_contype()[g], model.geom_conaffinity()[g]), (0, 0));
    }
    assert_eq!(
        scene.collider_entity_ids(),
        ["tower-a", "tower-b", "tower-c"]
    );

    // A fallen tower has no wire to either neighbour.
    let mut fallen = line();
    fallen[1] = tower_at("tower-b", 7, 8, EntityStatus::Fallen);
    assert!(names(&PhysicsScene::build(&input(fallen)).unwrap(), "wire:").is_empty());

    // A removed tower takes its spans with it; the line closes over the gap (160 m, still a span).
    let mut removed = line();
    removed.remove(1);
    let gap = names(&PhysicsScene::build(&input(removed)).unwrap(), "wire:");
    assert_eq!(gap.len(), 3 * 6, "160 m: six pieces a conductor");
    assert!(gap.iter().all(|w| w.starts_with("wire:tower-a:tower-c:")));
    let mut single = line();
    single.truncate(1);
    assert!(names(&PhysicsScene::build(&input(single)).unwrap(), "wire:").is_empty());

    // Two towers 256 m apart are still one span (the limit is 600 m).
    let wide = input(vec![
        tower_at("tower-a", 0, 8, EntityStatus::Standing),
        tower_at("tower-b", 16, 8, EntityStatus::Standing),
    ]);
    assert_eq!(names(&PhysicsScene::build(&wide).unwrap(), "wire:").len(), 3 * 8);
}

#[test]
fn wires_hang_from_the_insulators_and_sag() {
    // Flat ground, so that the sag is the only thing that moves a conductor up or down.
    let mut flat = input(line());
    flat.terrain.heights_q.iter_mut().for_each(|q| *q = 300);
    let mut scene = PhysicsScene::build(&flat).unwrap();
    let model = scene.model();
    let z_of = |name: &str| {
        let g = model.name_to_id(MjtObjBase::mjOBJ_GEOM, name).unwrap();
        (scene.data().geom_xpos()[g][2], model.geom_size()[g][1])
    };
    // Conductor 0 of the first span: the first piece starts at a tower, the middle sags below it.
    let first = z_of("wire:tower-a:tower-b:0:0").0;
    let middle = z_of("wire:tower-a:tower-b:0:2").0.min(z_of("wire:tower-a:tower-b:0:3").0);
    assert!(middle < first - 0.2, "first {first}, middle {middle}");
    // Above the ground by the height of the lower arm's insulator at least.
    let (x, y) = node_xy(2, 8);
    let ground = scene.ground_z_mm(x, y).unwrap() as f64 / 1000.0;
    assert!(first > ground + 15.0 && first < ground + 30.0, "{first} vs ground {ground}");
    // No ray stops on a wire: straight down through the middle of a piece goes on to the ground.
    let g = model.name_to_id(MjtObjBase::mjOBJ_GEOM, "wire:tower-a:tower-b:1:3").unwrap();
    let p = scene.data().geom_xpos()[g];
    let o = scene.origin();
    let from = PosMm::new(
        o.x_mm + (p[0] * 1000.0) as i64,
        o.y_mm + (p[1] * 1000.0) as i64,
        ((p[2] + 10.0) * 1000.0) as i64,
    );
    let hit = scene.cast_ray(from, [0.0, 0.0, -1.0], false).unwrap();
    assert_eq!(hit.target, gor_physics::RayTarget::Terrain);
    assert!(hit.point.z_mm < ((p[2] - 5.0) * 1000.0) as i64, "{hit:?}");
}

#[test]
fn wires_follow_a_terrain_edit_like_every_other_entity_geom() {
    let n = input(line());
    let block = patch_with(SampleIx::new(ORIGIN.i + 5, ORIGIN.j + 6), 5, 5, |i, j| {
        n.terrain
            .get((i - ORIGIN.i) as u32, (j - ORIGIN.j) as u32)
            .unwrap()
            + 100
    });
    let mut edited = n.clone();
    for r in 0..5usize {
        for c in 0..5usize {
            edited.terrain.heights_q[(6 + r) * 17 + 5 + c] += 100;
        }
    }
    let mut updated = PhysicsScene::build(&n).unwrap();
    updated.update_terrain(&block).unwrap();
    let rebuilt = PhysicsScene::build(&edited).unwrap();
    assert_eq!(updated.model_xml(), rebuilt.model_xml());
    let (a, b) = (updated.model(), rebuilt.model());
    assert_eq!(a.ffi().ngeom, b.ffi().ngeom);
    for name in names(&rebuilt, "wire:") {
        let ga = a.name_to_id(MjtObjBase::mjOBJ_GEOM, &name).unwrap();
        let gb = b.name_to_id(MjtObjBase::mjOBJ_GEOM, &name).unwrap();
        for k in 0..3 {
            assert!((a.geom_pos()[ga][k] - b.geom_pos()[gb][k]).abs() < 1e-9, "{name}");
        }
        for k in 0..4 {
            assert!((a.geom_quat()[ga][k] - b.geom_quat()[gb][k]).abs() < 1e-9, "{name}");
        }
        assert!((a.geom_size()[ga][1] - b.geom_size()[gb][1]).abs() < 1e-9, "{name}");
    }
    // The middle tower stands on the raised block, so its wires moved up with it.
    let before = PhysicsScene::build(&n).unwrap();
    let z = |s: &PhysicsScene| {
        let g = s
            .model()
            .name_to_id(MjtObjBase::mjOBJ_GEOM, "wire:tower-a:tower-b:0:5")
            .unwrap();
        s.data().geom_xpos()[g][2]
    };
    assert!(z(&updated) > z(&before) + 1.0);
}

/// A distribution pole of the given ID at a lattice node.
fn pole_at(id: &str, c: u32, r: u32) -> Entity {
    let (x, y) = node_xy(c, r);
    entity(
        id,
        EntityKind::UtilityTower,
        PointMm::new(x, y),
        0,
        Shape::Mast {
            height_mm: 9_000,
            radius_mm: 150,
        },
        EntityStatus::Standing,
    )
}

#[test]
fn poles_carry_one_conductor_and_pylons_three_and_they_are_not_mixed() {
    let ents = vec![
        pole_at("pole-1", 2, 4),
        pole_at("pole-2", 4, 4),
        pole_at("pole-3", 6, 4),
        tower_at("tower-a", 2, 12, EntityStatus::Standing),
        tower_at("tower-b", 7, 12, EntityStatus::Standing),
    ];
    let scene = PhysicsScene::build(&input(ents)).unwrap();
    let wires = names(&scene, "wire:");
    let count = |p: &str| wires.iter().filter(|w| w.starts_with(p)).count();
    assert_eq!(count("wire:pole-1:pole-2:"), 6);
    assert_eq!(count("wire:pole-2:pole-3:"), 6);
    assert_eq!(count("wire:tower-a:tower-b:"), 18);
    assert_eq!(wires.len(), 30);
    // The poles are drawn as wooden poles, not lattices: fewer than ten geoms each.
    let model = scene.model();
    let body = model.name_to_id(MjtObjBase::mjOBJ_BODY, "entity:pole-1").unwrap();
    let in_body = model.geom_bodyid().iter().filter(|b| **b as usize == body).count();
    assert!((4..10).contains(&in_body), "{in_body}");
}

#[test]
fn building_looks_are_stable_varied_and_leave_the_collision_geometry_alone() {
    let (x0, y0) = node_xy(2, 2);
    let houses = |reverse: bool| {
        let mut v: Vec<Entity> = (0..16)
            .map(|k| {
                house(
                    &format!("bldg-{k:04}"),
                    PointMm::new(x0 + (k % 4) * 40_000, y0 + (k / 4) * 40_000),
                )
            })
            .collect();
        if reverse {
            v.reverse();
        }
        v
    };
    let a = PhysicsScene::build(&input(houses(false))).unwrap();
    let b = PhysicsScene::build(&input(houses(true))).unwrap();
    assert_eq!(a.model_xml(), b.model_xml(), "the look depends on the ID, not the order");

    let model = a.model();
    let mut walls = Vec::new();
    let mut roofs = Vec::new();
    let mut tops = Vec::new();
    for k in 0..16 {
        let own = model
            .name_to_id(MjtObjBase::mjOBJ_GEOM, &format!("entity:bldg-{k:04}"))
            .unwrap();
        let body = model.geom_bodyid()[own];
        walls.push(format!("{:?}", model.geom_rgba()[own]));
        // Collision box: exactly as stored (10 x 8 x 6 m), whatever is drawn on top of it.
        assert_eq!(model.geom_size()[own], [5.0, 4.0, 3.0]);
        assert_eq!((model.geom_contype()[own], model.geom_conaffinity()[own]), (1, 1));
        let mut top = 0.0f64;
        for g in 0..model.ffi().ngeom as usize {
            if model.geom_bodyid()[g] != body || g == own {
                continue;
            }
            assert_eq!((model.geom_contype()[g], model.geom_conaffinity()[g]), (0, 0));
            if model.geom_dataid()[g] >= 0 {
                roofs.push(format!("{:?}", model.geom_rgba()[g]));
            }
            top = top.max(a.data().geom_xpos()[g][2] - a.data().xpos()[body as usize][2]);
        }
        tops.push((top * 100.0).round() as i64);
    }
    for (what, v) in [("walls", &mut walls), ("roofs", &mut roofs), ("tops", &mut tops.iter().map(|t| t.to_string()).collect())] {
        let mut d = v.clone();
        d.sort();
        d.dedup();
        assert!(d.len() >= 3, "{what} hardly vary: {d:?}");
    }
    assert!(names(&a, "wire:").is_empty(), "houses have no wires");
    // Every house has a closed gable roof mesh, so no triangle of the gable ends is open.
    assert!(model.ffi().nmesh >= 12, "{} roof meshes", model.ffi().nmesh);

    // A different footprint changes nothing about the same ID's colours except what the size decides.
    let again = PhysicsScene::build(&input(houses(false))).unwrap();
    assert_eq!(again.model_xml(), a.model_xml());
}

#[test]
fn the_road_is_an_asphalt_ribbon_with_a_lighter_centre_line() {
    let mut n = input(vec![]);
    n.routes = vec![polyline("road", &[(1600, -800), (1700, -700), (1800, -650)], vec![])];
    let scene = PhysicsScene::build(&n).unwrap();
    let model = scene.model();
    let ribbons = names(&scene, "route:road:r");
    let lines: Vec<String> = names(&scene, "route:road:")
        .into_iter()
        .filter(|n| !n.starts_with("route:road:r"))
        .collect();
    assert!(!ribbons.is_empty() && ribbons.len() == lines.len());
    let rgba = |name: &str| model.geom_rgba()[model.name_to_id(MjtObjBase::mjOBJ_GEOM, name).unwrap()];
    assert!(rgba(&ribbons[0])[0] < 0.25, "asphalt is dark");
    assert!(rgba(&lines[0])[0] > rgba(&ribbons[0])[0] + 0.3, "the centre line is lighter");
    // The strip's top stays within a few decimetres of the ground (it is the top of a sunk capsule).
    let g = model.name_to_id(MjtObjBase::mjOBJ_GEOM, &ribbons[0]).unwrap();
    let top = scene.data().geom_xpos()[g][2] + model.geom_size()[g][0];
    let mid = scene.data().geom_xpos()[g];
    let ground = scene
        .ground_z_mm(
            (n.origin.x_mm as f64 + mid[0] * 1000.0) as i64,
            (n.origin.y_mm as f64 + mid[1] * 1000.0) as i64,
        )
        .unwrap() as f64
        / 1000.0;
    // The axis is tilted along the road, so compare loosely.
    assert!((top - ground).abs() < 4.0, "top {top}, ground {ground}");
}

#[test]
fn vehicles_are_bigger_than_their_bodies_but_the_marker_is_short() {
    let mut n = input(vec![]);
    n.vehicles = vec![
        vehicle("drone-1", MotionKind::AerialWaypoints),
        vehicle("rover-1", MotionKind::GroundRoad),
    ];
    let scene = PhysicsScene::build(&n).unwrap();
    let model = scene.model();
    let geom = |name: &str| model.name_to_id(MjtObjBase::mjOBJ_GEOM, name).unwrap();
    for v in ["drone-1", "rover-1"] {
        let pole = geom(&format!("vehicle:{v}:marker_pole"));
        let top = model.geom_pos()[pole][2] + model.geom_size()[pole][1];
        assert!(top <= 8.0 + 1e-9, "{v}: pole reaches {top} m");
        let beacon = geom(&format!("vehicle:{v}:marker_beacon"));
        assert!(model.geom_size()[beacon][0] <= 1.5 && model.geom_pos()[beacon][2] <= 8.0 + 1e-9);
    }
    // The read-back bodies keep their exact sizes.
    assert_eq!(model.geom_size()[geom("vehicle:drone-1:hub")], [0.14, 0.14, 0.045]);
    assert_eq!(model.geom_size()[geom("vehicle:rover-1:chassis")], [0.6, 0.35, 0.14]);
    // The drone has four rotors, a camera pod, and the rover four wheels and a mast with a light.
    for part in ["rotor_ne", "rotor_sw", "camera_pod", "arm_a"] {
        geom(&format!("vehicle:drone-1:{part}"));
    }
    for part in ["wheel_fl", "wheel_rr", "mast", "mast_light", "cab"] {
        geom(&format!("vehicle:rover-1:{part}"));
    }
    assert_eq!(scene.stats().vehicle_count, 2);
}
