//! Map viewport data and hillshade, with a scripted fetcher (no network).

use gor_area::error::{Cancel, FakeClock, VecReporter};
use gor_area::net::testing::{FakeFetcher, ok, ok_bytes};
use gor_area::net::{Cache, Net, NetConfig};
use gor_area::viewport::{ViewportRequest, hillshade_png, tiles_for, viewport_data};
use serde_json::{Value, json};
use std::time::Duration;
use tiff::encoder::{TiffEncoder, colortype};
use tiff::tags::Tag;

const BBOX: (f64, f64, f64, f64) = (30.20, 50.20, 30.24, 50.23);

fn pts(v: &[(f64, f64)]) -> Vec<Value> {
    v.iter().map(|(lon, lat)| json!({"lat": lat, "lon": lon})).collect()
}

fn rect(id: i64, lon: f64, lat: f64, d: f64, tags: Value) -> Value {
    let g = pts(&[(lon, lat), (lon + d, lat), (lon + d, lat + d * 0.6), (lon, lat + d * 0.6), (lon, lat)]);
    json!({"type": "way", "id": id, "nodes": [1, 2, 3, 4, 1], "geometry": g, "tags": tags})
}

fn tile_doc() -> String {
    let mut els = vec![
        json!({"type": "way", "id": 10, "geometry": pts(&(0..40).map(|k| (30.20 + 0.001 * f64::from(k), 50.215 + 0.00001 * f64::from(k % 2))).collect::<Vec<_>>()),
               "tags": {"highway": "primary", "name": "Main road", "operator": "X"}}),
        json!({"type": "way", "id": 11, "geometry": pts(&[(30.21, 50.20), (30.21, 50.23)]), "tags": {"highway": "track"}}),
        json!({"type": "way", "id": 20, "geometry": pts(&[(30.20, 50.205), (30.23, 50.225)]), "tags": {"power": "line"}}),
        json!({"type": "node", "id": 30, "lat": 50.205, "lon": 30.20, "tags": {"power": "tower"}}),
        json!({"type": "node", "id": 31, "lat": 50.206, "lon": 30.201, "tags": {"power": "pole"}}),
        json!({"type": "node", "id": 32, "lat": 50.207, "lon": 30.202, "tags": {"power": "substation", "name": "TP-1"}}),
        json!({"type": "node", "id": 40, "lat": 50.21, "lon": 30.215, "tags": {"place": "village", "name": "Testville"}}),
        json!({"type": "way", "id": 50, "geometry": pts(&[(30.22, 50.21), (30.225, 50.21), (30.225, 50.213), (30.22, 50.213), (30.22, 50.21)]), "tags": {"natural": "water"}}),
        json!({"type": "way", "id": 51, "geometry": pts(&[(30.20, 50.222), (30.24, 50.224)]), "tags": {"waterway": "river"}}),
        // A military node and a building 60 m from it: both excluded by the buffer rule.
        json!({"type": "node", "id": 60, "lat": 50.2200, "lon": 30.2300, "tags": {"military": "barracks"}}),
        rect(61, 30.2305, 50.2200, 0.0004, json!({"building": "yes"})),
        rect(62, 30.2100, 50.2150, 0.0004, json!({"building": "house"})),
        rect(63, 30.2120, 50.2150, 0.0004, json!({"building": "warehouse"})),
        rect(64, 30.2140, 50.2150, 0.0004, json!({"building": "yes"})),
    ];
    els.sort_by_key(|e| e["id"].as_i64());
    json!({"osm3s": {"timestamp_osm_base": "2026-11-01T12:00:00Z"}, "elements": els}).to_string()
}

fn net_parts() -> (FakeFetcher, FakeClock, Cancel, VecReporter) {
    let f = FakeFetcher::default();
    f.on_body("interpreter", "highway", vec![ok(&tile_doc())]);
    (f, FakeClock::default(), Cancel::default(), VecReporter::default())
}

fn req(zoom: f64, max_b: usize) -> ViewportRequest {
    ViewportRequest { bbox: BBOX, zoom_km: zoom, max_buildings: max_b }
}

#[test]
fn viewport_json_schema_exclusion_cache_and_determinism() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let (f, clock, cancel, rep) = net_parts();
    let cfg = NetConfig { politeness: Duration::ZERO, ..NetConfig::default() };
    let net = Net::new(&f, &clock, &cancel, &rep, cfg.clone(), false);
    let v = viewport_data(&net, &cache, &req(3.0, 5000)).unwrap();
    let n_tiles = tiles_for(BBOX).len();
    assert_eq!(f.log.lock().unwrap().len(), n_tiles, "one Overpass request per tile");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["tiles"].as_array().unwrap().len(), n_tiles);
    assert_eq!(v["bbox_e7"], json!([302_000_000, 502_000_000, 302_400_000, 502_300_000]));
    // Roads: the track is kept at 3 km zoom; the primary road has a name and no operator.
    let roads = v["roads"].as_array().unwrap();
    assert_eq!(roads.len(), 2);
    assert_eq!(roads[0]["id"], 10);
    assert_eq!(roads[0]["class"], "primary");
    assert!(roads[0]["line"].as_array().unwrap()[0].as_array().unwrap()[0].is_i64(), "integer 1e-7 degree coordinates");
    assert!(!v.to_string().contains("operator"));
    assert_eq!(v["power_lines"].as_array().unwrap().len(), 1);
    assert_eq!(v["towers"][0], json!([302_000_000, 502_050_000, 30]));
    assert_eq!(v["poles"].as_array().unwrap().len(), 1);
    assert_eq!(v["substations"][0]["name"], "TP-1");
    assert_eq!(v["places"][0]["name"], "Testville");
    let water = v["water"].as_array().unwrap();
    assert_eq!(water.len(), 2);
    assert!(water.iter().any(|w| w["kind"] == "lake" && w["ring"].is_array()) && water.iter().any(|w| w["kind"] == "river"));
    // Military exclusion with buffer: building 61 is within 150 m of the barracks node.
    let ids: Vec<i64> = v["buildings"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().parse().unwrap()).collect();
    assert_eq!(ids.len(), 3, "{ids:?}");
    assert!(!ids.contains(&61));
    assert_eq!(v["excluded"]["military_features"], 1);
    assert!(v["excluded"]["counts_by_class"]["buildings"].as_u64().unwrap() >= 1);
    assert!(v["buildings"].as_array().unwrap().iter().any(|b| b["kind"] == "depot"));
    // The 40-point road is simplified at this zoom.
    assert!(roads[0]["line"].as_array().unwrap().len() <= 40);

    // Same request again: nothing fetched, identical bytes. Offline works from the cache.
    let before = f.log.lock().unwrap().len();
    let v2 = viewport_data(&net, &cache, &req(3.0, 5000)).unwrap();
    assert_eq!(f.log.lock().unwrap().len(), before);
    assert_eq!(v["roads"], v2["roads"]);
    assert!(v2["tiles"].as_array().unwrap().iter().all(|t| t["cached"] == true));
    let f2 = FakeFetcher::default();
    let net2 = Net::new(&f2, &clock, &cancel, &rep, cfg.clone(), true);
    let v3 = viewport_data(&net2, &cache, &req(3.0, 5000)).unwrap();
    assert_eq!(f2.log.lock().unwrap().len(), 0);
    let strip = |mut v: Value| {
        v.as_object_mut().unwrap().remove("tiles");
        v.to_string()
    };
    assert_eq!(strip(v.clone()), strip(v3), "deterministic JSON");

    // Panning east by one tile reuses the cached tiles and fetches only the new column.
    let mut pan = req(3.0, 5000);
    pan.bbox = (30.24, 50.20, 30.28, 50.23);
    let _ = viewport_data(&net, &cache, &pan).unwrap();
    let new = f.log.lock().unwrap().len() - before;
    assert!(new < tiles_for(pan.bbox).len(), "some of the pan's tiles were already cached ({new} new)");
    // Offline over an uncached area names the tile.
    let mut far = req(3.0, 5000);
    far.bbox = (33.0, 49.0, 33.04, 49.03);
    let e = viewport_data(&net2, &cache, &far).unwrap_err();
    assert!(e.message.contains("--offline") && e.message.contains("map tile"), "{e}");
    // Progress events use the `viewport` step.
    assert!(rep.events.lock().unwrap().iter().all(|e| e.step == "viewport"));
}

#[test]
fn wide_zoom_turns_buildings_into_density_cells_and_drops_minor_roads() {
    let dir = tempfile::tempdir().unwrap();
    let (f, clock, cancel, rep) = net_parts();
    let net = Net::new(&f, &clock, &cancel, &rep, NetConfig { politeness: Duration::ZERO, ..NetConfig::default() }, false);
    let wide = viewport_data(&net, &Cache::new(dir.path()), &req(10.0, 5000)).unwrap();
    assert_eq!(wide["buildings"].as_array().unwrap().len(), 0);
    let cells = wide["building_density"]["cells"].as_array().unwrap();
    let total: u64 = cells.iter().map(|c| c[2].as_u64().unwrap()).sum();
    assert_eq!(total, 3);
    assert_eq!(wide["roads"].as_array().unwrap().len(), 1, "the track is dropped at 10 km");
    // A cap of 1 keeps the nearest building as a polygon and counts the rest.
    let capped = viewport_data(&net, &Cache::new(dir.path()), &req(3.0, 1)).unwrap();
    assert_eq!(capped["buildings"].as_array().unwrap().len(), 1);
    let rest: u64 = capped["building_density"]["cells"].as_array().unwrap().iter().map(|c| c[2].as_u64().unwrap()).sum();
    assert_eq!(rest, 2);
}

#[test]
fn bad_viewports_are_usage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let (f, clock, cancel, rep) = net_parts();
    let net = Net::new(&f, &clock, &cancel, &rep, NetConfig::default(), false);
    let c = Cache::new(dir.path());
    let mut r = req(3.0, 10);
    r.bbox = (30.0, 50.0, 30.5, 50.3);
    assert!(viewport_data(&net, &c, &r).unwrap_err().message.contains("limit is 16 km"));
    r.bbox = (10.0, 50.0, 10.02, 50.02);
    assert!(viewport_data(&net, &c, &r).unwrap_err().message.contains("not inside Ukraine"));
    r.bbox = BBOX;
    r.zoom_km = 0.0;
    assert!(viewport_data(&net, &c, &r).is_err());
    assert_eq!(f.log.lock().unwrap().len(), 0);
}

fn synthetic_tile() -> Vec<u8> {
    let (w, h) = (240u32, 360u32);
    let mut data = Vec::new();
    for r in 0..h {
        for c in 0..w {
            let lon = 30.0 + f64::from(c) / f64::from(w);
            let lat = 51.0 - f64::from(r) / f64::from(h);
            let d2 = (lon - 30.22).powi(2) + (lat - 50.215).powi(2);
            data.push((150.0 + 60.0 * (-d2 / 0.0004).exp()) as f32);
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

#[test]
fn hillshade_is_a_deterministic_png_of_the_requested_size_and_uses_the_dem_cache() {
    let dir = tempfile::tempdir().unwrap();
    let f = FakeFetcher::default();
    f.on("copernicus-dem-30m", vec![ok_bytes(synthetic_tile())]);
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let net = Net::new(&f, &clock, &cancel, &rep, NetConfig::default(), false);
    let cache = Cache::new(dir.path());
    let (a, (w, h)) = hillshade_png(&net, &cache, BBOX, 200).unwrap();
    assert_eq!(h, 200, "the longer side (north-south here) has size_px pixels");
    assert!((168..=174).contains(&w), "aspect follows the box: {w}");
    let (b, _) = hillshade_png(&net, &cache, BBOX, 200).unwrap();
    assert_eq!(a, b, "deterministic");
    assert_eq!(f.log.lock().unwrap().len(), 1, "tile downloaded once, then cached");
    let mut dec = png::Decoder::new(std::io::Cursor::new(&a)).read_info().unwrap();
    let mut buf = vec![0; dec.output_buffer_size()];
    let info = dec.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height, info.color_type), (w, h, png::ColorType::Grayscale));
    let (min, max) = (buf.iter().min().unwrap(), buf.iter().max().unwrap());
    assert!(max > min, "the hill is shaded: {min}..{max}");
    // NW-lit: the hill's north-west flank is brighter than its south-east flank.
    let at = |lon: f64, lat: f64| {
        let x = ((lon - BBOX.0) / (BBOX.2 - BBOX.0) * f64::from(w)) as usize;
        let y = ((BBOX.3 - lat) / (BBOX.3 - BBOX.1) * f64::from(h)) as usize;
        i32::from(buf[y * w as usize + x])
    };
    assert!(at(30.2125, 50.2215) > at(30.2275, 50.2085), "lit from the north-west");
    // Offline works from the cache; bad sizes are usage errors.
    let empty = FakeFetcher::default();
    let net2 = Net::new(&empty, &clock, &cancel, &rep, NetConfig::default(), true);
    assert_eq!(hillshade_png(&net2, &cache, BBOX, 200).unwrap().0, a);
    assert!(hillshade_png(&net2, &cache, BBOX, 10).is_err());
}

/// Network test, run by hand: `cargo test -p gor-area --test viewport -- --ignored --nocapture`.
#[test]
#[ignore = "uses the network"]
fn live_viewport_for_a_ukrainian_area() {
    use gor_area::error::SystemClock;
    use gor_area::net::UreqFetcher;
    let dir = tempfile::tempdir().unwrap();
    let (clock, cancel, rep, fetcher) = (SystemClock::new(), Cancel::default(), VecReporter::default(), UreqFetcher::new());
    let net = Net::new(&fetcher, &clock, &cancel, &rep, NetConfig::default(), false);
    let r = ViewportRequest { bbox: (28.4600, 49.2300, 28.4900, 49.2480), zoom_km: 2.5, max_buildings: 5000 };
    let v = viewport_data(&net, &Cache::new(dir.path()), &r).unwrap();
    eprintln!("{}", v["counts"]);
}
