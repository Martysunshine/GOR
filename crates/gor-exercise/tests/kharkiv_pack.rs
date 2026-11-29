//! The committed Kharkiv-area real-terrain packs (`assets/exercises/ukraine-kharkiv-*`, built by
//! `gor-area`): each opens, verifies, loads, carries its provenance and licences, matches its summary
//! fixture, contains nothing the military exclusion removed, keeps its air path clear of the terrain,
//! survives damage checks and runs a headless inspection deterministically.

use gor_core::entity::EntityKind;
use gor_core::geom::{PointMm, PosMm};
use gor_core::ids::{AirPathId, PlanId, ProfileId, RouteId, StopId, VehicleId};
use gor_core::pack::{PackError, chunk_asset_path};
use gor_core::world::{ExerciseKind, World};
use gor_exercise::{ExercisePack, list_exercises};
use gor_profiles::ProfileRegistry;
use gor_sim::{Engine, RunManifest, RunPlan, Task, VehicleAssignment, Weather};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Micrometres per metre.
const M: i64 = 1_000_000;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("two levels below the root").to_path_buf()
}

fn exercises_root() -> PathBuf {
    repo_root().join("assets").join("exercises")
}

/// Ids of every committed `ukraine-kharkiv-*` pack, sorted.
fn pack_ids() -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(exercises_root())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ukraine-kharkiv-"))
        .collect();
    ids.sort();
    ids
}

fn pack_dir(id: &str) -> PathBuf {
    exercises_root().join(id)
}

fn summary(id: &str) -> serde_json::Value {
    let path = repo_root().join("fixtures").join("real-terrain").join(format!("{id}.summary.json"));
    serde_json::from_slice(&std::fs::read(path).expect("the summary fixture is committed")).expect("summary is JSON")
}

fn is_tower(id: &str) -> bool {
    id.starts_with("tower-")
}
fn is_pole(id: &str) -> bool {
    id.starts_with("pole-")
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

fn open(id: &str) -> ExercisePack {
    ExercisePack::open(&pack_dir(id)).unwrap_or_else(|e| panic!("{id} opens: {e}"))
}

fn for_each_pack(mut f: impl FnMut(&str, &ExercisePack, &World, &serde_json::Value)) {
    let ids = pack_ids();
    assert!(ids.len() >= 3, "at least three Kharkiv packs are committed, found {ids:?}");
    for id in ids {
        let pack = open(&id);
        let world = pack.load_world().unwrap_or_else(|e| panic!("{id} loads: {e}"));
        let s = summary(&id);
        f(&id, &pack, &world, &s);
    }
}

#[test]
fn every_pack_opens_verifies_and_loads_as_real_terrain() {
    for_each_pack(|id, pack, w, s| {
        pack.verify().unwrap_or_else(|e| panic!("{id}: {e}"));
        let m = pack.manifest();
        assert_eq!(m.kind, ExerciseKind::RealTerrain, "{id}");
        assert_eq!(m.exercise_id.as_str(), id);
        assert_eq!(m.pack_type, "exercise");
        assert_eq!(w.kind, ExerciseKind::RealTerrain);
        w.validate().unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(w.terrain.chunk_count(), m.chunks.len());
        w.terrain.verify_seams().expect("chunks share their edge samples exactly");
        let d = m.description.to_lowercase();
        assert!(d.contains("real terrain") && d.contains("openstreetmap") && d.contains("ukraine"), "{id}: {d}");
        assert!(d.contains("indicative"), "{id}: the indicative-simulation framing is present");
        assert_eq!(s["pack_id"].as_str().unwrap(), id);
        assert_eq!(s["content_hash"].as_str().unwrap(), m.content_hash, "{id}: summary matches the pack");
        assert!(s["selection_note"].as_str().is_some_and(|n| n.len() > 40), "{id}: the summary explains the choice");
    });
}

#[test]
fn provenance_and_attribution_are_present() {
    for_each_pack(|id, pack, _w, _s| {
        let g = pack.manifest().geo_source.as_ref().expect("a real-terrain pack carries geo_source");
        // Kharkiv: about 36.2 E, 50.0 N.
        for lon_e7 in [g.west_e7, g.east_e7, g.origin_lon_e7] {
            assert!((355_000_000..=370_000_000).contains(&lon_e7), "{id}: longitude {lon_e7}");
        }
        for lat_e7 in [g.south_e7, g.north_e7, g.origin_lat_e7] {
            assert!((495_000_000..=505_000_000).contains(&lat_e7), "{id}: latitude {lat_e7}");
        }
        assert!(g.west_e7 < g.east_e7 && g.south_e7 < g.north_e7);
        assert!(g.elevation_source.contains("Copernicus DEM GLO-30"), "{}", g.elevation_source);
        assert!(g.elevation_source.to_lowercase().contains("surface model"));
        assert!(g.buildings_source.contains("OpenStreetMap contributors, ODbL 1.0"), "{}", g.buildings_source);
        assert_eq!(g.retrieved.len(), 10, "an ISO date: {}", g.retrieved);
        assert!(g.attribution.contains("© OpenStreetMap contributors (ODbL 1.0)"), "{id}");
        assert!(
            g.attribution.contains("Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018")
        );
        assert!(g.attribution.contains("do not incur any liability for any use of the Copernicus WorldDEM-30"));
        assert!(pack.manifest().frame.contains("transverse Mercator"));
        assert!(pack.manifest().assets.iter().any(|a| a.path == "ATTRIBUTION.md"), "{id}");
        let text = std::fs::read_to_string(pack_dir(id).join("ATTRIBUTION.md")).unwrap();
        assert!(text.contains("OpenStreetMap contributors") && text.contains("Copernicus"), "{id}");
    });
}

#[test]
fn counts_match_the_summary_and_entities_validate() {
    for_each_pack(|id, _pack, w, s| {
        let count = |f: fn(&str) -> bool| w.entities.values().filter(|e| f(e.id.as_str())).count();
        let c = &s["counts"];
        assert_eq!(c["towers"].as_u64().unwrap() as usize, count(is_tower), "{id} towers");
        assert_eq!(c["poles_kept"].as_u64().unwrap() as usize, count(is_pole), "{id} poles");
        assert_eq!(c["buildings_kept"].as_u64().unwrap() as usize, count(is_building), "{id} buildings");
        assert_eq!(c["entities"].as_u64().unwrap() as usize, w.entities.len(), "{id} entities");
        assert_eq!(c["stops"].as_u64().unwrap() as usize, w.stops.len(), "{id} stops");
        assert!(count(is_building) >= 500, "{id}: {} buildings", count(is_building));
        assert!(count(is_tower) >= 8, "{id}: {} towers", count(is_tower));
        for e in w.entities.values() {
            e.validate().unwrap_or_else(|err| panic!("{id}/{}: {err}", e.id));
            if is_tower(e.id.as_str()) {
                assert_eq!(e.kind, EntityKind::UtilityTower);
            }
            if is_building(e.id.as_str()) {
                assert!(matches!(e.kind, EntityKind::Building | EntityKind::Depot), "{}", e.id);
            }
            assert!(w.ground_z_mm(e.pos).is_some(), "{id}/{} is off the terrain", e.id);
        }
        assert!(s["osm_data_timestamp"].as_str().is_some_and(|t| t.len() >= 10), "{id}: OSM data timestamp");
    });
}

#[test]
fn route_and_air_path_are_real_and_the_air_path_clears_the_terrain() {
    for_each_pack(|id, _pack, w, s| {
        let has_route = !w.routes.is_empty();
        assert_eq!(has_route, s["route"].is_object(), "{id}: summary agrees about the route");
        if has_route {
            assert_eq!(w.routes.len(), 1);
            let route = w.routes.values().next().unwrap();
            assert!(route.length_um() >= 4_000 * M && route.length_um() <= 8_100 * M, "{id}: {} um", route.length_um());
            for i in 0..route.segments().len() {
                let (a, b) = route.segment_range_um(i);
                assert!(b - a <= 1_000 * M, "{id}: segment {i}");
            }
            for st in w.stops.values() {
                assert!(st.chainage_um >= 0 && st.chainage_um <= route.length_um());
            }
        }
        let has_air = !w.air_paths.is_empty();
        assert_eq!(has_air, s["air_path"].is_object(), "{id}: summary agrees about the air path");
        if has_air {
            let air = w.air_paths.values().next().unwrap();
            let wps = air.waypoints();
            assert!(wps.len() >= 3, "{id}: {} waypoints", wps.len());
            let legs = if air.is_closed() { wps.len() } else { wps.len() - 1 };
            let mut min_clearance = i64::MAX;
            for leg in 0..legs {
                let (a, b) = (wps[leg].pos, wps[(leg + 1) % wps.len()].pos);
                let len = (((b.x_mm - a.x_mm) as f64).hypot((b.y_mm - a.y_mm) as f64)).max(1.0);
                let steps = (len / 16_000.0).ceil() as i64;
                for st in 0..=steps {
                    let f = st as f64 / steps as f64;
                    let x = a.x_mm + ((b.x_mm - a.x_mm) as f64 * f).round() as i64;
                    let y = a.y_mm + ((b.y_mm - a.y_mm) as f64 * f).round() as i64;
                    let z = a.z_mm + ((b.z_mm - a.z_mm) as f64 * f).round() as i64;
                    let ground = w.ground_z_mm(PointMm::new(x, y)).expect("the leg is over loaded terrain");
                    min_clearance = min_clearance.min(z - ground);
                }
            }
            assert!(min_clearance >= 40_000, "{id}: lowest clearance over the DEM is {min_clearance} mm");
        }
    });
}

#[test]
fn nothing_excluded_by_the_military_rule_is_in_the_pack() {
    for_each_pack(|id, _pack, w, s| {
        let rule = s["excluded"]["rule"].as_str().unwrap();
        assert!(rule.contains("military=*") && rule.contains("landuse=military") && rule.contains("bunker"), "{rule}");
        let classes = [("towers", "tower-"), ("poles", "pole-"), ("buildings", "bldg-"), ("substations", "sub-")];
        let mut checked = 0;
        for (class, prefix) in classes {
            if let Some(ids) = s["excluded"]["osm_ids_by_class"][class].as_array() {
                for oid in ids {
                    let n = oid.as_i64().unwrap();
                    // Buildings may also be `bldg-r<id>[-k]`; substations `sub-<n|w|r><id>`.
                    let stems: Vec<String> = match prefix {
                        "bldg-" => vec![format!("bldg-{n}"), format!("bldg-r{n}")],
                        "sub-" => vec![format!("sub-n{n}"), format!("sub-w{n}"), format!("sub-r{n}")],
                        p => vec![format!("{p}{n}")],
                    };
                    for k in w.entities.keys() {
                        let k = k.as_str();
                        assert!(
                            !stems.iter().any(|st| k == st || k.strip_prefix(st.as_str()).is_some_and(|r| r.starts_with('-'))),
                            "{id}: excluded OSM object {k} is in the pack"
                        );
                    }
                    checked += 1;
                }
            }
        }
        eprintln!("{id}: checked {checked} excluded OSM ids against the pack");
        for e in w.entities.values() {
            let name = e.name.to_lowercase();
            assert!(!name.contains("military") && !name.contains("bunker"), "{} / {}", e.id, e.name);
        }
    });
}

#[test]
fn a_missing_chunk_in_a_copy_is_named_and_the_original_is_untouched() {
    for id in pack_ids() {
        let before = fingerprint_tree(&pack_dir(&id));
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join(&id);
        copy_tree(&pack_dir(&id), &copy);
        let chunks = open(&id).manifest().chunks.clone();
        let victim = chunks[chunks.len() / 2];
        let asset = chunk_asset_path(victim);
        std::fs::remove_file(asset.split('/').fold(copy.clone(), |p, part| p.join(part))).unwrap();
        let damaged = ExercisePack::open(&copy).expect("the manifest is intact");
        for err in [damaged.verify().unwrap_err(), damaged.load_world().unwrap_err()] {
            match &err {
                PackError::MissingAsset { asset: named, .. } => assert_eq!(named, &asset),
                other => panic!("expected MissingAsset, got {other}"),
            }
            assert!(err.to_string().contains(&id));
        }
        assert_eq!(fingerprint_tree(&pack_dir(&id)), before, "{id}: the installed original is byte-identical");
    }
}

#[test]
fn the_packs_are_listed_with_the_installed_exercises() {
    let listing = list_exercises(&exercises_root());
    for id in pack_ids() {
        let ours = listing
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .find(|l| l.exercise_id.as_str() == id)
            .unwrap_or_else(|| panic!("{id} is listed"));
        assert_eq!(ours.kind, ExerciseKind::RealTerrain);
        assert_eq!(ours.content_hash, open(&id).manifest().content_hash);
    }
}

// ---------------------------------------------------------------------------
// A headless inspection run
// ---------------------------------------------------------------------------

fn plan_and_manifest(w: &Arc<World>, id: &str) -> RunManifest {
    let mut registry = ProfileRegistry::new();
    let profiles = gor_profiles::builtin_profiles();
    let camera = profiles.iter().find(|p| p.profile_id.as_str() == "ridge-camera-v1").unwrap().clone();
    let rover = profiles.iter().find(|p| p.profile_id.as_str() == "valley-rover-v1").unwrap().clone();

    let mut assign = |profile: &gor_profiles::VehicleProfile, vid: &str, task: Task| {
        let version = registry.add(profile.clone());
        VehicleAssignment {
            vehicle_id: VehicleId::new(vid).unwrap(),
            name: format!("Vehicle {vid}"),
            profile_id: ProfileId::new(profile.profile_id.as_str()).unwrap(),
            profile_hash: version.hash,
            depart_tick: Some(0),
            task,
        }
    };
    let mut vehicles = Vec::new();
    if let Some(air) = w.air_paths.values().next() {
        vehicles.push(assign(&camera, "drone-1", Task::AirPath { path_id: AirPathId::new(air.id().as_str()).unwrap(), laps: 1 }));
    }
    if let Some(route) = w.routes.values().next() {
        let stops: Vec<StopId> = w.stops.values().filter(|s| s.route_id == *route.id()).map(|s| s.id.clone()).collect();
        vehicles.push(assign(
            &rover,
            "rover-1",
            Task::Road { route_id: RouteId::new(route.id().as_str()).unwrap(), start_um: 0, end_um: route.length_um(), stops },
        ));
    }
    assert!(!vehicles.is_empty(), "{id}: a route or an air path to run");
    let plan = RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("kharkiv-run").unwrap(),
        title: "Kharkiv inspection".into(),
        exercise: w.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: 300,
        seed: 7,
        weather: Weather::Clear,
        vehicles,
        events: vec![],
    };
    RunManifest::compile(w, &plan, &registry).unwrap_or_else(|errors| panic!("{id}: plan does not compile: {errors:?}"))
}

fn run_once(id: &str) -> (gor_sim::RunSummary, u64, Vec<PosMm>, usize) {
    let w = Arc::new(open(id).load_world().unwrap());
    let manifest = plan_and_manifest(&w, id);
    let n = w.air_paths.len().min(1) + w.routes.len().min(1);
    let mut engine = Engine::new(Arc::clone(&w), manifest).unwrap();
    engine.run_to_end();
    assert!(engine.is_finished());
    let ticks = engine.recording().len() as u64;
    let finals = engine.snapshot().vehicles.iter().map(|v| v.pos).collect();
    (engine.summary(), ticks, finals, n)
}

#[test]
fn a_drone_and_a_rover_run_300_ticks_deterministically_on_every_pack() {
    for id in pack_ids() {
        let (a, ticks_a, pos_a, n) = run_once(&id);
        let (b, ticks_b, pos_b, _) = run_once(&id);
        assert_eq!(a, b, "{id}: two runs of the same plan give identical summaries and event digests");
        assert_eq!((ticks_a, &pos_a), (ticks_b, &pos_b));
        assert_eq!(ticks_a, 301, "tick 0 plus 300 ticks");
        assert_eq!(a.vehicles.len(), n);
        assert!(a.event_count > 0 && a.event_digest.len() == 64);
        eprintln!("{id}: event digest {} ({} events)", a.event_digest, a.event_count);
    }
}
