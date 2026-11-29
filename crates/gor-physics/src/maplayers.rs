//! The map layers of a real-terrain pack in the 3D scene: a terrain texture painted from the land
//! cover, the roads, the rail and the water, and trees.
//!
//! The layers are **display only**. They never become collision geometry, never enter a ray query
//! and never touch a vehicle: the texture only recolours the height field (whose collision is the
//! samples), and every tree is a visual geom (`contype=0 conaffinity=0`, group [`TREE_GROUP`],
//! which rays skip).
//!
//! Everything here is computed **once per neighbourhood**, when the scene is built: the painted
//! colours ([`LandCover`], before hill-shading) and the tree sites ([`TreeSite`]). A terrain edit
//! only re-shades the cached colours and re-seats the trees on the new ground.
//!
//! * **Texture**: about [`LAYER_TEXEL_MM`] per texel, at most [`MAX_LAYER_TEXTURE_SIDE`] texels
//!   a side, covering the height field once (painted south row first here; the bake writes the
//!   rows north first, the way MuJoCo lays a height field's texture). Areas are
//!   filled in a fixed class order (farmland under residential under parks under woods under
//!   water) and by ID within a class, with holes left open; then waterways, paths, roads by class
//!   and rail are painted at their mapped width (a narrow one still covers about one texel).
//!   Power lines are not painted on the ground: the towers and conductors stand in the scene.
//! * **Trees**: every mapped tree (OpenStreetMap `natural=tree`) on the patch, then trees placed
//!   **for illustration** inside woods, parks, orchards, cemeteries and scrub: a jittered lattice
//!   per polygon (a fixed spacing per class, so a density cap), seeded by the polygon's ID, kept
//!   only where that polygon is the land cover actually painted (not under water, a road or a
//!   building). At most [`MAX_TREES`] per neighbourhood, nearest the middle of the patch first.
//!
//! All of it is a pure function of the validated input: integer coordinates, a stable hash and
//! `+ - * /`, `sqrt` and `floor` in `f64` only, so equal input gives byte-identical texels and MJCF.

use crate::error::PhysicsError;
use crate::grid::Grid;
use crate::models::hash_id;
use gor_core::canon::{sha256_hex, to_canonical_bytes};
use gor_core::entity::{Entity, EntityKind};
use gor_core::geom::{PointMm, RectMm};
use gor_core::layers::{AreaClass, LayerArea, LayerLine, LineClass, MAX_LAYER_VERTICES, MapLayers};
use gor_core::scene3d::SceneNeighbourhood;
use gor_core::world::World;
use std::collections::{BTreeMap, HashMap};

/// Target size of one texel of the layered terrain texture, millimetres (1.5 m).
pub const LAYER_TEXEL_MM: i64 = 1_500;
/// Largest side of the layered terrain texture, texels (a 3 km neighbourhood is about 1.5 m/texel).
pub const MAX_LAYER_TEXTURE_SIDE: u32 = 2048;
const MIN_LAYER_TEXTURE_SIDE: u32 = 16;
/// Most trees in one neighbourhood.
pub const MAX_TREES: usize = 3_000;
/// Most trees drawn with a separate trunk (the nearest ones, inside the detail radius).
const MAX_TRUNKS: usize = 1_200;
/// Geom group of the trees: drawn by the renderer, skipped by every ray query.
pub const TREE_GROUP: u8 = 3;
/// Widest line accepted, millimetres.
const MAX_LINE_WIDTH_MM: i64 = 1_000_000;
/// A line or area this far outside the patch can still not reach it (half the widest line).
const CUT_MARGIN_MM: i64 = 100_000;

// ---------------------------------------------------------------------------------------------
// Cutting a neighbourhood's layers out of a world
// ---------------------------------------------------------------------------------------------

/// The rectangle `(west, south, east, north)` a neighbourhood's height field covers.
pub(crate) fn patch_rect(n: &SceneNeighbourhood) -> (i64, i64, i64, i64) {
    let cell = n.cell_mm;
    let (i0, j0) = (n.terrain.origin.i, n.terrain.origin.j);
    (
        i0.saturating_mul(cell),
        j0.saturating_mul(cell),
        (i0 + i64::from(n.terrain.cols.max(1)) - 1).saturating_mul(cell),
        (j0 + i64::from(n.terrain.rows.max(1)) - 1).saturating_mul(cell),
    )
}

fn bbox(points: &[PointMm]) -> (i64, i64, i64, i64) {
    points.iter().fold((i64::MAX, i64::MAX, i64::MIN, i64::MIN), |(w, s, e, n), p| {
        (w.min(p.x_mm), s.min(p.y_mm), e.max(p.x_mm), n.max(p.y_mm))
    })
}

fn touches(b: (i64, i64, i64, i64), rect: (i64, i64, i64, i64), margin: i64) -> bool {
    b.0 <= rect.2.saturating_add(margin)
        && b.2 >= rect.0.saturating_sub(margin)
        && b.1 <= rect.3.saturating_add(margin)
        && b.3 >= rect.1.saturating_sub(margin)
}

/// The part of a world's map layers that a neighbourhood shows: every area and line whose bounding
/// box comes within [`CUT_MARGIN_MM`] of the patch, **whole** (the texture clips them), and the
/// mapped trees on the patch, in the pack's order. Empty for a pack without layers.
///
/// The desktop host (which cannot link MuJoCo) applies the same rule in its own scene builder; the
/// scene accepts any layers that pass its checks, so the two need not agree byte for byte.
pub fn layers_for(world: &World, n: &SceneNeighbourhood) -> MapLayers {
    let rect = patch_rect(n);
    let l = &world.layers;
    MapLayers {
        areas: l.areas.iter().filter(|a| touches(bbox(&a.outer), rect, CUT_MARGIN_MM)).cloned().collect(),
        lines: l.lines.iter().filter(|x| touches(bbox(&x.points), rect, CUT_MARGIN_MM)).cloned().collect(),
        trees: l
            .trees
            .iter()
            .filter(|p| (rect.0..=rect.2).contains(&p.x_mm) && (rect.1..=rect.3).contains(&p.y_mm))
            .copied()
            .collect(),
    }
}

/// Most pixels a side of a scene's photograph window.
pub const MAX_IMAGERY_SIDE: u32 = 8192;

/// A window of a pack's satellite photograph around a neighbourhood (true colour, from a few
/// decimetres to 10 m per pixel). Pixel `(col, row)` is centred on `x = bounds.min.x_mm + (col + 0.5) * dx`,
/// `y = bounds.max.y_mm - (row + 0.5) * dy` with `dx`, `dy` the bounds' size over the pixel count:
/// **north row first**, like the pack's `imagery.png`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SceneImagery {
    pub bounds: RectMm,
    pub width_px: u32,
    pub height_px: u32,
    /// RGB8, row-major, north row first. Read either as an array of bytes or as one standard
    /// base64 string (what the desktop host sends: a large window is a third of the text).
    #[serde(deserialize_with = "rgb_bytes")]
    pub rgb: Vec<u8>,
}

/// Reads `rgb` as an array of bytes or a base64 string, without buffering an untagged copy.
fn rgb_bytes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    struct V;
    impl<'de> serde::de::Visitor<'de> for V {
        type Value = Vec<u8>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an array of bytes or a base64 string")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
            let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(1 << 26));
            while let Some(b) = seq.next_element::<u8>()? {
                out.push(b);
            }
            Ok(out)
        }
        fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Vec<u8>, E> {
            decode_base64(s).ok_or_else(|| E::custom("rgb is not valid base64"))
        }
    }
    d.deserialize_any(V)
}

/// Standard base64 (RFC 4648, with or without `=` padding) to bytes; `None` if malformed.
pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes = s.trim_end_matches('=').as_bytes();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 2);
    for chunk in bytes.chunks(4) {
        let mut acc = 0u32;
        for (k, &c) in chunk.iter().enumerate() {
            acc |= val(c)? << (18 - 6 * k);
        }
        let n = chunk.len() * 6 / 8;
        out.extend_from_slice(&acc.to_be_bytes()[1..1 + n]);
    }
    Some(out)
}

impl SceneImagery {
    fn check(&self) -> Result<(), PhysicsError> {
        let limit = crate::layout::limits::MAX_COORD_MM;
        let b = self.bounds;
        let bad = |m: String| Err(PhysicsError::invalid("imagery", m));
        if self.width_px == 0 || self.height_px == 0 || self.width_px > MAX_IMAGERY_SIDE || self.height_px > MAX_IMAGERY_SIDE {
            return bad(format!("{} x {} pixels; each side must be 1..={MAX_IMAGERY_SIDE}", self.width_px, self.height_px));
        }
        if self.rgb.len() != self.width_px as usize * self.height_px as usize * 3 {
            return bad(format!("{} bytes for {} x {} RGB pixels", self.rgb.len(), self.width_px, self.height_px));
        }
        if b.min.x_mm >= b.max.x_mm || b.min.y_mm >= b.max.y_mm || [b.min.x_mm, b.min.y_mm, b.max.x_mm, b.max.y_mm].iter().any(|v| v.abs() > limit) {
            return bad(format!("bounds {b:?} are empty or outside +-{limit} mm"));
        }
        Ok(())
    }

    /// The photograph's colour (0..1) at an exercise point, bilinear between pixel centres;
    /// `None` outside the photograph.
    fn sample(&self, x_mm: f64, y_mm: f64) -> Option<[f64; 3]> {
        let b = self.bounds;
        if x_mm < b.min.x_mm as f64 || x_mm > b.max.x_mm as f64 || y_mm < b.min.y_mm as f64 || y_mm > b.max.y_mm as f64 {
            return None;
        }
        let (w, h) = (self.width_px as usize, self.height_px as usize);
        let dx = (b.max.x_mm - b.min.x_mm) as f64 / w as f64;
        let dy = (b.max.y_mm - b.min.y_mm) as f64 / h as f64;
        let fc = ((x_mm - b.min.x_mm as f64) / dx - 0.5).clamp(0.0, (w - 1) as f64);
        let fr = ((b.max.y_mm as f64 - y_mm) / dy - 0.5).clamp(0.0, (h - 1) as f64);
        let (c0, r0) = (fc.floor() as usize, fr.floor() as usize);
        let (c1, r1) = ((c0 + 1).min(w - 1), (r0 + 1).min(h - 1));
        let (tx, ty) = (fc - c0 as f64, fr - r0 as f64);
        let px = |c: usize, r: usize, k: usize| f64::from(self.rgb[(r * w + c) * 3 + k]) / 255.0;
        let mut out = [0.0; 3];
        for (k, o) in out.iter_mut().enumerate() {
            let top = px(c0, r0, k) + (px(c1, r0, k) - px(c0, r0, k)) * tx;
            let bottom = px(c0, r1, k) + (px(c1, r1, k) - px(c0, r1, k)) * tx;
            *o = top + (bottom - top) * ty;
        }
        Some(out)
    }

    /// Size of one pixel, millimetres (the smaller of the two sides).
    fn pixel_mm(&self) -> f64 {
        let b = self.bounds;
        let dx = (b.max.x_mm - b.min.x_mm) as f64 / f64::from(self.width_px.max(1));
        let dy = (b.max.y_mm - b.min.y_mm) as f64 / f64::from(self.height_px.max(1));
        dx.min(dy)
    }

    /// The colour of a roof seen from above: the per-channel median of the pixels whose centres
    /// lie inside the footprint (`local` corners `x0, y0, x1, y1` in mm about `pos`, turned by
    /// `yaw`), when the footprint covers at least [`MIN_ROOF_PIXELS`] pixels. Deterministic.
    pub(crate) fn roof_colour(&self, pos: PointMm, yaw_mdeg: i32, local: (i64, i64, i64, i64)) -> Option<[u8; 3]> {
        let b = self.bounds;
        let (w, h) = (self.width_px as usize, self.height_px as usize);
        let dx = (b.max.x_mm - b.min.x_mm) as f64 / w as f64;
        let dy = (b.max.y_mm - b.min.y_mm) as f64 / h as f64;
        let (x0, y0, x1, y1) = (local.0 as f64, local.1 as f64, local.2 as f64, local.3 as f64);
        if (x1 - x0) * (y1 - y0) < MIN_ROOF_PIXELS * dx * dy {
            return None;
        }
        let yaw = (f64::from(yaw_mdeg) / 1000.0).to_radians();
        let (cos, sin) = (yaw.cos(), yaw.sin());
        let (px, py) = (pos.x_mm as f64, pos.y_mm as f64);
        // Bounding box of the turned footprint, in pixel indices.
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for (u, v) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
            let (x, y) = (px + u * cos - v * sin, py + u * sin + v * cos);
            let (c, r) = ((x - b.min.x_mm as f64) / dx - 0.5, (b.max.y_mm as f64 - y) / dy - 0.5);
            lo = [lo[0].min(c), lo[1].min(r)];
            hi = [hi[0].max(c), hi[1].max(r)];
        }
        let c0 = lo[0].ceil().max(0.0);
        let c1 = hi[0].floor().min((w - 1) as f64);
        let r0 = lo[1].ceil().max(0.0);
        let r1 = hi[1].floor().min((h - 1) as f64);
        let mut ch: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        if c0 <= c1 && r0 <= r1 {
            for r in r0 as usize..=r1 as usize {
                let y = b.max.y_mm as f64 - (r as f64 + 0.5) * dy - py;
                for c in c0 as usize..=c1 as usize {
                    let x = b.min.x_mm as f64 + (c as f64 + 0.5) * dx - px;
                    let (u, v) = (x * cos + y * sin, -x * sin + y * cos);
                    if u >= x0 && u <= x1 && v >= y0 && v <= y1 {
                        let i = (r * w + c) * 3;
                        for (k, list) in ch.iter_mut().enumerate() {
                            list.push(self.rgb[i + k]);
                        }
                    }
                }
            }
        }
        if ch[0].is_empty() {
            // A footprint between pixel centres: the photograph at its middle.
            let (u, v) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let s = self.sample(px + u * cos - v * sin, py + u * sin + v * cos)?;
            return Some(s.map(|c| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
        }
        Some(ch.map(|mut list| {
            let mid = list.len() / 2;
            *list.select_nth_unstable(mid).1
        }))
    }
}

/// A building's roof takes its colour from the photograph only when its footprint covers at
/// least this many pixels (a smaller one would take the colour of the ground around it).
pub const MIN_ROOF_PIXELS: f64 = 2.0;

/// The roof colour from the photograph of every building and depot that is large enough in it,
/// by entity ID.
fn roof_colours(photo: &SceneImagery, entities: &[Entity]) -> BTreeMap<String, [u8; 3]> {
    entities
        .iter()
        .filter(|e| matches!(e.kind, EntityKind::Building | EntityKind::Depot))
        .filter_map(|e| {
            let c = photo.roof_colour(e.pos, e.yaw_mdeg, e.shape.local_footprint_mm(e.status))?;
            Some((e.id.to_string(), c))
        })
        .collect()
}

fn yes() -> bool {
    true
}

/// How the ground of a scene with a photograph is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GroundLook {
    /// The photograph (when the scene has one); otherwise the land-cover painting.
    #[serde(default = "yes")]
    pub satellite: bool,
    /// Roads, rail and waterways painted lightly over the photograph.
    #[serde(default = "yes")]
    pub roads_over_photo: bool,
}

impl Default for GroundLook {
    fn default() -> Self {
        Self { satellite: true, roads_over_photo: true }
    }
}

/// Everything a real-terrain pack adds to a scene beyond the neighbourhood itself: map layers, a
/// photograph window and how to colour the ground. All display only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneExtras {
    pub layers: MapLayers,
    pub imagery: Option<SceneImagery>,
    pub ground: GroundLook,
}

impl SceneExtras {
    /// No layers and no photograph: the scene is exactly what it was before either existed.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.imagery.is_none()
    }
}

/// The optional members of a scene description.
#[derive(serde::Deserialize)]
struct ExtraMembers {
    #[serde(default)]
    layers: MapLayers,
    #[serde(default)]
    imagery: Option<SceneImagery>,
    #[serde(default)]
    ground: GroundLook,
}

/// Reads a scene description as the 3D worker receives it: a [`SceneNeighbourhood`] object that may
/// also carry `layers` (the real-terrain pack's map layers around the neighbourhood, as cut by
/// [`layers_for`]), `imagery` (a [`SceneImagery`] window of its satellite photograph) and `ground`
/// (a [`GroundLook`]). Without them the scene builds exactly as it did before they existed.
pub fn scene_input_from_json(json: &str) -> Result<(SceneNeighbourhood, SceneExtras), serde_json::Error> {
    let n: SceneNeighbourhood = serde_json::from_str(json)?;
    // A second pass that skips every other member without keeping it.
    let ExtraMembers { layers, imagery, ground } = serde_json::from_str(json)?;
    Ok((n, SceneExtras { layers, imagery, ground }))
}

// ---------------------------------------------------------------------------------------------
// The validated layers of one scene
// ---------------------------------------------------------------------------------------------

/// Validated, sorted map layers of one scene with everything derived from them once.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SceneLayers {
    pub areas: usize,
    pub lines: usize,
    /// SHA-256 of the canonical JSON of the sorted layers (goes into the MJCF text).
    pub digest: String,
    pub cover: LandCover,
    pub trees: Vec<TreeSite>,
    /// How many of `trees` are mapped trees (they come first).
    pub mapped_trees: usize,
    /// The ground is the satellite photograph (else the land-cover painting).
    pub satellite: bool,
    /// SHA-256 of the photograph window's pixels, when there is one.
    pub imagery_digest: Option<String>,
    /// With the photograph as the ground: the roof colour each building and depot takes from it
    /// (the median of the pixels under its footprint), by entity ID. Empty otherwise.
    pub roofs: BTreeMap<String, [u8; 3]>,
}

/// Check the layers and the photograph of a scene and derive the ground colours and the tree
/// sites. `None` for neither.
pub(crate) fn prepare(
    extras: &SceneExtras,
    grid: &Grid,
    origin: PointMm,
    entities: &[Entity],
) -> Result<Option<SceneLayers>, PhysicsError> {
    if extras.is_empty() {
        return Ok(None);
    }
    let layers = &extras.layers;
    if let Some(i) = &extras.imagery {
        i.check()?;
    }
    let photo = extras.imagery.as_ref().filter(|_| extras.ground.satellite);
    let total = layers.vertex_count();
    if total > MAX_LAYER_VERTICES {
        return Err(PhysicsError::invalid(
            "layers",
            format!("{total} vertices, at most {MAX_LAYER_VERTICES} per scene"),
        ));
    }
    let limit = crate::layout::limits::MAX_COORD_MM;
    let everywhere = RectMm { min: PointMm::new(-limit, -limit), max: PointMm::new(limit, limit) };
    layers.validate(everywhere).map_err(|e| PhysicsError::invalid("layers", e.to_string()))?;
    if let Some(l) = layers.lines.iter().find(|l| l.width_mm > MAX_LINE_WIDTH_MM) {
        return Err(PhysicsError::invalid(
            "layers",
            format!("line '{}' is {} mm wide, at most {MAX_LINE_WIDTH_MM} mm", l.id, l.width_mm),
        ));
    }
    // Sorted copies: the result does not depend on the order the host sent them in.
    let mut sorted = layers.clone();
    sorted.areas.sort_by(|a, b| a.id.cmp(&b.id));
    sorted.lines.sort_by(|a, b| a.id.cmp(&b.id));
    sorted.trees.sort_by_key(|p| (p.x_mm, p.y_mm));
    let bytes = to_canonical_bytes(&sorted).map_err(|e| PhysicsError::invalid("layers", e.to_string()))?;
    let digest = sha256_hex(&bytes);

    let painted = paint(&sorted, grid, photo, extras.ground.roads_over_photo);
    // Over the photograph the canopy of a wood is already in the picture: only the individually
    // mapped trees stand on it.
    let (trees, mapped_trees) = place_trees(&sorted, grid, origin, entities, &painted, photo.is_none());
    let roofs = photo.map(|p| roof_colours(p, entities)).unwrap_or_default();
    Ok(Some(SceneLayers {
        areas: sorted.areas.len(),
        lines: sorted.lines.len(),
        digest,
        cover: painted.cover,
        trees,
        mapped_trees,
        satellite: photo.is_some(),
        imagery_digest: extras.imagery.as_ref().map(|i| sha256_hex(&i.rgb)),
        roofs,
    }))
}

// ---------------------------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------------------------

/// The painted colours of the terrain texture before hill-shading: RGB8, row-major, row 0 south.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LandCover {
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<u8>,
    /// Shade by the relief (the painting); a photograph already carries its own light.
    pub shaded: bool,
}

/// Size of the layered texture for a grid: about [`LAYER_TEXEL_MM`] per texel, bounded.
pub(crate) fn texture_size(g: &Grid) -> (u32, u32) {
    let side = |n: u32| {
        let len = i64::from(n.saturating_sub(1).max(1)) * g.cell_mm;
        let texels = (len + LAYER_TEXEL_MM - 1) / LAYER_TEXEL_MM;
        (texels.clamp(i64::from(MIN_LAYER_TEXTURE_SIDE), i64::from(MAX_LAYER_TEXTURE_SIDE))) as u32
    };
    (side(g.cols), side(g.rows))
}

/// Largest side of the terrain texture when it is the photograph, texels.
pub const MAX_PHOTO_TEXTURE_SIDE: u32 = 4096;

/// Size of the terrain texture when it is the photograph: one texel no larger than a pixel of the
/// photograph (and no larger than [`LAYER_TEXEL_MM`]), at most [`MAX_PHOTO_TEXTURE_SIDE`] a side.
/// A photograph coarser than the layer texel gives exactly [`texture_size`].
pub(crate) fn photo_texture_size(g: &Grid, photo: &SceneImagery) -> (u32, u32) {
    let texel = photo.pixel_mm();
    if !(texel.is_finite() && texel > 0.0) || texel >= LAYER_TEXEL_MM as f64 {
        return texture_size(g);
    }
    let side = |n: u32| {
        let len = (i64::from(n.saturating_sub(1).max(1)) * g.cell_mm) as f64;
        ((len / texel).ceil() as i64).clamp(i64::from(MIN_LAYER_TEXTURE_SIDE), i64::from(MAX_PHOTO_TEXTURE_SIDE)) as u32
    };
    (side(g.cols), side(g.rows))
}

/// Painter order of the area classes: what is drawn later covers what is drawn earlier.
fn area_order(c: AreaClass) -> u8 {
    match c {
        AreaClass::Farmland => 0,
        AreaClass::Residential => 1,
        AreaClass::Commercial => 2,
        AreaClass::Industrial => 3,
        AreaClass::Railway => 4,
        AreaClass::Cemetery => 5,
        AreaClass::Park => 6,
        AreaClass::Orchard => 7,
        AreaClass::Grass => 8,
        AreaClass::Scrub => 9,
        AreaClass::Forest => 10,
        AreaClass::Sand => 11,
        AreaClass::Wetland => 12,
        AreaClass::Water => 13,
    }
}

/// Ground colour of a land-cover class (and of ground no area covers: `None`).
fn area_rgb(c: Option<AreaClass>) -> [f64; 3] {
    match c {
        None => [0.50, 0.52, 0.44],
        Some(AreaClass::Forest) => [0.19, 0.31, 0.15],
        Some(AreaClass::Scrub) => [0.33, 0.42, 0.24],
        Some(AreaClass::Grass) => [0.43, 0.56, 0.29],
        Some(AreaClass::Park) => [0.36, 0.52, 0.27],
        Some(AreaClass::Farmland) => [0.66, 0.66, 0.44],
        Some(AreaClass::Orchard) => [0.44, 0.55, 0.30],
        Some(AreaClass::Wetland) => [0.38, 0.48, 0.38],
        Some(AreaClass::Water) => [0.22, 0.38, 0.52],
        Some(AreaClass::Residential) => [0.62, 0.60, 0.57],
        Some(AreaClass::Industrial) => [0.58, 0.55, 0.60],
        Some(AreaClass::Commercial) => [0.64, 0.58, 0.59],
        Some(AreaClass::Cemetery) => [0.46, 0.56, 0.42],
        Some(AreaClass::Sand) => [0.82, 0.76, 0.58],
        Some(AreaClass::Railway) => [0.52, 0.49, 0.47],
    }
}

/// Fine variation of a class: (amplitude of a 4-texel mottle, of a 12-texel patchiness).
fn area_grain(c: Option<AreaClass>) -> (f64, f64) {
    match c {
        Some(AreaClass::Forest) => (0.34, 0.12),
        Some(AreaClass::Scrub | AreaClass::Orchard | AreaClass::Cemetery) => (0.22, 0.10),
        Some(AreaClass::Park | AreaClass::Grass | AreaClass::Wetland) => (0.12, 0.10),
        Some(AreaClass::Farmland) => (0.06, 0.14),
        Some(AreaClass::Water) => (0.03, 0.04),
        _ => (0.08, 0.08),
    }
}

/// Painter order of the line classes and whether they are painted at all.
fn line_order(c: LineClass) -> Option<u8> {
    Some(match c {
        LineClass::River => 0,
        LineClass::Canal => 1,
        LineClass::Stream => 2,
        LineClass::Path => 3,
        LineClass::Track => 4,
        LineClass::Service => 5,
        LineClass::Residential => 6,
        LineClass::Tertiary => 7,
        LineClass::Secondary => 8,
        LineClass::Primary => 9,
        LineClass::Trunk => 10,
        LineClass::Motorway => 11,
        LineClass::Railway => 12,
        LineClass::Tram => 13,
        // Overhead: the towers and their conductors stand in the scene instead.
        LineClass::PowerLine | LineClass::MinorPowerLine => return None,
    })
}

/// Colour and opacity a line class is painted in.
fn line_rgb(c: LineClass) -> ([f64; 3], f64) {
    match c {
        LineClass::River | LineClass::Canal | LineClass::Stream => ([0.22, 0.38, 0.52], 1.0),
        LineClass::Path => ([0.66, 0.62, 0.55], 0.85),
        LineClass::Track => ([0.55, 0.47, 0.35], 0.9),
        LineClass::Service | LineClass::Residential => ([0.40, 0.40, 0.41], 1.0),
        LineClass::Tertiary | LineClass::Secondary => ([0.36, 0.36, 0.37], 1.0),
        LineClass::Primary | LineClass::Trunk | LineClass::Motorway => ([0.32, 0.32, 0.33], 1.0),
        LineClass::Railway => ([0.40, 0.35, 0.31], 1.0),
        LineClass::Tram => ([0.27, 0.26, 0.26], 0.9),
        LineClass::PowerLine | LineClass::MinorPowerLine => ([0.0, 0.0, 0.0], 0.0),
    }
}

/// Texel space of a grid's texture: texel `(tx, ty)` covers `[tx, tx + 1) x [ty, ty + 1)`.
#[derive(Clone, Copy)]
struct Raster {
    w: u32,
    h: u32,
    west: i64,
    south: i64,
    /// Millimetres per texel along x and y.
    sx: f64,
    sy: f64,
}

impl Raster {
    fn of(g: &Grid) -> Raster {
        Raster::sized(g, texture_size(g))
    }
    fn sized(g: &Grid, (w, h): (u32, u32)) -> Raster {
        Raster {
            w,
            h,
            west: g.west_mm(),
            south: g.south_mm(),
            sx: (i64::from(g.cols - 1) * g.cell_mm) as f64 / f64::from(w),
            sy: (i64::from(g.rows - 1) * g.cell_mm) as f64 / f64::from(h),
        }
    }
    /// Texel-space coordinates of an exercise point.
    fn tex(&self, p: PointMm) -> (f64, f64) {
        ((p.x_mm - self.west) as f64 / self.sx, (p.y_mm - self.south) as f64 / self.sy)
    }
    fn index_at(&self, p: PointMm) -> Option<usize> {
        let (x, y) = self.tex(p);
        let (tx, ty) = (x.floor(), y.floor());
        (tx >= 0.0 && ty >= 0.0 && tx < f64::from(self.w) && ty < f64::from(self.h))
            .then(|| ty as usize * self.w as usize + tx as usize)
    }
}

/// Calls `put` for every texel whose centre lies inside the rings (even-odd: holes stay open).
fn fill_rings(r: &Raster, rings: &[Vec<(f64, f64)>], xs: &mut Vec<f64>, mut put: impl FnMut(usize)) {
    let Some(outer) = rings.first() else { return };
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in outer {
        lo = lo.min(p.1);
        hi = hi.max(p.1);
    }
    let ty0 = (lo - 0.5).ceil().max(0.0);
    let ty1 = (hi - 0.5).floor().min(f64::from(r.h) - 1.0);
    if ty1 < ty0 {
        return;
    }
    for ty in ty0 as u32..=ty1 as u32 {
        let yc = f64::from(ty) + 0.5;
        xs.clear();
        for ring in rings {
            let n = ring.len();
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                if (a.1 <= yc) != (b.1 <= yc) {
                    xs.push(a.0 + (yc - a.1) * (b.0 - a.0) / (b.1 - a.1));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let tx0 = (pair[0] - 0.5).ceil().max(0.0);
            let tx1 = (pair[1] - 0.5).ceil().min(f64::from(r.w));
            if tx0 < tx1 {
                let row = ty as usize * r.w as usize;
                for tx in tx0 as usize..tx1 as usize {
                    put(row + tx);
                }
            }
        }
    }
}

/// Distance from `p` to the segment `a`-`b` (all in millimetres relative to the patch).
fn seg_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let (cx, cy) = (a.0 + t * dx - p.0, a.1 + t * dy - p.1);
    (cx * cx + cy * cy).sqrt()
}

/// Coverage (0..1) of a line of half width `half_mm` over the texels it touches, kept as the
/// maximum over its segments in `cov`; every touched texel is listed once in `touched`.
fn stroke_line(r: &Raster, points: &[PointMm], half_mm: f64, cov: &mut [f32], touched: &mut Vec<u32>) {
    let texel = (r.sx + r.sy) / 2.0;
    let local = |p: PointMm| ((p.x_mm - r.west) as f64, (p.y_mm - r.south) as f64);
    // Long segments are walked in pieces so that the box around each piece stays small.
    let piece_mm = 64.0 * texel;
    for w in points.windows(2) {
        let (a, b) = (local(w[0]), local(w[1]));
        let len = ((b.0 - a.0) * (b.0 - a.0) + (b.1 - a.1) * (b.1 - a.1)).sqrt();
        let pieces = ((len / piece_mm).ceil() as usize).clamp(1, 100_000);
        for k in 0..pieces {
            let t0 = k as f64 / pieces as f64;
            let t1 = (k + 1) as f64 / pieces as f64;
            let p = (a.0 + (b.0 - a.0) * t0, a.1 + (b.1 - a.1) * t0);
            let q = (a.0 + (b.0 - a.0) * t1, a.1 + (b.1 - a.1) * t1);
            let reach = half_mm + texel;
            let tx0 = ((p.0.min(q.0) - reach) / r.sx).floor().max(0.0);
            let tx1 = ((p.0.max(q.0) + reach) / r.sx).floor().min(f64::from(r.w) - 1.0);
            let ty0 = ((p.1.min(q.1) - reach) / r.sy).floor().max(0.0);
            let ty1 = ((p.1.max(q.1) + reach) / r.sy).floor().min(f64::from(r.h) - 1.0);
            if tx1 < tx0 || ty1 < ty0 {
                continue;
            }
            for ty in ty0 as u32..=ty1 as u32 {
                let cy = (f64::from(ty) + 0.5) * r.sy;
                for tx in tx0 as u32..=tx1 as u32 {
                    let cx = (f64::from(tx) + 0.5) * r.sx;
                    let d = seg_distance((cx, cy), p, q);
                    let c = ((half_mm - d) / texel + 0.5).clamp(0.0, 1.0) as f32;
                    if c > 0.0 {
                        let i = (ty * r.w + tx) as usize;
                        if cov[i] == 0.0 {
                            touched.push(i as u32);
                        }
                        cov[i] = cov[i].max(c);
                    }
                }
            }
        }
    }
}

/// The painted land cover plus what tree placement needs from it.
pub(crate) struct Painted {
    pub cover: LandCover,
    raster: Raster,
    /// Index (into the sorted areas) of the area painted last at each texel, `u32::MAX` for none.
    area_of: Vec<u32>,
    /// Texels under a road, a railway or a waterway.
    blocked: Vec<bool>,
}

/// Opacity of roads, rail and waterways drawn over the photograph.
const OVER_PHOTO_ALPHA: f64 = 0.45;

/// Paint the ground: land cover (or the photograph, when given) and then the lines (over a
/// photograph only lightly, and only with `over_photo`). Tree placement always sees every line.
fn paint(l: &MapLayers, g: &Grid, photo: Option<&SceneImagery>, over_photo: bool) -> Painted {
    let r = Raster::of(g);
    let n = r.w as usize * r.h as usize;
    let mut area_of = vec![u32::MAX; n];
    let mut order: Vec<usize> = (0..l.areas.len()).collect();
    order.sort_by_key(|&i| (area_order(l.areas[i].class), i));
    let mut xs = Vec::new();
    for &i in &order {
        let a: &LayerArea = &l.areas[i];
        let mut rings = Vec::with_capacity(1 + a.holes.len());
        rings.push(a.outer.iter().map(|p| r.tex(*p)).collect::<Vec<_>>());
        for h in &a.holes {
            rings.push(h.iter().map(|p| r.tex(*p)).collect());
        }
        fill_rings(&r, &rings, &mut xs, |t| area_of[t] = i as u32);
    }

    // The painted colour of a texel of `r`: its class colour with a fine grain.
    let painted_at = |tx: u32, ty: u32| {
        let t = (ty * r.w + tx) as usize;
        let class = (area_of[t] != u32::MAX).then(|| l.areas[area_of[t] as usize].class);
        let (fine, coarse) = area_grain(class);
        let (fx, fy) = (f64::from(tx), f64::from(ty));
        let tone = 1.0
            + (crate::texture::value_noise(fx, fy, 4.0, 21) - 0.5) * fine
            + (crate::texture::value_noise(fx, fy, 12.0, 22) - 0.5) * coarse
            + (crate::texture::hash(i64::from(tx), i64::from(ty), 23) - 0.5) * 0.05;
        let c = area_rgb(class);
        [c[0] * tone, c[1] * tone, c[2] * tone]
    };
    let mut lines: Vec<(&LayerLine, u8)> =
        l.lines.iter().filter_map(|x| line_order(x.class).map(|o| (x, o))).collect();
    lines.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.id.cmp(&b.0.id)));
    let mut blocked = vec![false; n];
    let mut cov = vec![0f32; n];
    let mut touched: Vec<u32> = Vec::new();
    let texel = (r.sx + r.sy) / 2.0;

    let Some(photo) = photo else {
        // The land-cover painting: base colours with a fine grain, then the lines on top.
        let mut colour: Vec<[f64; 3]> = Vec::with_capacity(n);
        for ty in 0..r.h {
            for tx in 0..r.w {
                colour.push(painted_at(tx, ty));
            }
        }
        for (line, _) in &lines {
            let (c, alpha) = line_rgb(line.class);
            // A narrow line still covers about one texel, so that it does not break up.
            let half = (line.width_mm as f64 / 2.0).max(0.6 * texel);
            stroke_line(&r, &line.points, half, &mut cov, &mut touched);
            for &i in &touched {
                let i = i as usize;
                let k = f64::from(cov[i]) * alpha;
                let base = colour[i];
                colour[i] = [
                    base[0] + (c[0] - base[0]) * k,
                    base[1] + (c[1] - base[1]) * k,
                    base[2] + (c[2] - base[2]) * k,
                ];
                if cov[i] > 0.3 {
                    blocked[i] = true;
                }
                cov[i] = 0.0;
            }
            touched.clear();
        }
        let mut rgb = vec![0u8; n * 3];
        for (texel, c) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(&colour) {
            for (byte, v) in texel.iter_mut().zip(c) {
                *byte = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        return Painted { cover: LandCover { w: r.w, h: r.h, rgb, shaded: true }, raster: r, area_of, blocked };
    };

    // Tree placement sees every line, whatever the ground shows.
    for (line, _) in &lines {
        let half = (line.width_mm as f64 / 2.0).max(0.6 * texel);
        stroke_line(&r, &line.points, half, &mut cov, &mut touched);
        for &i in &touched {
            let i = i as usize;
            if cov[i] > 0.3 {
                blocked[i] = true;
            }
            cov[i] = 0.0;
        }
        touched.clear();
    }
    drop(cov);

    // The photograph at (up to) its own resolution; the painting only where it has no pixels.
    let t = Raster::sized(g, photo_texture_size(g, photo));
    let nt = t.w as usize * t.h as usize;
    let mut rgb = vec![0u8; nt * 3];
    let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for ty in 0..t.h {
        let y = t.south as f64 + (f64::from(ty) + 0.5) * t.sy;
        for tx in 0..t.w {
            let x = t.west as f64 + (f64::from(tx) + 0.5) * t.sx;
            let c = photo.sample(x, y).unwrap_or_else(|| {
                let (fx, fy) = ((x - r.west as f64) / r.sx, (y - r.south as f64) / r.sy);
                let (cx, cy) = (fx.floor().clamp(0.0, f64::from(r.w - 1)), fy.floor().clamp(0.0, f64::from(r.h - 1)));
                painted_at(cx as u32, cy as u32)
            });
            let i = (ty as usize * t.w as usize + tx as usize) * 3;
            rgb[i] = to_u8(c[0]);
            rgb[i + 1] = to_u8(c[1]);
            rgb[i + 2] = to_u8(c[2]);
        }
    }
    if over_photo {
        // Roads, rail and waterways lightly over the photograph.
        let mut cov = vec![0f32; nt];
        let tt = (t.sx + t.sy) / 2.0;
        for (line, _) in &lines {
            let (c, alpha) = line_rgb(line.class);
            let half = (line.width_mm as f64 / 2.0).max(0.6 * tt);
            stroke_line(&t, &line.points, half, &mut cov, &mut touched);
            for &i in &touched {
                let i = i as usize;
                let k = f64::from(cov[i]) * alpha * OVER_PHOTO_ALPHA;
                for (byte, target) in rgb[3 * i..3 * i + 3].iter_mut().zip(c) {
                    let base = f64::from(*byte) / 255.0;
                    *byte = to_u8(base + (target - base) * k);
                }
                cov[i] = 0.0;
            }
            touched.clear();
        }
    }
    Painted { cover: LandCover { w: t.w, h: t.h, rgb, shaded: false }, raster: r, area_of, blocked }
}

// ---------------------------------------------------------------------------------------------
// Trees
// ---------------------------------------------------------------------------------------------

/// A low-poly tree model: one `<mesh>` asset (crown and a thin trunk, base at the origin).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TreeShape {
    pub name: &'static str,
    pub conifer: bool,
    pub height_um: i64,
}

/// Every tree model, by index.
pub(crate) const TREE_SHAPES: [TreeShape; 9] = [
    TreeShape { name: "broad-6", conifer: false, height_um: 6_000_000 },
    TreeShape { name: "broad-9", conifer: false, height_um: 9_000_000 },
    TreeShape { name: "broad-12", conifer: false, height_um: 12_000_000 },
    TreeShape { name: "broad-16", conifer: false, height_um: 16_000_000 },
    TreeShape { name: "broad-20", conifer: false, height_um: 20_000_000 },
    TreeShape { name: "conifer-10", conifer: true, height_um: 10_000_000 },
    TreeShape { name: "conifer-14", conifer: true, height_um: 14_000_000 },
    TreeShape { name: "conifer-18", conifer: true, height_um: 18_000_000 },
    TreeShape { name: "conifer-24", conifer: true, height_um: 24_000_000 },
];

const BROADLEAF_RGBA: [&str; 4] = ["0.24 0.40 0.17 1", "0.29 0.45 0.19 1", "0.21 0.36 0.16 1", "0.33 0.46 0.21 1"];
const CONIFER_RGBA: [&str; 2] = ["0.14 0.28 0.15 1", "0.17 0.31 0.18 1"];

/// One tree: where it stands and which model it uses. Its height on the ground is the layout's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeSite {
    pub x_mm: i64,
    pub y_mm: i64,
    /// Index into [`TREE_SHAPES`].
    pub shape: usize,
    pub rgba: &'static str,
    /// An individually mapped tree (else placed for illustration).
    pub mapped: bool,
    /// How far the base is set into the ground, micrometres: the surface model of a wood is
    /// already the top of its canopy, so a placed woodland tree shows its upper crown above it.
    pub sink_um: i64,
    /// Drawn with a separate brown trunk (the nearest trees only).
    pub trunk: bool,
}

/// How trees are placed inside an area class: lattice spacing (mm), chance a lattice cell holds a
/// tree (per mille), chance a tree is a conifer (per mille), the broadleaf and conifer models to
/// choose from, and the share of its height a tree is set into the ground (per mille).
struct Planting {
    spacing_mm: i64,
    fill: u64,
    conifer: u64,
    broad: &'static [usize],
    conifers: &'static [usize],
    sink: i64,
}

fn planting(c: AreaClass) -> Option<Planting> {
    Some(match c {
        AreaClass::Forest => Planting { spacing_mm: 10_000, fill: 900, conifer: 300, broad: &[2, 3, 4], conifers: &[6, 7, 8], sink: 500 },
        AreaClass::Park => Planting { spacing_mm: 15_000, fill: 550, conifer: 150, broad: &[1, 2, 3], conifers: &[5, 6], sink: 0 },
        AreaClass::Cemetery => Planting { spacing_mm: 14_000, fill: 500, conifer: 250, broad: &[1, 2], conifers: &[5, 6], sink: 0 },
        AreaClass::Orchard => Planting { spacing_mm: 8_000, fill: 950, conifer: 0, broad: &[0], conifers: &[5], sink: 0 },
        AreaClass::Scrub => Planting { spacing_mm: 14_000, fill: 400, conifer: 100, broad: &[0, 1], conifers: &[5], sink: 0 },
        _ => return None,
    })
}

fn mix(seed: u64, a: i64, b: i64) -> u64 {
    let mut h = seed ^ (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (b as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 32)
}


/// One building's footprint in its own frame, with a metre of clearance.
struct Footprint {
    x: f64,
    y: f64,
    cos: f64,
    sin: f64,
    u0: f64,
    u1: f64,
    v0: f64,
    v1: f64,
}

/// Building and depot footprints on a coarse grid, to keep placed trees out of houses.
struct Footprints {
    cells: HashMap<(i64, i64), Vec<usize>>,
    boxes: Vec<Footprint>,
}

impl Footprints {
    const CELL_MM: i64 = 32_000;
    const CLEARANCE_MM: f64 = 1_000.0;

    fn new(entities: &[Entity]) -> Footprints {
        let mut f = Footprints { cells: HashMap::new(), boxes: Vec::new() };
        for e in entities.iter().filter(|e| matches!(e.kind, EntityKind::Building | EntityKind::Depot)) {
            let (x0, y0, x1, y1) = e.shape.local_footprint_mm(e.status);
            let yaw = (f64::from(e.yaw_mdeg) / 1000.0).to_radians();
            let k = f.boxes.len();
            f.boxes.push(Footprint {
                x: e.pos.x_mm as f64,
                y: e.pos.y_mm as f64,
                cos: yaw.cos(),
                sin: yaw.sin(),
                u0: x0 as f64 - Self::CLEARANCE_MM,
                u1: x1 as f64 + Self::CLEARANCE_MM,
                v0: y0 as f64 - Self::CLEARANCE_MM,
                v1: y1 as f64 + Self::CLEARANCE_MM,
            });
            let r = e.bounding_radius_mm() + 1_000;
            let cell = Self::CELL_MM;
            for cx in (e.pos.x_mm - r).div_euclid(cell)..=(e.pos.x_mm + r).div_euclid(cell) {
                for cy in (e.pos.y_mm - r).div_euclid(cell)..=(e.pos.y_mm + r).div_euclid(cell) {
                    f.cells.entry((cx, cy)).or_default().push(k);
                }
            }
        }
        f
    }

    fn covers(&self, x: i64, y: i64) -> bool {
        let key = (x.div_euclid(Self::CELL_MM), y.div_euclid(Self::CELL_MM));
        let Some(list) = self.cells.get(&key) else { return false };
        list.iter().any(|&k| {
            let f = &self.boxes[k];
            let (dx, dy) = (x as f64 - f.x, y as f64 - f.y);
            let u = dx * f.cos + dy * f.sin;
            let v = -dx * f.sin + dy * f.cos;
            u >= f.u0 && u <= f.u1 && v >= f.v0 && v <= f.v1
        })
    }
}

/// The trees of a scene: mapped trees first (nearest the middle first), then the placed ones
/// (nearest first), at most [`MAX_TREES`]; returns them with the number of mapped ones. Without
/// `illustrative` only the mapped trees are kept.
fn place_trees(
    l: &MapLayers,
    g: &Grid,
    origin: PointMm,
    entities: &[Entity],
    p: &Painted,
    illustrative: bool,
) -> (Vec<TreeSite>, usize) {
    let rect = (g.west_mm(), g.south_mm(), g.east_mm(), g.north_mm());
    let on_patch = |x: i64, y: i64| (rect.0..=rect.2).contains(&x) && (rect.1..=rect.3).contains(&y);
    let d2 = |x: i64, y: i64| {
        let (dx, dy) = (i128::from(x - origin.x_mm), i128::from(y - origin.y_mm));
        dx * dx + dy * dy
    };
    let pick_rgba = |shape: usize, h: u64| {
        let palette: &[&'static str] = if TREE_SHAPES[shape].conifer { &CONIFER_RGBA } else { &BROADLEAF_RGBA };
        palette[(h % palette.len() as u64) as usize]
    };

    let mut mapped: Vec<TreeSite> = l
        .trees
        .iter()
        .filter(|t| on_patch(t.x_mm, t.y_mm))
        .map(|t| {
            let h = mix(0x6d61_7070_6564, t.x_mm, t.y_mm);
            // Street and park trees: mostly broadleaf, 9 or 12 m; one in ten a 10 m conifer.
            let shape = if h % 1000 < 100 { 5 } else { [1, 2][((h >> 10) % 2) as usize] };
            TreeSite {
                x_mm: t.x_mm,
                y_mm: t.y_mm,
                shape,
                rgba: pick_rgba(shape, h >> 20),
                mapped: true,
                sink_um: 0,
                trunk: false,
            }
        })
        .collect();
    mapped.sort_by_key(|t| (d2(t.x_mm, t.y_mm), t.x_mm, t.y_mm));
    mapped.truncate(MAX_TREES);

    let foot = Footprints::new(entities);
    let mut placed: Vec<(i128, u64, TreeSite)> = Vec::new();
    for (i, a) in l.areas.iter().enumerate().filter(|_| illustrative) {
        let Some(pl) = planting(a.class) else { continue };
        let b = bbox(&a.outer);
        let (w, s, e, n) = (b.0.max(rect.0), b.1.max(rect.1), b.2.min(rect.2), b.3.min(rect.3));
        if w > e || s > n {
            continue;
        }
        let seed = hash_id(&a.id);
        let sp = pl.spacing_mm;
        for cj in s.div_euclid(sp)..=n.div_euclid(sp) {
            for ci in w.div_euclid(sp)..=e.div_euclid(sp) {
                let h = mix(seed, ci, cj);
                if h % 1000 >= pl.fill {
                    continue;
                }
                // Jittered inside the middle 80 % of the lattice cell.
                let x = ci * sp + sp / 10 + ((h >> 10) % 800) as i64 * sp / 1000;
                let y = cj * sp + sp / 10 + ((h >> 20) % 800) as i64 * sp / 1000;
                if !on_patch(x, y) {
                    continue;
                }
                let Some(t) = p.raster.index_at(PointMm::new(x, y)) else { continue };
                if p.area_of[t] != i as u32 || p.blocked[t] || foot.covers(x, y) {
                    continue;
                }
                let conifer = (h >> 30) % 1000 < pl.conifer;
                let models = if conifer { pl.conifers } else { pl.broad };
                let shape = models[((h >> 40) % models.len() as u64) as usize];
                placed.push((
                    d2(x, y),
                    h,
                    TreeSite {
                        x_mm: x,
                        y_mm: y,
                        shape,
                        rgba: pick_rgba(shape, h >> 50),
                        mapped: false,
                        sink_um: TREE_SHAPES[shape].height_um * pl.sink / 1000,
                        trunk: false,
                    },
                ));
            }
        }
    }
    placed.sort_by_key(|p| (p.0, p.1, p.2.x_mm, p.2.y_mm));
    placed.truncate(MAX_TREES - mapped.len());

    let n_mapped = mapped.len();
    let mut trees = mapped;
    trees.extend(placed.into_iter().map(|(_, _, t)| t));
    // A brown trunk for the nearest trees inside the detail radius.
    let detail = i128::from(crate::models::DETAIL_RADIUS_UM / 1000);
    let mut order: Vec<usize> = (0..trees.len()).collect();
    order.sort_by_key(|&k| (d2(trees[k].x_mm, trees[k].y_mm), k));
    for k in order.into_iter().take(MAX_TRUNKS) {
        if d2(trees[k].x_mm, trees[k].y_mm) <= detail * detail {
            trees[k].trunk = true;
        }
    }
    (trees, n_mapped)
}

// ---------------------------------------------------------------------------------------------
// Tree models
// ---------------------------------------------------------------------------------------------

/// cos and sin of 0, 60, ..., 300 degrees, per mille (rounded), and of the same turned by 30.
const HEX: [(i64, i64); 6] = [(1000, 0), (500, 866), (-500, 866), (-1000, 0), (-500, -866), (500, -866)];
const HEX_TURNED: [(i64, i64); 6] = [(866, 500), (0, 1000), (-866, 500), (-866, -500), (0, -1000), (866, -500)];

/// `v * num / den`, truncated (exact integers).
fn part(v: i64, num: i64, den: i64) -> i64 {
    v * num / den
}

/// Mesh builder: vertices in micrometres, faces counter-clockwise seen from outside.
#[derive(Default)]
struct MeshText {
    verts: Vec<[i64; 3]>,
    faces: Vec<[usize; 3]>,
}

impl MeshText {
    fn v(&mut self, p: [i64; 3]) -> usize {
        self.verts.push(p);
        self.verts.len() - 1
    }
    /// A ring of six vertices at height `z`, radius `r`.
    fn ring(&mut self, z: i64, r: i64, turned: bool) -> [usize; 6] {
        let table = if turned { &HEX_TURNED } else { &HEX };
        let mut out = [0; 6];
        for (k, (c, s)) in table.iter().enumerate() {
            out[k] = self.v([part(r, *c, 1000), part(r, *s, 1000), z]);
        }
        out
    }
    /// A square prism of half width `t` from `z0` to `z1`, closed.
    fn prism(&mut self, t: i64, z0: i64, z1: i64) {
        let corners = [(t, t), (-t, t), (-t, -t), (t, -t)];
        let lo: Vec<usize> = corners.iter().map(|(x, y)| self.v([*x, *y, z0])).collect();
        let hi: Vec<usize> = corners.iter().map(|(x, y)| self.v([*x, *y, z1])).collect();
        for k in 0..4 {
            let j = (k + 1) % 4;
            self.faces.push([lo[k], lo[j], hi[j]]);
            self.faces.push([lo[k], hi[j], hi[k]]);
        }
        self.faces.push([lo[0], lo[2], lo[1]]);
        self.faces.push([lo[0], lo[3], lo[2]]);
        self.faces.push([hi[0], hi[1], hi[2]]);
        self.faces.push([hi[0], hi[2], hi[3]]);
    }
    /// A closed cone: a flat base ring at `z` with radius `r` and an apex at `top`.
    fn cone(&mut self, z: i64, r: i64, top: i64, turned: bool) {
        let c = self.v([0, 0, z]);
        let ring = self.ring(z, r, turned);
        let apex = self.v([0, 0, top]);
        for k in 0..6 {
            let j = (k + 1) % 6;
            self.faces.push([c, ring[j], ring[k]]);
            self.faces.push([ring[k], ring[j], apex]);
        }
    }
    fn text(&self, name: &str) -> String {
        let m = crate::mjcf::m;
        let verts: Vec<String> = self.verts.iter().map(|p| format!("{} {} {}", m(p[0]), m(p[1]), m(p[2]))).collect();
        let faces: Vec<String> = self.faces.iter().map(|f| format!("{} {} {}", f[0], f[1], f[2])).collect();
        format!("<mesh name=\"{name}\" vertex=\"{}\" face=\"{}\"/>", verts.join(" "), faces.join(" "))
    }
}

/// Name of the `<mesh>` asset of a tree model.
pub(crate) fn tree_mesh_name(shape: usize) -> String {
    format!("tree:{}", TREE_SHAPES[shape].name)
}

/// The `<mesh>` asset of a tree model: a thin trunk and a low-poly crown, base at the origin.
pub(crate) fn tree_mesh(shape: usize) -> String {
    let s = TREE_SHAPES[shape];
    let h = s.height_um;
    let mut mesh = MeshText::default();
    if s.conifer {
        mesh.prism((h / 70).max(90_000), 0, part(h, 22, 100));
        // Two stacked tiers.
        mesh.cone(part(h, 14, 100), part(h, 27, 100), part(h, 70, 100), false);
        mesh.cone(part(h, 42, 100), part(h, 19, 100), h, true);
    } else {
        mesh.prism((h / 50).max(100_000), 0, part(h, 42, 100));
        // A faceted ball: a bottom point, two staggered rings of six and a top point.
        let bottom = mesh.v([0, 0, part(h, 30, 100)]);
        let a = mesh.ring(part(h, 48, 100), part(h, 36, 100), false);
        let b = mesh.ring(part(h, 76, 100), part(h, 29, 100), true);
        let top = mesh.v([0, 0, h]);
        for k in 0..6 {
            let j = (k + 1) % 6;
            mesh.faces.push([bottom, a[j], a[k]]);
            mesh.faces.push([a[k], a[j], b[k]]);
            mesh.faces.push([b[k], a[j], b[j]]);
            mesh.faces.push([b[k], b[j], top]);
        }
    }
    mesh.text(&tree_mesh_name(shape))
}

/// Half width and height of the brown trunk drawn for a near tree, micrometres.
pub(crate) fn trunk_box(shape: usize) -> (i64, i64) {
    let s = TREE_SHAPES[shape];
    let h = s.height_um;
    if s.conifer {
        ((h / 70).max(90_000) * 12 / 10, part(h, 22, 100))
    } else {
        ((h / 50).max(100_000) * 12 / 10, part(h, 42, 100))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gor_core::terrain::SampleIx;

    fn grid(cols: u32, rows: u32) -> Grid {
        Grid {
            origin: SampleIx { i: 0, j: 0 },
            cols,
            rows,
            cell_mm: 30_000,
            z_min_mm: 0,
            z_max_mm: 1_000_000,
            z_quantum_mm: 100,
            heights_q: vec![500; (cols * rows) as usize],
        }
    }

    fn square(x0: i64, y0: i64, side: i64) -> Vec<PointMm> {
        vec![PointMm::new(x0, y0), PointMm::new(x0 + side, y0), PointMm::new(x0 + side, y0 + side), PointMm::new(x0, y0 + side)]
    }

    #[test]
    fn texture_size_is_about_one_and_a_half_metres_and_bounded() {
        // 10 cells of 30 m: 300 m at 1.5 m.
        assert_eq!(texture_size(&grid(11, 11)), (200, 200));
        // 103 cells: 3090 m, capped at 2048 (1.51 m per texel).
        assert_eq!(texture_size(&grid(104, 104)), (2048, 2048));
        assert_eq!(texture_size(&grid(2, 2)), (20, 20));
    }

    fn photo_px(px_mm: i64, side: u32) -> SceneImagery {
        SceneImagery {
            bounds: RectMm { min: PointMm::new(0, 0), max: PointMm::new(px_mm * i64::from(side), px_mm * i64::from(side)) },
            width_px: side,
            height_px: side,
            rgb: vec![0; (side * side * 3) as usize],
        }
    }

    #[test]
    fn the_photo_texture_has_a_texel_no_larger_than_a_pixel_up_to_4096() {
        // 3090 m of terrain.
        let g = grid(104, 104);
        assert_eq!(photo_texture_size(&g, &photo_px(10_000, 4)), texture_size(&g), "a 10 m photo: the 1.5 m painting size");
        assert_eq!(photo_texture_size(&g, &photo_px(1_000, 4)), (3090, 3090), "1 m: one texel per pixel");
        assert_eq!(photo_texture_size(&g, &photo_px(250, 4)), (MAX_PHOTO_TEXTURE_SIDE, MAX_PHOTO_TEXTURE_SIDE), "0.25 m: the best that fits");
        // 300 m at 0.5 m.
        assert_eq!(photo_texture_size(&grid(11, 11), &photo_px(500, 4)), (600, 600));
    }

    #[test]
    fn base64_rgb_reads_like_the_byte_array() {
        assert_eq!(decode_base64("AAEC/f7/").unwrap(), vec![0, 1, 2, 253, 254, 255]);
        assert_eq!(decode_base64("TWFu").unwrap(), b"Man");
        assert_eq!(decode_base64("TWE=").unwrap(), b"Ma");
        assert_eq!(decode_base64("TQ==").unwrap(), b"M");
        assert!(decode_base64("T").is_none() && decode_base64("T$==").is_none());
        let a: SceneImagery = serde_json::from_str(r#"{"bounds":{"min":{"x_mm":0,"y_mm":0},"max":{"x_mm":10,"y_mm":10}},"width_px":1,"height_px":2,"rgb":[1,2,3,4,5,6]}"#).unwrap();
        let b: SceneImagery = serde_json::from_str(r#"{"bounds":{"min":{"x_mm":0,"y_mm":0},"max":{"x_mm":10,"y_mm":10}},"width_px":1,"height_px":2,"rgb":"AQIDBAUG"}"#).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn a_roof_colour_is_the_median_under_the_footprint() {
        // 1 m pixels, 20 x 20: dark everywhere, a 10 x 10 red block in the middle with one white
        // pixel inside it (the median ignores it).
        let mut p = photo_px(1_000, 20);
        for r in 0..20usize {
            for c in 0..20usize {
                let px = if (5..15).contains(&r) && (5..15).contains(&c) { [210, 20, 25] } else { [30, 30, 30] };
                p.rgb[(r * 20 + c) * 3..(r * 20 + c) * 3 + 3].copy_from_slice(&px);
            }
        }
        p.rgb[(9 * 20 + 9) * 3..(9 * 20 + 9) * 3 + 3].copy_from_slice(&[255, 255, 255]);
        let centre = PointMm::new(10_000, 10_000);
        assert_eq!(p.roof_colour(centre, 0, (-4_000, -4_000, 4_000, 4_000)), Some([210, 20, 25]));
        assert_eq!(p.roof_colour(centre, 45_000, (-4_000, -3_000, 4_000, 3_000)), Some([210, 20, 25]), "turned");
        assert_eq!(p.roof_colour(centre, 0, (-500, -500, 500, 900)), None, "1.4 square metres: under two pixels");
    }

    #[test]
    fn holes_stay_open_and_later_classes_cover_earlier_ones() {
        let g = grid(11, 11);
        let l = MapLayers {
            areas: vec![
                LayerArea { id: "w2".into(), class: AreaClass::Water, name: String::new(), outer: square(120_000, 120_000, 60_000), holes: vec![] },
                LayerArea {
                    id: "w1".into(),
                    class: AreaClass::Forest,
                    name: String::new(),
                    outer: square(0, 0, 300_000),
                    holes: vec![square(30_000, 30_000, 30_000)],
                },
            ],
            lines: vec![LayerLine {
                id: "w3".into(),
                class: LineClass::Primary,
                name: String::new(),
                points: vec![PointMm::new(0, 240_000), PointMm::new(300_000, 240_000)],
                width_mm: 12_000,
            }],
            trees: vec![],
        };
        let p = paint(&l, &g, None, true);
        let at = |x: i64, y: i64| p.area_of[p.raster.index_at(PointMm::new(x, y)).unwrap()];
        assert_eq!(at(150_000, 150_000), 0, "water (index 0) over the forest");
        assert_eq!(at(45_000, 45_000), u32::MAX, "the hole is open");
        assert_eq!(at(250_000, 100_000), 1, "forest");
        let i = p.raster.index_at(PointMm::new(150_000, 240_000)).unwrap();
        assert!(p.blocked[i], "the road blocks trees");
        let rgb = |i: usize| [p.cover.rgb[3 * i], p.cover.rgb[3 * i + 1], p.cover.rgb[3 * i + 2]];
        let road = rgb(i);
        assert!(road[0].abs_diff(road[2]) < 12 && road[0] > 60 && road[0] < 120, "grey asphalt: {road:?}");
        let water = rgb(p.raster.index_at(PointMm::new(150_000, 150_000)).unwrap());
        assert!(water[2] > water[0] + 40, "blue water: {water:?}");
        let wood = rgb(p.raster.index_at(PointMm::new(250_000, 100_000)).unwrap());
        assert!(wood[1] > wood[0] && wood[1] > wood[2], "green wood: {wood:?}");
    }

    #[test]
    fn tree_meshes_are_closed_and_consistently_oriented() {
        for shape in 0..TREE_SHAPES.len() {
            let text = tree_mesh(shape);
            assert!(text.starts_with(&format!("<mesh name=\"{}\"", tree_mesh_name(shape))));
            // Every directed edge is used exactly once and its reverse is present too: closed parts,
            // consistently oriented.
            let faces: Vec<usize> = text
                .split("face=\"")
                .nth(1)
                .unwrap()
                .trim_end_matches("\"/>")
                .split(' ')
                .map(|v| v.parse().unwrap())
                .collect();
            let mut edges = std::collections::BTreeMap::new();
            for f in faces.chunks(3) {
                for k in 0..3 {
                    *edges.entry((f[k], f[(k + 1) % 3])).or_insert(0) += 1;
                }
            }
            for ((a, b), n) in &edges {
                assert_eq!(*n, 1, "shape {shape}: edge {a}->{b} used {n} times");
                assert!(edges.contains_key(&(*b, *a)), "shape {shape}: edge {a}->{b} has no twin");
            }
        }
    }
}
