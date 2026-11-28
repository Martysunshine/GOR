//! Vector layers: parsing, validation, projection, triangulation, hit tests.

use crate::manifest::Geometry;
use crate::projection::{LonLat, Projection};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Vector layer file schema versions this build reads.
pub const LAYER_SCHEMA_VERSION: u32 = 1;

/// A triangle mesh in projected kilometres (see [`Projection`]). Every three
/// `indices` are one triangle; holes are left open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mesh2 {
    pub vertices_km: Vec<[f64; 2]>,
    pub indices: Vec<u32>,
}

impl Mesh2 {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Total triangle area, km².
    pub fn area_km2(&self) -> f64 {
        self.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.vertices_km[i as usize]);
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum()
    }
}

/// An area feature (country, lake).
#[derive(Clone, Debug, PartialEq)]
pub struct PolygonFeature {
    pub id: String,
    pub name: String,
    pub props: BTreeMap<String, String>,
    /// Polygons; each is `[outer ring, hole, ...]`; rings are closed (first
    /// point == last), as stored in the pack.
    pub polygons: Vec<Vec<Vec<LonLat>>>,
    /// All polygons triangulated in projected km, holes respected.
    pub mesh: Mesh2,
    /// Every ring (outer and holes, all polygons) in projected km, closed.
    pub outline_km: Vec<Vec<[f64; 2]>>,
    /// (south-west, north-east) corners.
    pub bbox: (LonLat, LonLat),
    /// A point inside the largest polygon (by area), for the label.
    pub label_anchor: LonLat,
}

impl PolygonFeature {
    /// Whether `p` is inside any polygon and outside its holes (even-odd).
    pub fn contains(&self, p: LonLat) -> bool {
        let (lo, hi) = self.bbox;
        if p.lon < lo.lon || p.lon > hi.lon || p.lat < lo.lat || p.lat > hi.lat {
            return false;
        }
        self.polygons.iter().any(|poly| polygon_contains(poly, p))
    }
}

/// A polygon layer (countries of one boundary variant, lakes).
#[derive(Clone, Debug, PartialEq)]
pub struct PolygonLayer {
    pub id: String,
    pub features: Vec<PolygonFeature>,
}

impl PolygonLayer {
    /// The first feature (in file order) containing `p`.
    pub fn feature_at(&self, p: LonLat) -> Option<&PolygonFeature> {
        self.features.iter().find(|f| f.contains(p))
    }

    pub fn feature(&self, id: &str) -> Option<&PolygonFeature> {
        self.features.iter().find(|f| f.id == id)
    }
}

/// A line feature (river).
#[derive(Clone, Debug, PartialEq)]
pub struct LineFeature {
    pub id: String,
    pub name: String,
    pub props: BTreeMap<String, String>,
    pub lines: Vec<Vec<LonLat>>,
    /// `lines` in projected km.
    pub lines_km: Vec<Vec<[f64; 2]>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineLayer {
    pub id: String,
    pub features: Vec<LineFeature>,
}

impl LineLayer {
    pub fn feature(&self, id: &str) -> Option<&LineFeature> {
        self.features.iter().find(|f| f.id == id)
    }
}

/// A point feature (populated place).
///
/// Do not show `props["adm0name"]` as the place's country: Natural Earth
/// fills it from its de facto layer whatever boundary convention is active
/// (e.g. Simferopol says "Russia"). Use [`crate::AtlasPack::place_country`].
#[derive(Clone, Debug, PartialEq)]
pub struct PointFeature {
    pub id: String,
    pub name: String,
    pub props: BTreeMap<String, String>,
    pub at: LonLat,
    pub at_km: [f64; 2],
    /// `props["scalerank"]`: smaller is more prominent; [`DEFAULT_RANK`] if absent.
    pub rank: i32,
    /// National capital: `props["featurecla"] == "Admin-0 capital"`. (The
    /// source's own `capital` flag is also "1" for regional capitals.)
    pub capital: bool,
    /// Capital of a sub-national region: `featurecla` is `"Admin-1 capital"`,
    /// `"Admin-1 region capital"` or `"Admin-0 region capital"`.
    pub regional_capital: bool,
    /// `props["pop_max"]`; 0 if absent.
    pub pop_max: i64,
}

/// `featurecla` of a national capital.
pub const FEATURECLA_NATIONAL_CAPITAL: &str = "Admin-0 capital";
/// `featurecla` values of regional capitals.
pub const FEATURECLA_REGIONAL_CAPITALS: [&str; 3] =
    ["Admin-1 capital", "Admin-1 region capital", "Admin-0 region capital"];

/// Rank of a place whose `scalerank` is absent or unreadable.
pub const DEFAULT_RANK: i32 = 99;

#[derive(Clone, Debug, PartialEq)]
pub struct PointLayer {
    pub id: String,
    pub features: Vec<PointFeature>,
}

impl PointLayer {
    pub fn feature(&self, id: &str) -> Option<&PointFeature> {
        self.features.iter().find(|f| f.id == id)
    }

    /// The nearest place within `max_km` (great-circle); ties go to file order.
    pub fn nearest(&self, p: LonLat, max_km: f64) -> Option<&PointFeature> {
        let mut best: Option<(f64, &PointFeature)> = None;
        for f in &self.features {
            let d = p.distance_km(f.at);
            if d <= max_km && best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, f));
            }
        }
        best.map(|(_, f)| f)
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Header of every layer file.
pub(crate) struct LayerHeader {
    pub layer_id: String,
    pub geometry: Geometry,
}

#[derive(Deserialize)]
struct RawLayer {
    schema_version: u32,
    layer_id: String,
    geometry: Geometry,
    coord_scale: f64,
    features: Vec<RawFeature>,
}

#[derive(Deserialize)]
struct RawFeature {
    #[serde(deserialize_with = "text")]
    id: String,
    #[serde(default, deserialize_with = "text")]
    name: String,
    #[serde(default, deserialize_with = "text_map")]
    props: BTreeMap<String, String>,
    #[serde(default)]
    polygons: Option<Vec<Vec<Vec<[f64; 2]>>>>,
    #[serde(default)]
    lines: Option<Vec<Vec<[f64; 2]>>>,
    #[serde(default)]
    point: Option<[f64; 2]>,
}

/// A JSON scalar as text: strings verbatim, numbers and booleans in JSON
/// form, null as empty.
fn value_text(v: serde_json::Value) -> Result<String, String> {
    match v {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Null => Ok(String::new()),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        serde_json::Value::Bool(b) => Ok(b.to_string()),
        other => Err(format!("expected a string, found {other}")),
    }
}

fn text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    value_text(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

fn text_map<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let raw = Option::<BTreeMap<String, serde_json::Value>>::deserialize(d)?.unwrap_or_default();
    raw.into_iter().map(|(k, v)| Ok((k, value_text(v).map_err(serde::de::Error::custom)?))).collect()
}

/// A parsed layer of any geometry.
pub(crate) enum AnyLayer {
    Polygon(PolygonLayer),
    Line(LineLayer),
    Point(PointLayer),
}

/// Parse and validate one layer file. Errors are the detail text for a
/// `CorruptAsset` naming the file.
pub(crate) fn parse_layer(bytes: &[u8], proj: &Projection) -> Result<(LayerHeader, AnyLayer), String> {
    let raw: RawLayer = serde_json::from_slice(bytes).map_err(|e| format!("not a valid layer file: {e}"))?;
    if raw.schema_version != LAYER_SCHEMA_VERSION {
        return Err(format!(
            "layer schema version {} is not supported (this build reads {LAYER_SCHEMA_VERSION})",
            raw.schema_version
        ));
    }
    if !(raw.coord_scale.is_finite() && raw.coord_scale > 0.0) {
        return Err(format!("coord_scale {} is not a positive number", raw.coord_scale));
    }
    let scale = raw.coord_scale;
    let header = LayerHeader { layer_id: raw.layer_id.clone(), geometry: raw.geometry };
    let layer = match raw.geometry {
        Geometry::Polygon => AnyLayer::Polygon(PolygonLayer {
            id: raw.layer_id,
            features: raw.features.into_iter().map(|f| polygon_feature(f, scale, proj)).collect::<Result<_, _>>()?,
        }),
        Geometry::Line => AnyLayer::Line(LineLayer {
            id: raw.layer_id,
            features: raw.features.into_iter().map(|f| line_feature(f, scale, proj)).collect::<Result<_, _>>()?,
        }),
        Geometry::Point => AnyLayer::Point(PointLayer {
            id: raw.layer_id,
            features: raw.features.into_iter().map(|f| point_feature(f, scale, proj)).collect::<Result<_, _>>()?,
        }),
    };
    Ok((header, layer))
}

impl AnyLayer {
    pub(crate) fn feature_count(&self) -> usize {
        match self {
            AnyLayer::Polygon(l) => l.features.len(),
            AnyLayer::Line(l) => l.features.len(),
            AnyLayer::Point(l) => l.features.len(),
        }
    }
}

fn lonlat(raw: [f64; 2], scale: f64, id: &str) -> Result<LonLat, String> {
    let p = LonLat::new(raw[0] / scale, raw[1] / scale);
    if !(p.lon.is_finite() && p.lat.is_finite() && p.lon.abs() <= 180.0 && p.lat.abs() <= 90.0) {
        return Err(format!("feature '{id}' has a coordinate out of range: [{}, {}]", raw[0], raw[1]));
    }
    Ok(p)
}

fn polygon_feature(f: RawFeature, scale: f64, proj: &Projection) -> Result<PolygonFeature, String> {
    let id = f.id;
    let raw_polys = f.polygons.ok_or_else(|| format!("feature '{id}' has no 'polygons'"))?;
    if raw_polys.is_empty() {
        return Err(format!("feature '{id}' has no polygons"));
    }
    let mut polygons = Vec::with_capacity(raw_polys.len());
    for (pi, raw_poly) in raw_polys.into_iter().enumerate() {
        if raw_poly.is_empty() {
            return Err(format!("feature '{id}' polygon {pi} has no rings"));
        }
        let mut rings = Vec::with_capacity(raw_poly.len());
        for (ri, raw_ring) in raw_poly.into_iter().enumerate() {
            let ring = raw_ring.into_iter().map(|c| lonlat(c, scale, &id)).collect::<Result<Vec<_>, _>>()?;
            if ring.len() < 4 {
                return Err(format!(
                    "feature '{id}' polygon {pi} ring {ri} has {} points; a closed ring needs at least 4",
                    ring.len()
                ));
            }
            if ring.first() != ring.last() {
                return Err(format!("feature '{id}' polygon {pi} ring {ri} is not closed (first point != last point)"));
            }
            rings.push(ring);
        }
        polygons.push(rings);
    }

    let mut lo = LonLat::new(f64::INFINITY, f64::INFINITY);
    let mut hi = LonLat::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in polygons.iter().flatten().flatten() {
        lo = LonLat::new(lo.lon.min(p.lon), lo.lat.min(p.lat));
        hi = LonLat::new(hi.lon.max(p.lon), hi.lat.max(p.lat));
    }

    let mut mesh = Mesh2::default();
    let mut outline_km = Vec::new();
    for (pi, poly) in polygons.iter().enumerate() {
        let mut flat: Vec<f64> = Vec::new();
        let mut holes: Vec<usize> = Vec::new();
        for (ri, ring) in poly.iter().enumerate() {
            let ring_km: Vec<[f64; 2]> = ring.iter().map(|p| proj.project(*p)).collect();
            if ri > 0 {
                holes.push(flat.len() / 2);
            }
            // The closing point duplicates the first; earcut wants open rings.
            for xy in &ring_km[..ring_km.len() - 1] {
                flat.extend_from_slice(xy);
            }
            outline_km.push(ring_km);
        }
        let tris = earcutr::earcut(&flat, &holes, 2)
            .map_err(|e| format!("feature '{id}' polygon {pi} cannot be triangulated: {e}"))?;
        let base = mesh.vertices_km.len();
        mesh.vertices_km.extend_from_slice(flat.as_chunks::<2>().0);
        let too_many = || format!("feature '{id}' has too many vertices for a 32-bit mesh");
        for t in tris {
            mesh.indices.push(u32::try_from(base + t).map_err(|_| too_many())?);
        }
    }

    let largest = polygons
        .iter()
        .map(|p| (polygon_area_deg2(p), p))
        .fold(None::<(f64, &Vec<Vec<LonLat>>)>, |best, (a, p)| match best {
            Some((ba, _)) if ba >= a => best,
            _ => Some((a, p)),
        })
        .map(|(_, p)| p)
        .ok_or_else(|| format!("feature '{id}' has no polygons"))?;
    let label_anchor = interior_point(largest);

    Ok(PolygonFeature { id, name: f.name, props: f.props, polygons, mesh, outline_km, bbox: (lo, hi), label_anchor })
}

fn line_feature(f: RawFeature, scale: f64, proj: &Projection) -> Result<LineFeature, String> {
    let id = f.id;
    let raw_lines = f.lines.ok_or_else(|| format!("feature '{id}' has no 'lines'"))?;
    if raw_lines.is_empty() {
        return Err(format!("feature '{id}' has no lines"));
    }
    let mut lines = Vec::with_capacity(raw_lines.len());
    for (li, raw_line) in raw_lines.into_iter().enumerate() {
        if raw_line.len() < 2 {
            return Err(format!("feature '{id}' line {li} has {} points; a line needs at least 2", raw_line.len()));
        }
        lines.push(raw_line.into_iter().map(|c| lonlat(c, scale, &id)).collect::<Result<Vec<_>, _>>()?);
    }
    let lines_km = lines.iter().map(|l| l.iter().map(|p| proj.project(*p)).collect()).collect();
    Ok(LineFeature { id, name: f.name, props: f.props, lines, lines_km })
}

fn point_feature(f: RawFeature, scale: f64, proj: &Projection) -> Result<PointFeature, String> {
    let id = f.id;
    let at = lonlat(f.point.ok_or_else(|| format!("feature '{id}' has no 'point'"))?, scale, &id)?;
    let number = |key: &str| -> Option<f64> {
        f.props.get(key).and_then(|s| s.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
    };
    let rank =
        number("scalerank").map_or(DEFAULT_RANK, |v| v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32);
    let pop_max = number("pop_max").map_or(0, |v| v.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64);
    let featurecla = f.props.get("featurecla").map_or("", |s| s.trim());
    let capital = featurecla == FEATURECLA_NATIONAL_CAPITAL;
    let regional_capital = FEATURECLA_REGIONAL_CAPITALS.contains(&featurecla);
    Ok(PointFeature {
        id,
        name: f.name,
        at_km: proj.project(at),
        props: f.props,
        at,
        rank,
        capital,
        regional_capital,
        pop_max,
    })
}

// ---------------------------------------------------------------------------
// Geometry helpers (degrees; the projection is affine per axis, so inside-ness
// and area ratios are the same in km)
// ---------------------------------------------------------------------------

/// Even-odd test against one closed ring, half-open on latitude.
fn ring_crossings(ring: &[LonLat], p: LonLat) -> bool {
    let mut inside = false;
    for w in ring.windows(2) {
        let (a, b) = (w[0], w[1]);
        if (a.lat > p.lat) != (b.lat > p.lat) {
            let x = a.lon + (p.lat - a.lat) * (b.lon - a.lon) / (b.lat - a.lat);
            if p.lon < x {
                inside = !inside;
            }
        }
    }
    inside
}

/// Inside the outer ring and outside every hole (even-odd over all rings).
fn polygon_contains(poly: &[Vec<LonLat>], p: LonLat) -> bool {
    poly.iter().fold(false, |inside, ring| inside ^ ring_crossings(ring, p))
}

fn ring_area_deg2(ring: &[LonLat]) -> f64 {
    ring.windows(2).map(|w| w[0].lon * w[1].lat - w[1].lon * w[0].lat).sum::<f64>().abs() / 2.0
}

fn polygon_area_deg2(poly: &[Vec<LonLat>]) -> f64 {
    let outer = poly.first().map_or(0.0, |r| ring_area_deg2(r));
    outer - poly.iter().skip(1).map(|r| ring_area_deg2(r)).sum::<f64>()
}

/// A point strictly inside `poly` (outer ring minus holes): the midpoint of
/// the widest interior span over a set of horizontal scan lines. Falls back
/// to the first vertex for a degenerate (zero-area) polygon.
fn interior_point(poly: &[Vec<LonLat>]) -> LonLat {
    const SCANS: usize = 31;
    let outer = &poly[0];
    let (mut south, mut north) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in outer {
        south = south.min(p.lat);
        north = north.max(p.lat);
    }
    // Scan lines through the middle first so that, among equally wide spans,
    // the most central one wins.
    let mut order: Vec<usize> = (0..SCANS).collect();
    order.sort_by_key(|&k| (2 * k).abs_diff(SCANS - 1));
    let mut best: Option<(f64, LonLat)> = None;
    let mut xs: Vec<f64> = Vec::new();
    for k in order {
        let lat = south + (north - south) * (k as f64 + 0.5) / SCANS as f64;
        xs.clear();
        for ring in poly {
            for w in ring.windows(2) {
                let (a, b) = (w[0], w[1]);
                if (a.lat > lat) != (b.lat > lat) {
                    xs.push(a.lon + (lat - a.lat) * (b.lon - a.lon) / (b.lat - a.lat));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        for &[west, east] in xs.as_chunks::<2>().0 {
            let width = east - west;
            if width > 0.0 && best.is_none_or(|(bw, _)| width > bw) {
                best = Some((width, LonLat::new((west + east) / 2.0, lat)));
            }
        }
    }
    best.map_or(outer[0], |(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(pts: &[(f64, f64)]) -> Vec<LonLat> {
        pts.iter().map(|&(x, y)| LonLat::new(x, y)).collect()
    }

    #[test]
    fn interior_point_avoids_holes_and_concavities() {
        // A "U" shape whose bbox centre is outside the polygon.
        let u = vec![ring(&[
            (0.0, 0.0),
            (3.0, 0.0),
            (3.0, 3.0),
            (2.0, 3.0),
            (2.0, 1.0),
            (1.0, 1.0),
            (1.0, 3.0),
            (0.0, 3.0),
            (0.0, 0.0),
        ])];
        let p = interior_point(&u);
        assert!(polygon_contains(&u, p), "{p:?}");
        // A square with a big central hole.
        let donut = vec![
            ring(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)]),
            ring(&[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0), (2.0, 2.0)]),
        ];
        let p = interior_point(&donut);
        assert!(polygon_contains(&donut, p), "{p:?}");
        assert!(!polygon_contains(&donut, LonLat::new(5.0, 5.0)));
    }

    #[test]
    fn polygon_area_subtracts_holes() {
        let donut = vec![
            ring(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)]),
            ring(&[(2.0, 2.0), (2.0, 8.0), (8.0, 8.0), (8.0, 2.0), (2.0, 2.0)]),
        ];
        assert_eq!(polygon_area_deg2(&donut), 64.0);
    }
}
