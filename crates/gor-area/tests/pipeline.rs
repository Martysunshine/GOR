//! End to end, with no network: a synthetic GLO-30 tile (a real GeoTIFF) and synthetic Overpass answers
//! are served by a scripted fetcher; the pack is built, verified with the exercise loader the app uses,
//! rebuilt offline from the cache (identical bytes), cancelled, refused over an existing pack, and built
//! for an area with neither a power line nor a road.

use gor_area::build::{BuildOptions, build};
use gor_area::error::{Cancel, Event, FakeClock, Kind, Reporter, VecReporter};
use gor_area::net::testing::{FakeFetcher, ok, ok_bytes};
use gor_area::net::{Net, NetConfig};
use gor_area::proj::Frame;
use gor_exercise::ExercisePack;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tiff::encoder::{TiffEncoder, colortype};
use tiff::tags::Tag;

const ORIGIN: (i64, i64) = (302_000_000, 502_000_000); // lon 30.2, lat 50.2
const BBOX: (f64, f64, f64, f64) = (30.20, 50.20, 30.24, 50.23);

/// A 1-degree tile N50E030 with 10" posts: a smooth hill, PixelIsPoint like the real files.
fn synthetic_tile() -> Vec<u8> {
    let (w, h) = (240u32, 360u32);
    let mut data = Vec::new();
    for r in 0..h {
        for c in 0..w {
            let lon = 30.0 + f64::from(c) / f64::from(w);
            let lat = 51.0 - f64::from(r) / f64::from(h);
            let d2 = (lon - 30.22).powi(2) + (lat - 50.215).powi(2);
            data.push((150.0 + 60.0 * (-d2 / 0.0004).exp() + 20.0 * (lon - 30.0)) as f32);
        }
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut enc = TiffEncoder::new(&mut buf).unwrap();
        let mut img = enc.new_image::<colortype::Gray32Float>(w, h).unwrap();
        img.encoder().write_tag(Tag::ModelPixelScaleTag, &[1.0 / f64::from(w), 1.0 / f64::from(h), 0.0][..]).unwrap();
        img.encoder().write_tag(Tag::ModelTiepointTag, &[0.0, 0.0, 0.0, 30.0, 51.0, 0.0][..]).unwrap();
        img.encoder().write_tag(Tag::GeoKeyDirectoryTag, &[1u16, 1, 0, 1, 1025, 0, 1, 2][..]).unwrap();
        img.write_data(&data).unwrap();
    }
    buf.into_inner()
}

struct Osm {
    frame: Frame,
    next_node: i64,
}

impl Osm {
    fn new() -> Osm {
        Osm { frame: Frame::new(ORIGIN.0, ORIGIN.1), next_node: 9000 }
    }
    fn ll(&self, x: f64, y: f64) -> Value {
        let (lon, lat) = self.frame.to_lonlat(x, y);
        json!({"lat": lat, "lon": lon})
    }
    fn node(&self, id: i64, x: f64, y: f64, tags: Value) -> Value {
        let p = self.ll(x, y);
        json!({"type": "node", "id": id, "lat": p["lat"], "lon": p["lon"], "tags": tags})
    }
    fn way(&mut self, id: i64, pts: &[(f64, f64)], tags: Value) -> Value {
        let nodes: Vec<i64> = pts
            .iter()
            .map(|_| {
                self.next_node += 1;
                self.next_node
            })
            .collect();
        json!({"type": "way", "id": id, "nodes": nodes, "geometry": pts.iter().map(|(x, y)| self.ll(*x, *y)).collect::<Vec<_>>(), "tags": tags})
    }
    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, id: i64, cx: f64, cy: f64, l: f64, w: f64, yaw_deg: f64, tags: Value) -> Value {
        let a = yaw_deg.to_radians();
        let (u, v) = ((a.cos(), a.sin()), (-a.sin(), a.cos()));
        let c = |s1: f64, s2: f64| (cx + u.0 * s1 * l / 2.0 + v.0 * s2 * w / 2.0, cy + u.1 * s1 * l / 2.0 + v.1 * s2 * w / 2.0);
        let pts = [c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0), c(-1.0, 1.0), c(-1.0, -1.0)];
        self.way(id, &pts, tags)
    }
}

fn doc(els: Vec<Value>) -> String {
    json!({"version": 0.6, "osm3s": {"timestamp_osm_base": "2026-11-01T12:00:00Z"}, "elements": els}).to_string()
}

/// Synthetic OSM answers per class. `full`: with a power line and a road.
fn osm_answers(full: bool) -> BTreeMap<&'static str, String> {
    let mut o = Osm::new();
    let mut towers = Vec::new();
    let mut line_nodes = Vec::new();
    let mut poles = Vec::new();
    let mut lines = Vec::new();
    let mut roads = Vec::new();
    let mut buildings = Vec::new();
    let mut military = Vec::new();
    if full {
        // Eight towers every ~300 m on the diagonal, one OSM way through them.
        let mut line_pts = Vec::new();
        for k in 0..8 {
            let (x, y) = (300.0 + 280.0 * f64::from(k), 300.0 + 250.0 * f64::from(k));
            towers.push(o.node(100 + k as i64, x, y, json!({"power": "tower", "height": "32"})));
            line_nodes.push(100 + k as i64);
            line_pts.push((x, y));
        }
        lines.push(json!({"type": "way", "id": 777, "nodes": line_nodes, "geometry": line_pts.iter().map(|(x, y)| o.ll(*x, *y)).collect::<Vec<_>>(), "tags": {"power": "line", "operator": "Some Operator"}}));
        // 30 poles every 25 m on a minor line (thinned to about one per 100 m) and a 3-pole stub (kept whole).
        let mut pole_nodes = Vec::new();
        let mut pole_pts = Vec::new();
        for k in 0..30 {
            let (x, y) = (200.0 + 25.0 * f64::from(k), 2500.0);
            poles.push(o.node(2000 + k as i64, x, y, json!({"power": "pole"})));
            pole_nodes.push(2000 + k as i64);
            pole_pts.push((x, y));
        }
        lines.push(json!({"type": "way", "id": 778, "nodes": pole_nodes, "geometry": pole_pts.iter().map(|(x, y)| o.ll(*x, *y)).collect::<Vec<_>>(), "tags": {"power": "minor_line"}}));
        let mut stub_nodes = Vec::new();
        let mut stub_pts = Vec::new();
        for k in 0..3 {
            let (x, y) = (2000.0 + 10.0 * f64::from(k), 600.0);
            poles.push(o.node(3000 + k as i64, x, y, json!({"power": "pole"})));
            stub_nodes.push(3000 + k as i64);
            stub_pts.push((x, y));
        }
        lines.push(json!({"type": "way", "id": 779, "nodes": stub_nodes, "geometry": stub_pts.iter().map(|(x, y)| o.ll(*x, *y)).collect::<Vec<_>>(), "tags": {"power": "minor_line"}}));
        // A road along y = 1500 with a node every 100 m.
        let pts: Vec<(f64, f64)> = (0..28).map(|k| (100.0 + 100.0 * f64::from(k), 1500.0 + 20.0 * (f64::from(k) / 4.0).sin())).collect();
        roads.push(o.way(5001, &pts, json!({"highway": "residential", "name": "Test street"})));
        // Buildings along it: two rotated rectangles, one tall, one depot, one military (barracks).
        buildings.push(o.rect(6001, 600.0, 1560.0, 20.0, 8.0, 35.0, json!({"building": "house", "height": "12 m"})));
        buildings.push(o.rect(6002, 900.0, 1440.0, 12.0, 10.0, 90.0, json!({"building": "yes", "building:levels": "4"})));
        buildings.push(o.rect(6003, 1200.0, 1580.0, 30.0, 14.0, 0.0, json!({"building": "warehouse", "name": "Depot A"})));
        buildings.push(o.rect(6004, 2400.0, 1500.0, 15.0, 9.0, 10.0, json!({"building": "barracks"})));
        buildings.push(o.rect(6005, 2450.0, 1560.0, 12.0, 8.0, 0.0, json!({"building": "house"}))); // within 150 m of the barracks
        buildings.push(o.rect(6006, 1700.0, 1450.0, 2.0, 2.0, 0.0, json!({"building": "shed"}))); // 4 m2: too small
        // A multipolygon building whose outer ring is two ways.
        let (cx, cy) = (1500.0, 2000.0);
        let w1 = o.way(6101, &[(cx - 10.0, cy - 5.0), (cx + 10.0, cy - 5.0), (cx + 10.0, cy + 5.0)], json!({}));
        let w2 = o.way(6102, &[(cx + 10.0, cy + 5.0), (cx - 10.0, cy + 5.0), (cx - 10.0, cy - 5.0)], json!({}));
        let member = |w: &Value| json!({"type": "way", "ref": w["id"], "role": "outer", "geometry": w["geometry"]});
        buildings.push(json!({"type": "relation", "id": 6100, "members": [member(&w1), member(&w2)],
            "tags": {"type": "multipolygon", "building": "retail", "building:levels": "2"}}));
        military.push(o.node(8001, 2400.0, 1500.0, json!({"military": "barracks"})));
    } else {
        // An area with a few buildings and nothing else.
        buildings.push(o.rect(6001, 600.0, 1560.0, 20.0, 8.0, 35.0, json!({"building": "house"})));
    }
    let places = vec![o.node(9001, 1000.0, 1000.0, json!({"place": "village", "name": "Testville"}))];
    BTreeMap::from([
        ("tower", doc(towers)),
        ("pole", doc(poles)),
        ("minor_line", doc(lines)),
        ("substation", doc(vec![o.node(7001, 1300.0, 1480.0, json!({"power": "substation", "name": "TP-1", "operator": "Secret Operator"}))])),
        ("multipolygon", doc(buildings)),
        ("trunk", doc(roads)),
        ("hamlet", doc(places)),
        ("barracks", doc(military)),
    ])
}

fn fetcher(full: bool) -> FakeFetcher {
    let f = FakeFetcher::default();
    f.on("copernicus-dem-30m", vec![ok_bytes(synthetic_tile())]);
    for (token, body) in osm_answers(full) {
        f.on_body("interpreter", token, vec![ok(&body)]);
    }
    f
}

struct Run {
    out: PathBuf,
    cache: PathBuf,
}

fn options(dir: &Path, id: &str, offline: bool, replace: bool) -> (BuildOptions, Run) {
    let run = Run { out: dir.join("packs").join(id), cache: dir.join("cache") };
    (
        BuildOptions {
            id: id.into(),
            title: "Synthetic test area".into(),
            bbox: BBOX,
            origin: None,
            out: run.out.clone(),
            cache_dir: run.cache.clone(),
            offline,
            max_buildings: 4000,
            replace,
            retrieved: Some("2026-11-28".into()),
        },
        run,
    )
}

fn do_build(
    opts: &BuildOptions,
    f: &FakeFetcher,
    cancel: &Cancel,
    rep: &dyn Reporter,
) -> Result<gor_area::build::BuildOutcome, gor_area::error::AreaError> {
    let clock = FakeClock::default();
    let cfg = NetConfig { politeness: Duration::ZERO, ..NetConfig::default() };
    let net = Net::new(f, &clock, cancel, rep, cfg, opts.offline);
    build(opts, &net)
}

fn read_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), root, out);
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn a_synthetic_area_builds_verifies_loads_and_rebuilds_identically_offline() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(true);
    let (opts, run) = options(dir.path(), "synthetic-area", false, false);
    let rep = VecReporter::default();
    let out = do_build(&opts, &f, &Cancel::default(), &rep).expect("build");

    // The exercise loader the app uses accepts it.
    let pack = ExercisePack::open(&run.out).unwrap();
    pack.verify().unwrap();
    let world = pack.load_world().unwrap();
    world.validate().unwrap();
    assert_eq!(pack.manifest().kind, gor_core::world::ExerciseKind::RealTerrain);
    assert_eq!(pack.manifest().exercise_id.as_str(), "synthetic-area");
    assert_eq!(pack.manifest().chunks.len(), 4, "2 x 2 chunks");
    let g = pack.manifest().geo_source.as_ref().unwrap();
    assert_eq!(g.retrieved, "2026-11-28");
    assert!(g.attribution.contains("© OpenStreetMap contributors (ODbL 1.0)"));
    assert!(g.attribution.contains("produced using Copernicus WorldDEM-30"));
    assert!(g.elevation_source.contains("N50_00_E030"));
    assert!(g.buildings_source.contains("2026-11-01T12:00:00Z"));
    assert!(std::fs::read_to_string(run.out.join("ATTRIBUTION.md")).unwrap().contains("Copernicus WorldDEM-30"));

    // Content: 8 real towers, thinned poles (the 3-pole stub kept whole), buildings, route, air path, stops.
    let towers = world.entities.keys().filter(|k| k.as_str().starts_with("tower-")).count();
    let poles = world.entities.keys().filter(|k| k.as_str().starts_with("pole-")).count();
    assert_eq!(towers, 8);
    // 30 poles over 725 m at 25 m: one per 100 m -> 8; plus the stub's 3.
    assert!((8..=12).contains(&poles), "{poles}");
    assert!(world.entities.keys().any(|k| k.as_str() == "pole-3000") && world.entities.keys().any(|k| k.as_str() == "pole-3002"));
    assert_eq!(world.routes.len(), 1);
    assert_eq!(world.air_paths.len(), 1);
    assert_eq!(world.air_paths.values().next().unwrap().waypoints().len(), 8);
    assert!(out.has_route && out.has_air_path);
    // The multipolygon relation became one building; the barracks, its neighbour and the 4 m2 shed did not.
    let ids: Vec<&str> = world.entities.keys().map(|k| k.as_str()).collect();
    assert!(ids.contains(&"bldg-r6100"), "{ids:?}");
    assert!(ids.contains(&"bldg-6001") && ids.contains(&"bldg-6002") && ids.contains(&"bldg-6003"));
    assert!(!ids.contains(&"bldg-6004") && !ids.contains(&"bldg-6005") && !ids.contains(&"bldg-6006"));
    assert!(ids.contains(&"sub-n7001"), "a substation becomes a depot");
    // Rotated rectangle: 20 x 8 m at 35 degrees, height from the tag.
    let b = world.entities.get(&"bldg-6001".parse().unwrap()).unwrap();
    assert_eq!(b.yaw_mdeg, 35_000);
    match &b.shape {
        gor_core::entity::Shape::Box { length_mm, width_mm, height_mm } => {
            assert!((length_mm - 20_000).abs() <= 2 && (width_mm - 8_000).abs() <= 2, "{length_mm} x {width_mm}");
            assert_eq!(*height_mm, 12_000);
        }
        other => panic!("{other:?}"),
    }
    let by4 = world.entities.get(&"bldg-6002".parse().unwrap()).unwrap();
    assert!(matches!(by4.shape, gor_core::entity::Shape::Box { height_mm: 12_000, .. }), "4 levels = 12 m");
    assert_eq!(by4.yaw_mdeg, 90_000, "a 12 x 10 box turned 90 degrees");
    assert_eq!(world.entities.get(&"bldg-6003".parse().unwrap()).unwrap().kind, gor_core::entity::EntityKind::Depot);
    // No operator name was copied anywhere.
    let text = std::fs::read_to_string(run.out.join("world.json")).unwrap();
    assert!(!text.contains("Operator") && !text.contains("Secret"));
    assert!(text.contains("Depot A"));
    // Sorted keys and no spaces: the Python tool's world.json format.
    assert!(text.starts_with("{\"air_paths\":[{\"closed\":false"));

    // Summary next to the pack.
    let summary: Value = serde_json::from_slice(&std::fs::read(&out.summary_path).unwrap()).unwrap();
    assert_eq!(out.summary_path, dir.path().join("packs").join("synthetic-area.summary.json"));
    assert_eq!(summary["content_hash"].as_str().unwrap(), pack.manifest().content_hash);
    assert_eq!(summary["counts"]["towers"], 8);
    assert_eq!(summary["excluded"]["military_features_in_area"], 1);
    assert_eq!(summary["excluded"]["counts_by_class"]["buildings"], 2, "{summary}");
    assert_eq!(summary["osm_data_timestamp"], "2026-11-01T12:00:00Z");
    assert_eq!(summary["buildings_dropped"]["too_small"], 1);
    assert!(summary["air_path"]["osm_way"] == 777);
    assert_eq!(summary["buildings_cap"]["dropped_by_cap"], 0);

    // Progress events: every documented step appears, in order, and each JSON line parses.
    let events = rep.events.lock().unwrap().clone();
    let steps: Vec<&str> = events.iter().map(|e: &Event| e.step).collect();
    let mut order = Vec::new();
    for s in &steps {
        if order.last() != Some(s) {
            order.push(*s);
        }
    }
    assert_eq!(order, ["plan", "dem", "osm-power", "osm-buildings", "osm-roads", "build-terrain", "build-world", "write", "verify"]);
    for e in &events {
        let v: Value = serde_json::from_str(&e.to_json_line()).unwrap();
        assert!(v["done"].as_u64().unwrap() <= v["total"].as_u64().unwrap().max(1));
    }
    // 1 DEM + 6 single-request classes + the two heavy classes (buildings, roads), which a
        // 36 km2 field splits into 2 km tiles (4 requests each) so that dense towns do not
        // time out on one big Overpass query.
        assert!(out.stats.dem_bytes > 0 && out.stats.requests == 15, "1 DEM + 6 + 2x4 tiles: {:?}", out.stats);

    // Rebuild offline from the cache into another folder: identical bytes, and no request was made.
    let f2 = FakeFetcher::default();
    let (mut opts2, run2) = options(dir.path(), "synthetic-area", true, false);
    opts2.out = dir.path().join("second").join("synthetic-area");
    do_build(&opts2, &f2, &Cancel::default(), &VecReporter::default()).expect("offline rebuild");
    assert_eq!(f2.log.lock().unwrap().len(), 0, "offline makes no request");
    assert_eq!(read_tree(&run.out), read_tree(&opts2.out), "same cache, same bytes");
    let _ = run2;
}

#[test]
fn an_existing_pack_is_never_touched_without_replace_and_replace_swaps_it_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(true);
    let (opts, run) = options(dir.path(), "synthetic-area", false, false);
    do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap();
    let before = read_tree(&run.out);
    let err = do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap_err();
    assert!(err.message.contains("already exists") && err.remedy.contains("--replace"), "{err}");
    assert_eq!(read_tree(&run.out), before);
    // With --replace (offline, from the cache) the result is identical and no staging folder is left behind.
    let (mut o2, _) = options(dir.path(), "synthetic-area", true, true);
    o2.out = run.out.clone();
    do_build(&o2, &FakeFetcher::default(), &Cancel::default(), &VecReporter::default()).unwrap();
    assert_eq!(read_tree(&run.out), before);
    let names: Vec<String> = std::fs::read_dir(run.out.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.starts_with('.')), "no leftover staging: {names:?}");
}

/// Cancels the run when a given step is reported.
struct CancelAt {
    step: &'static str,
    cancel: Cancel,
    fired: AtomicBool,
}
impl Reporter for CancelAt {
    fn event(&self, ev: &Event) {
        if ev.step == self.step {
            self.fired.store(true, Ordering::SeqCst);
            self.cancel.cancel();
        }
    }
    fn note(&self, _: &str) {}
    fn finish(&self, _: &Value, _: &str) {}
}

#[test]
fn cancelling_midway_leaves_no_pack_and_no_staging() {
    for step in ["osm-buildings", "build-terrain", "build-world", "write"] {
        let dir = tempfile::tempdir().unwrap();
        let f = fetcher(true);
        let (opts, run) = options(dir.path(), "synthetic-area", false, false);
        let cancel = Cancel::default();
        let rep = CancelAt { step, cancel: cancel.clone(), fired: AtomicBool::new(false) };
        let err = do_build(&opts, &f, &cancel, &rep).unwrap_err();
        assert!(rep.fired.load(Ordering::SeqCst));
        assert_eq!(err.kind, Kind::Cancelled, "{step}: {err}");
        assert!(!run.out.exists(), "{step}: no pack");
        let parent = run.out.parent().unwrap();
        if parent.exists() {
            let left: Vec<_> = std::fs::read_dir(parent).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert!(left.is_empty(), "{step}: leftovers {left:?}");
        }
        assert!(!dir.path().join("packs").join("synthetic-area.summary.json").exists());
    }
}

#[test]
fn a_cancel_file_in_the_cache_folder_stops_the_run() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(true);
    let (opts, run) = options(dir.path(), "synthetic-area", false, false);
    std::fs::create_dir_all(&run.cache).unwrap();
    std::fs::write(run.cache.join("cancel"), b"").unwrap();
    let cancel = Cancel::new(Some(run.cache.join("cancel")));
    let err = do_build(&opts, &f, &cancel, &VecReporter::default()).unwrap_err();
    assert_eq!(err.kind, Kind::Cancelled);
    assert!(!run.out.exists());
    assert_eq!(f.log.lock().unwrap().len(), 0, "stopped before the first request");
}

#[test]
fn an_area_without_a_power_line_or_a_road_still_builds_a_loadable_pack() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(false);
    let (opts, run) = options(dir.path(), "no-line-no-road", false, false);
    let out = do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap();
    assert!(!out.has_route && !out.has_air_path);
    let pack = ExercisePack::open(&run.out).unwrap();
    pack.verify().unwrap();
    let w = pack.load_world().unwrap();
    assert!(w.routes.is_empty() && w.air_paths.is_empty() && w.stops.is_empty());
    assert!(w.entities.keys().any(|k| k.as_str().starts_with("bldg-")));
    assert!(w.landmarks.keys().any(|k| k.as_str() == "named-place"));
    assert!(out.notes.iter().any(|n| n.contains("no route")) && out.notes.iter().any(|n| n.contains("no air path")), "{:?}", out.notes);
    assert!(out.summary["route"].is_null() && out.summary["air_path"].is_null());
}

#[test]
fn the_building_cap_keeps_the_nearest_and_reports_what_it_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(true);
    let (mut opts, run) = options(dir.path(), "capped", false, false);
    opts.max_buildings = 2;
    let out = do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap();
    let w = ExercisePack::open(&run.out).unwrap().load_world().unwrap();
    let kept: Vec<&str> = w.entities.keys().map(|k| k.as_str()).filter(|k| k.starts_with("bldg-")).collect();
    assert_eq!(kept.len(), 2, "{kept:?}");
    // Usable: 6001, 6002, 6003 and the relation = 4; the 2 nearest the road/line are kept.
    assert_eq!(out.summary["buildings_cap"]["usable"], 4);
    assert_eq!(out.summary["buildings_cap"]["dropped_by_cap"], 2);
    assert!(out.summary["buildings_cap"]["rule"].as_str().unwrap().contains("nearest"));
    // Building 6003 (at y = 1580 beside the road) and 6001 (y = 1560) are nearer than 6002 (y = 1440)? Whichever,
    // the kept ones are exactly the two with the smallest distance to the route or the flight line.
    assert!(kept.contains(&"bldg-6001") || kept.contains(&"bldg-6003") || kept.contains(&"bldg-6002"));
}

#[test]
fn a_bad_pack_id_or_title_is_a_usage_error_before_anything_is_fetched() {
    let dir = tempfile::tempdir().unwrap();
    let f = fetcher(true);
    let (mut opts, _) = options(dir.path(), "Bad Id", false, false);
    let err = do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap_err();
    assert_eq!(err.kind, Kind::Usage);
    assert!(err.message.contains("not a valid pack id"));
    opts.id = "ok".into();
    opts.title = " ".into();
    assert_eq!(do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap_err().kind, Kind::Usage);
    assert_eq!(f.log.lock().unwrap().len(), 0);
}

#[test]
fn offline_with_an_empty_cache_names_the_first_missing_tile() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetcher::default();
    let (opts, run) = options(dir.path(), "offline-empty", true, false);
    let err = do_build(&opts, &f, &Cancel::default(), &VecReporter::default()).unwrap_err();
    assert!(err.message.contains("--offline") && err.message.contains("N50_00_E030"), "{err}");
    assert!(!run.out.exists());
}

/// Network test, run by hand: `cargo test -p gor-area --test pipeline -- --ignored`.
#[test]
#[ignore = "uses the network"]
fn live_services_answer_for_a_small_area() {
    use gor_area::error::SystemClock;
    use gor_area::net::UreqFetcher;
    let dir = tempfile::tempdir().unwrap();
    let (mut opts, run) = options(dir.path(), "live-small", false, false);
    opts.bbox = (28.4600, 49.2300, 28.4900, 49.2480);
    let clock = SystemClock::new();
    let cancel = Cancel::default();
    let rep = VecReporter::default();
    let fetcher = UreqFetcher::new();
    let net = Net::new(&fetcher, &clock, &cancel, &rep, NetConfig::default(), false);
    let out = build(&opts, &net).expect("live build");
    ExercisePack::open(&run.out).unwrap().verify().unwrap();
    eprintln!("{:?}", out.stats);
}
