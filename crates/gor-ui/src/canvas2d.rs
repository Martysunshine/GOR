//! The 2D canvas: the authored world plus the current snapshot, north up.
//!
//! Static content (relief, road, markers, stops, landmarks, objects, air
//! paths) comes from the [`World`]; vehicles come **only** from the
//! [`WorldSnapshot`], the same value the 3D view and the headless runner use.
//!
//! Interaction (all view-only except picking, which emits
//! [`UiAction::Select`]):
//! * drag = pan, scroll / pinch = zoom about the cursor,
//! * click = pick ([`crate::pick::pick_2d`]), double-click = centre on the point.
//!
//! Drawing is culled to the visible rectangle, relief textures are cached per
//! chunk and kilometre labels are thinned when they would overlap, so an
//! 80 km corridor stays cheap.

use crate::actions::UiAction;
use crate::pick::{DEFAULT_PICK_RADIUS_PT, entity_footprint_m, pick_2d};
use crate::relief::{self, ReliefCache};
use crate::theme;
use crate::view::{Camera2d, HoverReadout, ViewState, route_bounds_m};
use std::cell::RefCell;

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use gor_core::entity::{EntityKind, EntityStatus, Shape as EntityShape};
use gor_core::geom::PointMm;
use gor_core::snapshot::{MotionKind, Selection, VehicleMode, VehicleState, WorldSnapshot};
use gor_core::world::World;

/// Accessible name of the canvas widget.
pub const CANVAS_LABEL: &str = "2D map";

/// Frames after the first fit during which a resized canvas is fitted again.
const SETTLE_FRAMES: u32 = 600;

const MICROMETRES_PER_KM: i64 = 1_000_000_000;

fn m(v: i64) -> f64 {
    v as f64 / 1_000.0
}

/// Fit everything worth seeing: all routes, else the loaded terrain.
pub fn fit_world(view: &mut ViewState, world: &World) {
    let mut bounds: Option<([f64; 2], [f64; 2])> = None;
    for r in world.routes.values() {
        if let Some((a, b)) = route_bounds_m(r) {
            bounds = Some(match bounds {
                None => (a, b),
                Some((lo, hi)) => ([lo[0].min(a[0]), lo[1].min(a[1])], [hi[0].max(b[0]), hi[1].max(b[1])]),
            });
        }
    }
    if bounds.is_none()
        && let Some(t) = world.terrain.bounds()
    {
        bounds = Some(([m(t.min.x_mm), m(t.min.y_mm)], [m(t.max.x_mm), m(t.max.y_mm)]));
    }
    if let Some((lo, hi)) = bounds {
        view.fit_rect(lo, hi);
    }
}

/// Unit direction of travel of a vehicle in exercise coordinates, derived from
/// the authored path it is on (the snapshot does not carry a heading). `None`
/// if the vehicle's position is not on any path at its progress.
pub fn vehicle_heading(world: &World, v: &VehicleState) -> Option<[f64; 2]> {
    let dir = match v.motion {
        MotionKind::AerialWaypoints => world.air_paths.values().find_map(|p| {
            let len = p.length_um();
            if len <= 0 {
                return None;
            }
            let at = if p.is_closed() { v.progress_um.rem_euclid(len) } else { v.progress_um.clamp(0, len) };
            (p.point_at(at) == v.pos).then(|| p.direction_at(at))
        }),
        MotionKind::GroundRoad => world
            .routes
            .values()
            .find_map(|r| (r.point_at(v.progress_um) == v.pos.xy()).then(|| r.direction_at(v.progress_um))),
    }?;
    let (dx, dy) = (dir.0 as f64, dir.1 as f64);
    let len = dx.hypot(dy);
    (len > 0.0).then(|| [dx / len, dy / len])
}

/// Painting context for one frame.
struct Draw<'a> {
    painter: &'a Painter,
    cam: Camera2d,
    rect: Rect,
    vmin: [f64; 2],
    vmax: [f64; 2],
    /// Labels queued this frame; placed by priority in [`Draw::flush_labels`] so none overlap.
    labels: RefCell<Vec<PendingLabel>>,
}

struct PendingLabel {
    priority: u8,
    pos: Pos2,
    anchor: Align2,
    text: String,
    size: f32,
    color: Color32,
}

impl Draw<'_> {
    fn pt(&self, x_m: f64, y_m: f64) -> Pos2 {
        self.cam.to_screen(self.rect, x_m, y_m)
    }
    fn pt_mm(&self, p: PointMm) -> Pos2 {
        self.cam.mm_to_screen(self.rect, p)
    }
    /// Whether a circle (metres) touches the visible rectangle.
    fn visible(&self, x_m: f64, y_m: f64, r_m: f64) -> bool {
        x_m + r_m >= self.vmin[0] && x_m - r_m <= self.vmax[0] && y_m + r_m >= self.vmin[1] && y_m - r_m <= self.vmax[1]
    }
    /// Margin (metres) equal to `pt` screen points.
    fn margin(&self, pt: f32) -> f64 {
        f64::from(pt) * self.cam.m_per_pt
    }
    /// Queue a text with a dark halo; lower `priority` wins when two labels would overlap.
    fn label(&self, priority: u8, pos: Pos2, anchor: Align2, text: &str, size: f32, color: Color32) {
        self.labels.borrow_mut().push(PendingLabel { priority, pos, anchor, text: text.to_owned(), size, color });
    }
    /// Draw the queued labels, most important first, skipping any that would overlap one already placed.
    fn flush_labels(&self) {
        let mut queue = std::mem::take(&mut *self.labels.borrow_mut());
        queue.sort_by_key(|l| l.priority);
        let mut placed: Vec<Rect> = Vec::new();
        let clip = self.rect.expand(40.0);
        for l in queue {
            let font = FontId::proportional(l.size);
            let galley = self.painter.layout_no_wrap(l.text.clone(), font.clone(), l.color);
            let r = l.anchor.anchor_size(l.pos, galley.size()).expand(2.0);
            if !clip.intersects(r) || placed.iter().any(|p| p.intersects(r)) {
                continue;
            }
            placed.push(r);
            self.painter.text(l.pos + vec2(1.0, 1.0), l.anchor, &l.text, font.clone(), theme::MARKER_OUTLINE);
            self.painter.text(l.pos, l.anchor, &l.text, font, l.color);
        }
    }
    /// Text in a translucent box.
    fn boxed(&self, pos: Pos2, anchor: Align2, text: String, color: Color32) -> Rect {
        let galley = self.painter.layout_no_wrap(text, FontId::proportional(12.0), color);
        let r = anchor.anchor_size(pos, galley.size());
        self.painter.rect_filled(r.expand(4.0), 3.0, theme::OVERLAY_BG);
        self.painter.galley(r.min, galley, color);
        r
    }
}

/// Draw the 2D canvas in all the space `ui` has left and handle its input.
pub fn canvas_2d(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    view: &mut ViewState,
    relief: &mut ReliefCache,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let size = ui.available_size().max(vec2(64.0, 64.0));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.make_persistent_id("gor.canvas2d");
    let response = ui.interact(rect, id, Sense::click_and_drag()).accessible_name(CANVAS_LABEL);
    // The first frames of a screen are laid out before the side panels and the 3D pane settle
    // (Split mode most of all). Fit once the canvas has had the same rectangle two frames in a
    // row, then keep following the rectangle while it settles (a bounded number of frames), until
    // the user touches the camera.
    let rect_changed = view.canvas_rect != Some(rect);
    let had_rect = view.canvas_rect.is_some();
    view.canvas_rect = Some(rect);
    if view.fit_pending && had_rect && !rect_changed {
        fit_world(view, world);
        view.fit_pending = false;
        view.fit_settle_frames = SETTLE_FRAMES;
        view.fit_camera = Some((view.camera.centre_m, view.camera.m_per_pt));
    } else if view.fit_pending {
        ui.ctx().request_repaint();
    } else if view.fit_settle_frames > 0 {
        view.fit_settle_frames -= 1;
        if rect_changed && view.fit_camera == Some((view.camera.centre_m, view.camera.m_per_pt)) {
            fit_world(view, world);
            view.fit_camera = Some((view.camera.centre_m, view.camera.m_per_pt));
        }
    }

    // --- input (camera changes are view state only) ---
    if response.dragged() || response.clicked() || response.double_clicked() {
        view.fit_settle_frames = 0;
    }
    if response.dragged() {
        view.camera.pan(response.drag_delta());
    }
    if response.hovered() {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = f64::from(zoom) * (f64::from(scroll) * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-6
            && let Some(hp) = response.hover_pos()
        {
            view.fit_settle_frames = 0;
            view.camera.zoom_about(rect, hp, factor);
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }
    }
    if response.double_clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            let w = view.camera.to_world(rect, p);
            view.camera.centre_on(w[0], w[1]);
        }
    } else if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        actions.push(UiAction::Select(pick_2d(world, snapshot, view, rect, p, DEFAULT_PICK_RADIUS_PT)));
    }
    view.hover = response.hover_pos().map(|hp| {
        let w = view.camera.to_world(rect, hp);
        let p = PointMm::new((w[0] * 1_000.0).round() as i64, (w[1] * 1_000.0).round() as i64);
        HoverReadout { x_m: w[0], y_m: w[1], ground_mm: world.ground_z_mm(p) }
    });

    // --- drawing ---
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::CANVAS_BG);
    let (vmin, vmax) = view.camera.visible_world_rect(rect);
    let d = Draw { painter: &painter, cam: view.camera, rect, vmin, vmax, labels: RefCell::new(Vec::new()) };
    let layers = view.layers;
    let sel = view.selection.as_ref();

    let mut notes: Vec<&str> = Vec::new();
    if layers.relief && draw_relief(&d, ui.ctx(), world, relief) {
        notes.push("Relief hidden at this zoom");
    }
    if let Some(b) = world.terrain.bounds() {
        let r = Rect::from_two_pos(d.pt_mm(b.min), d.pt_mm(b.max));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_white_alpha(40)), StrokeKind::Outside);
    }
    if layers.air_paths {
        draw_air_paths(&d, world);
    }
    if layers.route {
        draw_routes(&d, world, sel);
    }
    if layers.km_markers {
        draw_km_markers(&d, world);
    }
    if layers.entities {
        draw_entities(&d, world, sel, layers.labels);
    }
    if layers.stops {
        draw_stops(&d, world, sel, layers.labels);
    }
    if layers.landmarks {
        draw_landmarks(&d, world, sel, layers.labels);
    }
    if layers.vehicles {
        draw_vehicles(&d, world, snapshot, sel, layers.labels);
    }
    d.flush_labels();
    draw_scale_bar(&d);
    draw_north_arrow(&d);
    if let Some(h) = view.hover {
        d.boxed(rect.right_bottom() + vec2(-12.0, -12.0), Align2::RIGHT_BOTTOM, h.text(), theme::TEXT);
    }
    for (i, note) in notes.iter().enumerate() {
        d.boxed(rect.left_top() + vec2(12.0, 12.0 + 22.0 * i as f32), Align2::LEFT_TOP, (*note).to_string(), theme::TEXT_WEAK);
    }
    actions
}

/// Returns `true` when relief was skipped because too many chunks are visible.
fn draw_relief(d: &Draw<'_>, ctx: &egui::Context, world: &World, cache: &mut ReliefCache) -> bool {
    let terrain = &world.terrain;
    let visible = relief::visible_chunks(terrain, d.vmin, d.vmax);
    if visible.is_empty() {
        return false;
    }
    let spec = terrain.spec();
    let frame = cache.tiles(ctx, terrain, &visible);
    let flat = relief::elevation_tint(spec, (spec.z_min_mm + spec.z_max_mm) / 2);
    let chunk_screen = |ix| {
        let r = spec.chunk_rect(ix);
        Rect::from_two_pos(d.pt_mm(r.min), d.pt_mm(r.max))
    };
    if frame.too_many {
        if let Some(b) = terrain.bounds() {
            d.painter.rect_filled(Rect::from_two_pos(d.pt_mm(b.min), d.pt_mm(b.max)), 0.0, flat);
        }
        return true;
    }
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    for (ix, tex) in &frame.ready {
        d.painter.image(*tex, chunk_screen(*ix), uv, Color32::WHITE);
    }
    for ix in &frame.pending {
        d.painter.rect_filled(chunk_screen(*ix), 0.0, flat);
    }
    false
}

/// Screen polylines of the visible parts of a polyline, decimated to ~1.5 pt.
fn visible_runs(d: &Draw<'_>, vertices: &[PointMm]) -> Vec<Vec<Pos2>> {
    fn flush(run: &mut Vec<Pos2>, skipped: &mut Option<Pos2>, runs: &mut Vec<Vec<Pos2>>) {
        // Always end where the polyline ends, even if that vertex was too close to add.
        if let Some(p) = skipped.take() {
            run.push(p);
        }
        if run.len() == 1 {
            let p = run[0];
            run.push(p + vec2(0.5, 0.0));
        }
        if run.len() >= 2 {
            runs.push(std::mem::take(run));
        }
        run.clear();
    }
    let margin = d.margin(8.0);
    let mut runs = Vec::new();
    let mut run: Vec<Pos2> = Vec::new();
    let mut skipped: Option<Pos2> = None;
    for w in vertices.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (x0, x1) = (m(a.x_mm.min(b.x_mm)), m(a.x_mm.max(b.x_mm)));
        let (y0, y1) = (m(a.y_mm.min(b.y_mm)), m(a.y_mm.max(b.y_mm)));
        let visible =
            x1 + margin >= d.vmin[0] && x0 - margin <= d.vmax[0] && y1 + margin >= d.vmin[1] && y0 - margin <= d.vmax[1];
        if !visible {
            flush(&mut run, &mut skipped, &mut runs);
            continue;
        }
        let (pa, pb) = (d.pt_mm(a), d.pt_mm(b));
        if run.is_empty() {
            run.push(pa);
        }
        let last = run[run.len() - 1];
        if (pb - last).length() >= 1.5 {
            run.push(pb);
            skipped = None;
        } else {
            skipped = Some(pb);
        }
    }
    flush(&mut run, &mut skipped, &mut runs);
    runs
}

fn draw_routes(d: &Draw<'_>, world: &World, sel: Option<&Selection>) {
    let mut dashes = Vec::new();
    for route in world.routes.values() {
        let v = route.vertices();
        for seg in route.segments() {
            let closed = world.is_segment_closed(&seg.id);
            let selected = matches!(sel, Some(Selection::Segment(id)) if *id == seg.id);
            let slice = &v[seg.first_vertex as usize..=seg.last_vertex as usize];
            for run in visible_runs(d, slice) {
                if selected {
                    d.painter.line(run.clone(), Stroke::new(11.0, Color32::from_white_alpha(150)));
                }
                d.painter.line(run.clone(), Stroke::new(6.0, theme::ROAD_CASING));
                if closed {
                    Shape::dashed_line_many(&run, Stroke::new(4.0, theme::ROAD_CLOSED), 10.0, 6.0, &mut dashes);
                } else {
                    d.painter.line(run, Stroke::new(3.5, theme::ROAD));
                }
            }
        }
    }
    d.painter.extend(dashes);
}

fn draw_km_markers(d: &Draw<'_>, world: &World) {
    let px_per_km = (1_000.0 / d.cam.m_per_pt) as f32;
    if px_per_km < 4.0 {
        return;
    }
    let label_step = [1i64, 2, 5, 10, 20, 50].into_iter().find(|s| *s as f32 * px_per_km >= 60.0);
    for route in world.routes.values() {
        let n = route.length_um() / MICROMETRES_PER_KM;
        for k in 0..=n {
            let c = k * MICROMETRES_PER_KM;
            let p = route.point_at(c);
            if !d.visible(m(p.x_mm), m(p.y_mm), d.margin(20.0)) {
                continue;
            }
            let (dx, dy) = route.direction_at(c);
            let dir = vec2(dx as f32, -(dy as f32)).normalized();
            let normal = vec2(-dir.y, dir.x);
            let s = d.pt_mm(p);
            d.painter.line_segment([s - normal * 6.0, s + normal * 6.0], Stroke::new(1.5, theme::KM_MARKER));
            if let Some(step) = label_step
                && k % step == 0
            {
                d.label(5, s + normal * 10.0, Align2::CENTER_CENTER, &format!("{k} km"), 11.0, theme::KM_MARKER);
            }
        }
    }
}

fn draw_air_paths(d: &Draw<'_>, world: &World) {
    let mut dashes = Vec::new();
    for path in world.air_paths.values() {
        let mut pts: Vec<Pos2> = path.waypoints().iter().map(|w| d.pt_mm(w.pos.xy())).collect();
        if path.is_closed()
            && let Some(&first) = pts.first()
        {
            pts.push(first);
        }
        Shape::dashed_line_many(&pts, Stroke::new(1.5, theme::AIR_PATH), 7.0, 5.0, &mut dashes);
        for w in path.waypoints() {
            let p = d.pt_mm(w.pos.xy());
            if d.rect.expand(10.0).contains(p) {
                dashes.push(Shape::circle_filled(p, 2.5, theme::AIR_PATH));
            }
        }
    }
    d.painter.extend(dashes);
}

/// Towers closer than this (metres) to the next one (in ID order) are joined by a conductor line.
const TOWER_LINE_MAX_M: f64 = 600.0;

/// Thin decorative lines between consecutive utility towers (a power line).
fn draw_tower_lines(d: &Draw<'_>, world: &World) {
    let towers: Vec<_> = world.entities.values().filter(|e| e.kind == EntityKind::UtilityTower).collect();
    for pair in towers.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (ax, ay, bx, by) = (m(a.pos.x_mm), m(a.pos.y_mm), m(b.pos.x_mm), m(b.pos.y_mm));
        if (bx - ax).hypot(by - ay) > TOWER_LINE_MAX_M {
            continue;
        }
        let (x0, x1, y0, y1) = (ax.min(bx), ax.max(bx), ay.min(by), ay.max(by));
        if x1 < d.vmin[0] || x0 > d.vmax[0] || y1 < d.vmin[1] || y0 > d.vmax[1] {
            continue;
        }
        d.painter.line_segment([d.pt(ax, ay), d.pt(bx, by)], Stroke::new(1.2, theme::POWER_LINE));
    }
}

/// A pylon symbol of fixed screen size: an A-frame with two cross-arms; a fallen one is a bar
/// lying along its yaw.
fn draw_tower_symbol(d: &Draw<'_>, e: &gor_core::entity::Entity, centre: Pos2, selected: bool) {
    if e.status == EntityStatus::Fallen {
        let yaw = (f64::from(e.yaw_mdeg) / 1_000.0).to_radians();
        let len = (m(e.shape.local_footprint_mm(e.status).2) / d.cam.m_per_pt) as f32;
        let dir = vec2(yaw.cos() as f32, -(yaw.sin() as f32)) * len.max(9.0);
        d.painter.line_segment([centre, centre + dir], Stroke::new(4.5, theme::MARKER_OUTLINE));
        d.painter.line_segment([centre, centre + dir], Stroke::new(2.5, theme::WARN));
        d.painter.circle_filled(centre, 2.5, theme::WARN);
    } else {
        let apex = centre + vec2(0.0, -7.0);
        let (l, r) = (centre + vec2(-5.0, 5.0), centre + vec2(5.0, 5.0));
        let dark = Stroke::new(3.6, theme::MARKER_OUTLINE);
        let light = Stroke::new(1.6, theme::entity_color(EntityKind::UtilityTower));
        for stroke in [dark, light] {
            d.painter.line_segment([apex, l], stroke);
            d.painter.line_segment([apex, r], stroke);
            d.painter.line_segment([centre + vec2(-3.6, 1.8), centre + vec2(3.6, 1.8)], stroke);
            d.painter.line_segment([centre + vec2(-6.0, -3.0), centre + vec2(6.0, -3.0)], stroke);
        }
    }
    if selected {
        d.painter.circle_stroke(centre, 11.0, Stroke::new(2.0, theme::SELECTION));
    }
}

fn draw_entities(d: &Draw<'_>, world: &World, sel: Option<&Selection>, labels: bool) {
    draw_tower_lines(d, world);
    for e in world.entities.values() {
        let (ex, ey) = (m(e.pos.x_mm), m(e.pos.y_mm));
        let r_m = m(e.bounding_radius_mm());
        if !d.visible(ex, ey, r_m + d.margin(6.0)) {
            continue;
        }
        let fill = theme::entity_color(e.kind);
        let outline = Stroke::new(1.5, theme::entity_outline(e.status));
        let selected = matches!(sel, Some(Selection::Entity(id)) if *id == e.id);
        let corners: Vec<Pos2> = entity_footprint_m(e).iter().map(|c| d.pt(c[0], c[1])).collect();
        let centre = d.pt(ex, ey);
        let size_pt = (r_m / d.cam.m_per_pt) as f32;
        if e.kind == EntityKind::UtilityTower {
            let selected = matches!(sel, Some(Selection::Entity(id)) if *id == e.id);
            draw_tower_symbol(d, e, centre, selected);
            if labels && d.cam.m_per_pt < 1.5 && !e.name.is_empty() {
                d.label(3, centre + vec2(0.0, 12.0), Align2::CENTER_TOP, &e.name, 11.0, theme::MAP_LABEL);
            }
            continue;
        }
        let round = matches!(e.shape, EntityShape::Pile { .. })
            || (matches!(e.shape, EntityShape::Mast { .. }) && e.status != EntityStatus::Fallen);
        if size_pt < 3.0 {
            // Too small to show its footprint: a diamond marker at its origin.
            let k = 4.5;
            let diamond = vec![centre + vec2(0.0, -k), centre + vec2(k, 0.0), centre + vec2(0.0, k), centre + vec2(-k, 0.0)];
            d.painter.add(Shape::convex_polygon(diamond, fill, outline));
        } else if round {
            d.painter.circle(centre, size_pt / std::f32::consts::SQRT_2, fill, outline);
        } else if e.status == EntityStatus::Open {
            d.painter.add(Shape::closed_line(corners.clone(), Stroke::new(1.5, fill)));
        } else {
            d.painter.add(Shape::convex_polygon(corners.clone(), fill, outline));
            if size_pt >= 6.0 && matches!(e.kind, EntityKind::Building | EntityKind::Depot) {
                // Roof ridge along the longer axis.
                let mid = |a: Pos2, b: Pos2| a + (b - a) * 0.5;
                let ridge = if (corners[1] - corners[0]).length() >= (corners[3] - corners[0]).length() {
                    [mid(corners[0], corners[3]), mid(corners[1], corners[2])]
                } else {
                    [mid(corners[0], corners[1]), mid(corners[3], corners[2])]
                };
                d.painter.line_segment(ridge, Stroke::new(1.0, theme::MARKER_OUTLINE.gamma_multiply(0.6)));
            }
            if e.status == EntityStatus::Damaged {
                d.painter.line_segment([corners[0], corners[2]], outline);
                d.painter.line_segment([corners[1], corners[3]], outline);
            }
        }
        if selected {
            if size_pt < 3.0 || round {
                d.painter.circle_stroke(centre, (size_pt / std::f32::consts::SQRT_2).max(4.5) + 5.0, Stroke::new(2.0, theme::SELECTION));
            } else {
                d.painter.add(Shape::closed_line(corners, Stroke::new(2.5, theme::SELECTION)));
            }
        }
        if labels && d.cam.m_per_pt < 1.5 && !e.name.is_empty() {
            d.label(3, centre + vec2(0.0, size_pt.max(5.0) + 4.0), Align2::CENTER_TOP, &e.name, 11.0, theme::MAP_LABEL);
        }
    }
}

fn selection_ring(d: &Draw<'_>, p: Pos2) {
    d.painter.circle_stroke(p, 12.0, Stroke::new(4.0, Color32::from_black_alpha(140)));
    d.painter.circle_stroke(p, 12.0, Stroke::new(2.0, theme::SELECTION));
}

fn draw_stops(d: &Draw<'_>, world: &World, sel: Option<&Selection>, labels: bool) {
    for s in world.stops.values() {
        let Some(route) = world.routes.get(&s.route_id) else { continue };
        let p = route.point_at(s.chainage_um);
        if !d.visible(m(p.x_mm), m(p.y_mm), d.margin(40.0)) {
            continue;
        }
        let c = d.pt_mm(p);
        d.painter.circle(c, 6.0, theme::STOP, Stroke::new(1.5, theme::MARKER_OUTLINE));
        d.painter.circle_filled(c, 2.0, theme::MARKER_OUTLINE);
        if matches!(sel, Some(Selection::Stop(id)) if *id == s.id) {
            selection_ring(d, c);
        }
        if labels {
            d.label(1, c + vec2(9.0, 7.0), Align2::LEFT_TOP, &s.name, 12.0, theme::STOP);
        }
    }
}

fn draw_landmarks(d: &Draw<'_>, world: &World, sel: Option<&Selection>, labels: bool) {
    let spec = world.terrain.spec();
    for l in world.landmarks.values() {
        let p = spec.sample_pos(l.sample);
        if !d.visible(m(p.x_mm), m(p.y_mm), d.margin(40.0)) {
            continue;
        }
        let c = d.pt_mm(p);
        let tri = vec![c + vec2(0.0, -9.0), c + vec2(7.5, 5.0), c + vec2(-7.5, 5.0)];
        d.painter.add(Shape::convex_polygon(tri, theme::LANDMARK, Stroke::new(1.5, theme::MARKER_OUTLINE)));
        if matches!(sel, Some(Selection::Landmark(id)) if *id == l.id) {
            selection_ring(d, c);
        }
        if labels {
            d.label(2, c + vec2(9.0, -12.0), Align2::LEFT_TOP, &l.name, 12.0, theme::LANDMARK);
        }
    }
}

fn draw_vehicles(d: &Draw<'_>, world: &World, snapshot: &WorldSnapshot, sel: Option<&Selection>, labels: bool) {
    for v in &snapshot.vehicles {
        let (x, y) = (m(v.pos.x_mm), m(v.pos.y_mm));
        if !d.visible(x, y, d.margin(40.0)) {
            continue;
        }
        let c = d.pt(x, y);
        let color = if matches!(v.mode, VehicleMode::Exhausted) { theme::TEXT_WEAK } else { theme::vehicle_color(v.motion) };
        let outline = Stroke::new(1.5, theme::MARKER_OUTLINE);
        match v.motion {
            MotionKind::AerialWaypoints => match vehicle_heading(world, v) {
                Some(h) => {
                    let f = vec2(h[0] as f32, -(h[1] as f32));
                    let side = vec2(-f.y, f.x);
                    let tri = vec![c + f * 10.0, c - f * 6.0 + side * 6.5, c - f * 6.0 - side * 6.5];
                    d.painter.add(Shape::convex_polygon(tri, color, outline));
                }
                None => {
                    d.painter.circle(c, 6.5, color, outline);
                }
            },
            MotionKind::GroundRoad => {
                d.painter.rect(Rect::from_center_size(c, vec2(11.0, 11.0)), 1.5, color, outline, StrokeKind::Outside);
            }
        }
        match v.mode {
            VehicleMode::Blocked => {
                d.painter.circle_stroke(c, 9.5, Stroke::new(2.0, theme::ROAD_CLOSED));
            }
            VehicleMode::PausedOutage => {
                d.painter.circle_stroke(c, 9.5, Stroke::new(2.0, theme::WARN));
            }
            _ => {}
        }
        if matches!(sel, Some(Selection::Vehicle(id)) if *id == v.id) {
            selection_ring(d, c);
        }
        if labels {
            d.label(0, c + vec2(11.0, -14.0), Align2::LEFT_TOP, v.id.as_str(), 12.0, theme::MAP_LABEL);
        }
    }
}

/// Largest 1-2-5 × 10^n length not above `max_m`.
pub fn nice_length_m(max_m: f64) -> f64 {
    if !(max_m.is_finite() && max_m > 0.0) {
        return 1.0;
    }
    let pow = 10f64.powf(max_m.log10().floor());
    [5.0, 2.0, 1.0].into_iter().map(|k| k * pow).find(|v| *v <= max_m * (1.0 + 1e-9)).unwrap_or(pow)
}

fn draw_scale_bar(d: &Draw<'_>) {
    let len_m = nice_length_m(110.0 * d.cam.m_per_pt);
    let len_pt = (len_m / d.cam.m_per_pt) as f32;
    let origin = d.rect.left_bottom() + vec2(16.0, -16.0);
    let bg = Rect::from_min_max(origin + vec2(-8.0, -30.0), origin + vec2(len_pt + 8.0, 8.0));
    d.painter.rect_filled(bg, 3.0, theme::OVERLAY_BG);
    let end = origin + vec2(len_pt, 0.0);
    let stroke = Stroke::new(2.0, theme::TEXT);
    d.painter.line_segment([origin, end], stroke);
    d.painter.line_segment([origin, origin + vec2(0.0, -6.0)], stroke);
    d.painter.line_segment([end, end + vec2(0.0, -6.0)], stroke);
    d.painter.text(
        origin + vec2(len_pt * 0.5, -9.0),
        Align2::CENTER_BOTTOM,
        crate::format::scale_label(len_m),
        FontId::proportional(12.0),
        theme::TEXT,
    );
}

fn draw_north_arrow(d: &Draw<'_>) {
    let c = d.rect.right_top() + vec2(-26.0, 34.0);
    d.painter.circle_filled(c, 17.0, theme::OVERLAY_BG);
    let tri = vec![c + vec2(0.0, -12.0), c + vec2(6.0, 6.0), c + vec2(-6.0, 6.0)];
    d.painter.add(Shape::convex_polygon(tri, theme::TEXT, Stroke::NONE));
    d.painter.text(c + vec2(0.0, 18.0), Align2::CENTER_TOP, "N", FontId::proportional(12.0), theme::TEXT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{fixture_snapshot, fixture_world};
    use egui_kittest::Harness;
    use gor_core::ids::VehicleId;
    use gor_core::terrain::ChunkIx;

    #[test]
    fn nice_lengths() {
        assert_eq!(nice_length_m(110.0), 100.0);
        assert_eq!(nice_length_m(260.0), 200.0);
        assert_eq!(nice_length_m(5_500.0), 5_000.0);
        assert_eq!(nice_length_m(0.7), 0.5);
    }

    #[test]
    fn drone_heading_comes_from_its_air_path() {
        let w = fixture_world();
        let s = fixture_snapshot(&w);
        let drone = s.vehicle(&VehicleId::new("drone-1").unwrap()).unwrap();
        let h = vehicle_heading(&w, drone).unwrap();
        assert!((h[0] - 1.0).abs() < 1e-12 && h[1].abs() < 1e-12, "first leg flies east: {h:?}");
        let mut lost = drone.clone();
        lost.pos.z_mm += 1;
        assert_eq!(vehicle_heading(&w, &lost), None);
    }

    struct State {
        world: World,
        snapshot: WorldSnapshot,
        view: ViewState,
        relief: ReliefCache,
        actions: Vec<UiAction>,
    }

    fn harness(view: ViewState) -> Harness<'static, State> {
        harness_with_step(view, 0.25)
    }

    /// `step_dt` is the time one frame advances; each queued event gets its own frame,
    /// so a double click needs a step shorter than a third of egui's 0.3 s double-click delay.
    fn harness_with_step(view: ViewState, step_dt: f32) -> Harness<'static, State> {
        let world = fixture_world();
        let snapshot = fixture_snapshot(&world);
        Harness::builder().with_size(egui::vec2(800.0, 800.0)).with_step_dt(step_dt).build_ui_state(
            |ui, s: &mut State| {
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    let a = canvas_2d(ui, &s.world, &s.snapshot, &mut s.view, &mut s.relief);
                    s.actions.extend(a);
                });
            },
            State { world, snapshot, view, relief: ReliefCache::default(), actions: Vec::new() },
        )
    }

    #[test]
    fn only_visible_chunks_get_relief_textures() {
        // 0.2 m per point over 800 points = 160 m around (100, 100): inside chunk (0, 0) only.
        let view = ViewState { camera: Camera2d::new([100.0, 100.0], 0.2), fit_pending: false, ..ViewState::default() };
        let h = harness(view);
        assert_eq!(h.state().relief.cached_chunks(), vec![ChunkIx::new(0, 0)]);
        assert_eq!(h.state().relief.built_count(), 1);
    }

    #[test]
    fn first_frame_fits_the_route_and_clicking_the_drone_selects_it() {
        let mut h = harness(ViewState::default());
        assert_eq!(h.state().relief.built_count(), 4, "the whole fixture is visible");
        let s = h.state();
        let rect = s.view.canvas_rect.unwrap();
        let drone = s.snapshot.vehicle(&VehicleId::new("drone-1").unwrap()).unwrap().pos.xy();
        let at = s.view.camera.mm_to_screen(rect, drone);
        assert!(rect.contains(at));
        h.state_mut().actions.clear();
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
        h.run();
        assert_eq!(
            h.state().actions,
            vec![UiAction::Select(Some(Selection::Vehicle(VehicleId::new("drone-1").unwrap())))]
        );
        // Hovering shows the readout with the ground height.
        let hover = h.state().view.hover.unwrap();
        assert!(hover.ground_mm.is_some());
    }

    fn press(h: &Harness<'_, State>, pos: Pos2, pressed: bool) {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
    }

    #[test]
    fn dragging_pans_the_content_with_the_pointer_and_emits_nothing() {
        let mut h = harness(ViewState::default());
        let rect = h.state().view.canvas_rect.unwrap();
        let before = h.state().view.camera;
        let start = rect.center() + vec2(-250.0, 200.0);
        let probe = before.to_world(rect, start);
        h.event(egui::Event::PointerMoved(start));
        press(&h, start, true);
        for i in 1..=6 {
            h.event(egui::Event::PointerMoved(start + vec2(10.0 * i as f32, 6.0 * i as f32)));
        }
        press(&h, start + vec2(60.0, 36.0), false);
        h.run();
        let after = h.state().view.camera;
        assert_eq!(after.m_per_pt, before.m_per_pt, "panning keeps the zoom");
        // The world point that was under the pointer follows it (to within egui's drag threshold).
        let moved = after.to_world(rect, start + vec2(60.0, 36.0));
        let tolerance = 8.0 * before.m_per_pt;
        assert!((moved[0] - probe[0]).abs() < tolerance && (moved[1] - probe[1]).abs() < tolerance, "{moved:?} vs {probe:?}");
        assert!(after.centre_m[0] < before.centre_m[0] && after.centre_m[1] > before.centre_m[1]);
        assert!(h.state().actions.is_empty(), "a drag is not a click: {:?}", h.state().actions);
    }

    #[test]
    fn double_click_centres_the_map_without_selecting() {
        let mut h = harness_with_step(ViewState::default(), 0.05);
        let rect = h.state().view.canvas_rect.unwrap();
        let cam = h.state().view.camera;
        // An empty spot well off the road and every marker.
        let at = rect.center() + vec2(180.0, -170.0);
        let target = cam.to_world(rect, at);
        h.event(egui::Event::PointerMoved(at));
        for pressed in [true, false, true, false] {
            press(&h, at, pressed);
        }
        h.step(); // one frame per event
        let c = h.state().view.camera.centre_m;
        assert!((c[0] - target[0]).abs() < 1e-6 && (c[1] - target[1]).abs() < 1e-6, "{c:?} vs {target:?}");
        assert_eq!(h.state().view.camera.m_per_pt, cam.m_per_pt, "centring keeps the zoom");
        // Only the first click of the pair clears the selection; the double click selects nothing.
        assert_eq!(h.state().actions, vec![UiAction::Select(None)]);
    }

    #[test]
    fn an_80_km_polyline_is_culled_and_decimated() {
        let ctx = egui::Context::default();
        let painter = ctx.layer_painter(egui::LayerId::background());
        // 80 km with a vertex every 10 m.
        let vertices: Vec<PointMm> = (0..=8_000).map(|i| PointMm::from_m(i * 10, i % 7)).collect();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let points = |m_per_pt: f64, centre_x: f64| {
            let cam = Camera2d::new([centre_x, 0.0], m_per_pt);
            let (vmin, vmax) = cam.visible_world_rect(rect);
            let d = Draw { painter: &painter, cam, rect, vmin, vmax, labels: RefCell::new(Vec::new()) };
            visible_runs(&d, &vertices).iter().map(Vec::len).sum::<usize>()
        };
        let zoomed_in = points(1.0, 40_000.0); // 800 m on screen: about 80 edges
        assert!((70..=100).contains(&zoomed_in), "culled to the visible part, got {zoomed_in} points");
        let whole = points(100.0, 40_000.0); // 80 km on screen: 800 points long
        assert!(whole <= 600, "decimated to about one point per 1.5 pt, got {whole} points");
        assert_eq!(points(1.0, -50_000.0), 0, "nothing is drawn when the road is off screen");
    }

    #[test]
    fn the_whole_80_km_road_fits_and_draws() {
        use gor_core::ids::{RouteId, SegmentId};
        use gor_core::route::{RouteData, RouteSegment};
        use gor_core::world::WorldData;
        let world = fixture_world();
        let snapshot = WorldSnapshot { vehicles: Vec::new(), ..fixture_snapshot(&world) };
        let route = RouteData {
            id: RouteId::new("long").unwrap(),
            name: "Long road".into(),
            vertices: (0..=160).map(|i| PointMm::from_m(i * 500, (i % 5) * 20)).collect(),
            segments: vec![RouteSegment { id: SegmentId::new("long-all").unwrap(), first_vertex: 0, last_vertex: 160 }],
        };
        let data = WorldData { routes: vec![route], ..WorldData::default() };
        let world = World::from_parts(world.exercise.clone(), "Long".into(), world.kind, world.terrain.clone(), data).unwrap();
        let mut h = Harness::builder().with_size(egui::vec2(800.0, 800.0)).build_ui_state(
            |ui, s: &mut State| {
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    let a = canvas_2d(ui, &s.world, &s.snapshot, &mut s.view, &mut s.relief);
                    s.actions.extend(a);
                });
            },
            State { world, snapshot, view: ViewState::default(), relief: ReliefCache::default(), actions: Vec::new() },
        );
        h.run_steps(3);
        let cam = h.state().view.camera;
        assert!(cam.m_per_pt > 90.0 && cam.m_per_pt < 130.0, "80 km fitted into 800 points: {} m/pt", cam.m_per_pt);
        // Only the fixture's four 400 m chunks exist and they are tiny at this zoom: still drawn once each.
        assert!(h.state().relief.built_count() <= 4);
        assert!(h.state().actions.is_empty());
    }

    #[test]
    fn scrolling_zooms_about_the_cursor_without_actions() {
        let mut h = harness(ViewState::default());
        let rect = h.state().view.canvas_rect.unwrap();
        let cursor = rect.center() + vec2(100.0, -50.0);
        let before = h.state().view.camera;
        let anchor = before.to_world(rect, cursor);
        h.event(egui::Event::PointerMoved(cursor));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
        h.run();
        let after = h.state().view.camera;
        assert!(after.m_per_pt < before.m_per_pt, "scrolling up zooms in");
        let still = after.to_world(rect, cursor);
        assert!((still[0] - anchor[0]).abs() < 1e-3 && (still[1] - anchor[1]).abs() < 1e-3);
        assert!(h.state().actions.is_empty());
    }
}
