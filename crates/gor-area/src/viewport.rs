//! Map viewport data and DEM hillshade for the app's zoomable Ukraine map.
//!
//! `viewport_data` returns the real OSM vector data needed to draw a map of a lon/lat box (up to 16 km
//! wide): roads, buildings, power lines, towers, poles, substations, water and place names. Data is
//! fetched and cached in fixed 0.05 degree tiles (one Overpass request per tile), so panning reuses the
//! cache and works offline afterwards. Military-tagged features are excluded exactly as in the pack
//! builder (tags plus a 150 m buffer). Output is deterministic JSON with integer coordinates in 1e-7 degree.

use crate::area::{self, UKRAINE};
use crate::dem::{self, Dem, Tile};
use crate::error::{AreaError, Event};
use crate::geo::{self, BufferedSet, Pt, Shape};
use crate::net::{Cache, Net};
use crate::osm::{self, BBox, ClassDef, Element, OsmDoc};
use crate::proj::Frame;
use crate::world::{MILITARY_BUFFER_M, assemble_rings, is_military_tags};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Tile size in 1e-7 degree (0.05 degree).
pub const TILE_E7: i64 = 500_000;
pub const MAX_VIEWPORT_KM: f64 = 16.0;
pub const MIN_VIEWPORT_KM: f64 = 0.2;
pub const DEFAULT_MAX_BUILDINGS: usize = 5000;
/// Above this zoom width buildings are returned only as density cells.
pub const DENSITY_ONLY_KM: f64 = 8.0;
pub const DENSITY_CELL_E7: i64 = 20_000;
pub const SCHEMA_VERSION: u32 = 1;

pub const VIEWPORT_CLASS: ClassDef = ClassDef {
    name: "viewport",
    body: concat!(
        r#"(way["highway"~"^(motorway|trunk|primary|secondary|tertiary|unclassified|residential|living_street|service|track)$"];"#,
        r#"way["building"];rel["building"]["type"="multipolygon"];"#,
        r#"way["power"~"^(line|minor_line)$"];node["power"~"^(tower|pole)$"];nwr["power"="substation"];"#,
        r#"way["natural"="water"];rel["natural"="water"]["type"="multipolygon"];way["waterway"~"^(river|stream|canal)$"];"#,
        r#"node["place"~"^(city|town|village|hamlet|suburb)$"];"#,
        r#"nwr["military"];nwr["landuse"="military"];nwr["building"~"^(bunker|military|barracks)$"];);out geom tags center;"#
    ),
    heavy: true,
};

#[derive(Clone, Debug)]
pub struct ViewportRequest {
    /// West, south, east, north in degrees.
    pub bbox: (f64, f64, f64, f64),
    /// Width of the map view in km (sets simplification and the building cap).
    pub zoom_km: f64,
    pub max_buildings: usize,
}

/// Tile indices covering a box (plus the 150 m military buffer).
pub fn tiles_for(bbox: (f64, f64, f64, f64)) -> Vec<(i64, i64)> {
    let m = 0.002;
    let e7 = |v: f64| (v * 1e7).round() as i64;
    let (x0, x1) = (e7(bbox.0 - m).div_euclid(TILE_E7), (e7(bbox.2 + m) - 1).div_euclid(TILE_E7));
    let (y0, y1) = (e7(bbox.1 - m).div_euclid(TILE_E7), (e7(bbox.3 + m) - 1).div_euclid(TILE_E7));
    let mut v = Vec::new();
    for iy in y0..=y1 {
        for ix in x0..=x1 {
            v.push((ix, iy));
        }
    }
    v
}

pub fn tile_bbox(ix: i64, iy: i64) -> BBox {
    let d = |v: i64| v as f64 / 1e7;
    BBox { south: d(iy * TILE_E7), west: d(ix * TILE_E7), north: d((iy + 1) * TILE_E7), east: d((ix + 1) * TILE_E7) }
}

pub fn check_viewport(r: &ViewportRequest) -> Result<(), AreaError> {
    let (w, s, e, n) = r.bbox;
    let (uw, us, ue, un) = UKRAINE;
    if ![w, s, e, n].iter().all(|v| v.is_finite()) || !(w < e && s < n) {
        return Err(AreaError::usage("the viewport needs W < E and S < N in decimal degrees", "use --bbox W,S,E,N"));
    }
    if w < uw || e > ue || s < us || n > un {
        return Err(AreaError::usage(
            format!("the viewport is not inside Ukraine's bounding box ({uw}-{ue} E, {us}-{un} N)"),
            "pan inside Ukraine",
        ));
    }
    let (wk, hk) = area::size_km(w, s, e, n);
    if wk > MAX_VIEWPORT_KM + 0.001 || hk > MAX_VIEWPORT_KM + 0.001 {
        return Err(AreaError::usage(
            format!("the viewport is {wk:.1} x {hk:.1} km; the limit is {MAX_VIEWPORT_KM} km per side"),
            "zoom in",
        ));
    }
    if wk < MIN_VIEWPORT_KM - 0.001 || hk < MIN_VIEWPORT_KM - 0.001 {
        return Err(AreaError::usage(
            format!("the viewport is {wk:.2} x {hk:.2} km; the minimum is {MIN_VIEWPORT_KM} km per side"),
            "zoom out",
        ));
    }
    if !r.zoom_km.is_finite() || r.zoom_km <= 0.0 {
        return Err(AreaError::usage("--zoom-km must be a positive number", "pass the width of the map view in km"));
    }
    Ok(())
}

fn e7(v: f64) -> i64 {
    (v * 1e7).round_ties_even() as i64
}

type Ll = (f64, f64);

fn geom_ll(g: &Option<Vec<Option<osm::LatLon>>>) -> Option<Vec<Ll>> {
    let g = g.as_ref()?;
    if g.iter().any(Option::is_none) || g.is_empty() {
        return None;
    }
    Some(g.iter().flatten().map(|p| (p.lon, p.lat)).collect())
}

fn mean(pts: &[Ll]) -> Ll {
    let n = pts.len().max(1) as f64;
    (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n)
}

fn bounds_overlap(pts: &[Ll], b: (f64, f64, f64, f64)) -> bool {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in pts {
        x0 = x0.min(p.0);
        x1 = x1.max(p.0);
        y0 = y0.min(p.1);
        y1 = y1.max(p.1);
    }
    x0 <= b.2 && x1 >= b.0 && y0 <= b.3 && y1 >= b.1
}

fn road_rank(class: &str) -> u8 {
    match class {
        "motorway" | "trunk" | "primary" => 0,
        "secondary" | "tertiary" => 1,
        "unclassified" | "residential" => 2,
        _ => 3,
    }
}

/// Simplify a lon/lat polyline at `tol_m` metres; returns integer 1e-7 degree pairs.
fn simplified(frame: &Frame, pts: &[Ll], tol_m: f64, min_pts: usize) -> Vec<[i64; 2]> {
    let local: Vec<Pt> = pts.iter().map(|p| frame.to_local(p.0, p.1)).collect();
    let mut keep = geo::simplify_keep(&local, tol_m);
    if keep.iter().filter(|k| **k).count() < min_pts {
        keep = vec![true; pts.len()];
    }
    let mut out: Vec<[i64; 2]> = Vec::new();
    for (p, k) in pts.iter().zip(&keep) {
        if *k {
            let q = [e7(p.0), e7(p.1)];
            if out.last() != Some(&q) {
                out.push(q);
            }
        }
    }
    out
}

/// Build the viewport JSON from the documents of the tiles (pure; no network).
pub fn build_viewport_json(docs: Vec<Value>, req: &ViewportRequest, tiles: &[(i64, i64, bool)]) -> Result<Value, AreaError> {
    let merged = osm::merge_docs(docs);
    let doc = OsmDoc::from_value(&merged).map_err(|e| AreaError::new("viewport", format!("bad cached tile: {e}"), "delete the viewport cache folder"))?;
    let (w, s, e, n) = req.bbox;
    let vb = (w, s, e, n);
    let centre_ll = ((w + e) / 2.0, (s + n) / 2.0);
    let frame = Frame::new(e7(centre_ll.0), e7(centre_ll.1));
    let tol = (req.zoom_km * 0.5).max(0.3);

    // Military shapes (any element with a military tag), then the exclusion.
    let mut mil = BufferedSet::new(MILITARY_BUFFER_M);
    let mut mil_features = 0usize;
    let loc = |p: &Ll| frame.to_local(p.0, p.1);
    for el in doc.elements.iter().filter(|el| is_military_tags(&el.tags)) {
        mil_features += 1;
        let mut push_geom = |g: Vec<Ll>, area_ok: bool| {
            let pts: Vec<Pt> = g.iter().map(loc).collect();
            if area_ok && pts.len() >= 4 && pts.first() == pts.last() {
                mil.push(Shape::Area(pts));
            } else if pts.len() >= 2 {
                mil.push(Shape::Line(pts));
            } else if let Some(p) = pts.first() {
                mil.push(Shape::Point(*p));
            }
        };
        if let Some(g) = geom_ll(&el.geometry) {
            push_geom(g, true);
        } else if el.kind == "relation" {
            for m in &el.members {
                if let Some(g) = geom_ll(&m.geometry) {
                    push_geom(g, true);
                }
            }
        } else if let Some(p) = el.position() {
            push_geom(vec![(p.lon, p.lat)], false);
        }
    }
    let mut excluded: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut ban = |class: &'static str, tags_mil: bool, pts: &[Ll]| -> bool {
        let bad = tags_mil || pts.iter().any(|p| mil.contains(loc(p)));
        if bad {
            *excluded.entry(class).or_default() += 1;
        }
        bad
    };

    let mut roads: Vec<Value> = Vec::new();
    let mut lines: Vec<Value> = Vec::new();
    let mut towers: Vec<Value> = Vec::new();
    let mut poles: Vec<Value> = Vec::new();
    let mut subs: Vec<Value> = Vec::new();
    let mut water: Vec<Value> = Vec::new();
    let mut places: Vec<Value> = Vec::new();
    let mut b_all: Vec<(f64, String, &'static str, Vec<Ll>)> = Vec::new();
    let min_rank_off = if req.zoom_km > 8.0 { 2 } else if req.zoom_km > 4.0 { 3 } else { 4 };

    let ring_of = |el: &Element| -> Vec<Vec<Ll>> {
        if el.kind == "way" {
            return geom_ll(&el.geometry).filter(|g| g.len() >= 4 && g.first() == g.last()).into_iter().collect();
        }
        let parts: Vec<Vec<Pt>> = el
            .members
            .iter()
            .filter(|m| m.kind == "way" && (m.role == "outer" || m.role.is_empty()))
            .filter_map(|m| geom_ll(&m.geometry))
            .map(|g| g.iter().map(|p| (p.0, p.1)).collect())
            .collect();
        assemble_rings(parts).0
    };

    for el in &doc.elements {
        if is_military_tags(&el.tags) {
            // Counted above; the feature itself is never drawn.
            ban(if el.tags.contains_key("building") { "buildings" } else { "military" }, true, &[]);
            continue;
        }
        let tag = |k: &str| el.tag(k);
        let name = osm::name_of(&el.tags, &["name:en", "name"]);
        match el.kind.as_str() {
            "node" => {
                let Some(p) = el.position() else { continue };
                let ll = (p.lon, p.lat);
                if !(w..=e).contains(&ll.0) || !(s..=n).contains(&ll.1) {
                    continue;
                }
                match (tag("power"), tag("place")) {
                    (Some("tower"), _) => {
                        if !ban("towers", false, &[ll]) {
                            towers.push(json!([e7(ll.0), e7(ll.1), el.id]));
                        }
                    }
                    (Some("pole"), _) => {
                        if !ban("poles", false, &[ll]) {
                            poles.push(json!([e7(ll.0), e7(ll.1), el.id]));
                        }
                    }
                    (Some("substation"), _) => {
                        if !ban("substations", false, &[ll]) {
                            subs.push(json!({"id": el.id, "kind": "node", "pos": [e7(ll.0), e7(ll.1)], "name": name}));
                        }
                    }
                    (_, Some(kind)) if !name.is_empty() => {
                        places.push(json!({"id": el.id, "kind": kind, "name": name, "pos": [e7(ll.0), e7(ll.1)]}));
                    }
                    _ => {}
                }
            }
            "way" | "relation" => {
                if tag("power") == Some("substation") {
                    if let Some(p) = el.position() {
                        let ll = (p.lon, p.lat);
                        if (w..=e).contains(&ll.0) && (s..=n).contains(&ll.1) && !ban("substations", false, &[ll]) {
                            subs.push(json!({"id": el.id, "kind": el.kind, "pos": [e7(ll.0), e7(ll.1)], "name": name}));
                        }
                    }
                    continue;
                }
                if let Some(hw) = tag("highway") {
                    let Some(g) = geom_ll(&el.geometry) else { continue };
                    if road_rank(hw) >= min_rank_off || !bounds_overlap(&g, vb) || ban("roads", false, &g) {
                        continue;
                    }
                    roads.push(json!({"id": el.id, "class": hw, "name": name, "line": simplified(&frame, &g, tol, 2)}));
                } else if let Some(pw) = tag("power").filter(|p| *p == "line" || *p == "minor_line") {
                    let Some(g) = geom_ll(&el.geometry) else { continue };
                    if !bounds_overlap(&g, vb) || ban("power_lines", false, &g) {
                        continue;
                    }
                    lines.push(json!({"id": el.id, "kind": pw, "line": simplified(&frame, &g, tol, 2)}));
                } else if tag("building").is_some() {
                    for (k, ring) in ring_of(el).into_iter().enumerate() {
                        if !bounds_overlap(&ring, vb) || ban("buildings", false, &ring) {
                            continue;
                        }
                        let local: Vec<Pt> = ring.iter().map(loc).collect();
                        let area = geo::ring_area(&local[..local.len() - 1]);
                        if !(4.0..=50_000.0).contains(&area) {
                            continue;
                        }
                        let c = mean(&ring[..ring.len() - 1]);
                        let d = geo::dist(loc(&c), loc(&centre_ll));
                        let id = if el.kind == "relation" { format!("r{}-{k}", el.id) } else { el.id.to_string() };
                        let kind = if matches!(tag("building"), Some("industrial" | "warehouse" | "service")) { "depot" } else { "building" };
                        b_all.push((d, id, kind, ring));
                    }
                } else if tag("natural") == Some("water") {
                    for (k, ring) in ring_of(el).into_iter().enumerate() {
                        if bounds_overlap(&ring, vb) && !ban("water", false, &ring) {
                            let id = if el.kind == "relation" { format!("r{}-{k}", el.id) } else { el.id.to_string() };
                            water.push(json!({"id": id, "kind": "lake", "name": name, "ring": simplified(&frame, &ring, tol, 4)}));
                        }
                    }
                } else if let Some(ww) = tag("waterway") {
                    let Some(g) = geom_ll(&el.geometry) else { continue };
                    if bounds_overlap(&g, vb) && !ban("water", false, &g) {
                        water.push(json!({"id": el.id.to_string(), "kind": ww, "name": name, "line": simplified(&frame, &g, tol, 2)}));
                    }
                }
            }
            _ => {}
        }
    }

    // Buildings: nearest the view centre as polygons up to the cap; the rest (or all, when zoomed far out) as density.
    b_all.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let cap = if req.zoom_km > DENSITY_ONLY_KM { 0 } else { req.max_buildings };
    let total_b = b_all.len();
    let mut buildings: Vec<Value> = Vec::new();
    let mut density: BTreeMap<(i64, i64), u32> = BTreeMap::new();
    for (k, (_, id, kind, ring)) in b_all.into_iter().enumerate() {
        if k < cap {
            buildings.push(json!({"id": id, "kind": kind, "ring": simplified(&frame, &ring, tol, 4)}));
        } else {
            let c = mean(&ring[..ring.len() - 1]);
            *density.entry((e7(c.0).div_euclid(DENSITY_CELL_E7), e7(c.1).div_euclid(DENSITY_CELL_E7))).or_default() += 1;
        }
    }
    let sort_by_id = |v: &mut Vec<Value>| {
        v.sort_by(|a, b| {
            let key = |x: &Value| match &x["id"] {
                Value::Number(n) => (n.as_i64().unwrap_or(0), String::new()),
                Value::String(s) => (s.trim_start_matches('r').split('-').next().and_then(|t| t.parse().ok()).unwrap_or(0), s.clone()),
                _ => (0, String::new()),
            };
            key(a).cmp(&key(b))
        });
    };
    for v in [&mut roads, &mut lines, &mut subs, &mut water, &mut places, &mut buildings] {
        sort_by_id(v);
    }
    let by_id = |v: &mut Vec<Value>| v.sort_by_key(|x| (x[2].as_i64().unwrap_or(0), x[0].as_i64().unwrap_or(0), x[1].as_i64().unwrap_or(0)));
    by_id(&mut towers);
    by_id(&mut poles);
    towers.dedup();
    poles.dedup();

    let counts = json!({
        "roads": roads.len(), "buildings": buildings.len(), "buildings_total": total_b,
        "power_lines": lines.len(), "towers": towers.len(), "poles": poles.len(),
        "substations": subs.len(), "water": water.len(), "places": places.len(),
    });
    let tile_list: Vec<Value> = tiles
        .iter()
        .map(|(ix, iy, cached)| {
            json!({"ix": ix, "iy": iy, "cached": cached,
                   "bbox_e7": [ix * TILE_E7, iy * TILE_E7, (ix + 1) * TILE_E7, (iy + 1) * TILE_E7]})
        })
        .collect();
    let _ = BTreeSet::<i64>::new();
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "bbox_e7": [e7(w), e7(s), e7(e), e7(n)],
        "zoom_km": req.zoom_km,
        "tolerance_m": tol,
        "osm_timestamp": doc.timestamp,
        "tiles": tile_list,
        "roads": roads, "buildings": buildings,
        "building_density": {
            "cell_e7": DENSITY_CELL_E7,
            "cells": density.iter().map(|((x, y), c)| json!([x * DENSITY_CELL_E7 + DENSITY_CELL_E7 / 2, y * DENSITY_CELL_E7 + DENSITY_CELL_E7 / 2, c])).collect::<Vec<_>>(),
            "note": "buildings not drawn as polygons (over the cap, or the view is wider than 8 km): count per cell, [lon_e7, lat_e7, count] at the cell centre",
        },
        "power_lines": lines, "towers": towers, "poles": poles, "substations": subs,
        "water": water, "places": places,
        "excluded": {
            "rule": "military=*, landuse=military, building=bunker|military|barracks and a 150 m buffer round those features",
            "military_features": mil_features,
            "counts_by_class": excluded,
        },
        "counts": counts,
    }))
}

/// Fetch (or read from the cache) the tiles covering the viewport and build the JSON.
pub fn viewport_data(net: &Net, cache: &Cache, req: &ViewportRequest) -> Result<Value, AreaError> {
    check_viewport(req)?;
    let tiles = tiles_for(req.bbox);
    let mut docs = Vec::new();
    let mut flags = Vec::new();
    net.reporter.event(&Event { step: "viewport", detail: format!("{} tile(s)", tiles.len()), done: 0, total: tiles.len() as u64 });
    let before = net.stats();
    for (k, (ix, iy)) in tiles.iter().enumerate() {
        net.cancel.check("viewport")?;
        let path = cache.viewport_path(*ix, *iy);
        let mut sub = |d: &str| net.reporter.event(&Event { step: "viewport", detail: d.to_string(), done: k as u64, total: tiles.len() as u64 });
        let served_before = net.stats().extract_served;
        let (doc, cached) = net.osm_single(cache, &path, &VIEWPORT_CLASS, tile_bbox(*ix, *iy), &mut sub)?;
        let from_extract = net.stats().extract_served > served_before;
        net.reporter.event(&Event {
            step: "viewport",
            detail: format!("tile {ix}_{iy} ({})", if from_extract { "extract" } else if cached { "cache" } else { "downloaded" }),
            done: k as u64 + 1,
            total: tiles.len() as u64,
        });
        docs.push(doc);
        flags.push((*ix, *iy, cached));
    }
    net.finish_cache(cache);
    let after = net.stats();
    let from_ex = after.extract_served - before.extract_served;
    let mut v = build_viewport_json(docs, req, &flags)?;
    let kind = if from_ex == 0 { "overpass" } else if from_ex as usize == tiles.len() { "extract" } else { "mixed" };
    let mut source = json!({"kind": kind});
    if from_ex > 0
        && let Some(ex) = net.extract
    {
        source["extract_timestamp"] = json!(ex.timestamp());
        source["attribution"] = json!(format!("(c) OpenStreetMap contributors, ODbL 1.0. {}", ex.source_note()));
    }
    if let Some(o) = v.as_object_mut() {
        o.insert("source".into(), source);
    }
    Ok(v)
}

/// Hillshade of a box as an 8-bit grayscale PNG (sun from the north-west, 45 degrees, no exaggeration).
/// Pixels are linear in lon/lat, north up; the longer side has `size_px` pixels.
pub fn hillshade_png(net: &Net, cache: &Cache, bbox: (f64, f64, f64, f64), size_px: u32) -> Result<(Vec<u8>, (u32, u32)), AreaError> {
    let (w, s, e, n) = bbox;
    let (uw, us, ue, un) = UKRAINE;
    if !(w < e && s < n) || w < uw || e > ue || s < us || n > un {
        return Err(AreaError::usage("the hillshade box must be inside Ukraine with W < E and S < N", "use --bbox W,S,E,N inside 22.0-40.5 E, 44.0-52.6 N"));
    }
    let (wk, hk) = area::size_km(w, s, e, n);
    if wk > 60.0 || hk > 60.0 {
        return Err(AreaError::usage(format!("the hillshade box is {wk:.0} x {hk:.0} km; the limit is 60 km per side"), "zoom in"));
    }
    if !(64..=4096).contains(&size_px) {
        return Err(AreaError::usage("--size-px must be between 64 and 4096", "pass --size-px 1024"));
    }
    let (pw, ph) = if wk >= hk {
        (size_px, ((f64::from(size_px) * hk / wk).round() as u32).max(2))
    } else {
        (((f64::from(size_px) * wk / hk).round() as u32).max(2), size_px)
    };
    let names = dem::tiles_for_extent(w, e, s, n);
    let ext = dem::Extent { lon_min: w, lon_max: e, lat_min: s, lat_max: n };
    let mut tiles = Vec::new();
    for (k, name) in names.iter().enumerate() {
        net.cancel.check("hillshade")?;
        let path = net.dem_tile(cache, name)?;
        net.reporter.event(&Event { step: "hillshade", detail: format!("tile {}", dem::short_name(name)), done: k as u64 + 1, total: names.len() as u64 });
        tiles.push(Tile::from_file(name, &path, Some(ext))?);
    }
    let dem = Dem::new(tiles);
    // Heights on a (pw + 2) x (ph + 2) grid so every pixel has its 8 neighbours.
    let (gw, gh) = (pw as usize + 2, ph as usize + 2);
    let mut z = vec![0.0f64; gw * gh];
    let (dlon, dlat) = ((e - w) / f64::from(pw), (n - s) / f64::from(ph));
    for j in 0..gh {
        net.cancel.check("hillshade")?;
        for i in 0..gw {
            let lon = w + (i as f64 - 0.5) * dlon;
            let lat = n - (j as f64 - 0.5) * dlat;
            z[j * gw + i] = dem.sample(lon.clamp(w - dlon, e + dlon), lat.clamp(s - dlat, n + dlat))?;
        }
    }
    let mid_lat = ((s + n) / 2.0).to_radians();
    let (cx, cy) = (dlon * 111_320.0 * mid_lat.cos(), dlat * 111_320.0);
    let (az, alt) = (315.0f64.to_radians(), 45.0f64.to_radians());
    let mut img = Vec::with_capacity((pw * ph) as usize);
    for j in 1..=ph as usize {
        for i in 1..=pw as usize {
            let g = |di: isize, dj: isize| z[(j as isize + dj) as usize * gw + (i as isize + di) as usize];
            let dzdx = ((g(1, -1) + 2.0 * g(1, 0) + g(1, 1)) - (g(-1, -1) + 2.0 * g(-1, 0) + g(-1, 1))) / (8.0 * cx);
            // Rows run north to south, so row j - 1 is the north neighbour; dzdy is positive when the ground rises northward.
            let dzdy = ((g(-1, -1) + 2.0 * g(0, -1) + g(1, -1)) - (g(-1, 1) + 2.0 * g(0, 1) + g(1, 1))) / (8.0 * cy);
            // Surface normal (-dz/dx, -dz/dy, 1) against the unit vector to the sun (north-west, 45 degrees up).
            let (lx, ly, lz) = (alt.cos() * az.sin(), alt.cos() * az.cos(), alt.sin());
            let shade = (-dzdx * lx - dzdy * ly + lz) / (1.0 + dzdx * dzdx + dzdy * dzdy).sqrt();
            img.push((shade.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, pw, ph);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().map_err(|e| AreaError::new("hillshade", e.to_string(), "report this bug"))?;
        wr.write_image_data(&img).map_err(|e| AreaError::new("hillshade", e.to_string(), "report this bug"))?;
    }
    Ok((out, (pw, ph)))
}
