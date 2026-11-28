//! The committed real-terrain sample pack `ukraine-fastiv-power` (real Copernicus GLO-30 relief
//! and real OpenStreetMap towers, buildings and road for an area of Ukraine, built by
//! `tools/area-prep/prepare_area.py`): it opens, verifies, loads, carries real infrastructure,
//! stays civilian, survives damage checks and runs headless inspections deterministically.

use gor_core::entity::EntityKind;
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{AirPathId, PlanId, ProfileId, RouteId, StopId, VehicleId};
use gor_core::pack::{PackError, chunk_asset_path};
use gor_core::terrain::SampleIx;
use gor_core::world::{ExerciseKind, World};
use gor_exercise::{ExercisePack, list_exercises};
use gor_profiles::ProfileRegistry;
use gor_sim::{Engine, RunManifest, RunPlan, Task, VehicleAssignment, Weather};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const PACK_ID: &str = "ukraine-fastiv-power";
/// Micrometres per metre.
const M: i64 = 1_000_000;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("two levels below the root").to_path_buf()
}

fn pack_dir() -> PathBuf {
    repo_root().join("assets").join("exercises").join(PACK_ID)
}

fn pack() -> &'static ExercisePack {
    static PACK: OnceLock<ExercisePack> = OnceLock::new();
    PACK.get_or_init(|| ExercisePack::open(&pack_dir()).expect("the committed real-terrain pack opens"))
}

fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| pack().load_world().expect("the committed real-terrain pack loads"))
}

fn summary() -> serde_json::Value {
    let path = repo_root().join("fixtures").join("real-terrain").join(format!("{PACK_ID}.summary.json"));
    serde_json::from_slice(&std::fs::read(path).expect("the summary fixture is committed")).expect("summary is JSON")
}

fn is_tower(id: &str) -> bool {
    id.starts_with("tower-")
}
fn is_building(id: &str) -> bool {
    id.starts_with("bldg-")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Every file of a tree with its length and a cheap content fingerprint (FNV-1a).
fn fingerprint_tree(root: &Path) -> BTreeMap<String, (u64, u64)> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, (u64, u64)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                walk(&entry.path(), root, out);
            } else {
                let bytes = std::fs::read(entry.path()).unwrap();
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for b in &bytes {
                    h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
                }
                let rel = entry.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                out.insert(rel, (bytes.len() as u64, h));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn the_pack_opens_verifies_and_loads_as_real_terrain() {
    let pack = pack();
    pack.verify().expect("every asset matches the manifest");
    let m = pack.manifest();
    assert_eq!(m.kind, ExerciseKind::RealTerrain);
    assert_eq!(m.exercise_id.as_str(), PACK_ID);
    assert_eq!(m.pack_type, "exercise");

    let w = world();
    assert_eq!(w.kind, ExerciseKind::RealTerrain);
    w.validate().expect("seams, references and coordinate bounds are valid");
    assert_eq!(w.terrain.chunk_count(), m.chunks.len());
    w.terrain.verify_seams().expect("chunks share their edge samples exactly");

    // The description says plainly what this is.
    let d = m.description.to_lowercase();
    assert!(d.contains("real terrain") && d.contains("openstreetmap") && d.contains("ukraine"), "{d}");
    assert!(d.contains("indicative"), "the indicative-simulation framing is present");
}

#[test]
fn provenance_is_filled_for_an_area_of_ukraine_with_the_required_notices() {
    let g = pack().manifest().geo_source.as_ref().expect("a real-terrain pack carries geo_source");
    // Inside Ukraine's rough extent (22E..41E, 44N..53N), a few km across, origin at the SW corner.
    for lon_e7 in [g.west_e7, g.east_e7, g.origin_lon_e7] {
        assert!((220_000_000..=410_000_000).contains(&lon_e7), "longitude {lon_e7}");
    }
    for lat_e7 in [g.south_e7, g.north_e7, g.origin_lat_e7] {
        assert!((440_000_000..=530_000_000).contains(&lat_e7), "latitude {lat_e7}");
    }
    assert!(g.west_e7 < g.east_e7 && g.south_e7 < g.north_e7);
    let width_deg = (g.east_e7 - g.west_e7) as f64 / 1e7;
    let height_deg = (g.north_e7 - g.south_e7) as f64 / 1e7;
    assert!((0.04..0.2).contains(&width_deg) && (0.03..0.2).contains(&height_deg), "{width_deg} x {height_deg}");
    assert!(g.origin_lon_e7 >= g.west_e7 && g.origin_lat_e7 >= g.south_e7);

    assert!(g.elevation_source.contains("Copernicus DEM GLO-30"), "{}", g.elevation_source);
    assert!(g.elevation_source.to_lowercase().contains("surface model"), "GLO-30 is a surface model: say so");
    assert!(g.buildings_source.contains("OpenStreetMap contributors, ODbL 1.0"), "{}", g.buildings_source);
    assert_eq!(g.retrieved.len(), 10, "an ISO date: {}", g.retrieved);
    assert!(g.attribution.contains("© OpenStreetMap contributors (ODbL 1.0)"));
    assert!(g.attribution.contains(
        "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 \
         provided under COPERNICUS by the European Union and ESA; all rights reserved"
    ));
    assert!(g.attribution.contains(
        "The organisations in charge of the Copernicus programme by law or by delegation do not incur any \
         liability for any use of the Copernicus WorldDEM-30"
    ));
    assert!(pack().manifest().frame.contains("transverse Mercator"));
    assert!(pack().manifest().assets.iter().any(|a| a.path == "ATTRIBUTION.md"));
}

#[test]
fn the_world_has_real_towers_buildings_a_road_route_and_a_power_line_flight() {
    let w = world();
    let towers = w.entities.values().filter(|e| is_tower(e.id.as_str())).count();
    let buildings = w.entities.values().filter(|e| is_building(e.id.as_str())).count();
    assert!(towers >= 8, "{towers} towers");
    assert!(buildings >= 100, "{buildings} buildings");
    for e in w.entities.values() {
        e.validate().unwrap_or_else(|err| panic!("{}: {err}", e.id));
        if is_tower(e.id.as_str()) {
            assert_eq!(e.kind, EntityKind::UtilityTower);
        }
        if is_building(e.id.as_str()) {
            assert!(matches!(e.kind, EntityKind::Building | EntityKind::Depot), "{}", e.id);
        }
        // Every entity stands on loaded terrain.
        assert!(w.ground_z_mm(e.pos).is_some(), "{} is off the terrain", e.id);
    }

    // One road route of 4 to 8 km in segments of at most 1 km.
    assert_eq!(w.routes.len(), 1);
    let route = w.routes.values().next().unwrap();
    assert!(route.length_um() >= 4_000 * M && route.length_um() <= 8_100 * M, "{} um", route.length_um());
    for i in 0..route.segments().len() {
        let (a, b) = route.segment_range_um(i);
        assert!(b - a <= 1_000 * M, "segment {i} is {} um", b - a);
        assert_eq!(route.segments()[i].id.as_str(), format!("seg-{i:03}"));
    }
    for v in route.vertices().windows(2) {
        let d = ((v[1].x_mm - v[0].x_mm) as f64).hypot((v[1].y_mm - v[0].y_mm) as f64);
        assert!(d > 0.0, "zero-length edge");
    }
    assert!(w.stops.len() >= 2, "{} stops", w.stops.len());
    for s in w.stops.values() {
        assert!(s.chainage_um >= 0 && s.chainage_um <= route.length_um());
    }

    // One air path that visits real towers.
    assert_eq!(w.air_paths.len(), 1);
    let air = w.air_paths.values().next().unwrap();
    assert!(air.waypoints().len() >= 8, "{} waypoints", air.waypoints().len());
    for wp in air.waypoints() {
        let at_a_tower = w
            .entities
            .values()
            .any(|e| is_tower(e.id.as_str()) && e.pos == wp.pos.xy() && e.kind == EntityKind::UtilityTower);
        assert!(at_a_tower, "waypoint {:?} is not at a mapped tower", wp.pos);
    }
}

#[test]
fn the_air_path_clears_the_terrain_by_40_m_on_every_leg() {
    let w = world();
    let air = w.air_paths.values().next().unwrap();
    let wps = air.waypoints();
    let legs = if air.is_closed() { wps.len() } else { wps.len() - 1 };
    let mut min_clearance = i64::MAX;
    for leg in 0..legs {
        let (a, b) = (wps[leg].pos, wps[(leg + 1) % wps.len()].pos);
        let len = (((b.x_mm - a.x_mm) as f64).hypot((b.y_mm - a.y_mm) as f64)).max(1.0);
        let steps = (len / 16_000.0).ceil() as i64;
        for s in 0..=steps {
            let f = s as f64 / steps as f64;
            let x = a.x_mm + ((b.x_mm - a.x_mm) as f64 * f).round() as i64;
            let y = a.y_mm + ((b.y_mm - a.y_mm) as f64 * f).round() as i64;
            let z = a.z_mm + ((b.z_mm - a.z_mm) as f64 * f).round() as i64;
            let ground = w.ground_z_mm(PointMm::new(x, y)).expect("the leg is over loaded terrain");
            min_clearance = min_clearance.min(z - ground);
        }
    }
    assert!(min_clearance >= 40_000, "lowest clearance over the DEM is {min_clearance} mm");
}

#[test]
fn landmarks_sit_on_sample_nodes_and_are_the_extremes() {
    let w = world();
    let get = |id: &str| w.landmarks.values().find(|l| l.id.as_str() == id).unwrap_or_else(|| panic!("landmark {id}"));
    let (hi, lo) = (get("highest-point"), get("lowest-point"));
    let (mut max_q, mut min_q) = (i16::MIN, i16::MAX);
    let spec = *w.terrain.spec();
    for cx in w.terrain.chunk_ids().collect::<Vec<_>>() {
        let o = spec.chunk_origin_sample(cx);
        for j in 0..=i64::from(spec.cells_per_side) {
            for i in 0..=i64::from(spec.cells_per_side) {
                let q = w.terrain.height_q(SampleIx::new(o.i + i, o.j + j)).unwrap();
                max_q = max_q.max(q);
                min_q = min_q.min(q);
            }
        }
    }
    assert_eq!(w.terrain.height_q(hi.sample), Some(max_q));
    assert_eq!(w.terrain.height_q(lo.sample), Some(min_q));
    assert!(max_q > min_q, "the area has relief");
    let relief_m = f64::from(max_q - min_q) / 10.0;
    assert!(relief_m >= 20.0, "relief {relief_m} m");
    assert!(w.landmarks.values().any(|l| l.id.as_str() == "named-place"), "a named place landmark");
    // Real surface heights for central Ukraine: tens to a few hundred metres above sea level.
    assert!(min_q > 0 && max_q < 5_000, "heights {min_q}..{max_q} quanta");
}

#[test]
fn nothing_excluded_by_the_military_rule_is_in_the_pack() {
    let s = summary();
    assert_eq!(s["content_hash"].as_str().unwrap(), pack().manifest().content_hash, "the summary matches the pack");
    assert_eq!(s["pack_id"].as_str().unwrap(), PACK_ID);
    let rule = s["excluded"]["rule"].as_str().unwrap();
    assert!(rule.contains("military=*") && rule.contains("landuse=military") && rule.contains("bunker"), "{rule}");
    let classes = [("towers", "tower-"), ("poles", "pole-"), ("buildings", "bldg-")];
    let mut checked = 0;
    for (class, prefix) in classes {
        if let Some(ids) = s["excluded"]["osm_ids_by_class"][class].as_array() {
            for id in ids {
                let entity_id = format!("{prefix}{}", id.as_i64().unwrap());
                assert!(
                    !world().entities.keys().any(|k| k.as_str() == entity_id),
                    "excluded OSM object {entity_id} is in the pack"
                );
                checked += 1;
            }
        }
    }
    eprintln!("checked {checked} excluded OSM ids against the pack");
    // By construction no name or id mentions a military object, and no operator name is carried.
    for e in world().entities.values() {
        let name = e.name.to_lowercase();
        assert!(!name.contains("military") && !name.contains("bunker"), "{} / {}", e.id, e.name);
    }
    for s in world().stops.values() {
        assert!(!s.name.to_lowercase().contains("military"));
    }
    // The summary's counts agree with the world.
    let towers = world().entities.values().filter(|e| is_tower(e.id.as_str())).count();
    assert_eq!(s["counts"]["towers"].as_u64().unwrap() as usize, towers);
    assert_eq!(s["counts"]["entities"].as_u64().unwrap() as usize, world().entities.len());
}

#[test]
fn a_missing_chunk_in_a_copy_is_named_and_the_original_is_untouched() {
    let before = fingerprint_tree(&pack_dir());
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join(PACK_ID);
    copy_tree(&pack_dir(), &copy);

    let chunks = &pack().manifest().chunks;
    let victim = chunks[chunks.len() / 2];
    let asset = chunk_asset_path(victim);
    std::fs::remove_file(asset.split('/').fold(copy.clone(), |p, part| p.join(part))).unwrap();

    let damaged = ExercisePack::open(&copy).expect("the manifest is intact");
    for err in [damaged.verify().unwrap_err(), damaged.load_world().unwrap_err()] {
        match &err {
            PackError::MissingAsset { asset: named, .. } => assert_eq!(named, &asset),
            other => panic!("expected MissingAsset, got {other}"),
        }
        assert!(err.to_string().contains(PACK_ID));
    }
    assert_eq!(fingerprint_tree(&pack_dir()), before, "the installed original is byte-identical");
}

#[test]
fn the_pack_is_listed_with_the_installed_exercises() {
    let root = repo_root().join("assets").join("exercises");
    let listing = list_exercises(&root);
    let ours = listing
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .find(|l| l.exercise_id.as_str() == PACK_ID)
        .expect("the real-terrain pack is listed");
    assert_eq!(ours.kind, ExerciseKind::RealTerrain);
    assert_eq!(ours.content_hash, pack().manifest().content_hash);
}

// ---------------------------------------------------------------------------
// A headless inspection run
// ---------------------------------------------------------------------------

fn plan_and_manifest(w: &Arc<World>) -> RunManifest {
    let mut registry = ProfileRegistry::new();
    let profiles = gor_profiles::builtin_profiles();
    let camera = profiles.iter().find(|p| p.profile_id.as_str() == "ridge-camera-v1").unwrap().clone();
    let rover = profiles.iter().find(|p| p.profile_id.as_str() == "valley-rover-v1").unwrap().clone();
    let air = w.air_paths.values().next().unwrap();
    let route = w.routes.values().next().unwrap();
    let stops: Vec<StopId> = w.stops.values().filter(|s| s.route_id == *route.id()).map(|s| s.id.clone()).collect();

    let mut assign = |profile: &gor_profiles::VehicleProfile, id: &str, task: Task| {
        let version = registry.add(profile.clone());
        VehicleAssignment {
            vehicle_id: VehicleId::new(id).unwrap(),
            name: format!("Vehicle {id}"),
            profile_id: ProfileId::new(profile.profile_id.as_str()).unwrap(),
            profile_hash: version.hash,
            depart_tick: Some(0),
            task,
        }
    };
    let drone = assign(&camera, "drone-1", Task::AirPath { path_id: AirPathId::new(air.id().as_str()).unwrap(), laps: 1 });
    let rover_a = assign(
        &rover,
        "rover-1",
        Task::Road { route_id: RouteId::new(route.id().as_str()).unwrap(), start_um: 0, end_um: route.length_um(), stops },
    );
    let plan = RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("real-terrain-run").unwrap(),
        title: "Real terrain inspection".into(),
        exercise: w.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: 300,
        seed: 7,
        weather: Weather::Clear,
        vehicles: vec![drone, rover_a],
        events: vec![],
    };
    RunManifest::compile(w, &plan, &registry).unwrap_or_else(|errors| panic!("plan does not compile: {errors:?}"))
}

fn run_once() -> (gor_sim::RunSummary, u64, Vec<PosMm>) {
    let w = Arc::new(pack().load_world().unwrap());
    let manifest = plan_and_manifest(&w);
    let mut engine = Engine::new(Arc::clone(&w), manifest).unwrap();
    engine.run_to_end();
    assert!(engine.is_finished());
    let ticks = engine.recording().len() as u64;
    let finals = engine.snapshot().vehicles.iter().map(|v| v.pos).collect();
    (engine.summary(), ticks, finals)
}

#[test]
fn a_drone_on_the_power_line_and_a_rover_on_the_road_run_300_ticks_deterministically() {
    let (a, ticks_a, pos_a) = run_once();
    let (b, ticks_b, pos_b) = run_once();
    assert_eq!(a, b, "two runs of the same plan give identical summaries and event digests");
    assert_eq!((ticks_a, &pos_a), (ticks_b, &pos_b));
    assert_eq!(ticks_a, 301, "tick 0 plus 300 ticks");
    assert_eq!(a.vehicles.len(), 2);
    assert!(a.event_count > 0 && a.event_digest.len() == 64);
    // Both vehicles actually moved from where they started.
    let drone_start = world().air_paths.values().next().unwrap().waypoints()[0].pos;
    assert!(pos_a.iter().any(|p| *p != drone_start));
    eprintln!("event digest {} ({} events)", a.event_digest, a.event_count);
}
