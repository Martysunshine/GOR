//! Drawing of the street-level vector map: a Google-Maps-like style (light land, blue water,
//! roads by class with casing, filled building footprints, power lines with tower symbols and
//! place labels with priority and de-overlap) over the shaded relief.
//!
//! The functions paint into an `egui::Painter` and return [`DrawStats`] (what was actually
//! drawn), so tests assert on geometry and counts instead of pixels.

use super::data::{Building, E7, PlaceKind, Poly, RoadClass, ViewportData, Water, WaterwayKind, deg};
use crate::atlas_state::AtlasCamera;
use egui::epaint::{Vertex, WHITE_UV};
use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, TextureHandle, pos2, vec2};
use gor_atlas::{LonLat, Projection};

/// Colours of the street-level style.
pub mod style {
    use egui::Color32;
    pub const LAND: Color32 = Color32::from_rgb(0xf2, 0xef, 0xe9);
    pub const WATER: Color32 = Color32::from_rgb(0xaa, 0xd3, 0xdf);
    pub const WATER_LINE: Color32 = Color32::from_rgb(0x8e, 0xc0, 0xd2);
    pub const BUILDING: Color32 = Color32::from_rgb(0xd9, 0xd0, 0xc9);
    pub const BUILDING_EDGE: Color32 = Color32::from_rgb(0xb9, 0xac, 0xa0);
    pub const DEPOT: Color32 = Color32::from_rgb(0xc9, 0xc5, 0xd6);
    pub const DENSITY: Color32 = Color32::from_rgb(0xcf, 0xc2, 0xb4);
    pub const POWER: Color32 = Color32::from_rgb(0x6a, 0x5a, 0x9a);
    pub const TOWER: Color32 = Color32::from_rgb(0x4a, 0x3a, 0x7a);
    pub const SUBSTATION: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3d);
    pub const LABEL: Color32 = Color32::from_rgb(0x3c, 0x40, 0x43);
    pub const LABEL_HALO: Color32 = Color32::from_rgba_premultiplied(0xf2, 0xef, 0xe9, 0xe0);
    pub const ATTRIBUTION_BG: Color32 = Color32::from_rgba_premultiplied(0xff, 0xff, 0xff, 0xc8);
    pub const ATTRIBUTION: Color32 = Color32::from_rgb(0x44, 0x44, 0x44);

    /// Fill and casing colour of a road class.
    pub fn road(class: super::RoadClass) -> (Color32, Color32) {
        use super::RoadClass::*;
        match class {
            Motorway => (Color32::from_rgb(0xe9, 0x90, 0xa0), Color32::from_rgb(0xdc, 0x7c, 0x93)),
            Trunk => (Color32::from_rgb(0xf9, 0xb2, 0x9c), Color32::from_rgb(0xe3, 0x95, 0x7e)),
            Primary => (Color32::from_rgb(0xfc, 0xd6, 0xa4), Color32::from_rgb(0xe0, 0xb2, 0x6a)),
            Secondary => (Color32::from_rgb(0xf7, 0xfa, 0xbf), Color32::from_rgb(0xcf, 0xd0, 0x8a)),
            Tertiary => (Color32::WHITE, Color32::from_rgb(0xc4, 0xc4, 0xc4)),
            Residential => (Color32::WHITE, Color32::from_rgb(0xcc, 0xcc, 0xcc)),
            Service => (Color32::WHITE, Color32::from_rgb(0xd2, 0xd2, 0xd2)),
            Track => (Color32::from_rgb(0xb8, 0x9a, 0x6a), Color32::from_rgb(0xb8, 0x9a, 0x6a)),
        }
    }
}

/// What a draw call painted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    pub water_areas: usize,
    pub waterways: usize,
    pub buildings: usize,
    pub building_outlines: usize,
    pub density_cells: usize,
    /// Roads drawn per class, in [`ROAD_ORDER`] order.
    pub roads: [usize; 8],
    pub power_lines: usize,
    pub towers: usize,
    pub poles: usize,
    pub substations: usize,
    pub labels: Vec<String>,
    pub hillshade: bool,
}

impl DrawStats {
    pub fn roads_total(&self) -> usize {
        self.roads.iter().sum()
    }
    pub fn roads_of(&self, class: RoadClass) -> usize {
        self.roads[ROAD_ORDER.iter().position(|c| *c == class).unwrap_or(0)]
    }
}

/// Draw order of road classes, least important first (so important roads end up on top).
pub const ROAD_ORDER: [RoadClass; 8] = [
    RoadClass::Track,
    RoadClass::Service,
    RoadClass::Residential,
    RoadClass::Tertiary,
    RoadClass::Secondary,
    RoadClass::Primary,
    RoadClass::Trunk,
    RoadClass::Motorway,
];

/// Real width of a road class, metres, and the narrowest it is drawn, points.
fn road_width(class: RoadClass) -> (f64, f32) {
    match class {
        RoadClass::Motorway => (14.0, 3.4),
        RoadClass::Trunk => (12.0, 3.2),
        RoadClass::Primary => (10.0, 2.8),
        RoadClass::Secondary => (8.0, 2.4),
        RoadClass::Tertiary => (7.0, 2.0),
        RoadClass::Residential => (6.0, 1.6),
        RoadClass::Service => (3.5, 1.1),
        RoadClass::Track => (2.5, 1.0),
    }
}

/// Screen mapping of the atlas camera, for e7 coordinates.
#[derive(Clone, Copy)]
pub struct Xf {
    pub proj: Projection,
    pub cam: AtlasCamera,
    pub rect: Rect,
}

impl Xf {
    pub fn pt(&self, p: E7) -> Pos2 {
        let km = self.proj.project(LonLat::new(deg(p[0]), deg(p[1])));
        self.cam.to_screen(self.rect, km)
    }

    /// Visible box as e7 `[west, south, east, north]`.
    pub fn visible_e7(&self) -> [i64; 4] {
        let a = self.proj.unproject(self.cam.to_km(self.rect, self.rect.left_bottom()));
        let b = self.proj.unproject(self.cam.to_km(self.rect, self.rect.right_top()));
        let e7 = |v: f64| (v * 1e7).round() as i64;
        [e7(a.lon), e7(a.lat), e7(b.lon), e7(b.lat)]
    }

    /// Metres per point.
    pub fn m_per_pt(&self) -> f64 {
        self.cam.km_per_pt * 1000.0
    }
}

fn overlaps(bb: &[i64; 4], vis: &[i64; 4]) -> bool {
    bb[0] <= vis[2] && bb[2] >= vis[0] && bb[1] <= vis[3] && bb[3] >= vis[1]
}

/// A relief texture with the box (west, south, east, north in degrees) it covers.
pub type Hillshade<'a> = (&'a TextureHandle, (f64, f64, f64, f64));

/// Everything the vector layers need.
pub struct VectorLayers<'a> {
    pub data: &'a ViewportData,
    /// Shaded relief picture of `bbox` (west, south, east, north degrees), if loaded.
    pub hillshade: Option<Hillshade<'a>>,
}

/// Paint the whole street-level map into `rect`.
pub fn draw_vector_map(painter: &Painter, xf: &Xf, layers: &VectorLayers<'_>) -> DrawStats {
    let mut stats = DrawStats::default();
    let d = layers.data;
    let vis = xf.visible_e7();
    let m_per_pt = xf.m_per_pt();
    painter.rect_filled(xf.rect, 0.0, style::LAND);
    if let Some((tex, bb)) = layers.hillshade {
        let r = Rect::from_two_pos(xf.pt(to_e7(bb.0, bb.3)), xf.pt(to_e7(bb.2, bb.1)));
        painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::from_white_alpha(120));
        stats.hillshade = true;
    }
    draw_water(painter, xf, d, &vis, m_per_pt, &mut stats);
    draw_density(painter, xf, d, &vis, &mut stats);
    draw_buildings(painter, xf, d, &vis, m_per_pt, &mut stats);
    draw_roads(painter, xf, d, &vis, m_per_pt, &mut stats);
    draw_power(painter, xf, d, &vis, m_per_pt, &mut stats);
    draw_places(painter, xf, d, &vis, &mut stats);
    stats
}

fn to_e7(lon: f64, lat: f64) -> E7 {
    [(lon * 1e7).round() as i64, (lat * 1e7).round() as i64]
}

fn poly_mesh(xf: &Xf, mesh: &mut Mesh, p: &Poly, color: Color32) {
    let base = mesh.vertices.len() as u32;
    mesh.vertices.extend(p.pts.iter().map(|q| Vertex { pos: xf.pt(*q), uv: WHITE_UV, color }));
    mesh.indices.extend(p.tris.iter().map(|i| base + i));
}

fn screen_size(xf: &Xf, bb: &[i64; 4]) -> f32 {
    let a = xf.pt([bb[0], bb[1]]);
    let b = xf.pt([bb[2], bb[3]]);
    (b.x - a.x).abs().max((b.y - a.y).abs())
}

fn draw_water(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], m_per_pt: f64, stats: &mut DrawStats) {
    let mut mesh = Mesh::default();
    for w in &d.water {
        match w {
            Water::Area { ring, .. } if overlaps(&ring.bb, vis) => {
                poly_mesh(xf, &mut mesh, ring, style::WATER);
                stats.water_areas += 1;
            }
            _ => {}
        }
    }
    if !mesh.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
    for w in &d.water {
        if let Water::Way { kind, line, .. } = w
            && overlaps(&line.bb, vis)
        {
            let (metres, min_px) = match kind {
                WaterwayKind::River => (25.0, 2.5),
                WaterwayKind::Canal => (10.0, 2.0),
                WaterwayKind::Stream => (3.0, 1.2),
            };
            let px = ((metres / m_per_pt) as f32).clamp(min_px, 40.0);
            painter.add(Shape::line(line.pts.iter().map(|p| xf.pt(*p)).collect(), Stroke::new(px, style::WATER)));
            stats.waterways += 1;
        }
    }
}

fn draw_density(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], stats: &mut DrawStats) {
    if d.density.is_empty() {
        return;
    }
    let half = d.density_cell_e7 / 2;
    let mut mesh = Mesh::default();
    for c in &d.density {
        let bb = [c[0] - half, c[1] - half, c[0] + half, c[1] + half];
        if !overlaps(&bb, vis) {
            continue;
        }
        let (a, b) = (xf.pt([bb[0], bb[3]]), xf.pt([bb[2], bb[1]]));
        // More buildings in a cell, a stronger fill (a cell of 0.002 degrees is about 140 x 220 m).
        let alpha = (40.0 + (c[2] as f32).sqrt() * 14.0).min(200.0) as u8;
        mesh.add_colored_rect(Rect::from_two_pos(a, b), Color32::from_rgba_unmultiplied(0xc4, 0xb2, 0xa0, alpha));
        stats.density_cells += 1;
    }
    if !mesh.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
}

fn draw_buildings(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], m_per_pt: f64, stats: &mut DrawStats) {
    let mut mesh = Mesh::default();
    let mut outlines: Vec<Shape> = Vec::new();
    let outline_wanted = m_per_pt < 3.0; // closer than about 3 m per point
    for b in &d.buildings {
        let Building { depot, ring } = b;
        if !overlaps(&ring.bb, vis) {
            continue;
        }
        let size = screen_size(xf, &ring.bb);
        if size < 0.6 {
            continue; // sub-pixel
        }
        poly_mesh(xf, &mut mesh, ring, if *depot { style::DEPOT } else { style::BUILDING });
        stats.buildings += 1;
        if outline_wanted && size >= 5.0 {
            outlines.push(Shape::closed_line(ring.pts.iter().map(|p| xf.pt(*p)).collect(), Stroke::new(0.8, style::BUILDING_EDGE)));
            stats.building_outlines += 1;
        }
    }
    if !mesh.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
    painter.extend(outlines);
}

fn draw_roads(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], m_per_pt: f64, stats: &mut DrawStats) {
    // Narrow classes disappear when the view is wide, as on any map.
    let min_class_visible = |c: RoadClass| match c {
        RoadClass::Track | RoadClass::Service => m_per_pt < 12.0,
        RoadClass::Residential => m_per_pt < 20.0,
        _ => true,
    };
    // Casings of every class first, then the fills, so crossings read as one network.
    for pass in 0..2 {
        for (k, class) in ROAD_ORDER.iter().enumerate() {
            if !min_class_visible(*class) {
                continue;
            }
            let (metres, min_px) = road_width(*class);
            let px = ((metres / m_per_pt) as f32).clamp(min_px, 26.0);
            let (fill, casing) = style::road(*class);
            let stroke = if pass == 0 { Stroke::new(px + 1.6, casing) } else { Stroke::new(px, fill) };
            for r in d.roads.iter().filter(|r| r.class == *class && overlaps(&r.line.bb, vis)) {
                let pts: Vec<Pos2> = r.line.pts.iter().map(|p| xf.pt(*p)).collect();
                if *class == RoadClass::Track {
                    if pass == 1 {
                        painter.extend(Shape::dashed_line(&pts, stroke, 5.0, 3.0));
                    }
                } else {
                    painter.add(Shape::line(pts, stroke));
                }
                if pass == 1 {
                    stats.roads[k] += 1;
                }
            }
        }
    }
}

fn draw_power(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], m_per_pt: f64, stats: &mut DrawStats) {
    for l in d.power_lines.iter().filter(|l| overlaps(&l.line.bb, vis)) {
        let w = if l.minor { 1.1 } else { 1.8 };
        painter.add(Shape::line(l.line.pts.iter().map(|p| xf.pt(*p)).collect(), Stroke::new(w, style::POWER)));
        stats.power_lines += 1;
    }
    let inside = |p: &E7| p[0] >= vis[0] && p[0] <= vis[2] && p[1] >= vis[1] && p[1] <= vis[3];
    if m_per_pt < 8.0 {
        for p in d.poles.iter().filter(|p| inside(p)) {
            painter.circle_filled(xf.pt(*p), 1.8, style::POWER);
            stats.poles += 1;
        }
    }
    for p in d.towers.iter().filter(|p| inside(p)) {
        let c = xf.pt(*p);
        let r = 4.5;
        let tri = vec![c + vec2(0.0, -r), c + vec2(r, r * 0.8), c + vec2(-r, r * 0.8)];
        painter.add(Shape::convex_polygon(tri, style::TOWER, Stroke::new(1.0, Color32::WHITE)));
        stats.towers += 1;
    }
    for s in d.substations.iter().filter(|s| inside(&s.pos)) {
        let c = xf.pt(s.pos);
        let r = Rect::from_center_size(c, vec2(9.0, 9.0));
        painter.rect(r, 1.0, style::SUBSTATION, Stroke::new(1.2, style::TOWER), egui::StrokeKind::Middle);
        stats.substations += 1;
    }
}

fn label_style(kind: PlaceKind) -> (f32, bool) {
    match kind {
        PlaceKind::City => (17.0, true),
        PlaceKind::Town => (15.0, true),
        PlaceKind::Village => (13.0, false),
        PlaceKind::Suburb => (12.0, false),
        PlaceKind::Hamlet => (11.0, false),
    }
}

fn draw_places(painter: &Painter, xf: &Xf, d: &ViewportData, vis: &[i64; 4], stats: &mut DrawStats) {
    // Higher-priority places first; a label that would overlap an earlier one is dropped.
    let mut order: Vec<&super::data::Place> = d.places.iter().filter(|p| p.pos[0] >= vis[0] && p.pos[0] <= vis[2] && p.pos[1] >= vis[1] && p.pos[1] <= vis[3]).collect();
    order.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.name.cmp(&b.name)));
    let mut taken: Vec<Rect> = Vec::new();
    for p in order {
        let c = xf.pt(p.pos);
        if !xf.rect.contains(c) {
            continue;
        }
        let (size, strong) = label_style(p.kind);
        let galley = painter.layout_no_wrap(p.name.clone(), FontId::proportional(size), style::LABEL);
        let r = Rect::from_center_size(c + vec2(0.0, size * 0.9), galley.size()).expand2(vec2(4.0, 2.0));
        if taken.iter().any(|t| t.intersects(r)) || !xf.rect.contains_rect(r.shrink(1.0)) {
            continue;
        }
        painter.circle_filled(c, if strong { 3.5 } else { 2.5 }, style::LABEL);
        painter.circle_stroke(c, if strong { 3.5 } else { 2.5 }, Stroke::new(1.0, Color32::WHITE));
        let anchor = Align2::CENTER_CENTER;
        let mid = r.center();
        for off in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)] {
            painter.text(mid + off, anchor, &p.name, FontId::proportional(size), style::LABEL_HALO);
        }
        painter.text(mid, anchor, &p.name, FontId::proportional(size), style::LABEL);
        taken.push(r);
        stats.labels.push(p.name.clone());
    }
}

/// Attribution the licences require, drawn over the map.
pub fn draw_attribution(painter: &Painter, rect: Rect, osm_timestamp: &str) {
    let date = osm_timestamp.get(..10).unwrap_or("");
    let text = if date.is_empty() {
        "Map data (c) OpenStreetMap contributors (ODbL). Relief: Copernicus DEM GLO-30.".to_string()
    } else {
        format!("Map data (c) OpenStreetMap contributors (ODbL), as of {date}. Relief: Copernicus DEM GLO-30.")
    };
    let galley = painter.layout_no_wrap(text, FontId::proportional(10.5), style::ATTRIBUTION);
    let r = Rect::from_min_size(rect.center_bottom() + vec2(-galley.size().x * 0.5, -galley.size().y - 6.0), galley.size()).expand2(vec2(6.0, 2.0));
    painter.rect_filled(r, 3.0, style::ATTRIBUTION_BG);
    painter.galley(r.min + vec2(6.0, 2.0), galley, style::ATTRIBUTION);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_ui::data::parse_viewport;
    use serde_json::json;

    fn xf(km_per_pt: f64) -> Xf {
        let proj = Projection::new(31.0, 49.0);
        let centre = proj.project(LonLat::new(30.0, 50.0));
        Xf {
            proj,
            cam: AtlasCamera { centre_km: centre, km_per_pt },
            rect: Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)),
        }
    }

    fn e7(lon: f64, lat: f64) -> [i64; 2] {
        [(lon * 1e7) as i64, (lat * 1e7) as i64]
    }

    /// A small town: every feature class once or more.
    fn town() -> ViewportData {
        let sq = |lon: f64, lat: f64, s: f64| json!([e7(lon, lat), e7(lon + s, lat), e7(lon + s, lat + s), e7(lon, lat + s)]);
        parse_viewport(&json!({
            "bbox_e7": [e7(29.9, 49.9)[0], e7(29.9, 49.9)[1], e7(30.1, 50.1)[0], e7(30.1, 50.1)[1]],
            "zoom_km": 3.0,
            "roads": [
                {"id":1,"class":"motorway","name":"","line":[e7(29.95,50.0), e7(30.05,50.0)]},
                {"id":2,"class":"primary","name":"","line":[e7(30.0,49.95), e7(30.0,50.05)]},
                {"id":3,"class":"residential","name":"","line":[e7(29.99,49.99), e7(30.01,50.01)]},
                {"id":4,"class":"track","name":"","line":[e7(29.99,49.995), e7(29.995,50.0)]},
                {"id":5,"class":"service","name":"","line":[e7(30.01,49.99), e7(30.02,49.99)]},
                {"id":6,"class":"residential","name":"","line":[e7(20.0,40.0), e7(20.1,40.0)]},
            ],
            "buildings": [
                {"id":"b1","kind":"building","ring": sq(30.001, 50.001, 0.0004)},
                {"id":"b2","kind":"depot","ring": sq(30.003, 50.001, 0.0004)},
                {"id":"b3","kind":"building","ring": sq(20.0, 40.0, 0.0004)},
            ],
            "building_density": {"cell_e7": 20000, "cells": [[e7(30.01,50.01)[0], e7(30.01,50.01)[1], 30]]},
            "power_lines": [{"id":9,"kind":"line","line":[e7(29.97,49.995), e7(30.03,49.995)]}],
            "towers": [[e7(29.98,49.995)[0], e7(29.98,49.995)[1], 1], [e7(30.02,49.995)[0], e7(30.02,49.995)[1], 2]],
            "poles": [[e7(30.0,49.995)[0], e7(30.0,49.995)[1], 3]],
            "substations": [{"id":4,"kind":"node","pos":e7(30.015,49.995),"name":"S"}],
            "water": [{"id":"l","kind":"lake","name":"","ring": sq(29.99, 50.005, 0.005)},
                      {"id":"r","kind":"river","name":"","line":[e7(29.97,50.005), e7(30.03,50.01)]}],
            "places": [
                {"id":1,"kind":"town","name":"Townsville","pos":e7(30.0,50.0)},
                {"id":2,"kind":"village","name":"Smallville","pos":e7(30.0001,50.0001)},
                {"id":3,"kind":"hamlet","name":"Far Away","pos":e7(30.04,50.04)},
            ],
        }))
        .unwrap()
    }

    fn paint(km_per_pt: f64, d: &ViewportData) -> (DrawStats, usize) {
        let ctx = egui::Context::default();
        let mut stats = DrawStats::default();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), ..Default::default() }, |ui| {
            let painter = ui.painter().clone();
            stats = draw_vector_map(&painter, &xf(km_per_pt), &VectorLayers { data: d, hillshade: None });
        });
        out.textures_delta.clear();
        (stats, 0)
    }

    #[test]
    fn every_feature_class_is_drawn_and_off_screen_features_are_not() {
        let d = town();
        // 800 x 600 pt at 0.005 km/pt is a 4 x 3 km view of the town.
        let (s, _) = paint(0.005, &d);
        assert_eq!(s.roads_of(RoadClass::Motorway), 1);
        assert_eq!(s.roads_of(RoadClass::Primary), 1);
        assert_eq!(s.roads_of(RoadClass::Residential), 1, "the far-away residential road is culled");
        assert_eq!(s.roads_of(RoadClass::Track), 1);
        assert_eq!(s.roads_of(RoadClass::Service), 1);
        assert_eq!(s.buildings, 2, "the far-away building is culled");
        assert_eq!(s.density_cells, 1);
        assert_eq!(s.water_areas, 1);
        assert_eq!(s.waterways, 1);
        assert_eq!(s.power_lines, 1);
        assert_eq!(s.towers, 2);
        assert_eq!(s.poles, 1);
        assert_eq!(s.substations, 1);
        assert!(s.labels.contains(&"Townsville".to_string()));
        assert!(!s.labels.contains(&"Far Away".to_string()) || s.labels.len() >= 2);
    }

    #[test]
    fn overlapping_labels_keep_the_more_important_place() {
        let d = town();
        let (s, _) = paint(0.005, &d);
        assert!(s.labels.contains(&"Townsville".to_string()));
        assert!(!s.labels.contains(&"Smallville".to_string()), "the village label would overlap the town label: {:?}", s.labels);
    }

    #[test]
    fn narrow_road_classes_and_poles_drop_out_when_zoomed_out() {
        let d = town();
        let (s, _) = paint(0.02, &d); // 16 x 12 km view, 20 m per point
        assert_eq!(s.roads_of(RoadClass::Residential), 0);
        assert_eq!(s.roads_of(RoadClass::Track), 0);
        assert_eq!(s.roads_of(RoadClass::Service), 0);
        assert_eq!(s.roads_of(RoadClass::Motorway), 1);
        assert_eq!(s.poles, 0);
        assert_eq!(s.building_outlines, 0);
    }

    #[test]
    fn building_outlines_appear_only_when_buildings_are_big_enough() {
        let d = town();
        let (far, _) = paint(0.005, &d);
        assert_eq!(far.building_outlines, 0, "a 28 m building is 5.6 m per point / 5 pt: borderline");
        let (near, _) = paint(0.001, &d);
        assert_eq!(near.building_outlines, 2);
    }

    #[test]
    fn the_road_draw_order_ends_with_the_most_important_class() {
        assert_eq!(ROAD_ORDER[7], RoadClass::Motorway);
        assert_eq!(ROAD_ORDER[0], RoadClass::Track);
    }

    #[test]
    fn xf_round_trips_the_visible_box() {
        let x = xf(0.005);
        let v = x.visible_e7();
        assert!(v[0] < e7(30.0, 50.0)[0] && v[2] > e7(30.0, 50.0)[0]);
        let p = x.pt(e7(30.0, 50.0));
        assert!((p.x - 400.0).abs() < 0.01 && (p.y - 300.0).abs() < 0.01, "{p:?}");
    }
}
