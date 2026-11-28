//! A calm, professional dark theme and the map palette.
//!
//! The host calls [`apply`] once at start-up. Map colours are constants so the
//! 2D canvas, the legend and tests agree on them.

use egui::{Color32, CornerRadius, Stroke, Visuals};
use gor_core::entity::{EntityKind, EntityStatus};
use gor_core::snapshot::MotionKind;

/// Window / panel background (deep slate).
pub const PANEL_BG: Color32 = Color32::from_rgb(0x1a, 0x20, 0x27);
/// Canvas background where no terrain is loaded.
pub const CANVAS_BG: Color32 = Color32::from_rgb(0x12, 0x16, 0x1b);
/// Slightly raised surfaces (inactive widgets).
pub const SURFACE: Color32 = Color32::from_rgb(0x25, 0x2d, 0x36);
/// Hovered surfaces.
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(0x2f, 0x39, 0x44);
/// Primary text.
pub const TEXT: Color32 = Color32::from_rgb(0xdc, 0xe3, 0xea);
/// Secondary text.
pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x8d, 0x9a, 0xa8);
/// Accent (teal) used for selection and active toggles.
pub const ACCENT: Color32 = Color32::from_rgb(0x3f, 0xb0, 0xa9);
/// Warning text (amber).
pub const WARN: Color32 = Color32::from_rgb(0xf2, 0xb1, 0x4c);
/// Error text (soft red).
pub const ERROR: Color32 = Color32::from_rgb(0xe5, 0x5b, 0x5b);
/// Success text (green).
pub const OK: Color32 = Color32::from_rgb(0x6c, 0xc5, 0x8a);

/// Open road fill.
pub const ROAD: Color32 = Color32::from_rgb(0xf0, 0xc8, 0x6e);
/// Road casing drawn under the fill for contrast on relief.
pub const ROAD_CASING: Color32 = Color32::from_rgb(0x2a, 0x22, 0x14);
/// Closed road segment (drawn dashed).
pub const ROAD_CLOSED: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);
/// Kilometre markers and their labels.
pub const KM_MARKER: Color32 = Color32::from_rgb(0xf7, 0xe7, 0xc0);
/// Inspection stops.
pub const STOP: Color32 = Color32::from_rgb(0x4c, 0xc9, 0xf0);
/// Orientation landmarks.
pub const LANDMARK: Color32 = Color32::from_rgb(0xf4, 0xa2, 0x61);
/// Aerial paths (dashed).
pub const AIR_PATH: Color32 = Color32::from_rgb(0xb3, 0xa6, 0xff);
/// Aerial vehicles.
pub const DRONE: Color32 = Color32::from_rgb(0x9b, 0x8c, 0xff);
/// Ground vehicles.
pub const ROVER: Color32 = Color32::from_rgb(0x7b, 0xd3, 0x89);
/// Selection highlight.
pub const SELECTION: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
/// Dark outline around markers so they read on any relief colour.
pub const MARKER_OUTLINE: Color32 = Color32::from_rgb(0x10, 0x13, 0x17);
/// Map label text.
pub const MAP_LABEL: Color32 = Color32::from_rgb(0xf4, 0xf6, 0xf8);
/// Translucent box behind map overlays (scale bar, readout).
pub const OVERLAY_BG: Color32 = Color32::from_rgba_premultiplied(0x0c, 0x0f, 0x12, 0xc8);

/// Background of the scope banner (a dark amber tint, distinct from the panels).
pub const BANNER_BG: Color32 = Color32::from_rgb(0x2b, 0x25, 0x16);
/// Text of the scope banner (soft amber, high contrast on [`BANNER_BG`]).
pub const BANNER_TEXT: Color32 = Color32::from_rgb(0xf0, 0xd9, 0xa0);

/// Decorative conductor line between consecutive utility towers.
pub const POWER_LINE: Color32 = Color32::from_rgba_premultiplied(0xd8, 0xdc, 0xe0, 0xb0);

/// Core of a conductor line: dark, so it reads on green relief (drawn over a light halo).
pub const POWER_LINE_CORE: Color32 = Color32::from_rgb(0x1b, 0x1f, 0x27);
/// Footprint of a house on the 2D map (terracotta).
pub const HOUSE_FILL: Color32 = Color32::from_rgb(0xc7, 0x7b, 0x5c);
/// Footprint of a depot on the 2D map (slate).
pub const DEPOT_FILL: Color32 = Color32::from_rgb(0x6a, 0x7a, 0x8e);

/// Hypsometric ramp for the terrain tint, from the pack's `z_min` (0.0) to
/// `z_max` (1.0). Muted so markers stay readable on top.
pub const TERRAIN_RAMP: [(f32, Color32); 6] = [
    (0.00, Color32::from_rgb(0x3a, 0x6a, 0x7c)), // lowest: blue-green
    (0.08, Color32::from_rgb(0x4c, 0x86, 0x4c)), // low valley: green
    (0.20, Color32::from_rgb(0x84, 0xa0, 0x5a)), // plains: light olive
    (0.40, Color32::from_rgb(0xc2, 0xb2, 0x76)), // hills: sand
    (0.70, Color32::from_rgb(0xa2, 0x82, 0x66)), // high ground: brown
    (1.00, Color32::from_rgb(0xf4, 0xf0, 0xe8)), // highest: pale stone
];

/// Terrain tint for a normalised height `t` (clamped to `0..=1`).
pub fn terrain_tint(t: f32) -> Color32 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    for w in TERRAIN_RAMP.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            return lerp_color(c0, c1, f);
        }
    }
    TERRAIN_RAMP[TERRAIN_RAMP.len() - 1].1
}

fn lerp_color(a: Color32, b: Color32, f: f32) -> Color32 {
    let l = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * f).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Fill colour of an entity kind.
pub fn entity_color(kind: EntityKind) -> Color32 {
    match kind {
        EntityKind::Building => Color32::from_rgb(0xc9, 0xc2, 0xb6),
        EntityKind::UtilityTower => Color32::from_rgb(0xe8, 0xe8, 0xe8),
        EntityKind::Depot => Color32::from_rgb(0x8f, 0xa9, 0xc4),
        EntityKind::Barrier => Color32::from_rgb(0xf2, 0xc9, 0x4c),
        EntityKind::Debris => Color32::from_rgb(0xa8, 0x7c, 0x55),
    }
}

/// Outline colour of an entity in a given status: damaged and fallen objects
/// are outlined in the warning colour so they stand out.
pub fn entity_outline(status: EntityStatus) -> Color32 {
    match status {
        EntityStatus::Damaged | EntityStatus::Fallen => WARN,
        _ => MARKER_OUTLINE,
    }
}

/// Marker colour of a vehicle by how it moves.
pub fn vehicle_color(motion: MotionKind) -> Color32 {
    match motion {
        MotionKind::AerialWaypoints => DRONE,
        MotionKind::GroundRoad => ROVER,
    }
}

/// The dark visuals used by every screen.
pub fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.panel_fill = PANEL_BG;
    v.window_fill = PANEL_BG;
    v.extreme_bg_color = CANVAS_BG;
    v.faint_bg_color = Color32::from_rgb(0x1f, 0x26, 0x2e);
    v.override_text_color = None;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERROR;
    v.selection.bg_fill = Color32::from_rgb(0x24, 0x5e, 0x5a);
    v.selection.stroke = Stroke::new(1.0, Color32::from_rgb(0xd8, 0xf3, 0xf0));
    let r = CornerRadius::same(4);
    v.widgets.noninteractive.bg_fill = PANEL_BG;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x2c, 0x35, 0x3f));
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = r;
    v.widgets.hovered.bg_fill = SURFACE_HOVER;
    v.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.hovered.corner_radius = r;
    v.widgets.active.bg_fill = Color32::from_rgb(0x2b, 0x6f, 0x6a);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x2b, 0x6f, 0x6a);
    v.widgets.active.corner_radius = r;
    v.widgets.open.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(6);
    v
}

/// The check mark used in status text (`"snapshot ✓ matches"`).
pub const CHECK_MARK: char = '\u{2713}';

/// A drawn check mark for the fallback glyph rasterizer.
///
/// egui 0.37's bundled fonts (Ubuntu-Light and the icon font) have neither U+2713
/// nor U+2714, so without this the status line would show a tofu box (and
/// `egui_kittest` panics on a missing glyph). Coverage is the distance to two
/// strokes, antialiased over one pixel; the glyph stands on the baseline.
fn check_mark_glyph(font_size_px: f32) -> egui::RasterizedGlyph {
    let side = (0.8 * font_size_px).round().max(4.0);
    let n = side as usize;
    let at = |x: f32, y: f32| egui::pos2(x * side, y * side);
    let (a, b, c) = (at(0.10, 0.55), at(0.38, 0.85), at(0.92, 0.15));
    let half = (0.06 * side).max(0.7);
    let distance = |p: egui::Pos2, s: egui::Pos2, e: egui::Pos2| {
        let (se, sp) = (e - s, p - s);
        let t = (sp.dot(se) / se.length_sq()).clamp(0.0, 1.0);
        (p - (s + se * t)).length()
    };
    let mut pixels = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let d = distance(p, a, b).min(distance(p, b, c));
            let coverage = (half + 0.5 - d).clamp(0.0, 1.0);
            pixels.push(Color32::from_white_alpha((coverage * 255.0).round() as u8));
        }
    }
    let side_bearing = (0.08 * font_size_px).round();
    egui::RasterizedGlyph {
        bitmap: egui::GlyphBitmap {
            image: egui::ColorImage::new([n, n], pixels),
            offset_px: egui::vec2(side_bearing, -side),
            is_color: false,
        },
        advance_px: side + 2.0 * side_bearing,
    }
}

/// The double prime used for arc-seconds (`60″`), which the atlas pack's relief
/// label contains and egui 0.37's bundled fonts lack.
pub const DOUBLE_PRIME: char = '\u{2033}';
/// The prime used for arc-minutes and feet.
pub const PRIME: char = '\u{2032}';

/// Distance from `p` to the segment `s`..`e`.
fn segment_distance(p: egui::Pos2, s: egui::Pos2, e: egui::Pos2) -> f32 {
    let (se, sp) = (e - s, p - s);
    let t = (sp.dot(se) / se.length_sq()).clamp(0.0, 1.0);
    (p - (s + se * t)).length()
}

/// A drawn prime (`count` = 1) or double prime (`count` = 2): short slanted
/// strokes at cap height, antialiased over one pixel.
fn prime_glyph(font_size_px: f32, count: usize) -> egui::RasterizedGlyph {
    let s = font_size_px;
    let (pitch, slant, len) = (0.17 * s, 0.07 * s, 0.30 * s);
    let half = (0.045 * s).max(0.7);
    let pad = 1.0 + half;
    let n_w = (slant + pitch * (count - 1) as f32 + 2.0 * pad).ceil().max(3.0) as usize;
    let n_h = (len + 2.0 * pad).ceil().max(3.0) as usize;
    let strokes: Vec<(egui::Pos2, egui::Pos2)> = (0..count)
        .map(|k| {
            let x = pad + pitch * k as f32;
            (egui::pos2(x + slant, pad), egui::pos2(x, pad + len))
        })
        .collect();
    let mut pixels = Vec::with_capacity(n_w * n_h);
    for y in 0..n_h {
        for x in 0..n_w {
            let p = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let d = strokes.iter().map(|(a, b)| segment_distance(p, *a, *b)).fold(f32::INFINITY, f32::min);
            pixels.push(Color32::from_white_alpha(((half + 0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8));
        }
    }
    let bearing = (0.04 * s).round();
    egui::RasterizedGlyph {
        bitmap: egui::GlyphBitmap {
            image: egui::ColorImage::new([n_w, n_h], pixels),
            offset_px: egui::vec2(bearing, -0.78 * s),
            is_color: false,
        },
        advance_px: n_w as f32 + 2.0 * bearing,
    }
}

/// Apply the theme to a context. Call once at start-up; it selects dark mode,
/// sets the palette and spacing and installs the fallback glyphs for
/// [`CHECK_MARK`], [`PRIME`] and [`DOUBLE_PRIME`].
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals());
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
    });
    ctx.add_glyph_rasterizer(egui::GlyphRasterizer::new("gor_ui::check_mark", |req| {
        (req.cluster.chars().eq([CHECK_MARK])).then(|| check_mark_glyph(req.font_size_px))
    }));
    ctx.add_glyph_rasterizer(egui::GlyphRasterizer::new("gor_ui::primes", |req| {
        if req.cluster.chars().eq([DOUBLE_PRIME]) {
            Some(prime_glyph(req.font_size_px, 2))
        } else if req.cluster.chars().eq([PRIME]) {
            Some(prime_glyph(req.font_size_px, 1))
        } else {
            None
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_ramp_is_monotonic_in_input_and_clamped() {
        assert_eq!(terrain_tint(-1.0), TERRAIN_RAMP[0].1);
        assert_eq!(terrain_tint(2.0), TERRAIN_RAMP[5].1);
        assert_eq!(terrain_tint(f32::NAN), TERRAIN_RAMP[0].1);
        assert_eq!(terrain_tint(0.2), TERRAIN_RAMP[2].1);
    }

    #[test]
    fn apply_sets_dark_mode() {
        let ctx = egui::Context::default();
        apply(&ctx);
        assert_eq!(ctx.theme(), egui::Theme::Dark);
    }

    /// Non-ASCII characters in the code of this crate (string escapes and
    /// literals, comments excluded), without duplicates.
    fn non_ascii_characters_in_code() -> std::collections::BTreeSet<char> {
        let mut found = std::collections::BTreeSet::new();
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut files = Vec::new();
        // Module directories (such as `editor/`) are scanned too.
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    files.push(path);
                }
            }
        }
        for path in files {
            let text = std::fs::read_to_string(path).unwrap();
            for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
                found.extend(line.chars().filter(|c| !c.is_ascii()));
                for part in line.split("\\u{").skip(1) {
                    if let Some(hex) = part.split('}').next()
                        && let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    {
                        found.insert(c);
                    }
                }
            }
        }
        found
    }

    #[test]
    fn every_non_ascii_character_the_ui_uses_can_be_drawn() {
        // egui_kittest and a host both draw with the bundled fonts, which lack
        // some common symbols; a character that is not covered shows as a box.
        let used = non_ascii_characters_in_code();
        assert!(used.contains(&CHECK_MARK) && used.contains(&'\u{394}'), "the scan sees the escapes: {used:?}");
        let ctx = egui::Context::default();
        apply(&ctx);
        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Panic);
        let text: String = used.iter().flat_map(|c| [*c, ' ']).collect();
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.label(text.as_str());
        });
        output.textures_delta.clear(); // nothing is rendered; the pass only lays the text out
    }
}
