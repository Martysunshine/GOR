//! The vector data of one map viewport, as `gor-area viewport` writes it.
//!
//! Coordinates are integers in 1e-7 degree (`[lon_e7, lat_e7]`). Parsing is tolerant of
//! missing optional keys (an older or newer tool) but strict about the shapes it draws:
//! a malformed feature is skipped and counted in [`ViewportData::skipped`], a document
//! that is not an object or has no `bbox_e7` is an error.

use serde_json::Value;

/// One point, `[lon_e7, lat_e7]`.
pub type E7 = [i64; 2];

/// Degrees from an integer in 1e-7 degree.
pub fn deg(e7: i64) -> f64 {
    e7 as f64 / 1e7
}

/// A polyline with its bounding box `[min_lon, min_lat, max_lon, max_lat]` (e7).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub pts: Vec<E7>,
    pub bb: [i64; 4],
}

/// A closed ring (first point not repeated) with its box and a triangulation (indices into `pts`).
#[derive(Clone, Debug, PartialEq)]
pub struct Poly {
    pub pts: Vec<E7>,
    pub bb: [i64; 4],
    pub tris: Vec<u32>,
}

/// Road classes the tool returns, most important first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoadClass {
    Motorway,
    Trunk,
    Primary,
    Secondary,
    Tertiary,
    Residential,
    Service,
    Track,
}

impl RoadClass {
    pub fn parse(s: &str) -> Self {
        match s {
            "motorway" | "motorway_link" => Self::Motorway,
            "trunk" | "trunk_link" => Self::Trunk,
            "primary" | "primary_link" => Self::Primary,
            "secondary" | "secondary_link" => Self::Secondary,
            "tertiary" | "tertiary_link" => Self::Tertiary,
            "service" => Self::Service,
            "track" => Self::Track,
            _ => Self::Residential, // unclassified, residential, living_street
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Road {
    pub class: RoadClass,
    pub name: String,
    pub line: Line,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Building {
    pub depot: bool,
    pub ring: Poly,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PowerLine {
    pub minor: bool,
    pub line: Line,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Substation {
    pub pos: E7,
    pub name: String,
}

/// Water: a filled area (lake, pond, reservoir) or a waterway line.
#[derive(Clone, Debug, PartialEq)]
pub enum Water {
    Area { ring: Poly, name: String },
    Way { kind: WaterwayKind, line: Line, name: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterwayKind {
    River,
    Canal,
    Stream,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaceKind {
    City,
    Town,
    Village,
    Suburb,
    Hamlet,
}

impl PlaceKind {
    fn parse(s: &str) -> Self {
        match s {
            "city" => Self::City,
            "town" => Self::Town,
            "village" => Self::Village,
            "suburb" => Self::Suburb,
            _ => Self::Hamlet,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub kind: PlaceKind,
    pub name: String,
    pub pos: E7,
}

/// The parsed viewport document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewportData {
    /// West, south, east, north in e7 degrees.
    pub bbox_e7: [i64; 4],
    pub zoom_km: f64,
    pub osm_timestamp: String,
    pub roads: Vec<Road>,
    pub buildings: Vec<Building>,
    /// `[lon_e7, lat_e7, count]` per density cell (buildings not drawn as polygons).
    pub density: Vec<[i64; 3]>,
    pub density_cell_e7: i64,
    pub power_lines: Vec<PowerLine>,
    pub towers: Vec<E7>,
    pub poles: Vec<E7>,
    pub substations: Vec<Substation>,
    pub water: Vec<Water>,
    pub places: Vec<Place>,
    /// Tiles the tool used and how many of them came from its cache.
    pub tiles_total: u32,
    pub tiles_cached: u32,
    /// Features that were malformed and skipped.
    pub skipped: u32,
}

fn bb_of(pts: &[E7]) -> [i64; 4] {
    let mut bb = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
    for p in pts {
        bb[0] = bb[0].min(p[0]);
        bb[1] = bb[1].min(p[1]);
        bb[2] = bb[2].max(p[0]);
        bb[3] = bb[3].max(p[1]);
    }
    bb
}

fn points(v: &Value) -> Option<Vec<E7>> {
    v.as_array()?.iter().map(|p| Some([p.get(0)?.as_i64()?, p.get(1)?.as_i64()?])).collect()
}

fn line_of(v: &Value) -> Option<Line> {
    let pts = points(v)?;
    (pts.len() >= 2).then(|| Line { bb: bb_of(&pts), pts })
}

fn poly_of(v: &Value) -> Option<Poly> {
    let mut pts = points(v)?;
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    if pts.len() < 3 {
        return None;
    }
    let tris = triangulate(&pts);
    (!tris.is_empty()).then(|| Poly { bb: bb_of(&pts), pts, tris })
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn pos_of(v: &Value) -> Option<E7> {
    Some([v.get(0)?.as_i64()?, v.get(1)?.as_i64()?])
}

/// Parse the document `gor-area viewport` writes.
pub fn parse_viewport(doc: &Value) -> Result<ViewportData, String> {
    if !doc.is_object() {
        return Err("the map data is not a JSON object".into());
    }
    let bbox: Vec<i64> = doc
        .get("bbox_e7")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let [w, s, e, n] = bbox[..] else { return Err("the map data has no bbox_e7 of four numbers".into()) };
    let mut d = ViewportData {
        bbox_e7: [w, s, e, n],
        zoom_km: doc.get("zoom_km").and_then(Value::as_f64).unwrap_or(0.0),
        osm_timestamp: text(doc, "osm_timestamp"),
        ..Default::default()
    };
    let items = |key: &str| -> Vec<&Value> { doc.get(key).and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default() };
    for r in items("roads") {
        match r.get("line").and_then(line_of) {
            Some(line) => d.roads.push(Road { class: RoadClass::parse(r.get("class").and_then(Value::as_str).unwrap_or("")), name: text(r, "name"), line }),
            None => d.skipped += 1,
        }
    }
    for b in items("buildings") {
        match b.get("ring").and_then(poly_of) {
            Some(ring) => d.buildings.push(Building { depot: b.get("kind").and_then(Value::as_str) == Some("depot"), ring }),
            None => d.skipped += 1,
        }
    }
    if let Some(den) = doc.get("building_density") {
        d.density_cell_e7 = den.get("cell_e7").and_then(Value::as_i64).unwrap_or(20_000);
        if let Some(cells) = den.get("cells").and_then(Value::as_array) {
            for c in cells {
                match (c.get(0).and_then(Value::as_i64), c.get(1).and_then(Value::as_i64), c.get(2).and_then(Value::as_i64)) {
                    (Some(x), Some(y), Some(k)) => d.density.push([x, y, k]),
                    _ => d.skipped += 1,
                }
            }
        }
    }
    for l in items("power_lines") {
        match l.get("line").and_then(line_of) {
            Some(line) => d.power_lines.push(PowerLine { minor: l.get("kind").and_then(Value::as_str) == Some("minor_line"), line }),
            None => d.skipped += 1,
        }
    }
    for t in items("towers") {
        match pos_of(t) {
            Some(p) => d.towers.push(p),
            None => d.skipped += 1,
        }
    }
    for t in items("poles") {
        match pos_of(t) {
            Some(p) => d.poles.push(p),
            None => d.skipped += 1,
        }
    }
    for s in items("substations") {
        match s.get("pos").and_then(pos_of) {
            Some(pos) => d.substations.push(Substation { pos, name: text(s, "name") }),
            None => d.skipped += 1,
        }
    }
    for w in items("water") {
        let name = text(w, "name");
        if let Some(ring) = w.get("ring") {
            match poly_of(ring) {
                Some(ring) => d.water.push(Water::Area { ring, name }),
                None => d.skipped += 1,
            }
        } else if let Some(line) = w.get("line").and_then(line_of) {
            let kind = match w.get("kind").and_then(Value::as_str) {
                Some("river") => WaterwayKind::River,
                Some("canal") => WaterwayKind::Canal,
                _ => WaterwayKind::Stream,
            };
            d.water.push(Water::Way { kind, line, name });
        } else {
            d.skipped += 1;
        }
    }
    for p in items("places") {
        match p.get("pos").and_then(pos_of) {
            Some(pos) if !text(p, "name").is_empty() => {
                d.places.push(Place { kind: PlaceKind::parse(p.get("kind").and_then(Value::as_str).unwrap_or("")), name: text(p, "name"), pos });
            }
            _ => d.skipped += 1,
        }
    }
    let tiles = items("tiles");
    d.tiles_total = tiles.len() as u32;
    d.tiles_cached = tiles.iter().filter(|t| t.get("cached").and_then(Value::as_bool) == Some(true)).count() as u32;
    Ok(d)
}

impl ViewportData {
    /// Whether the data covers the box (west, south, east, north in degrees).
    pub fn covers(&self, bbox: (f64, f64, f64, f64)) -> bool {
        deg(self.bbox_e7[0]) <= bbox.0 && deg(self.bbox_e7[1]) <= bbox.1 && deg(self.bbox_e7[2]) >= bbox.2 && deg(self.bbox_e7[3]) >= bbox.3
    }

    /// Buildings (polygons plus density cells) and towers whose position lies inside the box (degrees).
    pub fn counts_in(&self, bbox: (f64, f64, f64, f64)) -> InView {
        let inside = |p: E7| {
            let (lon, lat) = (deg(p[0]), deg(p[1]));
            lon >= bbox.0 && lon <= bbox.2 && lat >= bbox.1 && lat <= bbox.3
        };
        let centroid = |r: &Poly| [(r.bb[0] + r.bb[2]) / 2, (r.bb[1] + r.bb[3]) / 2];
        let mut buildings = self.buildings.iter().filter(|b| inside(centroid(&b.ring))).count() as u64;
        buildings += self.density.iter().filter(|c| inside([c[0], c[1]])).map(|c| c[2].max(0) as u64).sum::<u64>();
        InView {
            buildings,
            towers: self.towers.iter().filter(|p| inside(**p)).count() as u64,
            substations: self.substations.iter().filter(|s| inside(s.pos)).count() as u64,
        }
    }
}

/// Counts of what lies inside a box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InView {
    pub buildings: u64,
    pub towers: u64,
    pub substations: u64,
}

// ---------------------------------------------------------------------------------------------
// Ear clipping (rings are small: buildings, ponds)
// ---------------------------------------------------------------------------------------------

fn area2(p: &[[f64; 2]]) -> f64 {
    let mut a = 0.0;
    for i in 0..p.len() {
        let (x0, y0) = (p[i][0], p[i][1]);
        let (x1, y1) = (p[(i + 1) % p.len()][0], p[(i + 1) % p.len()][1]);
        a += x0 * y1 - x1 * y0;
    }
    a
}

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn in_triangle(p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> bool {
    let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
}

/// Triangle indices of a simple ring (any winding). Degenerate or self-intersecting rings
/// may give fewer triangles than `n - 2`; they never panic.
pub fn triangulate(pts: &[E7]) -> Vec<u32> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    // Local, well-conditioned coordinates.
    let o = pts[0];
    let p: Vec<[f64; 2]> = pts.iter().map(|q| [(q[0] - o[0]) as f64, (q[1] - o[1]) as f64]).collect();
    let ccw = area2(&p) > 0.0;
    let mut idx: Vec<usize> = if ccw { (0..n).collect() } else { (0..n).rev().collect() };
    let mut out = Vec::with_capacity((n - 2) * 3);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (i0, i1, i2) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (p[i0], p[i1], p[i2]);
            if cross(a, b, c) <= 0.0 {
                continue;
            }
            let ear = idx.iter().all(|&j| j == i0 || j == i1 || j == i2 || p[j] == a || p[j] == b || p[j] == c || !in_triangle(p[j], a, b, c));
            if ear {
                out.extend([i0 as u32, i1 as u32, i2 as u32]);
                idx.remove(k);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Not a simple ring: fan the rest so something is drawn.
            for k in 1..idx.len() - 1 {
                out.extend([idx[0] as u32, idx[k] as u32, idx[k + 1] as u32]);
            }
            return out;
        }
    }
    if idx.len() == 3 {
        out.extend([idx[0] as u32, idx[1] as u32, idx[2] as u32]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "schema_version": 1, "bbox_e7": [290000000, 500000000, 290500000, 500300000], "zoom_km": 5.0,
            "osm_timestamp": "2026-11-01T00:00:00Z",
            "tiles": [{"ix":1,"iy":2,"cached":true},{"ix":2,"iy":2,"cached":false}],
            "roads": [{"id":1,"class":"primary","name":"M05","line":[[290000000,500000000],[290100000,500100000]]},
                      {"id":2,"class":"residential","name":"","line":[[290000000,500000000]]}],
            "buildings": [{"id":"7","kind":"building","ring":[[290010000,500010000],[290012000,500010000],[290012000,500012000],[290010000,500012000]]},
                          {"id":"8","kind":"depot","ring":[[1,1],[2,2]]}],
            "building_density": {"cell_e7": 20000, "cells": [[290020000,500020000,40]]},
            "power_lines": [{"id":3,"kind":"minor_line","line":[[290000000,500000000],[290300000,500000000]]}],
            "towers": [[290010000,500010000,5]], "poles": [[290020000,500020000,6]],
            "substations": [{"id":9,"kind":"node","pos":[290030000,500030000],"name":"S1"}],
            "water": [{"id":"w1","kind":"lake","name":"","ring":[[1,1],[100,1],[100,100],[1,100]]},
                      {"id":"w2","kind":"stream","name":"","line":[[1,1],[5,5]]}],
            "places": [{"id":1,"kind":"village","name":"Vasylkiv","pos":[290100000,500100000]}],
        })
    }

    #[test]
    fn parses_every_feature_class_and_skips_malformed_ones() {
        let d = parse_viewport(&sample()).unwrap();
        assert_eq!(d.roads.len(), 1);
        assert_eq!(d.roads[0].class, RoadClass::Primary);
        assert_eq!(d.buildings.len(), 1, "the 2-point ring is skipped");
        assert_eq!(d.buildings[0].ring.tris.len(), 6);
        assert_eq!(d.density, vec![[290_020_000, 500_020_000, 40]]);
        assert_eq!(d.power_lines.len(), 1);
        assert!(d.power_lines[0].minor);
        assert_eq!((d.towers.len(), d.poles.len(), d.substations.len()), (1, 1, 1));
        assert_eq!(d.water.len(), 2);
        assert_eq!(d.places[0].name, "Vasylkiv");
        assert_eq!((d.tiles_total, d.tiles_cached), (2, 1));
        assert_eq!(d.skipped, 2);
    }

    #[test]
    fn rejects_documents_without_a_box() {
        assert!(parse_viewport(&json!([1, 2])).is_err());
        assert!(parse_viewport(&json!({"roads": []})).is_err());
    }

    #[test]
    fn counts_and_coverage() {
        let d = parse_viewport(&sample()).unwrap();
        assert!(d.covers((29.0, 50.0, 29.05, 50.03)));
        assert!(!d.covers((28.9, 50.0, 29.05, 50.03)));
        let c = d.counts_in((29.0, 50.0, 29.05, 50.03));
        assert_eq!((c.buildings, c.towers, c.substations), (41, 1, 1));
        let none = d.counts_in((29.04, 50.02, 29.05, 50.03));
        assert_eq!((none.buildings, none.towers), (0, 0));
    }

    #[test]
    fn triangulates_a_concave_l_shape_without_overlap() {
        // An L-shaped ring of area 300: 6 vertices give 4 triangles.
        let l: Vec<E7> = vec![[0, 0], [20, 0], [20, 10], [10, 10], [10, 20], [0, 20]];
        let t = triangulate(&l);
        assert_eq!(t.len(), 12);
        let mut area = 0.0;
        for tri in t.chunks(3) {
            let (a, b, c) = (l[tri[0] as usize], l[tri[1] as usize], l[tri[2] as usize]);
            area += ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() as f64 / 2.0;
        }
        assert_eq!(area, 300.0);
        // Clockwise gives the same count.
        let cw: Vec<E7> = l.iter().rev().copied().collect();
        assert_eq!(triangulate(&cw).len(), 12);
    }

    #[test]
    fn degenerate_rings_do_not_panic() {
        assert!(triangulate(&[[0, 0], [1, 1]]).is_empty());
        let _ = triangulate(&[[0, 0], [5, 5], [10, 10], [0, 0], [3, 3]]);
    }
}
