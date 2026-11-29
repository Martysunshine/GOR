//! Satellite imagery with no network: a synthetic real-terrain pack, synthetic Sentinel-2 L2A scenes (16-bit red,
//! green and blue reflectance bands at 10 m and a 20 m scene classification, laid out like the real COGs and served
//! to range requests) and a fake STAC search; and synthetic user GeoTIFFs in UTM, WGS84 and Web Mercator.
//!
//! Checked: the composite (a cloud flagged by the scene classification and a haze it missed are both gone from
//! the median; markers present in every scene land at the right pack coordinates), the scene choice, the stretch
//! (deterministic, pinned hash), the 5 m resampling, the pack, manifest, attribution and summary updates, the loader
//! accepting the result, the cache (a second run makes no request), retries, clear errors, and user-supplied files
//! (marker pixels within one output pixel, cropping to the overlap, alpha as no data, the CRS and overlap errors).

use gor_area::area::plan_area;
use gor_area::error::{AreaError, Cancel, FakeClock, Kind, VecReporter};
use gor_area::imagery::testing::{Paint, SyntheticCog, geotiff, s2_scene, stac_doc, stac_item, stac_item_full};
use gor_area::imagery::{AddOptions, AddOutcome, DateRange, ImageryParams, Utm, add_to_pack};
use gor_area::net::testing::{FakeFetcher, ok, status};
use gor_area::net::{Net, NetConfig};
use gor_area::pack::{PackParams, TileInfo, assemble, stable_json, write_atomic};
use gor_area::proj::Frame;
use gor_area::raster::{self, Block, Crs, Kernel, PixelMap, Resampled, SceneLayer};
use gor_area::userimagery::{FileOptions, add_file_to_pack};
use gor_area::world::CELLS_PER_SIDE;
use gor_core::geom::{PointMm, RectMm};
use gor_exercise::ExercisePack;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const BBOX: (f64, f64, f64, f64) = (30.20, 50.20, 30.24, 50.23);
const ID: &str = "imagery-test";
const EPSG: u32 = 32636;
/// The three scenes of the composite (tile 36UUA, relative orbit 64), oldest first.
const S1: &str = "S2B_36UUA_20250801_0_L2A";
const S2: &str = "S2A_36UUA_20250806_0_L2A";
const S3: &str = "S2B_36UUA_20250811_0_L2A";
const HREF_ROOT: &str = "https://sentinel-cogs.s3.us-west-2.amazonaws.com/sentinel-s2-l2a-cogs/36/U/UA/2025/8/";
/// Marker positions in the pack frame (metres): red and blue.
const RED: (f64, f64) = (1234.0, 2345.0);
const BLUE: (f64, f64) = (3000.0, 500.0);
/// A cloud in S2 (flagged by its SCL) and a haze in S3 (missed by its SCL), pack frame centre and radius (m).
const CLOUD: (f64, f64, f64) = (2500.0, 2600.0, 300.0);
const HAZE: (f64, f64, f64) = (800.0, 1800.0, 250.0);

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

fn noise(c: u32, r: u32, k: u32) -> f64 {
    let h = (c.wrapping_mul(2_654_435_761) ^ r.wrapping_mul(40_503) ^ k.wrapping_mul(97)).wrapping_mul(2_246_822_519);
    f64::from((h >> 24) % 17) - 8.0
}

/// Ground reflectance (red, green, blue): vegetation with a little noise, a brighter built-up south, and one red and
/// one blue marker pixel in a clean neighbourhood.
const BG: [f64; 3] = [0.05, 0.08, 0.04];

struct Ground {
    red: (u32, u32),
    blue: (u32, u32),
    grid: SyntheticCog,
}

impl Ground {
    fn new(frame: &Frame) -> Ground {
        let (_, grid) = s2_scene(frame, FIELD, EPSG, 400.0, &|_, _| [0.1; 3], &|_, _| 4);
        let px = |p: (f64, f64)| {
            let (e, n) = to_utm(frame, p);
            grid.pixel_of(e, n)
        };
        Ground { red: px(RED), blue: px(BLUE), grid }
    }
    fn local(&self, frame: &Frame, c: u32, r: u32) -> (f64, f64) {
        let (e, n) = self.grid.centre_of(c, r);
        let (lon, lat) = utm().inverse(e, n);
        frame.to_local(lon, lat)
    }
    fn refl(&self, c: u32, r: u32) -> [f64; 3] {
        let near = |m: (u32, u32)| c.abs_diff(m.0) <= 6 && r.abs_diff(m.1) <= 6;
        if (c, r) == self.red {
            [0.30, 0.05, 0.04]
        } else if (c, r) == self.blue {
            [0.03, 0.05, 0.30]
        } else if c < 10 {
            [f64::NAN; 3] // no data, in the margin west of the field
        } else if near(self.red) || near(self.blue) {
            BG
        } else {
            let built = if r > 2 * self.grid.height / 3 { 0.06 } else { 0.0 };
            [0, 1, 2].map(|k| BG[k] + built + noise(c, r, k as u32) * 0.0005)
        }
    }
}

fn inside(p: (f64, f64), disk: (f64, f64, f64), extra: f64) -> bool {
    (p.0 - disk.0).hypot(p.1 - disk.1) <= disk.2 + extra
}

/// The files of scene `id`: S2 has a cloud its SCL flags (class 9), S3 a haze its SCL misses (class 4).
fn scene_files(frame: &Frame, g: &Ground, id: &str) -> Vec<(&'static str, Vec<u8>)> {
    let to_local = |e: f64, n: f64| {
        let (lon, lat) = utm().inverse(e, n);
        frame.to_local(lon, lat)
    };
    let (files, _) = s2_scene(
        frame,
        FIELD,
        EPSG,
        400.0,
        &|c, r| {
            let base = g.refl(c, r);
            let p = g.local(frame, c, r);
            if id == S2 && inside(p, CLOUD, 0.0) {
                [0.6, 0.6, 0.62]
            } else if id == S3 && inside(p, HAZE, 0.0) {
                base.map(|v| v + 0.2)
            } else {
                base
            }
        },
        &|e, n| if id == S2 && inside(to_local(e, n), CLOUD, 30.0) { 9 } else { 4 },
    );
    files
}

/// A lon/lat ring around the field with `margin` degrees.
fn ring_around(frame: &Frame, margin: f64) -> Vec<(f64, f64)> {
    let (w, s) = frame.to_lonlat(FIELD.0, FIELD.1);
    let (e, n) = frame.to_lonlat(FIELD.2, FIELD.3);
    vec![(w - margin, s - margin), (e + margin, s - margin), (e + margin, n + margin), (w - margin, n + margin)]
}

fn dir_of(id: &str) -> String {
    format!("{HREF_ROOT}{id}")
}

/// The search answer: the three composite scenes (36UUA, orbit 64), a clear scene that does not hold the field, a
/// clear winter one, a very cloudy one, and a scene of another orbit.
fn stac(frame: &Frame) -> String {
    let around = ring_around(frame, 0.05);
    let elsewhere = vec![(31.0, 50.0), (31.5, 50.0), (31.5, 50.5), (31.0, 50.5)];
    let item = |id: &str, dt: &str, cloud: f64, ring: &[(f64, f64)]| stac_item(id, dt, cloud, EPSG, &dir_of(id), ring);
    stac_doc(vec![
        item("S2A_36UUA_20250110_0_L2A", "2025-01-10T09:00:00.000000Z", 0.0, &around),
        item("S2A_36UUA_20250803_0_L2A", "2025-08-03T09:00:00.000000Z", 0.1, &elsewhere),
        item(S1, "2025-08-01T09:00:00.000000Z", 0.2, &around),
        item(S2, "2025-08-06T09:00:00.000000Z", 3.0, &around),
        item(S3, "2025-08-11T09:00:00.000000Z", 1.0, &around),
        item("S2A_36UUA_20250620_0_L2A", "2025-06-20T09:00:00.000000Z", 45.0, &around),
        stac_item_full("S2A_36UUA_20250725_0_L2A", "2025-07-25T09:00:00.000000Z", 0.5, EPSG, &dir_of("S2A_36UUA_20250725_0_L2A"), &around, 21, false),
    ])
}

fn serve_scenes(f: &FakeFetcher, frame: &Frame, g: &Ground) {
    for id in [S1, S2, S3] {
        for (name, bytes) in scene_files(frame, g, id) {
            f.serve(&format!("{id}/{name}"), bytes);
        }
    }
}

fn fetcher(frame: &Frame, g: &Ground) -> FakeFetcher {
    let f = FakeFetcher::default();
    f.on("earth-search", vec![ok(&stac(frame))]);
    serve_scenes(&f, frame, g);
    f
}

fn options(pack: &Path, cache: &Path) -> AddOptions {
    AddOptions {
        pack: pack.to_path_buf(),
        cache_dir: cache.to_path_buf(),
        params: ImageryParams { max_cloud: 10.0, date_range: Some(DateRange::parse("2025-01-01/2025-12-31").unwrap()), ..Default::default() },
        summary: None,
        retrieved: Some("2026-11-29".into()),
    }
}

fn net_for<'a>(f: &'a FakeFetcher, clock: &'a FakeClock, cancel: &'a Cancel, rep: &'a VecReporter, offline: bool) -> Net<'a> {
    let cfg = NetConfig { politeness: Duration::ZERO, ..NetConfig::default() };
    Net::new(f, clock, cancel, rep, cfg, offline)
}

fn add(opts: &AddOptions, f: &FakeFetcher, offline: bool) -> Result<AddOutcome, AreaError> {
    let (clock, cancel, rep) = (FakeClock::default(), Cancel::default(), VecReporter::default());
    add_to_pack(opts, &net_for(f, &clock, &cancel, &rep, offline))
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

/// The pixel of `im` leaning most to `channel`.
fn strongest(im: &gor_core::imagery::Imagery, channel: usize) -> (u32, u32) {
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
    best_px
}

/// The output pixel holding a pack-frame point (metres).
fn pixel_at(im: &gor_core::imagery::Imagery, p: (f64, f64)) -> (u32, u32) {
    im.pixel_at(PointMm::new((p.0 * 1000.0).round() as i64, (p.1 * 1000.0).round() as i64)).expect("inside the image")
}

/// Mean colour of the output pixels within `r` metres of a pack-frame point.
fn mean_near(im: &gor_core::imagery::Imagery, p: (f64, f64), r: f64) -> [f64; 3] {
    let (mut acc, mut n) = ([0.0; 3], 0.0);
    for row in 0..im.height_px {
        for col in 0..im.width_px {
            let c = im.pixel_center_mm(col, row).unwrap();
            if (c.x_mm as f64 / 1000.0 - p.0).hypot(c.y_mm as f64 / 1000.0 - p.1) <= r {
                let v = im.rgb_at(col, row).unwrap();
                for k in 0..3 {
                    acc[k] += f64::from(v[k]);
                }
                n += 1.0;
            }
        }
    }
    acc.map(|a| a / n)
}

#[test]
fn a_cloud_free_composite_is_added_aligned_verified_and_a_second_run_is_served_from_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let cache = dir.path().join("cache");
    let g = Ground::new(&frame);
    let f = fetcher(&frame, &g);
    let out = add(&options(&pack_dir, &cache), &f, false).expect("imagery added");

    // The choice: the three growing-season scenes of 36UUA orbit 64 (the clearer scene off the field, the winter
    // scene, the too cloudy scene and the single scene of orbit 21 are left out), oldest first.
    assert_eq!(out.meta.scene_id, format!("median of 3: {S1}, {S2}, {S3}"));
    assert_eq!(out.meta.acquired, "2025-08-11", "the newest scene's date");
    assert_eq!(out.meta.cloud_cover_pct, 3, "the cloudiest scene's reported cover");
    assert_eq!(out.meta.gsd_mm, 5_000);
    assert_eq!((out.width_px, out.height_px), (768, 768), "the 3.84 km field at 5 m");
    for needle in [S1, S2, S3, "per-pixel median of 3 scenes", "scene classification (SCL)", "1-99 % linear stretch", "gamma 1/1.25", "resampled from 10 m to 5 m (Lanczos-3, not 5 m data)", "unsharp mask"] {
        assert!(out.meta.source.contains(needle), "source lacks '{needle}': {}", out.meta.source);
    }
    let b = &out.summary_block;
    assert_eq!((b["candidates"].as_u64(), b["covering_field"].as_u64(), b["qualifying"].as_u64(), b["group_qualifying"].as_u64()), (Some(7), Some(6), Some(5), Some(3)));
    assert_eq!((b["tile"].as_str(), b["relative_orbit"].as_u64(), b["epsg"].as_u64()), (Some("36UUA"), Some(64), Some(u64::from(EPSG))));
    assert_eq!(b["scenes"].as_array().unwrap().len(), 3);
    assert_eq!(b["scenes"][0]["offset"], -0.1, "the L2A offset is applied (boa_offset_applied false)");
    assert_eq!(b["nodata_px"], 0, "the no-data band lies outside the field");
    let clear = b["clear_observations_px"].as_array().unwrap();
    assert_eq!(clear.len(), 4);
    assert!(clear[2].as_u64().unwrap() > 1000 && clear[0] == 0, "the cloud's pixels have 2 clear scenes: {clear:?}");
    // Only the tiles under the field were read, and only the chosen scenes' files.
    let log = f.log.lock().unwrap().clone();
    assert!(log.iter().filter(|(u, _)| u.ends_with(".tif")).all(|(u, _)| [S1, S2, S3].iter().any(|s| u.contains(s))), "only the chosen scenes are read");
    assert!(log.iter().all(|(u, _)| !u.contains("TCI.tif")), "the 8-bit TCI is not read");
    let search: Vec<&(String, String)> = log.iter().filter(|(u, _)| u.contains("earth-search")).collect();
    assert_eq!(search.len(), 1);
    let q: Value = serde_json::from_str(&search[0].1).unwrap();
    assert_eq!(q["collections"], json!(["sentinel-2-l2a"]));
    assert_eq!(q["datetime"], "2025-01-01T00:00:00Z/2025-12-31T23:59:59Z");

    // The loader the app uses accepts the pack and attaches the image.
    let pack = ExercisePack::open(&pack_dir).unwrap();
    pack.verify().unwrap();
    let world = pack.load_world().unwrap();
    let im = world.imagery.as_deref().expect("world.imagery");
    assert_eq!(im.bounds, world.terrain.bounds().unwrap(), "the image covers the terrain rectangle exactly");
    assert_eq!(im.meta, out.meta);
    let json_text = std::fs::read_to_string(pack_dir.join("imagery.json")).unwrap();
    assert_eq!(gor_core::canon::to_canonical_bytes(&im.info()).unwrap(), json_text.as_bytes(), "imagery.json is canonical JSON");

    // The median removed the flagged cloud and the unflagged haze: both places look like their surroundings.
    for (what, disk) in [("cloud", CLOUD), ("haze", HAZE)] {
        let centre = mean_near(im, (disk.0, disk.1), 60.0);
        let ring = mean_near(im, (disk.0 + disk.2 + 150.0, disk.1), 60.0);
        for k in 0..3 {
            assert!((centre[k] - ring[k]).abs() < 12.0, "{what}: channel {k} is {:.1} inside, {:.1} outside", centre[k], ring[k]);
        }
        assert!(centre.iter().all(|v| *v < 200.0), "{what} is gone, not white: {centre:?}");
    }

    // Pixel alignment: each marker's strongest pixel is within one output pixel of where it is in the pack frame.
    for (channel, m) in [(0usize, g.red), (2, g.blue)] {
        let truth = g.local(&frame, m.0, m.1);
        let (bc, br) = strongest(im, channel);
        let (tc, tr) = pixel_at(im, truth);
        eprintln!("marker {channel}: truth in pixel ({tc}, {tr}), strongest ({bc}, {br})");
        assert!(bc.abs_diff(tc) <= 1 && br.abs_diff(tr) <= 1, "channel {channel}: ({bc}, {br}) vs ({tc}, {tr})");
    }
    assert!(strongest(im, 0).1 < strongest(im, 2).1, "north row first: the red marker (north) is in a lower row");

    // Manifest, attribution and summary.
    let attribution = std::fs::read_to_string(pack_dir.join("ATTRIBUTION.md")).unwrap();
    for needle in ["Contains modified Copernicus Sentinel data 2025.", S1, S2, S3, "MGRS tile 36UUA, relative orbit 64", "EPSG:32636", "768 x 768 pixels", "Lanczos-3", "SCL 4-7", "nothing was painted in"] {
        assert!(attribution.contains(needle), "ATTRIBUTION.md lacks '{needle}':\n{attribution}");
    }
    assert!(attribution.contains("## 1. Elevation") && attribution.contains("## 3. Coordinate frame"), "the earlier sections are kept");
    let gs = pack.manifest().geo_source.as_ref().unwrap();
    assert!(gs.attribution.ends_with("\nContains modified Copernicus Sentinel data 2025") && gs.attribution.contains("WorldDEM-30"), "{}", gs.attribution);
    assert!(pack.manifest().description.contains("Sentinel-2 true-colour satellite image (a cloud-masked median of 3 scenes, 2025-08-01 to 2025-08-11; 10 m data shown at 5 m)"), "{}", pack.manifest().description);
    let summary_path = dir.path().join("packs").join(format!("{ID}.summary.json"));
    assert_eq!(out.summary_path.as_deref(), Some(summary_path.as_path()), "the summary next to the pack is found");
    let s: Value = serde_json::from_slice(&std::fs::read(&summary_path).unwrap()).unwrap();
    assert_eq!(s["content_hash"], json!(out.content_hash));
    assert_eq!(s["imagery"]["scene_id"], json!(out.meta.scene_id));
    assert_eq!(s["imagery"]["attribution"], "Contains modified Copernicus Sentinel data 2025");
    assert_eq!(s["selection_note"], "kept as written", "other keys are kept");
    assert_eq!(s["pack_files"], json!(read_tree(&pack_dir).len()));

    // Again, from the cache: no request at all, and the very same pack.
    let before = read_tree(&pack_dir);
    let f2 = FakeFetcher::default();
    let again = add(&options(&pack_dir, &cache), &f2, false).expect("from the cache");
    assert_eq!(f2.log.lock().unwrap().len(), 0, "the search and the ranges come from the cache");
    assert_eq!(again.content_hash, out.content_hash);
    assert_eq!(read_tree(&pack_dir), before, "re-adding replaces the section and the notice, it does not repeat them");
    assert_eq!(again.stats.requests, 0);
    // And --offline from the same cache.
    let off = add(&options(&pack_dir, &cache), &FakeFetcher::default(), true).expect("offline");
    assert_eq!(off.content_hash, out.content_hash);
    // The image is display context: not part of the state hash.
    let mut rebased = world.clone();
    rebased.imagery = None;
    assert_eq!(rebased.state_hash(), world.state_hash());

    // One scene asked for: the least cloudy scene of the best group, shown as it is (no composite).
    let mut one = options(&pack_dir, &cache);
    one.params.scenes = 1;
    let o1 = add(&one, &FakeFetcher::default(), true).expect("one scene, from the cache");
    assert_eq!((o1.meta.scene_id.as_str(), o1.meta.acquired.as_str()), (S1, "2025-08-01"));
    assert!(o1.meta.source.contains("one scene (fewer than 2 qualified for a composite)"), "{}", o1.meta.source);
}

#[test]
fn the_median_drops_a_cloud_in_one_scene_and_the_scene_classification_masks_flagged_pixels() {
    let clean = [0.05f32, 0.08, 0.04];
    let cloud = [0.6f32, 0.6, 0.62];
    let layer = |px: [[f32; 3]; 2], scl: [u8; 2]| SceneLayer { rgb: px.iter().flatten().copied().collect(), scl: scl.to_vec() };
    // Pixel 0: a cloud in scene b that the SCL missed (class 4): the median of three removes it anyway.
    // Pixel 1: a cloud in scene b flagged (class 9): the median is taken over a and c only.
    let a = layer([clean, [0.10, 0.12, 0.09]], [4, 5]);
    let b = layer([cloud, cloud], [4, 9]);
    let c = layer([[0.06, 0.07, 0.05], [0.12, 0.10, 0.11]], [4, 5]);
    let comp = raster::composite(&[a.clone(), b.clone(), c.clone()], 2);
    assert_eq!(&comp.rgb[..3], &[0.06, 0.08, 0.05], "per-band median of three, the cloud is the outlier");
    for (got, want) in comp.rgb[3..].iter().zip([0.11f32, 0.11, 0.10]) {
        assert!((got - want).abs() < 1e-6, "{:?}", &comp.rgb[3..]);
    }
    assert_eq!(comp.clear_counts, vec![0, 0, 1, 1]);
    assert_eq!((comp.fallback_px, comp.empty_px), (0, 0));

    // Two scenes, one cloudy and flagged: without the mask the median of two would be half cloud.
    let comp = raster::composite(&[layer([clean, clean], [4, 4]), layer([cloud, cloud], [8, 10])], 2);
    assert_eq!(&comp.rgb[..3], &clean);
    // Snow, cloud shadow and dark/shadow are masked as well; a pixel clear in no scene takes every scene's median
    // and is counted; a pixel with no data anywhere stays empty.
    let comp = raster::composite(&[layer([clean, [f32::NAN; 3]], [11, 0]), layer([[0.07, 0.10, 0.06], [f32::NAN; 3]], [3, 0])], 2);
    assert!((comp.rgb[0] - 0.06).abs() < 1e-6 && comp.rgb[3].is_nan());
    assert_eq!((comp.fallback_px, comp.empty_px), (1, 1));
    for class in [2u8, 3, 8, 9, 10, 11] {
        let comp = raster::composite(&[layer([clean, clean], [4, 4]), layer([cloud, cloud], [class, class])], 2);
        assert_eq!(&comp.rgb[..3], &clean, "class {class} is masked");
    }
    // One scene: that scene, whatever its classes say.
    let comp = raster::composite(&[layer([cloud, clean], [9, 4])], 2);
    assert_eq!(&comp.rgb[..6], &[0.6, 0.6, 0.62, 0.05, 0.08, 0.04]);
}

#[test]
fn the_true_colour_stretch_is_deterministic_and_shared_across_bands() {
    // A 64 x 64 reflectance image: a vegetation-to-urban ramp across, a water strip, one bright roof.
    let (w, h) = (64usize, 64usize);
    let mut data = Vec::with_capacity(w * h * 3);
    for r in 0..h {
        for c in 0..w {
            let t = c as f32 / 63.0;
            let px = if r < 6 {
                [0.02, 0.03, 0.035]
            } else if (30..34).contains(&r) && (30..34).contains(&c) {
                [0.45, 0.42, 0.40]
            } else {
                [0.04 + 0.12 * t, 0.07 + 0.08 * t, 0.035 + 0.10 * t + (r % 3) as f32 * 0.002]
            };
            data.extend_from_slice(&px);
        }
    }
    let img = Resampled { w, h, channels: 3, data, missing: 0 };
    let (lo, hi) = raster::stretch_limits(&img).unwrap();
    assert!((lo - 0.02).abs() < 1.1e-4 && hi > 0.15 && hi < 0.45, "one black and white point for all bands: {lo} {hi}");
    let (rgb, limits) = raster::render_true_colour(&img).unwrap();
    let (rgb2, _) = raster::render_true_colour(&img).unwrap();
    assert_eq!(rgb, rgb2, "deterministic");
    assert_eq!(limits, (lo, hi));
    // The shared stretch keeps a grey grey: the roof's channels stay in the same order and close together.
    let roof = &rgb[(32 * w + 32) * 3..(32 * w + 32) * 3 + 3];
    assert!(roof[0] >= roof[1] && roof[1] >= roof[2] && roof[0] - roof[2] < 30, "{roof:?}");
    let hash = gor_core::canon::sha256_hex(&rgb);
    assert_eq!(hash, "3107d5c8d9a0d8e952b7181d24a150f03585a6a5eedeb8c809a6407416464195", "the rendering changed; if on purpose, update the pin and the documented constants");
}

#[test]
fn lanczos_resampling_to_5_m_doubles_the_grid_and_interpolates_a_ramp() {
    // A 10 m block of 40 x 40 pixels over 400 m whose value is the column (a linear ramp east); the output grid is
    // the same 400 m at 5 m.
    let frame = Frame::new(302_000_000, 502_000_000);
    let block = Block { c0: 0, r0: 0, k: 1, w: 40, h: 40, channels: 1, data: (0..1600).map(|i| (i % 40) as f32).collect() };
    let bounds = RectMm { min: PointMm::new(0, 0), max: PointMm::from_m(400, 400) };
    let map = PixelMap::new(bounds, 80, 80, &frame, &|lon, lat| {
        let (x, y) = frame.to_local(lon, lat);
        (x / 10.0 - 0.5, (400.0 - y) / 10.0 - 0.5)
    });
    let out = raster::resample(&map, &block, Kernel::Lanczos3);
    assert_eq!((out.w, out.h, out.missing), (80, 80, 0));
    for col in 6..74 {
        let want = (col as f32 * 5.0 + 2.5) / 10.0 - 0.5;
        let got = out.data[40 * 80 + col];
        // Lanczos-3 reproduces a ramp to within 0.02 source pixel (its normalised weights' first moment).
        assert!((got - want).abs() < 0.025, "column {col}: {got} vs {want}");
    }
    // At the edges (taps missing) it falls back to bilinear, still exact on a ramp.
    assert!((out.data[40 * 80 + 1] - 0.25).abs() < 1e-3, "{}", out.data[40 * 80 + 1]);
    assert_eq!(gor_area::imagery::DEFAULT_GSD_MM, 5_000);
}

#[test]
fn too_cloudy_none_found_or_none_covering_is_refused_with_a_remedy_and_the_pack_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let before = read_tree(&pack_dir);
    let around = ring_around(&frame, 0.05);
    let item = |id: &str, dt: &str, cloud: f64, ring: &[(f64, f64)]| stac_item(id, dt, cloud, EPSG, &dir_of(id), ring);
    let cases: Vec<(String, &str, &str)> = vec![
        (
            stac_doc(vec![item("S2A_X_20250701_0_L2A", "2025-07-01T09:00:00Z", 23.6, &around), item("S2A_X_20250702_0_L2A", "2025-07-02T09:00:00Z", 80.0, &around)]),
            "cloudier than --max-cloud 10% (the least cloudy is S2A_X_20250701_0_L2A of 2025-07-01 with 23.6% cloud)",
            "--max-cloud 24",
        ),
        (stac_doc(vec![]), "no Sentinel-2 L2A scene was found over the field between 2025-01-01 and 2025-12-31", "--date-range"),
        (
            stac_doc(vec![item("S2A_X_20250703_0_L2A", "2025-07-03T09:00:00Z", 0.0, &[(31.0, 50.0), (31.5, 50.0), (31.5, 50.5)])]),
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
    let g = Ground::new(&frame);
    // The search fails once; the first two range requests of S1's red band fail, then the file is served.
    let f = FakeFetcher::default();
    f.on("earth-search", vec![status(503), ok(&stac(&frame))]);
    f.on(&format!("{S1}/B04.tif"), vec![status(500), status(429), status(206)]);
    serve_scenes(&f, &frame, &g);
    let mut opts = options(&pack_dir, &dir.path().join("cache"));
    opts.params.scenes = 1;
    let out = add(&opts, &f, false).expect("after retries");
    assert_eq!(out.meta.scene_id, S1);
    assert!(out.stats.retries >= 3, "{:?}", out.stats);
    assert!(out.stats.retry_log.iter().any(|l| l.contains("imagery search")) && out.stats.retry_log.iter().any(|l| l.contains("HTTP 429")), "{:?}", out.stats.retry_log);

    let f = FakeFetcher::default();
    f.on("earth-search", vec![Ok(gor_area::net::HttpReply { status: 400, body: b"{\"description\":\"bad bbox\"}".to_vec(), retry_after: None })]);
    let e = add(&options(&pack_dir, &dir.path().join("cache2")), &f, false).unwrap_err();
    assert!(e.message.contains("rejected the query (HTTP 400)") && e.message.contains("bad bbox"), "{e}");
    assert_eq!(f.log.lock().unwrap().len(), 1, "not retried");
}

// ---------------------------------------------------------------------------------------------------------------
// User-supplied GeoTIFFs
// ---------------------------------------------------------------------------------------------------------------

const ORTHO_BG: [u8; 3] = [90, 120, 70];

/// A user GeoTIFF over the pack-frame rectangle `area` in `crs` at `px` map units, with a red marker pixel at
/// pack-frame `red` and a blue one at `blue`, and (RGBA) a transparent strip along the north edge. Returns the file
/// and the pack-frame centres of the two marker pixels.
fn ortho(frame: &Frame, crs: &Crs, area: (f64, f64, f64, f64), px: f64, red: (f64, f64), blue: (f64, f64), alpha: bool) -> (SyntheticCog, (f64, f64), (f64, f64)) {
    let probe = geotiff(frame, area, crs, px, 0.0, Paint::Rgb8(&|_, _| [0, 0, 0]));
    let at = |p: (f64, f64)| {
        let (lon, lat) = frame.to_lonlat(p.0, p.1);
        let (x, y) = crs.forward(lon, lat);
        probe.pixel_of(x, y)
    };
    let (rp, bp) = (at(red), at(blue));
    let centre = |c: u32, r: u32| {
        let (x, y) = probe.centre_of(c, r);
        let (lon, lat) = crs.inverse(x, y);
        frame.to_local(lon, lat)
    };
    let colour = move |c: u32, r: u32| -> [u8; 3] {
        if (c, r) == rp {
            [250, 20, 20]
        } else if (c, r) == bp {
            [20, 20, 250]
        } else {
            ORTHO_BG
        }
    };
    let cog = if alpha {
        geotiff(frame, area, crs, px, 0.0, Paint::Rgba8(&|c, r| {
            let [a, b, d] = colour(c, r);
            [a, b, d, if r < 8 { 0 } else { 255 }]
        }))
    } else {
        geotiff(frame, area, crs, px, 0.0, Paint::Rgb8(&colour))
    };
    (cog, centre(rp.0, rp.1), centre(bp.0, bp.1))
}

fn file_opts(pack: &Path, file: &Path, gsd_m: Option<f64>) -> FileOptions {
    FileOptions {
        pack: pack.to_path_buf(),
        file: file.to_path_buf(),
        attribution: "(c) 2026 Example Drone Survey, licensed for this exercise".into(),
        gsd_m,
        acquired: Some("2026-06-14".into()),
        summary: None,
        retrieved: Some("2026-11-29".into()),
    }
}

fn add_file(opts: &FileOptions) -> Result<AddOutcome, AreaError> {
    let (f, clock, cancel, rep) = (FakeFetcher::default(), FakeClock::default(), Cancel::default(), VecReporter::default());
    add_file_to_pack(opts, &net_for(&f, &clock, &cancel, &rep, true))
}

#[test]
fn user_geotiffs_in_utm_wgs84_and_web_mercator_land_within_one_output_pixel() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    // File name, CRS, pixel size (map units), pack-frame area, red and blue marker positions, transparent strip.
    type Case = (&'static str, Crs, f64, (f64, f64, f64, f64), (f64, f64), (f64, f64), bool);
    let cases: Vec<Case> = vec![
        ("utm.tif", Crs::from_epsg(32636).unwrap(), 0.5, (1000.0, 1000.0, 1600.0, 1600.0), (1234.0, 1345.0), (1500.0, 1100.0), true),
        ("wgs84.tif", Crs::from_epsg(4326).unwrap(), 1e-5, (2000.0, 2000.0, 2400.0, 2400.0), (2111.0, 2333.0), (2350.0, 2050.0), false),
        ("mercator.tif", Crs::from_epsg(3857).unwrap(), 1.0, (3000.0, 200.0, 3400.0, 600.0), (3100.0, 500.0), (3300.0, 300.0), false),
    ];
    for (name, crs, px, area, red, blue, alpha) in cases {
        let (cog, red_c, blue_c) = ortho(&frame, &crs, area, px, red, blue, alpha);
        let path = dir.path().join(name);
        std::fs::write(&path, &cog.bytes).unwrap();
        let out = add_file(&file_opts(&pack_dir, &path, None)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let pack = ExercisePack::open(&pack_dir).unwrap();
        pack.verify().unwrap();
        let world = pack.load_world().unwrap();
        let im = world.imagery.as_deref().expect("world.imagery");
        // The image covers the file's footprint inside the field, on the output grid, at the file's own pixel size.
        let terrain = world.terrain.bounds().unwrap();
        assert!(im.bounds.min.x_mm >= terrain.min.x_mm && im.bounds.max.y_mm <= terrain.max.y_mm);
        assert!(im.bounds.min.x_mm <= (area.0 * 1000.0) as i64 && im.bounds.max.x_mm >= (area.2 * 1000.0) as i64 - 2_000, "{name}: {:?}", im.bounds);
        let b = &out.summary_block;
        let src = b["source_gsd_m"].as_f64().unwrap();
        assert!((f64::from(im.meta.gsd_mm) / 1000.0 - src).abs() < 0.002, "{name}: the file's own pixel size ({src} m) by default, got {}", im.meta.gsd_mm);
        assert_eq!(b["epsg"].as_u64(), Some(u64::from(crs.epsg())));
        assert_eq!(b["kind"], "user-supplied");
        // Markers.
        for (channel, truth) in [(0usize, red_c), (2, blue_c)] {
            let (bc, br) = strongest(im, channel);
            let (tc, tr) = pixel_at(im, truth);
            eprintln!("{name} marker {channel}: truth pixel ({tc}, {tr}), strongest ({bc}, {br})");
            assert!(bc.abs_diff(tc) <= 1 && br.abs_diff(tr) <= 1, "{name} channel {channel}: ({bc}, {br}) vs ({tc}, {tr})");
        }
        // Provenance: user-supplied, with the user's credit, and no Copernicus notice.
        assert!(im.meta.source.starts_with("User-supplied imagery, not Copernicus data: (c) 2026 Example Drone Survey"), "{}", im.meta.source);
        assert!(im.meta.source.contains(name) && im.meta.source.contains(&crs.name()), "{}", im.meta.source);
        assert_eq!((im.meta.scene_id.as_str(), im.meta.acquired.as_str(), im.meta.cloud_cover_pct), (name, "2026-06-14", 0));
        let attribution = std::fs::read_to_string(pack_dir.join("ATTRIBUTION.md")).unwrap();
        assert!(attribution.contains("## 4. Imagery: user-supplied\n\n(c) 2026 Example Drone Survey") && !attribution.contains("## 4. Satellite imagery"), "{attribution}");
        let g = pack.manifest().geo_source.as_ref().unwrap();
        assert!(g.attribution.ends_with("\nImagery: (c) 2026 Example Drone Survey, licensed for this exercise") && !g.attribution.contains("Sentinel"), "{}", g.attribution);
        assert!(pack.manifest().description.contains("User-supplied imagery ("), "{}", pack.manifest().description);
        if alpha {
            // The file's top 8 rows are transparent: black (no data) in the output; row 40 is ground colour.
            let at_file = |c: u32, r: u32| {
                let (x, y) = cog.centre_of(c, r);
                let (lon, lat) = crs.inverse(x, y);
                let p = frame.to_local(lon, lat);
                let (oc, or) = pixel_at(im, p);
                im.rgb_at(oc, or).unwrap()
            };
            assert_eq!(at_file(cog.width / 2, 3), [0, 0, 0], "{name}: transparent pixels are black");
            assert_eq!(at_file(cog.width / 2, 40), ORTHO_BG, "{name}: opaque pixels keep their colour");
            assert!(b["nodata_px"].as_u64().unwrap() > 0);
        }
    }
}

#[test]
fn a_fine_user_file_is_floored_at_a_quarter_metre_and_block_averaged() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let crs = Crs::from_epsg(32636).unwrap();
    let (cog, red_c, _) = ortho(&frame, &crs, (500.0, 500.0, 600.0, 600.0), 0.1, (550.0, 550.0), (580.0, 520.0), false);
    let path = dir.path().join("fine.tif");
    std::fs::write(&path, &cog.bytes).unwrap();
    let out = add_file(&file_opts(&pack_dir, &path, None)).unwrap();
    assert_eq!(out.meta.gsd_mm, 250);
    assert_eq!(out.summary_block["decimation"], 2, "0.1 m pixels averaged 2 x 2 before sampling at 0.25 m");
    assert!(out.summary_block["notes"][0].as_str().unwrap().contains("finer than the 0.25 m floor"), "{}", out.summary_block);
    let im = ExercisePack::open(&pack_dir).unwrap().load_world().unwrap().imagery.unwrap();
    let (bc, br) = strongest(&im, 0);
    let (tc, tr) = pixel_at(&im, red_c);
    assert!(bc.abs_diff(tc) <= 1 && br.abs_diff(tr) <= 1, "({bc}, {br}) vs ({tc}, {tr})");
    // A coarser --gsd-m is honoured.
    let out = add_file(&file_opts(&pack_dir, &path, Some(2.0))).unwrap();
    assert_eq!((out.meta.gsd_mm, out.width_px > 40, out.width_px < 70), (2_000, true, true));
}

#[test]
fn an_unsupported_crs_no_overlap_or_missing_credit_is_a_clear_error() {
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let before = read_tree(&pack_dir);
    let crs = Crs::from_epsg(32636).unwrap();
    // A Swiss LV95 (EPSG:2056) file: patch the ProjectedCSTypeGeoKey of a UTM file.
    let (cog, _, _) = ortho(&frame, &crs, (1000.0, 1000.0, 1100.0, 1100.0), 1.0, (1050.0, 1050.0), (1020.0, 1020.0), false);
    let key: Vec<u8> = [3072u16, 0, 1, 32636].iter().flat_map(|v| v.to_le_bytes()).collect();
    let at = cog.bytes.windows(8).position(|w| w == key.as_slice()).expect("the GeoKey is in the file");
    let mut swiss = cog.bytes.clone();
    swiss[at + 6..at + 8].copy_from_slice(&2056u16.to_le_bytes());
    let path = dir.path().join("lv95.tif");
    std::fs::write(&path, &swiss).unwrap();
    let e = add_file(&file_opts(&pack_dir, &path, None)).unwrap_err();
    assert!(e.message.contains("lv95.tif is in EPSG:2056"), "{e}");
    assert!(e.remedy.contains("gdalwarp -t_srs EPSG:32636") && e.remedy.contains("EPSG:4326"), "{e}");
    // Far from the field.
    let (far, _, _) = ortho(&frame, &crs, (-60_000.0, -60_000.0, -59_000.0, -59_000.0), 10.0, (-59_500.0, -59_500.0), (-59_200.0, -59_200.0), false);
    let path = dir.path().join("far.tif");
    std::fs::write(&path, &far.bytes).unwrap();
    let e = add_file(&file_opts(&pack_dir, &path, None)).unwrap_err();
    assert!(e.message.contains("far.tif does not overlap the field: it covers longitude"), "{e}");
    assert!(e.remedy.contains("covers (part of) the field: longitude 30."), "{e}");
    // Not a TIFF; no capture date.
    let path = dir.path().join("note.tif");
    std::fs::write(&path, b"not a tiff").unwrap();
    assert!(add_file(&file_opts(&pack_dir, &path, None)).unwrap_err().message.contains("not a readable TIFF"));
    let path = dir.path().join("undated.tif");
    std::fs::write(&path, &cog.bytes).unwrap();
    let mut o = file_opts(&pack_dir, &path, None);
    o.acquired = None;
    let e = add_file(&o).unwrap_err();
    assert!(e.kind == Kind::Usage && e.remedy.contains("--acquired"), "{e}");
    assert_eq!(read_tree(&pack_dir), before, "the pack is untouched");
}

#[test]
fn the_cli_adds_imagery_and_reports_usage_errors() {
    let run = |args: &[&str], f: &FakeFetcher| gor_area::cli::run(std::iter::once("gor-area").chain(args.iter().copied()).map(String::from).collect(), f, &FakeClock::default());
    let dir = tempfile::tempdir().unwrap();
    let (pack_dir, frame) = make_pack(dir.path());
    let g = Ground::new(&frame);
    let (p, c) = (pack_dir.to_str().unwrap().to_string(), dir.path().join("cache").to_str().unwrap().to_string());
    let none = FakeFetcher::default();
    assert_eq!(run(&["imagery", "--pack", &p, "--date-range", "2025-13-01/2025-12-31"], &none), 2);
    assert_eq!(run(&["imagery", "--pack", &p, "--max-cloud", "150"], &none), 2);
    assert_eq!(run(&["imagery", "--pack", &p, "--scenes", "0"], &none), 2);
    assert_eq!(run(&["imagery", "--pack", &p, "--gsd-m", "0.5"], &none), 2, "finer than 1 m is not offered for 10 m bands");
    assert_eq!(run(&["build", "--id", "x", "--title", "t", "--centre", "50.2,30.2", "--max-cloud", "5"], &none), 2, "--max-cloud needs --imagery");
    assert_eq!(run(&["build", "--id", "x", "--title", "t", "--centre", "50.2,30.2", "--scenes", "3"], &none), 2, "--scenes needs --imagery");
    assert_eq!(run(&["imagery", "--pack", &p, "--cache-dir", &c, "--offline", "--date-range", "2025-01-01/2025-12-31"], &none), 1);
    let f = fetcher(&frame, &g);
    let code = run(&["imagery", "--pack", &p, "--cache-dir", &c, "--date-range", "2025-01-01/2025-12-31", "--retrieved", "2026-11-29", "--progress", "json"], &f);
    assert_eq!(code, 0);
    let w = ExercisePack::open(&pack_dir).unwrap().load_world().unwrap();
    assert_eq!(w.imagery.unwrap().meta.scene_id, format!("median of 3: {S1}, {S2}, {S3}"));

    // --file: needs --attribution; Sentinel-2 options do not apply; then it works, without the network.
    let (cog, _, _) = ortho(&frame, &Crs::from_epsg(32636).unwrap(), (1000.0, 1000.0, 1200.0, 1200.0), 1.0, (1100.0, 1100.0), (1050.0, 1150.0), false);
    let tif = dir.path().join("ortho.tif");
    std::fs::write(&tif, &cog.bytes).unwrap();
    let t = tif.to_str().unwrap();
    assert_eq!(run(&["imagery", "--pack", &p, "--file", t], &none), 2, "--file needs --attribution");
    assert_eq!(run(&["imagery", "--pack", &p, "--attribution", "x"], &none), 2, "--attribution needs --file");
    assert_eq!(run(&["imagery", "--pack", &p, "--file", t, "--attribution", "x", "--acquired", "2026-06-14", "--scenes", "3"], &none), 2);
    let quiet = FakeFetcher::default();
    let code = run(&["imagery", "--pack", &p, "--file", t, "--attribution", "(c) Example Survey 2026", "--acquired", "2026-06-14", "--gsd-m", "0.5"], &quiet);
    assert_eq!(code, 0);
    assert_eq!(quiet.log.lock().unwrap().len(), 0, "no network for a user file");
    let w = ExercisePack::open(&pack_dir).unwrap().load_world().unwrap();
    let im = w.imagery.unwrap();
    assert_eq!((im.meta.scene_id.as_str(), im.meta.gsd_mm), ("ortho.tif", 500));
    assert!(im.meta.source.starts_with("User-supplied imagery") && im.meta.source.contains("(c) Example Survey 2026"));
}
