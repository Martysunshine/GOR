//! Static map context of a real-terrain pack: land cover, the road, rail and
//! river network, power lines and individually mapped trees.
//!
//! Display and 3D only. Layers are not editable, not simulated and not part
//! of the state hash ([`crate::world::World::state_hash`]); the pack's content
//! hash already covers the file they come from
//! ([`crate::pack::LAYERS_ASSET_PATH`]). Coordinates are integer millimetres in
//! the exercise frame, like everything else in a pack, so the file has a
//! canonical form ([`crate::canon::to_canonical_bytes`]).

use crate::geom::{PointMm, RectMm};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Most vertices (ring points, line points and trees together) a pack's
/// layers may hold. A 12 km city field stays well below it.
pub const MAX_LAYER_VERTICES: usize = 2_000_000;

/// Static map context of a real-terrain pack. Display and 3D only: not editable, not simulated,
/// not part of the state hash (the pack content hash already covers the file).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapLayers {
    #[serde(default)]
    pub areas: Vec<LayerArea>,
    #[serde(default)]
    pub lines: Vec<LayerLine>,
    /// Individually mapped trees (OSM natural=tree).
    #[serde(default)]
    pub trees: Vec<PointMm>,
}

/// A filled land-cover polygon with optional holes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerArea {
    /// OSM id with type prefix: "w123", "r456" (a relation split into several
    /// outer rings gets "r456-0", "r456-1", ...).
    pub id: String,
    pub class: AreaClass,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Closed ring, first point not repeated, at least 3 points.
    pub outer: Vec<PointMm>,
    /// Inner rings, each like `outer`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<PointMm>>,
}

/// Land-cover class of an area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AreaClass {
    Forest,
    Scrub,
    Grass,
    Park,
    Farmland,
    Orchard,
    Wetland,
    Water,
    Residential,
    Industrial,
    Commercial,
    Cemetery,
    Sand,
    /// `landuse=railway` yards.
    Railway,
}

/// A polyline drawn at a width: road, rail, waterway or power line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerLine {
    /// OSM id with type prefix ("w123"); a way cut into several pieces by the
    /// field edge gets "w123-0", "w123-1", ...
    pub id: String,
    pub class: LineClass,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// At least 2 points.
    pub points: Vec<PointMm>,
    /// Drawn width (mapped `width`/lanes, else a per-class default), > 0.
    pub width_mm: i64,
}

/// Class of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineClass {
    Motorway,
    Trunk,
    Primary,
    Secondary,
    Tertiary,
    Residential,
    Service,
    Track,
    Path,
    Railway,
    Tram,
    River,
    Stream,
    Canal,
    PowerLine,
    MinorPowerLine,
}

impl AreaClass {
    /// Every class, in declaration order.
    pub const ALL: [AreaClass; 14] = [
        AreaClass::Forest,
        AreaClass::Scrub,
        AreaClass::Grass,
        AreaClass::Park,
        AreaClass::Farmland,
        AreaClass::Orchard,
        AreaClass::Wetland,
        AreaClass::Water,
        AreaClass::Residential,
        AreaClass::Industrial,
        AreaClass::Commercial,
        AreaClass::Cemetery,
        AreaClass::Sand,
        AreaClass::Railway,
    ];

    /// The serialised (snake_case) name, e.g. `"forest"`.
    pub fn name(self) -> &'static str {
        match self {
            AreaClass::Forest => "forest",
            AreaClass::Scrub => "scrub",
            AreaClass::Grass => "grass",
            AreaClass::Park => "park",
            AreaClass::Farmland => "farmland",
            AreaClass::Orchard => "orchard",
            AreaClass::Wetland => "wetland",
            AreaClass::Water => "water",
            AreaClass::Residential => "residential",
            AreaClass::Industrial => "industrial",
            AreaClass::Commercial => "commercial",
            AreaClass::Cemetery => "cemetery",
            AreaClass::Sand => "sand",
            AreaClass::Railway => "railway",
        }
    }
}

impl LineClass {
    /// Every class, in declaration order.
    pub const ALL: [LineClass; 16] = [
        LineClass::Motorway,
        LineClass::Trunk,
        LineClass::Primary,
        LineClass::Secondary,
        LineClass::Tertiary,
        LineClass::Residential,
        LineClass::Service,
        LineClass::Track,
        LineClass::Path,
        LineClass::Railway,
        LineClass::Tram,
        LineClass::River,
        LineClass::Stream,
        LineClass::Canal,
        LineClass::PowerLine,
        LineClass::MinorPowerLine,
    ];

    /// The serialised (snake_case) name, e.g. `"power_line"`.
    pub fn name(self) -> &'static str {
        match self {
            LineClass::Motorway => "motorway",
            LineClass::Trunk => "trunk",
            LineClass::Primary => "primary",
            LineClass::Secondary => "secondary",
            LineClass::Tertiary => "tertiary",
            LineClass::Residential => "residential",
            LineClass::Service => "service",
            LineClass::Track => "track",
            LineClass::Path => "path",
            LineClass::Railway => "railway",
            LineClass::Tram => "tram",
            LineClass::River => "river",
            LineClass::Stream => "stream",
            LineClass::Canal => "canal",
            LineClass::PowerLine => "power_line",
            LineClass::MinorPowerLine => "minor_power_line",
        }
    }
}

/// What is wrong with a set of map layers. Every variant except
/// [`LayersError::TooManyVertices`] names the item (`area 'w123'`,
/// `line 'w9'`, `tree 17`).
#[derive(Debug, thiserror::Error, PartialEq, Eq, Clone)]
pub enum LayersError {
    #[error("map layers hold {total} vertices, more than the limit of {max}")]
    TooManyVertices { total: usize, max: usize },
    #[error("{item} has an empty id")]
    EmptyId { item: String },
    #[error("{item}: the id is used by more than one {list}")]
    DuplicateId { item: String, list: &'static str },
    #[error("{item}: {ring} has {points} point(s); a ring needs at least 3")]
    RingTooShort { item: String, ring: String, points: usize },
    #[error("{item}: {ring} repeats its first point at the end; rings are stored without the closing point")]
    RingNotOpen { item: String, ring: String },
    #[error("{item} has {points} point(s); a line needs at least 2")]
    LineTooShort { item: String, points: usize },
    #[error("{item}: width_mm is {width_mm}; it must be positive")]
    BadWidth { item: String, width_mm: i64 },
    #[error(
        "{item}: point {index} at ({x_mm}, {y_mm}) mm is outside the terrain ({}..{} mm east, {}..{} mm north)",
        .bounds.min.x_mm, .bounds.max.x_mm, .bounds.min.y_mm, .bounds.max.y_mm
    )]
    OutsideBounds { item: String, index: usize, x_mm: i64, y_mm: i64, bounds: RectMm },
}

impl LayersError {
    /// The item the error is about (`area 'w123'`, `line 'w9' `, `tree 17`), if it is about one.
    pub fn item(&self) -> Option<&str> {
        match self {
            LayersError::TooManyVertices { .. } => None,
            LayersError::EmptyId { item }
            | LayersError::DuplicateId { item, .. }
            | LayersError::RingTooShort { item, .. }
            | LayersError::RingNotOpen { item, .. }
            | LayersError::LineTooShort { item, .. }
            | LayersError::BadWidth { item, .. }
            | LayersError::OutsideBounds { item, .. } => Some(item),
        }
    }
}

/// Inclusive containment: a point clipped onto the field edge is inside.
fn within(bounds: &RectMm, p: PointMm) -> bool {
    p.x_mm >= bounds.min.x_mm && p.x_mm <= bounds.max.x_mm && p.y_mm >= bounds.min.y_mm && p.y_mm <= bounds.max.y_mm
}

fn check_points(item: impl Fn() -> String, points: &[PointMm], bounds: &RectMm) -> Result<(), LayersError> {
    match points.iter().position(|p| !within(bounds, *p)) {
        None => Ok(()),
        Some(index) => {
            let p = points[index];
            Err(LayersError::OutsideBounds { item: item(), index, x_mm: p.x_mm, y_mm: p.y_mm, bounds: *bounds })
        }
    }
}

fn check_ring(item: &str, ring_name: &str, ring: &[PointMm], bounds: &RectMm) -> Result<(), LayersError> {
    if ring.len() < 3 {
        return Err(LayersError::RingTooShort { item: item.to_string(), ring: ring_name.to_string(), points: ring.len() });
    }
    if ring.first() == ring.last() {
        return Err(LayersError::RingNotOpen { item: item.to_string(), ring: ring_name.to_string() });
    }
    check_points(|| format!("{item} {ring_name}"), ring, bounds)
}

impl MapLayers {
    /// No areas, lines or trees.
    pub fn is_empty(&self) -> bool {
        self.areas.is_empty() && self.lines.is_empty() && self.trees.is_empty()
    }

    /// Ring points, line points and trees together (saturating).
    pub fn vertex_count(&self) -> usize {
        let areas = self
            .areas
            .iter()
            .map(|a| a.holes.iter().fold(a.outer.len(), |n, h| n.saturating_add(h.len())))
            .fold(0usize, usize::saturating_add);
        let lines = self.lines.iter().map(|l| l.points.len()).fold(0usize, usize::saturating_add);
        areas.saturating_add(lines).saturating_add(self.trees.len())
    }

    /// Check point counts, widths, ids (non-empty and unique per list), the
    /// total vertex cap ([`MAX_LAYER_VERTICES`]) and that every point lies in
    /// `bounds` (the terrain rectangle; **inclusive** of its far edges, since
    /// features are clipped onto the field edge). The first problem found is
    /// returned, in list order: areas, lines, trees.
    pub fn validate(&self, bounds: RectMm) -> Result<(), LayersError> {
        let total = self.vertex_count();
        if total > MAX_LAYER_VERTICES {
            return Err(LayersError::TooManyVertices { total, max: MAX_LAYER_VERTICES });
        }
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        for (k, a) in self.areas.iter().enumerate() {
            if a.id.is_empty() {
                return Err(LayersError::EmptyId { item: format!("area {k}") });
            }
            let item = format!("area '{}'", a.id);
            if !ids.insert(a.id.as_str()) {
                return Err(LayersError::DuplicateId { item, list: "area" });
            }
            check_ring(&item, "outer ring", &a.outer, &bounds)?;
            for (h, hole) in a.holes.iter().enumerate() {
                check_ring(&item, &format!("hole {h}"), hole, &bounds)?;
            }
        }
        ids.clear();
        for (k, l) in self.lines.iter().enumerate() {
            if l.id.is_empty() {
                return Err(LayersError::EmptyId { item: format!("line {k}") });
            }
            let item = format!("line '{}'", l.id);
            if !ids.insert(l.id.as_str()) {
                return Err(LayersError::DuplicateId { item, list: "line" });
            }
            if l.points.len() < 2 {
                return Err(LayersError::LineTooShort { item, points: l.points.len() });
            }
            if l.width_mm <= 0 {
                return Err(LayersError::BadWidth { item, width_mm: l.width_mm });
            }
            check_points(|| item.clone(), &l.points, &bounds)?;
        }
        for (k, t) in self.trees.iter().enumerate() {
            check_points(|| format!("tree {k}"), std::slice::from_ref(t), &bounds)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canon::to_canonical_bytes;

    fn bounds() -> RectMm {
        RectMm { min: PointMm::new(0, 0), max: PointMm::from_m(1920, 1920) }
    }

    fn square(x0: i64, y0: i64, side: i64) -> Vec<PointMm> {
        vec![PointMm::from_m(x0, y0), PointMm::from_m(x0 + side, y0), PointMm::from_m(x0 + side, y0 + side), PointMm::from_m(x0, y0 + side)]
    }

    fn sample() -> MapLayers {
        MapLayers {
            areas: vec![
                LayerArea {
                    id: "r456".into(),
                    class: AreaClass::Forest,
                    name: "Sokolnyky woods".into(),
                    outer: square(100, 100, 400),
                    holes: vec![square(200, 200, 50)],
                },
                LayerArea { id: "w123".into(), class: AreaClass::Water, name: String::new(), outer: square(800, 800, 100), holes: vec![] },
            ],
            lines: vec![
                LayerLine {
                    id: "w9".into(),
                    class: LineClass::Primary,
                    name: "Sumska St".into(),
                    points: vec![PointMm::from_m(0, 960), PointMm::from_m(1920, 960)],
                    width_mm: 14_000,
                },
                LayerLine {
                    id: "w10".into(),
                    class: LineClass::MinorPowerLine,
                    name: String::new(),
                    points: vec![PointMm::new(1, 2), PointMm::new(3, 4), PointMm::new(5, 6)],
                    width_mm: 300,
                },
            ],
            trees: vec![PointMm::from_m(700, 700), PointMm::new(1_920_000, 0)],
        }
    }

    #[test]
    fn a_good_set_validates_including_points_on_the_far_edge() {
        let l = sample();
        l.validate(bounds()).unwrap();
        assert_eq!(l.vertex_count(), 4 + 4 + 4 + 2 + 3 + 2);
        assert!(!l.is_empty() && MapLayers::default().is_empty());
        MapLayers::default().validate(bounds()).unwrap();
    }

    #[test]
    fn serde_round_trip_through_the_canonical_writer() {
        let l = sample();
        let bytes = to_canonical_bytes(&l).expect("layers are integer-only");
        let text = String::from_utf8(bytes.clone()).unwrap();
        // Sorted keys, snake_case classes, empty names and holes left out.
        assert!(text.starts_with("{\"areas\":[{\"class\":\"forest\",\"holes\":[["), "{text}");
        assert!(text.contains("\"class\":\"minor_power_line\""), "{text}");
        assert!(text.contains("{\"class\":\"water\",\"id\":\"w123\",\"outer\":"), "{text}");
        assert!(!text.contains("\"name\":\"\""), "{text}");
        let back: MapLayers = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back, l);
        assert_eq!(to_canonical_bytes(&back).unwrap(), bytes, "canonical bytes are a fixed point");
        // Missing lists and names default to empty.
        let minimal: MapLayers = serde_json::from_str(r#"{"lines":[{"id":"w1","class":"tram","points":[{"x_mm":0,"y_mm":0},{"x_mm":5,"y_mm":0}],"width_mm":2000}]}"#).unwrap();
        assert!(minimal.areas.is_empty() && minimal.trees.is_empty() && minimal.lines[0].name.is_empty());
        minimal.validate(bounds()).unwrap();
        // Every class name is the serialised form.
        for c in AreaClass::ALL {
            assert_eq!(serde_json::to_value(c).unwrap(), c.name());
        }
        for c in LineClass::ALL {
            assert_eq!(serde_json::to_value(c).unwrap(), c.name());
        }
        assert!(serde_json::from_str::<MapLayers>(r#"{"areas":[{"id":"w1","class":"lava","outer":[]}]}"#).is_err());
    }

    #[test]
    fn every_problem_names_the_item() {
        let check = |f: &dyn Fn(&mut MapLayers)| {
            let mut l = sample();
            f(&mut l);
            l.validate(bounds()).unwrap_err()
        };
        let e = check(&|l| l.areas[0].outer.truncate(2));
        assert!(matches!(&e, LayersError::RingTooShort { item, ring, points: 2 } if item == "area 'r456'" && ring == "outer ring"), "{e}");
        let e = check(&|l| l.areas[0].holes[0].truncate(1));
        assert!(matches!(&e, LayersError::RingTooShort { ring, .. } if ring == "hole 0"), "{e}");
        let e = check(&|l| {
            let first = l.areas[1].outer[0];
            l.areas[1].outer.push(first);
        });
        assert!(matches!(&e, LayersError::RingNotOpen { item, .. } if item == "area 'w123'"), "{e}");
        let e = check(&|l| l.lines[1].points.truncate(1));
        assert!(matches!(&e, LayersError::LineTooShort { item, points: 1 } if item == "line 'w10'"), "{e}");
        let e = check(&|l| l.lines[0].width_mm = 0);
        assert!(matches!(&e, LayersError::BadWidth { item, width_mm: 0 } if item == "line 'w9'"), "{e}");
        let e = check(&|l| l.lines[1].id = "w9".into());
        assert!(matches!(&e, LayersError::DuplicateId { item, list: "line" } if item == "line 'w9'"), "{e}");
        let e = check(&|l| l.areas[1].id = "r456".into());
        assert!(matches!(&e, LayersError::DuplicateId { list: "area", .. }), "{e}");
        let e = check(&|l| l.lines[0].id.clear());
        assert!(matches!(&e, LayersError::EmptyId { item } if item == "line 0"), "{e}");
        // An area and a line may share an id: the lists are separate.
        let mut l = sample();
        l.lines[0].id = "w123".into();
        l.validate(bounds()).unwrap();

        let e = check(&|l| l.areas[0].holes[0][2] = PointMm::new(-1, 5));
        assert!(matches!(&e, LayersError::OutsideBounds { item, index: 2, x_mm: -1, .. } if item == "area 'r456' hole 0"), "{e}");
        let text = e.to_string();
        assert!(text.contains("area 'r456' hole 0") && text.contains("0..1920000 mm east"), "{text}");
        let e = check(&|l| l.lines[0].points[1].y_mm = 1_920_001);
        assert!(matches!(&e, LayersError::OutsideBounds { item, index: 1, .. } if item == "line 'w9'"), "{e}");
        let e = check(&|l| l.trees.push(PointMm::from_m(5000, 5)));
        assert!(matches!(&e, LayersError::OutsideBounds { item, .. } if item == "tree 2"), "{e}");
        assert_eq!(e.item(), Some("tree 2"));
    }

    #[test]
    fn the_vertex_cap_is_enforced() {
        let l = MapLayers { trees: vec![PointMm::new(1, 1); MAX_LAYER_VERTICES + 1], ..MapLayers::default() };
        let e = l.validate(bounds()).unwrap_err();
        assert_eq!(e, LayersError::TooManyVertices { total: MAX_LAYER_VERTICES + 1, max: MAX_LAYER_VERTICES });
        assert_eq!(e.item(), None);
    }
}
