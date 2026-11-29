//! Satellite imagery for a real-terrain pack: a cloud-free true-colour composite of Copernicus Sentinel-2 Level-2A
//! surface reflectance, found through the Element 84 Earth Search STAC API and read by HTTP range requests from the
//! Cloud Optimized GeoTIFFs on AWS Open Data (only the header and the tiles under the field).
//!
//! The method, step by step (every constant is named below or in [`crate::raster`]):
//!
//! 1. **Scenes.** Among the scenes whose valid-data footprint holds the whole field and whose scene cloud cover is
//!    at most `--max-cloud`, the growing-season (May to September) ones are kept (all of them when there is none),
//!    grouped by MGRS tile, relative orbit (same pixel grid, same viewing geometry) and season (one year: crops
//!    rotate between years), and the [`DEFAULT_SCENES`] least cloudy of the best group are taken ([`choose_scenes`]).
//! 2. **Bands.** The 10 m red, green and blue reflectance bands (B04, B03, B02; STAC assets `red`, `green`, `blue`,
//!    uint16) are read, with the scale and offset of the item ([`BandAsset`]), and the 20 m scene classification
//!    (`scl`).
//! 3. **Composite.** Per pixel and band, the median of the scenes whose SCL class there is vegetation, bare,
//!    water or unclassified ([`crate::raster::SCL_CLEAR`]); cloud, cloud shadow, cirrus, snow and dark/shadow
//!    pixels are left out. With fewer than 2 scenes the single best scene is used.
//! 4. **Grid.** The composite is resampled by inverse mapping (pack frame -> lon/lat -> the tile's UTM zone) with a
//!    Lanczos-3 kernel onto the terrain rectangle at [`DEFAULT_GSD_MM`] (5 m) per pixel. That is a finer grid for
//!    display, *resampled from 10 m data*, not 5 m data.
//! 5. **Colour.** One shared 1-99 % linear stretch for the three bands, gamma 1/1.25, saturation x1.15, then a mild
//!    unsharp mask on the luma ([`crate::raster::render_true_colour`]).
//!
//! The result is written into the pack as `imagery.png` + `imagery.json` ([`gor_core::imagery`]) with the manifest,
//! content hash, `ATTRIBUTION.md` and summary updated. A user-supplied GeoTIFF goes through
//! [`crate::userimagery`] instead. A photograph is the same public Copernicus product anyone can download, so no
//! feature filtering applies to its pixels; the OpenStreetMap exclusions of the rest of the pack are unchanged.

use crate::error::{AreaError, Event};
use crate::net::{Cache, Net, NetStats, write_bytes};
use crate::pack::{self, stable_json};
use crate::proj::{Frame, TransverseMercator};
use crate::raster::{self, Block, Crs, GeoImage, Kernel, PixelMap, SceneLayer, chunks_for, geo_image, read_block};
use gor_core::canon::{sha256_hex, to_canonical_bytes};
use gor_core::geom::RectMm;
use gor_core::imagery::{Imagery, ImageryMeta, MAX_IMAGERY_PIXELS};
use gor_core::pack::{AssetEntry, GeoSource, IMAGERY_JSON_ASSET_PATH, IMAGERY_PNG_ASSET_PATH, content_hash};
use gor_core::world::ExerciseKind;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tiff::decoder::Decoder;

/// The STAC collection searched.
pub const COLLECTION: &str = "sentinel-2-l2a";
/// The STAC assets read for red, green and blue (bands B04, B03, B02 at 10 m).
pub const BAND_ASSETS: [&str; 3] = ["red", "green", "blue"];
/// The STAC asset of the scene classification (20 m).
pub const SCL_ASSET: &str = "scl";
/// Default ceiling on the scene cloud cover, percent.
pub const DEFAULT_MAX_CLOUD: f64 = 10.0;
/// Default number of scenes in the composite.
pub const DEFAULT_SCENES: usize = 5;
/// Most scenes a composite may take.
pub const MAX_SCENES: usize = 12;
/// Default output pixel size, millimetres: 5 m, resampled from the 10 m bands.
pub const DEFAULT_GSD_MM: u32 = 5_000;
/// Pixel size of the Sentinel-2 bands read, millimetres.
pub const SOURCE_GSD_MM: u32 = 10_000;
/// The PNG is kept at or under this size: a larger one is made again on a coarser grid (0.25 m steps).
pub const PNG_BUDGET_BYTES: usize = 4_000_000;
/// Months counted as the growing season (scenes in them are preferred: green, no snow).
pub const GROWING_MONTHS: std::ops::RangeInclusive<u32> = 5..=9;
/// Items asked of the search, least cloudy first.
pub const SEARCH_LIMIT: u32 = 100;
/// Reflectance scale of a band whose item does not state one (Sentinel-2 L2A quantification value 10 000).
pub const DEFAULT_SCALE: f64 = 1e-4;
/// First line of the imagery section of `ATTRIBUTION.md` (everything from it to the end is the section).
pub const ATTRIBUTION_HEADING: &str = "## 4. Satellite imagery: Copernicus Sentinel-2";
/// Every heading an imagery section may start with (a re-run replaces whichever is there).
pub const IMAGERY_HEADINGS: [&str; 2] = [ATTRIBUTION_HEADING, crate::userimagery::ATTRIBUTION_HEADING];
/// The sentences added to the manifest description (from one of them to the end is replaced on a re-run).
const DESCRIPTION_MARKS: [&str; 2] = [" A Copernicus Sentinel-2", crate::userimagery::DESCRIPTION_MARK];
/// The licence notice; one line of `geo_source.attribution` starts with it.
pub const NOTICE: &str = "Contains modified Copernicus Sentinel data";
/// Bytes read past a request that misses every cached range (the header of a COG is a few kilobytes).
const READAHEAD: u64 = 64 * 1024;
/// Source pixels read around the field (the Lanczos-3 kernel reaches 3 pixels out).
const WINDOW_MARGIN: i64 = 4;

/// A source window `(c0, c1, r0, r1)`, full-resolution pixels.
type Window = (usize, usize, usize, usize);

// ---------------------------------------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------------------------------------

/// An inclusive range of acquisition dates, `YYYY-MM-DD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateRange {
    pub start: String,
    pub end: String,
}

/// `YYYY-MM-DD` with a plausible month and day.
pub fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        && matches!(s[5..7].parse::<u32>(), Ok(1..=12))
        && matches!(s[8..10].parse::<u32>(), Ok(1..=31))
}

impl DateRange {
    /// `START/END` (or `START..END`), both `YYYY-MM-DD`, start not after end.
    pub fn parse(s: &str) -> Result<DateRange, AreaError> {
        let usage = || {
            AreaError::usage(
                format!("--date-range must be START/END as YYYY-MM-DD dates, got '{s}'"),
                "example: --date-range 2025-05-01/2025-09-30",
            )
        };
        let (a, b) = s.split_once('/').or_else(|| s.split_once("..")).ok_or_else(usage)?;
        let (a, b) = (a.trim(), b.trim());
        if !is_date(a) || !is_date(b) {
            return Err(usage());
        }
        if a > b {
            return Err(AreaError::usage(format!("--date-range starts after it ends ({a} > {b})"), "give the earlier date first"));
        }
        Ok(DateRange { start: a.to_string(), end: b.to_string() })
    }

    /// The last `years` years up to and including `today` (`YYYY-MM-DD`).
    pub fn last_years(today: &str, years: i32) -> DateRange {
        let y: i32 = today.get(..4).and_then(|y| y.parse().ok()).unwrap_or(2026);
        let md = today.get(4..).unwrap_or("-01-01");
        let md = if md == "-02-29" { "-02-28" } else { md };
        DateRange { start: format!("{:04}{md}", y - years), end: today.to_string() }
    }

    /// The STAC `datetime` interval.
    pub fn stac(&self) -> String {
        format!("{}T00:00:00Z/{}T23:59:59Z", self.start, self.end)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Scenes and the choice
// ---------------------------------------------------------------------------------------------------------------

/// One reflectance band of a scene: reflectance = DN x `scale` + `offset` (DN 0 = no data).
#[derive(Clone, Debug, PartialEq)]
pub struct BandAsset {
    pub href: String,
    pub scale: f64,
    pub offset: f64,
}

/// One Sentinel-2 L2A item of a STAC search.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub id: String,
    /// ISO date-time of the acquisition (UTC).
    pub datetime: String,
    /// Scene cloud cover, percent.
    pub cloud_pct: f64,
    /// Projection of the scene's rasters (from `proj:epsg` or `proj:code` of the item or its asset).
    pub epsg: Option<u32>,
    /// MGRS tile, e.g. `36UYA`.
    pub tile: String,
    /// Relative orbit number, when the item states it (`sat:relative_orbit`, or `_Rnnn_` of `s2:product_uri`).
    pub orbit: Option<u32>,
    /// Red, green, blue (B04, B03, B02) at 10 m.
    pub bands: [BandAsset; 3],
    /// The 20 m scene classification (SCL).
    pub scl_href: String,
    /// Outer rings of the valid-data footprint, (lon, lat).
    pub footprint: Vec<Vec<(f64, f64)>>,
}

impl Scene {
    /// Acquisition date `YYYY-MM-DD`.
    pub fn date(&self) -> &str {
        self.datetime.get(..10).unwrap_or(&self.datetime)
    }
    fn month(&self) -> u32 {
        self.datetime.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(0)
    }
    /// Acquired in [`GROWING_MONTHS`].
    pub fn in_growing_season(&self) -> bool {
        GROWING_MONTHS.contains(&self.month())
    }
    /// Every point lies inside the footprint.
    pub fn covers(&self, points: &[(f64, f64)]) -> bool {
        points.iter().all(|p| self.footprint.iter().any(|ring| point_in_ring(*p, ring)))
    }
    /// Tile and orbit, e.g. `36UYA R064`.
    pub fn group(&self) -> String {
        match self.orbit {
            Some(o) => format!("{} R{o:03}", self.tile),
            None => self.tile.clone(),
        }
    }
}

fn point_in_ring(p: (f64, f64), ring: &[(f64, f64)]) -> bool {
    let mut inside = false;
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = ring[i];
        let (xj, yj) = ring[j];
        if (yi > p.1) != (yj > p.1) && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn epsg_of(v: &Value) -> Option<u32> {
    if let Some(n) = v.get("proj:epsg").and_then(Value::as_u64) {
        return u32::try_from(n).ok();
    }
    v.get("proj:code").and_then(Value::as_str).and_then(|c| c.strip_prefix("EPSG:")).and_then(|n| n.parse().ok())
}

fn rings_of(geometry: &Value) -> Vec<Vec<(f64, f64)>> {
    let ring = |r: &Value| -> Vec<(f64, f64)> {
        r.as_array()
            .map(|pts| pts.iter().filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?))).collect())
            .unwrap_or_default()
    };
    let coords = &geometry["coordinates"];
    match geometry["type"].as_str() {
        Some("Polygon") => coords.get(0).map(ring).into_iter().collect(),
        Some("MultiPolygon") => coords.as_array().map(|ps| ps.iter().filter_map(|p| p.get(0)).map(ring).collect()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn href_of(a: &Value) -> Option<String> {
    a["href"].as_str().filter(|h| h.starts_with("https://") || h.starts_with("http://")).map(str::to_string)
}

/// Scale and offset of a band asset. The item's `raster:bands` scale is used (default [`DEFAULT_SCALE`]); the
/// offset is the stated one (default: -0.1 from processing baseline 04.00 on, the L2A `BOA_ADD_OFFSET` of -1000 DN,
/// else 0), except that it is 0 when Earth Search reports `earthsearch:boa_offset_applied: true` (the offset is
/// already in the DNs; the stated offset is then stale metadata).
fn band_of(a: &Value, props: &Value) -> Option<BandAsset> {
    let href = href_of(a)?;
    let rb = &a["raster:bands"][0];
    let scale = rb["scale"].as_f64().filter(|s| s.is_finite() && *s > 0.0).unwrap_or(DEFAULT_SCALE);
    let baseline: f64 = props["s2:processing_baseline"].as_str().and_then(|b| b.parse().ok()).unwrap_or(5.0);
    let stated = rb["offset"].as_f64().filter(|o| o.is_finite()).unwrap_or(if baseline >= 4.0 { -0.1 } else { 0.0 });
    let offset = if props["earthsearch:boa_offset_applied"].as_bool() == Some(true) { 0.0 } else { stated };
    Some(BandAsset { href, scale, offset })
}

fn tile_of(id: &str, p: &Value) -> String {
    if let Some(t) = p["grid:code"].as_str().and_then(|g| g.strip_prefix("MGRS-")) {
        return t.to_string();
    }
    if let (Some(z), Some(b), Some(s)) = (p["mgrs:utm_zone"].as_u64(), p["mgrs:latitude_band"].as_str(), p["mgrs:grid_square"].as_str()) {
        return format!("{z:02}{b}{s}");
    }
    id.split('_').nth(1).unwrap_or(id).to_string()
}

fn orbit_of(p: &Value) -> Option<u32> {
    if let Some(o) = p["sat:relative_orbit"].as_u64() {
        return u32::try_from(o).ok();
    }
    let uri = p["s2:product_uri"].as_str()?;
    uri.split('_').find_map(|part| part.strip_prefix('R').filter(|d| d.len() == 3 && d.bytes().all(|c| c.is_ascii_digit())).and_then(|d| d.parse().ok()))
}

/// The usable items of a STAC item collection (an item without an id, date, cloud cover, footprint, the three
/// colour bands or the scene classification is skipped), and how many were skipped.
pub fn parse_scenes(doc: &Value) -> (Vec<Scene>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    for f in doc["features"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let p = &f["properties"];
        let a = &f["assets"];
        let scene = (|| {
            let id = f["id"].as_str()?.to_string();
            Some(Scene {
                datetime: p["datetime"].as_str().filter(|d| d.len() >= 10)?.to_string(),
                cloud_pct: p["eo:cloud_cover"].as_f64().filter(|c| c.is_finite() && *c >= 0.0)?,
                epsg: epsg_of(p).or_else(|| epsg_of(&a["red"])),
                tile: tile_of(&id, p),
                orbit: orbit_of(p),
                bands: [band_of(&a["red"], p)?, band_of(&a["green"], p)?, band_of(&a["blue"], p)?],
                scl_href: href_of(&a[SCL_ASSET])?,
                footprint: Some(rings_of(&f["geometry"])).filter(|r| !r.is_empty())?,
                id,
            })
        })();
        match scene {
            Some(s) => out.push(s),
            None => skipped += 1,
        }
    }
    (out, skipped)
}

/// The scenes chosen for the composite and what they were chosen from.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The scenes used, oldest first.
    pub scenes: Vec<Scene>,
    /// Items found, items whose footprint holds the whole field, and of those the ones within the cloud ceiling.
    pub candidates: usize,
    pub covering: usize,
    pub qualifying: usize,
    /// Qualifying scenes of the chosen tile and orbit (in the chosen season).
    pub group_size: usize,
    /// The scenes are growing-season scenes.
    pub growing_season: bool,
}

/// The rule [`choose_scenes`] applies, for the summary.
pub const CHOICE_RULE: &str = "among the scenes whose valid-data footprint holds the whole field and whose scene cloud \
cover is at most the ceiling, the growing-season (May to September) ones (all of them if there is none); grouped by \
MGRS tile, relative orbit and growing season (one year, so that crop rotation between years is not mixed into the \
median), the group with the most such scenes (up to the number asked for; ties: the newest scene, then lower mean \
cloud cover, then the group name); from it the least cloudy scenes (ties: the most recent, then the scene id)";

/// Pick the scenes for a field (`field`: lon/lat points along its edges): see [`CHOICE_RULE`]. Every failure says
/// what was found and what to change.
pub fn choose_scenes(scenes: &[Scene], field: &[(f64, f64)], max_cloud: f64, range: &DateRange, n: usize) -> Result<Choice, AreaError> {
    const STEP: &str = "imagery-search";
    let when = format!("between {} and {}", range.start, range.end);
    let widen = format!("widen --date-range (for example --date-range {}/{})", DateRange::last_years(&range.end, 4).start, range.end);
    if scenes.is_empty() {
        return Err(AreaError::new(STEP, format!("no Sentinel-2 L2A scene was found over the field {when}"), widen));
    }
    let covering: Vec<&Scene> = scenes.iter().filter(|s| s.covers(field)).collect();
    if covering.is_empty() {
        return Err(AreaError::new(
            STEP,
            format!(
                "{} Sentinel-2 scene(s) were found {when}, but none holds the whole field (it lies on a tile or swath edge in all of them)",
                scenes.len()
            ),
            widen,
        ));
    }
    let qualifying: Vec<&Scene> = covering.iter().copied().filter(|s| s.cloud_pct <= max_cloud).collect();
    if qualifying.is_empty() {
        let best = covering.iter().min_by(|a, b| a.cloud_pct.total_cmp(&b.cloud_pct).then(a.id.cmp(&b.id))).expect("not empty");
        return Err(AreaError::new(
            STEP,
            format!(
                "every Sentinel-2 scene that holds the whole field {when} is cloudier than --max-cloud {max_cloud}% \
                 (the least cloudy is {} of {} with {:.1}% cloud)",
                best.id,
                best.date(),
                best.cloud_pct
            ),
            format!("raise --max-cloud (for example --max-cloud {}) or {widen}", best.cloud_pct.ceil().max(max_cloud + 1.0)),
        ));
    }
    let n = n.clamp(1, MAX_SCENES);
    let growing_season = qualifying.iter().any(|s| s.in_growing_season());
    let mut groups: BTreeMap<String, Vec<&Scene>> = BTreeMap::new();
    for s in qualifying.iter().copied().filter(|s| s.in_growing_season() || !growing_season) {
        // One growing season per group: fields change crop between years, and a per-band median across years would
        // mix them into colours no scene shows.
        let key = if growing_season { format!("{} {}", s.group(), s.datetime.get(..4).unwrap_or("")) } else { s.group() };
        groups.entry(key).or_default().push(s);
    }
    for g in groups.values_mut() {
        g.sort_by(|a, b| a.cloud_pct.total_cmp(&b.cloud_pct).then(b.datetime.cmp(&a.datetime)).then(a.id.cmp(&b.id)));
    }
    let rank = |g: &[&Scene]| {
        let top = &g[..g.len().min(n)];
        let mean = top.iter().map(|s| s.cloud_pct).sum::<f64>() / top.len() as f64;
        let newest = top.iter().map(|s| s.datetime.as_str()).max().unwrap_or("").to_string();
        (top.len(), mean, newest)
    };
    let (_, best) = groups
        .iter()
        .max_by(|(ka, a), (kb, b)| {
            let (ra, rb) = (rank(a), rank(b));
            ra.0.cmp(&rb.0).then(ra.2.cmp(&rb.2)).then(rb.1.total_cmp(&ra.1)).then(kb.cmp(ka))
        })
        .expect("not empty");
    let mut chosen: Vec<Scene> = best.iter().take(n).map(|s| (*s).clone()).collect();
    chosen.sort_by(|a, b| a.datetime.cmp(&b.datetime).then(a.id.cmp(&b.id)));
    Ok(Choice { scenes: chosen, candidates: scenes.len(), covering: covering.len(), qualifying: qualifying.len(), group_size: best.len(), growing_season })
}

/// The STAC item search for a lon/lat box (west, south, east, north) and a date range, least cloudy first.
pub fn search_body(bbox: (f64, f64, f64, f64), range: &DateRange) -> String {
    json!({
        "collections": [COLLECTION],
        "bbox": [bbox.0, bbox.1, bbox.2, bbox.3],
        "datetime": range.stac(),
        "sortby": [{"field": "properties.eo:cloud_cover", "direction": "asc"}],
        "limit": SEARCH_LIMIT,
    })
    .to_string()
}

// ---------------------------------------------------------------------------------------------------------------
// UTM
// ---------------------------------------------------------------------------------------------------------------

/// A WGS84 UTM zone (EPSG 326zz north, 327zz south).
#[derive(Clone, Debug)]
pub struct Utm {
    pub epsg: u32,
    pub zone: u32,
    pub north: bool,
    tm: TransverseMercator,
}

impl Utm {
    pub fn from_epsg(epsg: u32) -> Option<Utm> {
        let (north, zone) = match epsg {
            32601..=32660 => (true, epsg - 32600),
            32701..=32760 => (false, epsg - 32700),
            _ => return None,
        };
        let lon0 = f64::from(zone) * 6.0 - 183.0;
        let tm = TransverseMercator::new(lon0, 0.0, 0.9996, 500_000.0, if north { 0.0 } else { 10_000_000.0 });
        Some(Utm { epsg, zone, north, tm })
    }
    /// The zone holding a point (the standard 6 degree zones; no Norway/Svalbard exceptions).
    pub fn for_lonlat(lon: f64, lat: f64) -> Utm {
        let zone = (((lon + 180.0) / 6.0).floor() as i64).rem_euclid(60) as u32 + 1;
        Utm::from_epsg(if lat >= 0.0 { 32600 } else { 32700 } + zone).expect("a zone 1..=60")
    }
    /// Easting, northing in metres.
    pub fn forward(&self, lon: f64, lat: f64) -> (f64, f64) {
        self.tm.forward(lon, lat)
    }
    pub fn inverse(&self, e: f64, n: f64) -> (f64, f64) {
        self.tm.inverse(e, n)
    }
    pub fn name(&self) -> String {
        format!("UTM zone {}{} (EPSG:{})", self.zone, if self.north { "N" } else { "S" }, self.epsg)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A remote file read by range requests, cached on disk
// ---------------------------------------------------------------------------------------------------------------

/// `Read + Seek` over a remote file: bytes come from ranges already held (loaded from the cache folder at open),
/// else from an HTTP range request through [`Net::range`] (retries, statistics, `--offline`), and every range read
/// is kept as `o<start>_n<len>.bin` in the cache folder. Ranges never overlap.
pub struct RemoteFile<'n, 'a> {
    net: &'n Net<'a>,
    cache: &'n Cache,
    step: &'static str,
    url: String,
    dir: PathBuf,
    segs: BTreeMap<u64, Vec<u8>>,
    pos: u64,
    /// The file length, once a read reached the end.
    len: Option<u64>,
    /// The first network or cache failure (kept so that a cancellation surfaces as itself through the decoder).
    pub failure: Option<AreaError>,
    /// Bytes fetched from the network, and ranges loaded from the cache.
    pub fetched_bytes: u64,
    pub cached_ranges: u64,
    pub requests: u64,
}

impl<'n, 'a> RemoteFile<'n, 'a> {
    pub fn open(net: &'n Net<'a>, cache: &'n Cache, step: &'static str, url: &str, dir: PathBuf) -> RemoteFile<'n, 'a> {
        let mut f = RemoteFile {
            net,
            cache,
            step,
            url: url.to_string(),
            dir,
            segs: BTreeMap::new(),
            pos: 0,
            len: None,
            failure: None,
            fetched_bytes: 0,
            cached_ranges: 0,
            requests: 0,
        };
        let mut found: Vec<(u64, bool, PathBuf)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&f.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                // `o<start>_n<len>.bin`, or `o<start>_n<len>_end.bin` for the range that reached the end of the file.
                let Some(stem) = name.strip_suffix(".bin") else { continue };
                let (stem, at_end) = match stem.strip_suffix("_end") {
                    Some(s) => (s, true),
                    None => (stem, false),
                };
                let parsed = stem
                    .strip_prefix('o')
                    .and_then(|s| s.split_once("_n"))
                    .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)));
                if let Some((start, _)) = parsed {
                    found.push((start, at_end, e.path()));
                }
            }
        }
        found.sort();
        for (start, at_end, path) in found {
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let end = start + bytes.len() as u64;
            if bytes.is_empty() && at_end {
                f.len = Some(f.len.map_or(start, |n| n.min(start)));
                continue;
            }
            if bytes.is_empty() || f.gaps(start, end) != [(start, end)] {
                continue; // overlaps a range already held (never written by this code): ignore it
            }
            if at_end {
                f.len = Some(end);
            }
            net.imagery_cache_hit(cache, &path);
            f.cached_ranges += 1;
            f.segs.insert(start, bytes);
        }
        f
    }

    /// The parts of `start..end` not held yet.
    fn gaps(&self, start: u64, end: u64) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut cur = start;
        let before = self.segs.range(..start).next_back().map(|(s, b)| (*s, *s + b.len() as u64));
        for (s, e) in before.into_iter().chain(self.segs.range(start..end).map(|(s, b)| (*s, *s + b.len() as u64))) {
            if e <= cur {
                continue;
            }
            if s > cur {
                out.push((cur, s.min(end)));
            }
            cur = cur.max(e);
            if cur >= end {
                break;
            }
        }
        if cur < end {
            out.push((cur, end));
        }
        out
    }

    /// Make sure `start..start + len` is held (fetching only what is missing; stops at the end of the file).
    pub fn ensure(&mut self, start: u64, len: u64) -> Result<(), AreaError> {
        let mut end = start.saturating_add(len);
        if let Some(n) = self.len {
            end = end.min(n);
        }
        for (a, b) in self.gaps(start, end) {
            let bytes = self.net.range(self.step, &self.url, a, b - a)?;
            self.requests += 1;
            self.fetched_bytes += bytes.len() as u64;
            if (bytes.len() as u64) < b - a {
                self.len = Some(a + bytes.len() as u64);
            }
            if bytes.is_empty() {
                // Past the end: remember where the end is.
                write_bytes(self.step, &self.dir.join(format!("o{a}_n0_end.bin")), &[])?;
                break;
            }
            let short = (bytes.len() as u64) < b - a;
            let path = self.dir.join(format!("o{a}_n{}{}.bin", bytes.len(), if short { "_end" } else { "" }));
            write_bytes(self.step, &path, &bytes)?;
            self.net.imagery_cache_write(self.cache, &path);
            self.segs.insert(a, bytes);
            if short {
                break;
            }
        }
        Ok(())
    }

    fn held_at(&self, pos: u64) -> Option<(u64, &[u8])> {
        self.segs.range(..=pos).next_back().filter(|(s, b)| pos < **s + b.len() as u64).map(|(s, b)| (*s, b.as_slice()))
    }

    fn fail(&mut self, e: AreaError) -> std::io::Error {
        let io = std::io::Error::other(e.to_string());
        self.failure.get_or_insert(e);
        io
    }
}

impl Read for RemoteFile<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || self.len.is_some_and(|n| self.pos >= n) {
            return Ok(0);
        }
        if self.held_at(self.pos).is_none() {
            let next = self.segs.range(self.pos..).next().map(|(s, _)| *s);
            let want = READAHEAD.max(buf.len() as u64).min(next.map_or(u64::MAX, |n| n - self.pos));
            if let Err(e) = self.ensure(self.pos, want) {
                return Err(self.fail(e));
            }
        }
        let pos = self.pos;
        match self.held_at(pos) {
            Some((s, bytes)) => {
                let off = (pos - s) as usize;
                let n = buf.len().min(bytes.len() - off);
                buf[..n].copy_from_slice(&bytes[off..off + n]);
                self.pos += n as u64;
                Ok(n)
            }
            None => Ok(0),
        }
    }
}

impl Seek for RemoteFile<'_, '_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.len.and_then(|n| n.checked_add_signed(d)),
        };
        match target {
            Some(t) => {
                self.pos = t;
                Ok(t)
            }
            None => Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "seek outside the remote file or from an unknown end")),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Reading one asset of a scene
// ---------------------------------------------------------------------------------------------------------------

/// One window of one remote COG and what reading it cost.
struct AssetRead {
    img: GeoImage,
    block: Block,
    requests: u64,
    cached: u64,
    fetched: u64,
}

/// Read the header of `href` and then the window `want(header)` (only the chunks under it, neighbours in the file
/// merged into one request), every range cached under `<cache>/imagery/cog/<scene>/<asset>/`.
fn read_asset(
    net: &Net,
    cache: &Cache,
    scene_id: &str,
    asset: &str,
    href: &str,
    want: &mut dyn FnMut(&GeoImage) -> Result<Window, AreaError>,
) -> Result<AssetRead, AreaError> {
    const READ: &str = "imagery-read";
    let fail = |m: String| AreaError::new(READ, format!("{scene_id} {asset} ({href}): {m}"), "run again; if it persists, narrow --date-range to leave this scene out");
    let mut file = RemoteFile::open(net, cache, READ, href, cache.cog_dir(&safe_name(scene_id), asset));
    // The header first, so that a network failure (or a cancellation) is reported as itself.
    file.ensure(0, READAHEAD)?;
    let mut dec = Decoder::new(file).map_err(|e| fail(format!("cannot read the GeoTIFF: {e}")))?;
    let img = geo_image(&mut dec).map_err(|m| dec.inner().failure.clone().unwrap_or_else(|| fail(m)))?;
    let (c0, c1, r0, r1) = want(&img)?;
    let chunks = chunks_for(&mut dec, &img, c0, c1, r0, r1).map_err(|m| dec.inner().failure.clone().unwrap_or_else(|| fail(m)))?;
    let mut spans: Vec<(u64, u64)> = chunks.iter().map(|(_, o, n)| (*o, *o + *n)).collect();
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (a, b) in spans {
        match merged.last_mut() {
            Some(last) if a <= last.1 + 256 * 1024 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let total: u64 = merged.iter().map(|(a, b)| b - a).sum();
    for (k, (a, b)) in merged.iter().enumerate() {
        net.cancel.check(READ)?;
        ev(net, READ, format!("{scene_id} {asset}: {} chunk(s), {:.1} MB", chunks.len(), total as f64 / 1e6), k as u64, merged.len() as u64);
        dec.inner().ensure(*a, b - a)?;
    }
    let block = read_block(&mut dec, &img, c0, c1, r0, r1, 1, &|p| p[0] != 0).map_err(|m| dec.inner().failure.clone().unwrap_or_else(|| fail(m)))?;
    let f = dec.inner();
    Ok(AssetRead { img, block, requests: f.requests, cached: f.cached_ranges, fetched: f.fetched_bytes })
}

// ---------------------------------------------------------------------------------------------------------------
// Making the image for a field
// ---------------------------------------------------------------------------------------------------------------

/// What the image request is.
#[derive(Clone, Debug)]
pub struct ImageryParams {
    /// Scene cloud-cover ceiling, percent.
    pub max_cloud: f64,
    /// Acquisition dates searched (default: the last two years up to today).
    pub date_range: Option<DateRange>,
    /// Scenes in the composite (1 = the single best scene).
    pub scenes: usize,
    /// Output pixel size, millimetres (coarsened when the PNG would pass [`PNG_BUDGET_BYTES`]).
    pub gsd_mm: u32,
}

impl Default for ImageryParams {
    fn default() -> Self {
        ImageryParams { max_cloud: DEFAULT_MAX_CLOUD, date_range: None, scenes: DEFAULT_SCENES, gsd_mm: DEFAULT_GSD_MM }
    }
}

/// What was read of one scene.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneStats {
    pub id: String,
    /// Offset applied to the DNs (see [`BandAsset`]).
    pub offset: f64,
    /// Share of the field's source pixels whose SCL class is clear ([`raster::SCL_CLEAR`]), percent.
    pub clear_pct: f64,
    /// 1st percentile of the red DNs over the clear pixels (a check of the offset: dark water and shadow sit near
    /// 100-400 DN without the +1000 offset, near 1100-1400 with it).
    pub red_dn_p1: u32,
}

/// A finished image and how it was made.
#[derive(Clone, Debug)]
pub struct FieldImage {
    pub imagery: Imagery,
    pub png: Vec<u8>,
    pub json: Vec<u8>,
    pub choice: Choice,
    pub utm: u32,
    pub range: DateRange,
    pub search_cached: bool,
    pub nodata_px: u64,
    pub window_px: (usize, usize),
    pub ranges_fetched: u64,
    pub ranges_cached: u64,
    pub fetched_bytes: u64,
    pub scene_stats: Vec<SceneStats>,
    /// Source pixels by number of clear observations (index = count).
    pub clear_counts: Vec<u64>,
    /// Source pixels with no clear observation (median of every valid one instead).
    pub fallback_px: u64,
    /// The stretch's black and white points, reflectance.
    pub stretch: (f64, f64),
    /// The output pixel size asked for, when the PNG budget made it coarser.
    pub coarsened_from_mm: Option<u32>,
}

impl FieldImage {
    /// Years of the scenes: `2025` or `2025-2026`.
    pub fn years(&self) -> String {
        let ys: Vec<&str> = self.choice.scenes.iter().filter_map(|s| s.datetime.get(..4)).collect();
        match (ys.iter().min(), ys.iter().max()) {
            (Some(a), Some(b)) if a != b => format!("{a}-{b}"),
            (Some(a), _) => (*a).to_string(),
            _ => String::new(),
        }
    }
    /// The licence notice for these scenes.
    pub fn notice(&self) -> String {
        format!("{NOTICE} {}", self.years())
    }
}

fn ev(net: &Net, step: &'static str, detail: impl Into<String>, done: u64, total: u64) {
    net.reporter.event(&Event { step, detail: detail.into(), done, total });
}

fn safe_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' }).collect()
}

/// Points along the edges of the terrain rectangle, as lon/lat.
pub(crate) fn field_ring(frame: &Frame, bounds: RectMm) -> Vec<(f64, f64)> {
    let (x0, y0, x1, y1) =
        (bounds.min.x_mm as f64 / 1000.0, bounds.min.y_mm as f64 / 1000.0, bounds.max.x_mm as f64 / 1000.0, bounds.max.y_mm as f64 / 1000.0);
    let steps = 16;
    let mut pts = Vec::new();
    for k in 0..=steps {
        let t = f64::from(k) / f64::from(steps);
        let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        for (px, py) in [(x, y0), (x, y1), (x0, y), (x1, y)] {
            pts.push(frame.to_lonlat(px, py));
        }
    }
    pts
}

/// Pixels of an output grid over `bounds` at `gsd_mm` (at least 1 each way).
pub(crate) fn grid_size(bounds: RectMm, gsd_mm: u32) -> (u32, u32) {
    let g = i64::from(gsd_mm.max(1));
    let w = u32::try_from(((bounds.width_mm() + g / 2) / g).max(1)).unwrap_or(u32::MAX);
    let h = u32::try_from(((bounds.height_mm() + g / 2) / g).max(1)).unwrap_or(u32::MAX);
    (w, h)
}

/// The smallest pixel size (whole millimetres, at least `gsd_mm`) whose grid over `bounds` fits [`MAX_IMAGERY_PIXELS`].
pub(crate) fn fit_pixels(bounds: RectMm, gsd_mm: u32) -> u32 {
    let mut g = gsd_mm.max(1);
    let area = bounds.width_mm() as f64 * bounds.height_mm() as f64;
    let min = (area / MAX_IMAGERY_PIXELS as f64).sqrt().ceil() as u32;
    g = g.max(min);
    loop {
        let (w, h) = grid_size(bounds, g);
        if u64::from(w) * u64::from(h) <= MAX_IMAGERY_PIXELS {
            return g;
        }
        g += (g / 100).max(1);
    }
}

/// An 8-bit RGB PNG (best compression, adaptive filters).
pub fn encode_png(w: u32, h: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Best);
        enc.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
        let mut wr = enc.write_header().map_err(|e| e.to_string())?;
        wr.write_image_data(rgb).map_err(|e| e.to_string())?;
        wr.finish().map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// `m` metres with up to three decimals and no trailing zeros (`5`, `5.5`, `0.25`).
pub fn metres(mm: u32) -> String {
    let s = format!("{:.3}", f64::from(mm) / 1000.0);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The method sentence of `imagery.json`'s source and the attribution.
fn method_text(n: usize, gsd_mm: u32) -> String {
    let combine = if n >= 2 {
        format!("per-pixel median of {n} scenes, cloud, cloud-shadow, cirrus, snow and dark/shadow pixels masked by the scene classification (SCL)")
    } else {
        "one scene (fewer than 2 qualified for a composite)".to_string()
    };
    format!(
        "{combine}; true colour with one shared {lo}-{hi} % linear stretch, gamma 1/{g}, saturation x{s}; resampled from {src} m to {out} m \
         ({k}, not {out} m data) with a mild unsharp mask (sigma {sig} px, amount {amt})",
        lo = raster::STRETCH_LOW_PCT,
        hi = raster::STRETCH_HIGH_PCT,
        g = raster::GAMMA,
        s = raster::SATURATION,
        src = metres(SOURCE_GSD_MM),
        out = metres(gsd_mm),
        k = Kernel::Lanczos3.name(),
        sig = raster::SHARPEN_SIGMA_PX,
        amt = raster::SHARPEN_AMOUNT,
    )
}

/// Search, choose, read, composite, resample and render the image of a field: `bounds` (the terrain rectangle) in
/// `frame`, whose lon/lat box is `bbox` (west, south, east, north).
pub fn field_image(
    net: &Net,
    cache: &Cache,
    frame: &Frame,
    bounds: RectMm,
    bbox: (f64, f64, f64, f64),
    params: &ImageryParams,
    today: &str,
) -> Result<FieldImage, AreaError> {
    let range = params.date_range.clone().unwrap_or_else(|| DateRange::last_years(today, 2));
    if !(params.max_cloud.is_finite() && (0.0..=100.0).contains(&params.max_cloud)) {
        return Err(AreaError::usage(format!("--max-cloud {} is not a percentage", params.max_cloud), "use a value from 0 to 100, e.g. --max-cloud 10"));
    }
    if !(1..=MAX_SCENES).contains(&params.scenes) {
        return Err(AreaError::usage(format!("--scenes {} is out of range", params.scenes), format!("use 1 (single best scene) to {MAX_SCENES}, e.g. --scenes 5")));
    }
    if params.gsd_mm < 1_000 || params.gsd_mm > 100_000 {
        return Err(AreaError::usage(format!("--gsd-m {} is out of range for Sentinel-2", metres(params.gsd_mm)), "use 1 to 100 m, e.g. --gsd-m 5 (the bands are 10 m)"));
    }
    // ---- search and choose ----
    ev(net, "imagery-search", format!("Sentinel-2 L2A scenes {} to {}", range.start, range.end), 0, 1);
    net.cancel.check("imagery-search")?;
    let (doc, search_cached) = net.stac_search(cache, &search_body(bbox, &range))?;
    let (scenes, skipped) = parse_scenes(&doc);
    if skipped > 0 {
        net.reporter.note(&format!("  imagery: {skipped} search result(s) without usable red/green/blue/scl assets were skipped"));
    }
    let field = field_ring(frame, bounds);
    let choice = choose_scenes(&scenes, &field, params.max_cloud, &range, params.scenes)?;
    let first = &choice.scenes[0];
    ev(
        net,
        "imagery-search",
        format!(
            "{} scene(s) of {} ({} qualifying in the group; {} of {} scenes cover the field): {}",
            choice.scenes.len(),
            first.group(),
            choice.group_size,
            choice.covering,
            choice.candidates,
            choice.scenes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")
        ),
        1,
        1,
    );

    // ---- read the bands and the scene classification of every scene on one source grid ----
    const READ: &str = "imagery-read";
    let mut reference: Option<(GeoImage, Window, Utm)> = None;
    let mut layers: Vec<SceneLayer> = Vec::new();
    let mut scene_stats = Vec::new();
    let (mut ranges_fetched, mut ranges_cached, mut fetched_bytes) = (0u64, 0u64, 0u64);
    for (si, scene) in choice.scenes.iter().enumerate() {
        let mut bands: Vec<Block> = Vec::new();
        for (bi, band) in scene.bands.iter().enumerate() {
            let mut want = |img: &GeoImage| -> Result<Window, AreaError> {
                if let Some((g, win, _)) = &reference {
                    return if img.same_grid(g) {
                        Ok(*win)
                    } else {
                        Err(AreaError::new(READ, format!("{}: band {} is not on the pixel grid of the other scenes", scene.id, BAND_ASSETS[bi]), "narrow --date-range to leave this scene out, and report this"))
                    };
                }
                let epsg = match (scene.epsg, img.epsg) {
                    (Some(a), Some(b)) if a != b => {
                        return Err(AreaError::new(READ, format!("{}: the search says EPSG:{a} but the file says EPSG:{b}", scene.id), "narrow --date-range to leave this scene out, and report this mismatch"));
                    }
                    (Some(a), _) => a,
                    (None, Some(b)) => b,
                    (None, None) => {
                        return Err(AreaError::new(READ, format!("{}: neither the search nor the file names the projection", scene.id), "narrow --date-range to leave this scene out"));
                    }
                };
                let utm = Utm::from_epsg(epsg)
                    .ok_or_else(|| AreaError::new(READ, format!("{}: projection EPSG:{epsg} is not a WGS84 UTM zone", scene.id), "narrow --date-range to leave this scene out"))?;
                let (w, h) = grid_size(bounds, SOURCE_GSD_MM);
                let crs = Crs::Utm(Box::new(utm.clone()));
                let map = PixelMap::new(bounds, w, h, frame, &|lon, lat| img.position(&crs, lon, lat));
                let (win, clipped) = map.source_window(img.width, img.height, WINDOW_MARGIN);
                if clipped || win.1 <= win.0 || win.3 <= win.2 {
                    return Err(AreaError::new(
                        READ,
                        format!("{}: the field reaches past the edge of the scene's raster ({})", scene.id, utm.name()),
                        "narrow --date-range to scenes of a neighbouring tile that holds the field",
                    ));
                }
                reference = Some((img.clone(), win, utm));
                Ok(win)
            };
            let r = read_asset(net, cache, &scene.id, BAND_ASSETS[bi], &band.href, &mut want)?;
            if r.img.samples != raster::Samples::Gray16 {
                return Err(AreaError::new(READ, format!("{} {}: the band is {}, 16-bit reflectance was expected", scene.id, BAND_ASSETS[bi], r.img.samples.describe()), "report this"));
            }
            ranges_fetched += r.requests;
            ranges_cached += r.cached;
            fetched_bytes += r.fetched;
            bands.push(r.block);
        }
        let (g, (c0, c1, r0, r1), _) = reference.clone().expect("set by the first band");
        // The SCL window covering the same ground.
        let (x0, x1) = (g.left + c0 as f64 * g.dx, g.left + c1 as f64 * g.dx);
        let (y0, y1) = (g.top - r0 as f64 * g.dy, g.top - r1 as f64 * g.dy);
        let mut scl_img: Option<GeoImage> = None;
        let mut want_scl = |s: &GeoImage| -> Result<Window, AreaError> {
            if s.epsg != g.epsg && s.epsg.is_some() {
                return Err(AreaError::new(READ, format!("{}: the scene classification is in EPSG:{:?}, the bands in EPSG:{:?}", scene.id, s.epsg, g.epsg), "report this"));
            }
            let cl = |v: f64, hi: u32| (v.max(0.0) as usize).min(hi as usize);
            scl_img = Some(s.clone());
            Ok((
                cl(((x0 - s.left) / s.dx).floor(), s.width),
                cl(((x1 - s.left) / s.dx).ceil(), s.width),
                cl(((s.top - y0) / s.dy).floor(), s.height),
                cl(((s.top - y1) / s.dy).ceil(), s.height),
            ))
        };
        let sr = read_asset(net, cache, &scene.id, SCL_ASSET, &scene.scl_href, &mut want_scl)?;
        ranges_fetched += sr.requests;
        ranges_cached += sr.cached;
        fetched_bytes += sr.fetched;
        let s = scl_img.expect("set by the header");
        let (w, h) = (bands[0].w, bands[0].h);
        let mut rgb = vec![f32::NAN; w * h * 3];
        let mut scl = vec![0u8; w * h];
        let mut red_clear: Vec<u32> = Vec::new();
        for r in 0..h {
            let y = g.top - ((r0 + r) as f64 + 0.5) * g.dy;
            let sr_row = ((s.top - y) / s.dy).floor() as i64 - sr.block.r0 as i64;
            for c in 0..w {
                let i = r * w + c;
                let x = g.left + ((c0 + c) as f64 + 0.5) * g.dx;
                let sc = ((x - s.left) / s.dx).floor() as i64 - sr.block.c0 as i64;
                if sc >= 0 && sr_row >= 0 && (sc as usize) < sr.block.w && (sr_row as usize) < sr.block.h {
                    let v = sr.block.data[sr_row as usize * sr.block.w + sc as usize];
                    scl[i] = if v.is_nan() { 0 } else { v as u8 };
                }
                for (b, (blk, asset)) in bands.iter().zip(&scene.bands).enumerate() {
                    let dn = blk.data[i];
                    if dn.is_finite() {
                        rgb[i * 3 + b] = (f64::from(dn) * asset.scale + asset.offset) as f32;
                    }
                }
                if raster::SCL_CLEAR.contains(&scl[i]) && bands[0].data[i].is_finite() {
                    red_clear.push(bands[0].data[i] as u32);
                }
            }
        }
        red_clear.sort_unstable();
        scene_stats.push(SceneStats {
            id: scene.id.clone(),
            offset: scene.bands[0].offset,
            clear_pct: (red_clear.len() as f64 * 1000.0 / (w * h).max(1) as f64).round() / 10.0,
            red_dn_p1: red_clear.get(red_clear.len() / 100).copied().unwrap_or(0),
        });
        layers.push(SceneLayer { rgb, scl });
        ev(net, READ, format!("{}: {} x {} source pixels, {:.1} % clear", scene.id, w, h, scene_stats[si].clear_pct), si as u64 + 1, choice.scenes.len() as u64);
    }
    let (g, (c0, c1, r0, r1), utm) = reference.expect("at least one scene");
    let (sw, sh) = (c1 - c0, r1 - r0);

    // ---- composite ----
    net.cancel.check("imagery-composite")?;
    ev(net, "imagery-composite", format!("median of {} scene(s) over {sw} x {sh} source pixels", layers.len()), 0, 1);
    let comp = raster::composite(&layers, sw * sh);
    drop(layers);
    ev(net, "imagery-composite", format!("{} of {} source pixel(s) without a clear observation", comp.fallback_px, sw * sh), 1, 1);
    let (clear_counts, fallback_px) = (comp.clear_counts, comp.fallback_px);
    let block = Block { c0, r0, k: 1, w: sw, h: sh, channels: 3, data: comp.rgb };

    // ---- resample, render and encode (on a coarser grid if the PNG passes the budget) ----
    let crs = Crs::Utm(Box::new(utm.clone()));
    let mut gsd = fit_pixels(bounds, params.gsd_mm);
    let mut attempts = 0;
    let (width_px, height_px, rgb, png, nodata_px, stretch) = loop {
        net.cancel.check("imagery-resample")?;
        let (w, h) = grid_size(bounds, gsd);
        ev(net, "imagery-resample", format!("{w} x {h} px at {} m ({}) from {}", metres(gsd), Kernel::Lanczos3.name(), utm.name()), 0, 1);
        let map = PixelMap::new(bounds, w, h, frame, &|lon, lat| g.position(&crs, lon, lat));
        let res = raster::resample(&map, &block, Kernel::Lanczos3);
        let total = u64::from(w) * u64::from(h);
        if res.missing * 100 > total {
            return Err(AreaError::new(
                "imagery-resample",
                format!("{} of {total} pixels over the field have no data in the chosen scenes", res.missing),
                "narrow --date-range to scenes that cover the whole field",
            ));
        }
        let (rgb, stretch) = raster::render_true_colour(&res)
            .ok_or_else(|| AreaError::new("imagery-resample", "no pixel of the field has data in the chosen scenes", "narrow --date-range to other scenes"))?;
        let png = encode_png(w, h, &rgb).map_err(|e| AreaError::new("imagery-resample", format!("cannot encode the PNG: {e}"), "report this bug"))?;
        if png.len() > PNG_BUDGET_BYTES && attempts < 8 {
            let factor = (png.len() as f64 / PNG_BUDGET_BYTES as f64).sqrt() * 1.02;
            let next = (((f64::from(gsd) * factor) / 250.0).ceil() * 250.0) as u32;
            let next = fit_pixels(bounds, next.max(gsd + 250));
            net.reporter.note(&format!(
                "  imagery: imagery.png at {} m would be {:.2} MB, over the {:.1} MB budget; making it at {} m instead",
                metres(gsd),
                png.len() as f64 / 1e6,
                PNG_BUDGET_BYTES as f64 / 1e6,
                metres(next)
            ));
            gsd = next;
            attempts += 1;
            continue;
        }
        break (w, h, rgb, png, res.missing, stretch);
    };
    let gsd_mm = u32::try_from((bounds.width_mm() / i64::from(width_px)).max(1)).unwrap_or(gsd);

    // ---- what it is ----
    let ids: Vec<&str> = choice.scenes.iter().map(|s| s.id.as_str()).collect();
    let oldest = choice.scenes.iter().map(Scene::date).min().unwrap_or("");
    let newest = choice.scenes.iter().map(Scene::date).max().unwrap_or("");
    let source = format!(
        "Copernicus Sentinel-2 Level-2A surface reflectance (bands B04, B03, B02 at 10 m) of tile {}, {oldest} to {newest}: {}. \
         Scenes: {}. Cloud Optimized GeoTIFFs from the AWS Open Data registry (sentinel-cogs), found through Element 84 Earth Search",
        first.group(),
        method_text(ids.len(), gsd_mm),
        ids.join(", ")
    );
    let scene_id = if ids.len() == 1 { ids[0].to_string() } else { format!("median of {}: {}", ids.len(), ids.join(", ")) };
    let cloud = choice.scenes.iter().map(|s| s.cloud_pct).fold(0.0, f64::max);
    let meta = ImageryMeta { source, scene_id, acquired: newest.to_string(), cloud_cover_pct: cloud.round().clamp(0.0, 100.0) as u32, gsd_mm };
    let imagery = Imagery { bounds, width_px, height_px, rgb, meta };
    imagery
        .validate(bounds)
        .map_err(|e| AreaError::new("imagery-resample", format!("the image is invalid: {e}"), "report this bug with the pack"))?;
    let json = to_canonical_bytes(&imagery.info()).map_err(|e| AreaError::new("imagery-resample", format!("cannot write imagery.json: {e}"), "report this bug"))?;
    ev(net, "imagery-resample", format!("imagery.png {:.2} MB at {} m", png.len() as f64 / 1e6, metres(gsd_mm)), 1, 1);
    Ok(FieldImage {
        imagery,
        png,
        json,
        utm: utm.epsg,
        range,
        search_cached,
        nodata_px,
        window_px: (sw, sh),
        ranges_fetched,
        ranges_cached,
        fetched_bytes,
        scene_stats,
        clear_counts,
        fallback_px,
        stretch,
        coarsened_from_mm: (gsd_mm != params.gsd_mm).then_some(params.gsd_mm),
        choice,
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Adding the image to a pack
// ---------------------------------------------------------------------------------------------------------------

/// `gor-area imagery`: which pack, which cache, what to look for.
#[derive(Clone, Debug)]
pub struct AddOptions {
    pub pack: PathBuf,
    pub cache_dir: PathBuf,
    pub params: ImageryParams,
    /// Summary JSON to update; `None` = `<pack parent>/<id>.summary.json` when that file exists.
    pub summary: Option<PathBuf>,
    /// Retrieval date (default today, UTC).
    pub retrieved: Option<String>,
}

#[derive(Debug)]
pub struct AddOutcome {
    pub pack_dir: PathBuf,
    pub content_hash: String,
    pub meta: ImageryMeta,
    pub width_px: u32,
    pub height_px: u32,
    pub png_bytes: usize,
    /// The summary file updated, if any.
    pub summary_path: Option<PathBuf>,
    /// The summary's `imagery` block.
    pub summary_block: Value,
    pub stats: NetStats,
}

/// The `ATTRIBUTION.md` section for an image.
pub fn attribution_section(img: &FieldImage, retrieved: &str) -> String {
    let m = &img.imagery.meta;
    let first = &img.choice.scenes[0];
    let scenes: String = img
        .choice
        .scenes
        .iter()
        .zip(&img.scene_stats)
        .map(|(s, st)| {
            format!(
                "  - `{}`, acquired {} UTC; scene cloud cover {:.2} % as reported by the provider; {:.1} % of the field clear in its scene classification\n",
                s.id, s.datetime, s.cloud_pct, st.clear_pct
            )
        })
        .collect();
    let offsets: Vec<String> = img.choice.scenes.iter().map(|s| format!("{}", s.bands[0].offset)).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let total: u64 = img.clear_counts.iter().sum();
    let n = img.choice.scenes.len();
    let combine = if n >= 2 {
        format!(
            "Composite: for every 10 m pixel and band, the median of the scenes whose scene classification there is\n   \
             vegetation, not vegetated, water or unclassified (SCL 4-7); saturated (1), dark area / shadow (2), cloud shadow (3),\n   \
             cloud (8, 9), thin cirrus (10) and snow (11) pixels were left out. {} of {} source pixels were clear in no scene\n   \
             and took the median of every scene with data there instead.",
            img.fallback_px, total
        )
    } else {
        "Composite: none; fewer than 2 scenes qualified, so the single best scene is shown as it is.".to_string()
    };
    let coarser = match img.coarsened_from_mm {
        Some(asked) => format!(" ({} m was asked for; the grid was made coarser to keep the PNG within {:.0} MB)", metres(asked), PNG_BUDGET_BYTES as f64 / 1e6),
        None => String::new(),
    };
    format!(
        "{ATTRIBUTION_HEADING}

{notice}.

- Scenes ({n}, MGRS tile {tile}{orbit}, all within {start} to {end}):
{scenes}- Product: Copernicus Sentinel-2 Level-2A surface reflectance, bands B04 (red), B03 (green) and B02 (blue) at 10 m
  (reflectance = DN x {scale} + offset, offset {offsets} as stated per scene) and the 20 m scene classification (SCL).
- Source: Cloud Optimized GeoTIFFs of the AWS Open Data registry \"Sentinel-2 Cloud-Optimized GeoTIFFs\"
  (<https://registry.opendata.aws/sentinel-2-l2a-cogs/>), e.g. <{href}>, found through the Element 84 Earth Search
  STAC API (<https://earth-search.aws.element84.com/v1>, collection `{COLLECTION}`); read on {retrieved}.
- Licence: Copernicus Sentinel data are free, full and open (Legal Notice on the use of Copernicus Sentinel
  Data and Service Information); modified data carry the notice \"{NOTICE} [year]\" given above. Nothing
  here is endorsed by the European Union, ESA or the data distributors.

How the image was made (`imagery.png`, `imagery.json`; display only, not part of the simulation):

1. Reading: only the header and the tiles under the field of each band were read, by HTTP range requests.
2. {combine}
3. Grid: every pixel of the output grid (the terrain rectangle at {gsd} m{coarser}, {w} x {h} pixels, north row
   first) was mapped from the local frame to longitude/latitude and on to the tile's UTM zone (EPSG:{epsg}) and
   interpolated from the composite with a Lanczos-3 kernel (bilinear next to missing data). The bands are 10 m data:
   the {gsd} m grid is resampled from them for display and holds no finer detail.
4. Colour: one linear stretch for all three bands together (so the colour balance of the reflectances is kept), from
   the {lo} % to the {hi} % point of the field's red, green and blue reflectances ({lo_v:.4} to {hi_v:.4}), then
   gamma 1/{gamma}, saturation x{sat} about the luma, and an unsharp mask on the luma (Gaussian sigma {sig} output
   pixels, amount {amt}). These are global tone curves and an edge contrast filter: nothing was painted in.

The image shows the ground as captured between {oldest} and {acquired}: buildings, roads and vegetation in it may
differ from today and from the OpenStreetMap content of the pack.
",
        notice = img.notice(),
        tile = first.tile,
        orbit = first.orbit.map_or_else(String::new, |o| format!(", relative orbit {o}")),
        start = img.range.start,
        end = img.range.end,
        scale = first.bands[0].scale,
        offsets = offsets.join(" / "),
        href = first.bands[0].href,
        gsd = metres(m.gsd_mm),
        w = img.imagery.width_px,
        h = img.imagery.height_px,
        epsg = img.utm,
        lo = raster::STRETCH_LOW_PCT,
        hi = raster::STRETCH_HIGH_PCT,
        lo_v = img.stretch.0,
        hi_v = img.stretch.1,
        gamma = raster::GAMMA,
        sat = raster::SATURATION,
        sig = raster::SHARPEN_SIGMA_PX,
        amt = raster::SHARPEN_AMOUNT,
        oldest = img.choice.scenes.iter().map(Scene::date).min().unwrap_or(""),
        acquired = m.acquired,
    )
}

/// `text` with its imagery section (from one of [`IMAGERY_HEADINGS`] to the end) replaced by `section`.
pub fn with_section(text: &str, section: &str) -> String {
    let cut = IMAGERY_HEADINGS.iter().filter_map(|h| text.find(h)).min();
    let base = match cut {
        Some(i) => &text[..i],
        None => text,
    };
    format!("{}\n\n{section}", base.trim_end())
}

/// `geo_source.attribution` with its imagery line (the Copernicus notice or a user credit) replaced by `line`.
pub(crate) fn with_notice(attribution: &str, line: &str) -> String {
    let mut lines: Vec<&str> =
        attribution.lines().filter(|l| !l.starts_with(NOTICE) && !l.starts_with(crate::userimagery::NOTICE_PREFIX)).collect();
    lines.push(line);
    lines.join("\n")
}

/// The manifest description with its imagery sentence replaced by `sentence` (which starts with a space).
pub(crate) fn with_description(desc: &str, sentence: &str) -> String {
    let cut = DESCRIPTION_MARKS.iter().filter_map(|m| desc.find(m)).min();
    let base = match cut {
        Some(i) => &desc[..i],
        None => desc,
    };
    format!("{}{sentence}", base.trim_end())
}

/// The description sentence of a Sentinel-2 image.
pub fn description_sentence(img: &FieldImage) -> String {
    let n = img.choice.scenes.len();
    let oldest = img.choice.scenes.iter().map(Scene::date).min().unwrap_or("");
    let what = if n >= 2 { format!("a cloud-masked median of {n} scenes, {oldest} to {}", img.imagery.meta.acquired) } else { format!("acquired {}", img.imagery.meta.acquired) };
    format!(" A Copernicus Sentinel-2 true-colour satellite image ({what}; 10 m data shown at {} m) is included for display.", metres(img.imagery.meta.gsd_mm))
}

/// The summary's `imagery` block.
pub fn summary_block(img: &FieldImage, retrieved: &str, params: &ImageryParams) -> Value {
    let first = &img.choice.scenes[0];
    json!({
        "kind": "sentinel-2-composite",
        "source": img.imagery.meta.source,
        "scene_id": img.imagery.meta.scene_id,
        "acquired": img.imagery.meta.acquired,
        "cloud_cover_pct": img.imagery.meta.cloud_cover_pct,
        "scenes": img.choice.scenes.iter().zip(&img.scene_stats).map(|(s, st)| json!({
            "id": s.id,
            "datetime": s.datetime,
            "cloud_cover_pct": (s.cloud_pct * 1000.0).round() / 1000.0,
            "red_href": s.bands[0].href,
            "scl_href": s.scl_href,
            "scale": s.bands[0].scale,
            "offset": st.offset,
            "clear_pct": st.clear_pct,
            "red_dn_p1": st.red_dn_p1,
        })).collect::<Vec<_>>(),
        "tile": first.tile,
        "relative_orbit": first.orbit,
        "epsg": img.utm,
        "stac_collection": COLLECTION,
        "date_range": [img.range.start, img.range.end],
        "max_cloud_pct": params.max_cloud,
        "scenes_asked": params.scenes,
        "candidates": img.choice.candidates,
        "covering_field": img.choice.covering,
        "qualifying": img.choice.qualifying,
        "group_qualifying": img.choice.group_size,
        "growing_season": img.choice.growing_season,
        "rule": CHOICE_RULE,
        "method": {
            "bands": "B04 red, B03 green, B02 blue (10 m surface reflectance); SCL scene classification (20 m)",
            "composite": if img.choice.scenes.len() >= 2 { "per-pixel, per-band median of the scenes whose SCL class is 4-7 (vegetation, not vegetated, water, unclassified); none clear: median of every scene" } else { "single scene" },
            "scl_clear_classes": raster::SCL_CLEAR,
            "stretch_percentiles": [raster::STRETCH_LOW_PCT, raster::STRETCH_HIGH_PCT],
            "stretch_reflectance": [(img.stretch.0 * 1e4).round() / 1e4, (img.stretch.1 * 1e4).round() / 1e4],
            "gamma": raster::GAMMA,
            "saturation": raster::SATURATION,
            "unsharp_sigma_px": raster::SHARPEN_SIGMA_PX,
            "unsharp_amount": raster::SHARPEN_AMOUNT,
            "resampling": "inverse mapping per output pixel (local transverse Mercator -> lon/lat -> scene UTM zone), Lanczos-3 (bilinear next to missing data), from 10 m",
        },
        "clear_observations_px": img.clear_counts,
        "no_clear_observation_px": img.fallback_px,
        "width_px": img.imagery.width_px,
        "height_px": img.imagery.height_px,
        "gsd_m": f64::from(img.imagery.meta.gsd_mm) / 1000.0,
        "source_gsd_m": f64::from(SOURCE_GSD_MM) / 1000.0,
        "gsd_asked_m": img.coarsened_from_mm.map(|g| f64::from(g) / 1000.0),
        "png_bytes": img.png.len(),
        "json_bytes": img.json.len(),
        "nodata_px": img.nodata_px,
        "source_window_px": [img.window_px.0, img.window_px.1],
        "downloaded_bytes": img.fetched_bytes,
        "retrieved": retrieved,
        "attribution": img.notice(),
    })
}

/// A real-terrain pack opened for an imagery change.
pub(crate) struct OpenedPack {
    pub manifest: gor_core::pack::ExerciseManifest,
    pub geo: GeoSource,
    pub frame: Frame,
    pub bounds: RectMm,
}

/// Open and verify a real-terrain pack built by gor-area.
pub(crate) fn open_pack(pack_dir: &Path) -> Result<OpenedPack, AreaError> {
    const STEP: &str = "imagery-pack";
    let fail = |e: gor_core::pack::PackError| {
        AreaError::new(STEP, format!("the pack does not verify: {e}"), "rebuild the pack (gor-area build) before adding imagery; nothing was changed")
    };
    let pack = gor_exercise::ExercisePack::open(pack_dir).map_err(fail)?;
    pack.verify().map_err(fail)?;
    let world = pack.load_world().map_err(fail)?;
    let m = pack.manifest().clone();
    let not_real = || AreaError::new(STEP, format!("{} is not a real-terrain pack with a geographic source", pack_dir.display()), "imagery can only be added to a pack built by gor-area");
    if m.kind != ExerciseKind::RealTerrain {
        return Err(not_real());
    }
    let geo = m.geo_source.clone().ok_or_else(not_real)?;
    let frame = Frame::new(geo.origin_lon_e7, geo.origin_lat_e7);
    if !m.frame.contains(&frame.proj_string()) {
        return Err(AreaError::new(
            STEP,
            format!("the pack's frame is not the gor-area transverse Mercator frame at its origin ({})", frame.proj_string()),
            "rebuild the pack with gor-area build",
        ));
    }
    let bounds = world.terrain.bounds().ok_or_else(not_real)?;
    Ok(OpenedPack { manifest: m, geo, frame, bounds })
}

/// The new imagery files and texts of a pack.
pub(crate) struct Install {
    pub png: Vec<u8>,
    pub json: Vec<u8>,
    /// The `ATTRIBUTION.md` imagery section.
    pub section: String,
    /// The description sentence (starts with a space).
    pub sentence: String,
    /// The imagery line of `geo_source.attribution`.
    pub notice: String,
    /// What the event says was added.
    pub label: String,
}

/// Write the image into the pack (manifest assets, content hash, description, `geo_source.attribution`,
/// `ATTRIBUTION.md`), verified in a staging folder and swapped in; then update the summary. Returns the content
/// hash and the summary path.
pub(crate) fn install(net: &Net, pack_dir: &Path, p: &OpenedPack, inst: &Install, summary: Option<&Path>, block: &Value) -> Result<(String, Option<PathBuf>), AreaError> {
    const STEP: &str = "imagery-pack";
    net.cancel.check("write")?;
    let m = &p.manifest;
    let manifest_value: Value = std::fs::read(pack_dir.join("manifest.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| AreaError::new(STEP, "manifest.json cannot be read again", "check the pack folder"))?;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for a in &m.assets {
        let full = a.path.split('/').fold(pack_dir.to_path_buf(), |p, part| p.join(part));
        let bytes = std::fs::read(&full).map_err(|e| AreaError::io(STEP, "cannot read", &full, &e))?;
        files.insert(a.path.clone(), bytes);
    }
    files.insert(IMAGERY_PNG_ASSET_PATH.into(), inst.png.clone());
    files.insert(IMAGERY_JSON_ASSET_PATH.into(), inst.json.clone());
    let attribution = files.get("ATTRIBUTION.md").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    files.insert("ATTRIBUTION.md".into(), with_section(&attribution, &inst.section).into_bytes());
    let mut assets: Vec<AssetEntry> =
        files.iter().map(|(path, b)| AssetEntry { path: path.clone(), bytes: b.len() as u64, sha256: sha256_hex(b) }).collect();
    assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let hash = content_hash(&assets);
    let mut mv = manifest_value;
    mv["assets"] = json!(assets.iter().map(|a| json!({"path": a.path, "bytes": a.bytes, "sha256": a.sha256})).collect::<Vec<_>>());
    mv["content_hash"] = json!(hash);
    mv["description"] = json!(with_description(&m.description, &inst.sentence));
    mv["geo_source"]["attribution"] = json!(with_notice(&p.geo.attribution, &inst.notice));
    files.insert("manifest.json".into(), stable_json(&mv, true));
    let pack_files = files.len();
    let pack_bytes: usize = files.values().map(Vec::len).sum();
    pack::write_atomic(&files, pack_dir, true, net.cancel, &mut |step| {
        ev(net, if step == "write" { "write" } else { "verify" }, if step == "write" { "writing the pack" } else { "verifying the pack" }, 0, 1);
    })?;
    ev(net, "verify", format!("imagery {} added, content hash {}", inst.label, &hash[..12]), 1, 1);
    let summary_path = match summary {
        Some(p) => Some(p.to_path_buf()),
        None => {
            let parent = pack_dir.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            Some(parent.join(format!("{}.summary.json", m.exercise_id))).filter(|p| p.exists())
        }
    };
    if let Some(sp) = &summary_path {
        update_summary(sp, &hash, block, pack_files, pack_bytes)?;
    }
    Ok((hash, summary_path))
}

/// Add (or replace) the Sentinel-2 image of an existing real-terrain pack: the pack is verified first, the image
/// made, the manifest (assets, content hash, description, `geo_source.attribution`) and `ATTRIBUTION.md` rewritten,
/// the new pack verified in a staging folder and swapped in, then the summary updated.
pub fn add_to_pack(opts: &AddOptions, net: &Net) -> Result<AddOutcome, AreaError> {
    const STEP: &str = "imagery-pack";
    let pack_dir = &opts.pack;
    let p = open_pack(pack_dir)?;
    let bbox = (p.geo.west_e7 as f64 / 1e7, p.geo.south_e7 as f64 / 1e7, p.geo.east_e7 as f64 / 1e7, p.geo.north_e7 as f64 / 1e7);
    let cache = Cache::new(&opts.cache_dir);
    if !net.offline {
        std::fs::create_dir_all(&opts.cache_dir).map_err(|e| AreaError::io(STEP, "cannot create the cache folder", &opts.cache_dir, &e))?;
    }
    let today = crate::error::today_iso();
    let retrieved = opts.retrieved.clone().unwrap_or_else(|| today.clone());
    let img = field_image(net, &cache, &p.frame, p.bounds, bbox, &opts.params, &today)?;
    let block = summary_block(&img, &retrieved, &opts.params);
    let inst = Install {
        png: img.png.clone(),
        json: img.json.clone(),
        section: attribution_section(&img, &retrieved),
        sentence: description_sentence(&img),
        notice: img.notice(),
        label: format!("{} scene(s) of {}", img.choice.scenes.len(), img.choice.scenes[0].group()),
    };
    let (hash, summary_path) = install(net, pack_dir, &p, &inst, opts.summary.as_deref(), &block)?;
    net.finish_cache(&cache);
    Ok(AddOutcome {
        pack_dir: pack_dir.clone(),
        content_hash: hash,
        meta: img.imagery.meta.clone(),
        width_px: img.imagery.width_px,
        height_px: img.imagery.height_px,
        png_bytes: img.png.len(),
        summary_path,
        summary_block: block,
        stats: net.stats(),
    })
}

/// Set the summary's `imagery` block and `content_hash` (and `pack_files` / `pack_bytes` when it has them).
pub fn update_summary(path: &Path, hash: &str, block: &Value, pack_files: usize, pack_bytes: usize) -> Result<(), AreaError> {
    const STEP: &str = "imagery-pack";
    let bytes = std::fs::read(path).map_err(|e| AreaError::io(STEP, "cannot read the summary", path, &e))?;
    let mut v: Value = serde_json::from_slice(&bytes).map_err(|e| {
        AreaError::new(STEP, format!("the summary {} is not JSON: {e}", path.display()), "pass --summary with the right file; the pack itself was updated")
    })?;
    let Some(o) = v.as_object_mut() else {
        return Err(AreaError::new(STEP, format!("the summary {} is not a JSON object", path.display()), "pass --summary with the right file; the pack itself was updated"));
    };
    o.insert("imagery".into(), block.clone());
    o.insert("content_hash".into(), json!(hash));
    if o.contains_key("pack_files") {
        o.insert("pack_files".into(), json!(pack_files));
    }
    if o.contains_key("pack_bytes") {
        o.insert("pack_bytes".into(), json!(pack_bytes));
    }
    write_bytes(STEP, path, &stable_json(&v, true))
}

/// Synthetic inputs for tests (no network): GeoTIFFs laid out like Sentinel-2 band, SCL and true-colour files or
/// user imagery, and STAC items.
pub mod testing {
    use super::*;
    use tiff::encoder::compression::DeflateLevel;
    use tiff::encoder::{Compression, TiffEncoder, colortype};
    use tiff::tags::{Predictor, Tag};

    /// A synthetic image file and its grid (area convention, `px` map units per pixel).
    pub struct SyntheticCog {
        pub bytes: Vec<u8>,
        pub left: f64,
        pub top: f64,
        pub width: u32,
        pub height: u32,
        pub px: f64,
    }

    impl SyntheticCog {
        /// The source pixel holding map position `(e, n)`.
        pub fn pixel_of(&self, e: f64, n: f64) -> (u32, u32) {
            (((e - self.left) / self.px).floor() as u32, ((self.top - n) / self.px).floor() as u32)
        }
        /// Map position of the centre of source pixel `(c, r)`.
        pub fn centre_of(&self, c: u32, r: u32) -> (f64, f64) {
            (self.left + (f64::from(c) + 0.5) * self.px, self.top - (f64::from(r) + 0.5) * self.px)
        }
    }

    /// The colour of each pixel of a synthetic file.
    pub enum Paint<'a> {
        Rgb8(&'a dyn Fn(u32, u32) -> [u8; 3]),
        Rgba8(&'a dyn Fn(u32, u32) -> [u8; 4]),
        Gray8(&'a dyn Fn(u32, u32) -> u8),
        Gray16(&'a dyn Fn(u32, u32) -> u16),
    }

    /// A GeoTIFF in `crs` with `px` map units per pixel covering the local rectangle `field` (x0, y0, x1, y1
    /// metres in `frame`) plus `margin` map units, the grid snapped to whole pixels; DEFLATE with the horizontal
    /// predictor in 16-row strips (real Sentinel-2 files use 1024 px tiles; the reader handles both).
    pub fn geotiff(frame: &Frame, field: (f64, f64, f64, f64), crs: &Crs, px: f64, margin: f64, paint: Paint) -> SyntheticCog {
        let (mut emin, mut emax, mut nmin, mut nmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..=16 {
            let t = f64::from(k) / 16.0;
            let (x, y) = (field.0 + (field.2 - field.0) * t, field.1 + (field.3 - field.1) * t);
            for (qx, qy) in [(x, field.1), (x, field.3), (field.0, y), (field.2, y)] {
                let (lon, lat) = frame.to_lonlat(qx, qy);
                let (e, n) = crs.forward(lon, lat);
                emin = emin.min(e);
                emax = emax.max(e);
                nmin = nmin.min(n);
                nmax = nmax.max(n);
            }
        }
        let left = ((emin - margin) / px).floor() * px;
        let top = ((nmax + margin) / px).ceil() * px;
        let width = ((emax + margin - left) / px).ceil() as u32;
        let height = ((top - (nmin - margin)) / px).ceil() as u32;
        let code = u16::try_from(crs.epsg()).expect("EPSG fits a GeoKey");
        let keys: Vec<u16> = match crs {
            Crs::Wgs84 => vec![1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 1, 2048, 0, 1, code],
            _ => vec![1, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, code],
        };
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut enc = TiffEncoder::new(&mut buf)
                .expect("encoder")
                .with_compression(Compression::Deflate(DeflateLevel::Fast))
                .with_predictor(Predictor::Horizontal);
            macro_rules! put {
                ($ct:ty, $data:expr) => {{
                    let mut img = enc.new_image::<$ct>(width, height).expect("image");
                    img.rows_per_strip(16).expect("strips");
                    img.encoder().write_tag(Tag::ModelPixelScaleTag, &[px, px, 0.0][..]).expect("scale");
                    img.encoder().write_tag(Tag::ModelTiepointTag, &[0.0f64, 0.0, 0.0, left, top, 0.0][..]).expect("tiepoint");
                    img.encoder().write_tag(Tag::GeoKeyDirectoryTag, &keys[..]).expect("geokeys");
                    img.write_data(&$data).expect("data");
                }};
            }
            let cells = || (0..height).flat_map(move |r| (0..width).map(move |c| (c, r)));
            match paint {
                Paint::Rgb8(f) => put!(colortype::RGB8, cells().flat_map(|(c, r)| f(c, r)).collect::<Vec<u8>>()),
                Paint::Rgba8(f) => put!(colortype::RGBA8, cells().flat_map(|(c, r)| f(c, r)).collect::<Vec<u8>>()),
                Paint::Gray8(f) => put!(colortype::Gray8, cells().map(|(c, r)| f(c, r)).collect::<Vec<u8>>()),
                Paint::Gray16(f) => put!(colortype::Gray16, cells().map(|(c, r)| f(c, r)).collect::<Vec<u16>>()),
            }
        }
        SyntheticCog { bytes: buf.into_inner(), left, top, width, height, px }
    }

    /// An 8-bit RGB GeoTIFF in UTM `epsg` with 10 m pixels (see [`geotiff`]).
    pub fn utm_cog(frame: &Frame, field: (f64, f64, f64, f64), epsg: u32, margin_m: f64, paint: &dyn Fn(u32, u32) -> [u8; 3]) -> SyntheticCog {
        geotiff(frame, field, &Crs::Utm(Box::new(Utm::from_epsg(epsg).expect("a UTM zone"))), 10.0, margin_m, Paint::Rgb8(paint))
    }

    /// A 16-bit reflectance band in UTM `epsg` with 10 m pixels (see [`geotiff`]).
    pub fn band_cog(frame: &Frame, field: (f64, f64, f64, f64), epsg: u32, margin_m: f64, paint: &dyn Fn(u32, u32) -> u16) -> SyntheticCog {
        geotiff(frame, field, &Crs::Utm(Box::new(Utm::from_epsg(epsg).expect("a UTM zone"))), 10.0, margin_m, Paint::Gray16(paint))
    }

    /// An 8-bit scene classification in UTM `epsg` with 20 m pixels (see [`geotiff`]).
    pub fn scl_cog(frame: &Frame, field: (f64, f64, f64, f64), epsg: u32, margin_m: f64, paint: &dyn Fn(u32, u32) -> u8) -> SyntheticCog {
        geotiff(frame, field, &Crs::Utm(Box::new(Utm::from_epsg(epsg).expect("a UTM zone"))), 20.0, margin_m, Paint::Gray8(paint))
    }

    /// The files of one synthetic Sentinel-2 L2A scene over `field` in UTM `epsg`, as `(file name, bytes)`: `B04.tif`,
    /// `B03.tif`, `B02.tif` (10 m, DN = reflectance x 10 000 + 1000, the L2A offset; a NaN reflectance is no data,
    /// DN 0) and `SCL.tif` (20 m). `refl(c, r)` gives the red, green and blue reflectance of 10 m pixel `(c, r)`,
    /// `scl(e, n)` the class at UTM position `(e, n)`. The 10 m grid (without bytes) is returned too.
    pub fn s2_scene(
        frame: &Frame,
        field: (f64, f64, f64, f64),
        epsg: u32,
        margin_m: f64,
        refl: &dyn Fn(u32, u32) -> [f64; 3],
        scl: &dyn Fn(f64, f64) -> u8,
    ) -> (Vec<(&'static str, Vec<u8>)>, SyntheticCog) {
        let dn = |v: f64| if v.is_nan() { 0 } else { (v * 10_000.0 + 1000.0).round().clamp(1.0, 65_535.0) as u16 };
        let mut files = Vec::new();
        let mut grid = None;
        for (b, name) in ["B04.tif", "B03.tif", "B02.tif"].into_iter().enumerate() {
            let mut cog = band_cog(frame, field, epsg, margin_m, &|c, r| dn(refl(c, r)[b]));
            files.push((name, std::mem::take(&mut cog.bytes)));
            grid.get_or_insert(cog);
        }
        // The SCL grid: lay it out once (its corner), then paint every 20 m pixel by its centre's position.
        let crs = Crs::Utm(Box::new(Utm::from_epsg(epsg).expect("a UTM zone")));
        let layout = geotiff(frame, field, &crs, 20.0, margin_m + 20.0, Paint::Gray8(&|_, _| 0));
        let (left, top) = (layout.left, layout.top);
        let scl_file = geotiff(frame, field, &crs, 20.0, margin_m + 20.0, Paint::Gray8(&|c, r| scl(left + (f64::from(c) + 0.5) * 20.0, top - (f64::from(r) + 0.5) * 20.0)));
        files.push(("SCL.tif", scl_file.bytes));
        (files, grid.expect("three bands"))
    }

    /// One Sentinel-2 L2A STAC item as Earth Search returns it (the fields this module reads): band files
    /// `<dir>/B04.tif`, `B03.tif`, `B02.tif` (scale 1e-4, offset -0.1) and `<dir>/SCL.tif`, relative orbit 64.
    pub fn stac_item(id: &str, datetime: &str, cloud: f64, epsg: u32, dir: &str, ring: &[(f64, f64)]) -> Value {
        stac_item_full(id, datetime, cloud, epsg, dir, ring, 64, false)
    }

    /// [`stac_item`] with a chosen relative orbit and `earthsearch:boa_offset_applied` flag.
    #[allow(clippy::too_many_arguments)]
    pub fn stac_item_full(id: &str, datetime: &str, cloud: f64, epsg: u32, dir: &str, ring: &[(f64, f64)], orbit: u32, boa_applied: bool) -> Value {
        let mut coords: Vec<Value> = ring.iter().map(|(lon, lat)| json!([lon, lat])).collect();
        if let Some(first) = coords.first().cloned() {
            coords.push(first);
        }
        let tile = id.split('_').nth(1).unwrap_or("36UUA");
        let band = |f: &str| json!({"href": format!("{dir}/{f}.tif"), "type": "image/tiff; application=geotiff; profile=cloud-optimized",
            "raster:bands": [{"nodata": 0, "data_type": "uint16", "spatial_resolution": 10, "scale": 0.0001, "offset": -0.1}]});
        json!({
            "type": "Feature", "stac_version": "1.0.0", "id": id, "collection": COLLECTION,
            "geometry": {"type": "Polygon", "coordinates": [coords]},
            "properties": {
                "datetime": datetime, "eo:cloud_cover": cloud, "proj:epsg": epsg, "grid:code": format!("MGRS-{tile}"),
                "s2:processing_baseline": "05.11", "earthsearch:boa_offset_applied": boa_applied,
                "s2:product_uri": format!("S2B_MSIL2A_20250801T083559_N0511_R{orbit:03}_T{tile}_20250801T123515.SAFE"),
            },
            "assets": {
                "red": band("B04"), "green": band("B03"), "blue": band("B02"),
                "scl": {"href": format!("{dir}/SCL.tif"), "raster:bands": [{"nodata": 0, "data_type": "uint8", "spatial_resolution": 20}]},
                "visual": {"href": format!("{dir}/TCI.tif")},
            },
        })
    }

    /// A STAC item collection.
    pub fn stac_doc(items: Vec<Value>) -> String {
        let n = items.len();
        json!({"type": "FeatureCollection", "features": items, "numberReturned": n, "links": []}).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(id: &str, f: &str) -> BandAsset {
        BandAsset { href: format!("https://example.test/{id}/{f}.tif"), scale: 1e-4, offset: -0.1 }
    }

    fn scene_in(id: &str, date: &str, cloud: f64, ring: &[(f64, f64)], tile: &str, orbit: u32) -> Scene {
        Scene {
            id: id.into(),
            datetime: format!("{date}T08:46:30Z"),
            cloud_pct: cloud,
            epsg: Some(32636),
            tile: tile.into(),
            orbit: Some(orbit),
            bands: [band(id, "B04"), band(id, "B03"), band(id, "B02")],
            scl_href: format!("https://example.test/{id}/SCL.tif"),
            footprint: vec![ring.to_vec()],
        }
    }

    fn scene(id: &str, date: &str, cloud: f64, ring: &[(f64, f64)]) -> Scene {
        scene_in(id, date, cloud, ring, "36UYA", 64)
    }

    const BIG: [(f64, f64); 4] = [(35.0, 49.0), (37.0, 49.0), (37.0, 51.0), (35.0, 51.0)];
    const SMALL: [(f64, f64); 4] = [(36.0, 49.0), (36.1, 49.0), (36.1, 51.0), (36.0, 51.0)];

    fn field() -> Vec<(f64, f64)> {
        vec![(36.2, 49.95), (36.3, 49.95), (36.3, 50.03), (36.2, 50.03)]
    }

    fn range() -> DateRange {
        DateRange::parse("2024-11-29/2026-11-29").unwrap()
    }

    fn ids(c: &Choice) -> Vec<&str> {
        c.scenes.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn dates_parse_and_default_to_the_last_two_years() {
        assert_eq!(DateRange::parse("2025-05-01/2025-09-30").unwrap(), DateRange { start: "2025-05-01".into(), end: "2025-09-30".into() });
        assert_eq!(DateRange::parse("2025-05-01..2025-09-30").unwrap().end, "2025-09-30");
        for bad in ["2025-05-01", "2025-13-01/2025-12-01", "2025-09-30/2025-05-01", "x/y"] {
            assert_eq!(DateRange::parse(bad).unwrap_err().kind, crate::error::Kind::Usage, "{bad}");
        }
        assert_eq!(DateRange::last_years("2026-11-29", 2), DateRange { start: "2024-11-29".into(), end: "2026-11-29".into() });
        assert_eq!(DateRange::last_years("2028-02-29", 2).start, "2026-02-28");
        assert_eq!(range().stac(), "2024-11-29T00:00:00Z/2026-11-29T23:59:59Z");
    }

    #[test]
    fn the_least_cloudy_growing_season_scenes_of_one_tile_and_orbit_are_taken() {
        let scenes = vec![
            scene("A", "2025-07-01", 4.0, &BIG),
            scene("B", "2025-08-01", 0.5, &BIG),
            scene("C", "2025-08-02", 0.1, &SMALL), // does not hold the field
            scene("D", "2025-01-15", 0.01, &BIG),  // winter
            scene("E", "2026-06-01", 0.5, &BIG),   // ties with B: the more recent first
            scene("F", "2025-06-01", 30.0, &BIG),  // too cloudy
            scene("G", "2025-09-01", 2.0, &BIG),
            scene_in("H", "2025-07-10", 0.0, &BIG, "37UCR", 21), // another tile and orbit: a group of one
        ];
        let c = choose_scenes(&scenes, &field(), 10.0, &range(), 3).unwrap();
        assert_eq!(ids(&c), ["A", "B", "G"], "the 2025 season of 36UYA R064 (E is 2026: another season), oldest first");
        assert_eq!((c.candidates, c.covering, c.qualifying, c.group_size), (8, 7, 6, 3));
        assert!(c.growing_season);
        let c = choose_scenes(&scenes, &field(), 10.0, &range(), 2).unwrap();
        assert_eq!(ids(&c), ["B", "G"], "the two least cloudy of that season");
        // One scene asked: every group offers one, so the newest season wins (E, 2026).
        let c = choose_scenes(&scenes, &field(), 10.0, &range(), 1).unwrap();
        assert_eq!(ids(&c), ["E"]);
        assert_eq!(c.scenes[0].group(), "36UYA R064");
        let two = [scene("P", "2025-07-01", 3.0, &BIG), scene_in("Q", "2025-07-02", 1.0, &BIG, "37UCR", 21)];
        assert_eq!(ids(&choose_scenes(&two, &field(), 10.0, &range(), 5).unwrap()), ["Q"]);
        // Without growing-season candidates, the winter one is taken.
        let c = choose_scenes(&scenes[3..4], &field(), 10.0, &range(), 5).unwrap();
        assert_eq!(ids(&c), ["D"]);
        assert!(!c.growing_season);
    }

    #[test]
    fn no_scene_too_cloudy_or_none_covering_is_a_clear_error() {
        let e = choose_scenes(&[], &field(), 10.0, &range(), 5).unwrap_err();
        assert!(e.message.contains("no Sentinel-2 L2A scene") && e.remedy.contains("--date-range"), "{e}");
        let e = choose_scenes(&[scene("C", "2025-08-02", 0.1, &SMALL)], &field(), 10.0, &range(), 5).unwrap_err();
        assert!(e.message.contains("none holds the whole field"), "{e}");
        let e = choose_scenes(&[scene("F", "2025-06-01", 30.4, &BIG), scene("G", "2025-06-02", 55.0, &BIG)], &field(), 10.0, &range(), 5).unwrap_err();
        assert!(e.message.contains("cloudier than --max-cloud 10%") && e.message.contains("F of 2025-06-01 with 30.4% cloud"), "{e}");
        assert!(e.remedy.contains("--max-cloud 31"), "{e}");
    }

    #[test]
    fn utm_zones_from_epsg() {
        let z = Utm::from_epsg(32636).unwrap();
        assert_eq!((z.zone, z.north), (36, true));
        // Known value (pyproj): lon 33, lat 50.45 -> 500000, 5588665.709.
        let (e, n) = z.forward(33.0, 50.45);
        assert!((e - 500_000.0).abs() < 1e-3 && (n - 5_588_665.709).abs() < 1e-2, "{e} {n}");
        let z37 = Utm::from_epsg(32637).unwrap();
        assert_eq!(z37.name(), "UTM zone 37N (EPSG:32637)");
        assert!(Utm::from_epsg(4326).is_none() && Utm::from_epsg(32661).is_none());
        let s = Utm::from_epsg(32736).unwrap();
        assert!(!s.north && s.forward(33.0, -10.0).1 > 8_000_000.0);
        assert_eq!(Utm::for_lonlat(36.25, 50.0).epsg, 32637);
        assert_eq!(Utm::for_lonlat(35.99, 50.0).epsg, 32636);
        assert_eq!(Utm::for_lonlat(-70.0, -33.0).epsg, 32719);
    }

    #[test]
    fn parsing_items_reads_bands_tile_orbit_and_offsets_and_skips_unusable_ones() {
        let band = |h: &str| json!({"href": h, "raster:bands": [{"scale": 0.0001, "offset": -0.1}]});
        let doc = json!({"features": [
            {"id": "S2A_36UYA_20250701_0_L2A", "geometry": {"type": "Polygon", "coordinates": [[[35, 49], [37, 49], [37, 51], [35, 49]]]},
             "properties": {"datetime": "2025-07-01T08:00:00Z", "eo:cloud_cover": 1.5, "proj:epsg": 32636, "grid:code": "MGRS-36UYA",
                            "s2:product_uri": "S2A_MSIL2A_20250701T083601_N0511_R064_T36UYA_20250701T1.SAFE", "earthsearch:boa_offset_applied": false},
             "assets": {"red": band("https://x/B04.tif"), "green": band("https://x/B03.tif"), "blue": band("https://x/B02.tif"), "scl": {"href": "https://x/SCL.tif"}}},
            {"id": "S2B_37UCR_20250702_0_L2A", "geometry": {"type": "MultiPolygon", "coordinates": [[[[35, 49], [37, 49], [37, 51]]], [[[1, 1], [2, 1], [2, 2]]]]},
             "properties": {"datetime": "2025-07-02T08:00:00Z", "eo:cloud_cover": 0, "earthsearch:boa_offset_applied": true, "sat:relative_orbit": 21},
             "assets": {"red": {"href": "https://y/B04.tif", "proj:code": "EPSG:32637", "raster:bands": [{"scale": 0.0001, "offset": -0.1}]},
                        "green": band("https://y/B03.tif"), "blue": band("https://y/B02.tif"), "scl": {"href": "https://y/SCL.tif"}}},
            {"id": "S2A_3", "geometry": {"type": "Polygon", "coordinates": [[[35, 49], [37, 49], [37, 51]]]},
             "properties": {"datetime": "2025-07-03T08:00:00Z", "eo:cloud_cover": 0}, "assets": {"visual": {"href": "https://z/TCI.tif"}}},
        ]});
        let (s, skipped) = parse_scenes(&doc);
        assert_eq!(skipped, 1, "an item with only the 8-bit TCI is not usable");
        assert_eq!((s[0].epsg, s[1].epsg), (Some(32636), Some(32637)));
        assert_eq!((s[0].tile.as_str(), s[0].orbit, s[1].tile.as_str(), s[1].orbit), ("36UYA", Some(64), "37UCR", Some(21)));
        assert_eq!((s[0].bands[0].offset, s[1].bands[0].offset), (-0.1, 0.0), "the offset is not applied twice");
        assert_eq!((s[0].bands[2].href.as_str(), s[0].scl_href.as_str()), ("https://x/B02.tif", "https://x/SCL.tif"));
        assert_eq!(s[1].footprint.len(), 2);
        assert_eq!(s[0].date(), "2025-07-01");
        assert_eq!(s[0].group(), "36UYA R064");
        assert!(s[0].in_growing_season());
    }

    #[test]
    fn sections_notices_and_descriptions_are_replaced_not_repeated() {
        let base = "# Attribution\n\n## 3. Frame\n\ntext\n";
        let once = with_section(base, &format!("{ATTRIBUTION_HEADING}\n\nfirst\n"));
        let twice = with_section(&once, &format!("{ATTRIBUTION_HEADING}\n\nsecond\n"));
        assert_eq!(twice, format!("# Attribution\n\n## 3. Frame\n\ntext\n\n{ATTRIBUTION_HEADING}\n\nsecond\n"));
        let user = with_section(&twice, &format!("{}\n\nuser\n", crate::userimagery::ATTRIBUTION_HEADING));
        assert_eq!(with_section(&user, &format!("{ATTRIBUTION_HEADING}\n\nthird\n")), format!("# Attribution\n\n## 3. Frame\n\ntext\n\n{ATTRIBUTION_HEADING}\n\nthird\n"));
        let a = with_notice("DEM credit.\nOSM credit", "Contains modified Copernicus Sentinel data 2025");
        let b = with_notice(&a, "Contains modified Copernicus Sentinel data 2025-2026");
        assert_eq!(b, "DEM credit.\nOSM credit\nContains modified Copernicus Sentinel data 2025-2026");
        let u = with_notice(&b, "Imagery: (c) Example Drone Survey 2026");
        assert_eq!(u, "DEM credit.\nOSM credit\nImagery: (c) Example Drone Survey 2026", "the Copernicus notice goes with the Copernicus image");
        let d = with_description("Real terrain. Indicative only.", " A Copernicus Sentinel-2 true-colour satellite image (x) is included for display.");
        assert_eq!(with_description(&d, " A Copernicus Sentinel-2 y."), "Real terrain. Indicative only. A Copernicus Sentinel-2 y.");
        assert_eq!(with_description(&d, " User-supplied imagery (z) is included for display."), "Real terrain. Indicative only. User-supplied imagery (z) is included for display.");
        assert_eq!(metres(5000), "5");
        assert_eq!(metres(5500), "5.5");
        assert_eq!(metres(250), "0.25");
    }

    #[test]
    fn grids_fit_the_pixel_limit() {
        let b = RectMm { min: gor_core::geom::PointMm::new(0, -1_920_000), max: gor_core::geom::PointMm::from_m(7680, 7680) };
        assert_eq!(grid_size(b, 5_000), (1536, 1920));
        assert_eq!(fit_pixels(b, 5_000), 5_000);
        let g = fit_pixels(b, 250);
        let (w, h) = grid_size(b, g);
        assert!(u64::from(w) * u64::from(h) <= MAX_IMAGERY_PIXELS && g > 2_000 && g < 2_200, "{g}: {w} x {h}");
    }
}
