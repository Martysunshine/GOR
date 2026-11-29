//! Satellite imagery for a real-terrain pack: one Copernicus Sentinel-2 L2A true-colour scene (`TCI`, bands 4-3-2 at
//! 10 m), found through the Element 84 Earth Search STAC API, read by HTTP range requests from its Cloud Optimized
//! GeoTIFF on AWS Open Data (only the header and the tiles under the field), reprojected from the scene's own UTM
//! zone (the EPSG code of the STAC item, checked against the file's GeoKeys) to the pack's local transverse
//! Mercator frame by inverse mapping with bilinear sampling, and written into the pack as `imagery.png` +
//! `imagery.json` ([`gor_core::imagery`]) with the manifest, content hash, `ATTRIBUTION.md` and summary updated.
//!
//! The output grid is the terrain rectangle itself at 10 m per pixel, north row first. A photograph is the same
//! public Copernicus product anyone can download, so no feature filtering applies to its pixels; the OpenStreetMap
//! exclusions of the rest of the pack are unchanged.

use crate::error::{AreaError, Event};
use crate::net::{Cache, Net, NetStats, write_bytes};
use crate::pack::{self, stable_json};
use crate::proj::{Frame, TransverseMercator};
use gor_core::canon::{sha256_hex, to_canonical_bytes};
use gor_core::geom::RectMm;
use gor_core::imagery::{Imagery, ImageryMeta};
use gor_core::pack::{AssetEntry, IMAGERY_JSON_ASSET_PATH, IMAGERY_PNG_ASSET_PATH, content_hash};
use gor_core::world::ExerciseKind;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use tiff::decoder::{ChunkType, Decoder, DecodingResult};
use tiff::tags::Tag;

/// The STAC collection searched.
pub const COLLECTION: &str = "sentinel-2-l2a";
/// The STAC asset read: the 8-bit true-colour composite.
pub const ASSET: &str = "visual";
/// Default ceiling on the scene cloud cover, percent.
pub const DEFAULT_MAX_CLOUD: f64 = 10.0;
/// Output pixel size, millimetres (Sentinel-2's native 10 m).
pub const GSD_MM: u32 = 10_000;
/// Months counted as the growing season (scenes in them are preferred: green, no snow).
pub const GROWING_MONTHS: std::ops::RangeInclusive<u32> = 5..=9;
/// Items asked of the search, least cloudy first.
pub const SEARCH_LIMIT: u32 = 100;
/// What `imagery.json` names as the source.
pub const SOURCE: &str = "Copernicus Sentinel-2 Level-2A true colour (TCI: bands 4, 3, 2 at 10 m), Cloud Optimized \
GeoTIFF from the AWS Open Data registry (sentinel-cogs), found through Element 84 Earth Search";
/// First line of the imagery section of `ATTRIBUTION.md` (everything from it to the end is the section).
pub const ATTRIBUTION_HEADING: &str = "## 4. Satellite imagery: Copernicus Sentinel-2";
/// The sentence added to the manifest description (everything from it to the end is replaced on a re-run).
const DESCRIPTION_MARK: &str = " A Copernicus Sentinel-2 true-colour satellite image";
/// The licence notice; one line of `geo_source.attribution` starts with it.
const NOTICE: &str = "Contains modified Copernicus Sentinel data";
/// Bytes read past a request that misses every cached range (the header of a COG is a few kilobytes).
const READAHEAD: u64 = 64 * 1024;
/// Output pixels between exactly projected grid nodes (the projection is interpolated in between; the mapping
/// is smooth to far below a millimetre over 80 m).
const NODE_STEP: usize = 8;

// ---------------------------------------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------------------------------------

/// An inclusive range of acquisition dates, `YYYY-MM-DD`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateRange {
    pub start: String,
    pub end: String,
}

fn is_date(s: &str) -> bool {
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
    /// URL of the true-colour COG.
    pub href: String,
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

/// The usable items of a STAC item collection (an item without an id, date, cloud cover, footprint or true-colour
/// asset is skipped), and how many were skipped.
pub fn parse_scenes(doc: &Value) -> (Vec<Scene>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0;
    for f in doc["features"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let p = &f["properties"];
        let visual = &f["assets"][ASSET];
        let scene = (|| {
            Some(Scene {
                id: f["id"].as_str()?.to_string(),
                datetime: p["datetime"].as_str().filter(|d| d.len() >= 10)?.to_string(),
                cloud_pct: p["eo:cloud_cover"].as_f64().filter(|c| c.is_finite() && *c >= 0.0)?,
                epsg: epsg_of(p).or_else(|| epsg_of(visual)),
                href: visual["href"].as_str().filter(|h| h.starts_with("https://") || h.starts_with("http://"))?.to_string(),
                footprint: Some(rings_of(&f["geometry"])).filter(|r| !r.is_empty())?,
            })
        })();
        match scene {
            Some(s) => out.push(s),
            None => skipped += 1,
        }
    }
    (out, skipped)
}

/// The chosen scene and what it was chosen from.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub scene: Scene,
    /// Items found, items whose footprint holds the whole field, and of those the ones within the cloud ceiling.
    pub candidates: usize,
    pub covering: usize,
    pub qualifying: usize,
}

/// The rule [`choose_scene`] applies, for the summary.
pub const CHOICE_RULE: &str = "among the scenes whose valid-data footprint holds the whole field and whose scene cloud \
cover is at most the ceiling: growing-season (May to September) scenes first, then the least cloud cover, then the \
most recent, then the scene id";

/// Pick the scene for a field (`field`: lon/lat points along its edges): see [`CHOICE_RULE`]. Every failure says
/// what was found and what to change.
pub fn choose_scene(scenes: &[Scene], field: &[(f64, f64)], max_cloud: f64, range: &DateRange) -> Result<Choice, AreaError> {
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
    let mut qualifying: Vec<&Scene> = covering.iter().copied().filter(|s| s.cloud_pct <= max_cloud).collect();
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
    qualifying.sort_by(|a, b| {
        b.in_growing_season()
            .cmp(&a.in_growing_season())
            .then(a.cloud_pct.total_cmp(&b.cloud_pct))
            .then(b.datetime.cmp(&a.datetime))
            .then(a.id.cmp(&b.id))
    });
    Ok(Choice { scene: qualifying[0].clone(), candidates: scenes.len(), covering: covering.len(), qualifying: qualifying.len() })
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
// The COG: georeferencing and a window of pixels
// ---------------------------------------------------------------------------------------------------------------

/// The full-resolution image of a GeoTIFF and where it lies (area convention: `left`/`top` are pixel edges).
#[derive(Clone, Debug, PartialEq)]
pub struct GeoImage {
    pub width: u32,
    pub height: u32,
    pub left: f64,
    pub top: f64,
    pub dx: f64,
    pub dy: f64,
    /// `ProjectedCSTypeGeoKey` (3072), when the file states it.
    pub epsg: Option<u32>,
}

/// Pixels `c0..c0 + w` x `r0..r0 + h` of a [`GeoImage`], RGB, row-major.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub c0: usize,
    pub r0: usize,
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// Read the georeferencing of the first (full-resolution) image and check it is 8-bit RGB, pixel-interleaved.
pub fn geo_image<R: Read + Seek>(dec: &mut Decoder<R>) -> Result<GeoImage, String> {
    let err = |e: tiff::TiffError| format!("cannot read the GeoTIFF: {e}");
    let (width, height) = dec.dimensions().map_err(err)?;
    match dec.colortype().map_err(err)? {
        tiff::ColorType::RGB(8) => {}
        other => return Err(format!("the image is {other:?}; an 8-bit RGB true-colour image was expected")),
    }
    if dec.find_tag_unsigned::<u16>(Tag::PlanarConfiguration).map_err(err)?.is_some_and(|p| p != 1) {
        return Err("the image stores its colour planes separately; a pixel-interleaved image was expected".into());
    }
    let scale = dec.get_tag_f64_vec(Tag::ModelPixelScaleTag).map_err(err)?;
    let tie = dec.get_tag_f64_vec(Tag::ModelTiepointTag).map_err(err)?;
    if scale.len() < 2 || tie.len() < 6 || !(scale[0] > 0.0 && scale[1] > 0.0) {
        return Err("the GeoTIFF has no usable pixel scale / tiepoint".into());
    }
    let (dx, dy) = (scale[0], scale[1]);
    let mut left = tie[3] - tie[0] * dx;
    let mut top = tie[4] + tie[1] * dy;
    let keys = dec.get_tag_u32_vec(Tag::GeoKeyDirectoryTag).ok().unwrap_or_default();
    let key = |id: u32| keys.chunks(4).skip(1).find(|e| e.len() == 4 && e[0] == id && e[1] == 0).map(|e| e[3]);
    // GTRasterTypeGeoKey: 1 = PixelIsArea (the default), 2 = PixelIsPoint.
    if key(1025) == Some(2) {
        left -= dx / 2.0;
        top += dy / 2.0;
    }
    Ok(GeoImage { width, height, left, top, dx, dy, epsg: key(3072) })
}

/// The chunks (tiles or strips) of the first image that touch pixels `c0..c1` x `r0..r1`, as
/// `(index, file offset, byte count)`.
pub fn chunks_for<R: Read + Seek>(dec: &mut Decoder<R>, img: &GeoImage, c0: usize, c1: usize, r0: usize, r1: usize) -> Result<Vec<(u32, u64, u64)>, String> {
    let err = |e: tiff::TiffError| format!("cannot read the GeoTIFF chunk table: {e}");
    let (offsets, counts) = match dec.get_chunk_type() {
        ChunkType::Tile => (dec.get_tag_u64_vec(Tag::TileOffsets).map_err(err)?, dec.get_tag_u64_vec(Tag::TileByteCounts).map_err(err)?),
        ChunkType::Strip => (dec.get_tag_u64_vec(Tag::StripOffsets).map_err(err)?, dec.get_tag_u64_vec(Tag::StripByteCounts).map_err(err)?),
    };
    let (cw, ch) = dec.chunk_dimensions();
    let (cw, ch) = (cw as usize, ch as usize);
    let across = (img.width as usize).div_ceil(cw);
    let mut out = Vec::new();
    for ty in r0 / ch..=(r1 - 1) / ch {
        for tx in c0 / cw..=(c1 - 1) / cw {
            let idx = ty * across + tx;
            let (Some(&off), Some(&n)) = (offsets.get(idx), counts.get(idx)) else {
                return Err(format!("the GeoTIFF chunk table has no entry {idx}"));
            };
            out.push((idx as u32, off, n));
        }
    }
    Ok(out)
}

/// Decode pixels `c0..c1` x `r0..r1` (chunks are read whole; the ones listed by [`chunks_for`]).
pub fn read_window<R: Read + Seek>(dec: &mut Decoder<R>, img: &GeoImage, c0: usize, c1: usize, r0: usize, r1: usize) -> Result<Window, String> {
    let err = |e: tiff::TiffError| format!("cannot decode the GeoTIFF: {e}");
    let (w, h) = (c1 - c0, r1 - r0);
    let mut rgb = vec![0u8; w * h * 3];
    let (cw, ch) = dec.chunk_dimensions();
    let (cw, ch) = (cw as usize, ch as usize);
    for (idx, _, _) in chunks_for(dec, img, c0, c1, r0, r1)? {
        let across = (img.width as usize).div_ceil(cw);
        let (tx, ty) = (idx as usize % across, idx as usize / across);
        let (dw, dh) = dec.chunk_data_dimensions(idx);
        let (dw, dh) = (dw as usize, dh as usize);
        let DecodingResult::U8(v) = dec.read_chunk(idx).map_err(err)? else {
            return Err("expected 8-bit samples".into());
        };
        let stride = if v.len() == dw * dh * 3 {
            dw
        } else if v.len() == cw * ch * 3 {
            cw
        } else {
            return Err(format!("unexpected chunk size {} for a {dw} x {dh} chunk", v.len()));
        };
        for rr in 0..dh {
            let gr = ty * ch + rr;
            if gr < r0 || gr >= r1 {
                continue;
            }
            for cc in 0..dw {
                let gc = tx * cw + cc;
                if gc < c0 || gc >= c1 {
                    continue;
                }
                let s = (rr * stride + cc) * 3;
                let d = ((gr - r0) * w + (gc - c0)) * 3;
                rgb[d..d + 3].copy_from_slice(&v[s..s + 3]);
            }
        }
    }
    Ok(Window { c0, r0, w, h, rgb })
}

// ---------------------------------------------------------------------------------------------------------------
// Resampling onto the pack grid
// ---------------------------------------------------------------------------------------------------------------

/// Where the centre of every output pixel falls in the source image, in fractional source pixels (centre
/// convention: pixel `c` has its centre at `c`). Exact at grid nodes every [`NODE_STEP`] pixels, interpolated
/// between them.
pub struct PixelMap {
    pub width_px: u32,
    pub height_px: u32,
    nodes_x: usize,
    nodes_y: usize,
    nodes: Vec<(f64, f64)>,
}

impl PixelMap {
    pub fn new(bounds: RectMm, width_px: u32, height_px: u32, frame: &Frame, utm: &Utm, img: &GeoImage) -> PixelMap {
        let (w, h) = (width_px as usize, height_px as usize);
        let nodes_x = w.div_ceil(NODE_STEP) + 1;
        let nodes_y = h.div_ceil(NODE_STEP) + 1;
        let (x0, y1) = (bounds.min.x_mm as f64 / 1000.0, bounds.max.y_mm as f64 / 1000.0);
        let (px, py) = (bounds.width_mm() as f64 / 1000.0 / w as f64, bounds.height_mm() as f64 / 1000.0 / h as f64);
        let mut nodes = Vec::with_capacity(nodes_x * nodes_y);
        for j in 0..nodes_y {
            for i in 0..nodes_x {
                // Node (i, j) is the centre of output pixel (i * STEP, j * STEP) (possibly past the last pixel).
                let x = x0 + ((i * NODE_STEP) as f64 + 0.5) * px;
                let y = y1 - ((j * NODE_STEP) as f64 + 0.5) * py;
                let (lon, lat) = frame.to_lonlat(x, y);
                let (e, n) = utm.forward(lon, lat);
                nodes.push(((e - img.left) / img.dx - 0.5, (img.top - n) / img.dy - 0.5));
            }
        }
        PixelMap { width_px, height_px, nodes_x, nodes_y, nodes }
    }

    /// Source position of the centre of output pixel `(col, row)`.
    pub fn at(&self, col: u32, row: u32) -> (f64, f64) {
        let (i, j) = (col as usize / NODE_STEP, row as usize / NODE_STEP);
        let (fi, fj) = ((col as usize % NODE_STEP) as f64 / NODE_STEP as f64, (row as usize % NODE_STEP) as f64 / NODE_STEP as f64);
        let n = |a: usize, b: usize| self.nodes[b.min(self.nodes_y - 1) * self.nodes_x + a.min(self.nodes_x - 1)];
        let (a, b, c, d) = (n(i, j), n(i + 1, j), n(i, j + 1), n(i + 1, j + 1));
        let lerp = |p: f64, q: f64, t: f64| p + (q - p) * t;
        (lerp(lerp(a.0, b.0, fi), lerp(c.0, d.0, fi), fj), lerp(lerp(a.1, b.1, fi), lerp(c.1, d.1, fi), fj))
    }

    /// The source pixels needed (bilinear neighbours plus `margin`), clamped to `0..w` x `0..h`:
    /// `(c0, c1, r0, r1)` and whether the clamp cut anything off.
    pub fn source_window(&self, img: &GeoImage, margin: i64) -> ((usize, usize, usize, usize), bool) {
        let (mut cmin, mut cmax, mut rmin, mut rmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for (c, r) in &self.nodes {
            cmin = cmin.min(*c);
            cmax = cmax.max(*c);
            rmin = rmin.min(*r);
            rmax = rmax.max(*r);
        }
        let c0 = cmin.floor() as i64 - margin;
        let c1 = cmax.ceil() as i64 + 1 + margin;
        let r0 = rmin.floor() as i64 - margin;
        let r1 = rmax.ceil() as i64 + 1 + margin;
        let (w, h) = (i64::from(img.width), i64::from(img.height));
        let clipped = c0 < 0 || r0 < 0 || c1 > w || r1 > h;
        let cl = |v: i64, hi: i64| v.clamp(0, hi) as usize;
        ((cl(c0, w), cl(c1, w), cl(r0, h), cl(r1, h)), clipped)
    }
}

/// Bilinear resampling of `win` at every output pixel of `map`. A source pixel of (0, 0, 0) is no data (the
/// TCI nodata value) and gets no weight; an output pixel with no valid neighbour stays (0, 0, 0) and is counted.
pub fn resample(map: &PixelMap, win: &Window) -> (Vec<u8>, u64) {
    let (w, h) = (map.width_px as usize, map.height_px as usize);
    let mut out = vec![0u8; w * h * 3];
    let mut missing = 0u64;
    let px = |c: i64, r: i64| -> Option<[u8; 3]> {
        let (c, r) = (c - win.c0 as i64, r - win.r0 as i64);
        if c < 0 || r < 0 || c >= win.w as i64 || r >= win.h as i64 {
            return None;
        }
        let i = (r as usize * win.w + c as usize) * 3;
        let p = [win.rgb[i], win.rgb[i + 1], win.rgb[i + 2]];
        (p != [0, 0, 0]).then_some(p)
    };
    for row in 0..h {
        for col in 0..w {
            let (sc, sr) = map.at(col as u32, row as u32);
            let (c0, r0) = (sc.floor() as i64, sr.floor() as i64);
            let (fc, fr) = (sc - c0 as f64, sr - r0 as f64);
            let mut acc = [0.0f64; 3];
            let mut wsum = 0.0;
            for (dc, dr, wt) in [(0, 0, (1.0 - fc) * (1.0 - fr)), (1, 0, fc * (1.0 - fr)), (0, 1, (1.0 - fc) * fr), (1, 1, fc * fr)] {
                if wt <= 0.0 {
                    continue;
                }
                if let Some(p) = px(c0 + dc, r0 + dr) {
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += wt * f64::from(v);
                    }
                    wsum += wt;
                }
            }
            let o = (row * w + col) * 3;
            if wsum > 1e-9 {
                for (dst, a) in out[o..o + 3].iter_mut().zip(acc) {
                    *dst = (a / wsum).round().clamp(0.0, 255.0) as u8;
                }
                // A dark but valid pixel must not read as no data.
                if out[o..o + 3] == [0, 0, 0] {
                    out[o] = 1;
                }
            } else {
                missing += 1;
            }
        }
    }
    (out, missing)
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
}

impl Default for ImageryParams {
    fn default() -> Self {
        ImageryParams { max_cloud: DEFAULT_MAX_CLOUD, date_range: None }
    }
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
}

fn ev(net: &Net, step: &'static str, detail: impl Into<String>, done: u64, total: u64) {
    net.reporter.event(&Event { step, detail: detail.into(), done, total });
}

fn safe_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') { c } else { '_' }).collect()
}

/// Points along the edges of the terrain rectangle, as lon/lat.
fn field_ring(frame: &Frame, bounds: RectMm) -> Vec<(f64, f64)> {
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

/// Search, choose, read and resample the image of a field: `bounds` (the terrain rectangle) in `frame`, whose
/// lon/lat box is `bbox` (west, south, east, north).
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
    // ---- search and choose ----
    ev(net, "imagery-search", format!("Sentinel-2 L2A scenes {} to {}", range.start, range.end), 0, 1);
    net.cancel.check("imagery-search")?;
    let (doc, search_cached) = net.stac_search(cache, &search_body(bbox, &range))?;
    let (scenes, skipped) = parse_scenes(&doc);
    if skipped > 0 {
        net.reporter.note(&format!("  imagery: {skipped} search result(s) without a usable true-colour asset were skipped"));
    }
    let field = field_ring(frame, bounds);
    let choice = choose_scene(&scenes, &field, params.max_cloud, &range)?;
    let scene = &choice.scene;
    ev(
        net,
        "imagery-search",
        format!("{} ({}, {:.2}% cloud; {} of {} scenes cover the field)", scene.id, scene.date(), scene.cloud_pct, choice.covering, choice.candidates),
        1,
        1,
    );

    // ---- the file header ----
    const READ: &str = "imagery-read";
    let mut file = RemoteFile::open(net, cache, READ, &scene.href, cache.cog_dir(&safe_name(&scene.id), ASSET));
    let decode_err = |f: &RemoteFile, m: String| -> AreaError {
        f.failure.clone().unwrap_or_else(|| {
            AreaError::new(READ, format!("{} ({}): {m}", scene.id, scene.href), "run again; if it persists, pick another scene with --date-range")
        })
    };
    ev(net, READ, format!("{}: header", scene.id), 0, 1);
    // The header first, so that a network failure (or a cancellation) is reported as itself.
    file.ensure(0, READAHEAD)?;
    let mut dec = Decoder::new(file).map_err(|e| {
        AreaError::new(READ, format!("{} ({}): cannot read the GeoTIFF: {e}", scene.id, scene.href), "run again; if it persists, pick another scene with --date-range")
    })?;
    let img = geo_image(&mut dec).map_err(|m| decode_err(dec.inner(), m))?;
    let epsg = match (scene.epsg, img.epsg) {
        (Some(a), Some(b)) if a != b => {
            return Err(AreaError::new(
                READ,
                format!("{}: the search says EPSG:{a} but the file says EPSG:{b}", scene.id),
                "pick another scene with --date-range, and report this mismatch",
            ));
        }
        (Some(a), _) => a,
        (None, Some(b)) => b,
        (None, None) => {
            return Err(AreaError::new(READ, format!("{}: neither the search nor the file names the projection", scene.id), "pick another scene with --date-range"));
        }
    };
    let utm = Utm::from_epsg(epsg).ok_or_else(|| {
        AreaError::new(READ, format!("{}: projection EPSG:{epsg} is not a WGS84 UTM zone", scene.id), "pick another scene with --date-range")
    })?;

    // ---- the output grid and the source window ----
    let gsd = i64::from(GSD_MM);
    let width_px = u32::try_from(((bounds.width_mm() + gsd / 2) / gsd).max(1)).unwrap_or(u32::MAX);
    let height_px = u32::try_from(((bounds.height_mm() + gsd / 2) / gsd).max(1)).unwrap_or(u32::MAX);
    let map = PixelMap::new(bounds, width_px, height_px, frame, &utm, &img);
    let ((c0, c1, r0, r1), clipped) = map.source_window(&img, 2);
    if clipped || c1 <= c0 || r1 <= r0 {
        return Err(AreaError::new(
            READ,
            format!("{}: the field reaches past the edge of the scene's raster ({})", scene.id, utm.name()),
            "pick another scene with --date-range (a neighbouring tile holds the field)",
        ));
    }
    let chunks = chunks_for(&mut dec, &img, c0, c1, r0, r1).map_err(|m| decode_err(dec.inner(), m))?;
    // Read the chunks' bytes, merging neighbours in the file into one request.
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
        ev(net, READ, format!("{}: {} chunk(s), {:.1} MB", scene.id, chunks.len(), total as f64 / 1e6), k as u64, merged.len() as u64);
        dec.inner().ensure(*a, b - a)?;
    }
    let win = read_window(&mut dec, &img, c0, c1, r0, r1).map_err(|m| decode_err(dec.inner(), m))?;
    ev(net, READ, format!("{}: {} x {} source pixels", scene.id, win.w, win.h), merged.len() as u64, merged.len() as u64);
    let f = dec.inner();
    let (ranges_fetched, ranges_cached, fetched_bytes) = (f.requests, f.cached_ranges, f.fetched_bytes);

    // ---- resample and encode ----
    net.cancel.check("imagery-resample")?;
    ev(net, "imagery-resample", format!("{width_px} x {height_px} px at 10 m from {}", utm.name()), 0, 1);
    let (rgb, nodata_px) = resample(&map, &win);
    let total_px = u64::from(width_px) * u64::from(height_px);
    if nodata_px * 100 > total_px {
        return Err(AreaError::new(
            "imagery-resample",
            format!("{}: {nodata_px} of {total_px} pixels over the field have no data in the scene", scene.id),
            "pick another scene with --date-range (this one does not cover the whole field)",
        ));
    }
    let meta = ImageryMeta {
        source: SOURCE.to_string(),
        scene_id: scene.id.clone(),
        acquired: scene.date().to_string(),
        cloud_cover_pct: scene.cloud_pct.round().clamp(0.0, 100.0) as u32,
        gsd_mm: u32::try_from((bounds.width_mm() / i64::from(width_px).max(1)).max(1)).unwrap_or(GSD_MM),
    };
    let imagery = Imagery { bounds, width_px, height_px, rgb, meta };
    imagery
        .validate(bounds)
        .map_err(|e| AreaError::new("imagery-resample", format!("the image is invalid: {e}"), "report this bug with the pack"))?;
    let png = encode_png(width_px, height_px, &imagery.rgb).map_err(|e| AreaError::new("imagery-resample", format!("cannot encode the PNG: {e}"), "report this bug"))?;
    let json = to_canonical_bytes(&imagery.info()).map_err(|e| AreaError::new("imagery-resample", format!("cannot write imagery.json: {e}"), "report this bug"))?;
    ev(net, "imagery-resample", format!("imagery.png {:.2} MB", png.len() as f64 / 1e6), 1, 1);
    Ok(FieldImage {
        imagery,
        png,
        json,
        choice,
        utm: epsg,
        range,
        search_cached,
        nodata_px,
        window_px: (win.w, win.h),
        ranges_fetched,
        ranges_cached,
        fetched_bytes,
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
    let s = &img.choice.scene;
    let m = &img.imagery.meta;
    let year = m.acquired.get(..4).unwrap_or("");
    format!(
        "{ATTRIBUTION_HEADING}

{NOTICE} {year}.

- Scene: `{id}`, acquired {date} ({datetime}, UTC); scene cloud cover {cloud:.2} % as reported
  by the provider.
- Product: Copernicus Sentinel-2 Level-2A true-colour image (`TCI`: bands 4, 3 and 2 at 10 m).
- Source: <{href}>,
  a Cloud Optimized GeoTIFF of the AWS Open Data registry \"Sentinel-2 Cloud-Optimized GeoTIFFs\"
  (<https://registry.opendata.aws/sentinel-2-l2a-cogs/>), found through the Element 84 Earth Search STAC API
  (<https://earth-search.aws.element84.com/v1>, collection `{COLLECTION}`); read on {retrieved}.
- Licence: Copernicus Sentinel data are free, full and open (Legal Notice on the use of Copernicus Sentinel
  Data and Service Information); modified data carry the notice \"{NOTICE} [year]\" given above. Nothing
  here is endorsed by the European Union, ESA or the data distributors.

How the image was made (`imagery.png`, `imagery.json`; display only, not part of the simulation): only the
header and the tiles under the field were read, by HTTP range requests; every pixel of the output grid (the terrain
rectangle at 10 m, {w} x {h} pixels, north row first) was mapped from the local frame to longitude/latitude and on
to the scene's UTM zone (EPSG:{epsg}), and its colour was interpolated bilinearly from the four nearest scene
pixels. Colours are the provider's true-colour rendering, not edited. The photograph is shown as captured on that
date: buildings, roads and vegetation in it may differ from today and from the OpenStreetMap content of the pack.
",
        id = s.id,
        date = m.acquired,
        datetime = s.datetime,
        cloud = s.cloud_pct,
        href = s.href,
        w = img.imagery.width_px,
        h = img.imagery.height_px,
        epsg = img.utm,
    )
}

/// `text` with its imagery section (from [`ATTRIBUTION_HEADING`] to the end) replaced by `section`.
pub fn with_section(text: &str, section: &str) -> String {
    let base = match text.find(ATTRIBUTION_HEADING) {
        Some(i) => &text[..i],
        None => text,
    };
    format!("{}\n\n{section}", base.trim_end())
}

fn with_notice(attribution: &str, year: &str) -> String {
    let mut lines: Vec<&str> = attribution.lines().filter(|l| !l.starts_with(NOTICE)).collect();
    let notice = format!("{NOTICE} {year}");
    lines.push(&notice);
    lines.join("\n")
}

fn with_description(desc: &str, acquired: &str) -> String {
    let base = match desc.find(DESCRIPTION_MARK) {
        Some(i) => &desc[..i],
        None => desc,
    };
    format!("{}{DESCRIPTION_MARK} (10 m, acquired {acquired}) is included for display.", base.trim_end())
}

/// The summary's `imagery` block.
pub fn summary_block(img: &FieldImage, retrieved: &str, max_cloud: f64) -> Value {
    let s = &img.choice.scene;
    json!({
        "source": SOURCE,
        "scene_id": s.id,
        "acquired": img.imagery.meta.acquired,
        "datetime": s.datetime,
        "cloud_cover_pct": (s.cloud_pct * 1000.0).round() / 1000.0,
        "href": s.href,
        "epsg": img.utm,
        "stac_collection": COLLECTION,
        "date_range": [img.range.start, img.range.end],
        "max_cloud_pct": max_cloud,
        "candidates": img.choice.candidates,
        "covering_field": img.choice.covering,
        "qualifying": img.choice.qualifying,
        "growing_season": s.in_growing_season(),
        "rule": CHOICE_RULE,
        "width_px": img.imagery.width_px,
        "height_px": img.imagery.height_px,
        "gsd_m": f64::from(img.imagery.meta.gsd_mm) / 1000.0,
        "png_bytes": img.png.len(),
        "json_bytes": img.json.len(),
        "nodata_px": img.nodata_px,
        "source_window_px": [img.window_px.0, img.window_px.1],
        "downloaded_bytes": img.fetched_bytes,
        "retrieved": retrieved,
        "resampling": "inverse mapping per output pixel (local transverse Mercator -> lon/lat -> scene UTM zone), bilinear",
        "attribution": img.imagery.meta.attribution(),
    })
}

/// Add (or replace) the satellite image of an existing real-terrain pack: the pack is verified first, the image
/// made, the manifest (assets, content hash, description, `geo_source.attribution`) and `ATTRIBUTION.md` rewritten,
/// the new pack verified in a staging folder and swapped in, then the summary updated.
pub fn add_to_pack(opts: &AddOptions, net: &Net) -> Result<AddOutcome, AreaError> {
    const STEP: &str = "imagery-pack";
    let fail = |e: gor_core::pack::PackError| {
        AreaError::new(STEP, format!("the pack does not verify: {e}"), "rebuild the pack (gor-area build) before adding imagery; nothing was changed")
    };
    let pack_dir = &opts.pack;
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
    let bbox = (geo.west_e7 as f64 / 1e7, geo.south_e7 as f64 / 1e7, geo.east_e7 as f64 / 1e7, geo.north_e7 as f64 / 1e7);
    let cache = Cache::new(&opts.cache_dir);
    if !net.offline {
        std::fs::create_dir_all(&opts.cache_dir).map_err(|e| AreaError::io(STEP, "cannot create the cache folder", &opts.cache_dir, &e))?;
    }
    let today = crate::error::today_iso();
    let retrieved = opts.retrieved.clone().unwrap_or_else(|| today.clone());
    let img = field_image(net, &cache, &frame, bounds, bbox, &opts.params, &today)?;

    // ---- the new pack files ----
    net.cancel.check("write")?;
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
    files.insert(IMAGERY_PNG_ASSET_PATH.into(), img.png.clone());
    files.insert(IMAGERY_JSON_ASSET_PATH.into(), img.json.clone());
    let attribution = files.get("ATTRIBUTION.md").map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
    files.insert("ATTRIBUTION.md".into(), with_section(&attribution, &attribution_section(&img, &retrieved)).into_bytes());
    let mut assets: Vec<AssetEntry> =
        files.iter().map(|(path, b)| AssetEntry { path: path.clone(), bytes: b.len() as u64, sha256: sha256_hex(b) }).collect();
    assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let hash = content_hash(&assets);
    let year = img.imagery.meta.acquired.get(..4).unwrap_or("").to_string();
    let mut mv = manifest_value;
    mv["assets"] = json!(assets.iter().map(|a| json!({"path": a.path, "bytes": a.bytes, "sha256": a.sha256})).collect::<Vec<_>>());
    mv["content_hash"] = json!(hash);
    mv["description"] = json!(with_description(&m.description, &img.imagery.meta.acquired));
    mv["geo_source"]["attribution"] = json!(with_notice(&geo.attribution, &year));
    files.insert("manifest.json".into(), stable_json(&mv, true));
    let pack_files = files.len();
    let pack_bytes: usize = files.values().map(Vec::len).sum();
    pack::write_atomic(&files, pack_dir, true, net.cancel, &mut |step| {
        ev(net, if step == "write" { "write" } else { "verify" }, if step == "write" { "writing the pack" } else { "verifying the pack" }, 0, 1);
    })?;
    ev(net, "verify", format!("imagery {} added, content hash {}", img.imagery.meta.scene_id, &hash[..12]), 1, 1);

    // ---- the summary ----
    let block = summary_block(&img, &retrieved, opts.params.max_cloud);
    let summary_path = match &opts.summary {
        Some(p) => Some(p.clone()),
        None => {
            let parent = pack_dir.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            Some(parent.join(format!("{}.summary.json", m.exercise_id))).filter(|p| p.exists())
        }
    };
    if let Some(p) = &summary_path {
        update_summary(p, &hash, &block, pack_files, pack_bytes)?;
    }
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

/// Synthetic inputs for tests (no network): a UTM GeoTIFF laid out like a Sentinel-2 TCI file and STAC items.
pub mod testing {
    use super::*;
    use tiff::encoder::compression::DeflateLevel;
    use tiff::encoder::{Compression, TiffEncoder, colortype};
    use tiff::tags::Predictor;

    /// A synthetic image file and its grid (area convention, 10 m pixels).
    pub struct SyntheticCog {
        pub bytes: Vec<u8>,
        pub left: f64,
        pub top: f64,
        pub width: u32,
        pub height: u32,
    }

    impl SyntheticCog {
        /// The source pixel holding UTM `(e, n)`.
        pub fn pixel_of(&self, e: f64, n: f64) -> (u32, u32) {
            (((e - self.left) / 10.0).floor() as u32, ((self.top - n) / 10.0).floor() as u32)
        }
        /// UTM centre of source pixel `(c, r)`.
        pub fn centre_of(&self, c: u32, r: u32) -> (f64, f64) {
            (self.left + (f64::from(c) + 0.5) * 10.0, self.top - (f64::from(r) + 0.5) * 10.0)
        }
    }

    /// An 8-bit RGB GeoTIFF in UTM `epsg` with 10 m pixels covering the local rectangle `field` (x0, y0, x1, y1 metres
    /// in `frame`) plus `margin_m`, DEFLATE with the horizontal predictor in 16-row strips (the real files use 1024 px
    /// tiles; the reader handles both). `paint(col, row)` gives each pixel's colour.
    pub fn utm_cog(frame: &Frame, field: (f64, f64, f64, f64), epsg: u32, margin_m: f64, paint: &dyn Fn(u32, u32) -> [u8; 3]) -> SyntheticCog {
        let utm = Utm::from_epsg(epsg).expect("a UTM zone");
        let (mut emin, mut emax, mut nmin, mut nmax) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for k in 0..=16 {
            let t = f64::from(k) / 16.0;
            let (x, y) = (field.0 + (field.2 - field.0) * t, field.1 + (field.3 - field.1) * t);
            for (px, py) in [(x, field.1), (x, field.3), (field.0, y), (field.2, y)] {
                let (lon, lat) = frame.to_lonlat(px, py);
                let (e, n) = utm.forward(lon, lat);
                emin = emin.min(e);
                emax = emax.max(e);
                nmin = nmin.min(n);
                nmax = nmax.max(n);
            }
        }
        let left = ((emin - margin_m) / 10.0).floor() * 10.0;
        let top = ((nmax + margin_m) / 10.0).ceil() * 10.0;
        let width = ((emax + margin_m - left) / 10.0).ceil() as u32;
        let height = ((top - (nmin - margin_m)) / 10.0).ceil() as u32;
        let mut data = Vec::with_capacity((width * height * 3) as usize);
        for r in 0..height {
            for c in 0..width {
                data.extend_from_slice(&paint(c, r));
            }
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut enc = TiffEncoder::new(&mut buf)
                .expect("encoder")
                .with_compression(Compression::Deflate(DeflateLevel::Fast))
                .with_predictor(Predictor::Horizontal);
            let mut img = enc.new_image::<colortype::RGB8>(width, height).expect("image");
            img.rows_per_strip(16).expect("strips");
            img.encoder().write_tag(Tag::ModelPixelScaleTag, &[10.0f64, 10.0, 0.0][..]).expect("scale");
            img.encoder().write_tag(Tag::ModelTiepointTag, &[0.0f64, 0.0, 0.0, left, top, 0.0][..]).expect("tiepoint");
            let code = u16::try_from(epsg).expect("EPSG fits a GeoKey");
            img.encoder()
                .write_tag(Tag::GeoKeyDirectoryTag, &[1u16, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, code][..])
                .expect("geokeys");
            img.write_data(&data).expect("data");
        }
        SyntheticCog { bytes: buf.into_inner(), left, top, width, height }
    }

    /// One Sentinel-2 L2A STAC item as Earth Search returns it (the fields this module reads).
    pub fn stac_item(id: &str, datetime: &str, cloud: f64, epsg: u32, href: &str, ring: &[(f64, f64)]) -> Value {
        let mut coords: Vec<Value> = ring.iter().map(|(lon, lat)| json!([lon, lat])).collect();
        if let Some(first) = coords.first().cloned() {
            coords.push(first);
        }
        json!({
            "type": "Feature", "stac_version": "1.0.0", "id": id, "collection": COLLECTION,
            "geometry": {"type": "Polygon", "coordinates": [coords]},
            "properties": {"datetime": datetime, "eo:cloud_cover": cloud, "proj:epsg": epsg},
            "assets": {"visual": {"href": href, "type": "image/tiff; application=geotiff; profile=cloud-optimized"}},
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

    fn scene(id: &str, date: &str, cloud: f64, ring: &[(f64, f64)]) -> Scene {
        Scene {
            id: id.into(),
            datetime: format!("{date}T08:46:30Z"),
            cloud_pct: cloud,
            epsg: Some(32636),
            href: format!("https://example.test/{id}/TCI.tif"),
            footprint: vec![ring.to_vec()],
        }
    }

    const BIG: [(f64, f64); 4] = [(35.0, 49.0), (37.0, 49.0), (37.0, 51.0), (35.0, 51.0)];
    const SMALL: [(f64, f64); 4] = [(36.0, 49.0), (36.1, 49.0), (36.1, 51.0), (36.0, 51.0)];

    fn field() -> Vec<(f64, f64)> {
        vec![(36.2, 49.95), (36.3, 49.95), (36.3, 50.03), (36.2, 50.03)]
    }

    fn range() -> DateRange {
        DateRange::parse("2024-11-29/2026-11-29").unwrap()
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
    fn the_least_cloudy_growing_season_scene_that_covers_the_field_wins() {
        let scenes = vec![
            scene("A", "2025-07-01", 4.0, &BIG),
            scene("B", "2025-08-01", 0.5, &BIG),
            scene("C", "2025-08-02", 0.1, &SMALL),  // does not hold the field
            scene("D", "2025-01-15", 0.01, &BIG),   // winter
            scene("E", "2026-06-01", 0.5, &BIG),    // ties with B: the more recent wins
            scene("F", "2025-06-01", 30.0, &BIG),   // too cloudy
        ];
        let c = choose_scene(&scenes, &field(), 10.0, &range()).unwrap();
        assert_eq!(c.scene.id, "E");
        assert_eq!((c.candidates, c.covering, c.qualifying), (6, 5, 4));
        // Without growing-season candidates, the winter one is taken.
        let c = choose_scene(&scenes[3..4], &field(), 10.0, &range()).unwrap();
        assert_eq!(c.scene.id, "D");
    }

    #[test]
    fn no_scene_too_cloudy_or_none_covering_is_a_clear_error() {
        let e = choose_scene(&[], &field(), 10.0, &range()).unwrap_err();
        assert!(e.message.contains("no Sentinel-2 L2A scene") && e.remedy.contains("--date-range"), "{e}");
        let e = choose_scene(&[scene("C", "2025-08-02", 0.1, &SMALL)], &field(), 10.0, &range()).unwrap_err();
        assert!(e.message.contains("none holds the whole field"), "{e}");
        let e = choose_scene(&[scene("F", "2025-06-01", 30.4, &BIG), scene("G", "2025-06-02", 55.0, &BIG)], &field(), 10.0, &range()).unwrap_err();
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
    }

    #[test]
    fn parsing_items_reads_epsg_from_either_field_and_skips_unusable_ones() {
        let doc = json!({"features": [
            {"id": "S2A_1", "geometry": {"type": "Polygon", "coordinates": [[[35, 49], [37, 49], [37, 51], [35, 49]]]},
             "properties": {"datetime": "2025-07-01T08:00:00Z", "eo:cloud_cover": 1.5, "proj:epsg": 32636},
             "assets": {"visual": {"href": "https://x/TCI.tif"}}},
            {"id": "S2A_2", "geometry": {"type": "MultiPolygon", "coordinates": [[[[35, 49], [37, 49], [37, 51]]], [[[1, 1], [2, 1], [2, 2]]]]},
             "properties": {"datetime": "2025-07-02T08:00:00Z", "eo:cloud_cover": 0},
             "assets": {"visual": {"href": "https://x/TCI2.tif", "proj:code": "EPSG:32637"}}},
            {"id": "S2A_3", "geometry": {"type": "Polygon", "coordinates": [[[35, 49], [37, 49], [37, 51]]]},
             "properties": {"datetime": "2025-07-03T08:00:00Z", "eo:cloud_cover": 0}, "assets": {}},
        ]});
        let (s, skipped) = parse_scenes(&doc);
        assert_eq!(skipped, 1);
        assert_eq!((s[0].epsg, s[1].epsg), (Some(32636), Some(32637)));
        assert_eq!(s[1].footprint.len(), 2);
        assert_eq!(s[0].date(), "2025-07-01");
        assert!(s[0].in_growing_season());
    }

    #[test]
    fn sections_and_notices_are_replaced_not_repeated() {
        let base = "# Attribution\n\n## 3. Frame\n\ntext\n";
        let once = with_section(base, &format!("{ATTRIBUTION_HEADING}\n\nfirst\n"));
        let twice = with_section(&once, &format!("{ATTRIBUTION_HEADING}\n\nsecond\n"));
        assert_eq!(twice, format!("# Attribution\n\n## 3. Frame\n\ntext\n\n{ATTRIBUTION_HEADING}\n\nsecond\n"));
        let a = with_notice("DEM credit.\nOSM credit", "2025");
        assert_eq!(with_notice(&a, "2026"), "DEM credit.\nOSM credit\nContains modified Copernicus Sentinel data 2026");
        let d = with_description("Real terrain. Indicative only.", "2025-08-01");
        assert_eq!(with_description(&d, "2026-06-01"), "Real terrain. Indicative only. A Copernicus Sentinel-2 true-colour satellite image (10 m, acquired 2026-06-01) is included for display.");
    }
}
