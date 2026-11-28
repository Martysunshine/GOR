//! Colours of the run screens: timeline markers, mode segments, row highlights. They sit next to
//! [`crate::theme`]'s palette and reuse its constants wherever one fits.

use crate::theme;
use egui::Color32;
use gor_core::snapshot::VehicleMode;

/// Shading of a telemetry outage on the timeline strip.
pub const OUTAGE_SHADE: Color32 = Color32::from_rgba_premultiplied(0x5a, 0x1c, 0x1c, 0x90);
/// Outline of the outage shading.
pub const OUTAGE_EDGE: Color32 = Color32::from_rgb(0xc8, 0x5a, 0x5a);
/// A captured observation (dot).
pub const MARK_CAPTURED: Color32 = theme::TEXT;
/// A delivered observation (check mark).
pub const MARK_DELIVERED: Color32 = theme::OK;
/// An observation held on board (hollow circle).
pub const MARK_QUEUED: Color32 = theme::WARN;
/// An observation lost to a full buffer (cross).
pub const MARK_LOST: Color32 = theme::ERROR;
/// The replay cursor.
pub const CURSOR: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
/// Background of the timeline strip.
pub const STRIP_BG: Color32 = Color32::from_rgb(0x15, 0x1a, 0x20);
/// Row highlight for the observation or event at the replay cursor.
pub const ROW_AT_CURSOR: Color32 = Color32::from_rgba_premultiplied(0x1c, 0x4a, 0x47, 0xa0);

/// Colour of a vehicle mode segment on the timeline.
pub fn mode_color(mode: VehicleMode) -> Color32 {
    match mode {
        VehicleMode::Moving => Color32::from_rgb(0x3f, 0x8f, 0x6b),
        VehicleMode::Inspecting => Color32::from_rgb(0x4c, 0xc9, 0xf0),
        VehicleMode::PausedOutage => theme::WARN,
        VehicleMode::Blocked => theme::ERROR,
        VehicleMode::Exhausted => Color32::from_rgb(0xb0, 0x6a, 0xd8),
        VehicleMode::Waiting | VehicleMode::Finished => Color32::from_rgb(0x5a, 0x66, 0x72),
    }
}

/// Whether the timeline calls attention to this mode (paused, blocked, exhausted).
pub fn is_notable_mode(mode: VehicleMode) -> bool {
    matches!(mode, VehicleMode::PausedOutage | VehicleMode::Blocked | VehicleMode::Exhausted)
}
