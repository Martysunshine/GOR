//! The map layers of a real-terrain pack on the 2D canvas: land cover, water, the road and rail
//! network and power lines (OpenStreetMap), drawn above the shaded relief and beneath every
//! object of the exercise.
//!
//! * **Once per world**: every area is triangulated (earcut, holes kept open, through
//!   [`gor_atlas::triangulate_polygon`]) and every item gets its bounding box. The result is
//!   cached per canvas in egui's memory and rebuilt only when the world's layers are another
//!   `Arc` (an edited world shares its base's layers, so editing never rebuilds it).
//! * **Every frame**: only what touches the visible rectangle is drawn; areas smaller than about a
//!   point are skipped, and minor road classes drop out as the map zooms out. Each area is one
//!   mesh whose triangles share their vertices (a mesh is not feathered, so no seam shows between
//!   triangles); lines are culled and decimated like the road ([`crate::canvas2d`]).
//! * **Over the satellite photograph** the photo is the ground: land cover is not drawn (its toggle
//!   stays, off by default), water is not filled, waterways, roads and rail are thin
//!   semi-transparent lines. The photograph is a pyramid of tiles of at most
//!   [`PHOTO_TILE_SIDE`] (full resolution when zoomed in, a matching coarser level zoomed out).
//!
//! Painter order: land cover (forest dark green, parks and grass light green, farmland pale
//! yellow-green, residential light grey, industrial and commercial lilac-grey, cemetery, wetland,
//! sand), water areas and waterways in blue, roads by class at their mapped width with a grey
//! casing, rail dashed, then power lines thin and dark; the pylons and poles are objects and are
//! drawn on top by the canvas.
//!
//! The toggles ("Land cover", "Water", "Roads & rail", "Power lines") and a small legend are added
//! to the layer panel by [`map_layer_panel`], only for a world that has layers.

use crate::canvas2d::{Draw, visible_runs};
use crate::theme;
use crate::view::ViewState;
use egui::{Color32, Mesh, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};
use gor_core::geom::PointMm;
use gor_core::layers::{AreaClass, LineClass, MapLayers};
use gor_core::world::World;
use std::sync::Arc;

/// Names of the toggles (also their accessible names).
pub const LAND_COVER_LABEL: &str = "Land cover";
pub const WATER_LABEL: &str = "Water";
pub const ROADS_RAIL_LABEL: &str = "Roads & rail";
pub const POWER_LINES_LABEL: &str = "Power lines";
/// Title of the legend.
pub const LEGEND_LABEL: &str = "Map legend";
/// What the legend says about the 3D trees.
pub const TREES_NOTE: &str =
    "3D: mapped trees stand where they are mapped; on the Map ground, trees inside woods and parks are placed for illustration.";

/// Opacity of a land-cover fill, so the relief shading still shows through a little.
const COVER_ALPHA: f32 = 0.80;
/// Opacity of land cover and water over the satellite photograph: a tint, the photo shows.
const PHOTO_COVER_ALPHA: f32 = 0.28;
/// Name of the satellite toggle (also its accessible name).
pub const SATELLITE_LABEL: &str = "Satellite";
/// Shown under the map toggles of a pack with layers but no imagery.
pub const NO_IMAGERY_NOTE: &str = "No satellite imagery in this pack.";
/// An area whose bounding box is smaller than this on screen (points, both sides) is skipped.
const TINY_PT: f32 = 0.8;

/// What [`draw_map_layers`] drew, for tests and the performance note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayerDrawStats {
    /// Areas drawn (land cover and water).
    pub areas: usize,
    /// Areas skipped because they are off screen.
    pub areas_culled: usize,
    /// Areas skipped because they are smaller than a point at this zoom.
    pub areas_tiny: usize,
    /// Triangles drawn.
    pub triangles: usize,
    /// Meshes the areas were drawn as: one per area, its triangles sharing their vertices (no
    /// anti-aliasing seam between them).
    pub meshes: usize,
    /// Lines drawn (waterways, roads, rail, power lines).
    pub lines: usize,
    /// Lines skipped because they are off screen.
    pub lines_culled: usize,
    /// Lines skipped because their class is too minor for this zoom.
    pub lines_minor: usize,
}

// ---------------------------------------------------------------------------------------------
// Colours
// ---------------------------------------------------------------------------------------------

/// Fill colour of a land-cover class (opaque; drawn at [`COVER_ALPHA`]).
pub fn area_color(class: AreaClass) -> Color32 {
    match class {
        AreaClass::Forest => Color32::from_rgb(0x2f, 0x5e, 0x2c),
        AreaClass::Scrub => Color32::from_rgb(0x6a, 0x8a, 0x48),
        AreaClass::Grass => Color32::from_rgb(0x9c, 0xc8, 0x74),
        AreaClass::Park => Color32::from_rgb(0x88, 0xbf, 0x6a),
        AreaClass::Farmland => Color32::from_rgb(0xdc, 0xe2, 0x9c),
        AreaClass::Orchard => Color32::from_rgb(0xae, 0xd2, 0x84),
        AreaClass::Wetland => Color32::from_rgb(0x9e, 0xc2, 0xb2),
        AreaClass::Water => Color32::from_rgb(0x6f, 0xa8, 0xdc),
        AreaClass::Residential => Color32::from_rgb(0xc9, 0xc9, 0xc6),
        AreaClass::Industrial => Color32::from_rgb(0xbe, 0xb0, 0xc8),
        AreaClass::Commercial => Color32::from_rgb(0xcd, 0xb6, 0xc6),
        AreaClass::Cemetery => Color32::from_rgb(0xa8, 0xc8, 0xa8),
        AreaClass::Sand => Color32::from_rgb(0xe8, 0xdc, 0xb0),
        AreaClass::Railway => Color32::from_rgb(0xb6, 0xae, 0xae),
    }
}

/// Outline of water areas and the colour of waterways.
pub const WATER_EDGE: Color32 = Color32::from_rgb(0x4a, 0x82, 0xba);
/// Road casing (grey) and fills (white; pale amber for the main roads).
pub const ROAD_CASING: Color32 = Color32::from_rgb(0x7c, 0x7c, 0x80);
pub const ROAD_FILL: Color32 = Color32::from_rgb(0xfa, 0xfa, 0xf8);
pub const MAIN_ROAD_FILL: Color32 = Color32::from_rgb(0xfb, 0xe6, 0xb2);
pub const TRACK_FILL: Color32 = Color32::from_rgb(0xd8, 0xc4, 0x9c);
/// Railway: a dark line with white dashes; tram lines thin and dark.
pub const RAIL_DARK: Color32 = Color32::from_rgb(0x4e, 0x4e, 0x56);
pub const TRAM: Color32 = Color32::from_rgb(0x6a, 0x58, 0x6c);

/// Over the photograph: waterways, roads (main, minor, tracks and paths) and rail as thin
/// semi-transparent lines.
pub const PHOTO_WATER_LINE: Color32 = Color32::from_rgba_unmultiplied_const(0x7c, 0xc0, 0xff, 150);
pub const PHOTO_MAIN_ROAD: Color32 = Color32::from_rgba_unmultiplied_const(0xff, 0xdc, 0x8c, 150);
pub const PHOTO_ROAD: Color32 = Color32::from_rgba_unmultiplied_const(0xff, 0xff, 0xff, 110);
pub const PHOTO_TRACK: Color32 = Color32::from_rgba_unmultiplied_const(0xf0, 0xdc, 0xb4, 90);
pub const PHOTO_RAIL: Color32 = Color32::from_rgba_unmultiplied_const(0x30, 0x30, 0x38, 150);

/// Painter order of the land-cover classes: later covers earlier (the 3D texture uses the same).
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

/// Which pass draws a line class.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LinePass {
    Water,
    Road,
    Rail,
    Power,
}

fn pass_of(c: LineClass) -> LinePass {
    match c {
        LineClass::River | LineClass::Stream | LineClass::Canal => LinePass::Water,
        LineClass::Railway | LineClass::Tram => LinePass::Rail,
        LineClass::PowerLine | LineClass::MinorPowerLine => LinePass::Power,
        _ => LinePass::Road,
    }
}

/// Importance of a road class: drawn in this order, minor first.
fn road_rank(c: LineClass) -> u8 {
    match c {
        LineClass::Path => 0,
        LineClass::Track => 1,
        LineClass::Service => 2,
        LineClass::Residential => 3,
        LineClass::Tertiary => 4,
        LineClass::Secondary => 5,
        LineClass::Primary => 6,
        LineClass::Trunk => 7,
        LineClass::Motorway => 8,
        _ => 9,
    }
}

/// Zoom (metres per point) above which a line class is left out, and its least width in points.
fn line_style(c: LineClass) -> (f64, f32) {
    match c {
        LineClass::Path => (2.5, 0.8),
        LineClass::Track => (6.0, 1.0),
        LineClass::Service => (6.0, 1.0),
        LineClass::Residential => (14.0, 1.2),
        LineClass::Tertiary => (30.0, 1.5),
        LineClass::Secondary => (60.0, 1.8),
        LineClass::Primary | LineClass::Trunk | LineClass::Motorway => (f64::INFINITY, 2.2),
        LineClass::Railway => (60.0, 1.6),
        LineClass::Tram => (8.0, 1.0),
        LineClass::River | LineClass::Canal => (f64::INFINITY, 1.5),
        LineClass::Stream => (12.0, 0.9),
        LineClass::PowerLine => (60.0, 1.1),
        LineClass::MinorPowerLine => (8.0, 0.8),
    }
}

// ---------------------------------------------------------------------------------------------
// Geometry, once per world
// ---------------------------------------------------------------------------------------------

struct AreaShape {
    class: AreaClass,
    /// `[west, south, east, north]`, metres.
    bbox: [f64; 4],
    /// Vertices in metres and triangles (three indices each).
    verts: Vec<[f64; 2]>,
    tris: Vec<u32>,
}

struct LineShape {
    class: LineClass,
    bbox: [f64; 4],
    width_m: f64,
    points: Vec<PointMm>,
}

/// The triangulated, sorted map layers of one world.
pub struct LayerGeometry {
    source: Arc<MapLayers>,
    /// Land cover then water, each in painter order.
    areas: Vec<AreaShape>,
    /// Waterways, roads (minor first), rail, power lines.
    lines: Vec<LineShape>,
    /// Areas that could not be triangulated (drawn as nothing).
    pub failed: usize,
}

fn m(v: i64) -> f64 {
    v as f64 / 1_000.0
}

fn bbox_m(points: &[PointMm]) -> [f64; 4] {
    points.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, p| {
        [b[0].min(m(p.x_mm)), b[1].min(m(p.y_mm)), b[2].max(m(p.x_mm)), b[3].max(m(p.y_mm))]
    })
}

impl LayerGeometry {
    /// Triangulate and sort the layers of a world.
    pub fn build(layers: &Arc<MapLayers>) -> LayerGeometry {
        let mut areas = Vec::with_capacity(layers.areas.len());
        let mut failed = 0;
        let mut order: Vec<usize> = (0..layers.areas.len()).collect();
        order.sort_by(|&a, &b| {
            let (x, y) = (&layers.areas[a], &layers.areas[b]);
            (area_order(x.class), &x.id).cmp(&(area_order(y.class), &y.id))
        });
        for i in order {
            let a = &layers.areas[i];
            let mut flat = Vec::with_capacity(2 * (a.outer.len() + a.holes.iter().map(Vec::len).sum::<usize>()));
            let mut holes = Vec::with_capacity(a.holes.len());
            for p in &a.outer {
                flat.extend([m(p.x_mm), m(p.y_mm)]);
            }
            for h in &a.holes {
                holes.push(flat.len() / 2);
                for p in h {
                    flat.extend([m(p.x_mm), m(p.y_mm)]);
                }
            }
            // Triangulate in coordinates relative to the first vertex (better conditioned).
            let (ox, oy) = (flat[0], flat[1]);
            let pairs = flat.as_chunks::<2>().0;
            let local: Vec<f64> = pairs.iter().flat_map(|c| [c[0] - ox, c[1] - oy]).collect();
            match gor_atlas::triangulate_polygon(&local, &holes) {
                Ok(tris) if !tris.is_empty() && u32::try_from(flat.len() / 2).is_ok() => areas.push(AreaShape {
                    class: a.class,
                    bbox: bbox_m(&a.outer),
                    verts: pairs.to_vec(),
                    tris: tris.into_iter().map(|t| t as u32).collect(),
                }),
                _ => failed += 1,
            }
        }
        let mut lines: Vec<LineShape> = layers
            .lines
            .iter()
            .map(|l| LineShape { class: l.class, bbox: bbox_m(&l.points), width_m: l.width_mm as f64 / 1_000.0, points: l.points.clone() })
            .collect();
        let pass_rank = |c: LineClass| match pass_of(c) {
            LinePass::Water => 0,
            LinePass::Road => 1,
            LinePass::Rail => 2,
            LinePass::Power => 3,
        };
        lines.sort_by_key(|l| (pass_rank(l.class), road_rank(l.class), l.class));
        LayerGeometry { source: layers.clone(), areas, lines, failed }
    }

    /// Whether this geometry was built from exactly these layers.
    pub fn is_for(&self, layers: &Arc<MapLayers>) -> bool {
        Arc::ptr_eq(&self.source, layers)
    }

    /// Whether the layers carry power lines (the canvas then draws them instead of joining the
    /// towers by guesswork).
    pub fn has_power_lines(&self) -> bool {
        self.lines.iter().any(|l| pass_of(l.class) == LinePass::Power)
    }

    /// Number of triangles over all areas.
    pub fn triangle_count(&self) -> usize {
        self.areas.iter().map(|a| a.tris.len() / 3).sum()
    }
}

/// The geometry of a world's layers, built on first use and kept in egui's memory under `id`
/// (one slot per canvas) until the world's layers change.
pub(crate) fn geometry_for(ctx: &egui::Context, id: egui::Id, layers: &Arc<MapLayers>) -> Arc<LayerGeometry> {
    let key = id.with("gor.map_layers.geometry");
    if let Some(g) = ctx.data(|d| d.get_temp::<Arc<LayerGeometry>>(key))
        && g.is_for(layers)
    {
        return g;
    }
    let g = Arc::new(LayerGeometry::build(layers));
    ctx.data_mut(|d| d.insert_temp(key, g.clone()));
    g
}

// ---------------------------------------------------------------------------------------------
// Drawing, every frame
// ---------------------------------------------------------------------------------------------

/// Which parts to draw.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Show {
    /// The satellite photograph is under the layers: it is the ground. Land cover (when asked
    /// for) is a faint tint, water is not filled, waterways, roads and rail are thin
    /// semi-transparent lines.
    pub over_photo: bool,
    pub land_cover: bool,
    pub water: bool,
    pub roads_rail: bool,
    pub power_lines: bool,
}

fn overlaps(b: &[f64; 4], d: &Draw<'_>, margin_m: f64) -> bool {
    b[2] + margin_m >= d.vmin[0] && b[0] - margin_m <= d.vmax[0] && b[3] + margin_m >= d.vmin[1] && b[1] - margin_m <= d.vmax[1]
}

fn with_alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0).round() as u8)
}

/// One area as one mesh: its vertices once, its triangles indexing them, so neighbouring
/// triangles share their edge exactly. A mesh is not feathered (no anti-aliasing fringe), so no
/// seam shows between the triangles at any zoom. `to_screen` maps metres to points.
pub(crate) fn area_mesh(verts: &[[f64; 2]], tris: &[u32], color: Color32, to_screen: impl Fn(f64, f64) -> egui::Pos2) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(verts.len());
    mesh.reserve_triangles(tris.len() / 3);
    for v in verts {
        mesh.colored_vertex(to_screen(v[0], v[1]), color);
    }
    for t in tris.as_chunks::<3>().0 {
        mesh.add_triangle(t[0], t[1], t[2]);
    }
    mesh
}

/// Fill the visible areas of one pass, one mesh per area.
fn fill_areas(d: &Draw<'_>, g: &LayerGeometry, water: bool, over_photo: bool, stats: &mut LayerDrawStats) {
    let mpp = d.cam.m_per_pt;
    let c = d.rect.center();
    let (cx, cy) = (d.cam.centre_m[0], d.cam.centre_m[1]);
    let to_screen = |x: f64, y: f64| pos2(c.x + ((x - cx) / mpp) as f32, c.y - ((y - cy) / mpp) as f32);
    let mut shapes: Vec<Shape> = Vec::new();
    let mut outlines: Vec<Shape> = Vec::new();
    for a in g.areas.iter().filter(|a| (a.class == AreaClass::Water) == water) {
        if !overlaps(&a.bbox, d, 0.0) {
            stats.areas_culled += 1;
            continue;
        }
        if (((a.bbox[2] - a.bbox[0]) / mpp) as f32) < TINY_PT && (((a.bbox[3] - a.bbox[1]) / mpp) as f32) < TINY_PT {
            stats.areas_tiny += 1;
            continue;
        }
        stats.areas += 1;
        stats.triangles += a.tris.len() / 3;
        let alpha = match (water, over_photo) {
            (_, true) => PHOTO_COVER_ALPHA,
            (true, false) => 0.9,
            (false, false) => COVER_ALPHA,
        };
        shapes.push(Shape::mesh(area_mesh(&a.verts, &a.tris, with_alpha(area_color(a.class), alpha), to_screen)));
        stats.meshes += 1;
        if water && mpp < 8.0 {
            let ring: Vec<egui::Pos2> = a.verts.iter().map(|v| d.pt(v[0], v[1])).collect();
            outlines.push(Shape::closed_line(ring, Stroke::new(1.0, WATER_EDGE)));
        }
    }
    d.painter.extend(shapes);
    d.painter.extend(outlines);
}

/// Draw the map layers of `g`; returns what was drawn.
pub(crate) fn draw_map_layers(d: &Draw<'_>, g: &LayerGeometry, show: Show) -> LayerDrawStats {
    let mut stats = LayerDrawStats::default();
    if show.land_cover {
        fill_areas(d, g, false, show.over_photo, &mut stats);
    }
    if show.water && !show.over_photo {
        fill_areas(d, g, true, false, &mut stats);
    }
    let mpp = d.cam.m_per_pt;
    // Per pass: the visible runs of every line that is drawn, with its screen width.
    let runs_of = |pass: LinePass, stats: &mut LayerDrawStats| {
        let mut out: Vec<(LineClass, f32, Vec<Vec<egui::Pos2>>)> = Vec::new();
        for l in g.lines.iter().filter(|l| pass_of(l.class) == pass) {
            let (max_mpp, least) = line_style(l.class);
            if mpp > max_mpp {
                stats.lines_minor += 1;
                continue;
            }
            if !overlaps(&l.bbox, d, l.width_m + d.margin(4.0)) {
                stats.lines_culled += 1;
                continue;
            }
            let runs = visible_runs(d, &l.points);
            if runs.is_empty() {
                stats.lines_culled += 1;
                continue;
            }
            stats.lines += 1;
            out.push((l.class, ((l.width_m / mpp) as f32).max(least), runs));
        }
        out
    };
    if show.water {
        for (class, w, runs) in runs_of(LinePass::Water, &mut stats) {
            let stroke = if show.over_photo {
                Stroke::new(line_style(class).1.min(1.6), PHOTO_WATER_LINE)
            } else {
                Stroke::new(w, area_color(AreaClass::Water))
            };
            for run in runs {
                d.painter.line(run, stroke);
            }
        }
    }
    if show.roads_rail && show.over_photo {
        // Over the photograph: thin semi-transparent centre lines, the photo shows the road.
        for (class, _, runs) in runs_of(LinePass::Road, &mut stats) {
            let color = match class {
                LineClass::Primary | LineClass::Trunk | LineClass::Motorway => PHOTO_MAIN_ROAD,
                LineClass::Track | LineClass::Path => PHOTO_TRACK,
                _ => PHOTO_ROAD,
            };
            let width = line_style(class).1.min(1.6);
            for run in runs {
                d.painter.line(run, Stroke::new(width, color));
            }
        }
        for (_, _, runs) in runs_of(LinePass::Rail, &mut stats) {
            for run in runs {
                d.painter.line(run, Stroke::new(1.2, PHOTO_RAIL));
            }
        }
    } else if show.roads_rail {
        let roads = runs_of(LinePass::Road, &mut stats);
        // Casings first (only where a road is wide enough to show one), then the fills.
        for (_, w, runs) in &roads {
            if *w >= 2.0 {
                for run in runs {
                    d.painter.line(run.clone(), Stroke::new(w + 2.4, ROAD_CASING));
                }
            }
        }
        for (class, w, runs) in roads {
            let fill = match class {
                LineClass::Primary | LineClass::Trunk | LineClass::Motorway => MAIN_ROAD_FILL,
                LineClass::Track | LineClass::Path => TRACK_FILL,
                _ => ROAD_FILL,
            };
            for run in runs {
                d.painter.line(run, Stroke::new(w, fill));
            }
        }
        let mut dashes = Vec::new();
        for (class, w, runs) in runs_of(LinePass::Rail, &mut stats) {
            for run in runs {
                if class == LineClass::Tram {
                    d.painter.line(run, Stroke::new(w.min(2.5), TRAM));
                } else {
                    let w = w.clamp(2.2, 7.0);
                    d.painter.line(run.clone(), Stroke::new(w, RAIL_DARK));
                    Shape::dashed_line_many(&run, Stroke::new((w - 1.4).max(0.8), Color32::WHITE), 7.0, 7.0, &mut dashes);
                }
            }
        }
        d.painter.extend(dashes);
    }
    if show.power_lines {
        for (class, w, runs) in runs_of(LinePass::Power, &mut stats) {
            let core = if class == LineClass::PowerLine { 1.3f32.max(w.min(1.6)) } else { 0.9 };
            for run in runs {
                d.painter.line(run.clone(), Stroke::new(core + 1.8, Color32::from_white_alpha(100)));
                d.painter.line(run, Stroke::new(core, theme::POWER_LINE_CORE));
            }
        }
    }
    stats
}

// ---------------------------------------------------------------------------------------------
// Panel: toggles and legend
// ---------------------------------------------------------------------------------------------

/// The map-layer toggles and the legend, for a world with layers (nothing otherwise). Changes
/// only view state.
pub fn map_layer_panel(ui: &mut Ui, world: &World, view: &mut ViewState) {
    if world.layers.is_empty() && world.imagery.is_none() {
        return;
    }
    if !world.layers.is_empty() {
        ui.add_space(2.0);
        ui.label(RichText::new("Map (OpenStreetMap)").small().color(theme::TEXT_WEAK));
        // Over the photograph "Land cover" is its own toggle (off by default).
        let over_photo = world.imagery.is_some() && view.layers.satellite;
        for (name, flag) in view.layers.map_entries_mut(over_photo) {
            ui.checkbox(flag, name);
        }
    }
    // The photograph lies under the map layers, so its toggle comes below them.
    match &world.imagery {
        Some(img) => {
            ui.checkbox(&mut view.layers.satellite, SATELLITE_LABEL)
                .on_hover_text(format!("{} ({}, scene {}, {} % cloud)", img.meta.source, img.meta.acquired, img.meta.scene_id, img.meta.cloud_cover_pct));
            if view.layers.satellite {
                ui.label(RichText::new(img.meta.attribution()).small().color(theme::TEXT_WEAK));
            }
        }
        None => {
            ui.label(RichText::new(NO_IMAGERY_NOTE).small().color(theme::TEXT_WEAK));
        }
    }
    if !world.layers.is_empty() {
        egui::CollapsingHeader::new(LEGEND_LABEL).id_salt("gor.map_layers.legend").default_open(true).show(ui, legend);
    }
}

/// Largest side of one texture tile of the photograph, texels (well inside every GPU's limit; the
/// context's own `max_texture_side` lowers it further).
pub const PHOTO_TILE_SIDE: usize = 2048;

/// One texture of the photograph: the pixels `[x0, x1) x [y0, y1)` of its level (one pixel of
/// overlap on each side where there is one, so linear filtering joins the tiles without a seam),
/// drawn over its inner part `[ix0, ix1) x [iy0, iy1)` only.
#[derive(Clone)]
struct PhotoTile {
    tex: egui::TextureHandle,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    ix0: usize,
    iy0: usize,
    ix1: usize,
    iy1: usize,
}

/// One level of the photograph's pyramid: the image averaged down by `factor` (a power of two)
/// and cut into tiles.
#[derive(Clone)]
struct PhotoLevel {
    factor: usize,
    tiles: Vec<PhotoTile>,
}

/// The photograph's pyramid: level 0 at full resolution (a 4096-pixel photograph is nine tiles
/// of at most 2048), then halves down to a single tile. The canvas draws the coarsest level whose
/// pixels are still no larger than a screen pixel, so the full resolution shows when zoomed in
/// and a zoomed-out view does not shimmer (egui-wgpu has no mipmaps).
#[derive(Clone)]
pub(crate) struct PhotoPyramid {
    source: Arc<gor_core::imagery::Imagery>,
    levels: Vec<PhotoLevel>,
}

impl PhotoPyramid {
    /// Textures per level, finest first.
    #[cfg(test)]
    pub(crate) fn tiles_per_level(&self) -> Vec<usize> {
        self.levels.iter().map(|l| l.tiles.len()).collect()
    }
    /// The level drawn when `ratio` photo pixels fall on one screen pixel: the coarsest whose
    /// pixel is no larger than a screen pixel (the full resolution whenever zoomed in that far).
    fn level_for(&self, ratio: f64) -> &PhotoLevel {
        self.levels.iter().rev().find(|l| l.factor as f64 <= ratio).unwrap_or(&self.levels[0])
    }
    /// Largest texture side over all tiles.
    #[cfg(test)]
    pub(crate) fn largest_texture_side(&self) -> usize {
        self.levels.iter().flat_map(|l| &l.tiles).map(|t| t.tex.size()[0].max(t.tex.size()[1])).max().unwrap_or(0)
    }
}

/// Average an image down by two (a block cut by the edge averages what it has).
fn half_size(w: usize, h: usize, px: &[Color32]) -> (usize, usize, Vec<Color32>) {
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let mut out = Vec::with_capacity(hw * hh);
    for y in 0..hh {
        for x in 0..hw {
            let (mut sum, mut n) = ([0u32; 3], 0u32);
            for yy in 2 * y..(2 * y + 2).min(h) {
                for xx in 2 * x..(2 * x + 2).min(w) {
                    let c = px[yy * w + xx];
                    sum[0] += u32::from(c.r());
                    sum[1] += u32::from(c.g());
                    sum[2] += u32::from(c.b());
                    n += 1;
                }
            }
            let avg = |v: u32| ((v + n / 2) / n) as u8;
            out.push(Color32::from_rgb(avg(sum[0]), avg(sum[1]), avg(sum[2])));
        }
    }
    (hw, hh, out)
}

/// The world's photograph as a pyramid of tiled textures (linear filtering), uploaded on first use
/// and kept in egui's memory under `id` (one slot per canvas) until the world's imagery changes.
pub(crate) fn photo_pyramid(ctx: &egui::Context, id: egui::Id, img: &Arc<gor_core::imagery::Imagery>) -> PhotoPyramid {
    let key = id.with("gor.map_layers.photo");
    if let Some(p) = ctx.data(|d| d.get_temp::<PhotoPyramid>(key))
        && Arc::ptr_eq(&p.source, img)
    {
        return p;
    }
    let side = PHOTO_TILE_SIDE.min(ctx.input(|i| i.max_texture_side)).max(64);
    let inner = side - 2;
    let (mut w, mut h) = (img.width_px as usize, img.height_px as usize);
    let mut px: Vec<Color32> = (0..w * h)
        .map(|i| match img.rgb.get(3 * i..3 * i + 3) {
            Some(c) => Color32::from_rgb(c[0], c[1], c[2]),
            None => Color32::BLACK,
        })
        .collect();
    let mut levels = Vec::new();
    let mut factor = 1;
    loop {
        let mut tiles = Vec::new();
        for iy0 in (0..h).step_by(inner) {
            for ix0 in (0..w).step_by(inner) {
                let (ix1, iy1) = ((ix0 + inner).min(w), (iy0 + inner).min(h));
                let (x0, y0, x1, y1) = (ix0.saturating_sub(1), iy0.saturating_sub(1), (ix1 + 1).min(w), (iy1 + 1).min(h));
                let mut part = Vec::with_capacity((x1 - x0) * (y1 - y0));
                for y in y0..y1 {
                    part.extend_from_slice(&px[y * w + x0..y * w + x1]);
                }
                let name = format!("gor.satellite.{factor}.{ix0}.{iy0}");
                let tex = ctx.load_texture(name, egui::ColorImage::new([x1 - x0, y1 - y0], part), egui::TextureOptions::LINEAR);
                tiles.push(PhotoTile { tex, x0, y0, x1, y1, ix0, iy0, ix1, iy1 });
            }
        }
        levels.push(PhotoLevel { factor, tiles });
        if w.max(h) <= inner || levels.len() >= 12 {
            break;
        }
        (w, h, px) = half_size(w, h, &px);
        factor *= 2;
    }
    let p = PhotoPyramid { source: img.clone(), levels };
    ctx.data_mut(|d| d.insert_temp(key, p.clone()));
    p
}

/// Draw the photograph under everything of the map; returns whether it was drawn.
pub(crate) fn draw_photo(d: &Draw<'_>, ctx: &egui::Context, id: egui::Id, img: &Arc<gor_core::imagery::Imagery>) -> bool {
    let b = img.bounds;
    let bbox = [m(b.min.x_mm), m(b.min.y_mm), m(b.max.x_mm), m(b.max.y_mm)];
    if !overlaps(&bbox, d, 0.0) || img.width_px == 0 || img.height_px == 0 {
        return false;
    }
    let pyramid = photo_pyramid(ctx, id, img);
    // Metres per photo pixel and per screen pixel: the coarsest level no coarser than the screen.
    let (iw, ih) = (f64::from(img.width_px), f64::from(img.height_px));
    let (pw, ph) = ((bbox[2] - bbox[0]) / iw, (bbox[3] - bbox[1]) / ih);
    let screen_px_m = d.cam.m_per_pt / f64::from(ctx.pixels_per_point());
    let ratio = screen_px_m / pw.min(ph);
    let level = pyramid.level_for(ratio);
    // A level pixel is `factor` photo pixels; the last one may stand for a block cut by the edge,
    // so positions are clamped to the photograph.
    let f = level.factor as f64;
    let px_x = |lx: usize| (lx as f64 * f).min(iw);
    let px_y = |ly: usize| (ly as f64 * f).min(ih);
    for t in &level.tiles {
        let (ax, bx) = (px_x(t.ix0), px_x(t.ix1));
        let (ay, by) = (px_y(t.iy0), px_y(t.iy1));
        let tile_box = [bbox[0] + ax * pw, bbox[3] - by * ph, bbox[0] + bx * pw, bbox[3] - ay * ph];
        if !overlaps(&tile_box, d, 0.0) {
            continue;
        }
        let r = egui::Rect::from_two_pos(d.pt(tile_box[0], tile_box[3]), d.pt(tile_box[2], tile_box[1]));
        let (tw, th) = ((t.x1 - t.x0) as f64, (t.y1 - t.y0) as f64);
        let uv = egui::Rect::from_min_max(
            pos2(((ax / f - t.x0 as f64) / tw) as f32, ((ay / f - t.y0 as f64) / th) as f32),
            pos2(((bx / f - t.x0 as f64) / tw) as f32, ((by / f - t.y0 as f64) / th) as f32),
        );
        d.painter.image(t.tex.id(), r, uv, Color32::WHITE);
    }
    true
}

/// How a legend row is drawn: a filled box with an optional outline, or a line (under, over,
/// whether the over line is dashed).
enum Swatch {
    Fill(Color32, Option<Stroke>),
    Line(Stroke, Stroke, bool),
}

fn swatch(ui: &mut Ui, s: &Swatch) {
    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 11.0), Sense::hover());
    let p = ui.painter();
    match *s {
        Swatch::Fill(c, edge) => {
            p.rect_filled(rect, 2.0, c);
            if let Some(edge) = edge {
                p.rect_stroke(rect, 2.0, edge, egui::StrokeKind::Inside);
            }
        }
        Swatch::Line(under, over, dashed) => {
            let y = rect.center().y;
            let seg = [pos2(rect.left(), y), pos2(rect.right(), y)];
            p.line_segment(seg, under);
            if dashed {
                p.extend(Shape::dashed_line(&seg, over, 4.0, 3.0));
            } else {
                p.line_segment(seg, over);
            }
        }
    }
}

/// The legend of the map layers.
pub fn legend(ui: &mut Ui) {
    let cover = |c| Swatch::Fill(with_alpha(area_color(c), COVER_ALPHA), None);
    egui::Grid::new("gor.map_layers.legend.grid").num_columns(2).spacing(vec2(6.0, 2.0)).show(ui, |ui| {
        let rows: [(&str, Swatch); 12] = [
            ("Forest, wood", cover(AreaClass::Forest)),
            ("Park, grass", cover(AreaClass::Park)),
            ("Farmland", cover(AreaClass::Farmland)),
            ("Residential", cover(AreaClass::Residential)),
            ("Industrial, commercial", cover(AreaClass::Industrial)),
            ("Cemetery", cover(AreaClass::Cemetery)),
            ("Wetland", cover(AreaClass::Wetland)),
            ("Water, river", Swatch::Fill(area_color(AreaClass::Water), Some(Stroke::new(1.0, WATER_EDGE)))),
            ("Main road", Swatch::Line(Stroke::new(7.0, ROAD_CASING), Stroke::new(4.5, MAIN_ROAD_FILL), false)),
            ("Street, path", Swatch::Line(Stroke::new(5.0, ROAD_CASING), Stroke::new(3.0, ROAD_FILL), false)),
            ("Railway", Swatch::Line(Stroke::new(4.0, RAIL_DARK), Stroke::new(2.0, Color32::WHITE), true)),
            ("Power line", Swatch::Line(Stroke::new(3.0, Color32::from_white_alpha(100)), Stroke::new(1.3, theme::POWER_LINE_CORE), false)),
        ];
        for (name, s) in &rows {
            swatch(ui, s);
            ui.label(RichText::new(*name).small());
            ui.end_row();
        }
    });
    ui.label(RichText::new(TREES_NOTE).small().color(theme::TEXT_WEAK));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::UiAction;
    use crate::canvas2d::canvas_2d;
    use crate::relief::ReliefCache;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use crate::view::Camera2d;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::entity::{Entity, EntityKind, EntityStatus, Shape as EntityShape};
    use gor_core::ids::EntityId;
    use gor_core::layers::{LayerArea, LayerLine};
    use gor_core::snapshot::WorldSnapshot;
    use gor_core::world::WorldData;

    fn rect(x0: i64, y0: i64, x1: i64, y1: i64) -> Vec<PointMm> {
        vec![PointMm::from_m(x0, y0), PointMm::from_m(x1, y0), PointMm::from_m(x1, y1), PointMm::from_m(x0, y1)]
    }

    fn line(id: &str, class: LineClass, pts: &[(i64, i64)], width_m: i64) -> LayerLine {
        LayerLine {
            id: id.into(),
            class,
            name: String::new(),
            points: pts.iter().map(|&(x, y)| PointMm::from_m(x, y)).collect(),
            width_mm: width_m * 1_000,
        }
    }

    fn area(id: &str, class: AreaClass, outer: Vec<PointMm>, holes: Vec<Vec<PointMm>>) -> LayerArea {
        LayerArea { id: id.into(), class, name: String::new(), outer, holes }
    }

    /// A small town on the fixture terrain: a wood with a clearing, a concave park, a pond, roads of
    /// several classes, a railway, a tram, a river and a power line.
    fn town() -> MapLayers {
        MapLayers {
            areas: vec![
                area("w1", AreaClass::Forest, rect(20, 400, 380, 780), vec![rect(100, 500, 160, 560)]),
                area(
                    "w2",
                    AreaClass::Park,
                    // An L shape: concave, so it needs a real triangulation.
                    vec![
                        PointMm::from_m(420, 420),
                        PointMm::from_m(780, 420),
                        PointMm::from_m(780, 500),
                        PointMm::from_m(500, 500),
                        PointMm::from_m(500, 780),
                        PointMm::from_m(420, 780),
                    ],
                    vec![],
                ),
                area("w3", AreaClass::Water, rect(600, 600, 700, 700), vec![]),
                area("w4", AreaClass::Residential, rect(20, 20, 380, 380), vec![]),
                area("w5", AreaClass::Industrial, rect(420, 20, 780, 380), vec![]),
            ],
            lines: vec![
                line("w10", LineClass::Primary, &[(0, 395), (800, 395)], 14),
                line("w11", LineClass::Residential, &[(200, 0), (200, 390)], 8),
                line("w12", LineClass::Path, &[(250, 450), (300, 700)], 2),
                line("w13", LineClass::Railway, &[(400, 0), (400, 800)], 5),
                line("w14", LineClass::Tram, &[(0, 300), (380, 300)], 3),
                line("w15", LineClass::River, &[(0, 790), (800, 600)], 25),
                line("w16", LineClass::PowerLine, &[(10, 10), (790, 790)], 1),
            ],
            trees: vec![PointMm::from_m(450, 450)],
        }
    }

    fn town_world() -> World {
        let mut w = fixture_world();
        w.layers = Arc::new(town());
        w
    }

    struct State {
        world: World,
        snapshot: WorldSnapshot,
        view: ViewState,
        relief: ReliefCache,
        actions: Vec<UiAction>,
    }

    fn draw(world: World, camera: Option<Camera2d>) -> Harness<'static, State> {
        let snapshot = WorldSnapshot { vehicles: Vec::new(), ..fixture_snapshot(&fixture_world()) };
        let view = match camera {
            Some(camera) => ViewState { camera, fit_pending: false, ..ViewState::default() },
            None => ViewState::default(),
        };
        let mut h = Harness::builder().with_size(egui::vec2(800.0, 800.0)).build_ui_state(
            |ui, s: &mut State| {
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    let a = canvas_2d(ui, &s.world, &s.snapshot, &mut s.view, &mut s.relief);
                    s.actions.extend(a);
                });
            },
            State { world, snapshot, view, relief: ReliefCache::default(), actions: Vec::new() },
        );
        h.run_steps(3);
        h
    }

    #[test]
    fn concave_areas_with_holes_are_triangulated_once() {
        let layers = Arc::new(town());
        let g = LayerGeometry::build(&layers);
        assert_eq!(g.failed, 0);
        assert!(g.is_for(&layers));
        assert!(!g.is_for(&Arc::new(town())), "keyed on the Arc, not on equal content");
        // The L-shaped park is 4 triangles, the wood with its clearing 8, each rectangle 2.
        assert_eq!(g.triangle_count(), 2 + 4 + 2 + 2 + 8);
        assert!(g.has_power_lines());
        // Painter order: residential, industrial, park, forest, water.
        let classes: Vec<AreaClass> = g.areas.iter().map(|a| a.class).collect();
        assert_eq!(
            classes,
            vec![AreaClass::Residential, AreaClass::Industrial, AreaClass::Park, AreaClass::Forest, AreaClass::Water]
        );
    }

    #[test]
    fn a_world_with_layers_renders_every_part_without_panic() {
        let whole = Some(Camera2d::new([400.0, 400.0], 1.2));
        let h = draw(town_world(), whole);
        let s = h.state().view.layer_stats;
        assert_eq!(s.areas, 5, "{s:?}");
        assert_eq!(s.areas_culled, 0);
        assert_eq!(s.lines, 7, "{s:?}");
        assert!(s.triangles >= 18);
        assert!(h.state().actions.is_empty());
        // Each toggle takes its part away: land cover, water, roads and rail, power lines.
        let expect: [fn(LayerDrawStats) -> bool; 4] = [
            |s| s.areas == 1 && s.lines == 7,
            |s| s.areas == 4 && s.lines == 6,
            |s| s.areas == 5 && s.lines == 2,
            |s| s.areas == 5 && s.lines == 6,
        ];
        for (toggle, check) in expect.iter().enumerate() {
            let mut h = draw(town_world(), whole);
            *h.state_mut().view.layers.map_entries_mut(false)[toggle].1 = false;
            h.run_steps(2);
            let s = h.state().view.layer_stats;
            assert!(check(s), "toggle {toggle}: {s:?}");
        }
        // A world without layers draws none of them.
        let h = draw(fixture_world(), None);
        assert_eq!(h.state().view.layer_stats, LayerDrawStats::default());
    }

    #[test]
    fn culling_skips_off_screen_items_and_minor_lines_when_zoomed_out() {
        // 40 m around a corner of the clearing: only the wood is near.
        let h = draw(town_world(), Some(Camera2d::new([60.0, 600.0], 0.05)));
        let s = h.state().view.layer_stats;
        assert_eq!(s.areas, 1, "only the wood: {s:?}");
        assert_eq!(s.areas_culled, 4, "{s:?}");
        assert!(s.lines_culled >= 5, "{s:?}");
        // Far off the terrain: nothing at all.
        let h = draw(town_world(), Some(Camera2d::new([50_000.0, 50_000.0], 1.0)));
        let s = h.state().view.layer_stats;
        assert_eq!((s.areas, s.lines, s.triangles), (0, 0, 0), "{s:?}");
        assert_eq!(s.areas_culled, 5);
        // Very far out: the path, the street and the tram drop out, the areas shrink below a point.
        let h = draw(town_world(), Some(Camera2d::new([400.0, 400.0], 900.0)));
        let s = h.state().view.layer_stats;
        assert!(s.lines_minor >= 3, "{s:?}");
        assert!(s.areas_tiny >= 3, "{s:?}");
    }

    #[test]
    fn thousands_of_polygons_and_thirty_thousand_buildings_stay_cheap() {
        // 3600 blocks of land cover with a street beside every column of blocks, and 30 000 houses.
        let mut layers = MapLayers::default();
        for i in 0..60 {
            for j in 0..60 {
                let (x, y) = (i * 13, j * 13);
                let class = [AreaClass::Residential, AreaClass::Park, AreaClass::Forest, AreaClass::Farmland][((i + j) % 4) as usize];
                layers.areas.push(area(
                    &format!("w{i}-{j}"),
                    class,
                    vec![
                        PointMm::from_m(x, y),
                        PointMm::from_m(x + 11, y),
                        PointMm::from_m(x + 11, y + 9),
                        PointMm::from_m(x + 6, y + 11),
                        PointMm::from_m(x, y + 11),
                    ],
                    vec![],
                ));
            }
            layers.lines.push(line(&format!("r{i}"), LineClass::Residential, &[(i * 13 + 12, 0), (i * 13 + 12, 790)], 6));
        }
        let mut entities = Vec::new();
        for k in 0..30_000i64 {
            entities.push(Entity {
                id: EntityId::new(format!("b{k}")).unwrap(),
                kind: EntityKind::Building,
                name: String::new(),
                pos: PointMm::new(5_000 + (k % 173) * 4_500, 5_000 + (k / 173) * 4_500),
                yaw_mdeg: 0,
                shape: EntityShape::Box { length_mm: 3_000, width_mm: 3_000, height_mm: 6_000 },
                status: EntityStatus::Intact,
            });
        }
        let base = fixture_world();
        let mut world = World::from_parts(
            base.exercise.clone(),
            "Dense".into(),
            base.kind,
            base.terrain.clone(),
            WorldData { entities, ..WorldData::default() },
        )
        .unwrap();
        world.layers = Arc::new(layers);
        let t = std::time::Instant::now();
        let mut h = draw(world, Some(Camera2d::new([100.0, 100.0], 0.1)));
        let close = h.state().view.layer_stats;
        assert!(close.areas < 100 && close.areas_culled > 3_500, "zoomed in, most blocks are culled: {close:?}");
        // The whole field: everything is on screen, each block about ten points across.
        h.state_mut().view.camera = Camera2d::new([400.0, 400.0], 1.1);
        h.run_steps(2);
        let whole = h.state().view.layer_stats;
        assert_eq!(whole.areas + whole.areas_tiny, 3_600, "{whole:?}");
        assert_eq!(whole.lines, 60, "{whole:?}");
        // A debug build, five frames and one triangulation of 3600 polygons.
        assert!(t.elapsed().as_secs_f64() < 60.0, "{:?}", t.elapsed());
    }

    struct Screen {
        world: World,
        snapshot: WorldSnapshot,
        playback: crate::test_support::FakePlayback,
        view: ViewState,
        view3d: crate::view3d_panel::View3dPanelState,
        relief: ReliefCache,
    }

    fn screen(world: World) -> Harness<'static, Screen> {
        let snapshot = fixture_snapshot(&world);
        Harness::builder().with_size(egui::vec2(1600.0, 1000.0)).with_context_setup(crate::theme::apply).build_ui_state(
            |ui, s: &mut Screen| {
                let _ = crate::exercise_screen::exercise_screen(ui, &s.world, &s.snapshot, &s.playback, &mut s.view, &s.view3d, &mut s.relief);
            },
            Screen {
                world,
                snapshot,
                playback: crate::test_support::FakePlayback::paused_at_1(),
                view: ViewState::default(),
                view3d: crate::view3d_panel::View3dPanelState::default(),
                relief: ReliefCache::default(),
            },
        )
    }

    #[test]
    fn the_toggles_and_the_legend_are_in_the_layer_panel_only_with_layers() {
        let mut h = screen(town_world());
        h.run();
        for label in [LAND_COVER_LABEL, WATER_LABEL, ROADS_RAIL_LABEL, POWER_LINES_LABEL, LEGEND_LABEL, "Forest, wood", "Railway"] {
            h.get_by_label(label);
        }
        assert!(h.state().view.layers.land_cover);
        h.get_by_label(LAND_COVER_LABEL).click();
        h.run();
        assert!(!h.state().view.layers.land_cover, "the checkbox turns land cover off");
        h.get_by_label(ROADS_RAIL_LABEL).click();
        h.run();
        assert!(!h.state().view.layers.roads_rail);
        let drawn = h.state().view.layer_stats;
        assert_eq!(drawn.areas, 1, "only the pond: {drawn:?}");

        // Ridge Road and other packs without layers show none of it.
        let mut h = screen(fixture_world());
        h.run();
        for label in [LAND_COVER_LABEL, ROADS_RAIL_LABEL, LEGEND_LABEL] {
            assert!(h.query_by_label(label).is_none(), "{label}");
        }
        h.get_by_label("Kilometre markers");
    }

    fn with_photo(mut w: World) -> World {
        use gor_core::imagery::{Imagery, ImageryMeta};
        let b = w.terrain.bounds().unwrap();
        w.imagery = Some(Arc::new(Imagery {
            bounds: b,
            width_px: 8,
            height_px: 8,
            rgb: (0..8 * 8 * 3).map(|i| (i * 5 % 256) as u8).collect(),
            meta: ImageryMeta {
                source: "Sentinel-2 L2A true colour".into(),
                scene_id: "S2B_TEST".into(),
                acquired: "2025-08-17".into(),
                cloud_cover_pct: 3,
                gsd_mm: 10_000,
            },
        }));
        w
    }

    #[test]
    fn the_satellite_backdrop_is_toggled_and_credited() {
        let mut h = screen(with_photo(town_world()));
        h.run();
        h.get_by_label(SATELLITE_LABEL);
        h.get_by_label("Contains modified Copernicus Sentinel data 2025");
        assert!(h.state().view.photo_shown);
        h.get_by_label(SATELLITE_LABEL).click();
        h.run();
        assert!(!h.state().view.layers.satellite && !h.state().view.photo_shown);
        assert!(h.query_by_label("Contains modified Copernicus Sentinel data 2025").is_none(), "no credit while hidden");
        // A pack with a photograph and no layers still gets the toggle; one with layers and no
        // photograph says it has none.
        let mut h = screen(with_photo(fixture_world()));
        h.run();
        h.get_by_label(SATELLITE_LABEL);
        assert!(h.query_by_label(LAND_COVER_LABEL).is_none());
        let mut h = screen(town_world());
        h.run();
        h.get_by_label(NO_IMAGERY_NOTE);
        assert!(h.query_by_label(SATELLITE_LABEL).is_none());
        assert!(!h.state().view.photo_shown);
    }

    #[test]
    fn the_photograph_texture_is_built_once_per_world() {
        let w = with_photo(fixture_world());
        let img = w.imagery.clone().unwrap();
        let ctx = egui::Context::default();
        let id = egui::Id::unique("canvas");
        let a = photo_pyramid(&ctx, id, &img);
        let b = photo_pyramid(&ctx, id, &img);
        assert_eq!(a.levels[0].tiles[0].tex.id(), b.levels[0].tiles[0].tex.id());
        assert_eq!(a.tiles_per_level(), vec![1]);
        assert_eq!(a.levels[0].tiles[0].tex.size(), [8, 8]);
    }

    #[test]
    fn a_4096_pixel_photograph_keeps_its_full_resolution_in_2048_tiles() {
        use gor_core::imagery::{Imagery, ImageryMeta};
        let n = 4096usize;
        let img = Arc::new(Imagery {
            bounds: fixture_world().terrain.bounds().unwrap(),
            width_px: n as u32,
            height_px: n as u32,
            rgb: (0..n * n * 3).map(|i| (i % 251) as u8).collect(),
            meta: ImageryMeta { source: "GeoTIFF".into(), scene_id: "t".into(), acquired: "2026-05-01".into(), cloud_cover_pct: 0, gsd_mm: 250 },
        });
        let ctx = egui::Context::default();
        let p = photo_pyramid(&ctx, egui::Id::unique("canvas"), &img);
        // Full resolution: 4096 over 2046 inner pixels is 3 tiles a side; then 2048 (2 x 2), 1024 (1).
        assert_eq!(p.tiles_per_level(), vec![9, 4, 1]);
        assert!(p.largest_texture_side() <= PHOTO_TILE_SIDE);
        // The finest level covers every pixel exactly once, at factor 1 (no downscale).
        let covered: usize = p.levels[0].tiles.iter().map(|t| (t.ix1 - t.ix0) * (t.iy1 - t.iy0)).sum();
        assert_eq!(covered, n * n);
        assert_eq!(p.levels[0].factor, 1);
        // Zoomed in (a photo pixel spans one or more screen pixels): full resolution; zoomed out,
        // the level whose pixel matches the screen's.
        assert_eq!(p.level_for(0.25).factor, 1);
        assert_eq!(p.level_for(1.0).factor, 1);
        assert_eq!(p.level_for(1.9).factor, 1);
        assert_eq!(p.level_for(2.5).factor, 2);
        assert_eq!(p.level_for(40.0).factor, 4);
    }

    #[test]
    fn each_area_is_one_mesh_whose_triangles_share_their_vertices() {
        let g = LayerGeometry::build(&Arc::new(town()));
        for a in &g.areas {
            let mesh = area_mesh(&a.verts, &a.tris, Color32::RED, |x, y| pos2(x as f32, y as f32));
            assert_eq!(mesh.vertices.len(), a.verts.len(), "{:?}: every vertex once", a.class);
            assert_eq!(mesh.indices, a.tris);
            // Count how many triangles use each edge. With shared vertices the only edges used
            // once are the rings' own; every inner edge is the same index pair in two triangles.
            let mut edges = std::collections::BTreeMap::<(u32, u32), usize>::new();
            for t in mesh.indices.as_chunks::<3>().0 {
                for k in 0..3 {
                    let (p, q) = (t[k], t[(k + 1) % 3]);
                    *edges.entry((p.min(q), p.max(q))).or_default() += 1;
                }
            }
            assert!(edges.values().all(|&n| n <= 2), "{:?}", a.class);
            let once = edges.values().filter(|&&n| n == 1).count();
            let twice = edges.values().filter(|&&n| n == 2).count();
            assert_eq!(once, a.verts.len(), "{:?}: only the ring edges are open", a.class);
            assert_eq!(once + 2 * twice, mesh.indices.len(), "{:?}", a.class);
            assert!(twice > 0, "{:?}: adjacent triangles share an edge", a.class);
        }
        // On the canvas: one mesh per area drawn (a mesh is never feathered, so no seams).
        let h = draw(town_world(), Some(Camera2d::new([400.0, 400.0], 1.2)));
        let s = h.state().view.layer_stats;
        assert_eq!(s.meshes, s.areas, "{s:?}");
        assert_eq!(s.meshes, 5);
    }

    /// The town with its photograph and six houses along the south edge of the industrial area.
    fn town_with_photo_and_houses() -> World {
        let mut w = with_photo(town_world());
        for k in 0..6i64 {
            let id = EntityId::new(format!("house-{k}")).unwrap();
            w.entities.insert(
                id.clone(),
                Entity {
                    id,
                    kind: EntityKind::Building,
                    name: String::new(),
                    pos: PointMm::from_m(450 + 40 * k, 60),
                    yaw_mdeg: 0,
                    shape: EntityShape::Box { length_mm: 16_000, width_mm: 12_000, height_mm: 6_000 },
                    status: EntityStatus::Intact,
                },
            );
        }
        w
    }

    #[test]
    fn in_satellite_mode_the_photo_is_the_ground_and_buildings_are_outlines() {
        let mut h = screen(town_with_photo_and_houses());
        h.run();
        // Satellite is on by default for a pack with imagery, and credited.
        assert!(h.state().view.layers.satellite && h.state().view.photo_shown);
        h.get_by_label("Contains modified Copernicus Sentinel data 2025");
        // Land cover keeps its toggle, off over the photograph; water is not filled; roads,
        // rail, the river and the power line are still drawn (as thin lines).
        h.get_by_label(LAND_COVER_LABEL);
        assert!(!h.state().view.layers.land_cover_photo);
        let s = h.state().view.layer_stats;
        assert_eq!((s.areas, s.meshes), (0, 0), "nothing filled over the photo: {s:?}");
        assert_eq!(s.lines, 7, "{s:?}");
        // Buildings: outlines only, no filled footprint and no density cell.
        let e = h.state().view.entity_stats;
        // The six houses; the fixture's smaller house is under the outline size at this zoom and
        // left to the photograph.
        assert!(e.outlines >= 6, "{e:?}");
        assert_eq!((e.footprints, e.cells, e.markers), (0, 0, 0), "{e:?}");
        assert!(e.supports > 0, "towers keep their symbols: {e:?}");

        // The toggle turns the land-cover tint on over the photograph (still no water fill) and
        // leaves the map's own land-cover setting alone.
        h.get_by_label(LAND_COVER_LABEL).click();
        h.run();
        assert!(h.state().view.layers.land_cover_photo && h.state().view.layers.land_cover);
        assert_eq!(h.state().view.layer_stats.areas, 4);

        // Satellite off: the map, with land cover, water and filled footprints.
        h.get_by_label(SATELLITE_LABEL).click();
        h.run();
        assert!(!h.state().view.photo_shown);
        assert_eq!(h.state().view.layer_stats.areas, 5);
        let e = h.state().view.entity_stats;
        assert_eq!(e.outlines, 0, "{e:?}");
        assert!(e.footprints >= 6, "{e:?}");
        assert!(h.query_by_label("Contains modified Copernicus Sentinel data 2025").is_none());
    }
}
