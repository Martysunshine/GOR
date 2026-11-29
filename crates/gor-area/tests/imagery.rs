//! Satellite imagery with no network: a synthetic real-terrain pack, a synthetic UTM GeoTIFF laid out like a
//! Sentinel-2 TCI file (served to range requests) and a fake STAC search. Checked: pixel alignment (marker pixels land
//! at the right pack coordinates), the scene choice (least cloud wins, growing season first, a scene that does not hold
//! the field is skipped, too cloudy is refused with a remedy), the pack, manifest, attribution and summary updates, the
//! loader accepting the result, the cache (a second run makes no request), retries, and clear errors.

use gor_area::area::plan_area;
use gor_area::error::{AreaError, Cancel, FakeClock, Kind, VecReporter};
use gor_area::imagery::testing::{SyntheticCog, stac_doc, stac_item, utm_cog};
use gor_area::imagery::{AddOptions, AddOutcome, DateRange, ImageryParams, Utm, add_to_pack};
use gor_area::net::testing::{FakeFetcher, ok, status};
use gor_area::net::{Net, NetConfig};
use gor_area::pack::{PackParams, TileInfo, assemble, stable_json, write_atomic};
use gor_area::proj::Frame;
use gor_area::world::CELLS_PER_SIDE;
use gor_core::geom::PointMm;
use gor_exercise::ExercisePack;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const BBOX: (f64, f64, f64, f64) = (30.20, 50.20, 30.24, 50.23);
const ID: &str = "imagery-test";
const EPSG: u32 = 32636;
const WINNER: &str = "S2B_36UUA_20250801_0_L2A";
const HREF_ROOT: &str = "https://sentinel-cogs.s3.us-west-2.amazonaws.com/sentinel-s2-l2a-cogs/36/U/UA/2025/";
/// Marker positions in the pack frame (metres): red and blue.
const RED: (f64, f64) = (1234.0, 2345.0);
const BLUE: (f64, f64) = (3000.0, 500.0);

/// A 2 x 2 chunk real-terrain pack (flat terrain, empty world) and a summary next to it.
fn make_pack(root: &Path) -> (PathBuf, Frame) {
    let area = plan_area(BBOX, None).unwrap();
    let side = CELLS_PER_SIDE as usize + 1;
    let mut terrain = BTreeMap::new();
    let mut chunk_ids = Vec::new();
    for cx in area.cx0..area.cx0 + area.nx {
        for cy in area.cy0..area.cy0 + area.ny {
            let bytes: Vec<u8> = std::iter::repeat_n(1500i16.to_le_bytes(), side * side).flatten().collect();
            terrain.insert(format!("terrain/c{cx:+05}_{cy:+05}.i16le"), bytes);
            chunk_ids.push((cx, cy));
        }
    }
    chunk_ids.sort_unstable();
    let tiles = [TileInfo { name: "Copernicus_DSM_COG_10_N50_00_E030_00_DEM".into(), bytes: 1, sha256: "0".repeat(64) }];
    let a = assemble(&PackParams {
        id: ID,
        title: "Imagery test",
        retrieved: "2026-11-28",
        osm_base: "2026-11-01T12:00:00Z",
        extract_note: None,
        tiles: &tiles,
        frame: &area.frame,
        cov_e7: area.cov_e7,
        chunk_ids: &chunk_ids,
        terrain_files: &terrain,
        world_bytes: b"{}\n",
        layers_bytes: None,
        terrain_corrected: false,
    });
    let out = root.join("packs").join(ID);
    write_atomic(&a.files, &out, false, &Cancel::default(), &mut |_| {}).unwrap();
    let summary = json!({"pack_id": ID, "content_hash": a.content_hash, "pack_files": a.files.len(), "pack_bytes": 1, "selection_note": "kept as written", "imagery": null});
    std::fs::write(root.join("packs").join(format!("{ID}.summary.json")), stable_json(&summary, true)).unwrap();
    (out, area.frame)
}

/// The field rectangle (local metres) of [`make_pack`]: 2 x 2 chunks of 1.92 km.
const FIELD: (f64, f64, f64, f64) = (0.0, 0.0, 3840.0, 3840.0);

fn utm() -> Utm {
    Utm::from_epsg(EPSG).unwrap()
}

/// UTM of a local point.
fn to_utm(frame: &Frame, p: (f64, f64)) -> (f64, f64) {
    let (lon, lat) = frame.to_lonlat(p.0, p.1);
    utm().forward(lon, lat)
}

/// Local position of a UTM point.
fn to_local(frame: &Frame, e: f64, n: f64) -> (f64, f64) {
    let (lon, lat) = utm().inverse(e, n);
    frame.to_local(lon, lat)
}

/// The background colour; around the markers it is exactly this, elsewhere it has a little noise (so that the file
/// does not compress to nothing and reading only the field's strips is measurable).
const BG: [u8; 3] = [70, 110, 80];

fn noise(c: u32, r: u32, k: u32) -> i32 {
    let h = (c.wrapping_mul(2_654_435_761) ^ r.wrapping_mul(40_503) ^ k.wrapping_mul(97)).wrapping_mul(2_246_822_519);
    ((h >> 24) % 17) as i32 - 8
}

/// The synthetic scene: a noisy background (never black), one red and one blue marker pixel in a clean
/// neighbourhood, and a band of no data (black) in the western margin outside the field.
fn cog(frame: &Frame) -> SyntheticCog {
    let probe = utm_cog(frame, FIELD, EPSG, 400.0, &|_, _| [0, 0, 0]);
    let (rc, rr) = probe.pixel_of(to_utm(frame, RED).0, to_utm(frame, RED).1);
    let (bc, br) = probe.pixel_of(to_utm(frame, BLUE).0, to_utm(frame, BLUE).1);
    let near = |c: u32, r: u32, m: (u32, u32)| c.abs_diff(m.0) <= 6 && r.abs_diff(m.1) <= 6;
    utm_cog(frame, FIELD, EPSG, 400.0, &move |c, r| {
        if (c, r) == (rc, rr) {
            [250, 10, 10]
        } else if (c, r) == (bc, br) {
            [10, 10, 250]
        } else if c < 10 {
            [0, 0, 0]
        } else if near(c, r, (rc, rr)) || near(c, r, (bc, br)) {
            BG
        } else {
            [0, 1, 2].map(|k| (i32::from(BG[k]) + noise(c, r, k as u32)) as u8)
        }
    })
}

/// A lon/lat ring around the field with `margin` degrees.
fn ring_around(frame: &Frame, margin: f64) -> Vec<(f64, f64)> {
    let (w, s) = frame.to_lonlat(FIELD.0, FIELD.1);
    let (e, n) = frame.to_lonlat(FIELD.2, FIELD.3);
    vec![(w - margin, s - margin), (e + margin, s - margin), (e + margin, n + margin), (w - margin, n + margin)]
}

fn href(id: &str) -> String {
    format!("{HREF_ROOT}{id}/TCI.tif")
}

/// The search answer: the winner, a cloudier summer scene, a clearer one that does not hold the field, a clear
/// winter one and a very cloudy one.
fn stac(frame: &Frame) -> String {
    let around = ring_around(frame, 0.05);
    let elsewhere = vec![(31.0, 50.0), (31.5, 50.0), (31.5, 50.5), (31.0, 50.5)];
    stac_doc(vec![
        stac_item("S2A_36UUA_20250110_0_L2A", "2025-01-10T09:00:00.000000Z", 0.0, EPSG, &href("S2A_36UUA_20250110_0_L2A"), &around),
        stac_item("S2A_36UUA_20250803_0_L2A", "2025-08-03T09:00:00.000000Z", 0.1, EPSG, &href("S2A_36UUA_20250803_0_L2A"), &elsewhere),
        stac_item(WINNER, "2025-08-01T09:00:00.000000Z", 0.4, EPSG, &href(WINNER), &around),
        stac_item("S2A_36UUA_20250805_0_L2A", "2025-08-05T09:00:00.000000Z", 3.0, EPSG, &href("S2A_36UUA_20250805_0_L2A"), &around),
        stac_item("S2A_36UUA_20250620_0_L2A", "2025-06-20T09:00:00.000000Z", 45.0, EPSG, &href("S2A_36UUA_20250620_0_L2A"), &around),
    ])
}

fn fetcher(frame: &Frame, cog: &SyntheticCog) -> FakeFetcher {
    let f = FakeFetcher::default();
    f.on("earth-search", vec![ok(&stac(frame))]);
    f.serve(&format!("{WINNER}/TCI.tif"), cog.bytes.clone());
    f
}

fn options(pack: &Path, cache: &Path) -> AddOptions {
    AddOptions {
        pack: pack.to_path_buf(),
        cache_dir: cache.to_path_buf(),
        params: ImageryParams { max_cloud: 10.0, date_range: Some(DateRange::parse("2025-01-01/2025-12-31").unwrap()) },
        summary: None,
        retrieved: Some("2026-11-29".into()),
    }
}

fn add(opts: &AddOptions, f: &FakeFetcher, offline: bool) -> Result<AddOutcome, AreaError> {
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    let cfg = NetConfig { politeness: Duration::ZERO, ..NetConfig::default() };
    let net = Net::new(f, &clock, &cancel, &rep, cfg, offline);
    add_to_pack(opts, &net)
}

fn read_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

/// How much a pixel leans to `channel` over the other two.
fn score(p: [u8; 3], channel: usize) -> f64 {
    let others = (f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2]) - f64::from(p[channel])) / 2.0;
    f64::from(p[channel]) - others
}

/// The marker of a colour channel in the output: the centroid (pack millimetres) of its excess over the background
/// within 2 pixels of the strongest pixel (bilinear sampling spreads one source pixel over up to 2 x 2 output
/// pixels, and the centroid of those samples is the source pixel's centre), and the strongest pixel.
fn marker(im: &gor_core::imagery::Imagery, channel: usize) -> ((f64, f64), (u32, u32)) {
    let (mut best, mut best_px) = (f64::MIN, (0, 0));
    for row in 0..im.height_px {
        for col in 0..im.width_px {
            let s = score(im.rgb_at(col, row).unwrap(), channel);
            if s > best {
                best = s;
                best_px = (col, row);
            }
        }
    }
    let bg = score(BG, channel);
    let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
    for row in best_px.1.saturating_sub(2)..=(best_px.1 + 2).min(im.height_px - 1) {
        for col in best_px.0.saturating_sub(2)..=(best_px.0 + 2).min(im.width_px - 1) {
            let w = (score(im.rgb_at(col, row).unwrap(), channel) - bg).max(0.0);
            let c = im.pixel_center_mm(col, row).unwrap();
            sx += w * c.x_mm as f64;
            sy += w * c.y_mm as f64;
            sw += w;
        }
    }
    ((sx / sw, sy / sw), best_px)
}

#[test]
fn imagery_is_added_aligned_verified_and_a_second_run_is_served_from_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let cache = dir.path().join("cache");
    let cog = cog(&frame);
    let f = fetcher(&frame, &cog);
    let out = add(&options(&pack_dir, &cache), &f, false).expect("imagery added");

    // The scene choice: the clearer scene off the field, the clear winter scene, the cloudier and the too cloudy
    // summer scenes all lose to the 0.4 % August scene.
    assert_eq!(out.meta.scene_id, WINNER);
    assert_eq!(out.meta.acquired, "2025-08-01");
    assert_eq!(out.meta.cloud_cover_pct, 0);
    assert_eq!(out.meta.gsd_mm, 10_000);
    assert_eq!((out.width_px, out.height_px), (384, 384), "the 3.84 km field at 10 m");
    let b = &out.summary_block;
    assert_eq!((b["candidates"].as_u64(), b["covering_field"].as_u64(), b["qualifying"].as_u64()), (Some(5), Some(4), Some(3)));
    assert_eq!(b["epsg"], EPSG);
    assert_eq!(b["growing_season"], true);
    assert_eq!(b["nodata_px"], 0, "the no-data band lies outside the field");
    // Only the strips under the field were read, not the whole file.
    let downloaded = b["downloaded_bytes"].as_u64().unwrap();
    assert!(downloaded > 0 && downloaded < cog.bytes.len() as u64, "{downloaded} of {}", cog.bytes.len());
    // The search: one POST of the documented query.
    let log = f.log.lock().unwrap().clone();
    let search: Vec<&(String, String)> = log.iter().filter(|(u, _)| u.contains("earth-search")).collect();
    assert_eq!(search.len(), 1);
    let q: Value = serde_json::from_str(&search[0].1).unwrap();
    assert_eq!(q["collections"], json!(["sentinel-2-l2a"]));
    assert_eq!(q["datetime"], "2025-01-01T00:00:00Z/2025-12-31T23:59:59Z");
    assert_eq!(q["sortby"][0]["field"], "properties.eo:cloud_cover");
    assert!(log.iter().filter(|(u, _)| u.contains("TCI.tif")).all(|(u, _)| u.contains(WINNER)), "only the chosen scene is read");

    // The loader the app uses accepts the pack and attaches the image.
    let pack = ExercisePack::open(&pack_dir).unwrap();
    pack.verify().unwrap();
    assert!(pack.has_imagery());
    let world = pack.load_world().unwrap();
    let im = world.imagery.as_deref().expect("world.imagery");
    assert_eq!(im.bounds, world.terrain.bounds().unwrap(), "the image covers the terrain rectangle exactly");
    assert_eq!(im.meta, out.meta);
    assert_eq!(pack.manifest().content_hash, out.content_hash);
    for path in ["imagery.png", "imagery.json"] {
        let bytes = std::fs::read(pack_dir.join(path)).unwrap();
        let e = pack.manifest().assets.iter().find(|a| a.path == path).unwrap_or_else(|| panic!("{path} is an asset"));
        assert_eq!((e.bytes, e.sha256.as_str()), (bytes.len() as u64, gor_core::canon::sha256_hex(&bytes).as_str()));
    }
    let json_text = std::fs::read_to_string(pack_dir.join("imagery.json")).unwrap();
    assert_eq!(serde_json::from_str::<gor_core::imagery::ImageryInfo>(&json_text).unwrap(), im.info());
    assert_eq!(gor_core::canon::to_canonical_bytes(&im.info()).unwrap(), json_text.as_bytes(), "imagery.json is canonical JSON");

    // Pixel alignment: each marker lands where it is in the pack frame, within a pixel.
    for (channel, at) in [(0usize, RED), (2, BLUE)] {
        let (e, n) = to_utm(&frame, at);
        let (c, r) = cog.pixel_of(e, n);
        let (ce, cn) = cog.centre_of(c, r);
        let truth = to_local(&frame, ce, cn); // the marker pixel's centre, in the pack frame
        let ((mx, my), (bc, br)) = marker(im, channel);
        let (dx, dy) = (mx / 1000.0 - truth.0, my / 1000.0 - truth.1);
        eprintln!("marker {channel}: source pixel ({c}, {r}) centre at local ({:.2}, {:.2}) m; output centroid off by ({dx:.3}, {dy:.3}) m", truth.0, truth.1);
        assert!(dx.hypot(dy) < 2.0, "channel {channel}: centroid off by ({dx:.2}, {dy:.2}) m");
        let best = im.pixel_center_mm(bc, br).unwrap();
        let (bx, by) = (best.x_mm as f64 / 1000.0 - truth.0, best.y_mm as f64 / 1000.0 - truth.1);
        assert!(bx.abs() <= 10.0 && by.abs() <= 10.0, "channel {channel}: brightest pixel ({bc}, {br}) is ({bx:.1}, {by:.1}) m away");
        assert_eq!(im.pixel_at(PointMm::new((truth.0 * 1000.0).round() as i64, (truth.1 * 1000.0).round() as i64)).map(|(c2, r2)| (c2.abs_diff(bc) <= 1, r2.abs_diff(br) <= 1)), Some((true, true)));
    }
    // North row first: the red marker (north) is in a lower row than the blue one (south).
    assert!(marker(im, 0).1.1 < marker(im, 2).1.1);

    // Manifest, attribution and summary.
    let attribution = std::fs::read_to_string(pack_dir.join("ATTRIBUTION.md")).unwrap();
    assert!(attribution.contains("Contains modified Copernicus Sentinel data 2025."), "{attribution}");
    assert!(attribution.contains(WINNER) && attribution.contains("acquired 2025-08-01") && attribution.contains("cloud cover 0.40 %"), "{attribution}");
    assert!(attribution.contains("EPSG:32636") && attribution.contains("384 x 384 pixels"));
    assert!(attribution.contains("## 1. Elevation") && attribution.contains("## 3. Coordinate frame"), "the earlier sections are kept");
    let g = pack.manifest().geo_source.as_ref().unwrap();
    assert!(g.attribution.ends_with("\nContains modified Copernicus Sentinel data 2025") && g.attribution.contains("WorldDEM-30"), "{}", g.attribution);
    assert!(pack.manifest().description.contains("Sentinel-2 true-colour satellite image (10 m, acquired 2025-08-01)"));
    let summary_path = dir.path().join("packs").join(format!("{ID}.summary.json"));
    assert_eq!(out.summary_path.as_deref(), Some(summary_path.as_path()), "the summary next to the pack is found");
    let s: Value = serde_json::from_slice(&std::fs::read(&summary_path).unwrap()).unwrap();
    assert_eq!(s["content_hash"], json!(out.content_hash));
    assert_eq!(s["imagery"]["scene_id"], WINNER);
    assert_eq!(s["imagery"]["attribution"], "Contains modified Copernicus Sentinel data 2025");
    assert_eq!(s["selection_note"], "kept as written", "other keys are kept");
    assert_eq!(s["pack_files"], json!(read_tree(&pack_dir).len()));
    assert_eq!(s["pack_bytes"], json!(read_tree(&pack_dir).values().map(Vec::len).sum::<usize>()));

    // Again, from the cache: no request at all, and the very same pack.
    let before = read_tree(&pack_dir);
    let f2 = FakeFetcher::default();
    let again = add(&options(&pack_dir, &cache), &f2, false).expect("from the cache");
    assert_eq!(f2.log.lock().unwrap().len(), 0, "the search and the ranges come from the cache");
    assert_eq!(again.content_hash, out.content_hash);
    assert_eq!(read_tree(&pack_dir), before, "re-adding replaces the section and the notice, it does not repeat them");
    assert_eq!(again.stats.requests, 0);
    assert!(again.stats.cache_hits >= 2, "{:?}", again.stats);
    // And --offline from the same cache.
    let off = add(&options(&pack_dir, &cache), &FakeFetcher::default(), true).expect("offline");
    assert_eq!(off.content_hash, out.content_hash);
    // The image is display context: the state hash is the same as for the pack without it, apart from the base hash.
    let mut rebased = world.clone();
    rebased.imagery = None;
    assert_eq!(rebased.state_hash(), world.state_hash());
}

#[test]
fn too_cloudy_none_found_or_none_covering_is_refused_with_a_remedy_and_the_pack_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let before = read_tree(&pack_dir);
    let around = ring_around(&frame, 0.05);
    let cases: Vec<(String, &str, &str)> = vec![
        (
            stac_doc(vec![
                stac_item("S2A_X_20250701_0_L2A", "2025-07-01T09:00:00Z", 23.6, EPSG, &href("S2A_X_20250701_0_L2A"), &around),
                stac_item("S2A_X_20250702_0_L2A", "2025-07-02T09:00:00Z", 80.0, EPSG, &href("S2A_X_20250702_0_L2A"), &around),
            ]),
            "cloudier than --max-cloud 10% (the least cloudy is S2A_X_20250701_0_L2A of 2025-07-01 with 23.6% cloud)",
            "--max-cloud 24",
        ),
        (stac_doc(vec![]), "no Sentinel-2 L2A scene was found over the field between 2025-01-01 and 2025-12-31", "--date-range"),
        (
            stac_doc(vec![stac_item("S2A_X_20250703_0_L2A", "2025-07-03T09:00:00Z", 0.0, EPSG, &href("S2A_X_20250703_0_L2A"), &[(31.0, 50.0), (31.5, 50.0), (31.5, 50.5)])]),
            "none holds the whole field",
            "--date-range",
        ),
    ];
    for (doc, message, remedy) in cases {
        let f = FakeFetcher::default();
        f.on("earth-search", vec![ok(&doc)]);
        let e = add(&options(&pack_dir, &dir.path().join(format!("cache-{}", message.len()))), &f, false).unwrap_err();
        assert_eq!((e.kind, e.step), (Kind::Failure, "imagery-search"), "{e}");
        assert!(e.message.contains(message), "{e}");
        assert!(e.remedy.contains(remedy), "{e}");
        assert_eq!(f.range_calls(), 0, "no image is read");
        assert_eq!(read_tree(&pack_dir), before, "the pack is untouched");
    }
    // Offline with an empty cache names the missing search.
    let e = add(&options(&pack_dir, &dir.path().join("empty")), &FakeFetcher::default(), true).unwrap_err();
    assert!(e.message.contains("--offline") && e.message.contains("scene search"), "{e}");
    // A folder that is not a pack.
    let e = add(&options(&dir.path().join("nope"), &dir.path().join("c")), &FakeFetcher::default(), false).unwrap_err();
    assert!(e.message.contains("does not verify") && e.message.contains("manifest.json"), "{e}");
    assert_eq!(read_tree(&pack_dir), before);
}

#[test]
fn failed_requests_are_retried_and_a_rejected_query_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let cog = cog(&frame);
    let f = FakeFetcher::default();
    f.on("earth-search", vec![status(503), ok(&stac(&frame))]);
    // The first two range requests fail, then the file is served.
    f.on(&format!("{WINNER}/TCI.tif"), vec![status(500), status(429), status(206)]);
    f.serve(&format!("{WINNER}/TCI.tif"), cog.bytes.clone());
    let out = add(&options(&pack_dir, &dir.path().join("cache")), &f, false).expect("after retries");
    assert_eq!(out.meta.scene_id, WINNER);
    assert!(out.stats.retries >= 3, "{:?}", out.stats);
    assert!(out.stats.retry_log.iter().any(|l| l.contains("imagery search")) && out.stats.retry_log.iter().any(|l| l.contains("HTTP 429")), "{:?}", out.stats.retry_log);

    let f = FakeFetcher::default();
    f.on("earth-search", vec![Ok(gor_area::net::HttpReply { status: 400, body: b"{\"description\":\"bad bbox\"}".to_vec(), retry_after: None })]);
    let e = add(&options(&pack_dir, &dir.path().join("cache2")), &f, false).unwrap_err();
    assert!(e.message.contains("rejected the query (HTTP 400)") && e.message.contains("bad bbox"), "{e}");
    assert_eq!(f.log.lock().unwrap().len(), 1, "not retried");
}

#[test]
fn the_cli_adds_imagery_and_reports_usage_errors() {
    let run = |args: &[&str], f: &FakeFetcher| gor_area::cli::run(std::iter::once("gor-area").chain(args.iter().copied()).map(String::from).collect(), f, &FakeClock::default());
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let cog = cog(&frame);
    let (p, c) = (pack_dir.to_str().unwrap().to_string(), dir.path().join("cache").to_str().unwrap().to_string());
    assert_eq!(run(&["imagery", "--pack", &p, "--date-range", "2025-13-01/2025-12-31"], &FakeFetcher::default()), 2);
    assert_eq!(run(&["imagery", "--pack", &p, "--max-cloud", "150"], &FakeFetcher::default()), 2);
    assert_eq!(run(&["build", "--id", "x", "--title", "t", "--centre", "50.2,30.2", "--max-cloud", "5"], &FakeFetcher::default()), 2, "--max-cloud needs --imagery");
    assert_eq!(run(&["imagery", "--pack", &p, "--cache-dir", &c, "--offline", "--date-range", "2025-01-01/2025-12-31"], &FakeFetcher::default()), 1);
    let f = fetcher(&frame, &cog);
    let code = run(&["imagery", "--pack", &p, "--cache-dir", &c, "--date-range", "2025-01-01/2025-12-31", "--retrieved", "2026-11-29", "--progress", "json"], &f);
    assert_eq!(code, 0);
    let w = ExercisePack::open(&pack_dir).unwrap().load_world().unwrap();
    assert_eq!(w.imagery.unwrap().meta.scene_id, WINNER);
}
