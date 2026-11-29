//! What the index keeps: compact element records, the tag whitelist and class rules (the same selection as the
//! Overpass queries in `osm::CLASSES` and `viewport::VIEWPORT_CLASS`), tile addressing and geometry helpers.

use crate::extract::pbf::PbfError;
use crate::osm::{ROAD_CLASSES, in_layer_class, is_layer_class};
use std::collections::{BTreeMap, BTreeSet};

/// Tile size in 1e-7 degree (0.05 degree), the same grid as the viewport cache.
pub const TILE_E7: i64 = crate::viewport::TILE_E7;

pub const T_NODE: u8 = 0;
pub const T_WAY: u8 = 1;
pub const T_REL: u8 = 2;

/// Tile file kinds.
pub const F_BUILDINGS: u8 = 0;
pub const F_ROADS: u8 = 1;
pub const F_OTHER: u8 = 2;
/// Map-layer elements not already in another file: land cover, other highways, rail, trees (index version 2).
pub const F_LAYERS: u8 = 3;
pub const FILE_LETTER: [char; 4] = ['b', 'r', 'o', 'l'];

pub const VIEWPORT_ROADS: [&str; 10] =
    ["motorway", "trunk", "primary", "secondary", "tertiary", "unclassified", "residential", "living_street", "service", "track"];
pub const PLACES: [&str; 5] = ["city", "town", "village", "hamlet", "suburb"];
pub const MILITARY_BUILDINGS: [&str; 3] = ["bunker", "military", "barracks"];

/// Only these tag keys are kept; nothing else is used by the pack builder or the viewport (no operator, no addresses).
const KEEP_KEYS: [&str; 24] = [
    "building", "building:levels", "height", "roof:height", "roof:levels", "name", "name:en", "ref", "power", "highway", "military",
    "landuse", "natural", "waterway", "place", "type", "voltage", "leisure", "water", "railway", "width", "lanes", "tunnel", "layer",
];

pub type Tags = BTreeMap<String, String>;

pub fn keep_tag(k: &str) -> bool {
    KEEP_KEYS.contains(&k)
}

/// One member of a relation with its way geometry (lat, lon in 1e-7 degree).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RMember {
    pub id: i64,
    pub role: String,
    pub pts: Vec<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rec {
    pub kind: u8,
    pub id: i64,
    pub tags: Tags,
    /// Way node ids (aligned with `pts`).
    pub nodes: Vec<i64>,
    /// Node position, or way geometry: (lat, lon) in 1e-7 degree.
    pub pts: Vec<(i32, i32)>,
    pub members: Vec<RMember>,
}

impl Rec {
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(String::as_str)
    }
}

// ---- varint codec ------------------------------------------------------------------------------------

pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub fn put_zz(out: &mut Vec<u8>, v: i64) {
    put_varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}

impl Cur<'_> {
    fn var(&mut self) -> Result<u64, PbfError> {
        let (mut v, mut s) = (0u64, 0);
        loop {
            let Some(&x) = self.b.get(self.p) else { return Err(PbfError::Corrupt("a stored record ends early".into())) };
            self.p += 1;
            v |= u64::from(x & 0x7f) << s;
            if x & 0x80 == 0 {
                return Ok(v);
            }
            s += 7;
            if s > 63 {
                return Err(PbfError::Corrupt("a stored varint is too long".into()));
            }
        }
    }
    fn zz(&mut self) -> Result<i64, PbfError> {
        let v = self.var()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }
    fn str(&mut self) -> Result<String, PbfError> {
        let n = self.var()? as usize;
        if n > self.b.len() - self.p {
            return Err(PbfError::Corrupt("a stored string runs past its record".into()));
        }
        let s = String::from_utf8_lossy(&self.b[self.p..self.p + n]).into_owned();
        self.p += n;
        Ok(s)
    }
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn put_pts(out: &mut Vec<u8>, pts: &[(i32, i32)]) {
    put_varint(out, pts.len() as u64);
    let (mut a, mut o) = (0i64, 0i64);
    for &(lat, lon) in pts {
        put_zz(out, i64::from(lat) - a);
        put_zz(out, i64::from(lon) - o);
        a = i64::from(lat);
        o = i64::from(lon);
    }
}

fn get_pts(c: &mut Cur) -> Result<Vec<(i32, i32)>, PbfError> {
    let n = c.var()? as usize;
    if n > 50_000_000 {
        return Err(PbfError::Corrupt("a stored geometry is absurdly long".into()));
    }
    let mut v = Vec::with_capacity(n.min(1 << 16));
    let (mut a, mut o) = (0i64, 0i64);
    for _ in 0..n {
        a += c.zz()?;
        o += c.zz()?;
        v.push((a as i32, o as i32));
    }
    Ok(v)
}

impl Rec {
    /// `[kind][id][tags][body]`, varints and delta coding.
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(64 + self.pts.len() * 4);
        o.push(self.kind);
        put_zz(&mut o, self.id);
        put_varint(&mut o, self.tags.len() as u64);
        for (k, v) in &self.tags {
            put_str(&mut o, k);
            put_str(&mut o, v);
        }
        match self.kind {
            T_NODE => put_pts(&mut o, &self.pts),
            T_WAY => {
                put_varint(&mut o, self.nodes.len() as u64);
                let mut prev = 0i64;
                for n in &self.nodes {
                    put_zz(&mut o, n - prev);
                    prev = *n;
                }
                put_pts(&mut o, &self.pts);
            }
            _ => {
                put_varint(&mut o, self.members.len() as u64);
                for m in &self.members {
                    put_zz(&mut o, m.id);
                    put_str(&mut o, &m.role);
                    put_pts(&mut o, &m.pts);
                }
            }
        }
        o
    }

    pub fn decode(b: &[u8]) -> Result<Rec, PbfError> {
        let mut c = Cur { b, p: 1 };
        let kind = *b.first().ok_or_else(|| PbfError::Corrupt("an empty stored record".into()))?;
        let id = c.zz()?;
        let nt = c.var()? as usize;
        let mut tags = Tags::new();
        for _ in 0..nt {
            let k = c.str()?;
            let v = c.str()?;
            tags.insert(k, v);
        }
        let (mut nodes, mut pts, mut members) = (Vec::new(), Vec::new(), Vec::new());
        match kind {
            T_NODE => pts = get_pts(&mut c)?,
            T_WAY => {
                let n = c.var()? as usize;
                let mut prev = 0i64;
                for _ in 0..n.min(50_000_000) {
                    prev += c.zz()?;
                    nodes.push(prev);
                }
                pts = get_pts(&mut c)?;
            }
            T_REL => {
                let n = c.var()? as usize;
                for _ in 0..n.min(10_000_000) {
                    let id = c.zz()?;
                    let role = c.str()?;
                    members.push(RMember { id, role, pts: get_pts(&mut c)? });
                }
            }
            k => return Err(PbfError::Corrupt(format!("unknown stored record kind {k}"))),
        }
        Ok(Rec { kind, id, tags, nodes, pts, members })
    }
}

// ---- rules ----------------------------------------------------------------------------------------------

pub fn is_military(t: &Tags) -> bool {
    t.contains_key("military")
        || t.get("landuse").is_some_and(|v| v == "military")
        || t.get("building").is_some_and(|v| MILITARY_BUILDINGS.contains(&v.as_str()))
}

fn tv<'a>(t: &'a Tags, k: &str) -> Option<&'a str> {
    t.get(k).map(String::as_str)
}

fn is_multipolygon(t: &Tags) -> bool {
    tv(t, "type") == Some("multipolygon")
}

fn kind_name(kind: u8) -> &'static str {
    match kind {
        T_NODE => "node",
        T_WAY => "way",
        _ => "relation",
    }
}

/// Whether an element belongs to any map-layer class.
pub fn is_layer_element(kind: u8, t: &Tags) -> bool {
    crate::osm::LAYER_CLASSES.iter().any(|c| in_layer_class(c, kind_name(kind), t))
}

/// The tile files an element is stored in (empty: not kept). `rel_ok`: relations are judged by their own tags.
pub fn files_of(kind: u8, t: &Tags) -> Vec<u8> {
    let mut f = files_of_base(kind, t);
    // Map-layer elements go to their own file unless a road or other file already holds them (the layer classes
    // read those files too).
    if !f.contains(&F_ROADS) && !f.contains(&F_OTHER) && is_layer_element(kind, t) {
        f.push(F_LAYERS);
    }
    f
}

fn files_of_base(kind: u8, t: &Tags) -> Vec<u8> {
    let mut f = Vec::new();
    match kind {
        T_NODE => {
            let power = matches!(tv(t, "power"), Some("tower" | "pole" | "substation"));
            let place = tv(t, "place").is_some_and(|p| PLACES.contains(&p));
            if power || place || is_military(t) {
                f.push(F_OTHER);
            }
        }
        T_WAY => {
            if t.contains_key("building") {
                f.push(F_BUILDINGS);
            }
            if tv(t, "highway").is_some_and(|h| VIEWPORT_ROADS.contains(&h)) {
                f.push(F_ROADS);
            }
            let power = matches!(tv(t, "power"), Some("line" | "minor_line" | "substation"));
            let water = tv(t, "natural") == Some("water")
                || matches!(tv(t, "waterway"), Some("river" | "stream" | "canal"))
                || tv(t, "landuse") == Some("reservoir");
            if power || water || is_military(t) {
                f.push(F_OTHER);
            }
        }
        _ => {
            if t.contains_key("building") && is_multipolygon(t) {
                f.push(F_BUILDINGS);
            }
            let water = (tv(t, "natural") == Some("water") || tv(t, "landuse") == Some("reservoir")) && is_multipolygon(t);
            if tv(t, "power") == Some("substation") || water || is_military(t) {
                f.push(F_OTHER);
            }
        }
    }
    f
}

/// Does a stored element belong to the Overpass class `class` (`osm::CLASSES` names, or `viewport`)?
pub fn in_class(class: &str, r: &Rec) -> bool {
    let t = &r.tags;
    let sub = tv(t, "power") == Some("substation");
    match class {
        "towers" => r.kind == T_NODE && tv(t, "power") == Some("tower"),
        "poles" => r.kind == T_NODE && tv(t, "power") == Some("pole"),
        "lines" => r.kind == T_WAY && matches!(tv(t, "power"), Some("line" | "minor_line")),
        "substations" => sub,
        "buildings" => (r.kind == T_WAY && t.contains_key("building")) || (r.kind == T_REL && t.contains_key("building") && is_multipolygon(t)),
        "roads" => r.kind == T_WAY && tv(t, "highway").is_some_and(|h| ROAD_CLASSES.contains(&h)),
        "places" => r.kind == T_NODE && tv(t, "place").is_some_and(|p| PLACES.contains(&p)),
        "military" => is_military(t),
        c if is_layer_class(c) => in_layer_class(c, kind_name(r.kind), t),
        "viewport" => {
            (r.kind == T_WAY && (tv(t, "highway").is_some_and(|h| VIEWPORT_ROADS.contains(&h)) || t.contains_key("building")))
                || (r.kind == T_REL && t.contains_key("building") && is_multipolygon(t))
                || (r.kind == T_WAY && matches!(tv(t, "power"), Some("line" | "minor_line")))
                || (r.kind == T_NODE && matches!(tv(t, "power"), Some("tower" | "pole")))
                || sub
                || (r.kind == T_WAY && (tv(t, "natural") == Some("water") || matches!(tv(t, "waterway"), Some("river" | "stream" | "canal"))))
                || (r.kind == T_REL && tv(t, "natural") == Some("water") && is_multipolygon(t))
                || (r.kind == T_NODE && tv(t, "place").is_some_and(|p| PLACES.contains(&p)))
                || is_military(t)
        }
        _ => false,
    }
}

/// Tile files a class needs.
pub fn files_for_class(class: &str) -> &'static [u8] {
    match class {
        "buildings" => &[F_BUILDINGS],
        "roads" => &[F_ROADS],
        "military" => &[F_OTHER, F_BUILDINGS],
        "viewport" => &[F_BUILDINGS, F_ROADS, F_OTHER],
        "landcover" | "rail_water" => &[F_OTHER, F_LAYERS],
        "streets" => &[F_ROADS, F_LAYERS],
        "trees" => &[F_LAYERS],
        _ => &[F_OTHER],
    }
}

// ---- geometry ------------------------------------------------------------------------------------------

pub fn tile_of(lat_e7: i32, lon_e7: i32) -> (i64, i64) {
    (i64::from(lon_e7).div_euclid(TILE_E7), i64::from(lat_e7).div_euclid(TILE_E7))
}

/// Does the segment touch the closed rectangle (Liang-Barsky)? Coordinates as f64 (any unit).
pub fn seg_hits_rect(a: (f64, f64), b: (f64, f64), x0: f64, y0: f64, x1: f64, y1: f64) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [(-dx, a.0 - x0), (dx, x1 - a.0), (-dy, a.1 - y0), (dy, y1 - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return false;
                }
                t1 = t1.min(r);
            }
        }
    }
    true
}

/// Tiles an element's geometry touches. Lines: every tile a segment passes through. Closed rings: the tiles of
/// their bounding box (so a large area such as a military zone is found from inside it) when that is at most 64 tiles.
pub fn tiles_of_pts(pts: &[(i32, i32)], closed_area: bool, out: &mut BTreeSet<(i64, i64)>) {
    let Some(&first) = pts.first() else { return };
    if pts.len() == 1 {
        out.insert(tile_of(first.0, first.1));
        return;
    }
    let (mut la0, mut la1, mut lo0, mut lo1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for &(la, lo) in pts {
        la0 = la0.min(la);
        la1 = la1.max(la);
        lo0 = lo0.min(lo);
        lo1 = lo1.max(lo);
    }
    let (tx0, ty0) = tile_of(la0, lo0);
    let (tx1, ty1) = tile_of(la1, lo1);
    if closed_area && (tx1 - tx0 + 1) * (ty1 - ty0 + 1) <= 64 {
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                out.insert((tx, ty));
            }
        }
        return;
    }
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (ax, ay) = (tile_of(a.0, a.1).0, tile_of(a.0, a.1).1);
        let (bx, by) = (tile_of(b.0, b.1).0, tile_of(b.0, b.1).1);
        if ax == bx && ay == by {
            out.insert((ax, ay));
            continue;
        }
        for ty in ay.min(by)..=ay.max(by) {
            for tx in ax.min(bx)..=ax.max(bx) {
                let (x0, y0) = ((tx * TILE_E7) as f64, (ty * TILE_E7) as f64);
                if seg_hits_rect((f64::from(a.1), f64::from(a.0)), (f64::from(b.1), f64::from(b.0)), x0, y0, x0 + TILE_E7 as f64, y0 + TILE_E7 as f64) {
                    out.insert((tx, ty));
                }
            }
        }
    }
}

pub fn tiles_of(r: &Rec) -> BTreeSet<(i64, i64)> {
    let mut out = BTreeSet::new();
    match r.kind {
        T_REL => {
            let (mut la0, mut la1, mut lo0, mut lo1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            for &(la, lo) in r.members.iter().flat_map(|m| m.pts.iter()) {
                la0 = la0.min(la);
                la1 = la1.max(la);
                lo0 = lo0.min(lo);
                lo1 = lo1.max(lo);
            }
            if la0 > la1 {
                return out;
            }
            let ((tx0, ty0), (tx1, ty1)) = (tile_of(la0, lo0), tile_of(la1, lo1));
            if (tx1 - tx0 + 1) * (ty1 - ty0 + 1) <= 64 {
                for ty in ty0..=ty1 {
                    for tx in tx0..=tx1 {
                        out.insert((tx, ty));
                    }
                }
            } else {
                for m in &r.members {
                    tiles_of_pts(&m.pts, false, &mut out);
                }
            }
        }
        T_WAY => {
            let closed = r.pts.len() >= 4 && r.pts.first() == r.pts.last();
            tiles_of_pts(&r.pts, closed, &mut out);
        }
        _ => tiles_of_pts(&r.pts, false, &mut out),
    }
    out
}

/// Bounding box centre as Overpass `out center` reports it (degrees).
pub fn centre_of(r: &Rec) -> Option<(f64, f64)> {
    let mut b: Option<(i32, i32, i32, i32)> = None;
    let mut add = |&(la, lo): &(i32, i32)| {
        b = Some(match b {
            None => (la, la, lo, lo),
            Some((a0, a1, o0, o1)) => (a0.min(la), a1.max(la), o0.min(lo), o1.max(lo)),
        });
    };
    r.pts.iter().for_each(&mut add);
    r.members.iter().flat_map(|m| m.pts.iter()).for_each(&mut add);
    b.map(|(a0, a1, o0, o1)| ((f64::from(a0) + f64::from(a1)) / 2e7, (f64::from(o0) + f64::from(o1)) / 2e7))
}

/// Does an element touch the box (degrees; inclusive)? Nodes: inside. Ways and relations: a vertex inside or a segment crossing.
pub fn touches_bbox(r: &Rec, w: f64, s: f64, e: f64, n: f64) -> bool {
    let p = |&(la, lo): &(i32, i32)| (f64::from(lo) / 1e7, f64::from(la) / 1e7);
    let inside = |q: (f64, f64)| (w..=e).contains(&q.0) && (s..=n).contains(&q.1);
    let line = |pts: &[(i32, i32)]| {
        if pts.len() == 1 {
            return inside(p(&pts[0]));
        }
        pts.windows(2).any(|v| seg_hits_rect(p(&v[0]), p(&v[1]), w, s, e, n))
    };
    match r.kind {
        T_NODE => r.pts.first().is_some_and(|q| inside(p(q))),
        T_WAY => line(&r.pts),
        _ => r.members.iter().any(|m| line(&m.pts)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(v: &[(&str, &str)]) -> Tags {
        v.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect()
    }

    #[test]
    fn records_round_trip() {
        let w = Rec {
            kind: T_WAY,
            id: 123_456_789_012,
            tags: tags(&[("building", "yes"), ("name", "Школа")]),
            nodes: vec![10, 11, 12, 10],
            pts: vec![(502_000_000, 302_000_000), (502_000_100, 302_000_050), (502_000_050, 302_000_200), (502_000_000, 302_000_000)],
            members: vec![],
        };
        assert_eq!(Rec::decode(&w.encode()).unwrap(), w);
        let r = Rec {
            kind: T_REL,
            id: 5,
            tags: tags(&[("building", "yes"), ("type", "multipolygon")]),
            nodes: vec![],
            pts: vec![],
            members: vec![RMember { id: 9, role: "outer".into(), pts: vec![(1, 2), (3, -4)] }, RMember { id: 8, role: "inner".into(), pts: vec![] }],
        };
        assert_eq!(Rec::decode(&r.encode()).unwrap(), r);
        assert!(Rec::decode(&r.encode()[..4]).is_err());
    }

    #[test]
    fn rules_match_the_overpass_classes() {
        let b = Rec { kind: T_WAY, id: 1, tags: tags(&[("building", "bunker")]), nodes: vec![], pts: vec![], members: vec![] };
        assert_eq!(files_of(T_WAY, &b.tags), vec![F_BUILDINGS, F_OTHER], "a bunker is a building and a military feature");
        assert!(in_class("buildings", &b) && in_class("military", &b) && !in_class("roads", &b));
        let road = Rec { kind: T_WAY, id: 2, tags: tags(&[("highway", "service")]), nodes: vec![], pts: vec![], members: vec![] };
        assert!(!in_class("roads", &road), "service roads are viewport-only");
        assert!(in_class("viewport", &road));
        assert_eq!(files_of(T_WAY, &road.tags), vec![F_ROADS]);
        let mp = tags(&[("building", "yes"), ("type", "multipolygon")]);
        assert_eq!(files_of(T_REL, &mp), vec![F_BUILDINGS]);
        assert!(files_of(T_REL, &tags(&[("building", "yes")])).is_empty(), "only multipolygon relations");
        assert!(files_of(T_NODE, &tags(&[("amenity", "cafe")])).is_empty());
        // Map layers: own file unless a road or other file already holds the element.
        assert_eq!(files_of(T_WAY, &tags(&[("landuse", "forest")])), vec![F_LAYERS]);
        assert_eq!(files_of(T_REL, &tags(&[("leisure", "park"), ("type", "multipolygon")])), vec![F_LAYERS]);
        assert_eq!(files_of(T_WAY, &tags(&[("natural", "water")])), vec![F_OTHER], "water is already in the other file");
        assert_eq!(files_of(T_WAY, &tags(&[("highway", "service")])), vec![F_ROADS]);
        assert_eq!(files_of(T_WAY, &tags(&[("highway", "footway")])), vec![F_LAYERS]);
        assert_eq!(files_of(T_WAY, &tags(&[("railway", "tram")])), vec![F_LAYERS]);
        assert_eq!(files_of(T_NODE, &tags(&[("natural", "tree")])), vec![F_LAYERS]);
        let fw = Rec { kind: T_WAY, id: 3, tags: tags(&[("highway", "footway")]), nodes: vec![], pts: vec![], members: vec![] };
        assert!(in_class("streets", &fw) && !in_class("roads", &fw) && !in_class("viewport", &fw));
        assert!(files_for_class("streets").contains(&F_ROADS) && files_for_class("landcover").contains(&F_OTHER));
    }

    #[test]
    fn tile_addressing_at_edges_and_for_ukraine() {
        assert_eq!(tile_of(502_000_000, 302_000_000), (604, 1004));
        assert_eq!(tile_of(501_999_999, 301_999_999), (603, 1003), "the tile below the edge");
        assert_eq!(tile_of(440_000_000, 220_000_000), (440, 880));
        // A segment crossing three tiles diagonally touches those tiles only.
        let mut s = BTreeSet::new();
        tiles_of_pts(&[(100_000, 100_000), (100_000 + 2 * TILE_E7 as i32, 100_000 + 2 * TILE_E7 as i32)], false, &mut s);
        assert!(s.contains(&(2, 2)) && s.contains(&(0, 0)) && s.contains(&(1, 1)), "{s:?}");
        assert!(!s.contains(&(2, 0)) && !s.contains(&(0, 2)), "{s:?}");
        assert!(s.len() <= 7, "corner touches add neighbours only: {s:?}");
    }

    #[test]
    fn segment_rectangle_tests() {
        assert!(seg_hits_rect((0.0, 0.0), (10.0, 10.0), 4.0, 4.0, 6.0, 6.0));
        assert!(!seg_hits_rect((0.0, 0.0), (10.0, 0.0), 4.0, 4.0, 6.0, 6.0));
        assert!(seg_hits_rect((5.0, 5.0), (5.0, 5.0), 4.0, 4.0, 6.0, 6.0));
        assert!(seg_hits_rect((0.0, 5.0), (4.0, 5.0), 4.0, 4.0, 6.0, 6.0), "touching the edge counts");
    }
}
