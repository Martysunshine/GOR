//! OSM elements -> the world of the pack: towers, poles, substations, buildings, one road route,
//! one air path along a real power line, stops and landmarks. Port of the Python
//! `prepare_area.py` data handling, generalised for any area (no line, no road, dense towns).
//!
//! Scope: civilian infrastructure inspection only. Military features are excluded with a buffer,
//! operator names are never copied, nothing is ranked or targeted.

use crate::dem::Dem;
use crate::error::AreaError;
use crate::geo::{self, BufferedSet, Pt, Shape};
use crate::osm::{Element, LatLon, OsmDoc, name_of, parse_metres};
use crate::proj::Frame;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

// Fixed parameters of the lattice (the frozen contract: gor_core::terrain::ChunkSpec).
pub const CELL_MM: i64 = 30_000;
pub const CELLS_PER_SIDE: i64 = 64;
pub const Z_QUANTUM_MM: i64 = 100;
pub const Z_MIN_MM: i64 = -100_000;
pub const Z_MAX_MM: i64 = 3_000_000;
pub const CHUNK_MM: i64 = CELL_MM * CELLS_PER_SIDE;

// Entity limits.
pub const MIN_BUILDING_M2: f64 = 12.0;
pub const MAX_BUILDING_M2: f64 = 2000.0;
pub const DEFAULT_BUILDING_H_M: f64 = 6.0;
/// Class default of garages, sheds, kiosks and other single-storey structures.
pub const SMALL_BUILDING_H_M: f64 = 3.0;
const SMALL_BUILDINGS: [&str; 9] = ["garage", "garages", "shed", "carport", "kiosk", "hut", "roof", "container", "toilets"];
pub const LEVEL_H_M: f64 = 3.0;
pub const ROOF_LEVEL_H_M: f64 = 1.5;
/// Stored building heights are clamped to this range (metres).
pub const BUILDING_H_RANGE_M: (f64, f64) = (2.5, 120.0);
// Height estimate from the Copernicus surface model (see `dsm_height_estimate`).
/// Footprints smaller than this are not resolved by a 30 m surface model: class default instead.
pub const DSM_MIN_FOOTPRINT_M2: f64 = 150.0;
/// Inside samples: a grid of this spacing (or finer for large footprints: at most ~64 cells), plus the centroid.
pub const DSM_INSIDE_STEP_M: f64 = 3.0;
/// Ground samples: rings this far beyond half the footprint's long side, 24 directions each.
pub const DSM_RING_OFFSETS_M: [f64; 4] = [15.0, 30.0, 45.0, 60.0];
pub const DSM_HIGH_PERCENTILE: f64 = 0.9;
pub const DSM_LOW_PERCENTILE: f64 = 0.1;
/// Estimates outside this range are below confidence (class default instead).
pub const DSM_ESTIMATE_RANGE_M: (f64, f64) = (3.0, 120.0);
/// Above this the difference is a surface-model artefact or terrain, not a building.
pub const DSM_IMPLAUSIBLE_M: f64 = 150.0;
pub const TOWER_DEFAULT_H_M: f64 = 30.0;
pub const POLE_DEFAULT_H_M: f64 = 9.0;
pub const TOWER_RADIUS_MM: i64 = 400;
pub const POLE_RADIUS_MM: i64 = 150;
pub const POLE_SPACING_M: f64 = 100.0;
/// A line with fewer poles than this inside the area keeps all of them (it would vanish otherwise).
pub const SHORT_LINE_POLES: usize = 5;
pub const MAX_POLES: usize = 300;
pub const MAX_SUBSTATIONS: usize = 200;
pub const MILITARY_BUFFER_M: f64 = 150.0;
pub const SUBSTATION_BOX_MM: (i64, i64, i64) = (20_000, 12_000, 6_000);

// Route and air path.
pub const ROUTE_MIN_M: f64 = 1000.0;
pub const ROUTE_MAX_M: f64 = 8000.0;
pub const SEGMENT_MAX_M: f64 = 990.0;
pub const MIN_VERTEX_SPACING_M: f64 = 5.0;
pub const SIMPLIFY_TOL_M: f64 = 1.0;
pub const AIR_MIN_TOWERS: usize = 3;
pub const AIR_CLEARANCE_M: f64 = 45.0;
pub const AIR_REQUIRED_M: f64 = 42.0;
pub const AIR_SAMPLE_M: f64 = 8.0;
pub const STOP_DWELL_TICKS: i64 = 5;
pub const STOP_SPACING_M: f64 = 150.0;
pub const MAX_STOPS: usize = 12;

const DEPOT_BUILDINGS: [&str; 3] = ["industrial", "warehouse", "service"];
const EXCLUDED_BUILDINGS: [&str; 3] = ["bunker", "military", "barracks"];

/// Python-style `round` (ties to even).
fn rte(v: f64) -> i64 {
    v.round_ties_even() as i64
}

pub fn mm(v: f64) -> i64 {
    rte(v * 1000.0)
}

/// Metres to millimetres on the 0.1 m height quantum, clamped to `[lo, hi]` metres.
pub fn quantise_mm(metres: f64, lo: f64, hi: f64) -> i64 {
    rte(metres.clamp(lo, hi) * 10.0) * 100
}

/// The stored heights (`q` in 0.1 m) of the whole lattice and the exact integer bilinear used by
/// `gor_core::terrain::Terrain::height_mm_at`.
#[derive(Clone, Debug)]
pub struct TerrainGrid {
    /// `[j * n_i + i]`, south row first.
    pub q: Vec<i64>,
    pub n_i: usize,
    pub n_j: usize,
    /// Global sample index of `q[0]`.
    pub i0: i64,
    pub j0: i64,
}

impl TerrainGrid {
    pub fn at(&self, i: usize, j: usize) -> i64 {
        self.q[j * self.n_i + i]
    }

    pub fn height_mm_at(&self, x_mm: i64, y_mm: i64) -> i64 {
        let (i, fx) = (x_mm.div_euclid(CELL_MM), x_mm.rem_euclid(CELL_MM));
        let (j, fy) = (y_mm.div_euclid(CELL_MM), y_mm.rem_euclid(CELL_MM));
        let (i, j) = (i - self.i0, j - self.j0);
        let mut acc: i128 = 0;
        for (di, dj, w) in [
            (0, 0, (CELL_MM - fx) * (CELL_MM - fy)),
            (1, 0, fx * (CELL_MM - fy)),
            (0, 1, (CELL_MM - fx) * fy),
            (1, 1, fx * fy),
        ] {
            if w != 0 {
                let (ii, jj) = ((i + di).clamp(0, self.n_i as i64 - 1), (j + dj).clamp(0, self.n_j as i64 - 1));
                acc += i128::from(self.at(ii as usize, jj as usize) * Z_QUANTUM_MM) * i128::from(w);
            }
        }
        let denom = i128::from(CELL_MM) * i128::from(CELL_MM);
        (if acc >= 0 { (acc + denom / 2) / denom } else { -((-acc + denom / 2) / denom) }) as i64
    }
}

/// The OSM documents of one build.
#[derive(Default)]
pub struct OsmSet {
    pub towers: OsmDoc,
    pub poles: OsmDoc,
    pub lines: OsmDoc,
    pub substations: OsmDoc,
    pub buildings: OsmDoc,
    pub roads: OsmDoc,
    pub places: OsmDoc,
    pub military: OsmDoc,
    // Map layers only (empty when the build has no layers).
    pub landcover: OsmDoc,
    pub streets: OsmDoc,
    pub rail_water: OsmDoc,
    pub trees: OsmDoc,
}

impl OsmSet {
    /// The newest `timestamp_osm_base` of all classes.
    pub fn base_timestamp(&self) -> String {
        [
            &self.towers, &self.poles, &self.lines, &self.substations, &self.buildings, &self.roads, &self.places, &self.military,
            &self.landcover, &self.streets, &self.rail_water, &self.trees,
        ]
        .iter()
        .map(|d| d.timestamp.as_str())
        .filter(|s| !s.is_empty())
        .max()
        .unwrap_or("unknown")
        .to_string()
    }
}

pub struct WorldInput<'a> {
    pub frame: &'a Frame,
    /// Covered rectangle in local metres: `(x0, y0, x1, y1)`.
    pub rect: (f64, f64, f64, f64),
    /// The stored terrain (bare-earth corrected in a normal build): entities stand on it, building heights are
    /// measured from it.
    pub terrain: &'a TerrainGrid,
    /// The uncorrected surface model on the same lattice (buildings and canopy included), used for the air path's
    /// clearance; `None` uses `terrain`.
    pub surface: Option<&'a TerrainGrid>,
    pub osm: &'a OsmSet,
    /// Optional ceiling on the number of buildings; `None` keeps every usable footprint.
    pub max_buildings: Option<usize>,
    /// The Copernicus surface model, for building heights that are not mapped (`None`: class defaults).
    pub dem: Option<&'a Dem>,
}

/// The military features of a build as a buffered set (tags `military=*`, `landuse=military`,
/// `building=bunker|military|barracks`, plus [`MILITARY_BUFFER_M`]), and how many features there were.
pub fn military_set(frame: &Frame, military: &OsmDoc) -> (BufferedSet, usize) {
    let mut mil = BufferedSet::new(MILITARY_BUFFER_M);
    let mut mil_features = 0usize;
    for el in &military.elements {
        mil_features += 1;
        match el.kind.as_str() {
            "node" => {
                if let Some(p) = el.position() {
                    mil.push(Shape::Point(frame.to_local(p.lon, p.lat)));
                }
            }
            "way" => {
                if let Some(g) = &el.geometry {
                    let pts: Vec<Pt> = project(frame, g).into_iter().flatten().collect();
                    if pts.len() >= 3 && pts.first() == pts.last() {
                        mil.push(Shape::Area(pts));
                    } else if pts.len() >= 2 {
                        mil.push(Shape::Line(pts));
                    }
                }
            }
            "relation" => {
                for m in &el.members {
                    if let Some(g) = &m.geometry {
                        let pts: Vec<Pt> = project(frame, g).into_iter().flatten().collect();
                        if pts.len() >= 4 && pts.first() == pts.last() {
                            mil.push(Shape::Area(pts));
                        } else if pts.len() >= 2 {
                            mil.push(Shape::Line(pts));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (mil, mil_features)
}

#[derive(Debug)]
pub struct WorldResult {
    /// `world.json` content.
    pub world: Value,
    /// Counts and facts for the summary file.
    pub summary: Value,
    pub towers: usize,
    pub buildings_kept: usize,
    pub has_route: bool,
    pub has_air_path: bool,
    pub notes: Vec<String>,
}

struct Tower {
    id: i64,
    x: f64,
    y: f64,
    tags: BTreeMap<String, String>,
    h_mm: i64,
}

struct Building {
    id: String,
    kind: &'static str,
    name: String,
    centre: Pt,
    long: f64,
    short: f64,
    yaw_deg: f64,
    /// Height from the tags, when they give one.
    tagged: Option<(f64, HeightSource)>,
    /// Class default (plus any mapped roof).
    default_h_m: f64,
    /// Footprint ring without the closing point (for the surface-model estimate).
    ring: Vec<Pt>,
}

/// Which rule gave a building its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeightSource {
    /// The `height` tag.
    Mapped,
    /// `building:levels` (and roof tags).
    Levels,
    /// Estimated from the Copernicus surface model ([`dsm_height_estimate`]).
    DsmEstimate,
    /// The class default.
    Default,
}

impl HeightSource {
    pub const ALL: [HeightSource; 4] = [HeightSource::Mapped, HeightSource::Levels, HeightSource::DsmEstimate, HeightSource::Default];
    pub fn name(self) -> &'static str {
        match self {
            HeightSource::Mapped => "mapped",
            HeightSource::Levels => "levels",
            HeightSource::DsmEstimate => "dsm_estimate",
            HeightSource::Default => "default",
        }
    }
}

pub(crate) fn is_military_tags(tags: &BTreeMap<String, String>) -> bool {
    tags.contains_key("military")
        || tags.get("landuse").is_some_and(|v| v == "military")
        || tags.get("building").is_some_and(|v| EXCLUDED_BUILDINGS.contains(&v.as_str()))
}

fn inside(rect: (f64, f64, f64, f64), p: Pt) -> bool {
    rect.0 <= p.0 && p.0 < rect.2 && rect.1 <= p.1 && p.1 < rect.3
}

/// Project a geometry list; `None` entries stay `None`.
pub(crate) fn project(frame: &Frame, geom: &[Option<LatLon>]) -> Vec<Option<Pt>> {
    geom.iter().map(|g| g.map(|g| frame.to_local(g.lon, g.lat))).collect()
}

fn roof_m(tags: &BTreeMap<String, String>) -> f64 {
    let get = |k: &str| tags.get(k).map(String::as_str);
    let levels = |k: &str| get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|l| *l > 0.0 && l.is_finite());
    parse_metres(get("roof:height")).or_else(|| levels("roof:levels").map(|l| l * ROOF_LEVEL_H_M)).unwrap_or(0.0)
}

/// Height from the tags: `height` (already includes the roof), else `building:levels` x 3 m plus the roof.
fn tagged_height_m(tags: &BTreeMap<String, String>) -> Option<(f64, HeightSource)> {
    let get = |k: &str| tags.get(k).map(String::as_str);
    if let Some(h) = parse_metres(get("height")).filter(|h| *h > 0.0) {
        return Some((h, HeightSource::Mapped));
    }
    let levels = get("building:levels").and_then(|v| v.trim().parse::<f64>().ok()).filter(|l| *l > 0.0 && l.is_finite())?;
    Some((levels * LEVEL_H_M + roof_m(tags), HeightSource::Levels))
}

/// The class default: 3 m for garages, sheds, kiosks and the like, else 6 m; plus a mapped roof.
fn default_height_m(tags: &BTreeMap<String, String>) -> f64 {
    let small = tags.get("building").is_some_and(|b| SMALL_BUILDINGS.contains(&b.as_str()));
    (if small { SMALL_BUILDING_H_M } else { DEFAULT_BUILDING_H_M }) + roof_m(tags)
}

/// Height and its source from the tags alone (no surface model).
#[cfg(test)]
fn building_height_m(tags: &BTreeMap<String, String>) -> (f64, HeightSource) {
    tagged_height_m(tags).unwrap_or((default_height_m(tags), HeightSource::Default))
}

/// `p`-quantile (nearest rank) of `v`; sorts `v`.
fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * p).round() as usize]
}

/// Least-squares plane `h = a + b dx + c dy` through `(point, height)` samples, relative to `o`.
fn fit_plane(samples: &[(Pt, f64)], o: Pt) -> impl Fn(Pt) -> f64 {
    let (mut n, mut sx, mut sy, mut sxx, mut syy, mut sxy, mut sh, mut sxh, mut syh) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for ((x, y), h) in samples {
        let (dx, dy) = (x - o.0, y - o.1);
        n += 1.0;
        sx += dx;
        sy += dy;
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
        sh += h;
        sxh += dx * h;
        syh += dy * h;
    }
    let det3 = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let a = [[n, sx, sy], [sx, sxx, sxy], [sy, sxy, syy]];
    let rhs = [sh, sxh, syh];
    let d = det3(a);
    let mean = if n > 0.0 { sh / n } else { 0.0 };
    let coef = if d.abs() > 1e-9 {
        let col = |k: usize| {
            let mut m = a;
            for r in 0..3 {
                m[r][k] = rhs[r];
            }
            det3(m) / d
        };
        [col(0), col(1), col(2)]
    } else {
        [mean, 0.0, 0.0]
    };
    move |(x, y): Pt| coef[0] + coef[1] * (x - o.0) + coef[2] * (y - o.1)
}

/// A building's height from the Copernicus surface model, or `None` below confidence.
///
/// With the bare-earth `ground` of the build (see `crate::bare`), the estimate is the high
/// ([`DSM_HIGH_PERCENTILE`]) value of surface minus ground over the inside samples. Without it:
///
/// Inside samples: the surface model (bilinear, at the sample's longitude/latitude) at the footprint centroid and
/// on a [`DSM_INSIDE_STEP_M`] grid inside the footprint. Ground samples: 24 directions on rings
/// [`DSM_RING_OFFSETS_M`] beyond half the long side (out to about 60 m). A plane fitted to the ground samples
/// removes the slope; the estimate is the high ([`DSM_HIGH_PERCENTILE`]) inside residual minus the low
/// ([`DSM_LOW_PERCENTILE`]) ground residual. Below confidence (`None`): a footprint under
/// [`DSM_MIN_FOOTPRINT_M2`] (too small for 30 m posts), any sample without data, or an estimate outside
/// [`DSM_ESTIMATE_RANGE_M`] (larger than [`DSM_IMPLAUSIBLE_M`] is an artefact; up to that it is clamped).
pub fn dsm_height_estimate(frame: &Frame, dem: &Dem, ring: &[Pt], long_m: f64, ground: Option<&TerrainGrid>) -> Option<f64> {
    let area = geo::ring_area(ring);
    if area < DSM_MIN_FOOTPRINT_M2 || ring.len() < 3 {
        return None;
    }
    let sample = |p: Pt| -> Option<(Pt, f64)> {
        let (lon, lat) = frame.to_lonlat(p.0, p.1);
        dem.sample(lon, lat).ok().map(|h| (p, h))
    };
    let c = geo::ring_centroid(ring);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in ring {
        (x0, y0, x1, y1) = (x0.min(p.0), y0.min(p.1), x1.max(p.0), y1.max(p.1));
    }
    let step = DSM_INSIDE_STEP_M.max(area.sqrt() / 8.0);
    let mut inside = vec![sample(c)?];
    let mut y = y0 + step / 2.0;
    while y < y1 {
        let mut x = x0 + step / 2.0;
        while x < x1 {
            if geo::point_in_ring((x, y), ring) {
                inside.push(sample((x, y))?);
            }
            x += step;
        }
        y += step;
    }
    if let Some(g) = ground {
        // Bare-earth ground known: the surface above it.
        let mut above: Vec<f64> = inside.iter().map(|(p, h)| h - g.height_mm_at(mm(p.0), mm(p.1)) as f64 / 1000.0).collect();
        let est = percentile(&mut above, DSM_HIGH_PERCENTILE);
        return (est.is_finite() && (DSM_ESTIMATE_RANGE_M.0..=DSM_IMPLAUSIBLE_M).contains(&est)).then(|| est.min(DSM_ESTIMATE_RANGE_M.1));
    }
    let mut ground = Vec::with_capacity(DSM_RING_OFFSETS_M.len() * 24);
    for off in DSM_RING_OFFSETS_M {
        let r = long_m / 2.0 + off;
        for k in 0..24 {
            let a = f64::from(k) * std::f64::consts::TAU / 24.0;
            ground.push(sample((c.0 + r * a.cos(), c.1 + r * a.sin()))?);
        }
    }
    let plane = fit_plane(&ground, c);
    let mut ins: Vec<f64> = inside.iter().map(|(p, h)| h - plane(*p)).collect();
    let mut gr: Vec<f64> = ground.iter().map(|(p, h)| h - plane(*p)).collect();
    let est = percentile(&mut ins, DSM_HIGH_PERCENTILE) - percentile(&mut gr, DSM_LOW_PERCENTILE);
    if !est.is_finite() || est < DSM_ESTIMATE_RANGE_M.0 || est > DSM_IMPLAUSIBLE_M {
        return None;
    }
    Some(est.min(DSM_ESTIMATE_RANGE_M.1))
}

/// The text written to the summary next to the height counts.
pub const BUILDING_HEIGHT_RULE: &str = "height: the mapped `height` tag (mapped), else `building:levels` x 3 m plus \
`roof:height` or `roof:levels` x 1.5 m (levels), else an estimate from the Copernicus GLO-30 surface model \
(dsm_estimate: the 90th percentile, over the footprint's centroid and a 3 m grid inside it, of the surface model \
minus the bare-earth corrected ground of the pack, which was interpolated from the open ground in a ring just \
outside the footprint; used only for footprints of at least 150 m2 and estimates of 3 to 150 m, clamped to 120 m), \
else the class default (default: 3 m for garages, sheds, kiosks and similar, 6 m \
otherwise, plus a mapped roof). Stored heights are clamped to 2.5-120 m in 0.1 m steps.";

/// Join the outer member ways of a multipolygon into closed rings.
pub(crate) fn assemble_rings(mut parts: Vec<Vec<Pt>>) -> (Vec<Vec<Pt>>, usize) {
    let mut rings = Vec::new();
    let mut open = 0;
    while !parts.is_empty() {
        let mut cur = parts.remove(0);
        loop {
            if cur.len() >= 4 && cur.first() == cur.last() {
                rings.push(cur);
                break;
            }
            let end = *cur.last().unwrap();
            let pos = parts.iter().position(|p| p.first() == Some(&end) || p.last() == Some(&end));
            match pos {
                None => {
                    open += 1;
                    break;
                }
                Some(k) => {
                    let mut next = parts.remove(k);
                    if next.first() != Some(&end) {
                        next.reverse();
                    }
                    cur.extend(next.into_iter().skip(1));
                }
            }
        }
    }
    (rings, open)
}

#[derive(Default)]
struct Excluded(BTreeMap<&'static str, Vec<i64>>);

impl Excluded {
    fn add(&mut self, class: &'static str, id: i64) {
        self.0.entry(class).or_default().push(id);
    }
}

struct Window {
    start: f64,
    key: (usize, usize),
}

/// Every usable building footprint (12-2000 m2, centroid in the field, not military, not in the military buffer, not
/// degenerate) with its tags' height, and the counts of the ones that were not usable.
fn building_candidates(
    frame: &Frame,
    rect: (f64, f64, f64, f64),
    buildings: &OsmDoc,
    mil: &BufferedSet,
    excluded: &mut Excluded,
) -> (Vec<Building>, BTreeMap<&'static str, usize>) {
    let mut b_stats: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut candidates: Vec<Building> = Vec::new();
    let footprint = |id: String,
                      ring: &[Pt],
                      tags: &BTreeMap<String, String>,
                      excluded: &mut Excluded,
                      osm_id: i64,
                      stats: &mut BTreeMap<&'static str, usize>,
                      out: &mut Vec<Building>| {
        let area = geo::ring_area(&ring[..ring.len().saturating_sub(1)]);
        if area <= 0.0 {
            *stats.entry("invalid").or_default() += 1;
            return;
        }
        if area < MIN_BUILDING_M2 {
            *stats.entry("too_small").or_default() += 1;
            return;
        }
        if area > MAX_BUILDING_M2 {
            *stats.entry("too_large").or_default() += 1;
            return;
        }
        let c = geo::ring_centroid(&ring[..ring.len() - 1]);
        if !inside(rect, c) {
            *stats.entry("outside").or_default() += 1;
            return;
        }
        if mil.contains(c) {
            excluded.add("buildings", osm_id);
            return;
        }
        let Some(r) = geo::min_rotated_rect(ring) else {
            *stats.entry("invalid").or_default() += 1;
            return;
        };
        if r.short < 1.5 {
            *stats.entry("degenerate").or_default() += 1;
            return;
        }
        // The entity sits at the box centre, which can lie a metre or so from the ring centroid: it must be on
        // the terrain as well.
        if !inside(rect, r.centre) {
            *stats.entry("outside").or_default() += 1;
            return;
        }
        let btype = tags.get("building").map(String::as_str).unwrap_or("");
        out.push(Building {
            id,
            kind: if DEPOT_BUILDINGS.contains(&btype) { "depot" } else { "building" },
            name: name_of(tags, &["name", "name:en"]),
            centre: r.centre,
            long: r.long,
            short: r.short,
            yaw_deg: r.yaw_deg,
            tagged: tagged_height_m(tags),
            default_h_m: default_height_m(tags),
            ring: ring[..ring.len() - 1].to_vec(),
        });
    };
    for el in &buildings.elements {
        if is_military_tags(&el.tags) {
            excluded.add("buildings", el.id);
            continue;
        }
        match el.kind.as_str() {
            "way" => {
                let Some(g) = &el.geometry else { continue };
                let pts = project(frame, g);
                if pts.iter().any(Option::is_none) || pts.len() < 4 || pts.first() != pts.last() {
                    *b_stats.entry("open_or_clipped").or_default() += 1;
                    continue;
                }
                let ring: Vec<Pt> = pts.into_iter().flatten().collect();
                footprint(format!("bldg-{}", el.id), &ring, &el.tags, excluded, el.id, &mut b_stats, &mut candidates);
            }
            "relation" => {
                if el.tag("type") != Some("multipolygon") {
                    continue;
                }
                let mut parts: Vec<Vec<Pt>> = Vec::new();
                let mut clipped = false;
                for m in el.members.iter().filter(|m| m.kind == "way" && (m.role == "outer" || m.role.is_empty())) {
                    let Some(g) = &m.geometry else { clipped = true; continue };
                    let pts = project(frame, g);
                    if pts.iter().any(Option::is_none) {
                        clipped = true;
                        continue;
                    }
                    parts.push(pts.into_iter().flatten().collect());
                }
                let (rings, open) = assemble_rings(parts);
                if clipped || open > 0 {
                    *b_stats.entry("multipolygon_unassembled").or_default() += 1;
                }
                let many = rings.len() > 1;
                for (k, ring) in rings.iter().enumerate() {
                    let id = if many { format!("bldg-r{}-{k}", el.id) } else { format!("bldg-r{}", el.id) };
                    footprint(id, ring, &el.tags, excluded, el.id, &mut b_stats, &mut candidates);
                }
            }
            _ => {}
        }
    }
    (candidates, b_stats)
}

/// The footprint rings (metres, no closing point) of every usable building, for the bare-earth correction.
pub fn usable_footprints(frame: &Frame, rect: (f64, f64, f64, f64), buildings: &OsmDoc, mil: &BufferedSet) -> Vec<Vec<Pt>> {
    building_candidates(frame, rect, buildings, mil, &mut Excluded::default()).0.into_iter().map(|b| b.ring).collect()
}

pub fn build_world(inp: &WorldInput) -> Result<WorldResult, AreaError> {
    let frame = inp.frame;
    let rect = inp.rect;
    let mut notes = Vec::new();
    let mut excluded = Excluded::default();
    let local = |lat: f64, lon: f64| frame.to_local(lon, lat);

    // ---- military exclusion ------------------------------------------------------------
    let (mil, mil_features) = military_set(frame, &inp.osm.military);
    let is_military = |tags: &BTreeMap<String, String>, p: Option<Pt>| -> bool {
        is_military_tags(tags) || p.is_some_and(|p| mil.contains(p))
    };

    // ---- towers, poles, substations -------------------------------------------------
    let mut towers: BTreeMap<i64, Tower> = BTreeMap::new();
    for el in &inp.osm.towers.elements {
        let Some(ll) = el.position().filter(|_| el.kind == "node") else { continue };
        let (x, y) = local(ll.lat, ll.lon);
        if !inside(rect, (x, y)) {
            continue;
        }
        if is_military(&el.tags, Some((x, y))) {
            excluded.add("towers", el.id);
            continue;
        }
        let h = parse_metres(el.tag("height")).filter(|h| *h != 0.0).unwrap_or(TOWER_DEFAULT_H_M);
        towers.insert(el.id, Tower { id: el.id, x, y, tags: el.tags.clone(), h_mm: quantise_mm(h, 8.0, 120.0) });
    }

    struct Pole {
        id: i64,
        x: f64,
        y: f64,
        tags: BTreeMap<String, String>,
    }
    let mut poles_all: Vec<Pole> = Vec::new();
    for el in &inp.osm.poles.elements {
        let Some(ll) = el.position().filter(|_| el.kind == "node") else { continue };
        let (x, y) = local(ll.lat, ll.lon);
        if !inside(rect, (x, y)) {
            continue;
        }
        if is_military(&el.tags, Some((x, y))) {
            excluded.add("poles", el.id);
            continue;
        }
        poles_all.push(Pole { id: el.id, x, y, tags: el.tags.clone() });
    }
    poles_all.sort_by_key(|p| p.id);
    // Poles of a line that has fewer than SHORT_LINE_POLES poles inside the area are exempt from thinning.
    let pole_ids: BTreeSet<i64> = poles_all.iter().map(|p| p.id).collect();
    let mut line_of_pole: BTreeMap<i64, i64> = BTreeMap::new();
    let mut poles_on_line: BTreeMap<i64, usize> = BTreeMap::new();
    for el in &inp.osm.lines.elements {
        if el.kind != "way" || el.tag("power") != Some("minor_line") {
            continue;
        }
        for n in &el.nodes {
            if pole_ids.contains(n) {
                line_of_pole.insert(*n, el.id);
                *poles_on_line.entry(el.id).or_default() += 1;
            }
        }
    }
    let mut kept_poles: Vec<&Pole> = Vec::new();
    let mut grid: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for p in &poles_all {
        let (gi, gj) = ((p.x / POLE_SPACING_M).floor() as i64, (p.y / POLE_SPACING_M).floor() as i64);
        let exempt = line_of_pole.get(&p.id).is_some_and(|w| poles_on_line[w] < SHORT_LINE_POLES);
        let near = !exempt
            && (-1..=1).any(|di| {
                (-1..=1).any(|dj| {
                    grid.get(&(gi + di, gj + dj)).is_some_and(|v| {
                        v.iter().any(|&k| geo::dist((p.x, p.y), (kept_poles[k].x, kept_poles[k].y)) < POLE_SPACING_M)
                    })
                })
            });
        if !near {
            grid.entry((gi, gj)).or_default().push(kept_poles.len());
            kept_poles.push(p);
        }
    }

    struct Sub {
        key: String,
        x: f64,
        y: f64,
        tags: BTreeMap<String, String>,
    }
    let mut substations: Vec<Sub> = Vec::new();
    for el in &inp.osm.substations.elements {
        let Some(ll) = el.position() else { continue };
        let (x, y) = local(ll.lat, ll.lon);
        if !inside(rect, (x, y)) {
            continue;
        }
        if is_military(&el.tags, Some((x, y))) {
            excluded.add("substations", el.id);
            continue;
        }
        let letter = match el.kind.as_str() {
            "node" => 'n',
            "way" => 'w',
            _ => 'r',
        };
        substations.push(Sub { key: format!("{letter}{}", el.id), x, y, tags: el.tags.clone() });
    }

    // ---- roads graph -------------------------------------------------------------------
    let mut adj: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
    let mut node_xy: BTreeMap<i64, Pt> = BTreeMap::new();
    let mut road_names: BTreeMap<i64, String> = BTreeMap::new();
    for el in &inp.osm.roads.elements {
        let Some(g) = el.geometry.as_ref().filter(|_| el.kind == "way") else { continue };
        let pts = project(frame, g);
        if el.nodes.len() != pts.len() {
            continue;
        }
        if is_military(&el.tags, None) {
            excluded.add("roads", el.id);
            continue;
        }
        let nm = el.tags.get("name").cloned().unwrap_or_default();
        let mut seq: Vec<Option<i64>> = Vec::with_capacity(pts.len());
        for (nid, p) in el.nodes.iter().zip(&pts) {
            match p {
                Some(p) if inside(rect, *p) && !mil.contains(*p) => {
                    node_xy.insert(*nid, *p);
                    seq.push(Some(*nid));
                }
                _ => seq.push(None),
            }
        }
        for w in seq.windows(2) {
            let (Some(a), Some(b)) = (w[0], w[1]) else { continue };
            if a == b {
                continue;
            }
            let d = geo::dist(node_xy[&a], node_xy[&b]);
            adj.entry(a).or_default().insert(b, d);
            adj.entry(b).or_default().insert(a, d);
            if !nm.is_empty() {
                road_names.insert(a, nm.clone());
                road_names.insert(b, nm.clone());
            }
        }
    }
    let chain = longest_chain(&adj);
    let chain = match chain {
        Some((nodes, len)) if len >= ROUTE_MIN_M => {
            notes.push(format!("longest connected road chain: {len:.0} m, {} OSM nodes", nodes.len()));
            Some(nodes)
        }
        Some((_, len)) => {
            notes.push(format!(
                "no route: the longest connected road chain is {len:.0} m (needs at least {ROUTE_MIN_M:.0} m)"
            ));
            None
        }
        None => {
            notes.push("no route: no road of the supported classes inside the area".into());
            None
        }
    };

    // ---- air path along one real power=line way -----------------------------------------
    let mut best_run: Vec<i64> = Vec::new();
    let mut best_key = (0usize, 0i64);
    let mut best_way = 0i64;
    for el in &inp.osm.lines.elements {
        if el.kind != "way" || el.tag("power") != Some("line") {
            continue;
        }
        let Some(g) = &el.geometry else { continue };
        let pts = project(frame, g);
        if el.nodes.len() != pts.len() {
            continue;
        }
        if is_military(&el.tags, None) {
            excluded.add("lines", el.id);
            continue;
        }
        let mut runs: Vec<Vec<i64>> = Vec::new();
        let mut run: Vec<i64> = Vec::new();
        for (nid, p) in el.nodes.iter().zip(&pts) {
            match p {
                Some(p) if inside(rect, *p) => {
                    if towers.contains_key(nid) {
                        run.push(*nid);
                    }
                }
                _ => runs.push(std::mem::take(&mut run)),
            }
        }
        runs.push(run);
        for r in runs {
            let key = (r.len(), -el.id);
            if key > best_key {
                best_key = key;
                best_run = r;
                best_way = el.id;
            }
        }
    }
    let mut air_towers: Vec<&Tower> = Vec::new();
    for id in &best_run {
        let t = &towers[id];
        if air_towers.last().is_none_or(|l| geo::dist((t.x, t.y), (l.x, l.y)) >= 5.0) {
            air_towers.push(t);
        }
    }
    let air_way = best_way;
    if air_towers.len() < AIR_MIN_TOWERS {
        notes.push(format!(
            "no air path: the best power=line way has {} mapped towers in the area (needs at least {AIR_MIN_TOWERS})",
            air_towers.len()
        ));
        air_towers.clear();
    } else {
        notes.push(format!("power line: OSM way {air_way}, {} mapped towers in a row", air_towers.len()));
    }

    // ---- buildings -----------------------------------------------------------------------
    let (candidates, b_stats) = building_candidates(frame, rect, &inp.osm.buildings, &mil, &mut excluded);
    let usable_footprints = candidates.len();

    // ---- the route: best window of the longest chain ------------------------------------------
    let building_pts: Vec<Pt> = candidates.iter().map(|b| b.centre).collect();
    let route = chain.as_ref().and_then(|nodes| {
        let chain_pts: Vec<Pt> = nodes.iter().map(|n| node_xy[n]).collect();
        make_route(&chain_pts, &air_towers.iter().map(|t| (t.x, t.y)).collect::<Vec<_>>(), &building_pts, &mut notes)
    });
    let route_name = chain.as_ref().map(|nodes| {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for n in nodes {
            if let Some(nm) = road_names.get(n) {
                *counts.entry(nm.as_str()).or_default() += 1;
            }
        }
        let best = counts.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(k, _)| (*k).to_string());
        match best {
            Some(n) if !n.is_empty() => format!("{n} (OpenStreetMap road)"),
            _ => "OpenStreetMap road".to_string(),
        }
    });

    // ---- air path heights ---------------------------------------------------------------------
    let wp_xy: Vec<(i64, i64)> = air_towers.iter().map(|t| (mm(t.x), mm(t.y))).collect();
    let mut wp_z: Vec<i64> = Vec::new();
    // Clearance is measured over the surface model (roofs and canopy), not the corrected ground.
    let clearance_grid = inp.surface.unwrap_or(inp.terrain);
    if !air_towers.is_empty() {
        wp_z = air_towers
            .iter()
            .zip(&wp_xy)
            .map(|(t, (x, y))| {
                let g = clearance_grid.height_mm_at(*x, *y);
                let z = g + ((AIR_CLEARANCE_M * 1000.0) as i64).max(t.h_mm + 12_000);
                (z as f64 / 100.0).ceil() as i64 * 100
            })
            .collect();
        let required = (AIR_REQUIRED_M * 1000.0) as i64;
        let mut converged = false;
        for _ in 0..100 {
            let mut changed = false;
            for k in 0..wp_xy.len() - 1 {
                let ((x0, y0), (x1, y1)) = (wp_xy[k], wp_xy[k + 1]);
                let length = ((x1 - x0) as f64).hypot((y1 - y0) as f64);
                let steps = ((length / (AIR_SAMPLE_M * 1000.0)).ceil() as i64).max(1);
                let mut worst = 0.0f64;
                for s in 0..=steps {
                    let f = s as f64 / steps as f64;
                    let z = wp_z[k] as f64 + (wp_z[k + 1] - wp_z[k]) as f64 * f;
                    let g = clearance_grid.height_mm_at(
                        rte(x0 as f64 + (x1 - x0) as f64 * f),
                        rte(y0 as f64 + (y1 - y0) as f64 * f),
                    );
                    worst = worst.max(g as f64 + required as f64 - z);
                }
                if worst > 0.0 {
                    let bump = (worst / 100.0).ceil() as i64 * 100;
                    wp_z[k] += bump;
                    wp_z[k + 1] += bump;
                    changed = true;
                }
            }
            if !changed {
                converged = true;
                break;
            }
        }
        if !converged {
            return Err(AreaError::new(
                "build-world",
                "could not lift the air path to the required clearance",
                "choose another area or report the area",
            ));
        }
    }

    // ---- stops ----------------------------------------------------------------------------------
    let mut stops: Vec<Value> = Vec::new();
    let mut stop_for_tower: BTreeMap<i64, String> = BTreeMap::new();
    if let Some(r) = &route {
        let line_m = &r.line_m;
        let route_len = geo::polyline_length(line_m);
        // (priority, chainage, distance, name, tower id)
        let mut cand: Vec<(u8, f64, f64, String, Option<i64>)> = Vec::new();
        let flight: Vec<&Tower> = if air_towers.is_empty() { towers.values().collect() } else { air_towers.clone() };
        for t in &flight {
            let (c, d) = geo::project_on_polyline((t.x, t.y), line_m);
            if d <= 400.0 {
                let nm = name_of(&t.tags, &["name", "ref"]);
                let nm = if nm.is_empty() { t.id.to_string() } else { nm };
                cand.push((0, c, d, format!("Inspection point near tower {nm}"), Some(t.id)));
            }
        }
        for s in &substations {
            let (c, d) = geo::project_on_polyline((s.x, s.y), line_m);
            if d <= 150.0 {
                let nm = name_of(&s.tags, &["name", "ref"]);
                cand.push((1, c, d, if nm.is_empty() { format!("Substation {}", &s.key[1..]) } else { format!("Substation {nm}") }, None));
            }
        }
        cand.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.2.total_cmp(&b.2))
                .then(a.4.unwrap_or(0).cmp(&b.4.unwrap_or(0)))
                .then(a.3.cmp(&b.3))
        });
        let mut chosen: Vec<&(u8, f64, f64, String, Option<i64>)> = Vec::new();
        for item in &cand {
            let c = item.1;
            if (5.0..=route_len - 5.0).contains(&c) && chosen.iter().all(|o| (c - o.1).abs() >= STOP_SPACING_M) {
                chosen.push(item);
            }
            if chosen.len() >= MAX_STOPS {
                break;
            }
        }
        chosen.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (k, item) in chosen.iter().enumerate() {
            let sid = format!("stop-{:02}", k + 1);
            stops.push(json!({
                "id": sid, "name": item.3, "route_id": "main-road",
                "chainage_um": rte(item.1 * 1_000_000.0), "dwell_ticks": STOP_DWELL_TICKS,
            }));
            if let Some(t) = item.4 {
                stop_for_tower.insert(t, sid);
            }
        }
    }

    let mut waypoints: Vec<Value> = Vec::new();
    for ((t, (x, y)), z) in air_towers.iter().zip(&wp_xy).zip(&wp_z) {
        let mut wp = json!({"pos": {"x_mm": x, "y_mm": y, "z_mm": z}, "dwell_ticks": 2});
        if let Some(sid) = stop_for_tower.get(&t.id) {
            wp["stop_id"] = json!(sid);
            wp["dwell_ticks"] = json!(3);
        }
        waypoints.push(wp);
    }
    let air_len_m: f64 = wp_xy.windows(2).map(|w| ((w[1].0 - w[0].0) as f64).hypot((w[1].1 - w[0].1) as f64) / 1000.0).sum();

    // ---- building order and cap -------------------------------------------------------------------
    let centre = ((rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    let route_line: Vec<Pt> = route.as_ref().map(|r| r.line_m.clone()).unwrap_or_default();
    let air_line: Vec<Pt> = wp_xy.iter().map(|(x, y)| (*x as f64 / 1000.0, *y as f64 / 1000.0)).collect();
    let have_focus = !route_line.is_empty() || !air_line.is_empty();
    let focus_dist = |p: Pt| -> f64 {
        if have_focus {
            geo::point_polyline(p, &route_line).min(geo::point_polyline(p, &air_line))
        } else {
            geo::dist(p, centre)
        }
    };
    let mut ordered: Vec<(f64, Building)> = candidates.into_iter().map(|b| (focus_dist(b.centre), b)).collect();
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.as_bytes().cmp(b.1.id.as_bytes())));
    let cap = inp.max_buildings.unwrap_or(usize::MAX);
    let dropped_by_cap = ordered.len().saturating_sub(cap);
    ordered.truncate(cap);
    let buildings: Vec<Building> = ordered.into_iter().map(|(_, b)| b).collect();
    notes.push(format!(
        "buildings: {usable_footprints} usable footprints, {} kept{}",
        buildings.len(),
        if dropped_by_cap > 0 { format!(", {dropped_by_cap} dropped by the cap of {cap}") } else { String::new() }
    ));
    // Heights: tags first, else the surface model, else the class default.
    let mut height_sources: BTreeMap<HeightSource, usize> = HeightSource::ALL.iter().map(|s| (*s, 0)).collect();
    let heights: Vec<f64> = buildings
        .iter()
        .map(|b| {
            let (h, src) = b.tagged.or_else(|| {
                inp.dem
                    .and_then(|dem| dsm_height_estimate(frame, dem, &b.ring, b.long, inp.surface.map(|_| inp.terrain)))
                    .map(|h| (h, HeightSource::DsmEstimate))
            })
            .unwrap_or((b.default_h_m, HeightSource::Default));
            *height_sources.entry(src).or_default() += 1;
            h
        })
        .collect();
    notes.push(format!(
        "building heights: {}",
        height_sources.iter().map(|(s, n)| format!("{n} {}", s.name())).collect::<Vec<_>>().join(", ")
    ));

    // ---- entities -----------------------------------------------------------------------------------
    let mut entities: Vec<Value> = Vec::new();
    for t in towers.values() {
        entities.push(json!({
            "id": format!("tower-{}", t.id), "kind": "utility_tower",
            "name": name_of(&t.tags, &["name", "ref"]),
            "pos": {"x_mm": mm(t.x), "y_mm": mm(t.y)}, "yaw_mdeg": 0,
            "shape": {"type": "mast", "height_mm": t.h_mm, "radius_mm": TOWER_RADIUS_MM},
            "status": "standing",
        }));
    }
    let tower_pts: Vec<Pt> = towers.values().map(|t| (t.x, t.y)).collect();
    let mut pole_pool: Vec<(f64, i64, &Pole)> = kept_poles
        .iter()
        .filter(|p| !tower_pts.iter().any(|t| geo::dist((p.x, p.y), *t) < 5.0))
        .map(|p| (focus_dist((p.x, p.y)), p.id, *p))
        .collect();
    pole_pool.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    pole_pool.truncate(MAX_POLES);
    for (_, _, p) in &pole_pool {
        let h = parse_metres(p.tags.get("height").map(String::as_str)).filter(|h| *h != 0.0).unwrap_or(POLE_DEFAULT_H_M);
        entities.push(json!({
            "id": format!("pole-{}", p.id), "kind": "utility_tower", "name": "",
            "pos": {"x_mm": mm(p.x), "y_mm": mm(p.y)}, "yaw_mdeg": 0,
            "shape": {"type": "mast", "height_mm": quantise_mm(h, 4.0, 30.0), "radius_mm": POLE_RADIUS_MM},
            "status": "standing",
        }));
    }
    let mut sub_pool: Vec<(f64, &Sub)> = substations.iter().map(|s| (focus_dist((s.x, s.y)), s)).collect();
    sub_pool.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
    sub_pool.truncate(MAX_SUBSTATIONS);
    for (_, s) in &sub_pool {
        entities.push(json!({
            "id": format!("sub-{}", s.key), "kind": "depot",
            "name": name_of(&s.tags, &["name", "ref"]),
            "pos": {"x_mm": mm(s.x), "y_mm": mm(s.y)}, "yaw_mdeg": 0,
            "shape": {"type": "box", "length_mm": SUBSTATION_BOX_MM.0, "width_mm": SUBSTATION_BOX_MM.1, "height_mm": SUBSTATION_BOX_MM.2},
            "status": "intact",
        }));
    }
    for (b, h_m) in buildings.iter().zip(&heights) {
        entities.push(json!({
            "id": b.id, "kind": b.kind, "name": b.name,
            "pos": {"x_mm": mm(b.centre.0), "y_mm": mm(b.centre.1)},
            "yaw_mdeg": rte(b.yaw_deg * 1000.0) % 360_000,
            "shape": {
                "type": "box",
                "length_mm": mm(b.long).clamp(3_000, 150_000),
                "width_mm": mm(b.short).clamp(2_500, 100_000),
                "height_mm": quantise_mm(*h_m, BUILDING_H_RANGE_M.0, BUILDING_H_RANGE_M.1),
            },
            "status": "intact",
        }));
    }
    entities.sort_by(|a, b| a["id"].as_str().unwrap().as_bytes().cmp(b["id"].as_str().unwrap().as_bytes()));
    let ids: BTreeSet<&str> = entities.iter().map(|e| e["id"].as_str().unwrap()).collect();
    if ids.len() != entities.len() {
        return Err(AreaError::new("build-world", "duplicate entity ids", "report this bug"));
    }

    // ---- landmarks --------------------------------------------------------------------------------------
    let t = inp.terrain;
    let (mut hi, mut lo) = ((0usize, 0usize), (0usize, 0usize));
    for j in 0..t.n_j {
        for i in 0..t.n_i {
            if t.at(i, j) > t.at(hi.0, hi.1) {
                hi = (i, j);
            }
            if t.at(i, j) < t.at(lo.0, lo.1) {
                lo = (i, j);
            }
        }
    }
    let mut landmarks = vec![
        json!({"id": "highest-point", "name": format!("Highest point ({:.1} m)", t.at(hi.0, hi.1) as f64 / 10.0),
               "sample": {"i": hi.0 as i64 + t.i0, "j": hi.1 as i64 + t.j0}}),
        json!({"id": "lowest-point", "name": format!("Lowest point ({:.1} m)", t.at(lo.0, lo.1) as f64 / 10.0),
               "sample": {"i": lo.0 as i64 + t.i0, "j": lo.1 as i64 + t.j0}}),
    ];
    let mut place: Option<(f64, i64, String, f64, f64)> = None;
    for el in &inp.osm.places.elements {
        let nm = name_of(&el.tags, &["name:en", "name"]);
        if nm.is_empty() {
            continue;
        }
        let Some(ll) = el.position() else { continue };
        let (x, y) = local(ll.lat, ll.lon);
        if !inside(rect, (x, y)) {
            continue;
        }
        let d = (x - centre.0).hypot(y - centre.1);
        if place.as_ref().is_none_or(|p| (d, el.id) < (p.0, p.1)) {
            place = Some((d, el.id, nm, x, y));
        }
    }
    if let Some((_, _, nm, x, y)) = place {
        landmarks.push(json!({"id": "named-place", "name": nm,
            "sample": {"i": rte(x * 1000.0 / CELL_MM as f64), "j": rte(y * 1000.0 / CELL_MM as f64)}}));
    }
    landmarks.sort_by(|a, b| a["id"].as_str().unwrap().cmp(b["id"].as_str().unwrap()));

    // ---- assemble -------------------------------------------------------------------------------------------
    let routes = match (&route, &route_name) {
        (Some(r), Some(name)) => vec![json!({
            "id": "main-road", "name": name,
            "vertices": r.vertices.iter().map(|(x, y)| json!({"x_mm": x, "y_mm": y})).collect::<Vec<_>>(),
            "segments": r.segments.iter().enumerate().map(|(k, (a, b))| json!({"id": format!("seg-{k:03}"), "first_vertex": a, "last_vertex": b})).collect::<Vec<_>>(),
        })],
        _ => Vec::new(),
    };
    let air_paths = if waypoints.is_empty() {
        Vec::new()
    } else {
        vec![json!({"id": "power-line-flight", "name": "Power line inspection flight", "waypoints": waypoints, "closed": false})]
    };
    let world = json!({
        "routes": routes, "air_paths": air_paths, "entities": entities,
        "stops": stops, "landmarks": landmarks, "closed_segments": [],
    });

    let count_prefix = |p: &str| entities.iter().filter(|e| e["id"].as_str().unwrap().starts_with(p)).count();
    let n_towers = count_prefix("tower-");
    let n_bldg = count_prefix("bldg-");
    let route_len_m = route.as_ref().map(|r| geo::polyline_length(&r.line_m));
    let summary = json!({
        "counts": {
            "towers": n_towers,
            "poles_in_area": poles_all.len(),
            "poles_after_thinning": kept_poles.len(),
            "poles_kept": count_prefix("pole-"),
            "buildings_usable_footprints": usable_footprints,
            "buildings_kept": n_bldg,
            "depots": entities.iter().filter(|e| e["kind"] == "depot").count(),
            "substations_in_area": substations.len(),
            "substations_kept": count_prefix("sub-"),
            "entities": entities.len(),
            "stops": stops.len(),
            "landmarks": landmarks.len(),
        },
        "buildings_cap": {
            "max": inp.max_buildings, "usable": usable_footprints, "kept": n_bldg, "dropped_by_cap": dropped_by_cap,
            "rule": "no cap by default: every usable footprint is kept. With --max-buildings N, when more footprints are usable than N, the ones nearest the route and the flight line (or the centre of the area when there is neither) are kept, ties by id",
        },
        "buildings_height": {
            "height_source": height_sources.iter().map(|(s, n)| (s.name().to_string(), json!(n))).collect::<serde_json::Map<_, _>>(),
            "rule": BUILDING_HEIGHT_RULE,
        },
        "route": route.as_ref().map(|r| json!({"id": "main-road", "length_m": (route_len_m.unwrap() * 10.0).round() / 10.0, "segments": r.segments.len(), "vertices": r.vertices.len()})),
        "air_path": if waypoints.is_empty() { Value::Null } else { json!({
            "id": "power-line-flight", "osm_way": air_way, "waypoints": waypoints.len(), "waypoints_with_stop": stop_for_tower.len(),
            "length_m": (air_len_m * 10.0).round() / 10.0, "required_clearance_m": AIR_REQUIRED_M}) },
        "excluded": {
            "rule": format!("military=*, landuse=military, building=bunker|military|barracks, and a {MILITARY_BUFFER_M:.0} m buffer round those features"),
            "military_features_in_area": mil_features,
            "osm_ids_by_class": excluded.0.iter().map(|(k, v)| { let mut v = v.clone(); v.sort_unstable(); (k.to_string(), json!(v)) }).collect::<serde_json::Map<_, _>>(),
            "counts_by_class": excluded.0.iter().map(|(k, v)| (k.to_string(), json!(v.len()))).collect::<serde_json::Map<_, _>>(),
        },
        "buildings_dropped": b_stats,
        "notes": notes,
    });
    Ok(WorldResult {
        world,
        summary,
        towers: n_towers,
        buildings_kept: n_bldg,
        has_route: route.is_some(),
        has_air_path: !waypoints.is_empty(),
        notes,
    })
}

// ---- road graph helpers ---------------------------------------------------------------------------

#[derive(PartialEq)]
struct OrdF64(f64);
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

type Dist = BTreeMap<i64, f64>;
type Prev = BTreeMap<i64, i64>;

fn dijkstra(adj: &BTreeMap<i64, BTreeMap<i64, f64>>, src: i64) -> (Dist, Prev) {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut dist: Dist = BTreeMap::from([(src, 0.0)]);
    let mut prev: Prev = BTreeMap::new();
    let mut heap = BinaryHeap::from([Reverse((OrdF64(0.0), src))]);
    while let Some(Reverse((OrdF64(d), u))) = heap.pop() {
        if d > dist[&u] {
            continue;
        }
        let Some(nb) = adj.get(&u) else { continue };
        for (&v, &w) in nb {
            let nd = d + w;
            let cur = dist.get(&v).copied().unwrap_or(f64::INFINITY);
            if nd < cur - 1e-9 || ((nd - cur).abs() <= 1e-9 && u < prev.get(&v).copied().unwrap_or(u + 1)) {
                dist.insert(v, nd);
                prev.insert(v, u);
                heap.push(Reverse((OrdF64(nd), v)));
            }
        }
    }
    (dist, prev)
}

/// The longest shortest path over all connected components (double sweep: spurs are dropped).
pub fn longest_chain(adj: &BTreeMap<i64, BTreeMap<i64, f64>>) -> Option<(Vec<i64>, f64)> {
    let farthest = |d: &Dist| -> i64 {
        let mut best = (f64::NEG_INFINITY, 0i64);
        for (&n, &v) in d {
            if v > best.0 {
                best = (v, n);
            }
        }
        best.1
    };
    let mut seen: BTreeSet<i64> = BTreeSet::new();
    let mut best: Option<(Vec<i64>, f64)> = None;
    for &start in adj.keys() {
        if seen.contains(&start) {
            continue;
        }
        let (d0, _) = dijkstra(adj, start);
        seen.extend(d0.keys().copied());
        let u = farthest(&d0);
        let (d1, p1) = dijkstra(adj, u);
        let v = farthest(&d1);
        let len = d1[&v];
        if len > best.as_ref().map_or(0.0, |b| b.1) {
            let mut path = vec![v];
            while *path.last().unwrap() != u {
                path.push(p1[path.last().unwrap()]);
            }
            path.reverse();
            best = Some((path, len));
        }
    }
    best
}

/// A route ready for the pack: integer-mm vertices, segments of at most 990 m, and its polyline in metres.
#[derive(Debug, Clone)]
pub struct RouteResult {
    pub vertices: Vec<(i64, i64)>,
    pub segments: Vec<(usize, usize)>,
    pub line_m: Vec<Pt>,
}

/// Pick the best <= 8 km window of a chain (most flight towers within 400 m, then most buildings within
/// 100 m, then the earliest), simplify it, space the vertices and cut it into segments of at most 990 m.
pub fn make_route(chain: &[Pt], air_towers: &[Pt], buildings: &[Pt], notes: &mut Vec<String>) -> Option<RouteResult> {
    let total = geo::polyline_length(chain);
    let window: Vec<Pt> = if total > ROUTE_MAX_M {
        // Nearest chain point of every building, computed once (an approximation of "within 100 m of the window").
        let proj: Vec<(f64, f64)> = buildings
            .iter()
            .map(|b| geo::project_on_polyline(*b, chain))
            .filter(|(_, d)| *d <= 100.0)
            .collect();
        let mut best: Option<(Window, Vec<Pt>)> = None;
        let mut start = 0.0;
        while start <= total - ROUTE_MAX_M + 1e-6 {
            let win = geo::substring(chain, start, start + ROUTE_MAX_M);
            let near_t = air_towers.iter().filter(|t| geo::point_polyline(**t, &win) <= 400.0).count();
            let n_b = proj.iter().filter(|(c, _)| *c >= start && *c <= start + ROUTE_MAX_M).count();
            let key = (near_t.min(6), n_b);
            if best.as_ref().is_none_or(|b| key > b.0.key) {
                best = Some((Window { start, key }, win));
            }
            start += 50.0;
        }
        let (w, win) = best?;
        notes.push(format!(
            "route window starts {:.0} m into the {total:.0} m chain ({} flight towers within 400 m, {} buildings within 100 m)",
            w.start, w.key.0, w.key.1
        ));
        win
    } else {
        chain.to_vec()
    };
    let simp = geo::simplify(&window, SIMPLIFY_TOL_M);
    let mut spaced = vec![simp[0]];
    for p in &simp[1..simp.len() - 1] {
        if geo::dist(*p, *spaced.last().unwrap()) >= MIN_VERTEX_SPACING_M {
            spaced.push(*p);
        }
    }
    let last = *simp.last().unwrap();
    if geo::dist(last, *spaced.last().unwrap()) >= MIN_VERTEX_SPACING_M {
        spaced.push(last);
    } else if spaced.len() > 1 {
        *spaced.last_mut().unwrap() = last;
    }
    let mut verts: Vec<(i64, i64)> = Vec::new();
    for (x, y) in spaced {
        let p = (mm(x), mm(y));
        if verts.last() != Some(&p) {
            verts.push(p);
        }
    }
    if verts.len() < 2 {
        return None;
    }
    let dmm = |a: (i64, i64), b: (i64, i64)| ((b.0 - a.0) as f64).hypot((b.1 - a.1) as f64);
    let mut out_v = vec![verts[0]];
    let mut seg_first = vec![0usize];
    let mut seg_acc = 0.0f64;
    for pair in verts.windows(2) {
        let (mut a, b) = (pair[0], pair[1]);
        let mut d = dmm(a, b) / 1000.0;
        while seg_acc + d > SEGMENT_MAX_M {
            let f = (SEGMENT_MAX_M - seg_acc) / d;
            let cut = (a.0 + rte((b.0 - a.0) as f64 * f), a.1 + rte((b.1 - a.1) as f64 * f));
            if cut != *out_v.last().unwrap() && cut != b {
                out_v.push(cut);
                seg_first.push(out_v.len() - 1);
                a = cut;
                d = dmm(a, b) / 1000.0;
                seg_acc = 0.0;
            } else {
                break;
            }
        }
        out_v.push(b);
        seg_acc += d;
    }
    let mut bounds = seg_first.clone();
    bounds.push(out_v.len() - 1);
    let segments: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
    for (a, b) in &segments {
        let len: f64 = (*a..*b).map(|i| dmm(out_v[i], out_v[i + 1])).sum::<f64>() / 1000.0;
        if len > 1000.0 {
            return None;
        }
    }
    let line_m: Vec<Pt> = out_v.iter().map(|(x, y)| (*x as f64 / 1000.0, *y as f64 / 1000.0)).collect();
    notes.push(format!(
        "route: {:.0} m, {} vertices, {} segments",
        geo::polyline_length(&line_m),
        out_v.len(),
        segments.len()
    ));
    Some(RouteResult { vertices: out_v, segments, line_m })
}

/// `Element` is re-exported for tests that build synthetic documents.
pub fn element_node(id: i64, lat: f64, lon: f64, tags: &[(&str, &str)]) -> Element {
    Element {
        kind: "node".into(),
        id,
        lat: Some(lat),
        lon: Some(lon),
        nodes: vec![],
        geometry: None,
        tags: tags.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        center: None,
        members: vec![],
    }
}

pub fn element_way(id: i64, nodes: &[i64], geom: &[(f64, f64)], tags: &[(&str, &str)]) -> Element {
    Element {
        kind: "way".into(),
        id,
        lat: None,
        lon: None,
        nodes: nodes.to_vec(),
        geometry: Some(geom.iter().map(|(lat, lon)| Some(LatLon { lat: *lat, lon: *lon })).collect()),
        tags: tags.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
        center: None,
        members: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(edges: &[(i64, i64, f64)]) -> BTreeMap<i64, BTreeMap<i64, f64>> {
        let mut g: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
        for (a, b, d) in edges {
            g.entry(*a).or_default().insert(*b, *d);
            g.entry(*b).or_default().insert(*a, *d);
        }
        g
    }

    #[test]
    fn longest_chain_drops_spurs_and_picks_the_longest_component() {
        // A 3 km path 1-2-3-4 with a 100 m spur 2-9, and a separate 500 m road.
        let g = graph(&[(1, 2, 1000.0), (2, 3, 1000.0), (3, 4, 1000.0), (2, 9, 100.0), (20, 21, 500.0)]);
        let (path, len) = longest_chain(&g).unwrap();
        assert!(path == vec![1, 2, 3, 4] || path == vec![4, 3, 2, 1], "{path:?}");
        assert!((len - 3000.0).abs() < 1e-9);
        assert!(longest_chain(&BTreeMap::new()).is_none(), "no road, no chain");
    }

    #[test]
    fn route_window_prefers_flight_towers_then_buildings_and_respects_segment_limits() {
        // A straight 12 km road along x; towers near x = 9..11 km, so the window must start late.
        let chain: Vec<Pt> = (0..=120).map(|k| (f64::from(k) * 100.0, 0.0)).collect();
        let towers: Vec<Pt> = (0..6).map(|k| (9000.0 + 300.0 * f64::from(k), 200.0)).collect();
        let mut notes = Vec::new();
        let r = make_route(&chain, &towers, &[], &mut notes).unwrap();
        let len = geo::polyline_length(&r.line_m);
        assert!((len - 8000.0).abs() < 1.0, "{len}");
        assert!((2100.0..=2300.0).contains(&r.line_m[0].0), "the earliest window that passes all 6 towers: {:?}", r.line_m[0]);
        for (a, b) in &r.segments {
            let l: f64 = (*a..*b).map(|i| geo::dist(r.line_m[i], r.line_m[i + 1])).sum();
            assert!(l <= 990.0 + 1e-6, "segment {l}");
        }
        assert_eq!(r.segments.len(), 9, "8 km in segments of at most 990 m");
        // A short chain is used whole; a chain under the minimum is the caller's business.
        let short: Vec<Pt> = vec![(0.0, 0.0), (1500.0, 0.0)];
        assert_eq!(make_route(&short, &[], &[], &mut notes).unwrap().segments.len(), 2);
    }

    #[test]
    fn building_heights_follow_the_tag_rules() {
        use HeightSource::*;
        let t = |kv: &[(&str, &str)]| kv.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect::<BTreeMap<_, _>>();
        assert_eq!(building_height_m(&t(&[("height", "12,5 m")])), (12.5, Mapped));
        assert_eq!(building_height_m(&t(&[("building:levels", "4")])), (12.0, Levels));
        assert_eq!(building_height_m(&t(&[("building:levels", "2"), ("roof:height", "3")])), (9.0, Levels));
        assert_eq!(building_height_m(&t(&[("building:levels", "2"), ("roof:levels", "2")])), (9.0, Levels));
        assert_eq!(building_height_m(&t(&[("height", "10"), ("roof:height", "3")])), (10.0, Mapped), "height already includes the roof");
        assert_eq!(building_height_m(&t(&[("building:levels", "x")])), (6.0, Default));
        assert_eq!(building_height_m(&t(&[])), (6.0, Default));
        assert_eq!(building_height_m(&t(&[("height", "0")])), (6.0, Default), "a zero height is not a height");
        assert_eq!(building_height_m(&t(&[("building", "garages")])), (3.0, Default), "class default of garages");
        assert_eq!(building_height_m(&t(&[("building", "shed"), ("roof:height", "1")])), (4.0, Default));
        assert_eq!(quantise_mm(1.0, 2.5, 120.0), 2500);
        assert_eq!(quantise_mm(200.0, BUILDING_H_RANGE_M.0, BUILDING_H_RANGE_M.1), 120_000);
    }

    /// A synthetic surface model in the local frame: 1" x 1.5" posts (about 31 x 30 m, like GLO-30 at 50 N)
    /// over a 3 km box, with `h(x, y)` sampled at each post.
    fn synthetic_dsm(frame: &Frame, h: impl Fn(f64, f64) -> f64) -> crate::dem::Dem {
        let (lon0, lat0) = frame.to_lonlat(-1500.0, -1500.0);
        let (lon1, lat1) = frame.to_lonlat(1500.0, 1500.0);
        let (dx, dy) = (1.5 / 3600.0, 1.0 / 3600.0);
        let (w, hh) = (((lon1 - lon0) / dx).ceil() as usize, ((lat1 - lat0) / dy).ceil() as usize);
        let (left, top) = (lon0 - dx / 2.0, lat1 + dy / 2.0);
        let mut data = Vec::with_capacity(w * hh);
        for r in 0..hh {
            for c in 0..w {
                let (lon, lat) = (left + (c as f64 + 0.5) * dx, top - (r as f64 + 0.5) * dy);
                let (x, y) = frame.to_local(lon, lat);
                data.push(h(x, y) as f32);
            }
        }
        crate::dem::Dem::new(vec![crate::dem::Tile::whole("synthetic", left, top, dx, dy, w, hh, data)])
    }

    fn square(cx: f64, cy: f64, side: f64) -> Vec<Pt> {
        let s = side / 2.0;
        vec![(cx - s, cy - s), (cx + s, cy - s), (cx + s, cy + s), (cx - s, cy + s)]
    }

    #[test]
    fn the_surface_model_estimate_finds_a_tall_block_on_a_slope_and_declines_below_confidence() {
        let frame = Frame::new(362_300_000, 499_900_000);
        // Ground: a 4 % slope rising east. A 90 x 90 m block 30 m tall centred at (300, 200); a small
        // 6 m bump of 20 x 20 m at (-600, -400) that a 30 m model cannot resolve as a building.
        let ground = |x: f64, _y: f64| 120.0 + 0.04 * x;
        let dsm = synthetic_dsm(&frame, |x, y| {
            let block = (x - 300.0).abs() <= 45.0 && (y - 200.0).abs() <= 45.0;
            ground(x, y) + if block { 30.0 } else { 0.0 }
        });
        let fp = square(300.0, 200.0, 40.0); // 1600 m2 footprint in the middle of the block
        let est = dsm_height_estimate(&frame, &dsm, &fp, 40.0, None).expect("a large tall block is confident");
        assert!((24.0..=32.0).contains(&est), "estimate {est} m for a 30 m block (slope removed)");
        // Too small a footprint: below confidence.
        assert_eq!(dsm_height_estimate(&frame, &dsm, &square(300.0, 200.0, 10.0), 10.0, None), None);
        // A large footprint on bare sloping ground: no building in the model, below 3 m, so no estimate.
        assert_eq!(dsm_height_estimate(&frame, &dsm, &square(-600.0, -400.0, 30.0), 30.0, None), None);
        // A model without data there: no estimate rather than an error.
        let nodata = synthetic_dsm(&frame, |_, _| f64::NAN);
        assert_eq!(dsm_height_estimate(&frame, &nodata, &fp, 40.0, None), None);
    }

    #[test]
    fn multipolygon_rings_are_joined_from_split_outer_ways() {
        let a = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)];
        let b = vec![(0.0, 0.0), (0.0, 5.0), (10.0, 5.0)]; // reversed direction
        let (rings, open) = assemble_rings(vec![a, b]);
        assert_eq!((rings.len(), open), (1, 0));
        assert_eq!(rings[0].first(), rings[0].last());
        assert!((geo::ring_area(&rings[0][..rings[0].len() - 1]) - 50.0).abs() < 1e-9);
        let (rings, open) = assemble_rings(vec![vec![(0.0, 0.0), (1.0, 1.0)]]);
        assert_eq!((rings.len(), open), (0, 1));
    }

    #[test]
    fn terrain_grid_matches_the_exact_integer_bilinear() {
        let g = TerrainGrid { q: vec![0, 10, 20, 30], n_i: 2, n_j: 2, i0: 0, j0: 0 };
        assert_eq!(g.height_mm_at(0, 0), 0);
        assert_eq!(g.height_mm_at(30_000, 0), 1000);
        assert_eq!(g.height_mm_at(15_000, 0), 500);
        assert_eq!(g.height_mm_at(15_000, 15_000), 1500);
    }
}
