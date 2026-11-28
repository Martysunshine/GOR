//! The "Select field" tool: pointer handling and the rectangle overlay on the map.
//!
//! Dragging on empty map draws a new rectangle, dragging inside it moves it, dragging a
//! corner handle resizes it (the opposite corner stays fixed), and a click selects the
//! default 6 km square centred there. All geometry is in [`super::field`]; this file maps
//! pointer positions to lon/lat through the atlas camera and back.

use super::field::FieldRect;
use super::state::{Drag, Tool};
use crate::atlas_state::AtlasState;
use crate::theme;
use egui::{Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Response, Stroke, StrokeKind, Ui, vec2};
use gor_atlas::LonLat;

/// Radius within which a corner handle is grabbed, points.
pub const HANDLE_PT: f32 = 10.0;

/// Screen rectangle of a field.
pub fn screen_rect(state: &AtlasState, viewport: Rect, r: &FieldRect) -> Rect {
    Rect::from_two_pos(
        state.lonlat_to_screen(viewport, LonLat::new(r.west, r.north)),
        state.lonlat_to_screen(viewport, LonLat::new(r.east, r.south)),
    )
}

/// The corner (as lon, lat) opposite to the screen corner nearest `p`, if `p` is within the
/// grab radius of one of the four corners.
pub fn corner_hit(state: &AtlasState, viewport: Rect, r: &FieldRect, p: Pos2) -> Option<(f64, f64)> {
    let s = screen_rect(state, viewport, r);
    let corners = [
        (s.left_top(), (r.east, r.south)),     // grabbing NW: SE stays fixed
        (s.right_top(), (r.west, r.south)),    // NE: SW fixed
        (s.left_bottom(), (r.east, r.north)),  // SW: NE fixed
        (s.right_bottom(), (r.west, r.north)), // SE: NW fixed
    ];
    corners
        .into_iter()
        .map(|(c, anchor)| (c.distance(p), anchor))
        .filter(|(d, _)| *d <= HANDLE_PT)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, a)| a)
}

/// Pointer handling for the select tool. Call once per frame with the map's response.
/// Returns whether the pointer is being used by the tool (so the map must not pan).
pub fn handle_input(ui: &Ui, response: &Response, viewport: Rect, state: &mut AtlasState) -> bool {
    if state.map.tool != Tool::Select {
        state.map.drag = None;
        return false;
    }
    let at = |state: &AtlasState, p: Pos2| -> (f64, f64) {
        let ll = state.screen_to_lonlat(viewport, p);
        (ll.lon, ll.lat)
    };
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    if response.drag_started()
        && let Some(press) = ui.input(|i| i.pointer.press_origin())
    {
        let field = state.map.field;
        let here = at(state, press);
        state.map.drag = Some(match field {
            Some(r) => {
                if let Some(anchor) = corner_hit(state, viewport, &r, press) {
                    Drag::Resize { anchor }
                } else if screen_rect(state, viewport, &r).contains(press) {
                    let (clat, clon) = r.centre();
                    Drag::Move { grab: (here.0 - clon, here.1 - clat) }
                } else {
                    Drag::New { anchor: here }
                }
            }
            None => Drag::New { anchor: here },
        });
    }
    if response.dragged()
        && let (Some(drag), Some(p)) = (state.map.drag, response.interact_pointer_pos())
    {
        let cur = at(state, p);
        match drag {
            Drag::New { anchor } | Drag::Resize { anchor } => {
                let (r, note) = FieldRect::from_corners(anchor, cur);
                state.map.set_field(r, note);
            }
            Drag::Move { grab } => {
                if let Some(r) = state.map.field {
                    let (clat, clon) = r.centre();
                    let moved = r.moved(cur.0 - grab.0 - clon, cur.1 - grab.1 - clat);
                    state.map.set_field(moved, None);
                }
            }
        }
    }
    if response.drag_stopped() {
        state.map.drag = None;
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        let (lon, lat) = at(state, p);
        state.map.select_default_at(lat, lon);
    }
    true
}

/// Draw the rectangle, its handles and its size label.
pub fn draw_field(painter: &Painter, state: &AtlasState, viewport: Rect) {
    let Some(r) = state.map.field else { return };
    let s = screen_rect(state, viewport, &r);
    let accent = theme::ACCENT;
    painter.rect_filled(s, 0.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 48));
    painter.rect_stroke(s, 0.0, Stroke::new(2.0, accent), StrokeKind::Middle);
    for c in [s.left_top(), s.right_top(), s.left_bottom(), s.right_bottom()] {
        let h = Rect::from_center_size(c, vec2(9.0, 9.0));
        painter.rect(h, 1.0, Color32::WHITE, Stroke::new(1.5, accent), StrokeKind::Middle);
    }
    let label = r.size_label();
    let font = FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(label, font, Color32::WHITE);
    let pos = s.center_top() + vec2(0.0, -6.0);
    let box_r = Align2::CENTER_BOTTOM.anchor_size(pos, galley.size()).expand2(vec2(5.0, 2.0));
    painter.rect_filled(box_r, 3.0, Color32::from_rgba_unmultiplied(0x10, 0x30, 0x2e, 220));
    painter.galley(box_r.min + vec2(5.0, 2.0), galley, Color32::WHITE);
}
