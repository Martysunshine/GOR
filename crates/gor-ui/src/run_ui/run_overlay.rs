//! Waypoint placement on the 2D map.
//!
//! [`run_canvas_overlay`] is drawn right after [`crate::canvas2d::canvas_2d`] over the same
//! rectangle and uses the **same camera** ([`ViewState::camera`]), so a click is converted with
//! [`crate::Camera2d::to_world`], the exact inverse of what the canvas draws.
//!
//! * While a vehicle with *custom waypoints* is being placed ([`RunSetupState::placing`]), a click
//!   on empty map appends a waypoint at the clicked exercise point (rounded to the millimetre,
//!   the height the ground there plus [`RunSetupState::new_waypoint_clearance_m`]), and every waypoint has a handle
//!   that can be dragged to move it.
//! * The overlay only senses *clicks*; a drag still pans the canvas underneath (egui reports the
//!   click to the widget on top and the drag to the one below).
//! * Paths of all vehicles with custom waypoints are drawn so the author sees what was placed.

use super::RunAction;
use super::plan_draft::{AirSource, RunSetupState, WaypointDraft, default_waypoint_height_text};
use crate::theme;
use crate::view::ViewState;
use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, Ui, vec2};
use gor_core::snapshot::MotionKind;

/// Accessible name of the placement surface.
pub const OVERLAY_LABEL: &str = "Waypoint placement";
/// Radius of a waypoint handle, in points.
pub const HANDLE_RADIUS: f32 = 8.0;

fn world_to_mm(w: [f64; 2]) -> (i64, i64) {
    ((w[0] * 1_000.0).round() as i64, (w[1] * 1_000.0).round() as i64)
}

/// Draw the custom waypoint paths and, while a vehicle is being placed, handle clicks and drags.
/// Returns [`RunAction::PlanEdited`] when a waypoint was added or moved.
pub fn run_canvas_overlay(
    ui: &mut Ui,
    world: &gor_core::world::World,
    canvas_rect: Rect,
    view: &ViewState,
    state: &mut RunSetupState,
) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let painter = ui.painter_at(canvas_rect);
    let cam = view.camera;

    // --- paint every custom path ---
    for (i, v) in state.vehicles.iter().enumerate() {
        if v.motion != MotionKind::AerialWaypoints || v.aerial.source != AirSource::Custom {
            continue;
        }
        let active = state.placing == Some(i);
        let points: Vec<Option<Pos2>> = v
            .aerial
            .waypoints
            .iter()
            .map(|w| w.pos_mm().ok().map(|p| cam.to_screen(canvas_rect, p.x_mm as f64 / 1_000.0, p.y_mm as f64 / 1_000.0)))
            .collect();
        let line_color = if active { theme::AIR_PATH } else { theme::AIR_PATH.gamma_multiply(0.5) };
        let mut run: Vec<Pos2> = Vec::new();
        for p in &points {
            match p {
                Some(p) => run.push(*p),
                None => {
                    if run.len() >= 2 {
                        painter.line(std::mem::take(&mut run), Stroke::new(2.0, line_color));
                    }
                    run.clear();
                }
            }
        }
        if v.aerial.closed && run.len() >= 3 {
            run.push(run[0]);
        }
        if run.len() >= 2 {
            painter.line(run, Stroke::new(2.0, line_color));
        }
        for (j, p) in points.iter().enumerate() {
            let Some(p) = p else { continue };
            painter.circle_filled(*p, HANDLE_RADIUS - 1.0, if active { theme::DRONE } else { theme::DRONE.gamma_multiply(0.6) });
            painter.circle_stroke(*p, HANDLE_RADIUS - 1.0, Stroke::new(1.5, theme::MARKER_OUTLINE));
            painter.text(*p, Align2::CENTER_CENTER, (j + 1).to_string(), FontId::proportional(10.0), theme::MARKER_OUTLINE);
        }
    }

    // --- interaction ---
    let Some(i) = state.placing else { return actions };
    let placeable = state.vehicles.get(i).is_some_and(|v| v.motion == MotionKind::AerialWaypoints && v.aerial.source == AirSource::Custom);
    if !placeable {
        state.placing = None;
        return actions;
    }
    let base = ui.make_persistent_id(("gor.run_overlay", i));
    // First the click surface, then the handles above it.
    let surface = ui.interact(canvas_rect, base.with("surface"), Sense::click()).accessible_name(OVERLAY_LABEL);
    let mut moved = false;
    let mut drag_done = false;
    let count = state.vehicles[i].aerial.waypoints.len();
    for j in 0..count {
        let Ok(pos) = state.vehicles[i].aerial.waypoints[j].pos_mm() else { continue };
        let at = cam.to_screen(canvas_rect, pos.x_mm as f64 / 1_000.0, pos.y_mm as f64 / 1_000.0);
        if !canvas_rect.contains(at) {
            continue;
        }
        let handle = Rect::from_center_size(at, vec2(2.0 * HANDLE_RADIUS, 2.0 * HANDLE_RADIUS));
        let r = ui.interact(handle, base.with(("handle", j)), Sense::drag()).accessible_name(format!("Waypoint {} handle", j + 1));
        if r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let (x_mm, y_mm) = world_to_mm(cam.to_world(canvas_rect, p));
            let w = &mut state.vehicles[i].aerial.waypoints[j];
            *w = WaypointDraft {
                x_m: gor_core::units::format_decimal(x_mm, 3, 0),
                y_m: gor_core::units::format_decimal(y_mm, 3, 0),
                ..w.clone()
            };
            moved = true;
        }
        if r.drag_stopped() {
            drag_done = true;
        }
    }
    // Keep the 'edited' notice to the end of a drag, not every frame of it.
    if drag_done {
        actions.push(RunAction::PlanEdited);
    }
    let _ = moved;
    if surface.clicked()
        && let Some(p) = surface.interact_pointer_pos()
    {
        let (x_mm, y_mm) = world_to_mm(cam.to_world(canvas_rect, p));
        let z = default_waypoint_height_text(world, x_mm, y_mm, &state.new_waypoint_clearance_m);
        state.vehicles[i].aerial.waypoints.push(WaypointDraft::at_mm(x_mm, y_mm, &z));
        actions.push(RunAction::PlanEdited);
    }
    // A status line on the map, so the author knows clicks place waypoints.
    let note = format!("Placing waypoints for vehicle {}: click the map to add, drag a handle to move.", i + 1);
    let galley = painter.layout_no_wrap(note, FontId::proportional(12.0), theme::TEXT);
    let box_rect = Align2::CENTER_TOP.anchor_size(canvas_rect.center_top() + vec2(0.0, 12.0), galley.size());
    painter.rect_filled(box_rect.expand(4.0), 3.0, theme::OVERLAY_BG);
    painter.galley(box_rect.min, galley, theme::TEXT);
    actions
}
