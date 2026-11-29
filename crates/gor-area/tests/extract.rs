//! The offline OSM extract: synthetic PBF fixtures (written with the crate's own test writer), indexing,
//! equivalence with the Overpass path, corruption, resumable download and source selection. No network.

use gor_area::error::{Cancel, FakeClock, NullReporter, VecReporter};
use gor_area::extract::download::{self, DownloadOptions};
use gor_area::extract::index::{IndexOptions, build_index, iso_from_epoch};
use gor_area::extract::testing::{FakeRangeServer, PbfBuilder};
use gor_area::extract::{ExtractIndex, ExtractMode, SourceChoice, select};
use gor_area::net::testing::{FakeFetcher, ok, status};
use gor_area::net::{Cache, Net, NetConfig};
use gor_area::osm::{self, BBox};
use gor_area::viewport::{ViewportRequest, viewport_data};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

const BBOX: (f64, f64, f64, f64) = (30.20, 50.20, 30.24, 50.23);
const TS: i64 = 1_795_900_000;

/// The same world as a PBF and as an Overpass document.
struct World {
    pbf: PbfBuilder,
    els: Vec<Value>,
    next: i64,
}

fn tags_json(t: &[(&str, &str)]) -> Value {
    Value::Object(t.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect())
}

impl World {
    fn new() -> Self {
        World { pbf: PbfBuilder::default(), els: vec![], next: 100_000 }
    }
    fn node(&mut self, id: i64, lat: f64, lon: f64, t: &[(&str, &str)]) {
        self.pbf.node(id, lat, lon, t);
        self.els.push(json!({"type": "node", "id": id, "lat": lat, "lon": lon, "tags": tags_json(t)}));
    }
    /// Plain ways: points become fresh untagged nodes.
    fn raw_way(&mut self, id: i64, pts: &[(f64, f64)], t: &[(&str, &str)]) -> Value {
        let mut ids = Vec::new();
        for (lon, lat) in pts {
            self.next += 1;
            self.pbf.node(self.next, *lat, *lon, &[]);
            ids.push(self.next);
        }
        if pts.first() == pts.last() && pts.len() > 2 {
            // Closed ring: reuse the first node id at the end.
            let first = ids[0];
            *ids.last_mut().unwrap() = first;
        }
        self.pbf.way(id, &ids, t);
        json!({"type": "way", "id": id, "nodes": ids, "geometry": pts.iter().map(|(lon, lat)| json!({"lat": lat, "lon": lon})).collect::<Vec<_>>(), "tags": tags_json(t)})
    }
    fn way(&mut self, id: i64, pts: &[(f64, f64)], t: &[(&str, &str)]) {
        let e = self.raw_way(id, pts, t);
        self.els.push(e);
    }
    fn rect(&mut self, id: i64, lon: f64, lat: f64, d: f64, t: &[(&str, &str)]) {
        let pts = [(lon, lat), (lon + d, lat), (lon + d, lat + d * 0.6), (lon, lat + d * 0.6), (lon, lat)];
        self.way(id, &pts, t);
    }
    fn overpass_doc(&self) -> String {
        let mut els = self.els.clone();
        els.sort_by_key(|e| e["id"].as_i64());
        json!({"osm3s": {"timestamp_osm_base": iso_from_epoch(TS)}, "elements": els}).to_string()
    }
}

fn world() -> World {
    let mut w = World::new();
    w.pbf.timestamp = Some(TS);
    let road: Vec<(f64, f64)> = (0..40).map(|k| (30.20 + 0.001 * f64::from(k), 50.215 + 0.00001 * f64::from(k % 2))).collect();
    w.way(10, &road, &[("highway", "primary"), ("name", "Main road"), ("operator", "X")]);
    w.way(11, &[(30.21, 50.20), (30.21, 50.23)], &[("highway", "track")]);
    w.way(20, &[(30.20, 50.205), (30.23, 50.225)], &[("power", "line")]);
    w.node(30, 50.205, 30.20, &[("power", "tower")]);
    w.node(31, 50.206, 30.201, &[("power", "pole")]);
    w.node(32, 50.207, 30.202, &[("power", "substation"), ("name", "TP-1")]);
    w.node(40, 50.21, 30.215, &[("place", "village"), ("name", "Testville")]);
    w.way(50, &[(30.22, 50.21), (30.225, 50.21), (30.225, 50.213), (30.22, 50.213), (30.22, 50.21)], &[("natural", "water")]);
    w.way(51, &[(30.20, 50.222), (30.24, 50.224)], &[("waterway", "river")]);
    // A military node, and a building 60 m away that the 150 m buffer removes.
    w.node(60, 50.2200, 30.2300, &[("military", "barracks")]);
    w.rect(61, 30.2305, 50.2200, 0.0004, &[("building", "yes")]);
    w.rect(62, 30.2100, 50.2150, 0.0004, &[("building", "house")]);
    w.rect(63, 30.2120, 50.2150, 0.0004, &[("building", "warehouse")]);
    w.rect(64, 30.2140, 50.2150, 0.0004, &[("building", "yes")]);
    // A building with a courtyard: a multipolygon relation (outer and inner member ways are untagged).
    let outer = [(30.2160, 50.2100), (30.2168, 50.2100), (30.2168, 50.21048), (30.2160, 50.21048), (30.2160, 50.2100)];
    let inner = [(30.21625, 50.21015), (30.21655, 50.21015), (30.21655, 50.21033), (30.21625, 50.21033), (30.21625, 50.21015)];
    let (o, i) = (w.raw_way(71, &outer, &[]), w.raw_way(72, &inner, &[]));
    w.pbf.relation(70, &[(1, 71, "outer"), (1, 72, "inner")], &[("type", "multipolygon"), ("building", "yes")]);
    w.els.push(json!({"type": "relation", "id": 70, "tags": {"type": "multipolygon", "building": "yes"},
        "members": [{"type": "way", "ref": 71, "role": "outer", "geometry": o["geometry"]}, {"type": "way", "ref": 72, "role": "inner", "geometry": i["geometry"]}]}));
    // Ignored: an unrelated way and a node with an irrelevant tag.
    w.raw_way(80, &[(30.2, 50.2), (30.21, 50.21)], &[("amenity", "bench")]);
    w.pbf.node(81, 50.21, 30.21, &[("amenity", "cafe")]);
    w
}

fn index(pbf: &[u8], dir: &Path) -> ExtractIndex {
    let file = dir.join("t.osm.pbf");
    std::fs::write(&file, pbf).unwrap();
    build_index(&IndexOptions::new(&file, dir), &Cancel::default(), &NullReporter).unwrap();
    ExtractIndex::open(dir).unwrap()
}

fn net_cfg() -> NetConfig {
    NetConfig { politeness: Duration::ZERO, ..NetConfig::default() }
}

fn strip(mut v: Value) -> String {
    let o = v.as_object_mut().unwrap();
    o.remove("tiles");
    o.remove("source");
    v.to_string()
}

fn req(zoom: f64, max_b: usize) -> ViewportRequest {
    ViewportRequest { bbox: BBOX, zoom_km: zoom, max_buildings: max_b }
}

fn files_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(d: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                walk(&e.path(), out);
            } else {
                out.push(e.path());
            }
        }
    }
    let mut v = Vec::new();
    walk(&dir.join("extract"), &mut v);
    v.sort();
    v.into_iter().map(|p| (p.strip_prefix(dir).unwrap().display().to_string(), std::fs::read(&p).unwrap())).collect()
}

#[test]
fn the_viewport_from_the_extract_equals_the_viewport_from_overpass() {
    let w = world();
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    assert_eq!(ex.timestamp(), iso_from_epoch(TS));
    assert!(ex.source_note().contains("Geofabrik GmbH, 2026-"), "{}", ex.source_note());

    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let nf = FakeFetcher::default();
    let net_ex = Net::new(&nf, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Only);
    let from_ex = viewport_data(&net_ex, &Cache::new(d.path().join("c1")), &req(3.0, 5000)).unwrap();
    assert_eq!(nf.log.lock().unwrap().len(), 0, "no network request with the extract");
    assert_eq!(from_ex["source"]["kind"], "extract");
    assert!(from_ex["source"]["attribution"].as_str().unwrap().contains("Geofabrik"));

    let of = FakeFetcher::default();
    of.on_body("interpreter", "highway", vec![ok(&w.overpass_doc())]);
    let net_op = Net::new(&of, &clock, &cancel, &rep, net_cfg(), false);
    let from_op = viewport_data(&net_op, &Cache::new(d.path().join("c2")), &req(3.0, 5000)).unwrap();
    assert_eq!(from_op["source"]["kind"], "overpass");

    assert_eq!(strip(from_ex.clone()), strip(from_op), "same structure, counts and ordering from either source");
    // Content checks on the extract answer: exclusion, multipolygon, names without operators.
    let ids: Vec<String> = from_ex["buildings"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().to_string()).collect();
    assert!(!ids.contains(&"61".to_string()), "within 150 m of the barracks: {ids:?}");
    assert!(ids.iter().any(|i| i.starts_with("r70")), "{ids:?}");
    assert_eq!(from_ex["excluded"]["military_features"], 1);
    assert_eq!(from_ex["counts"]["towers"], 1);
    assert_eq!(from_ex["places"][0]["name"], "Testville");
    assert!(!from_ex.to_string().contains("operator") && !from_ex.to_string().contains("bench"));
    // The wide zoom drops minor roads and turns buildings into density cells, as before.
    let wide = viewport_data(&net_ex, &Cache::new(d.path().join("c1")), &req(10.0, 5000)).unwrap();
    assert_eq!(wide["buildings"].as_array().unwrap().len(), 0);
}

#[test]
fn class_documents_have_the_overpass_shape_and_the_same_selection() {
    let w = world();
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    let b = BBox { south: 50.20, west: 30.20, north: 50.23, east: 30.24 };
    let towers = ex.class_doc("towers", b).unwrap();
    assert_eq!(towers["elements"], json!([{"type": "node", "id": 30, "lat": 50.205, "lon": 30.20, "tags": {"power": "tower"}}]));
    assert_eq!(towers["osm3s"]["timestamp_osm_base"], iso_from_epoch(TS));
    let subs = ex.class_doc("substations", b).unwrap();
    assert_eq!(subs["elements"][0]["tags"]["name"], "TP-1");
    let roads = ex.class_doc("roads", b).unwrap();
    assert_eq!(roads["elements"].as_array().unwrap().len(), 1, "the track is not one of the six pack road classes");
    assert_eq!(roads["elements"][0]["nodes"].as_array().unwrap().len(), 40);
    assert_eq!(roads["elements"][0]["geometry"].as_array().unwrap().len(), 40);
    let lines = ex.class_doc("lines", b).unwrap();
    assert_eq!(lines["elements"][0]["id"], 20);
    let bl = ex.class_doc("buildings", b).unwrap();
    let kinds: Vec<(&str, i64)> = bl["elements"].as_array().unwrap().iter().map(|e| (e["type"].as_str().unwrap(), e["id"].as_i64().unwrap())).collect();
    assert_eq!(kinds, vec![("way", 61), ("way", 62), ("way", 63), ("way", 64), ("relation", 70)], "sorted by type then id");
    let rel = &bl["elements"][4];
    assert_eq!(rel["members"].as_array().unwrap().len(), 2, "outer and inner member ways with geometry");
    assert_eq!(rel["members"][1]["role"], "inner");
    let mil = ex.class_doc("military", b).unwrap();
    assert_eq!(mil["elements"].as_array().unwrap().len(), 1);
    // A box elsewhere is empty; a box touching only the river's end still finds it (segment crossing).
    assert!(ex.class_doc("towers", BBox { south: 49.0, west: 28.0, north: 49.05, east: 28.05 }).unwrap()["elements"].as_array().unwrap().is_empty());
    let tiny = BBox { south: 50.2229, west: 30.2200, north: 50.2231, east: 30.2201 };
    assert_eq!(ex.class_doc("viewport", tiny).unwrap()["elements"].as_array().unwrap().iter().filter(|e| e["id"] == 51).count(), 1);
}

#[test]
fn an_element_exactly_on_a_tile_edge_is_found_from_both_sides() {
    let mut w = World::new();
    w.node(1, 50.20, 30.25, &[("power", "tower")]); // 30.25 deg = 302 500 000 e7 = tile 605 exactly
    w.node(2, 50.25, 30.2499999, &[("power", "tower")]);
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    let west = BBox { south: 50.19, west: 30.20, north: 50.21, east: 30.25 };
    let east = BBox { south: 50.19, west: 30.25, north: 50.21, east: 30.30 };
    assert_eq!(ex.class_doc("towers", west).unwrap()["elements"].as_array().unwrap().len(), 1);
    assert_eq!(ex.class_doc("towers", east).unwrap()["elements"].as_array().unwrap().len(), 1);
    let north_edge = BBox { south: 50.24, west: 30.2, north: 50.25, east: 30.3 };
    assert_eq!(ex.class_doc("towers", north_edge).unwrap()["elements"].as_array().unwrap().len(), 1);
}

#[test]
fn the_index_is_deterministic_and_the_spill_path_gives_the_same_bytes() {
    let w = world();
    let pbf = w.pbf.build();
    let (a, b, c) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let ra = {
        let f = a.path().join("t.osm.pbf");
        std::fs::write(&f, &pbf).unwrap();
        build_index(&IndexOptions::new(&f, a.path()), &Cancel::default(), &NullReporter).unwrap()
    };
    index(&pbf, b.path());
    assert_eq!(files_of(a.path()), files_of(b.path()), "two runs, identical bytes");
    assert_eq!(ra.spill_runs, 1);
    assert!(ra.tile_files > 0 && ra.index_bytes > 0 && ra.ways_kept > 0 && ra.relations_kept == 1);

    // Many small PBF blocks, a spill after every 3 node ids, a 1-block node cache and 3 buckets.
    let mut small = w.pbf.clone();
    small.per_block = 5;
    let f = c.path().join("t.osm.pbf");
    std::fs::write(&f, small.build()).unwrap();
    let mut o = IndexOptions::new(&f, c.path());
    o.spill_nodes = 3;
    o.node_cache_blocks = 1;
    o.buckets = 3;
    let rc = build_index(&o, &Cancel::default(), &NullReporter).unwrap();
    assert!(rc.spill_runs > 5, "the spill path ran: {} runs", rc.spill_runs);
    let (fa, fc) = (files_of(a.path()), files_of(c.path()));
    let tiles = |v: &[(String, Vec<u8>)]| v.iter().filter(|(n, _)| n.contains("tiles")).cloned().collect::<Vec<_>>();
    assert_eq!(tiles(&fa), tiles(&fc), "same tile files whatever the block size, spill threshold and buckets");
    assert!(!c.path().join("extract.work").exists() && !c.path().join("extract.new").exists(), "temporary files are removed");
}

#[test]
fn raw_blobs_and_a_missing_replication_timestamp_work() {
    let mut w = world();
    w.pbf.raw = true;
    w.pbf.timestamp = None;
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    assert_eq!(ex.timestamp(), "");
    assert_eq!(ex.class_doc("towers", BBox { south: 50.2, west: 30.2, north: 50.23, east: 30.24 }).unwrap()["elements"].as_array().unwrap().len(), 1);
}

#[test]
fn corrupt_truncated_and_unsorted_files_are_refused_naming_the_file() {
    let w = world();
    let bytes = w.pbf.build();
    let d = tempfile::tempdir().unwrap();
    let try_index = |name: &str, data: &[u8]| {
        let f = d.path().join(name);
        std::fs::write(&f, data).unwrap();
        build_index(&IndexOptions::new(&f, d.path().join(format!("c-{name}"))), &Cancel::default(), &NullReporter)
    };
    let e = try_index("trunc.osm.pbf", &bytes[..bytes.len() - 7]).unwrap_err();
    assert!(e.message.contains("trunc.osm.pbf") && e.message.contains("truncated"), "{e}");
    let e = try_index("junk.osm.pbf", b"this is not a pbf file at all, just text").unwrap_err();
    assert!(e.message.contains("junk.osm.pbf"), "{e}");
    let e = try_index("empty.osm.pbf", b"").unwrap_err();
    assert!(e.message.contains("empty.osm.pbf"), "{e}");
    let mut unsorted = w.pbf.clone();
    unsorted.sorted_flag = false;
    let e = try_index("unsorted.osm.pbf", &unsorted.build()).unwrap_err();
    assert!(e.message.contains("not sorted"), "{e}");
    // A damaged zlib stream inside a data blob.
    let mut damaged = bytes.clone();
    let n = damaged.len();
    for b in &mut damaged[n - 40..n - 20] {
        *b ^= 0x5a;
    }
    let e = try_index("damaged.osm.pbf", &damaged).unwrap_err();
    assert!(e.message.contains("damaged.osm.pbf"), "{e}");
    assert!(!d.path().join("c-trunc.osm.pbf").join("extract").exists(), "no half-written index is left");
    // A missing index is explained.
    let e = ExtractIndex::open(&d.path().join("nothing")).unwrap_err();
    assert!(e.message.contains("no extract index") && e.remedy.contains("extract index"), "{e}");
}

#[test]
fn an_unfinished_or_foreign_index_is_not_used() {
    let w = world();
    let d = tempfile::tempdir().unwrap();
    index(&w.pbf.build(), d.path());
    let mp = d.path().join("extract").join("manifest.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&mp).unwrap()).unwrap();
    v["complete"] = json!(false);
    std::fs::write(&mp, v.to_string()).unwrap();
    assert!(ExtractIndex::open(d.path()).unwrap_err().message.contains("did not finish"));
    v["complete"] = json!(true);
    v["version"] = json!(99);
    std::fs::write(&mp, v.to_string()).unwrap();
    assert!(ExtractIndex::open(d.path()).unwrap_err().message.contains("version"));
}

#[test]
fn auto_uses_overpass_first_and_the_extract_only_as_a_covering_fallback() {
    let mut w = world();
    w.pbf.bbox = Some((30.0, 50.0, 31.0, 51.0));
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let cache_dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(cache_dir.path());
    let towers = osm::class("towers").unwrap();
    let inside = BBox { south: 50.20, west: 30.20, north: 50.23, east: 30.24 };
    let outside = BBox { south: 49.20, west: 28.50, north: 49.23, east: 28.55 };
    assert!(ex.covers(&inside) && !ex.covers(&outside));

    // Overpass answers: the extract is not touched, the answer is Overpass's.
    let live = r#"{"osm3s":{"timestamp_osm_base":"LIVE"},"elements":[]}"#;
    let f = FakeFetcher::default();
    f.on("interpreter", vec![ok(live)]);
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Fallback);
    let doc = net.osm_class(&cache, towers, inside, None, &mut |_| {}).unwrap();
    assert_eq!(doc["osm3s"]["timestamp_osm_base"], "LIVE");
    assert_eq!(net.stats().extract_served, 0);

    // Overpass is down (a fresh cache): a covered area is answered from the extract, and later classes do not wait for Overpass again.
    let down_dir = tempfile::tempdir().unwrap();
    let down = Cache::new(down_dir.path());
    let f = FakeFetcher::default();
    f.on("interpreter", vec![status(502)]);
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Fallback);
    let doc = net.osm_class(&down, towers, inside, None, &mut |_| {}).unwrap();
    assert_eq!(doc["elements"].as_array().unwrap().len(), 1);
    let calls = f.log.lock().unwrap().len();
    assert!(calls >= 4, "all mirrors were tried first ({calls})");
    let _ = net.osm_class(&down, osm::class("poles").unwrap(), inside, None, &mut |_| {}).unwrap();
    assert_eq!(f.log.lock().unwrap().len(), calls, "no more Overpass requests once it is known to be down");
    assert_eq!(net.stats().extract_served, 2);
    assert_eq!(net.stats().mirror_by_class["towers"], "extract");

    // An area the extract does not cover keeps the Overpass error.
    let f = FakeFetcher::default();
    f.on("interpreter", vec![status(502)]);
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Fallback);
    let e = net.osm_class(&down, towers, outside, None, &mut |_| {}).unwrap_err();
    assert!(e.message.contains("Overpass mirrors failed"), "{e}");

    // The cache stays preferred over everything when it has the class (a hit, no request).
    let f = FakeFetcher::default();
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Fallback);
    let again = net.osm_class(&cache, towers, inside, None, &mut |_| {}).unwrap();
    assert_eq!(again["elements"].as_array().unwrap().len(), 0, "first run cached Overpass's empty answer");
    assert_eq!(net.stats().cache_hits, 1);

    // Selection: auto without an index is plain Overpass; extract without one is an error; with one: fallback / only.
    let empty = tempfile::tempdir().unwrap();
    let (none, mode) = select(SourceChoice::Auto, empty.path(), &NullReporter).unwrap();
    assert!(none.is_none() && mode == ExtractMode::Off);
    assert!(select(SourceChoice::Extract, empty.path(), &NullReporter).is_err());
    assert_eq!(select(SourceChoice::Auto, d.path(), &NullReporter).unwrap().1, ExtractMode::Fallback);
    assert_eq!(select(SourceChoice::Extract, d.path(), &NullReporter).unwrap().1, ExtractMode::Only);
    assert!(select(SourceChoice::Overpass, d.path(), &NullReporter).unwrap().0.is_none());
}

#[test]
fn viewport_reports_cache_hits_and_downloads() {
    let w = world();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let d = tempfile::tempdir().unwrap();
    let f = FakeFetcher::default();
    f.on_body("interpreter", "highway", vec![ok(&w.overpass_doc())]);
    let cache = Cache::new(d.path());
    let n_tiles = gor_area::viewport::tiles_for(BBOX).len() as u64;
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false);
    viewport_data(&net, &cache, &req(3.0, 100)).unwrap();
    assert_eq!((net.stats().cache_hits, net.stats().cache_downloads), (0, n_tiles));
    let net2 = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false);
    viewport_data(&net2, &cache, &req(3.0, 100)).unwrap();
    assert_eq!((net2.stats().cache_hits, net2.stats().cache_downloads), (n_tiles, 0));
    let details: Vec<String> = rep.events.lock().unwrap().iter().map(|e| e.detail.clone()).collect();
    assert!(details.iter().any(|d| d.contains("(downloaded)")) && details.iter().any(|d| d.contains("(cache)")), "{details:?}");
}

// ---- map layers --------------------------------------------------------------------------------------------------------

/// `world()` plus map-layer features: land cover (one military-tagged), a lake with an island (a multipolygon of
/// untagged member ways), other highways, railways (one in a tunnel) and trees (one beside the barracks).
fn layer_world() -> World {
    let mut w = world();
    let rect = |lon: f64, lat: f64, d: f64| vec![(lon, lat), (lon + d, lat), (lon + d, lat + d * 0.7), (lon, lat + d * 0.7), (lon, lat)];
    w.way(101, &rect(30.205, 50.203, 0.003), &[("landuse", "forest"), ("name", "Test wood")]);
    w.way(102, &rect(30.225, 50.203, 0.002), &[("landuse", "forest"), ("military", "training_area")]);
    let outer = w.raw_way(111, &rect(30.212, 50.222, 0.006), &[]);
    let inner = w.raw_way(112, &rect(30.214, 50.2228, 0.001), &[]);
    w.pbf.relation(110, &[(1, 111, "outer"), (1, 112, "inner")], &[("type", "multipolygon"), ("natural", "water"), ("name", "Test lake")]);
    w.els.push(json!({"type": "relation", "id": 110, "tags": {"type": "multipolygon", "natural": "water", "name": "Test lake"},
        "members": [{"type": "way", "ref": 111, "role": "outer", "geometry": outer["geometry"]}, {"type": "way", "ref": 112, "role": "inner", "geometry": inner["geometry"]}]}));
    w.way(201, &[(30.201, 50.208), (30.209, 50.208)], &[("highway", "footway"), ("width", "3"), ("operator", "Y")]);
    w.way(202, &[(30.201, 50.209), (30.209, 50.2091)], &[("highway", "service"), ("lanes", "2")]);
    w.way(301, &[(30.235, 50.199), (30.235, 50.231)], &[("railway", "rail")]);
    w.way(302, &[(30.202, 50.227), (30.208, 50.227)], &[("railway", "tram")]);
    w.way(303, &[(30.202, 50.228), (30.208, 50.228)], &[("railway", "subway"), ("tunnel", "yes")]);
    w.node(401, 50.2125, 30.2125, &[("natural", "tree")]);
    w.node(402, 50.2201, 30.2301, &[("natural", "tree")]); // beside the barracks
    w
}

/// A gently sloping 1-degree GLO-30-like tile N50E030 (10" posts, PixelIsPoint) for builds through the extract.
fn flat_tile() -> Vec<u8> {
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;
    let (w, h) = (240u32, 360u32);
    let data: Vec<f32> = (0..w * h).map(|k| 150.0 + (k % w) as f32 * 0.05).collect();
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

#[test]
fn map_layer_classes_come_from_the_extract_with_the_overpass_selection_and_build_a_pack() {
    let w = layer_world();
    let d = tempfile::tempdir().unwrap();
    let ex = index(&w.pbf.build(), d.path());
    assert_eq!(ex.manifest.version, 2);
    let b = BBox { south: 50.20, west: 30.20, north: 50.23, east: 30.24 };
    // Each layer class selects exactly what its Overpass query selects (the same rules over the same features).
    for class in osm::LAYER_CLASSES {
        let got: Vec<(String, i64)> = ex.class_doc(class, b).unwrap()["elements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (e["type"].as_str().unwrap().to_string(), e["id"].as_i64().unwrap()))
            .collect();
        let mut want: Vec<(String, i64)> = w
            .els
            .iter()
            .filter(|e| {
                let tags: std::collections::BTreeMap<String, String> = e["tags"]
                    .as_object()
                    .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect())
                    .unwrap_or_default();
                osm::in_layer_class(class, e["type"].as_str().unwrap(), &tags)
            })
            .map(|e| (e["type"].as_str().unwrap().to_string(), e["id"].as_i64().unwrap()))
            .collect();
        want.sort_by_key(|(t, id)| (t != "node", t == "relation", *id));
        assert_eq!(got, want, "{class}");
        assert!(!got.is_empty(), "{class}");
    }
    let lc = ex.class_doc("landcover", b).unwrap();
    let lake = lc["elements"].as_array().unwrap().iter().find(|e| e["id"] == 110).unwrap();
    assert_eq!(lake["members"].as_array().unwrap().len(), 2, "untagged member ways come with their geometry");
    let streets = ex.class_doc("streets", b).unwrap();
    let fw = streets["elements"].as_array().unwrap().iter().find(|e| e["id"] == 201).unwrap();
    assert_eq!(fw["tags"], json!({"highway": "footway", "width": "3"}), "width kept, operator dropped");
    assert!(streets["elements"].as_array().unwrap().iter().any(|e| e["id"] == 11), "the track (a viewport road) is found in the road file");

    // A whole pack built from the extract alone (the DEM from a scripted fetcher): layers.json has the lake with its
    // island, the network and the tree; the military forest, the subway tunnel and the tree by the barracks are not there.
    let f = FakeFetcher::default();
    f.on("copernicus-dem-30m", vec![gor_area::net::testing::ok_bytes(flat_tile())]);
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let net = Net::new(&f, &clock, &cancel, &rep, net_cfg(), false).with_extract(Some(&ex), ExtractMode::Only);
    let out_dir = d.path().join("packs").join("from-extract");
    let opts = gor_area::build::BuildOptions {
        id: "from-extract".into(),
        title: "From the extract".into(),
        bbox: BBOX,
        origin: None,
        out: out_dir.clone(),
        cache_dir: d.path().join("cache"),
        offline: false,
        max_buildings: None,
        layers: true,
        ground_correction: true,
        replace: false,
        retrieved: Some("2026-11-28".into()),
        imagery: None,
    };
    let out = gor_area::build::build(&opts, &net).unwrap();
    assert_eq!(f.calls_to("interpreter"), 0, "no Overpass request");
    assert_eq!(out.summary["osm_source"], "extract");
    let world = gor_exercise::ExercisePack::open(&out_dir).unwrap().load_world().unwrap();
    let l = &world.layers;
    use gor_core::layers::{AreaClass, LineClass};
    let areas: Vec<(&str, AreaClass, usize)> = l.areas.iter().map(|a| (a.id.as_str(), a.class, a.holes.len())).collect();
    assert_eq!(areas, vec![("r110", AreaClass::Water, 1), ("w101", AreaClass::Forest, 0), ("w50", AreaClass::Water, 0)]);
    let class_of = |id: &str| l.lines.iter().find(|x| x.id == id).map(|x| x.class);
    assert_eq!(class_of("w10"), Some(LineClass::Primary));
    assert_eq!(class_of("w11"), Some(LineClass::Track));
    assert_eq!(class_of("w20"), Some(LineClass::PowerLine));
    assert_eq!(class_of("w51"), Some(LineClass::River));
    assert_eq!(class_of("w201"), Some(LineClass::Path));
    assert_eq!(l.lines.iter().find(|x| x.id == "w201").unwrap().width_mm, 3_000);
    assert_eq!(class_of("w202"), Some(LineClass::Service));
    assert_eq!(class_of("w301"), Some(LineClass::Railway));
    assert_eq!(class_of("w302"), Some(LineClass::Tram));
    assert_eq!(class_of("w303"), None, "a subway in a tunnel is not drawn");
    assert_eq!(l.trees.len(), 1);
    assert_eq!(out.summary["excluded"]["osm_ids_by_class"]["layer_areas"], json!([102]));
    assert_eq!(out.summary["excluded"]["osm_ids_by_class"]["trees"], json!([402]));
}

#[test]
fn a_version_one_index_still_serves_the_pack_classes_but_not_the_layers() {
    let w = layer_world();
    let d = tempfile::tempdir().unwrap();
    index(&w.pbf.build(), d.path());
    let mp = d.path().join("extract").join("manifest.json");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&mp).unwrap()).unwrap();
    v["version"] = json!(1);
    std::fs::write(&mp, v.to_string()).unwrap();
    let ex = ExtractIndex::open(d.path()).unwrap();
    assert_eq!(ex.manifest.version, 1);
    let b = BBox { south: 50.20, west: 30.20, north: 50.23, east: 30.24 };
    assert_eq!(ex.class_doc("towers", b).unwrap()["elements"].as_array().unwrap().len(), 1);
    let e = ex.class_doc("landcover", b).unwrap_err();
    assert!(e.message.contains("before map layers") && e.message.contains("'landcover'"), "{e}");
    assert!(e.remedy.contains("extract index") && e.remedy.contains("--no-layers"), "{e}");
}

// ---- download ------------------------------------------------------------------------------------------------------------

fn dl_opts(dir: &Path, chunk: u64) -> DownloadOptions {
    let mut o = DownloadOptions::new("https://example.invalid/europe/ukraine-latest.osm.pbf", dir);
    o.chunk = chunk;
    o
}

fn plenty(_: &Path) -> Result<u64, String> {
    Ok(u64::MAX / 2)
}

#[test]
fn download_verifies_md5_publishes_atomically_and_records_the_timestamp() {
    let data = world().pbf.build();
    let srv = FakeRangeServer::new(data.clone(), "ukraine-261127.osm.pbf");
    let d = tempfile::tempdir().unwrap();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let r = download::download(&dl_opts(d.path(), 700), &srv, &plenty, &clock, &cancel, &rep).unwrap();
    assert_eq!(std::fs::read(&r.pbf).unwrap(), data);
    assert_eq!(r.pbf.file_name().unwrap(), "ukraine-261127.osm.pbf");
    assert_eq!(r.osm_timestamp, iso_from_epoch(TS));
    assert_eq!(r.downloaded, data.len() as u64);
    assert!(srv.requests.lock().unwrap().len() > 1, "ranged in chunks");
    assert!(!d.path().join("ukraine-261127.osm.pbf.part").exists() && !d.path().join("ukraine-261127.osm.pbf.part.json").exists());
    let src: Value = serde_json::from_str(&std::fs::read_to_string(d.path().join("extract-source.json")).unwrap()).unwrap();
    assert_eq!(src["bytes"], data.len());
    assert_eq!(src["osm_timestamp"], iso_from_epoch(TS));
    // Progress events carry bytes done and total.
    let ev = rep.events.lock().unwrap();
    assert!(ev.iter().all(|e| e.step == "extract-download"));
    let last = ev.iter().rev().find(|e| e.detail == "done").unwrap();
    assert_eq!((last.done, last.total), (data.len() as u64, data.len() as u64));
    drop(ev);
    // A second run finds the verified file and fetches nothing.
    let before = srv.requests.lock().unwrap().len();
    let r2 = download::download(&dl_opts(d.path(), 700), &srv, &plenty, &clock, &cancel, &rep).unwrap();
    assert_eq!(r2.downloaded, 0);
    assert_eq!(srv.requests.lock().unwrap().len(), before);
    // Registering the same file needs no network and agrees.
    let reg = download::register(&r.pbf, &d.path().join("reg"), &rep).unwrap();
    assert_eq!((reg.md5.clone(), reg.osm_timestamp.clone()), (r.md5.clone(), r.osm_timestamp.clone()));
}

#[test]
fn an_interrupted_download_resumes_with_a_range_request() {
    let data = world().pbf.build();
    let srv = FakeRangeServer::new(data.clone(), "x.osm.pbf");
    srv.drops.lock().unwrap().push(500); // the first request breaks after 500 bytes
    let d = tempfile::tempdir().unwrap();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let r = download::download(&dl_opts(d.path(), 100_000), &srv, &plenty, &clock, &cancel, &rep).unwrap();
    assert_eq!(std::fs::read(&r.pbf).unwrap(), data);
    let reqs = srv.requests.lock().unwrap().clone();
    assert_eq!(reqs[0].0, 0);
    assert_eq!(reqs[1].0, 500, "continued where the connection broke: {reqs:?}");
    assert!(rep.notes.lock().unwrap().iter().any(|n| n.contains("interrupted at 500")));

    // A later run after a crash: a partial file with matching metadata is continued, not restarted.
    let d2 = tempfile::tempdir().unwrap();
    let srv2 = FakeRangeServer::new(data.clone(), "x.osm.pbf");
    std::fs::write(d2.path().join("x.osm.pbf.part"), &data[..300]).unwrap();
    std::fs::write(
        d2.path().join("x.osm.pbf.part.json"),
        json!({"url": srv2.final_url, "len": data.len(), "etag": "\"fake\""}).to_string(),
    )
    .unwrap();
    let r = download::download(&dl_opts(d2.path(), 100_000), &srv2, &plenty, &clock, &cancel, &rep).unwrap();
    assert_eq!(std::fs::read(&r.pbf).unwrap(), data);
    assert_eq!(r.resumed_from, 300);
    assert_eq!(r.downloaded, data.len() as u64 - 300);
    assert_eq!(srv2.requests.lock().unwrap()[0].0, 300);
    // A partial file of another version (different etag) is discarded.
    let d3 = tempfile::tempdir().unwrap();
    std::fs::write(d3.path().join("x.osm.pbf.part"), &data[..700]).unwrap();
    std::fs::write(d3.path().join("x.osm.pbf.part.json"), json!({"url": "other", "len": 1, "etag": "z"}).to_string()).unwrap();
    let srv3 = FakeRangeServer::new(data.clone(), "x.osm.pbf");
    let r = download::download(&dl_opts(d3.path(), 100_000), &srv3, &plenty, &clock, &cancel, &rep).unwrap();
    assert_eq!(r.resumed_from, 0);
    assert_eq!(std::fs::read(&r.pbf).unwrap(), data);
}

#[test]
fn a_giving_up_download_keeps_the_partial_file_for_next_time() {
    let data = world().pbf.build();
    let srv = FakeRangeServer::new(data, "x.osm.pbf");
    srv.drops.lock().unwrap().extend([300, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let d = tempfile::tempdir().unwrap();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let e = download::download(&dl_opts(d.path(), 100_000), &srv, &plenty, &clock, &cancel, &rep).unwrap_err();
    assert!(e.message.contains("stopped at 300") && e.remedy.contains("resumes"), "{e}");
    assert_eq!(std::fs::metadata(d.path().join("x.osm.pbf.part")).unwrap().len(), 300);
    assert!(!d.path().join("x.osm.pbf").exists());
}

#[test]
fn a_wrong_checksum_refuses_and_deletes_the_partial_file() {
    let data = world().pbf.build();
    let mut srv = FakeRangeServer::new(data, "x.osm.pbf");
    srv.md5_text = Some("00000000000000000000000000000000  x.osm.pbf\n".into());
    let d = tempfile::tempdir().unwrap();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let e = download::download(&dl_opts(d.path(), 100_000), &srv, &plenty, &clock, &cancel, &rep).unwrap_err();
    assert!(e.message.contains("MD5 mismatch") && e.message.contains("deleted"), "{e}");
    assert!(!d.path().join("x.osm.pbf").exists() && !d.path().join("x.osm.pbf.part").exists() && !d.path().join("x.osm.pbf.part.json").exists());
    // No checksum published: no download at all.
    srv.md5_text = None;
    let e = download::download(&dl_opts(d.path(), 100_000), &srv, &plenty, &clock, &cancel, &rep).unwrap_err();
    assert!(e.message.contains("cannot be verified"), "{e}");
    assert!(srv.requests.lock().unwrap().len() <= 1, "the second attempt made no range request");
}

#[test]
fn the_disk_space_guard_and_the_size_confirmation_stop_the_download_before_it_starts() {
    let data = world().pbf.build();
    let len = data.len() as u64;
    let srv = FakeRangeServer::new(data, "x.osm.pbf");
    let d = tempfile::tempdir().unwrap();
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let enough_for_two = move |_: &Path| Ok(len * 2 + 10);
    let e = download::download(&dl_opts(d.path(), 100_000), &srv, &enough_for_two, &clock, &cancel, &rep).unwrap_err();
    assert!(e.message.contains("needs 3x") && e.message.contains("free"), "{e}");
    assert!(srv.requests.lock().unwrap().is_empty());
    let enough_for_three = move |_: &Path| Ok(len * 3);
    download::download(&dl_opts(d.path(), 100_000), &srv, &enough_for_three, &clock, &cancel, &rep).unwrap();
    // Without --yes the size is shown and nothing is fetched.
    let d2 = tempfile::tempdir().unwrap();
    let mut o = dl_opts(d2.path(), 100_000);
    o.confirmed = false;
    let srv2 = FakeRangeServer::new(world().pbf.build(), "x.osm.pbf");
    let e = download::download(&o, &srv2, &plenty, &clock, &cancel, &rep).unwrap_err();
    assert_eq!(e.exit_code(), 2);
    assert!(e.message.contains("MB") && e.remedy.contains("--yes"), "{e}");
    assert!(srv2.requests.lock().unwrap().is_empty());
    // The system free-space probe answers for a real folder.
    assert!(download::system_free_bytes(d.path()).unwrap() > 1_000_000);
}

#[test]
fn registering_a_file_with_a_bad_sidecar_checksum_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.osm.pbf");
    std::fs::write(&f, world().pbf.build()).unwrap();
    std::fs::write(d.path().join("a.osm.pbf.md5"), "ffffffffffffffffffffffffffffffff  a.osm.pbf\n").unwrap();
    let e = download::register(&f, &d.path().join("dest"), &NullReporter).unwrap_err();
    assert!(e.message.contains("MD5") && e.message.contains("a.osm.pbf"), "{e}");
}

// ---- real data (by hand) -------------------------------------------------------------------------------------------------------

/// Needs a real index: `GOR_EXTRACT_CACHE=<dir given to extract index>` and the Fastiv Overpass cache in
/// `tools/area-prep/cache/ukraine-fastiv-power`. Compares towers and buildings of the two sources.
#[test]
#[ignore = "needs a real extract index (GOR_EXTRACT_CACHE) and the git-ignored Fastiv cache"]
fn the_real_extract_agrees_with_the_overpass_cache_for_fastiv() {
    let Some(dir) = std::env::var_os("GOR_EXTRACT_CACHE") else {
        eprintln!("skipped: set GOR_EXTRACT_CACHE to a --cache-dir that holds an extract index");
        return;
    };
    let ex = ExtractIndex::open(Path::new(&dir)).unwrap();
    let cache = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/area-prep/cache/ukraine-fastiv-power");
    if !cache.exists() {
        eprintln!("skipped: {} is absent", cache.display());
        return;
    }
    let bbox = BBox { south: 50.052, west: 29.877, north: 50.1035, east: 29.9565 };
    let count = |class: &str, from_ex: bool| -> usize {
        if from_ex {
            return ex.class_doc(class, bbox).unwrap()["elements"].as_array().unwrap().len();
        }
        let p = cache.join(format!("osm/{class}.json"));
        let Ok(t) = std::fs::read_to_string(&p) else { return 0 };
        serde_json::from_str::<Value>(&t).unwrap()["elements"].as_array().map_or(0, Vec::len)
    };
    for class in ["towers", "buildings"] {
        let (a, b) = (count(class, true), count(class, false));
        eprintln!("{class}: extract {a}, overpass cache {b}");
        let (lo, hi) = (a.min(b) as f64, a.max(b) as f64);
        assert!(b == 0 || (hi - lo) / hi <= 0.02, "{class}: {a} vs {b} differ by more than 2%");
    }
}
