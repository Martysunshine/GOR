//! OpenStreetMap -> the pack's map layers (`layers.json`, [`gor_core::layers::MapLayers`]): land cover, the
//! road, rail and river network, power lines and individually mapped trees.
//!
//! Every feature is projected with the pack frame, clipped to the field rectangle, simplified (Douglas-Peucker)
//! and rounded to whole millimetres; the lists are sorted by id so the file is canonical. Display context only.
//!
//! Scope: civilian map context. Military features (`military=*`, `landuse=military`,
//! `building=bunker|military|barracks`) never become a layer, and nothing within 150 m of one does: an area is
//! left out when the centroid of its clipped outline is in the buffer, a line is cut where it passes through
//! the buffer, a tree is left out when it stands in it.

use crate::error::AreaError;
use crate::geo::{self, BufferedSet, Pt};
use crate::osm::{Element, name_of, parse_metres};
use crate::proj::Frame;
use crate::world::{OsmSet, assemble_rings, is_military_tags, mm, project};
use gor_core::canon::to_canonical_bytes;
use gor_core::geom::{PointMm, RectMm};
use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass, MAX_LAYER_VERTICES, MapLayers};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Douglas-Peucker tolerance of areas (land cover and water), metres.
pub const AREA_TOLERANCE_M: f64 = 0.5;
/// Douglas-Peucker tolerance of roads, rail, waterways and power lines, metres.
pub const LINE_TOLERANCE_M: f64 = 0.5;
/// Douglas-Peucker tolerance of the minor line classes (paths and tracks), metres. Larger than the others to
/// keep a dense city's `layers.json` within a few megabytes; at 1.5 m a footway keeps its course on any map scale.
pub const MINOR_LINE_TOLERANCE_M: f64 = 1.5;
/// Areas whose clipped outer ring is smaller than this are dropped (slivers along the field edge).
pub const MIN_AREA_M2: f64 = 2.0;
/// Lines are checked against the military buffer at points at most this far apart.
pub const MILITARY_CHECK_STEP_M: f64 = 10.0;
/// Width of a road from `lanes` when `width` is not mapped: lanes x this.
pub const LANE_WIDTH_M: f64 = 3.5;
/// Mapped widths outside this range (metres) are ignored.
pub const WIDTH_RANGE_M: (f64, f64) = (0.3, 300.0);

/// The text written to the summary next to the layer counts.
pub const LAYERS_RULE: &str = "map layers from OpenStreetMap: land cover (landuse, natural, leisure and water areas, \
ways and multipolygon relations with holes), roads and paths (highway), railways and tram lines (subways only \
outside tunnels), rivers, streams and canals, power lines and natural=tree nodes. Projected with the pack frame, \
clipped to the field rectangle, simplified with Douglas-Peucker (tolerances below), rounded to whole millimetres and \
sorted by id. Lines in tunnels or culverts are left out. Line widths are the mapped `width`, else `lanes` x 3.5 m for \
roads, else a per-class default. Names are kept for roads, waterways, railways and natural or leisure areas, never \
for power lines, and never an operator. Military features and anything within 150 m of them are excluded: areas by \
the centroid of their clipped outline, lines are cut where they pass within the buffer, trees by position.";

/// The default drawn width of a line class, millimetres.
pub fn default_width_mm(class: LineClass) -> i64 {
    match class {
        LineClass::Motorway => 25_000,
        LineClass::Trunk => 20_000,
        LineClass::Primary => 14_000,
        LineClass::Secondary => 12_000,
        LineClass::Tertiary => 10_000,
        LineClass::Residential => 7_000,
        LineClass::Service => 4_000,
        LineClass::Track => 3_000,
        LineClass::Path => 2_000,
        LineClass::Railway => 3_500,
        LineClass::Tram => 3_000,
        LineClass::River => 20_000,
        LineClass::Stream => 3_000,
        LineClass::Canal => 8_000,
        LineClass::PowerLine => 1_000,
        LineClass::MinorPowerLine => 500,
    }
}

fn tol_of(class: LineClass) -> f64 {
    if matches!(class, LineClass::Path | LineClass::Track) { MINOR_LINE_TOLERANCE_M } else { LINE_TOLERANCE_M }
}

fn tag<'a>(tags: &'a BTreeMap<String, String>, k: &str) -> Option<&'a str> {
    tags.get(k).map(String::as_str)
}

/// The land-cover class of an area's tags (water first, then natural, leisure, landuse).
pub fn area_class(tags: &BTreeMap<String, String>) -> Option<AreaClass> {
    if tags.contains_key("water")
        || tag(tags, "natural") == Some("water")
        || tag(tags, "waterway") == Some("riverbank")
        || matches!(tag(tags, "landuse"), Some("reservoir" | "basin"))
    {
        return Some(AreaClass::Water);
    }
    let natural = match tag(tags, "natural") {
        Some("wood") => Some(AreaClass::Forest),
        Some("scrub" | "heath") => Some(AreaClass::Scrub),
        Some("grassland") => Some(AreaClass::Grass),
        Some("wetland") => Some(AreaClass::Wetland),
        Some("sand" | "beach") => Some(AreaClass::Sand),
        _ => None,
    };
    let leisure = || match tag(tags, "leisure") {
        Some("park" | "garden") => Some(AreaClass::Park),
        Some("pitch" | "golf_course") => Some(AreaClass::Grass),
        _ => None,
    };
    let landuse = || match tag(tags, "landuse") {
        Some("forest") => Some(AreaClass::Forest),
        Some("farmland") => Some(AreaClass::Farmland),
        Some("meadow" | "grass") => Some(AreaClass::Grass),
        Some("orchard" | "vineyard" | "allotments") => Some(AreaClass::Orchard),
        Some("residential") => Some(AreaClass::Residential),
        Some("industrial") => Some(AreaClass::Industrial),
        Some("commercial" | "retail") => Some(AreaClass::Commercial),
        Some("cemetery") => Some(AreaClass::Cemetery),
        Some("railway") => Some(AreaClass::Railway),
        Some("recreation_ground") => Some(AreaClass::Park),
        _ => None,
    };
    natural.or_else(leisure).or_else(landuse)
}

/// Whether a line runs below ground (and is not drawn): in a tunnel or culvert, or a subway below ground level.
pub fn is_underground(tags: &BTreeMap<String, String>) -> bool {
    let tunnel = tag(tags, "tunnel").is_some_and(|t| t != "no" && t != "building_passage");
    let below = tag(tags, "layer").and_then(|l| l.trim().parse::<i32>().ok()).is_some_and(|l| l < 0);
    tunnel || (tag(tags, "railway") == Some("subway") && (below || tag(tags, "tunnel").is_some_and(|t| t != "no")))
}

/// The line class of a way's tags.
pub fn line_class(tags: &BTreeMap<String, String>) -> Option<LineClass> {
    if let Some(h) = tag(tags, "highway") {
        let c = match h {
            "motorway" | "motorway_link" => Some(LineClass::Motorway),
            "trunk" | "trunk_link" => Some(LineClass::Trunk),
            "primary" | "primary_link" => Some(LineClass::Primary),
            "secondary" | "secondary_link" => Some(LineClass::Secondary),
            "tertiary" | "tertiary_link" => Some(LineClass::Tertiary),
            "residential" | "unclassified" | "living_street" | "road" => Some(LineClass::Residential),
            "service" => Some(LineClass::Service),
            "track" => Some(LineClass::Track),
            "footway" | "path" | "cycleway" | "pedestrian" | "steps" | "bridleway" => Some(LineClass::Path),
            _ => None,
        };
        if c.is_some() {
            return c;
        }
    }
    match tag(tags, "railway") {
        Some("rail" | "light_rail" | "narrow_gauge" | "subway") => return Some(LineClass::Railway),
        Some("tram") => return Some(LineClass::Tram),
        _ => {}
    }
    match tag(tags, "waterway") {
        Some("river") => return Some(LineClass::River),
        Some("stream") => return Some(LineClass::Stream),
        Some("canal") => return Some(LineClass::Canal),
        _ => {}
    }
    match tag(tags, "power") {
        Some("line") => Some(LineClass::PowerLine),
        Some("minor_line") => Some(LineClass::MinorPowerLine),
        _ => None,
    }
}

fn is_road(class: LineClass) -> bool {
    matches!(
        class,
        LineClass::Motorway
            | LineClass::Trunk
            | LineClass::Primary
            | LineClass::Secondary
            | LineClass::Tertiary
            | LineClass::Residential
            | LineClass::Service
            | LineClass::Track
            | LineClass::Path
    )
}

/// Drawn width: the mapped `width`, else `lanes` x 3.5 m for roads, else the class default. Power lines always
/// use the class default.
pub fn line_width_mm(class: LineClass, tags: &BTreeMap<String, String>) -> i64 {
    if matches!(class, LineClass::PowerLine | LineClass::MinorPowerLine) {
        return default_width_mm(class);
    }
    let ok = |w: &f64| (WIDTH_RANGE_M.0..=WIDTH_RANGE_M.1).contains(w);
    let mapped = parse_metres(tag(tags, "width")).filter(ok);
    let lanes = || {
        is_road(class)
            .then(|| tag(tags, "lanes").and_then(|l| l.trim().parse::<u32>().ok()))
            .flatten()
            .filter(|l| (1..=12).contains(l))
            .map(|l| f64::from(l) * LANE_WIDTH_M)
    };
    mapped.or_else(lanes).map_or_else(|| default_width_mm(class), mm)
}

fn line_name(class: LineClass, tags: &BTreeMap<String, String>) -> String {
    match class {
        LineClass::PowerLine | LineClass::MinorPowerLine => String::new(),
        c if is_road(c) => name_of(tags, &["name", "name:en", "ref"]),
        _ => name_of(tags, &["name", "name:en"]),
    }
}

fn area_name(class: AreaClass, tags: &BTreeMap<String, String>) -> String {
    match class {
        AreaClass::Residential | AreaClass::Industrial | AreaClass::Commercial | AreaClass::Railway => String::new(),
        _ => name_of(tags, &["name", "name:en"]),
    }
}

// ---- geometry -------------------------------------------------------------------------------------------------

/// The field rectangle in metres: `(x0, y0, x1, y1)`.
type Rect = (f64, f64, f64, f64);

/// Liang-Barsky: the part of segment `a`-`b` inside `r`, as parameters `(t0, t1)`.
fn clip_params(a: Pt, b: Pt, r: Rect) -> Option<(f64, f64)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, a.0 - r.0), (dx, r.2 - a.0), (-dy, a.1 - r.1), (dy, r.3 - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 <= t1).then_some((t0, t1))
}

fn clamp_to(p: Pt, r: Rect) -> Pt {
    (p.0.clamp(r.0, r.2), p.1.clamp(r.1, r.3))
}

fn lerp(a: Pt, b: Pt, t: f64) -> Pt {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The pieces of a polyline inside `r` (closed rectangle).
pub fn clip_polyline(line: &[Pt], r: Rect) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let flush = |cur: &mut Vec<Pt>, out: &mut Vec<Vec<Pt>>| {
        if cur.len() >= 2 {
            out.push(std::mem::take(cur));
        } else {
            cur.clear();
        }
    };
    for w in line.windows(2) {
        let Some((t0, t1)) = clip_params(w[0], w[1], r) else {
            flush(&mut cur, &mut out);
            continue;
        };
        let a = if t0 <= 0.0 { w[0] } else { clamp_to(lerp(w[0], w[1], t0), r) };
        let b = if t1 >= 1.0 { w[1] } else { clamp_to(lerp(w[0], w[1], t1), r) };
        if cur.last() != Some(&a) {
            flush(&mut cur, &mut out);
            cur.push(a);
        }
        if b != a {
            cur.push(b);
        }
        if t1 < 1.0 {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Sutherland-Hodgman clip of a ring (no closing point) to `r`. Where a concave ring leaves and re-enters the
/// rectangle the result runs along the edge (zero-width parts), which fills correctly.
pub fn clip_ring(ring: &[Pt], r: Rect) -> Vec<Pt> {
    // (inside test, intersection with the edge line)
    type Edge = (fn(Pt, Rect) -> bool, fn(Pt, Pt, Rect) -> Pt);
    let edges: [Edge; 4] = [
        (|p, r| p.0 >= r.0, |a, b, r| (r.0, a.1 + (b.1 - a.1) * (r.0 - a.0) / (b.0 - a.0))),
        (|p, r| p.0 <= r.2, |a, b, r| (r.2, a.1 + (b.1 - a.1) * (r.2 - a.0) / (b.0 - a.0))),
        (|p, r| p.1 >= r.1, |a, b, r| (a.0 + (b.0 - a.0) * (r.1 - a.1) / (b.1 - a.1), r.1)),
        (|p, r| p.1 <= r.3, |a, b, r| (a.0 + (b.0 - a.0) * (r.3 - a.1) / (b.1 - a.1), r.3)),
    ];
    let mut poly: Vec<Pt> = ring.to_vec();
    for (inside, cut) in edges {
        if poly.is_empty() {
            break;
        }
        let input = std::mem::take(&mut poly);
        let mut prev = *input.last().expect("non-empty");
        for &cur in &input {
            match (inside(cur, r), inside(prev, r)) {
                (true, true) => poly.push(cur),
                (true, false) => {
                    poly.push(clamp_to(cut(prev, cur, r), r));
                    poly.push(cur);
                }
                (false, true) => poly.push(clamp_to(cut(prev, cur, r), r)),
                (false, false) => {}
            }
            prev = cur;
        }
    }
    poly.dedup();
    while poly.len() > 1 && poly.first() == poly.last() {
        poly.pop();
    }
    poly
}

/// Douglas-Peucker of a ring (no closing point); keeps the first point.
fn simplify_ring(ring: &[Pt], tol: f64) -> Vec<Pt> {
    if ring.len() < 4 {
        return ring.to_vec();
    }
    let mut closed = ring.to_vec();
    closed.push(ring[0]);
    let mut s = geo::simplify(&closed, tol);
    s.pop();
    s
}

fn to_mm(pts: &[Pt]) -> Vec<PointMm> {
    let mut out: Vec<PointMm> = pts.iter().map(|p| PointMm::new(mm(p.0), mm(p.1))).collect();
    out.dedup();
    out
}

/// A ring ready for the file: integer mm, no repeated points, no closing point, at least 3 points.
fn ring_mm(ring: &[Pt]) -> Option<Vec<PointMm>> {
    let mut r = to_mm(ring);
    while r.len() > 1 && r.first() == r.last() {
        r.pop();
    }
    (r.len() >= 3).then_some(r)
}

/// Points at most `step` apart along a polyline (the vertices included).
fn densify(line: &[Pt], step: f64) -> Vec<Pt> {
    let mut out = Vec::with_capacity(line.len());
    for w in line.windows(2) {
        out.push(w[0]);
        let n = (geo::dist(w[0], w[1]) / step).ceil() as usize;
        for k in 1..n {
            out.push(lerp(w[0], w[1], k as f64 / n as f64));
        }
    }
    if let Some(l) = line.last() {
        out.push(*l);
    }
    out
}

/// The parts of a line outside the military buffer.
fn cut_military(line: &[Pt], mil: &BufferedSet) -> (Vec<Vec<Pt>>, bool) {
    if mil.is_empty() {
        return (vec![line.to_vec()], false);
    }
    let mut out = Vec::new();
    let mut cur: Vec<Pt> = Vec::new();
    let mut cut = false;
    for p in densify(line, MILITARY_CHECK_STEP_M) {
        if mil.contains(p) {
            cut = true;
            if cur.len() >= 2 {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        } else {
            cur.push(p);
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    (out, cut)
}

// ---- the build ------------------------------------------------------------------------------------------------

pub struct LayersInput<'a> {
    pub frame: &'a Frame,
    /// The field rectangle in local metres: `(x0, y0, x1, y1)`; also the terrain bounds.
    pub rect: (f64, f64, f64, f64),
    pub osm: &'a OsmSet,
    pub mil: &'a BufferedSet,
}

#[derive(Debug)]
pub struct LayersResult {
    pub layers: MapLayers,
    /// Canonical JSON (`layers.json`).
    pub bytes: Vec<u8>,
    /// Counts and rules for the summary (`layers` object).
    pub summary: Value,
    /// OSM ids left out by the military rule, per summary class (`layer_areas`, `layer_lines`, `trees`).
    pub excluded: BTreeMap<&'static str, Vec<i64>>,
}

#[derive(Default)]
struct Dropped(BTreeMap<&'static str, usize>);

impl Dropped {
    fn add(&mut self, why: &'static str) {
        *self.0.entry(why).or_default() += 1;
    }
}

fn type_letter(kind: &str) -> char {
    match kind {
        "node" => 'n',
        "way" => 'w',
        _ => 'r',
    }
}

/// Outer rings (each with its holes) of an area element, in metres, closing point dropped.
fn rings_of(frame: &Frame, el: &Element, dropped: &mut Dropped) -> Vec<(Vec<Pt>, Vec<Vec<Pt>>)> {
    let closed = |pts: Vec<Pt>| -> Option<Vec<Pt>> {
        let mut p = pts;
        if p.len() >= 4 && p.first() == p.last() {
            p.pop();
            Some(p)
        } else {
            None
        }
    };
    match el.kind.as_str() {
        "way" => {
            let Some(g) = &el.geometry else { return vec![] };
            let pts = project(frame, g);
            if pts.iter().any(Option::is_none) {
                dropped.add("incomplete_geometry");
                return vec![];
            }
            match closed(pts.into_iter().flatten().collect()) {
                Some(r) => vec![(r, vec![])],
                None => {
                    dropped.add("unclosed_way");
                    vec![]
                }
            }
        }
        "relation" => {
            let (mut outer_parts, mut inner_parts) = (Vec::new(), Vec::new());
            let mut incomplete = false;
            for m in el.members.iter().filter(|m| m.kind == "way") {
                let Some(g) = &m.geometry else {
                    incomplete = true;
                    continue;
                };
                let pts = project(frame, g);
                if pts.iter().any(Option::is_none) || pts.len() < 2 {
                    incomplete = true;
                    continue;
                }
                let pts: Vec<Pt> = pts.into_iter().flatten().collect();
                match m.role.as_str() {
                    "inner" => inner_parts.push(pts),
                    "outer" | "" => outer_parts.push(pts),
                    _ => {}
                }
            }
            let (outers, open_o) = assemble_rings(outer_parts);
            let (inners, open_i) = assemble_rings(inner_parts);
            if incomplete || open_o + open_i > 0 {
                dropped.add("multipolygon_rings_unassembled");
            }
            let mut out: Vec<(Vec<Pt>, Vec<Vec<Pt>>)> = outers.into_iter().filter_map(|r| closed(r).map(|r| (r, vec![]))).collect();
            for inner in inners.into_iter().filter_map(closed) {
                match out.iter_mut().find(|(o, _)| geo::point_in_ring(inner[0], o)) {
                    Some((_, holes)) => holes.push(inner),
                    None => dropped.add("hole_without_outer"),
                }
            }
            out
        }
        _ => vec![],
    }
}

pub fn build_layers(inp: &LayersInput) -> Result<LayersResult, AreaError> {
    let (frame, rect, mil) = (inp.frame, inp.rect, inp.mil);
    let mut dropped = Dropped::default();
    let mut excluded: BTreeMap<&'static str, Vec<i64>> = BTreeMap::new();
    let mut areas: BTreeMap<String, LayerArea> = BTreeMap::new();
    let mut lines: BTreeMap<String, LayerLine> = BTreeMap::new();

    // ---- areas ----
    for el in &inp.osm.landcover.elements {
        let Some(class) = area_class(&el.tags) else { continue };
        if el.kind == "relation" && el.tag("type") != Some("multipolygon") {
            continue;
        }
        if is_military_tags(&el.tags) {
            excluded.entry("layer_areas").or_default().push(el.id);
            continue;
        }
        let base = format!("{}{}", type_letter(&el.kind), el.id);
        let rings = rings_of(frame, el, &mut dropped);
        let mut kept: Vec<LayerArea> = Vec::new();
        let mut was_military = false;
        for (outer, holes) in rings {
            let clipped = clip_ring(&outer, rect);
            if clipped.len() < 3 {
                dropped.add("outside_field");
                continue;
            }
            if geo::ring_area(&clipped) < MIN_AREA_M2 {
                dropped.add("too_small_after_clipping");
                continue;
            }
            if mil.contains(geo::ring_centroid(&clipped)) {
                was_military = true;
                continue;
            }
            let Some(outer_mm) = ring_mm(&simplify_ring(&clipped, AREA_TOLERANCE_M)) else {
                dropped.add("too_small_after_clipping");
                continue;
            };
            let holes_mm: Vec<Vec<PointMm>> = holes
                .iter()
                .map(|h| clip_ring(h, rect))
                .filter(|h| h.len() >= 3 && geo::ring_area(h) >= MIN_AREA_M2)
                .filter_map(|h| ring_mm(&simplify_ring(&h, AREA_TOLERANCE_M)))
                .collect();
            kept.push(LayerArea { id: String::new(), class, name: area_name(class, &el.tags), outer: outer_mm, holes: holes_mm });
        }
        if was_military {
            excluded.entry("layer_areas").or_default().push(el.id);
        }
        let many = kept.len() > 1;
        for (k, mut a) in kept.into_iter().enumerate() {
            a.id = if many { format!("{base}-{k}") } else { base.clone() };
            areas.insert(a.id.clone(), a);
        }
    }

    // ---- lines: the six road classes (`roads`), the other highways (`streets`), rail and water, power lines ----
    let docs = [&inp.osm.roads, &inp.osm.streets, &inp.osm.rail_water, &inp.osm.lines];
    for el in docs.iter().flat_map(|d| d.elements.iter()) {
        if el.kind != "way" {
            continue;
        }
        let Some(class) = line_class(&el.tags) else { continue };
        let id = format!("w{}", el.id);
        if lines.contains_key(&id) || lines.contains_key(&format!("{id}-0")) {
            continue; // the same way from two classes
        }
        if is_military_tags(&el.tags) {
            excluded.entry("layer_lines").or_default().push(el.id);
            continue;
        }
        if is_underground(&el.tags) {
            dropped.add("underground");
            continue;
        }
        let Some(g) = &el.geometry else { continue };
        // Runs of known points (a global-bbox answer reports far points as null).
        let mut runs: Vec<Vec<Pt>> = vec![Vec::new()];
        for p in project(frame, g) {
            match p {
                Some(p) => runs.last_mut().expect("non-empty").push(p),
                None => runs.push(Vec::new()),
            }
        }
        let mut pieces: Vec<Vec<Pt>> = Vec::new();
        let mut was_military = false;
        for run in runs.iter().filter(|r| r.len() >= 2) {
            for piece in clip_polyline(run, rect) {
                let (parts, cut) = cut_military(&piece, mil);
                was_military |= cut;
                pieces.extend(parts);
            }
        }
        if was_military {
            excluded.entry("layer_lines").or_default().push(el.id);
        }
        let width_mm = line_width_mm(class, &el.tags);
        let name = line_name(class, &el.tags);
        let kept: Vec<Vec<PointMm>> =
            pieces.iter().map(|p| to_mm(&geo::simplify(p, tol_of(class)))).filter(|p| p.len() >= 2).collect();
        if kept.is_empty() {
            if !was_military {
                dropped.add("outside_field");
            }
            continue;
        }
        let many = kept.len() > 1;
        for (k, points) in kept.into_iter().enumerate() {
            let lid = if many { format!("{id}-{k}") } else { id.clone() };
            lines.insert(lid.clone(), LayerLine { id: lid, class, name: name.clone(), points, width_mm });
        }
    }

    // ---- trees ----
    let mut trees: Vec<PointMm> = Vec::new();
    for el in &inp.osm.trees.elements {
        if el.kind != "node" || el.tag("natural") != Some("tree") {
            continue;
        }
        let Some(ll) = el.position() else { continue };
        let p = frame.to_local(ll.lon, ll.lat);
        if !(rect.0..=rect.2).contains(&p.0) || !(rect.1..=rect.3).contains(&p.1) {
            continue;
        }
        if is_military_tags(&el.tags) || mil.contains(p) {
            excluded.entry("trees").or_default().push(el.id);
            continue;
        }
        trees.push(PointMm::new(mm(p.0), mm(p.1)));
    }
    trees.sort_unstable();
    trees.dedup();

    let layers = MapLayers { areas: areas.into_values().collect(), lines: lines.into_values().collect(), trees };
    let bounds = RectMm { min: PointMm::new(mm(rect.0), mm(rect.1)), max: PointMm::new(mm(rect.2), mm(rect.3)) };
    if layers.vertex_count() > MAX_LAYER_VERTICES {
        return Err(AreaError::new(
            "build-world",
            format!("the map layers have {} vertices, more than the {MAX_LAYER_VERTICES} a pack may hold", layers.vertex_count()),
            "choose a smaller area, or pass --no-layers to build the pack without map layers",
        ));
    }
    layers
        .validate(bounds)
        .map_err(|e| AreaError::new("build-world", format!("the map layers are invalid: {e}"), "report this bug with the area"))?;
    let bytes = to_canonical_bytes(&layers)
        .map_err(|e| AreaError::new("build-world", format!("the map layers cannot be written: {e}"), "report this bug"))?;

    for v in excluded.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    let mut areas_by_class: BTreeMap<&str, usize> = AreaClass::ALL.iter().map(|c| (c.name(), 0)).collect();
    for a in &layers.areas {
        *areas_by_class.entry(a.class.name()).or_default() += 1;
    }
    let mut lines_by_class: BTreeMap<&str, usize> = LineClass::ALL.iter().map(|c| (c.name(), 0)).collect();
    let mut line_km_by_class: BTreeMap<&str, f64> = LineClass::ALL.iter().map(|c| (c.name(), 0.0)).collect();
    for l in &layers.lines {
        *lines_by_class.entry(l.class.name()).or_default() += 1;
        let len_m: f64 = l
            .points
            .windows(2)
            .map(|w| ((w[1].x_mm - w[0].x_mm) as f64).hypot((w[1].y_mm - w[0].y_mm) as f64) / 1000.0)
            .sum();
        *line_km_by_class.entry(l.class.name()).or_default() += len_m / 1000.0;
    }
    let summary = json!({
        "areas": layers.areas.len(),
        "holes": layers.areas.iter().map(|a| a.holes.len()).sum::<usize>(),
        "lines": layers.lines.len(),
        "trees": layers.trees.len(),
        "vertices": layers.vertex_count(),
        "bytes": bytes.len(),
        "areas_by_class": areas_by_class,
        "lines_by_class": lines_by_class,
        "line_km_by_class": line_km_by_class.iter().map(|(k, v)| (k.to_string(), json!((v * 100.0).round() / 100.0))).collect::<serde_json::Map<_, _>>(),
        "dropped": dropped.0,
        "simplify_tolerance_m": {"areas": AREA_TOLERANCE_M, "lines": LINE_TOLERANCE_M, "paths_and_tracks": MINOR_LINE_TOLERANCE_M},
        "rule": LAYERS_RULE,
    });
    Ok(LayersResult { layers, bytes, summary, excluded })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(kv: &[(&str, &str)]) -> BTreeMap<String, String> {
        kv.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    #[test]
    fn tags_map_to_classes_widths_and_names() {
        assert_eq!(area_class(&t(&[("natural", "water"), ("water", "pond")])), Some(AreaClass::Water));
        assert_eq!(area_class(&t(&[("landuse", "reservoir")])), Some(AreaClass::Water));
        assert_eq!(area_class(&t(&[("natural", "wood")])), Some(AreaClass::Forest));
        assert_eq!(area_class(&t(&[("landuse", "forest")])), Some(AreaClass::Forest));
        assert_eq!(area_class(&t(&[("leisure", "park"), ("landuse", "grass")])), Some(AreaClass::Park));
        assert_eq!(area_class(&t(&[("landuse", "allotments")])), Some(AreaClass::Orchard));
        assert_eq!(area_class(&t(&[("landuse", "retail")])), Some(AreaClass::Commercial));
        assert_eq!(area_class(&t(&[("landuse", "military")])), None);
        assert_eq!(area_class(&t(&[("building", "yes")])), None);
        assert_eq!(line_class(&t(&[("highway", "primary_link")])), Some(LineClass::Primary));
        assert_eq!(line_class(&t(&[("highway", "footway")])), Some(LineClass::Path));
        assert_eq!(line_class(&t(&[("highway", "proposed")])), None);
        assert_eq!(line_class(&t(&[("railway", "subway")])), Some(LineClass::Railway));
        assert_eq!(line_class(&t(&[("power", "minor_line")])), Some(LineClass::MinorPowerLine));
        assert!(is_underground(&t(&[("railway", "subway"), ("tunnel", "yes")])));
        assert!(is_underground(&t(&[("railway", "subway"), ("layer", "-2")])));
        assert!(!is_underground(&t(&[("railway", "subway")])));
        assert!(is_underground(&t(&[("waterway", "stream"), ("tunnel", "culvert")])));
        assert!(!is_underground(&t(&[("highway", "footway"), ("tunnel", "building_passage")])));
        assert_eq!(line_width_mm(LineClass::Primary, &t(&[("width", "18.5")])), 18_500);
        assert_eq!(line_width_mm(LineClass::Primary, &t(&[("lanes", "4")])), 14_000);
        assert_eq!(line_width_mm(LineClass::River, &t(&[("lanes", "4")])), 20_000, "lanes only for roads");
        assert_eq!(line_width_mm(LineClass::Tertiary, &t(&[("width", "9000")])), 10_000, "an absurd width is ignored");
        assert_eq!(line_width_mm(LineClass::PowerLine, &t(&[("width", "30")])), 1_000);
        assert_eq!(line_name(LineClass::PowerLine, &t(&[("name", "PL-110")])), "");
        assert_eq!(line_name(LineClass::Residential, &t(&[("ref", "T-2117")])), "T-2117");
        assert_eq!(area_name(AreaClass::Industrial, &t(&[("name", "Plant")])), "");
        assert_eq!(area_name(AreaClass::Park, &t(&[("name", "Shevchenko Garden")])), "Shevchenko Garden");
    }

    #[test]
    fn polylines_and_rings_are_clipped_exactly_to_the_rectangle() {
        let r = (0.0, 0.0, 100.0, 100.0);
        // In, out, back in: two pieces, cut exactly on the edges.
        let pieces = clip_polyline(&[(50.0, 50.0), (150.0, 50.0), (150.0, 80.0), (50.0, 80.0)], r);
        assert_eq!(pieces, vec![vec![(50.0, 50.0), (100.0, 50.0)], vec![(100.0, 80.0), (50.0, 80.0)]]);
        // Cutting past a corner entirely outside: nothing.
        assert!(clip_polyline(&[(-10.0, 90.0), (10.0, 130.0)], r).is_empty());
        // Cutting across a corner inside: the piece between the two edges.
        assert_eq!(clip_polyline(&[(-10.0, 50.0), (50.0, 150.0)], r).len(), 1);
        // Passing straight through.
        assert_eq!(clip_polyline(&[(-50.0, 10.0), (150.0, 10.0)], r), vec![vec![(0.0, 10.0), (100.0, 10.0)]]);
        // A square half outside: clipped on the edge, area halved.
        let ring = clip_ring(&[(50.0, 20.0), (150.0, 20.0), (150.0, 60.0), (50.0, 60.0)], r);
        assert!((geo::ring_area(&ring) - 2000.0).abs() < 1e-9, "{ring:?}");
        assert!(ring.iter().all(|p| p.0 <= 100.0));
        // A ring around the whole rectangle becomes the rectangle; one fully outside vanishes.
        assert!((geo::ring_area(&clip_ring(&[(-10.0, -10.0), (110.0, -10.0), (110.0, 110.0), (-10.0, 110.0)], r)) - 10_000.0).abs() < 1e-9);
        assert!(clip_ring(&[(200.0, 200.0), (300.0, 200.0), (300.0, 300.0)], r).len() < 3);
        // Simplification keeps a closed ring closed (and open in the file).
        let wiggly: Vec<Pt> = (0..40).map(|k| (f64::from(k), 0.1 * f64::from(k % 2))).chain([(39.0, 20.0), (0.0, 20.0)]).collect();
        let s = simplify_ring(&wiggly, 0.5);
        assert_eq!(s.len(), 4, "{s:?}");
        assert!(ring_mm(&s).unwrap().first() != ring_mm(&s).unwrap().last());
    }

    #[test]
    fn a_line_through_the_military_buffer_is_cut_there() {
        let mut mil = BufferedSet::new(150.0);
        mil.push(geo::Shape::Point((500.0, 0.0)));
        let (parts, cut) = cut_military(&[(0.0, 0.0), (1000.0, 0.0)], &mil);
        assert!(cut);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].last().unwrap().0 < 350.0 + 1e-9 && parts[1][0].0 > 650.0 - 1e-9, "{parts:?}");
        let (parts, cut) = cut_military(&[(0.0, 500.0), (1000.0, 500.0)], &mil);
        assert!(!cut && parts.len() == 1 && parts[0].len() > 2, "densified but whole");
    }
}
