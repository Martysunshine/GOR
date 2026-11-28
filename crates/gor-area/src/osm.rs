//! OpenStreetMap data: the Overpass query classes, bounding boxes (with tiling), merging of tiled
//! answers by OSM id, and the typed form of the JSON elements.

use serde::Deserialize;
use std::collections::BTreeMap;

pub const ROAD_CLASSES: [&str; 6] = ["trunk", "primary", "secondary", "tertiary", "unclassified", "residential"];

/// One Overpass query class: one combined query per class.
pub struct ClassDef {
    pub name: &'static str,
    /// Query body after the `[out:json][timeout:90][bbox:..];` prefix.
    pub body: &'static str,
    /// Large answers (many elements): tiled sooner.
    pub heavy: bool,
}

/// All classes, in fetch order. File names in the cache are `osm/<name>.json`.
pub const CLASSES: [ClassDef; 8] = [
    ClassDef { name: "towers", body: r#"node["power"="tower"];out;"#, heavy: false },
    ClassDef { name: "poles", body: r#"node["power"="pole"];out;"#, heavy: false },
    ClassDef { name: "lines", body: r#"way["power"~"^(line|minor_line)$"];out geom;"#, heavy: false },
    ClassDef { name: "substations", body: r#"nwr["power"="substation"];out center tags;"#, heavy: false },
    ClassDef {
        name: "buildings",
        body: r#"(way["building"];rel["building"]["type"="multipolygon"];);out geom;"#,
        heavy: true,
    },
    ClassDef {
        name: "roads",
        body: r#"way["highway"~"^(trunk|primary|secondary|tertiary|unclassified|residential)$"];out geom;"#,
        heavy: true,
    },
    ClassDef { name: "places", body: r#"node["place"~"^(city|town|village|hamlet|suburb)$"];out;"#, heavy: false },
    ClassDef {
        name: "military",
        body: r#"(nwr["military"];nwr["landuse"="military"];nwr["building"~"^(bunker|military|barracks)$"];);out geom tags;"#,
        heavy: false,
    },
];

pub fn class(name: &str) -> Option<&'static ClassDef> {
    CLASSES.iter().find(|c| c.name == name)
}

/// The progress step a class belongs to.
pub fn step_of(class: &str) -> &'static str {
    match class {
        "towers" | "poles" | "lines" | "substations" => "osm-power",
        "buildings" => "osm-buildings",
        _ => "osm-roads",
    }
}

/// A lon/lat box in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub south: f64,
    pub west: f64,
    pub north: f64,
    pub east: f64,
}

impl BBox {
    /// Overpass `[bbox:s,w,n,e]` text.
    pub fn overpass(&self) -> String {
        format!("{:.7},{:.7},{:.7},{:.7}", self.south, self.west, self.north, self.east)
    }

    /// A stable cache key for parts.
    pub fn key(&self) -> String {
        let e7 = |v: f64| (v * 1e7).round() as i64;
        format!("{}_{}_{}_{}", e7(self.south), e7(self.west), e7(self.north), e7(self.east))
    }

    pub fn width_m(&self) -> f64 {
        (self.east - self.west) * 111_320.0 * ((self.south + self.north) / 2.0).to_radians().cos()
    }

    pub fn height_m(&self) -> f64 {
        (self.north - self.south) * 111_320.0
    }

    pub fn area_km2(&self) -> f64 {
        self.width_m() * self.height_m() / 1e6
    }

    /// Split into a grid of tiles of about `tile_m` metres (at least one).
    pub fn tiles(&self, tile_m: f64) -> Vec<BBox> {
        let nx = (self.width_m() / tile_m).ceil().max(1.0) as usize;
        let ny = (self.height_m() / tile_m).ceil().max(1.0) as usize;
        let (dx, dy) = ((self.east - self.west) / nx as f64, (self.north - self.south) / ny as f64);
        let mut out = Vec::with_capacity(nx * ny);
        for j in 0..ny {
            for i in 0..nx {
                out.push(BBox {
                    south: self.south + dy * j as f64,
                    west: self.west + dx * i as f64,
                    north: if j + 1 == ny { self.north } else { self.south + dy * (j + 1) as f64 },
                    east: if i + 1 == nx { self.east } else { self.west + dx * (i + 1) as f64 },
                });
            }
        }
        out
    }

    pub fn quadrants(&self) -> [BBox; 4] {
        let (mx, my) = ((self.west + self.east) / 2.0, (self.south + self.north) / 2.0);
        [
            BBox { south: self.south, west: self.west, north: my, east: mx },
            BBox { south: self.south, west: mx, north: my, east: self.east },
            BBox { south: my, west: self.west, north: self.north, east: mx },
            BBox { south: my, west: mx, north: self.north, east: self.east },
        ]
    }
}

fn type_rank(t: &str) -> u8 {
    match t {
        "node" => 0,
        "way" => 1,
        _ => 2,
    }
}

/// Merge several Overpass answers into one document: elements unique by `(type, id)` in a fixed
/// order, the newest `timestamp_osm_base`, and for ways/relations the union of known geometry
/// points (a tile may report points outside it as `null`).
pub fn merge_docs(docs: Vec<serde_json::Value>) -> serde_json::Value {
    let mut by_key: BTreeMap<(u8, i64), serde_json::Value> = BTreeMap::new();
    let mut stamp = String::new();
    for mut doc in docs {
        if let Some(s) = doc.pointer("/osm3s/timestamp_osm_base").and_then(|s| s.as_str()) {
            if s > stamp.as_str() {
                stamp = s.to_string();
            }
        }
        let Some(els) = doc.get_mut("elements").and_then(|e| e.as_array_mut()) else { continue };
        for el in els.drain(..) {
            let key = (
                type_rank(el.get("type").and_then(|t| t.as_str()).unwrap_or("")),
                el.get("id").and_then(serde_json::Value::as_i64).unwrap_or(0),
            );
            match by_key.get_mut(&key) {
                None => {
                    by_key.insert(key, el);
                }
                Some(old) => fill_geometry(old, &el),
            }
        }
    }
    serde_json::json!({
        "version": 0.6,
        "osm3s": {"timestamp_osm_base": stamp},
        "elements": by_key.into_values().collect::<Vec<_>>(),
    })
}

fn fill_geometry(old: &mut serde_json::Value, new: &serde_json::Value) {
    if let (Some(a), Some(b)) = (old.get_mut("geometry").and_then(|g| g.as_array_mut()), new.get("geometry").and_then(|g| g.as_array())) {
        if a.len() == b.len() {
            for (x, y) in a.iter_mut().zip(b) {
                if x.is_null() && !y.is_null() {
                    *x = y.clone();
                }
            }
        }
    }
    if let (Some(a), Some(b)) = (old.get_mut("members").and_then(|g| g.as_array_mut()), new.get("members").and_then(|g| g.as_array())) {
        if a.len() == b.len() {
            for (x, y) in a.iter_mut().zip(b) {
                fill_geometry(x, y);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct LatLon {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Member {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(rename = "ref", default)]
    pub id: i64,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub geometry: Option<Vec<Option<LatLon>>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Element {
    #[serde(rename = "type")]
    pub kind: String,
    pub id: i64,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub nodes: Vec<i64>,
    #[serde(default)]
    pub geometry: Option<Vec<Option<LatLon>>>,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    #[serde(default)]
    pub center: Option<LatLon>,
    #[serde(default)]
    pub members: Vec<Member>,
}

impl Element {
    /// Node position, or the `center` of a way/relation.
    pub fn position(&self) -> Option<LatLon> {
        match (self.lat, self.lon) {
            (Some(lat), Some(lon)) => Some(LatLon { lat, lon }),
            _ => self.center,
        }
    }
    pub fn tag(&self, k: &str) -> Option<&str> {
        self.tags.get(k).map(String::as_str)
    }
}

#[derive(Clone, Debug, Default)]
pub struct OsmDoc {
    pub timestamp: String,
    pub elements: Vec<Element>,
}

#[derive(Deserialize)]
struct RawDoc {
    #[serde(default)]
    osm3s: Option<Osm3s>,
    #[serde(default)]
    elements: Vec<Element>,
}

#[derive(Deserialize)]
struct Osm3s {
    #[serde(default)]
    timestamp_osm_base: String,
}

impl OsmDoc {
    pub fn from_value(v: &serde_json::Value) -> Result<OsmDoc, serde_json::Error> {
        let raw: RawDoc = serde_json::from_value(v.clone())?;
        Ok(OsmDoc { timestamp: raw.osm3s.map(|o| o.timestamp_osm_base).unwrap_or_default(), elements: raw.elements })
    }
    pub fn from_slice(b: &[u8]) -> Result<OsmDoc, serde_json::Error> {
        let raw: RawDoc = serde_json::from_slice(b)?;
        Ok(OsmDoc { timestamp: raw.osm3s.map(|o| o.timestamp_osm_base).unwrap_or_default(), elements: raw.elements })
    }
}

/// Parse a metre value from a tag: `12`, `12.5`, `12,5`, `12 m`.
pub fn parse_metres(value: Option<&str>) -> Option<f64> {
    let s = value?.trim();
    let s = s.strip_suffix('m').map_or(s, str::trim_end);
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b',') {
        return None;
    }
    let (int, frac) = match s.find(['.', ',']) {
        None => (s, None),
        Some(i) => (&s[..i], Some(&s[i + 1..])),
    };
    if int.is_empty() || !int.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(f) = frac {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    s.replace(',', ".").parse().ok()
}

/// Display name: `name:en`, `name`, `ref` (in that order, from `keys`); never an operator.
pub fn name_of(tags: &BTreeMap<String, String>, keys: &[&str]) -> String {
    for k in ["name:en", "name", "ref"] {
        if keys.contains(&k) {
            if let Some(v) = tags.get(k) {
                let v = v.trim();
                if !v.is_empty() {
                    return v.chars().take(120).collect();
                }
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metre_values() {
        assert_eq!(parse_metres(Some("12")), Some(12.0));
        assert_eq!(parse_metres(Some(" 12,5 m ")), Some(12.5));
        assert_eq!(parse_metres(Some("7.25")), Some(7.25));
        assert_eq!(parse_metres(Some("tall")), None);
        assert_eq!(parse_metres(Some("12 ft")), None);
        assert_eq!(parse_metres(Some("")), None);
        assert_eq!(parse_metres(None), None);
    }

    #[test]
    fn bbox_tiles_cover_the_box_exactly() {
        let b = BBox { south: 50.0, west: 30.0, north: 50.06, east: 30.1 };
        let t = b.tiles(3000.0);
        assert_eq!(t.len(), 3 * 3, "6.7 km x 7.1 km needs 3 x 3 tiles of 3 km, got {}", t.len());
        assert_eq!(t[0].south, 50.0);
        assert_eq!(t.last().unwrap().north, 50.06);
        assert_eq!(t.last().unwrap().east, 30.1);
        let q = b.quadrants();
        assert_eq!(q[3].north, b.north);
        assert_eq!(b.tiles(1e6).len(), 1);
    }

    #[test]
    fn merge_dedups_and_fills_null_geometry() {
        let a = serde_json::json!({"osm3s":{"timestamp_osm_base":"2026-01-01T00:00:00Z"},"elements":[
            {"type":"way","id":5,"geometry":[{"lat":1.0,"lon":2.0},null]},
            {"type":"node","id":9,"lat":1.0,"lon":1.0}]});
        let b = serde_json::json!({"osm3s":{"timestamp_osm_base":"2026-01-02T00:00:00Z"},"elements":[
            {"type":"way","id":5,"geometry":[null,{"lat":3.0,"lon":4.0}]},
            {"type":"node","id":9,"lat":1.0,"lon":1.0},
            {"type":"node","id":2,"lat":0.0,"lon":0.0}]});
        let m = merge_docs(vec![a, b]);
        assert_eq!(m["osm3s"]["timestamp_osm_base"], "2026-01-02T00:00:00Z");
        let els = m["elements"].as_array().unwrap();
        let ids: Vec<(String, i64)> = els.iter().map(|e| (e["type"].as_str().unwrap().to_string(), e["id"].as_i64().unwrap())).collect();
        assert_eq!(ids, vec![("node".into(), 2), ("node".into(), 9), ("way".into(), 5)]);
        assert_eq!(els[2]["geometry"][0]["lat"], 1.0);
        assert_eq!(els[2]["geometry"][1]["lon"], 4.0);
    }

    #[test]
    fn typed_parse_of_ways_relations_and_names() {
        let doc = OsmDoc::from_slice(
            br#"{"osm3s":{"timestamp_osm_base":"T"},"elements":[
            {"type":"relation","id":7,"tags":{"building":"yes","name":"A","operator":"X"},
             "members":[{"type":"way","ref":1,"role":"outer","geometry":[{"lat":1,"lon":2},null]}]}]}"#,
        )
        .unwrap();
        assert_eq!(doc.timestamp, "T");
        let e = &doc.elements[0];
        assert_eq!(e.members[0].role, "outer");
        assert_eq!(e.members[0].geometry.as_ref().unwrap().len(), 2);
        assert_eq!(name_of(&e.tags, &["name", "name:en"]), "A");
        assert_eq!(name_of(&e.tags, &["ref"]), "", "operator is never copied");
    }
}
