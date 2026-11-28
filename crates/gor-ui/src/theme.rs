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

/// Hypsometric ramp for the terrain tint, from the pack's `z_min` (0.0) to
/// `z_max` (1.0). Muted so markers stay readable on top.
pub const TERRAIN_RAMP: [(f32, Color32); 6] = [
    (0.00, Color32::from_rgb(0x2b, 0x4a, 0x5c)), // lowest: blue-grey
    (0.08, Color32::from_rgb(0x3d, 0x5e, 0x45)), // low valley: deep green
    (0.20, Color32::from_rgb(0x6b, 0x7d, 0x4f)), // plains: olive
    (0.40, Color32::from_rgb(0x9c, 0x8c, 0x62)), // hills: khaki
    (0.70, Color32::from_rgb(0x8a, 0x72, 0x5c)), // high ground: brown
    (1.00, Color32::from_rgb(0xe6, 0xe2, 0xda)), // highest: pale stone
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

/// Apply the theme to a context. Call once at start-up; it selects dark mode.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals());
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 5.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
    });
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
}
