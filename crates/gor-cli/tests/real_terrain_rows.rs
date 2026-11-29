//! Evidence for the real-terrain acceptance rows (R-2i, R-2j, R-3b, R-3c, R-4b, R-5a, R-5b), run against
//! every committed `assets/exercises/ukraine-*` pack. Nothing is hard-coded per pack: packs are found by
//! scanning the directory, and every expectation is derived from the pack itself, its summary fixture
//! (`fixtures/real-terrain/<id>.summary.json`) or an independent computation.
//!
//! Tolerances (the acceptance rows say "the stated tolerance" without a number, so they are stated here):
//! * R-5a route length vs geodesic length: relative error <= 0.1 % (`ROUTE_TOLERANCE`).
//! * R-5b heights vs the source DEM range: one 0.1 m quantum (`HEIGHT_TOLERANCE_MM`).

use gor_analysis::{Cause, Comparison};
use gor_bundle::{
    BundleKind, ComparisonBundleInputs, Reproduction, RunInput, export_comparison, import_bundle, rerun, rerun_each,
    write_bundle,
};
use gor_core::entity::EntityStatus;
use gor_core::event::EventKind;
use gor_core::geom::PointMm;
use gor_core::ids::{AirPathId, CommandId, EventId, PlanId, ProfileId, RevisionId, RouteId, StopId, VehicleId};
use gor_core::terrain::ChunkIx;
use gor_core::world::{ExerciseKind, World};
use gor_exercise::ExercisePack;
use gor_profiles::ProfileRegistry;
use gor_scenario::{Brush, Draft, EditCommand, Falloff, Revision, plan_brush};
use gor_sim::{Engine, RunManifest, RunPlan, RunRecord, Task, TimedEvent, TimedEventKind, VehicleAssignment, Weather};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const M: i64 = 1_000_000; // micrometres per metre
const ROUTE_TOLERANCE: f64 = 1e-3;
const HEIGHT_TOLERANCE_MM: i64 = 100;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("two levels below the root").to_path_buf()
}
fn exercises_root() -> PathBuf {
    repo_root().join("assets").join("exercises")
}
fn pack_dir(id: &str) -> PathBuf {
    exercises_root().join(id)
}
/// Every committed `ukraine-*` pack id, sorted; the count is deliberately not fixed.
fn real_pack_ids() -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(exercises_root())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ukraine-"))
        .collect();
    ids.sort();
    assert!(!ids.is_empty(), "at least one real-terrain pack is committed");
    ids
}
fn open(id: &str) -> ExercisePack {
    ExercisePack::open(&pack_dir(id)).unwrap_or_else(|e| panic!("{id} opens: {e}"))
}
fn load(id: &str) -> World {
    open(id).load_world().unwrap_or_else(|e| panic!("{id} loads: {e}"))
}
fn summary(id: &str) -> serde_json::Value {
    let path = repo_root().join("fixtures").join("real-terrain").join(format!("{id}.summary.json"));
    serde_json::from_slice(&std::fs::read(path).expect("summary fixture is committed")).expect("summary is JSON")
}
fn cid(s: &str) -> CommandId {
    CommandId::new(s).unwrap()
}

// ---------------------------------------------------------------------------------------------
// R-2i: the Ridge Road edit commands work on a real pack
// ---------------------------------------------------------------------------------------------

#[test]
fn r_2i_edit_commands_apply_to_real_terrain_packs() {
    for id in real_pack_ids() {
        let base = load(&id);
        let base_hash = base.state_hash();
        let mut draft = Draft::new(Arc::new(base.clone()), None);

        // Pick targets from the pack itself.
        let building = base.entities.values().find(|e| e.id.as_str().starts_with("bldg-")).expect("a building").clone();
        let tower = base
            .entities
            .values()
            .find(|e| e.id.as_str().starts_with("tower-") && e.status == EntityStatus::Standing)
            .expect("a standing tower")
            .clone();
        let route = base.routes.values().next().expect("a route");
        let seg = route.segments()[route.segment_index_at(route.length_um() / 3)].id.clone();
        let centre = building.pos;

        let mut hashes = vec![base_hash.clone()];
        draft
            .apply(EditCommand::RemoveEntity { command_id: cid("e-01"), entity_id: building.id.clone() })
            .expect("remove building");
        assert!(!draft.current().entities.contains_key(&building.id), "{id}: building removed");
        hashes.push(draft.current().state_hash());

        draft
            .apply(EditCommand::SetEntityStatus {
                command_id: cid("e-02"),
                entity_id: tower.id.clone(),
                status: EntityStatus::Fallen,
            })
            .expect("fell tower");
        assert_eq!(draft.current().entities[&tower.id].status, EntityStatus::Fallen);
        hashes.push(draft.current().state_hash());

        draft.apply(EditCommand::CloseSegment { command_id: cid("e-03"), segment_id: seg.clone() }).expect("close segment");
        assert!(draft.current().is_segment_closed(&seg));
        hashes.push(draft.current().state_hash());

        let ground_before = base.ground_z_mm(centre).unwrap();
        let far = PointMm::new(centre.x_mm + 400_000, centre.y_mm);
        let far_before = base.ground_z_mm(far);
        let patch = plan_brush(
            draft.current(),
            &Brush { command_id: cid("e-04"), center: centre, radius_mm: 60_000, delta_mm: 2_000, falloff: Falloff::Smooth },
        )
        .expect("plan a bounded brush on the real terrain");
        let applied = draft.apply(patch).expect("apply terrain patch");
        let raised = draft.current().ground_z_mm(centre).unwrap() - ground_before;
        assert!((1_500..=2_100).contains(&raised), "{id}: the centre rose by {raised} mm, wanted about 2000");
        assert_eq!(draft.current().ground_z_mm(far), far_before, "{id}: the patch is bounded (400 m away is untouched)");
        let touched = applied.affected_chunks().to_vec();
        assert!(!touched.is_empty());
        let untouched: Vec<ChunkIx> = base.terrain.chunk_ids().filter(|c| !touched.contains(c)).collect();
        for c in untouched {
            assert_eq!(
                draft.current().terrain.chunk_hash(c),
                base.terrain.chunk_hash(c),
                "{id}: chunk {c:?} outside the patch is unchanged"
            );
        }
        draft.current().terrain.verify_seams().expect("seams still match after the patch");
        draft.current().validate().expect("the edited world still validates");
        hashes.push(draft.current().state_hash());
        assert_eq!(
            hashes.iter().collect::<std::collections::BTreeSet<_>>().len(),
            5,
            "{id}: every edit changes the state hash"
        );
        let edited_hash = hashes[4].clone();

        // Undo walks back through the same hashes exactly; redo returns to the edited hash.
        for step in (0..4).rev() {
            assert!(draft.undo().is_some());
            assert_eq!(draft.current().state_hash(), hashes[step], "{id}: undo step to state {step}");
        }
        assert!(!draft.can_undo());
        assert_eq!(draft.current().ground_z_mm(centre).unwrap(), ground_before);
        assert!(draft.current().entities.contains_key(&building.id), "{id}: undo restores the building");
        for (step, want) in hashes.iter().enumerate().skip(1) {
            assert!(draft.redo().is_some());
            assert_eq!(draft.current().state_hash(), *want, "{id}: redo step to state {step}");
        }

        // Determinism: a saved revision replayed on a freshly loaded pack gives the same hash, twice.
        let rev = Revision::from_draft(&draft, RevisionId::new("real-edit").unwrap(), "Real edit");
        assert_eq!(rev.commands.len(), 4);
        for _ in 0..2 {
            let replayed = rev.replay(&load(&id)).expect("revision replays on a fresh load");
            assert_eq!(replayed.state_hash(), edited_hash, "{id}: replayed state hash is deterministic");
        }
        assert_eq!(base.state_hash(), base_hash, "{id}: the loaded baseline was not mutated");
    }
}

// ---------------------------------------------------------------------------------------------
// R-3b / R-3c: comparison and bundles on real-terrain runs
// ---------------------------------------------------------------------------------------------

const RUN_TICKS: u64 = 1_600;

fn plan_for(w: &World, registry: &mut ProfileRegistry) -> RunPlan {
    let rover = registry.latest(&ProfileId::new("valley-rover-v1").unwrap()).unwrap().version_ref();
    let drone = registry.latest(&ProfileId::new("ridge-camera-v1").unwrap()).unwrap().version_ref();
    let route = w.routes.values().next().expect("a route");
    let air = w.air_paths.values().next().expect("an air path");
    let stops: Vec<StopId> = w.stops.values().filter(|s| s.route_id == *route.id()).map(|s| s.id.clone()).collect();
    RunPlan {
        schema_version: 1,
        plan_id: PlanId::new("real-terrain-check").unwrap(),
        title: "Real terrain check".into(),
        exercise: w.exercise.clone(),
        tick_ms: 1_000,
        duration_ticks: RUN_TICKS,
        seed: 99,
        weather: Weather::Clear,
        vehicles: vec![
            VehicleAssignment {
                vehicle_id: VehicleId::new("rover-1").unwrap(),
                name: "Rover".into(),
                profile_id: rover.profile_id.clone(),
                profile_hash: rover.hash.clone(),
                depart_tick: Some(0),
                task: Task::Road {
                    route_id: RouteId::new(route.id().as_str()).unwrap(),
                    start_um: 0,
                    end_um: route.length_um(),
                    stops,
                },
            },
            VehicleAssignment {
                vehicle_id: VehicleId::new("drone-1").unwrap(),
                name: "Drone".into(),
                profile_id: drone.profile_id.clone(),
                profile_hash: drone.hash.clone(),
                depart_tick: Some(0),
                task: Task::AirPath { path_id: AirPathId::new(air.id().as_str()).unwrap(), laps: 1 },
            },
        ],
        events: vec![TimedEvent {
            id: EventId::new("outage-1").unwrap(),
            kind: TimedEventKind::TelemetryOutage,
            start_tick: 100,
            end_tick: 150,
        }],
    }
}

fn run(w: &World) -> RunRecord {
    let mut registry = ProfileRegistry::with_builtins();
    let plan = plan_for(w, &mut registry);
    let manifest = RunManifest::compile(w, &plan, &registry).unwrap_or_else(|e| panic!("plan does not compile: {e:?}"));
    let mut engine = Engine::new(Arc::new(w.clone()), manifest).expect("engine");
    engine.run_to_end();
    RunRecord::from_engine(&engine)
}

/// The first real pack with a route, stops and an air path (one pack bounds the test time).
fn comparison_pack() -> String {
    real_pack_ids()
        .into_iter()
        .find(|id| {
            let w = load(id);
            !w.routes.is_empty() && !w.air_paths.is_empty() && !w.stops.is_empty()
        })
        .expect("a real pack with a route, stops and an air path")
}

#[test]
fn r_3b_and_r_3c_comparison_and_bundle_work_on_real_terrain_runs() {
    let id = comparison_pack();
    let base = load(&id);
    let route = base.routes.values().next().unwrap();
    let seg_ix = route.segment_index_at(route.length_um() / 3);
    let seg = route.segments()[seg_ix].id.clone();
    let (seg_start_um, seg_end_um) = route.segment_range_um(seg_ix);

    let mut draft = Draft::new(Arc::new(base.clone()), None);
    draft.apply(EditCommand::CloseSegment { command_id: cid("close-1"), segment_id: seg.clone() }).unwrap();
    let revision = Revision::from_draft(&draft, RevisionId::new("closure").unwrap(), "Closed segment");
    let variant_world = revision.replay(&base).expect("replays");

    let baseline = run(&base);
    let variant = run(&variant_world);

    // R-3b: the same Comparison the UI shows.
    let control = Comparison::new(&baseline, &run(&base));
    assert!(
        control.all_deltas_zero() && control.is_matched() && control.events_identical,
        "{id}: a rerun of the baseline compares as identical"
    );
    let cmp = Comparison::new(&baseline, &variant);
    assert!(cmp.is_matched(), "{id}: only the scenario edit differs");
    assert!(!cmp.all_deltas_zero(), "{id}: the closure changes the metrics");
    let blocked: Vec<_> = variant.events.iter().filter(|e| e.kind == EventKind::VehicleBlocked).collect();
    assert_eq!(blocked.len(), 1, "{id}");
    assert_eq!(blocked[0].segment_id.as_ref(), Some(&seg));
    assert!(baseline.events.iter().all(|e| e.kind != EventKind::VehicleBlocked));
    // Stops wholly beyond the closed segment must be reported missed, caused by that closure.
    let beyond: Vec<String> = base.stops.values().filter(|s| s.chainage_um > seg_end_um).map(|s| s.id.to_string()).collect();
    let before: Vec<String> = base.stops.values().filter(|s| s.chainage_um < seg_start_um).map(|s| s.id.to_string()).collect();
    let missed: Vec<String> = cmp.missed_stops.iter().map(|m| m.stop_id.to_string()).collect();
    assert!(!beyond.is_empty(), "{id}: the pack has stops beyond the first third of its route");
    for b in &beyond {
        assert!(missed.contains(b), "{id}: stop {b} beyond the closure is reported missed ({missed:?})");
    }
    for b in &before {
        assert!(!missed.contains(b), "{id}: stop {b} before the closure is not missed");
    }
    for m in &cmp.missed_stops {
        assert!(matches!(&m.cause, Cause::Closure { segment_id, .. } if *segment_id == seg), "{id}: {:?}", m.cause);
    }

    // R-3c: export, write, import elsewhere, rerun.
    let inputs = ComparisonBundleInputs {
        pack_root: &pack_dir(&id),
        world: &base,
        baseline: RunInput { record: &baseline, revision: None },
        variant: RunInput { record: &variant, revision: Some(&revision) },
        git_describe: None,
    };
    let bytes = export_comparison(&inputs).expect("export");
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("real.gorbundle");
    write_bundle(&file, &bytes).unwrap();
    let imported = import_bundle(&std::fs::read(&file).unwrap()).expect("import");
    assert_eq!(imported.manifest.bundle_kind, BundleKind::Comparison);
    assert_eq!(imported.manifest.exercise.id, id);
    assert_eq!(imported.runs["baseline"].summary.event_digest, baseline.summary.event_digest);
    assert_eq!(imported.runs["variant"].summary.event_digest, variant.summary.event_digest);
    assert!(imported.comparison.is_some());

    // The data attributions travel with the bundle: its own ATTRIBUTION.md and the pack's copy.
    let pack_attr = String::from_utf8(imported.pack_file_bytes("ATTRIBUTION.md").expect("pack ATTRIBUTION.md is in the bundle").to_vec()).unwrap();
    for text in [&imported.attribution, &pack_attr] {
        assert!(text.contains("OpenStreetMap contributors"), "{id}: OSM attribution in bundle");
        assert!(text.contains("ODbL"), "{id}: ODbL in bundle");
        assert!(text.contains("Copernicus"), "{id}: Copernicus notice in bundle");
    }
    assert!(
        imported.attribution.contains("© DLR e.V. 2010-2014"),
        "{id}: the Copernicus notice text is in the bundle's own attribution"
    );

    // "Import into a temp profile": the scratch rebuild lives in a fresh directory.
    let fresh_profile = tempfile::tempdir().unwrap();
    let scratch = fresh_profile.path().join("scratch");
    let each = rerun_each(&imported, &scratch).expect("rerun each");
    assert_eq!(each.len(), 2);
    for (role, outcome) in &each {
        assert!(
            matches!(outcome, Reproduction::Reproduced { event_digest } if *event_digest == imported.runs[role].summary.event_digest),
            "{id}/{role}: {outcome:?}"
        );
    }
    assert!(matches!(rerun(&imported, &scratch).unwrap(), Reproduction::Reproduced { .. }), "{id}: reproduced");
    // Export is deterministic.
    assert_eq!(export_comparison(&inputs).unwrap(), bytes, "{id}: identical inputs give a byte-identical bundle");
}

// ---------------------------------------------------------------------------------------------
// R-4b: Ridge Road has no geographic transform; real packs do
// ---------------------------------------------------------------------------------------------

#[test]
fn r_4b_ridge_road_has_no_geo_source_but_real_packs_do() {
    let ridge = open("ridge-road");
    let m = ridge.manifest();
    assert!(m.geo_source.is_none());
    assert_eq!(m.kind, ExerciseKind::Authored);
    assert!(!m.frame.to_lowercase().contains("mercator"), "{}", m.frame);
    // Nothing geographic in the raw files either.
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pack_dir("ridge-road").join("manifest.json")).unwrap()).unwrap();
    assert!(raw.get("geo_source").is_none_or(|v| v.is_null()));
    let world_text = std::fs::read_to_string(pack_dir("ridge-road").join("world.json")).unwrap().to_lowercase();
    for key in ["\"lat\"", "\"lon\"", "latitude", "longitude", "geo_source", "openstreetmap"] {
        assert!(!world_text.contains(key), "ridge-road world.json mentions {key}");
    }
    for id in real_pack_ids() {
        let p = open(&id);
        let m = p.manifest();
        assert_eq!(m.kind, ExerciseKind::RealTerrain, "{id}");
        let g = m.geo_source.as_ref().unwrap_or_else(|| panic!("{id} has geo_source"));
        assert!(g.west_e7 < g.east_e7 && g.south_e7 < g.north_e7);
        assert!(m.frame.contains("transverse Mercator"), "{id}: {}", m.frame);
    }
}

// ---------------------------------------------------------------------------------------------
// R-2j: attribution record
// ---------------------------------------------------------------------------------------------

#[test]
fn r_2j_attribution_files_carry_osm_odbl_and_copernicus_notices() {
    for id in real_pack_ids() {
        let text = std::fs::read_to_string(pack_dir(&id).join("ATTRIBUTION.md")).expect("ATTRIBUTION.md exists");
        assert!(text.contains("© OpenStreetMap contributors"), "{id}");
        assert!(text.contains("ODbL 1.0"), "{id}");
        assert!(text.contains("https://opendatacommons.org/licenses/odbl/1-0/"), "{id}: the ODbL text is linked");
        assert!(text.to_lowercase().contains("share-alike"), "{id}: the share-alike note");
        assert!(
            text.contains(
                "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018"
            ),
            "{id}"
        );
        assert!(text.contains("do not incur any liability for any use of the Copernicus WorldDEM-30"), "{id}");
        let p = open(&id);
        assert!(
            p.manifest().assets.iter().any(|a| a.path == "ATTRIBUTION.md"),
            "{id}: listed (so checksummed) in the manifest"
        );
        p.verify().unwrap();
    }
}

// ---------------------------------------------------------------------------------------------
// R-5b: heights vs the source DEM
// ---------------------------------------------------------------------------------------------

#[test]
fn r_5b_pack_heights_agree_with_the_source_dem_range() {
    for id in real_pack_ids() {
        let w = load(&id);
        let s = summary(&id);
        let range = s["dem_height_range_m"].as_array().expect("summary has dem_height_range_m");
        let lo_mm = (range[0].as_f64().unwrap() * 1000.0).round() as i64;
        let hi_mm = (range[1].as_f64().unwrap() * 1000.0).round() as i64;
        let spec = *w.terrain.spec();
        assert_eq!(spec.z_quantum_mm, 100, "{id}: heights stored at 0.1 m");
        let (mut min, mut max, mut n) = (i64::MAX, i64::MIN, 0usize);
        for c in w.terrain.chunk_ids().collect::<Vec<_>>() {
            for q in &w.terrain.chunk(c).unwrap().heights_q {
                let h = spec.q_to_mm(*q);
                assert!(
                    h >= lo_mm - HEIGHT_TOLERANCE_MM && h <= hi_mm + HEIGHT_TOLERANCE_MM,
                    "{id}: sample {h} mm outside DEM range {lo_mm}..{hi_mm}"
                );
                min = min.min(h);
                max = max.max(h);
                n += 1;
            }
        }
        // Stronger than "inside": the summary range is the DEM range over the same lattice, so the pack
        // must reach both ends of it (a flattened or offset terrain would not).
        assert!((min - lo_mm).abs() <= HEIGHT_TOLERANCE_MM, "{id}: pack min {min} mm vs DEM min {lo_mm} mm");
        // The bare-earth correction lowers samples under buildings and woods (never raises them), so the top of
        // the surface model may be a roof or canopy that is gone: allow up to the summary's largest lowering.
        let lowered_mm = (s["terrain_correction"]["max_change_m"].as_f64().unwrap_or(0.0) * 1000.0).round() as i64;
        assert!(
            max <= hi_mm + HEIGHT_TOLERANCE_MM && max >= hi_mm - lowered_mm - HEIGHT_TOLERANCE_MM,
            "{id}: pack max {max} mm vs DEM max {hi_mm} mm (largest correction {lowered_mm} mm)"
        );
        assert!(max - min > 5_000, "{id}: the terrain is not flat");
        for e in w.entities.values() {
            let g = w.ground_z_mm(e.pos).unwrap_or_else(|| panic!("{id}/{} is off the terrain", e.id));
            assert!(g >= lo_mm - HEIGHT_TOLERANCE_MM && g <= hi_mm + HEIGHT_TOLERANCE_MM);
        }
        eprintln!(
            "[real-terrain tolerance] R-5b {id}: {n} samples, pack {min}..{max} mm, DEM {lo_mm}..{hi_mm} mm, tolerance {HEIGHT_TOLERANCE_MM} mm"
        );
    }
}

// ---------------------------------------------------------------------------------------------
// R-5a: route length vs geodesic length
// ---------------------------------------------------------------------------------------------
//
// Method. The pack frame is a local transverse Mercator (k = 1, origin = geo_source origin, WGS84). Each
// route vertex (x, y metres) is turned back into longitude/latitude with an inverse transverse Mercator
// (Kruger series to 4th order in n, written here from the textbook, not taken from gor-area). The geodesic
// length of a leg is then computed on the ellipsoid, independent of the projection: for legs of at most a
// couple of kilometres (in practice tens to hundreds of metres), ds^2 = (M dphi)^2 + (N cos(phi_m) dlambda)^2
// with the meridional radius M and the prime-vertical radius N at the mid latitude, accurate to well under
// 1e-6 relative. The route's geodesic length is the sum of legs, compared with `Route::length_um`.

const WGS84_A: f64 = 6_378_137.0;
const WGS84_F: f64 = 1.0 / 298.257_223_563;

struct Tm {
    lon0: f64,
    a_hat: f64,
    beta: [f64; 4],
    xi0: f64,
    e: f64,
}

impl Tm {
    fn new(lon0_deg: f64, lat0_deg: f64) -> Tm {
        let n = WGS84_F / (2.0 - WGS84_F);
        let (n2, n3, n4) = (n * n, n * n * n, n * n * n * n);
        let e = (WGS84_F * (2.0 - WGS84_F)).sqrt();
        let a_hat = WGS84_A / (1.0 + n) * (1.0 + n2 / 4.0 + n4 / 64.0);
        let alpha = [
            n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0 + 41.0 * n4 / 180.0,
            13.0 * n2 / 48.0 - 3.0 * n3 / 5.0 + 557.0 * n4 / 1440.0,
            61.0 * n3 / 240.0 - 103.0 * n4 / 140.0,
            49_561.0 * n4 / 161_280.0,
        ];
        let beta = [
            n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0 - n4 / 360.0,
            n2 / 48.0 + n3 / 15.0 - 437.0 * n4 / 1440.0,
            17.0 * n3 / 480.0 - 37.0 * n4 / 840.0,
            4_397.0 * n4 / 161_280.0,
        ];
        // The origin lies on the central meridian: eta' = 0 and xi' is the conformal latitude.
        let phi0 = lat0_deg.to_radians();
        let chi0 = (phi0.tan().asinh() - e * (e * phi0.sin()).atanh()).sinh().atan();
        let xi0 = chi0 + alpha.iter().enumerate().map(|(j, a)| a * (2.0 * (j as f64 + 1.0) * chi0).sin()).sum::<f64>();
        Tm { lon0: lon0_deg.to_radians(), a_hat, beta, xi0, e }
    }

    /// Local metres (x east, y north from the origin) to (longitude, latitude) in radians.
    fn inverse(&self, x: f64, y: f64) -> (f64, f64) {
        let eta = x / self.a_hat;
        let xi = y / self.a_hat + self.xi0;
        let (mut xi_p, mut eta_p) = (xi, eta);
        for (j, b) in self.beta.iter().enumerate() {
            let k = 2.0 * (j as f64 + 1.0);
            xi_p -= b * (k * xi).sin() * (k * eta).cosh();
            eta_p -= b * (k * xi).cos() * (k * eta).sinh();
        }
        let chi = (xi_p.sin() / eta_p.cosh()).asin();
        let lam = eta_p.sinh().atan2(xi_p.cos());
        let mut phi = chi;
        for _ in 0..8 {
            phi = (chi.tan().asinh() + self.e * (self.e * phi.sin()).atanh()).sinh().atan();
        }
        (self.lon0 + lam, phi)
    }
}

/// Geodesic distance of a short leg between two (lon, lat) points in radians.
fn short_geodesic_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let e2 = WGS84_F * (2.0 - WGS84_F);
    let phi = (a.1 + b.1) / 2.0;
    let w = (1.0 - e2 * phi.sin().powi(2)).sqrt();
    let n = WGS84_A / w;
    let m = WGS84_A * (1.0 - e2) / (w * w * w);
    ((m * (b.1 - a.1)).powi(2) + (n * phi.cos() * (b.0 - a.0)).powi(2)).sqrt()
}

#[test]
fn r_5a_route_length_agrees_with_the_geodesic_length() {
    for id in real_pack_ids() {
        let pack = open(&id);
        let g = pack.manifest().geo_source.clone().unwrap();
        let tm = Tm::new(g.origin_lon_e7 as f64 / 1e7, g.origin_lat_e7 as f64 / 1e7);
        let s = summary(&id);

        // The inverse projection must reproduce independent committed data: the origin maps to itself and the
        // corners of the terrain extent map onto the geo_source bounding box (checked below).
        let origin = tm.inverse(0.0, 0.0);
        assert!(
            (origin.0.to_degrees() * 1e7 - g.origin_lon_e7 as f64).abs() < 0.5
                && (origin.1.to_degrees() * 1e7 - g.origin_lat_e7 as f64).abs() < 0.5,
            "{id}: the origin maps to itself"
        );
        // The geo_source bbox is the bounding box of the four corners of the terrain extent (`Terrain::bounds`):
        // meridians converge, so the NW corner is the northernmost and the NE or SE corner the easternmost.
        let w = load(&id);
        let r = w.terrain.bounds().expect("terrain bounds");
        let (x0, x1, y0, y1) = (r.min.x_mm as f64 / 1000.0, r.max.x_mm as f64 / 1000.0, r.min.y_mm as f64 / 1000.0, r.max.y_mm as f64 / 1000.0);
        // Sample the whole boundary, not only the corners: when the projection origin lies inside the field the
        // northernmost point of the top edge is where it crosses the central meridian, not a corner.
        let steps = 400;
        let edge: Vec<(f64, f64)> = (0..=steps)
            .flat_map(|k| {
                let f = k as f64 / steps as f64;
                let (x, y) = (x0 + (x1 - x0) * f, y0 + (y1 - y0) * f);
                [(x, y0), (x, y1), (x0, y), (x1, y)]
            })
            .collect();
        let corners: Vec<(f64, f64)> = edge
            .iter()
            .map(|(x, y)| tm.inverse(*x, *y))
            .map(|(lo, la)| (lo.to_degrees() * 1e7, la.to_degrees() * 1e7))
            .collect();
        let max = |f: fn(&(f64, f64)) -> f64| corners.iter().map(f).fold(f64::MIN, f64::max);
        let min = |f: fn(&(f64, f64)) -> f64| corners.iter().map(f).fold(f64::MAX, f64::min);
        for (what, got, want) in [
            ("west", min(|c| c.0), g.west_e7),
            ("east", max(|c| c.0), g.east_e7),
            ("south", min(|c| c.1), g.south_e7),
            ("north", max(|c| c.1), g.north_e7),
        ] {
            assert!((got - want as f64).abs() < 1.5, "{id}: extent {what} {got} vs geo_source {want} (1e-7 deg)");
        }

        assert!(!w.routes.is_empty(), "{id}: a route to check");
        for route in w.routes.values() {
            let pts: Vec<(f64, f64)> =
                route.vertices().iter().map(|v| tm.inverse(v.x_mm as f64 / 1000.0, v.y_mm as f64 / 1000.0)).collect();
            let mut geodesic = 0.0;
            for pair in pts.windows(2) {
                let leg = short_geodesic_m(pair[0], pair[1]);
                assert!(leg < 2_000.0, "{id}: legs are short enough for the local-radius formula ({leg} m)");
                geodesic += leg;
            }
            let pack_len = route.length_um() as f64 / M as f64;
            let rel = (pack_len - geodesic).abs() / geodesic;
            eprintln!(
                "[real-terrain tolerance] R-5a {id}/{}: pack {pack_len:.3} m, geodesic {geodesic:.3} m, relative {rel:.2e}, tolerance {ROUTE_TOLERANCE:.0e}",
                route.id()
            );
            assert!(rel <= ROUTE_TOLERANCE, "{id}: route length {pack_len} m vs geodesic {geodesic} m (relative {rel})");
            assert!(geodesic > 4_000.0, "{id}: a real, multi-kilometre route");
            // The summary's own figure is the same quantity, to its 0.1 m rounding.
            assert!((s["route"]["length_m"].as_f64().unwrap() - pack_len).abs() <= 0.05 + 1e-9, "{id}: summary length vs pack");
        }
    }
}
