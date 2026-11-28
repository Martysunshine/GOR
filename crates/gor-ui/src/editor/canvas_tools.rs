//! The map overlay of the editor.
//!
//! [`editor_canvas_overlay`] is called **after** [`crate::canvas2d::canvas_2d`]
//! over the same rectangle. It draws the editor-only marks (changed objects,
//! highlights, the brush preview, the drag ghost) and turns clicks and drags
//! into commands for the active tool.
//!
//! It reads the pointer itself instead of registering a widget: the canvas
//! already owns drag-to-pan and scroll-to-zoom, and a second interactive
//! widget over the same rectangle would take them away. A *click* is a press
//! and release less than [`CLICK_SLOP_PT`] apart, so a drag still pans.
//!
//! The screen position of the pointer is mapped with the same camera maths as
//! the canvas ([`crate::view::Camera2d::to_world`]); [`screen_to_world_mm`] is
//! a thin rounding wrapper over it.

use super::fields::emit_validated;
use super::{ChangeRef, DragState, EditorAction, EditorState, EditorTool, EditorView};
use crate::pick::{DEFAULT_PICK_RADIUS_PT, distance_to_footprint_m, entity_footprint_m};
use crate::theme;
use crate::view::{Camera2d, ViewState};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape as EguiShape, Stroke, Ui, vec2};
use gor_core::entity::{Entity, EntityKind, Shape};
use gor_core::geom::{PointMm, distance_um};
use gor_core::ids::{EntityId, SegmentId};
use gor_core::snapshot::Selection;
use gor_core::world::World;
use gor_scenario::{Brush, EditCommand, FieldError, plan_brush};

/// A press and release closer than this (screen points) is a click, not a drag.
pub const CLICK_SLOP_PT: f32 = 4.0;
/// How close to the road (screen points) a click picks a segment.
pub const SEGMENT_PICK_PT: f32 = 12.0;

fn m(v: i64) -> f64 {
    v as f64 / 1_000.0
}

/// The exercise point (whole millimetres) under a screen position of a canvas
/// drawn in `rect` with `camera`. East is larger `x`, north is larger `y`.
pub fn screen_to_world_mm(camera: &Camera2d, rect: Rect, p: Pos2) -> PointMm {
    let w = camera.to_world(rect, p);
    PointMm::new((w[0] * 1_000.0).round() as i64, (w[1] * 1_000.0).round() as i64)
}

/// The default shape of a newly placed object of `kind`:
/// building 10 x 8 x 6 m, tower mast 30 m with 0.4 m radius, depot 24 x 16 x 5 m,
/// barrier 6 x 0.3 x 1 m, debris pile radius 2 m and height 1 m.
pub fn default_shape(kind: EntityKind) -> Shape {
    match kind {
        EntityKind::Building => Shape::Box { length_mm: 10_000, width_mm: 8_000, height_mm: 6_000 },
        EntityKind::UtilityTower => Shape::Mast { height_mm: 30_000, radius_mm: 400 },
        EntityKind::Depot => Shape::Box { length_mm: 24_000, width_mm: 16_000, height_mm: 5_000 },
        EntityKind::Barrier => Shape::Box { length_mm: 6_000, width_mm: 300, height_mm: 1_000 },
        EntityKind::Debris => Shape::Pile { radius_mm: 2_000, height_mm: 1_000 },
    }
}

/// The object the Add tool places: default shape and status, optional height.
pub fn default_entity(kind: EntityKind, id: EntityId, pos: PointMm, height_mm: Option<i64>) -> Entity {
    let mut shape = default_shape(kind);
    if let Some(h) = height_mm {
        match &mut shape {
            Shape::Box { height_mm, .. }
            | Shape::Mast { height_mm, .. }
            | Shape::Pile { height_mm, .. }
            | Shape::Asset { height_mm, .. } => *height_mm = h,
        }
    }
    let name = if kind == EntityKind::Debris { "Debris pile" } else { kind.label() };
    Entity { id, kind, name: name.to_string(), pos, yaw_mdeg: 0, shape, status: kind.default_status() }
}

/// The object whose footprint is nearest to `p` and within `limit_m` metres.
pub fn pick_entity_at(world: &World, p: PointMm, limit_m: f64) -> Option<EntityId> {
    let pm = [m(p.x_mm), m(p.y_mm)];
    world
        .entities
        .values()
        .map(|e| (distance_to_footprint_m(e, pm), &e.id))
        .filter(|(d, _)| d.is_finite() && *d <= limit_m)
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)))
        .map(|(_, id)| id.clone())
}

/// The road segment under `p`: the nearest route point within `limit_m`, and
/// the segment that owns its chainage (`Route::segment_at(nearest chainage)`).
/// Returns the segment and that chainage in micrometres.
pub fn pick_segment_at(world: &World, p: PointMm, limit_m: f64) -> Option<(SegmentId, i64)> {
    world
        .routes
        .values()
        .filter_map(|route| {
            let chainage = route.nearest_chainage_um(p);
            let d_um = distance_um(p, route.point_at(chainage));
            let d_m = d_um as f64 / 1_000_000.0;
            (d_m <= limit_m).then(|| (d_um, route.segment_at(chainage).id.clone(), chainage))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, id, c)| (id, c))
}

/// Plan the brush the tool would apply at `center`.
pub fn plan_tool_brush(ev: &EditorView, st: &EditorState, center: PointMm) -> Result<EditCommand, Vec<FieldError>> {
    let radius_mm = st.brush_radius_mm().map_err(|e| vec![e])?;
    let delta_mm = st.brush_delta_mm().map_err(|e| vec![e])?;
    plan_brush(
        ev.world,
        &Brush { command_id: (ev.next_command_id)(0), center, radius_mm, delta_mm, falloff: st.brush_falloff },
    )
}

/// Draw the editor marks over the canvas and turn the pointer into commands.
/// Returns the actions of this frame (usually none).
pub fn editor_canvas_overlay(
    ui: &mut Ui,
    canvas_rect: Rect,
    view: &ViewState,
    ev: &EditorView,
    st: &mut EditorState,
) -> Vec<EditorAction> {
    let mut out = Vec::new();
    let cam = view.camera;
    let painter = ui.painter_at(canvas_rect);

    draw_marks(&painter, canvas_rect, &cam, view, ev, st);

    let (pressed, released, down, pos) = ui.input(|i| {
        (
            i.pointer.button_pressed(egui::PointerButton::Primary),
            i.pointer.button_released(egui::PointerButton::Primary),
            i.pointer.primary_down(),
            i.pointer.latest_pos(),
        )
    });
    let over = pos.filter(|p| canvas_rect.contains(*p) && ui.rect_contains_pointer(canvas_rect));
    let limit_pt = |pt: f32| f64::from(pt) * cam.m_per_pt;

    // Tool previews follow the cursor.
    if let Some(p) = over {
        let at = screen_to_world_mm(&cam, canvas_rect, p);
        match st.tool {
            EditorTool::RaiseTerrain | EditorTool::LowerTerrain => {
                st.last_point = Some(at);
                draw_brush_preview(&painter, canvas_rect, &cam, ev, st, at);
            }
            EditorTool::AddObject => draw_add_ghost(&painter, &cam, canvas_rect, st, at),
            EditorTool::CloseSegment | EditorTool::ReopenSegment => {
                if let Some((seg, _)) = pick_segment_at(ev.world, at, limit_pt(SEGMENT_PICK_PT)) {
                    draw_segment(&painter, &cam, canvas_rect, ev.world, &seg, Stroke::new(9.0, theme::ACCENT.gamma_multiply(0.55)));
                }
            }
            _ => {}
        }
    }

    // Press: start of a click, or of a Move drag on the selected object.
    if pressed
        && let Some(p) = over
    {
        st.press = Some(p);
        if st.tool == EditorTool::Move
            && let Some(Selection::Entity(id)) = &view.selection
            && let Some(e) = ev.world.entities.get(id)
        {
            let at = screen_to_world_mm(&cam, canvas_rect, p);
            if distance_to_footprint_m(e, [m(at.x_mm), m(at.y_mm)]) <= limit_pt(DEFAULT_PICK_RADIUS_PT) {
                st.drag = Some(DragState {
                    entity: id.clone(),
                    from: e.pos,
                    to: e.pos,
                    grab_offset_mm: (e.pos.x_mm - at.x_mm, e.pos.y_mm - at.y_mm),
                });
            }
        }
    }

    // While dragging: the object follows the pointer.
    if let (Some(drag), Some(p)) = (st.drag.as_mut(), pos)
        && down
    {
        let at = screen_to_world_mm(&cam, canvas_rect, p);
        drag.to = PointMm::new(at.x_mm + drag.grab_offset_mm.0, at.y_mm + drag.grab_offset_mm.1);
    }

    if released {
        if let Some(mut drag) = st.drag.take() {
            if let Some(p) = pos {
                // The release position is the final one (no frame lag).
                let at = screen_to_world_mm(&cam, canvas_rect, p);
                drag.to = PointMm::new(at.x_mm + drag.grab_offset_mm.0, at.y_mm + drag.grab_offset_mm.1);
            }
            if drag.to != drag.from {
                let cmd = EditCommand::MoveEntity {
                    command_id: (ev.next_command_id)(0),
                    entity_id: drag.entity,
                    pos: drag.to,
                    yaw_mdeg: None,
                };
                emit_validated(ev, st, cmd, &mut out);
            }
            st.press = None;
        } else if let (Some(origin), Some(p)) = (st.press.take(), pos)
            && (p - origin).length() <= CLICK_SLOP_PT
            && canvas_rect.contains(p)
            && ui.rect_contains_pointer(canvas_rect)
        {
            let at = screen_to_world_mm(&cam, canvas_rect, p);
            click(ev, st, at, &cam, &mut out);
        }
    }
    out
}

/// A click at `at` with the active tool.
fn click(ev: &EditorView, st: &mut EditorState, at: PointMm, cam: &Camera2d, out: &mut Vec<EditorAction>) {
    match st.tool {
        EditorTool::Select | EditorTool::Move | EditorTool::SetStatus => {}
        EditorTool::AddObject => {
            st.last_point = Some(at);
            let height = match st.add_height_mm() {
                Ok(h) => h,
                Err(e) => {
                    st.errors = vec![e];
                    return;
                }
            };
            let kind = st.add_kind;
            let entity = default_entity(kind, (ev.next_entity_id)(kind), at, height);
            let cmd = EditCommand::AddEntity { command_id: (ev.next_command_id)(0), entity };
            // A placed object never closes a road: this is the only command.
            emit_validated(ev, st, cmd, out);
        }
        EditorTool::Delete => {
            if let Some(id) = pick_entity_at(ev.world, at, f64::from(DEFAULT_PICK_RADIUS_PT) * cam.m_per_pt) {
                let cmd = EditCommand::RemoveEntity { command_id: (ev.next_command_id)(0), entity_id: id };
                emit_validated(ev, st, cmd, out);
            }
        }
        EditorTool::CloseSegment | EditorTool::ReopenSegment => {
            if let Some((segment_id, _)) = pick_segment_at(ev.world, at, f64::from(SEGMENT_PICK_PT) * cam.m_per_pt) {
                st.selected_segment = Some(segment_id.clone());
                let command_id = (ev.next_command_id)(0);
                let cmd = if st.tool == EditorTool::CloseSegment {
                    EditCommand::CloseSegment { command_id, segment_id }
                } else {
                    EditCommand::ReopenSegment { command_id, segment_id }
                };
                emit_validated(ev, st, cmd, out);
            }
        }
        EditorTool::RaiseTerrain | EditorTool::LowerTerrain => {
            st.last_point = Some(at);
            match plan_tool_brush(ev, st, at) {
                Ok(cmd) => {
                    emit_validated(ev, st, cmd, out);
                }
                Err(errors) => st.errors = errors,
            }
        }
    }
}

// ---------------------------------------------------------------- drawing

fn footprint_screen(cam: &Camera2d, rect: Rect, e: &Entity) -> Vec<Pos2> {
    entity_footprint_m(e).iter().map(|c| cam.to_screen(rect, c[0], c[1])).collect()
}

/// An outline around an object that stays visible when it is far smaller than a point.
fn outline_entity(painter: &Painter, cam: &Camera2d, rect: Rect, e: &Entity, stroke: Stroke, dashed: bool) {
    let pts = footprint_screen(cam, rect, e);
    if dashed {
        let mut closed = pts.clone();
        closed.push(pts[0]);
        let mut shapes = Vec::new();
        EguiShape::dashed_line_many(&closed, stroke, 5.0, 4.0, &mut shapes);
        painter.extend(shapes);
    } else {
        painter.add(EguiShape::closed_line(pts, stroke));
    }
    let r = (e.bounding_radius_mm() as f64 / 1_000.0 / cam.m_per_pt) as f32;
    painter.circle_stroke(cam.mm_to_screen(rect, e.pos), r.max(7.0) + 3.0, stroke);
}

fn draw_segment(painter: &Painter, cam: &Camera2d, rect: Rect, world: &World, id: &SegmentId, stroke: Stroke) {
    let Some((route, index)) = world.route_of_segment(id) else { return };
    let seg = &route.segments()[index];
    let pts: Vec<Pos2> = route.vertices()[seg.first_vertex as usize..=seg.last_vertex as usize]
        .iter()
        .map(|v| cam.mm_to_screen(rect, *v))
        .collect();
    painter.add(EguiShape::line(pts, stroke));
}

/// Draw one change entry on the map.
fn draw_change(painter: &Painter, cam: &Camera2d, rect: Rect, ev: &EditorView, r: &ChangeRef, stroke: Stroke) {
    let changes = ev.compare_changes();
    let both = [ev.changes, changes, ev.unsaved_changes.unwrap_or(&super::NO_CHANGES)];
    match r {
        ChangeRef::Entity(id) => {
            for set in both {
                if let Some(c) = set.entities.iter().find(|c| &c.entity_id == id) {
                    match (&c.after, &c.before) {
                        (Some(e), _) => outline_entity(painter, cam, rect, e, stroke, false),
                        (None, Some(e)) => outline_entity(painter, cam, rect, e, stroke, true),
                        (None, None) => {}
                    }
                    return;
                }
            }
        }
        ChangeRef::Closure(id) => draw_segment(painter, cam, rect, ev.world, id, Stroke::new(stroke.width + 6.0, stroke.color)),
        ChangeRef::Terrain => {
            for set in both {
                if let Some(t) = &set.terrain {
                    let r = Rect::from_two_pos(cam.mm_to_screen(rect, t.bounds.min), cam.mm_to_screen(rect, t.bounds.max));
                    painter.rect_stroke(r.expand(4.0), 2.0, stroke, egui::StrokeKind::Outside);
                    return;
                }
            }
        }
    }
}

fn draw_marks(painter: &Painter, rect: Rect, cam: &Camera2d, view: &ViewState, ev: &EditorView, st: &EditorState) {
    if st.show_changed {
        let stroke = Stroke::new(2.0, theme::WARN);
        for c in &ev.changes.entities {
            draw_change(painter, cam, rect, ev, &ChangeRef::Entity(c.entity_id.clone()), stroke);
        }
        for c in &ev.changes.closures {
            draw_change(painter, cam, rect, ev, &ChangeRef::Closure(c.segment_id.clone()), Stroke::new(2.0, theme::WARN.gamma_multiply(0.5)));
        }
        if ev.changes.terrain.is_some() {
            draw_change(painter, cam, rect, ev, &ChangeRef::Terrain, stroke);
        }
    }
    if st.show_highlights {
        for r in &st.highlight {
            draw_change(painter, cam, rect, ev, r, Stroke::new(3.0, theme::ACCENT));
        }
    }
    if let Some(seg) = &st.selected_segment
        && matches!(st.tool, EditorTool::CloseSegment | EditorTool::ReopenSegment)
    {
        draw_segment(painter, cam, rect, ev.world, seg, Stroke::new(9.0, Color32::from_white_alpha(70)));
    }
    if let Some(Selection::Entity(id)) = &view.selection
        && st.tool == EditorTool::Move
        && let Some(e) = ev.world.entities.get(id)
    {
        painter.circle_stroke(cam.mm_to_screen(rect, e.pos), 14.0, Stroke::new(1.5, theme::SELECTION));
    }
    if let Some(drag) = &st.drag
        && let Some(e) = ev.world.entities.get(&drag.entity)
    {
        let mut ghost = e.clone();
        ghost.pos = drag.to;
        outline_entity(painter, cam, rect, &ghost, Stroke::new(2.0, theme::ACCENT), true);
        painter.line_segment(
            [cam.mm_to_screen(rect, drag.from), cam.mm_to_screen(rect, drag.to)],
            Stroke::new(1.0, theme::ACCENT),
        );
    }
}

fn draw_add_ghost(painter: &Painter, cam: &Camera2d, rect: Rect, st: &EditorState, at: PointMm) {
    let height = st.add_height_mm().ok().flatten();
    let ghost = default_entity(st.add_kind, EntityId::new("ghost").expect("a valid id"), at, height);
    let color = theme::entity_color(st.add_kind);
    outline_entity(painter, cam, rect, &ghost, Stroke::new(1.5, color), true);
    painter.circle_filled(cam.mm_to_screen(rect, at), 3.0, color);
}

fn draw_brush_preview(painter: &Painter, rect: Rect, cam: &Camera2d, ev: &EditorView, st: &EditorState, at: PointMm) {
    let Ok(radius_mm) = st.brush_radius_mm() else { return };
    let centre = cam.mm_to_screen(rect, at);
    let r_pt = (radius_mm as f64 / 1_000.0 / cam.m_per_pt) as f32;
    // Red when the circle leaves the loaded terrain (the click would be refused).
    let inside = ev.world.terrain.bounds().is_some_and(|b| {
        at.x_mm - radius_mm >= b.min.x_mm
            && at.x_mm + radius_mm <= b.max.x_mm
            && at.y_mm - radius_mm >= b.min.y_mm
            && at.y_mm + radius_mm <= b.max.y_mm
    });
    let color = if inside { theme::ACCENT } else { theme::ERROR };
    painter.circle_filled(centre, r_pt, color.gamma_multiply(0.18));
    painter.circle_stroke(centre, r_pt, Stroke::new(2.0, color));
    painter.circle_filled(centre, 2.5, color);
    let sign = if st.tool == EditorTool::LowerTerrain { "-" } else { "+" };
    let text = format!("{sign}{} m, r {} m", st.brush_delta_text.trim().trim_start_matches('-'), st.brush_radius_text.trim());
    painter.text(centre + vec2(0.0, -r_pt - 6.0), Align2::CENTER_BOTTOM, text, FontId::proportional(12.0), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture_world;
    use gor_core::entity::EntityStatus;
    use gor_core::geom::PointMm;

    #[test]
    fn screen_and_world_round_trip_with_east_right_and_north_up() {
        let cam = Camera2d::new([400.0, 400.0], 0.5);
        let rect = crate::view::viewport_of_size(800.0, 600.0);
        let p = PointMm::new(123_456, 654_321);
        let s = cam.mm_to_screen(rect, p);
        let back = screen_to_world_mm(&cam, rect, s);
        // One screen point is 500 mm; f32 positions add a few mm of rounding.
        assert!((back.x_mm - p.x_mm).abs() <= 10 && (back.y_mm - p.y_mm).abs() <= 10, "{back:?} vs {p:?}");
        let east = screen_to_world_mm(&cam, rect, s + vec2(10.0, 0.0));
        let north = screen_to_world_mm(&cam, rect, s + vec2(0.0, -10.0));
        assert!(east.x_mm > back.x_mm && north.y_mm > back.y_mm);
    }

    #[test]
    fn default_shapes_follow_the_brief() {
        assert_eq!(default_shape(EntityKind::Building), Shape::Box { length_mm: 10_000, width_mm: 8_000, height_mm: 6_000 });
        assert_eq!(default_shape(EntityKind::UtilityTower), Shape::Mast { height_mm: 30_000, radius_mm: 400 });
        assert_eq!(default_shape(EntityKind::Depot), Shape::Box { length_mm: 24_000, width_mm: 16_000, height_mm: 5_000 });
        assert_eq!(default_shape(EntityKind::Barrier), Shape::Box { length_mm: 6_000, width_mm: 300, height_mm: 1_000 });
        assert_eq!(default_shape(EntityKind::Debris), Shape::Pile { radius_mm: 2_000, height_mm: 1_000 });
        for kind in EntityKind::ALL {
            let e = default_entity(kind, EntityId::new("x-1").unwrap(), PointMm::from_m(1, 1), None);
            e.validate().unwrap();
            assert_eq!(e.status, kind.default_status());
        }
        let tall = default_entity(EntityKind::Building, EntityId::new("x-1").unwrap(), PointMm::from_m(1, 1), Some(9_000));
        assert_eq!(tall.shape, Shape::Box { length_mm: 10_000, width_mm: 8_000, height_mm: 9_000 });
        assert_eq!(default_entity(EntityKind::UtilityTower, EntityId::new("x-1").unwrap(), PointMm::from_m(1, 1), None).status, EntityStatus::Standing);
    }

    #[test]
    fn the_segment_under_the_cursor_comes_from_the_nearest_chainage() {
        let w = fixture_world();
        // 300 m along the first road leg is inside seg-1 (200..400 m of chainage).
        let (seg, chainage) = pick_segment_at(&w, PointMm::from_m(350, 152), 5.0).unwrap();
        assert_eq!(seg.as_str(), "seg-1");
        assert!((chainage - 300_000_000).abs() < 3_000_000);
        // Too far from the road: nothing.
        assert!(pick_segment_at(&w, PointMm::from_m(350, 300), 5.0).is_none());
    }

    #[test]
    fn objects_are_picked_by_footprint() {
        let w = fixture_world();
        assert_eq!(pick_entity_at(&w, PointMm::from_m(200, 300), 1.0).unwrap().as_str(), "building-1");
        // The fallen tower is picked along its toppled strip, 10 m from its base.
        assert_eq!(pick_entity_at(&w, PointMm::from_m(500, 460), 1.0).unwrap().as_str(), "tower-2");
        assert!(pick_entity_at(&w, PointMm::from_m(700, 700), 1.0).is_none());
    }
}
