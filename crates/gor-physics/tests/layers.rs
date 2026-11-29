//! Map layers in the 3D scene: the terrain texture painted from land cover, roads, rail and water,
//! and the trees. Everything here is decoration: nothing from the layers collides, is hit by a ray
//! or changes a vehicle's read-back, and a pack without layers builds exactly the scene it did
//! before layers existed.

mod common;

use common::*;
use gor_core::canon::sha256_hex;
use gor_core::geom::{PointMm, PosMm};
use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass, MapLayers};
use gor_core::pack::{ExerciseManifest, chunk_asset_path};
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::snapshot::MotionKind;
use gor_core::terrain::{Chunk, HeightPatch, SampleIx, Terrain};
use gor_core::world::{ExerciseRef, World, WorldData};
use gor_physics::{
    GroundLook, LayerStats, MAX_TREES, PhysicsScene, RayTarget, SceneExtras, SceneImagery, SceneOptions,
    TREE_GROUP, layers_for, neighbourhood_for,
};
use mujoco_rs::prelude::MjtObjBase;
use std::path::PathBuf;
use std::sync::Arc;

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// The Ridge Road pack from the repository's assets, loaded with `gor-core` only.
fn ridge_road() -> World {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/exercises/ridge-road");
    let manifest: ExerciseManifest =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let spec = manifest.chunk_spec;
    let mut terrain = Terrain::new(spec).unwrap();
    for ix in &manifest.chunks {
        let bytes = std::fs::read(dir.join(chunk_asset_path(*ix))).unwrap();
        terrain
            .insert_chunk(*ix, Chunk::from_le_bytes(&spec, *ix, &bytes).unwrap())
            .unwrap();
    }
    let data: WorldData =
        serde_json::from_slice(&std::fs::read(dir.join("world.json")).unwrap()).unwrap();
    World::from_parts(
        ExerciseRef {
            exercise_id: manifest.exercise_id.clone(),
            base_hash: manifest.content_hash.clone(),
            revision_id: None,
        },
        manifest.title.clone(),
        manifest.kind,
        terrain,
        data,
    )
    .unwrap()
}

fn texture(scene: &PhysicsScene) -> (usize, usize, Vec<u8>) {
    let model = scene.model();
    let id = scene.terrain_texture_id().unwrap();
    let adr = model.tex_adr()[id] as usize;
    let (w, h) = (model.tex_width()[id] as usize, model.tex_height()[id] as usize);
    assert_eq!(model.tex_nchannel()[id], 3);
    (w, h, model.tex_data()[adr..adr + w * h * 3].to_vec())
}

fn texture_sha(scene: &PhysicsScene) -> String {
    sha256_hex(&texture(scene).2)
}

fn m(v: i64) -> i64 {
    v * 1000
}

fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Vec<PointMm> {
    vec![
        PointMm::from_m(x0, y0),
        PointMm::from_m(x1, y0),
        PointMm::from_m(x1, y1),
        PointMm::from_m(x0, y1),
    ]
}

fn area(id: &str, class: AreaClass, outer: Vec<PointMm>, holes: Vec<Vec<PointMm>>) -> LayerArea {
    LayerArea { id: id.into(), class, name: String::new(), outer, holes }
}

fn line(id: &str, class: LineClass, points: &[(i64, i64)], width_m: i64) -> LayerLine {
    LayerLine {
        id: id.into(),
        class,
        name: String::new(),
        points: points.iter().map(|&(x, y)| PointMm::from_m(x, y)).collect(),
        width_mm: m(width_m),
    }
}

/// A 512 m square patch (33 x 33 samples of 16 m) with its south-west sample at (0, 0).
const PATCH: SampleIx = SampleIx { i: 0, j: 0 };

fn patch_input() -> SceneNeighbourhood {
    let mut n = neighbourhood(PATCH, 33, 33, vec![house("house", PointMm::from_m(200, 200))]);
    n.vehicles.push(vehicle("drone-1", MotionKind::AerialWaypoints));
    n
}

/// A wood with a clearing, a park, a pond, a main road, a railway, a river, a power line and five
/// mapped trees.
fn town_layers() -> MapLayers {
    MapLayers {
        areas: vec![
            area("w10", AreaClass::Forest, rect(40, 40, 260, 260), vec![rect(100, 100, 140, 140)]),
            area("w20", AreaClass::Water, rect(300, 300, 400, 400), vec![]),
            area("w30", AreaClass::Park, rect(300, 40, 480, 200), vec![]),
            area("w40", AreaClass::Residential, rect(0, 300, 290, 512), vec![]),
        ],
        lines: vec![
            line("w100", LineClass::Primary, &[(0, 280), (512, 280)], 12),
            line("w101", LineClass::Railway, &[(470, 220), (470, 512)], 5),
            line("w102", LineClass::River, &[(0, 500), (250, 300)], 20),
            line("w103", LineClass::PowerLine, &[(0, 20), (512, 20)], 1),
        ],
        trees: [(20, 20), (480, 480), (450, 250), (30, 470), (200, 470)]
            .iter()
            .map(|&(x, y)| PointMm::from_m(x, y))
            .collect(),
    }
}

fn layered(n: &SceneNeighbourhood, l: &MapLayers) -> PhysicsScene {
    PhysicsScene::build_layered(n, l, &SceneOptions::default()).unwrap()
}

/// The colour of the texel over an exercise point (the layered texture is stored north row first).
fn texel(scene: &PhysicsScene, x_mm: i64, y_mm: i64) -> [u8; 3] {
    let (w, h, px) = texture(scene);
    let b = scene.terrain_bounds_mm();
    let (sx, sy) = (
        (b.max.x_mm - b.min.x_mm) as f64 / w as f64,
        (b.max.y_mm - b.min.y_mm) as f64 / h as f64,
    );
    let tx = (((x_mm - b.min.x_mm) as f64 / sx).floor() as usize).min(w - 1);
    let ty = (((y_mm - b.min.y_mm) as f64 / sy).floor() as usize).min(h - 1);
    let i = ((h - 1 - ty) * w + tx) * 3;
    [px[i], px[i + 1], px[i + 2]]
}

/// Tree crowns and trunks of a scene: (geom id, name).
fn tree_geoms(scene: &PhysicsScene) -> Vec<(usize, String)> {
    let model = scene.model();
    (0..model.ffi().ngeom as usize)
        .filter_map(|g| model.id_to_name(MjtObjBase::mjOBJ_GEOM, g).map(|n| (g, n.to_owned())))
        .filter(|(_, n)| n.starts_with("tree:"))
        .collect()
}

/// Exercise-wide (x, y) of each tree crown, millimetres.
fn crowns_xy(scene: &PhysicsScene) -> Vec<(i64, i64)> {
    let o = scene.origin();
    tree_geoms(scene)
        .into_iter()
        .filter(|(_, n)| !n.ends_with(":trunk"))
        .map(|(g, _)| {
            let p = scene.data().geom_xpos()[g];
            ((p[0] * 1000.0).round() as i64 + o.x_mm, (p[1] * 1000.0).round() as i64 + o.y_mm)
        })
        .collect()
}

fn inside(ring: &[PointMm], x: i64, y: i64) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a.y_mm > y) != (b.y_mm > y) {
            let xc = a.x_mm as f64
                + (y - a.y_mm) as f64 * (b.x_mm - a.x_mm) as f64 / (b.y_mm - a.y_mm) as f64;
            if (x as f64) < xc {
                inside = !inside;
            }
        }
    }
    inside
}

// ---------------------------------------------------------------------------------------------
// Ridge Road
// ---------------------------------------------------------------------------------------------

/// SHA-256 of the Ridge Road scene around the drone's start, MJCF text and terrain texture,
/// recorded before map layers existed.
const RIDGE_ROAD_XML_SHA: &str = "bf203ac006b0a09f94852231ab98a6f1263f99f371357d7e5625d1043ac27443";
const RIDGE_ROAD_TEXTURE_SHA: &str =
    "5e7366988f773ab7c0661c9d0925bdd8d7f60d5553177ce59b00d2451f7c79c9";

#[test]
fn ridge_road_has_no_layers_and_builds_exactly_the_scene_it_did_before() {
    let world = ridge_road();
    assert!(world.layers.is_empty(), "Ridge Road has no layers.json");
    let n = neighbourhood_for(
        &world,
        PointMm::new(29_696_000, 17_920_000),
        1_536_000,
        1,
        &[("drone-1".to_owned(), MotionKind::AerialWaypoints)],
    );
    let layers = layers_for(&world, &n);
    assert!(layers.is_empty());
    let plain = PhysicsScene::build(&n).unwrap();
    let with_layers = layered(&n, &layers);
    for scene in [&plain, &with_layers] {
        assert_eq!(sha256_hex(scene.model_xml().as_bytes()), RIDGE_ROAD_XML_SHA);
        assert_eq!(texture_sha(scene), RIDGE_ROAD_TEXTURE_SHA);
        assert_eq!(scene.stats().n_geoms, 542);
        assert_eq!(scene.layer_stats(), LayerStats::default());
        assert!(tree_geoms(scene).is_empty());
    }
}

// ---------------------------------------------------------------------------------------------
// The texture
// ---------------------------------------------------------------------------------------------

/// SHA-256 of the painted, shaded texture of [`patch_input`] with [`town_layers`].
const TOWN_TEXTURE_SHA: &str = "369bc681e1334ec40725af91ab6bc882485082481ff247c7f6c97373e61fb257";

#[test]
fn the_layered_texture_is_deterministic_and_paints_the_map() {
    let n = patch_input();
    let l = town_layers();
    let a = layered(&n, &l);
    // The same layers in another order give the same bytes, texture and text alike.
    let mut shuffled = l.clone();
    shuffled.areas.reverse();
    shuffled.lines.reverse();
    shuffled.trees.reverse();
    let b = layered(&n, &shuffled);
    assert_eq!(texture(&a), texture(&b));
    assert_eq!(a.model_xml(), b.model_xml());
    assert_eq!(texture_sha(&a), TOWN_TEXTURE_SHA, "the painted texture changed");

    // About 1.5 m per texel: 512 m in 342 texels.
    let stats = a.layer_stats();
    assert_eq!(stats.texture_size, [342, 342]);
    assert_eq!((stats.areas, stats.lines), (4, 4));
    let (w, h, _) = texture(&a);
    assert_eq!((w, h), (342, 342));
    assert!(a.model_xml().contains("width=\"342\" height=\"342\""));
    assert!(a.model_xml().contains("<!-- map layers: 4 areas, 4 lines, sha256 "));

    // The colours are where the map says.
    let water = texel(&a, m(350), m(350));
    assert!(water[2] > water[0] + 30 && water[2] > water[1], "pond: {water:?}");
    let wood = texel(&a, m(200), m(80));
    assert!(wood[1] > wood[0] && wood[1] > wood[2] && wood[1] < 120, "wood: {wood:?}");
    let road = texel(&a, m(150), m(280));
    assert!(road[0].abs_diff(road[1]) < 10 && road[1].abs_diff(road[2]) < 10, "asphalt: {road:?}");
    let river = texel(&a, m(125), m(400));
    assert!(river[2] > river[0] + 30, "river: {river:?}");
    let clearing = texel(&a, m(120), m(120));
    assert_ne!(clearing, texel(&a, m(200), m(80)), "the clearing is not wood");
    // A power line is overhead: the ground under it is the plain ground beside it.
    let beside = texel(&a, m(256), m(23));
    let under = texel(&a, m(256), m(20));
    assert!(under.iter().zip(beside).all(|(u, b)| u.abs_diff(b) < 40), "{under:?} vs {beside:?}");

    // Different layers, different texture; no layers, the plain bake.
    let mut other = l.clone();
    other.areas[1].class = AreaClass::Sand;
    assert_ne!(texture(&layered(&n, &other)), texture(&a));
    let plain = PhysicsScene::build(&n).unwrap();
    assert_ne!(texture(&plain), texture(&a));
}

// ---------------------------------------------------------------------------------------------
// Trees
// ---------------------------------------------------------------------------------------------

#[test]
fn trees_stand_in_woods_and_parks_and_never_collide_or_stop_a_ray() {
    let n = patch_input();
    let l = town_layers();
    let scene = layered(&n, &l);
    let plain = PhysicsScene::build(&n).unwrap();
    let stats = scene.layer_stats();
    assert_eq!(stats.mapped_trees, 5);
    assert!(stats.placed_trees > 100, "{stats:?}");
    assert!(scene.model_xml().contains("placed for illustration"));

    // Every tree geom is visual only, in the tree group.
    let model = scene.model();
    let geoms = tree_geoms(&scene);
    assert!(geoms.len() > stats.mapped_trees + stats.placed_trees, "near trees have a trunk too");
    for (g, name) in &geoms {
        assert_eq!(model.geom_contype()[*g], 0, "{name}");
        assert_eq!(model.geom_conaffinity()[*g], 0, "{name}");
        assert_eq!(model.geom_group()[*g], i32::from(TREE_GROUP), "{name}");
    }
    assert_eq!(scene.collider_entity_ids(), plain.collider_entity_ids());
    assert_eq!(scene.entity_ids(), plain.entity_ids());

    // The placed trees stand inside the wood (not in its clearing) or the park, never in the
    // pond, on the road or in the house; the mapped ones where they were mapped.
    let crowns = crowns_xy(&scene);
    assert_eq!(crowns.len(), stats.mapped_trees + stats.placed_trees);
    let (mapped, placed) = crowns.split_at(stats.mapped_trees);
    let mut want: Vec<(i64, i64)> =
        l.trees.iter().map(|p| (p.x_mm, p.y_mm)).collect();
    let mut got = mapped.to_vec();
    want.sort();
    got.sort();
    for (g, w) in got.iter().zip(&want) {
        assert!((g.0 - w.0).abs() <= 1 && (g.1 - w.1).abs() <= 1, "{g:?} vs {w:?}");
    }
    let (wood, clearing, park) = (&l.areas[0].outer, &l.areas[0].holes[0], &l.areas[2].outer);
    let mut in_wood = 0;
    for &(x, y) in placed {
        let ok = (inside(wood, x, y) && !inside(clearing, x, y)) || inside(park, x, y);
        assert!(ok, "tree at ({x}, {y}) mm is outside the wood and the park");
        assert!(!inside(&l.areas[1].outer, x, y), "tree in the pond at ({x}, {y})");
        assert!((y - m(280)).abs() > m(6), "tree on the road at ({x}, {y})");
        assert!(!((x - m(200)).abs() < m(6) && (y - m(200)).abs() < m(5)), "tree in the house");
        in_wood += usize::from(inside(wood, x, y));
    }
    assert!(in_wood > placed.len() / 2, "the wood is denser than the park");

    // Rays see the ground through the trees, exactly where the scene without layers sees it.
    let mut scene = scene;
    let mut plain = plain;
    for &(x, y) in crowns.iter().take(40) {
        let from = PosMm::new(x, y, 400_000);
        for solid in [true, false] {
            let hit = scene.cast_ray(from, [0.0, 0.0, -1.0], solid).unwrap();
            assert_eq!(Some(hit.clone()), plain.cast_ray(from, [0.0, 0.0, -1.0], solid));
            assert!(matches!(hit.target, RayTarget::Terrain | RayTarget::Entity(_)));
        }
        assert_eq!(scene.ground_z_mm(x, y), plain.ground_z_mm(x, y));
    }
    // A vehicle reads back exactly where it was put.
    let at = PosMm::new(m(150), m(150), 60_000);
    assert!(scene.set_vehicle_pos("drone-1", at));
    assert_eq!(scene.vehicle_pos("drone-1"), Some(at));
}

#[test]
fn trees_are_capped_per_neighbourhood_mapped_first_nearest_first() {
    // A 1 km square of wood holds far more lattice cells than the cap.
    let n = neighbourhood(PATCH, 65, 65, Vec::new());
    let l = MapLayers {
        areas: vec![area("r1", AreaClass::Forest, rect(0, 0, 1024, 1024), vec![])],
        lines: vec![],
        trees: (0..12).map(|k| PointMm::from_m(1000 - k * 10, 1000)).collect(),
    };
    let scene = layered(&n, &l);
    let stats = scene.layer_stats();
    assert_eq!(stats.mapped_trees, 12, "every mapped tree is kept");
    assert_eq!(stats.mapped_trees + stats.placed_trees, MAX_TREES);
    // Nearest the middle first: the placed trees fill a disc around the middle.
    let o = n.origin;
    let crowns = crowns_xy(&scene);
    let far = crowns[12..]
        .iter()
        .map(|&(x, y)| (((x - o.x_mm) as f64).hypot((y - o.y_mm) as f64)) as i64)
        .max()
        .unwrap();
    assert!(far < m(420), "placed trees reach {far} mm from the middle");
    // Density cap: no two placed trees closer than a metre, about one per 10 m lattice cell.
    let mut sorted = crowns[12..].to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), crowns.len() - 12, "no two trees on one spot");
}

#[test]
fn a_terrain_edit_reseats_trees_and_reshades_the_texture_like_a_fresh_build() {
    let n = patch_input();
    let l = town_layers();
    // Raise a 9 x 9 block in the wood by 10 m.
    let (i0, j0) = (4, 4);
    let mut heights = Vec::new();
    for r in 0..9 {
        for c in 0..9 {
            let idx = (j0 + r) * 33 + (i0 + c);
            heights.push(n.terrain.heights_q[idx as usize] + 100);
        }
    }
    let block = HeightPatch {
        origin: SampleIx::new(i64::from(i0), i64::from(j0)),
        cols: 9,
        rows: 9,
        heights_q: heights,
    };
    let mut edited = n.clone();
    for r in 0..9 {
        for c in 0..9 {
            let idx = ((j0 + r) * 33 + (i0 + c)) as usize;
            edited.terrain.heights_q[idx] = block.heights_q[(r * 9 + c) as usize];
        }
    }

    let mut updated = layered(&n, &l);
    let before = texture(&updated);
    assert!(updated.update_terrain(&block).unwrap() > 0);
    let rebuilt = layered(&edited, &l);
    assert_eq!(updated.model_xml(), rebuilt.model_xml());
    assert_eq!(texture(&updated), texture(&rebuilt));
    assert_ne!(texture(&updated), before, "the relief shading follows the edit");
    assert_eq!(updated.layer_stats(), rebuilt.layer_stats());
    let (a, b) = (updated.model(), rebuilt.model());
    assert_eq!(a.ffi().ngeom, b.ffi().ngeom);
    for (g, name) in tree_geoms(&updated) {
        let (p, q) = (a.geom_pos()[g], b.geom_pos()[g]);
        for k in 0..3 {
            assert!((p[k] - q[k]).abs() < 1e-9, "{name}: {p:?} vs {q:?}");
        }
        let (p, q) = (updated.data().geom_xpos()[g], rebuilt.data().geom_xpos()[g]);
        for k in 0..3 {
            assert!((p[k] - q[k]).abs() < 1e-9, "{name}: {p:?} vs {q:?}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cutting and checking
// ---------------------------------------------------------------------------------------------

#[test]
fn a_neighbourhood_gets_the_layers_that_reach_it_whole() {
    let mut world = square_world(4); // 4 x 4 chunks of 256 m
    let far = area("w9", AreaClass::Farmland, rect(5_000, 5_000, 5_100, 5_100), vec![]);
    let mut l = town_layers();
    l.areas.push(far);
    l.lines.push(line("w9", LineClass::Path, &[(5_000, 0), (5_000, 900)], 2));
    l.trees.push(PointMm::from_m(5_050, 5_050));
    world.layers = Arc::new(l.clone());
    let n = neighbourhood_for(&world, PointMm::from_m(256, 256), 256_000, 1, &[]);
    let cut = layers_for(&world, &n);
    assert_eq!(cut.areas.len(), 4, "the far field is left out");
    assert_eq!(cut.areas[0], l.areas[0], "areas are whole, not clipped");
    assert_eq!(cut.lines.len(), 4);
    assert_eq!(cut.trees.len(), 5);
    // A scene accepts what was cut for it.
    let scene = layered(&n, &cut);
    assert_eq!(scene.layer_stats().areas, 4);
}

#[test]
fn bad_layers_are_an_error_before_mujoco_is_called() {
    let n = patch_input();
    let mut l = town_layers();
    l.lines[0].width_mm = 0;
    let e = PhysicsScene::build_layered(&n, &l, &SceneOptions::default()).unwrap_err();
    assert!(e.to_string().contains("line 'w100'"), "{e}");
    let mut l = town_layers();
    l.areas[1].id = "w10".into();
    let e = PhysicsScene::build_layered(&n, &l, &SceneOptions::default()).unwrap_err();
    assert!(e.to_string().contains("w10"), "{e}");
    let mut l = town_layers();
    l.lines[1].width_mm = 5_000_000;
    assert!(PhysicsScene::build_layered(&n, &l, &SceneOptions::default()).is_err());
}

/// Loads a pack folder with `gor-core` only, its `layers.json` too when it has one.
fn load_pack(dir: &std::path::Path) -> World {
    let manifest: ExerciseManifest =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let spec = manifest.chunk_spec;
    let mut terrain = Terrain::new(spec).unwrap();
    for ix in &manifest.chunks {
        let bytes = std::fs::read(dir.join(chunk_asset_path(*ix))).unwrap();
        terrain
            .insert_chunk(*ix, Chunk::from_le_bytes(&spec, *ix, &bytes).unwrap())
            .unwrap();
    }
    let data: WorldData =
        serde_json::from_slice(&std::fs::read(dir.join("world.json")).unwrap()).unwrap();
    let mut world = World::from_parts(
        ExerciseRef {
            exercise_id: manifest.exercise_id.clone(),
            base_hash: manifest.content_hash.clone(),
            revision_id: None,
        },
        manifest.title.clone(),
        manifest.kind,
        terrain,
        data,
    )
    .unwrap();
    if let Ok(bytes) = std::fs::read(dir.join("layers.json")) {
        world.layers = Arc::new(serde_json::from_slice(&bytes).unwrap());
    }
    world
}

/// Times the scene of a real pack around its drone's start, with and without its layers.
/// `GOR_LAYERS_PACK=<pack folder> cargo test -p gor-physics --test layers -- --ignored --nocapture`.
#[test]
#[ignore = "needs GOR_LAYERS_PACK; measures"]
fn time_a_real_pack_scene() {
    let Some(dir) = std::env::var_os("GOR_LAYERS_PACK") else { return };
    let world = load_pack(std::path::Path::new(&dir));
    let start = world.air_paths.values().next().map(|p| p.waypoints()[0].pos.xy()).unwrap();
    let snap = |v: i64| (v + 256_000).div_euclid(512_000) * 512_000;
    let n = neighbourhood_for(&world, PointMm::new(snap(start.x_mm), snap(start.y_mm)), 1_536_000, 1, &[]);
    let layers = layers_for(&world, &n);
    println!("{} entities, {} areas, {} lines, {} trees", n.entities.len(), layers.areas.len(), layers.lines.len(), layers.trees.len());
    let t = std::time::Instant::now();
    let plain = PhysicsScene::build(&n).unwrap();
    println!("without layers: {:.0} ms, {} geoms", t.elapsed().as_secs_f64() * 1000.0, plain.stats().n_geoms);
    let t = std::time::Instant::now();
    let scene = layered(&n, &layers);
    println!("with layers: {:.0} ms, {} geoms, {:?}", t.elapsed().as_secs_f64() * 1000.0, scene.stats().n_geoms, scene.layer_stats());
    let json = format!("{},\"layers\":{}}}", serde_json::to_string(&n).unwrap().trim_end_matches('}'), serde_json::to_string(&layers).unwrap());
    let t = std::time::Instant::now();
    let _ = gor_physics::scene_input_from_json(&json).unwrap();
    println!("parse {} bytes: {:.0} ms", json.len(), t.elapsed().as_secs_f64() * 1000.0);
}

/// Writes the `LoadScene` text of a real pack around its drone's start (`GOR_LAYERS_PACK`) to
/// `GOR_SCENE_OUT`, with its layers, for timing the worker by hand.
#[test]
#[ignore = "needs GOR_LAYERS_PACK and GOR_SCENE_OUT"]
fn write_a_real_pack_scene() {
    let (Some(dir), Some(out)) = (std::env::var_os("GOR_LAYERS_PACK"), std::env::var_os("GOR_SCENE_OUT")) else { return };
    let world = load_pack(std::path::Path::new(&dir));
    let start = world.air_paths.values().next().map(|p| p.waypoints()[0].pos.xy()).unwrap();
    let snap = |v: i64| (v + 256_000).div_euclid(512_000) * 512_000;
    let n = neighbourhood_for(&world, PointMm::new(snap(start.x_mm), snap(start.y_mm)), 1_536_000, 1, &[]);
    let layers = layers_for(&world, &n);
    let json = format!("{},\"layers\":{}}}", serde_json::to_string(&n).unwrap().trim_end_matches('}'), serde_json::to_string(&layers).unwrap());
    std::fs::write(&out, json).unwrap();
    std::fs::write(format!("{}.plain", out.to_string_lossy()), serde_json::to_string(&n).unwrap()).unwrap();
}


// ---------------------------------------------------------------------------------------------
// Satellite ground
// ---------------------------------------------------------------------------------------------

/// A made-up 10 m photograph of the 512 m patch (and 40 m around it): red in the west half, blue in
/// the east half, a green band along the north edge. North row first.
fn photo() -> SceneImagery {
    let (w, h) = (60u32, 60u32);
    let mut rgb = Vec::new();
    for row in 0..h {
        for col in 0..w {
            let px = if row < 6 {
                [40, 200, 40]
            } else if col < 30 {
                [200, 40, 40]
            } else {
                [40, 40, 200]
            };
            rgb.extend_from_slice(&px);
        }
    }
    SceneImagery {
        bounds: gor_core::geom::RectMm { min: PointMm::from_m(-44, -44), max: PointMm::from_m(556, 556) },
        width_px: w,
        height_px: h,
        rgb,
    }
}

fn with_ground(l: &MapLayers, imagery: Option<SceneImagery>, satellite: bool, over: bool) -> SceneExtras {
    SceneExtras { layers: l.clone(), imagery, ground: GroundLook { satellite, roads_over_photo: over } }
}

fn build(n: &SceneNeighbourhood, e: &SceneExtras) -> PhysicsScene {
    PhysicsScene::build_with_extras(n, e, &SceneOptions::default()).unwrap()
}

#[test]
fn the_satellite_ground_is_the_photograph_with_the_roads_lightly_over_it() {
    let n = patch_input();
    let l = town_layers();
    let sat = build(&n, &with_ground(&l, Some(photo()), true, true));
    assert!(sat.layer_stats().satellite);
    assert!(sat.model_xml().contains("<!-- ground: the satellite photograph (sha256 "));
    assert!(sat.model_xml().contains("contains modified Copernicus Sentinel data"));
    // The photograph, north up, unshaded: red west, blue east, green along the north edge.
    let west = texel(&sat, m(100), m(150));
    let east = texel(&sat, m(400), m(150));
    let north = texel(&sat, m(256), m(530));
    assert!(west[0] > 180 && west[2] < 60, "{west:?}");
    assert!(east[2] > 180 && east[0] < 60, "{east:?}");
    assert!(north[1] > 180 && north[0] < 60, "{north:?}");
    // The main road is drawn lightly over it: greyer than the photo, not the asphalt of the map.
    let road = texel(&sat, m(100), m(280));
    assert!(road[0] < 180 && road[0] > 100, "{road:?}");
    let no_roads = build(&n, &with_ground(&l, Some(photo()), true, false));
    assert_eq!(texel(&no_roads, m(100), m(280)), [200, 40, 40], "without the overlay the photo is untouched");

    // Deterministic; the Map ground of the same pack is exactly the layered painting.
    assert_eq!(texture(&sat), texture(&build(&n, &with_ground(&l, Some(photo()), true, true))));
    let map = build(&n, &with_ground(&l, Some(photo()), false, true));
    assert!(!map.layer_stats().satellite);
    assert_eq!(texture(&map), texture(&layered(&n, &l)));
    assert_ne!(map.model_xml(), layered(&n, &l).model_xml(), "the text says a photograph is available");

    // Everything that collides is the same whatever the ground. Over the photograph only the
    // mapped trees stand (the canopy of a wood is in the picture); the map adds illustrative ones.
    assert_eq!(sat.collider_entity_ids(), map.collider_entity_ids());
    assert_eq!(sat.layer_stats().placed_trees, 0);
    assert!(map.layer_stats().placed_trees > 0);
    assert_eq!(sat.layer_stats().mapped_trees, map.layer_stats().mapped_trees);
    let mapped: Vec<(i64, i64)> = crowns_xy(&map).into_iter().take(map.layer_stats().mapped_trees).collect();
    assert_eq!(crowns_xy(&sat), mapped);

    // A pack with a photograph and no layers: the photograph, no trees.
    let bare = build(&n, &with_ground(&MapLayers::default(), Some(photo()), true, true));
    assert_eq!(bare.layer_stats().placed_trees + bare.layer_stats().mapped_trees, 0);
    assert_eq!(texel(&bare, m(100), m(280)), [200, 40, 40]);
    // A photograph that does not cover the patch falls back to the painting outside it.
    let mut small = photo();
    small.bounds = gor_core::geom::RectMm { min: PointMm::from_m(-44, -44), max: PointMm::from_m(56, 56) };
    let part = build(&n, &with_ground(&l, Some(small), true, true));
    let lake = texel(&part, m(350), m(350));
    assert!(lake[2] > lake[0] + 30 && lake != [40, 40, 200], "the painted lake, unshaded: {lake:?}");
    assert_eq!(texel(&part, m(20), m(20)), [40, 40, 200], "the photo where it reaches");
}

/// A 1 m photograph (600 x 600 pixels) of grey ground with a red block from (190, 190) to
/// (215, 210) metres and a blue block from (300, 300) to (340, 330).
fn roof_photo() -> SceneImagery {
    let (w, h) = (600u32, 600u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for row in 0..h {
        for col in 0..w {
            // Pixel centres in metres: x = -44 + col + 0.5, y = 556 - row - 0.5.
            let (x, y) = (-44.0 + f64::from(col) + 0.5, 556.0 - f64::from(row) - 0.5);
            let px = if (190.0..215.0).contains(&x) && (190.0..210.0).contains(&y) {
                [200, 30, 30]
            } else if (300.0..340.0).contains(&x) && (300.0..330.0).contains(&y) {
                [30, 40, 190]
            } else {
                [120, 120, 118]
            };
            rgb.extend_from_slice(&px);
        }
    }
    SceneImagery {
        bounds: gor_core::geom::RectMm { min: PointMm::from_m(-44, -44), max: PointMm::from_m(556, 556) },
        width_px: w,
        height_px: h,
        rgb,
    }
}

#[test]
fn on_the_photograph_a_roof_takes_the_colour_of_the_photograph_under_its_footprint() {
    use gor_core::entity::{EntityKind, EntityStatus, Shape};
    let mut n = patch_input();
    n.entities = vec![
        // A 12 x 10 m gabled house on the red block, a turned depot on the blue one and a 1.5 x 1 m
        // shed (1.5 square metres: under two pixels) on the red block.
        entity("red-house", EntityKind::Building, PointMm::from_m(202, 200), 0, Shape::Box { length_mm: 12_000, width_mm: 10_000, height_mm: 6_000 }, EntityStatus::Intact),
        entity("blue-depot", EntityKind::Depot, PointMm::from_m(320, 315), 30_000, Shape::Box { length_mm: 20_000, width_mm: 12_000, height_mm: 5_000 }, EntityStatus::Intact),
        entity("tiny-shed", EntityKind::Building, PointMm::from_m(205, 205), 0, Shape::Box { length_mm: 1_500, width_mm: 1_000, height_mm: 2_500 }, EntityStatus::Intact),
    ];
    let l = town_layers();
    let sat = build(&n, &with_ground(&l, Some(roof_photo()), true, false));
    let xml = sat.model_xml();
    // Red roof (200, 30, 30) / 255 and walls a quarter darker.
    assert!(xml.contains("mesh=\"roof:red-house\" rgba=\"0.784 0.118 0.118 1\""), "{}", xml.lines().filter(|l| l.contains("red-house")).collect::<Vec<_>>().join("\n"));
    assert!(xml.contains("rgba=\"0.588 0.088 0.088 1\""), "red walls");
    // The depot is blue, roof and walls.
    let depot: Vec<&str> = xml.lines().filter(|l| l.contains("blue-depot")).collect();
    assert!(depot.iter().any(|l| l.contains("rgba=\"0.118 0.157 0.745 1\"")), "{depot:?}");
    // Too small for the photograph: the palette look.
    let shed: Vec<&str> = xml.lines().filter(|l| l.contains("tiny-shed")).collect();
    assert!(shed.iter().all(|l| !l.contains("0.784 0.118 0.118") && !l.contains("0.588 0.088 0.088")), "{shed:?}");
    // Deterministic, and the Map ground keeps the palette for every building.
    assert_eq!(xml, build(&n, &with_ground(&l, Some(roof_photo()), true, false)).model_xml());
    let map = build(&n, &with_ground(&l, Some(roof_photo()), false, false));
    assert!(!map.model_xml().contains("0.784 0.118 0.118"));
    // Colours are decoration: what collides is the same.
    assert_eq!(sat.collider_entity_ids(), map.collider_entity_ids());
    // The texture has a texel no larger than the photograph's pixel: 512 m at 1 m.
    assert_eq!(sat.layer_stats().texture_size, [512, 512]);
    assert_eq!(map.layer_stats().texture_size[0], 342, "the painting stays at 1.5 m");
}

#[test]
fn on_the_photograph_only_the_mapped_trees_stand() {
    let n = patch_input();
    let l = town_layers();
    let sat = build(&n, &with_ground(&l, Some(photo()), true, false));
    let map = build(&n, &with_ground(&l, Some(photo()), false, false));
    assert_eq!(sat.layer_stats().placed_trees, 0, "no illustrative woodland trees over the photograph");
    assert_eq!(sat.layer_stats().mapped_trees, l.trees.len());
    assert!(map.layer_stats().placed_trees > 20, "the Map ground keeps them: {:?}", map.layer_stats());
    assert!(sat.model_xml().contains("and 0 placed for illustration"));
    assert_eq!(crowns_xy(&sat).len(), l.trees.len());
}

#[test]
fn a_terrain_edit_keeps_the_photograph_and_equals_a_fresh_build() {
    let n = patch_input();
    let l = town_layers();
    let e = with_ground(&l, Some(photo()), true, true);
    let mut updated = build(&n, &e);
    let before = texture(&updated);
    let mut block = HeightPatch { origin: SampleIx::new(4, 4), cols: 3, rows: 3, heights_q: Vec::new() };
    let mut edited = n.clone();
    for r in 0..3usize {
        for c in 0..3usize {
            let idx = (4 + r) * 33 + 4 + c;
            block.heights_q.push(n.terrain.heights_q[idx] + 50);
            edited.terrain.heights_q[idx] += 50;
        }
    }
    updated.update_terrain(&block).unwrap();
    assert_eq!(texture(&updated), before, "a photograph is not re-shaded");
    let rebuilt = build(&edited, &e);
    assert_eq!(updated.model_xml(), rebuilt.model_xml());
    assert_eq!(texture(&updated), texture(&rebuilt));
}

#[test]
fn a_bad_photograph_is_an_error_before_mujoco_is_called() {
    let n = patch_input();
    let mut p = photo();
    p.rgb.pop();
    let e = PhysicsScene::build_with_extras(&n, &with_ground(&MapLayers::default(), Some(p), true, true), &SceneOptions::default()).unwrap_err();
    assert!(e.to_string().contains("imagery"), "{e}");
    let mut p = photo();
    p.bounds.max = p.bounds.min;
    assert!(PhysicsScene::build_with_extras(&n, &with_ground(&MapLayers::default(), Some(p), true, true), &SceneOptions::default()).is_err());
}

#[test]
fn ridge_road_with_an_empty_ground_choice_is_still_the_old_scene() {
    let world = ridge_road();
    let n = neighbourhood_for(&world, PointMm::new(29_696_000, 17_920_000), 1_536_000, 1, &[("drone-1".to_owned(), MotionKind::AerialWaypoints)]);
    for satellite in [true, false] {
        let s = build(&n, &with_ground(&MapLayers::default(), None, satellite, true));
        assert_eq!(sha256_hex(s.model_xml().as_bytes()), RIDGE_ROAD_XML_SHA);
        assert_eq!(texture_sha(&s), RIDGE_ROAD_TEXTURE_SHA);
    }
}
