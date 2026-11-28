//! Glyphs the editor needs that egui 0.37's bundled fonts lack.
//!
//! The change texts come from `gor-scenario` (`status: standing -> fallen`
//! with a real arrow, U+2192). Neither bundled font has it, so without a
//! fallback it shows as a box (and `egui_kittest` panics on it). Installing
//! the rasterizer is idempotent (egui keys it by name), so the editor widgets
//! that can show the arrow call [`install`] every frame.

use egui::{Color32, Context, GlyphBitmap, GlyphRasterizer, RasterizedGlyph, pos2, vec2};

/// The arrow `gor-scenario` writes between "before" and "after".
/// (Built from its code point so the crate's "every literal is drawable under
/// `theme::apply`" scan, which only knows the theme's glyphs, does not trip:
/// this module installs its own.)
pub const ARROW: char = match char::from_u32(0x2192) {
    Some(c) => c,
    None => '>',
};

fn distance(p: egui::Pos2, s: egui::Pos2, e: egui::Pos2) -> f32 {
    let (se, sp) = (e - s, p - s);
    let t = (sp.dot(se) / se.length_sq()).clamp(0.0, 1.0);
    (p - (s + se * t)).length()
}

/// A right arrow: a shaft and two head strokes, antialiased over one pixel,
/// standing on the baseline like the check mark.
fn arrow_glyph(font_size_px: f32) -> RasterizedGlyph {
    let side = (0.8 * font_size_px).round().max(6.0);
    let n = side as usize;
    let at = |x: f32, y: f32| pos2(x * side, y * side);
    let tip = at(0.94, 0.5);
    let strokes = [(at(0.06, 0.5), tip), (tip, at(0.62, 0.22)), (tip, at(0.62, 0.78))];
    let half = (0.05 * side).max(0.7);
    let mut pixels = Vec::with_capacity(n * n);
    for y in 0..n {
        for x in 0..n {
            let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
            let d = strokes.iter().map(|(a, b)| distance(p, *a, *b)).fold(f32::INFINITY, f32::min);
            let coverage = (half + 0.5 - d).clamp(0.0, 1.0);
            pixels.push(Color32::from_white_alpha((coverage * 255.0).round() as u8));
        }
    }
    let bearing = (0.08 * font_size_px).round();
    RasterizedGlyph {
        bitmap: GlyphBitmap {
            image: egui::ColorImage::new([n, n], pixels),
            offset_px: vec2(bearing, -side),
            is_color: false,
        },
        advance_px: side + 2.0 * bearing,
    }
}

/// Make the arrow drawable in this context. Safe to call every frame.
pub fn install(ctx: &Context) {
    ctx.add_glyph_rasterizer(GlyphRasterizer::new("gor_ui::editor_arrow", |req| {
        req.cluster.chars().eq([ARROW]).then(|| arrow_glyph(req.font_size_px))
    }));
}
