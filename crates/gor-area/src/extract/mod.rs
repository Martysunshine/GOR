//! The offline OpenStreetMap source: a one-time download of a Geofabrik regional extract (`download`), a streaming
//! index of it on disk (`index`), and queries that serve any area or map viewport locally in milliseconds
//! (this module). The query results have the same JSON shape as the Overpass answers they replace, so the pack
//! builder and the viewport run unchanged on either source.

pub mod download;
pub mod index;
pub mod md5;
pub mod model;
pub mod pbf;
pub mod testing;

use crate::error::{AreaError, Reporter};
use crate::osm::BBox;
use model::{Rec, T_NODE, T_REL, T_WAY, TILE_E7, centre_of, files_for_class, in_class, touches_bbox};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The default download address: Geofabrik redirects `-latest` to the current dated file.
pub const DEFAULT_URL: &str = "https://download.geofabrik.de/europe/ukraine-latest.osm.pbf";

/// How a run uses the extract index.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ExtractMode {
    /// No extract.
    Off,
    /// Live Overpass first; the extract answers only when Overpass fails and the extract covers the area.
    Fallback,
    /// Only the extract (no Overpass request is made).
    Only,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SourceChoice {
    /// The extract index when present and consistent, else Overpass.
    Auto,
    Extract,
    Overpass,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub osm_timestamp: String,
    pub source_file: String,
    pub source_bytes: u64,
    pub source_md5: String,
    pub attribution: String,
    pub tiles: usize,
    pub tile_files: u64,
    pub stats: Value,
    /// Area the extract covers: west, south, east, north in 1e-7 degree.
    pub coverage_e7: Option<(i64, i64, i64, i64)>,
    /// Index format version (1 has no map-layer elements).
    pub version: u32,
}

/// An opened index (`<cache>/extract/`).
#[derive(Clone, Debug)]
pub struct ExtractIndex {
    dir: PathBuf,
    pub manifest: Manifest,
}

fn bad(step: &'static str, dir: &Path, why: impl std::fmt::Display) -> AreaError {
    AreaError::new(
        step,
        format!("the extract index in {} is not usable: {why}", dir.display()),
        "run `gor-area extract index --pbf <file> --cache-dir <dir>` again, or use --source overpass",
    )
}

impl ExtractIndex {
    /// Open `<cache_dir>/extract/`, checking that the manifest is complete and the tile grid matches this build.
    pub fn open(cache_dir: &Path) -> Result<ExtractIndex, AreaError> {
        let dir = index::extract_dir(cache_dir);
        let mp = dir.join("manifest.json");
        let text = std::fs::read_to_string(&mp).map_err(|e| {
            AreaError::new(
                "extract",
                format!("no extract index at {} ({e})", dir.display()),
                "run `gor-area extract download` then `gor-area extract index --pbf <file> --cache-dir <dir>`, or use --source overpass",
            )
        })?;
        let v: Value = serde_json::from_str(&text).map_err(|e| bad("extract", &dir, format!("manifest.json is damaged ({e})")))?;
        let version = v["version"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
        if !(index::MIN_INDEX_VERSION..=index::INDEX_VERSION).contains(&version) {
            return Err(bad(
                "extract",
                &dir,
                format!("it has version {}, this tool reads versions {} to {}", v["version"], index::MIN_INDEX_VERSION, index::INDEX_VERSION),
            ));
        }
        if v["complete"] != json!(true) {
            return Err(bad("extract", &dir, "the index run did not finish"));
        }
        if v["tile_e7"] != json!(TILE_E7) {
            return Err(bad("extract", &dir, "it uses a different tile grid"));
        }
        let s = |p: &str| v.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
        let tiles = v["tile_counts"].as_object().map_or(0, serde_json::Map::len);
        if let Some(first) = v["tile_counts"].as_object().and_then(|m| m.keys().next()) {
            let mut it = first.split('_').filter_map(|x| x.parse::<i64>().ok());
            if let (Some(ix), Some(iy)) = (it.next(), it.next()) {
                let counts = &v["tile_counts"][first.as_str()];
                let kinds = counts.as_array().map_or(0, Vec::len).min(model::FILE_LETTER.len());
                for f in 0..kinds as u8 {
                    if counts[f as usize].as_u64().unwrap_or(0) > 0 && !index::tile_path(&dir, ix, iy, f).exists() {
                        return Err(bad("extract", &dir, format!("tile file {} is missing", index::tile_path(&dir, ix, iy, f).display())));
                    }
                }
            }
        }
        Ok(ExtractIndex {
            dir,
            manifest: Manifest {
                osm_timestamp: s("/osm_timestamp"),
                source_file: s("/source/file"),
                source_bytes: v.pointer("/source/bytes").and_then(Value::as_u64).unwrap_or(0),
                source_md5: s("/source/md5"),
                attribution: s("/attribution"),
                tiles,
                tile_files: v["tile_files"].as_u64().unwrap_or(0),
                stats: v["stats"].clone(),
                coverage_e7: {
                    let c = v["coverage_e7"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect::<Vec<_>>());
                    c.filter(|c| c.len() == 4).map(|c| (c[0], c[1], c[2], c[3]))
                },
                version,
            },
        })
    }

    /// Does the extract cover the whole box? (The PBF header's box, else the extent of the indexed tiles.)
    pub fn covers(&self, b: &BBox) -> bool {
        let e7 = |v: f64| (v * 1e7).round() as i64;
        self.manifest.coverage_e7.is_some_and(|(w, s, e, n)| w <= e7(b.west) && s <= e7(b.south) && e >= e7(b.east) && n >= e7(b.north))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// `2026-11-27T21:21:00Z`, or empty when the PBF header had no replication timestamp.
    pub fn timestamp(&self) -> &str {
        &self.manifest.osm_timestamp
    }

    /// `Extract: Geofabrik GmbH, 2026-11-27`.
    pub fn source_note(&self) -> String {
        format!("Extract: Geofabrik GmbH, {}", self.manifest.osm_timestamp.get(..10).unwrap_or("date unknown"))
    }

    /// All records of one tile file (empty when the tile has none).
    pub fn read_tile(&self, step: &'static str, ix: i64, iy: i64, file: u8) -> Result<Vec<Rec>, AreaError> {
        let path = index::tile_path(&self.dir, ix, iy, file);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(AreaError::io(step, "cannot read", &path, &e)),
        };
        let damaged = |why: String| {
            AreaError::new(step, format!("{}: damaged index tile ({why})", path.display()), "run `gor-area extract index` again")
        };
        if bytes.len() < 13 || &bytes[..4] != index::TILE_MAGIC {
            return Err(damaged("bad header".into()));
        }
        let count = u32::from_le_bytes(bytes[5..9].try_into().expect("4")) as usize;
        let raw_len = u32::from_le_bytes(bytes[9..13].try_into().expect("4")) as usize;
        let mut payload = Vec::with_capacity(raw_len);
        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&bytes[13..]), &mut payload).map_err(|e| damaged(e.to_string()))?;
        if payload.len() != raw_len {
            return Err(damaged("wrong length".into()));
        }
        let mut out = Vec::with_capacity(count);
        let mut p = 0usize;
        while p < payload.len() {
            let (mut len, mut shift) = (0usize, 0);
            loop {
                let b = *payload.get(p).ok_or_else(|| damaged("truncated".into()))?;
                p += 1;
                len |= usize::from(b & 0x7f) << shift;
                if b & 0x80 == 0 {
                    break;
                }
                shift += 7;
            }
            let body = payload.get(p..p + len).ok_or_else(|| damaged("truncated".into()))?;
            out.push(Rec::decode(body).map_err(|e| damaged(e.to_string()))?);
            p += len;
        }
        if out.len() != count {
            return Err(damaged("wrong record count".into()));
        }
        Ok(out)
    }

    fn tile_range(bbox: (f64, f64, f64, f64)) -> (i64, i64, i64, i64) {
        let e7 = |v: f64| (v * 1e7).round() as i64;
        (e7(bbox.0).div_euclid(TILE_E7), e7(bbox.1).div_euclid(TILE_E7), e7(bbox.2).div_euclid(TILE_E7), e7(bbox.3).div_euclid(TILE_E7))
    }

    fn collect(&self, step: &'static str, class: &str, bbox: (f64, f64, f64, f64)) -> Result<BTreeMap<(u8, i64), Rec>, AreaError> {
        let (x0, y0, x1, y1) = Self::tile_range(bbox);
        if (x1 - x0 + 1) * (y1 - y0 + 1) > 20_000 {
            return Err(AreaError::new(step, "the area is too large for the extract index", "ask for a smaller area"));
        }
        let mut out: BTreeMap<(u8, i64), Rec> = BTreeMap::new();
        for iy in y0..=y1 {
            for ix in x0..=x1 {
                for &f in files_for_class(class) {
                    for r in self.read_tile(step, ix, iy, f)? {
                        if in_class(class, &r) && touches_bbox(&r, bbox.0, bbox.1, bbox.2, bbox.3) {
                            out.insert((r.kind, r.id), r);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn doc(&self, recs: BTreeMap<(u8, i64), Rec>, class: &str) -> Value {
        let elements: Vec<Value> = recs.values().map(|r| element_json(r, class)).collect();
        json!({"version": 0.6, "osm3s": {"timestamp_osm_base": self.manifest.osm_timestamp}, "elements": elements})
    }

    /// The Overpass-shaped document of one query class (`osm::CLASSES`) for a box.
    pub fn class_doc(&self, class: &str, bbox: BBox) -> Result<Value, AreaError> {
        let step = crate::osm::step_of(class);
        if crate::osm::is_layer_class(class) && self.manifest.version < 2 {
            return Err(AreaError::new(
                step,
                format!(
                    "the extract index in {} (version {}) was built before map layers were supported, so it cannot answer '{class}'",
                    self.dir.display(),
                    self.manifest.version
                ),
                "run `gor-area extract index --pbf <file> --cache-dir <dir>` again, use --source overpass, or pass --no-layers",
            ));
        }
        let recs = self.collect(step, class, (bbox.west, bbox.south, bbox.east, bbox.north))?;
        Ok(self.doc(recs, class))
    }

    /// One document for the whole viewport request: every element of the listed tiles (the shape of
    /// `viewport::VIEWPORT_CLASS` answers, with `out geom tags center`).
    pub fn viewport_doc(&self, tiles: &[(i64, i64)]) -> Result<Value, AreaError> {
        let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
        for &(ix, iy) in tiles {
            x0 = x0.min(ix);
            x1 = x1.max(ix);
            y0 = y0.min(iy);
            y1 = y1.max(iy);
        }
        if tiles.is_empty() {
            return Ok(self.doc(BTreeMap::new(), "viewport"));
        }
        let d = |v: i64| v as f64 / 1e7;
        let bbox = (d(x0 * TILE_E7), d(y0 * TILE_E7), d((x1 + 1) * TILE_E7), d((y1 + 1) * TILE_E7));
        let recs = self.collect("viewport", "viewport", bbox)?;
        Ok(self.doc(recs, "viewport"))
    }
}

fn ll(p: (i32, i32)) -> Value {
    json!({"lat": f64::from(p.0) / 1e7, "lon": f64::from(p.1) / 1e7})
}

/// The Overpass JSON element for a stored record, in the output mode of the class's query.
pub fn element_json(r: &Rec, class: &str) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("type".into(), json!(match r.kind { T_NODE => "node", T_WAY => "way", _ => "relation" }));
    o.insert("id".into(), json!(r.id));
    let centre_only = class == "substations";
    let with_centre = centre_only || class == "viewport";
    match r.kind {
        T_NODE => {
            let p = r.pts.first().copied().unwrap_or((0, 0));
            o.insert("lat".into(), json!(f64::from(p.0) / 1e7));
            o.insert("lon".into(), json!(f64::from(p.1) / 1e7));
        }
        _ => {
            if with_centre && let Some((lat, lon)) = centre_of(r) {
                o.insert("center".into(), json!({"lat": lat, "lon": lon}));
            }
            if !centre_only {
                if r.kind == T_WAY {
                    o.insert("nodes".into(), json!(r.nodes));
                    o.insert("geometry".into(), Value::Array(r.pts.iter().map(|p| ll(*p)).collect()));
                } else if r.kind == T_REL {
                    let m: Vec<Value> = r
                        .members
                        .iter()
                        .map(|m| json!({"type": "way", "ref": m.id, "role": m.role, "geometry": m.pts.iter().map(|p| ll(*p)).collect::<Vec<_>>()}))
                        .collect();
                    o.insert("members".into(), Value::Array(m));
                }
            }
        }
    }
    if !r.tags.is_empty() {
        o.insert("tags".into(), json!(r.tags));
    }
    Value::Object(o)
}

/// Choose the OSM source for a run. `extract_dir` is the `--cache-dir` that `extract index` was given.
/// `auto` keeps live Overpass first and uses a registered extract only as the fallback.
pub fn select(choice: SourceChoice, extract_dir: &Path, rep: &dyn Reporter) -> Result<(Option<ExtractIndex>, ExtractMode), AreaError> {
    match choice {
        SourceChoice::Overpass => Ok((None, ExtractMode::Off)),
        SourceChoice::Extract => Ok((Some(ExtractIndex::open(extract_dir)?), ExtractMode::Only)),
        SourceChoice::Auto => match ExtractIndex::open(extract_dir) {
            Ok(ix) => Ok((Some(ix), ExtractMode::Fallback)),
            Err(e) => {
                if extract_dir.join("extract").exists() {
                    rep.note(&format!("  the extract index is not usable ({}); using Overpass only", e.message));
                }
                Ok((None, ExtractMode::Off))
            }
        },
    }
}
