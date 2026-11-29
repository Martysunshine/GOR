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
//! 80 km corridor stays cheap. A real-terrain pack's map layers (land cover,
//! water, roads, rail, power lines; [`crate::map_layers`]) are drawn between
//! the relief and the exercise's own content.

use crate::actions::UiAction;
use crate::map_layers;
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

/// Where the followed vehicle is, metres: the selected vehicle, else the first one in the snapshot.
pub fn followed_position_m(snapshot: &WorldSnapshot, selection: Option<&Selection>) -> Option<[f64; 2]> {
    let chosen = match selection {
        Some(Selection::Vehicle(id)) => snapshot.vehicles.iter().find(|v| v.id == *id),
        _ => None,
    };
    let v = chosen.or_else(|| snapshot.vehicles.first())?;
    Some([m(v.pos.x_mm), m(v.pos.y_mm)])
}

/// Painting context for one frame.
pub(crate) struct Draw<'a> {
    pub(crate) painter: &'a Painter,
    pub(crate) cam: Camera2d,
    pub(crate) rect: Rect,
    pub(crate) vmin: [f64; 2],
    pub(crate) vmax: [f64; 2],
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
    pub(crate) fn pt(&self, x_m: f64, y_m: f64) -> Pos2 {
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
    pub(crate) fn margin(&self, pt: f32) -> f64 {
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
    // Following: a manual pan (or a double-click centring) hands the camera back to the user.
    if view.follow_vehicle && (response.dragged() || response.double_clicked()) {
        view.follow_vehicle = false;
    }
    let followed = if view.follow_vehicle { followed_position_m(snapshot, view.selection.as_ref()) } else { None };
    if followed.is_some() {
        // The follow camera replaces the fit-to-world camera.
        view.fit_pending = false;
        view.fit_settle_frames = 0;
    }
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

    if let Some([x, y]) = followed {
        view.camera.centre_on(x, y);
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

    record_trails(&mut view.trails, snapshot);

    // --- drawing ---
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::CANVAS_BG);
    let (vmin, vmax) = view.camera.visible_world_rect(rect);
    let d = Draw { painter: &painter, cam: view.camera, rect, vmin, vmax, labels: RefCell::new(Vec::new()) };
    let layers = view.layers;
    let sel = view.selection.as_ref();

    let mut stats = EntityDrawStats::default();
    let mut notes: Vec<&str> = Vec::new();
    if layers.relief && draw_relief(&d, ui.ctx(), world, relief) {
        notes.push("Relief hidden at this zoom");
    }
    if let Some(b) = world.terrain.bounds() {
        let r = Rect::from_two_pos(d.pt_mm(b.min), d.pt_mm(b.max));
        painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_white_alpha(40)), StrokeKind::Outside);
    }
    // The map layers of a real-terrain pack, beneath everything of the exercise. When they carry
    // power lines, those are drawn instead of joining the towers by guesswork.
    let mut layer_stats = map_layers::LayerDrawStats::default();
    let mut mapped_power_lines = false;
    let photo = match &world.imagery {
        Some(img) if layers.satellite => map_layers::draw_photo(&d, ui.ctx(), id, img).then_some(img),
        _ => None,
    };
    view.photo_shown = photo.is_some();
    if !world.layers.is_empty() {
        let geometry = map_layers::geometry_for(ui.ctx(), id, &world.layers);
        mapped_power_lines = geometry.has_power_lines();
        let show = map_layers::Show {
            over_photo: photo.is_some(),
            // Over the photograph land cover is its own toggle, off by default: the photo is the ground.
            land_cover: if photo.is_some() { layers.land_cover_photo } else { layers.land_cover },
            water: layers.water,
            roads_rail: layers.roads_rail,
            power_lines: layers.power_lines,
        };
        layer_stats = map_layers::draw_map_layers(&d, &geometry, show);
    }
    if layers.air_paths {
        draw_air_paths(&d, world);
    }
    if layers.vehicles {
        draw_trails(&d, &view.trails, snapshot);
    }
    if layers.route {
        draw_routes(&d, world, sel);
    }
    if layers.km_markers {
        draw_km_markers(&d, world);
    }
    if layers.entities {
        stats = draw_entities(&d, world, sel, layers.labels, !mapped_power_lines, photo.is_some());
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
    view.entity_stats = stats;
    view.layer_stats = layer_stats;
    draw_scale_bar(&d);
    draw_north_arrow(&d);
    if let Some(h) = view.hover {
        d.boxed(rect.right_bottom() + vec2(-12.0, -12.0), Align2::RIGHT_BOTTOM, h.text(), theme::TEXT);
    }
    if let Some(img) = photo {
        // The credit Copernicus asks for, whenever the photograph is on screen.
        d.boxed(rect.center_bottom() + vec2(0.0, -12.0), Align2::CENTER_BOTTOM, img.meta.attribution(), theme::TEXT);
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
pub(crate) fn visible_runs(d: &Draw<'_>, vertices: &[PointMm]) -> Vec<Vec<Pos2>> {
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
            // A real road is about 7 m wide: it widens with the zoom, between a hairline and a band.
            let fill_w = ((7.0 / d.cam.m_per_pt) as f32).clamp(3.0, 11.0);
            for run in visible_runs(d, slice) {
                if selected {
                    d.painter.line(run.clone(), Stroke::new(fill_w + 7.0, Color32::from_white_alpha(150)));
                }
                d.painter.line(run.clone(), Stroke::new(fill_w + 3.0, theme::ROAD_CASING));
                if closed {
                    Shape::dashed_line_many(&run, Stroke::new(fill_w, theme::ROAD_CLOSED), 10.0, 6.0, &mut dashes);
                } else {
                    d.painter.line(run, Stroke::new(fill_w, theme::ROAD));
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
            d.painter.line_segment([s - normal * 8.0, s + normal * 8.0], Stroke::new(4.0, theme::MARKER_OUTLINE));
            d.painter.line_segment([s - normal * 8.0, s + normal * 8.0], Stroke::new(2.0, theme::KM_MARKER));
            if let Some(step) = label_step
                && k % step == 0
            {
                d.label(5, s + normal * 10.0, Align2::CENTER_CENTER, &format!("{k} km"), 11.0, theme::KM_MARKER);
            }
        }
    }
}

fn draw_air_paths(d: &Draw<'_>, world: &World) {
    let mut halo = Vec::new();
    let mut dashes = Vec::new();
    let mut marks = Vec::new();
    for path in world.air_paths.values() {
        let mut pts: Vec<Pos2> = path.waypoints().iter().map(|w| d.pt_mm(w.pos.xy())).collect();
        if path.is_closed()
            && let Some(&first) = pts.first()
        {
            pts.push(first);
        }
        // A dark halo under a bright dashed line, so the path reads on any relief.
        Shape::dashed_line_many(&pts, Stroke::new(4.0, theme::MARKER_OUTLINE.gamma_multiply(0.6)), 9.0, 6.0, &mut halo);
        Shape::dashed_line_many(&pts, Stroke::new(2.0, theme::AIR_PATH), 9.0, 6.0, &mut dashes);
        for (i, w) in path.waypoints().iter().enumerate() {
            let p = d.pt_mm(w.pos.xy());
            if !d.rect.expand(10.0).contains(p) {
                continue;
            }
            if w.stop_id.is_some() {
                // An inspection stop: a ringed marker with its number along the path.
                marks.push(Shape::circle_filled(p, 6.5, theme::AIR_PATH));
                marks.push(Shape::circle_stroke(p, 6.5, Stroke::new(1.5, theme::MARKER_OUTLINE)));
                d.label(6, p + vec2(0.0, -9.0), Align2::CENTER_BOTTOM, &format!("{}", i + 1), 10.0, theme::AIR_PATH);
            } else {
                marks.push(Shape::circle_filled(p, 2.5, theme::AIR_PATH));
            }
        }
    }
    d.painter.extend(halo);
    d.painter.extend(dashes);
    d.painter.extend(marks);
}

/// Keep each vehicle's track so far: one point per tick (thinned to one per 2 m), cut back to the
/// current tick when time goes backwards (a replay scrub or a reset).
pub fn record_trails(trails: &mut std::collections::BTreeMap<gor_core::ids::VehicleId, Vec<(u64, PointMm)>>, snapshot: &WorldSnapshot) {
    for v in &snapshot.vehicles {
        let t = trails.entry(v.id.clone()).or_default();
        while t.last().is_some_and(|(tick, _)| *tick > snapshot.tick) {
            t.pop();
        }
        let p = v.pos.xy();
        let moved = t.last().is_none_or(|(tick, last)| {
            *tick < snapshot.tick && ((p.x_mm - last.x_mm).abs() > 2_000 || (p.y_mm - last.y_mm).abs() > 2_000)
        });
        if moved {
            t.push((snapshot.tick, p));
        }
    }
}

fn draw_trails(d: &Draw<'_>, trails: &std::collections::BTreeMap<gor_core::ids::VehicleId, Vec<(u64, PointMm)>>, snapshot: &WorldSnapshot) {
    for (id, t) in trails {
        if t.len() < 2 {
            continue;
        }
        let pts: Vec<Pos2> = t.iter().map(|(_, p)| d.pt_mm(*p)).collect();
        let (mut lo, mut hi) = (pts[0], pts[0]);
        for p in &pts {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        if !d.rect.expand(20.0).intersects(Rect::from_min_max(lo, hi)) {
            continue;
        }
        let color = snapshot.vehicle(id).map_or(theme::DRONE, |v| theme::vehicle_color(v.motion));
        // Decimate to about one point per 2 pt so a long run stays cheap.
        let mut run: Vec<Pos2> = vec![pts[0]];
        for p in &pts[1..pts.len() - 1] {
            if (*p - run[run.len() - 1]).length() >= 2.0 {
                run.push(*p);
            }
        }
        run.push(pts[pts.len() - 1]);
        d.painter.line(run.clone(), Stroke::new(4.5, theme::MARKER_OUTLINE.gamma_multiply(0.7)));
        d.painter.line(run, Stroke::new(2.5, color));
    }
}

/// Towers further apart than this (metres) are not joined by a conductor.
const TOWER_LINE_MAX_M: f64 = 700.0;
/// Poles further apart than this (metres) are not joined.
const POLE_LINE_MAX_M: f64 = 220.0;
/// A building is drawn as its own footprint once its half-diagonal is at least this many points.
const FOOTPRINT_MIN_PT: f32 = 3.0;
/// Edge (points) of a cell of the density grid that stands in for buildings too small to draw.
const DENSITY_CELL_PT: f32 = 14.0;
/// A density cell with at most this many objects shows them as small markers, not as a heat cell.
const SPARSE_CELL_MAX: u32 = 3;
/// Over the photograph a building is outlined once its half-diagonal is at least this many points.
const PHOTO_OUTLINE_MIN_PT: f32 = 5.0;
/// Outline of a building over the satellite photograph: thin, warm white, half transparent.
pub const PHOTO_OUTLINE: Color32 = Color32::from_rgba_unmultiplied_const(0xff, 0xf0, 0xc8, 170);

/// A pole: a utility "tower" with a thin mast (the OpenStreetMap power pole), smaller than a pylon.
pub fn is_pole(e: &gor_core::entity::Entity) -> bool {
    e.kind == EntityKind::UtilityTower && matches!(e.shape, EntityShape::Mast { radius_mm, .. } if radius_mm < 300)
}

/// The conductor segments of a set of supports `pts` (metres): greedy chains, shortest links first,
/// each support joined to at most two neighbours no further than `max_m` and never closing a loop.
/// This follows the line along its length instead of zig-zagging in ID order.
pub fn chain_links(pts: &[[f64; 2]], max_m: f64) -> Vec<(usize, usize)> {
    let mut edges: Vec<(f64, usize, usize)> = Vec::new();
    for i in 0..pts.len() {
        for j in i + 1..pts.len() {
            let dx = (pts[i][0] - pts[j][0]).abs();
            if dx > max_m {
                continue;
            }
            let dist = dx.hypot(pts[i][1] - pts[j][1]);
            if dist <= max_m {
                edges.push((dist, i, j));
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut parent: Vec<usize> = (0..pts.len()).collect();
    fn root(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut degree = vec![0u8; pts.len()];
    let mut links = Vec::new();
    for (_, i, j) in edges {
        if degree[i] >= 2 || degree[j] >= 2 {
            continue;
        }
        let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
        if ri == rj {
            continue;
        }
        parent[ri] = rj;
        degree[i] += 1;
        degree[j] += 1;
        links.push((i, j));
    }
    links
}

/// Conductor lines between the towers and between the poles: a dark core on a light halo, so the
/// line reads on green relief at every zoom.
fn draw_power_lines(d: &Draw<'_>, world: &World) {
    for (pole, max_m, width) in [(false, TOWER_LINE_MAX_M, 2.2f32), (true, POLE_LINE_MAX_M, 1.3)] {
        let supports: Vec<[f64; 2]> = world
            .entities
            .values()
            .filter(|e| e.kind == EntityKind::UtilityTower && is_pole(e) == pole)
            .map(|e| [m(e.pos.x_mm), m(e.pos.y_mm)])
            .collect();
        for (i, j) in chain_links(&supports, max_m) {
            let (a, b) = (supports[i], supports[j]);
            if a[0].max(b[0]) < d.vmin[0] || a[0].min(b[0]) > d.vmax[0] || a[1].max(b[1]) < d.vmin[1] || a[1].min(b[1]) > d.vmax[1] {
                continue;
            }
            let seg = [d.pt(a[0], a[1]), d.pt(b[0], b[1])];
            d.painter.line_segment(seg, Stroke::new(width + 2.2, Color32::from_white_alpha(110)));
            d.painter.line_segment(seg, Stroke::new(width, theme::POWER_LINE_CORE));
        }
    }
}

/// A pylon symbol: an A-frame with two cross-arms, `k` times the size of the 7-point reference; a
/// fallen one is a bar lying along its yaw.
fn draw_tower_symbol(d: &Draw<'_>, e: &gor_core::entity::Entity, centre: Pos2, k: f32, selected: bool) {
    if e.status == EntityStatus::Fallen {
        let yaw = (f64::from(e.yaw_mdeg) / 1_000.0).to_radians();
        let len = (m(e.shape.local_footprint_mm(e.status).2) / d.cam.m_per_pt) as f32;
        let dir = vec2(yaw.cos() as f32, -(yaw.sin() as f32)) * len.max(9.0);
        d.painter.line_segment([centre, centre + dir], Stroke::new(4.5, theme::MARKER_OUTLINE));
        d.painter.line_segment([centre, centre + dir], Stroke::new(2.5, theme::WARN));
        d.painter.circle_filled(centre, 2.5, theme::WARN);
    } else {
        let apex = centre + vec2(0.0, -7.0) * k;
        let (l, r) = (centre + vec2(-5.0, 5.0) * k, centre + vec2(5.0, 5.0) * k);
        let dark = Stroke::new(1.0 + 2.6 * k.min(1.0), theme::MARKER_OUTLINE);
        let light = Stroke::new(0.6 + 1.0 * k.min(1.0), theme::entity_color(EntityKind::UtilityTower));
        for stroke in [dark, light] {
            d.painter.line_segment([apex, l], stroke);
            d.painter.line_segment([apex, r], stroke);
            d.painter.line_segment([centre + vec2(-3.6, 1.8) * k, centre + vec2(3.6, 1.8) * k], stroke);
            d.painter.line_segment([centre + vec2(-6.0, -3.0) * k, centre + vec2(6.0, -3.0) * k], stroke);
        }
    }
    if selected {
        d.painter.circle_stroke(centre, 11.0 * k.max(0.8), Stroke::new(2.0, theme::SELECTION));
    }
}

/// Footprint fill of a building-like object by kind (houses terracotta, depots slate).
fn footprint_fill(kind: EntityKind) -> Color32 {
    match kind {
        EntityKind::Building => theme::HOUSE_FILL,
        EntityKind::Depot => theme::DEPOT_FILL,
        other => theme::entity_color(other),
    }
}

/// What [`draw_entities`] did, for tests and the performance note.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntityDrawStats {
    /// Objects drawn as their own oriented footprint.
    pub footprints: usize,
    /// Objects drawn as a small marker (sparse, too small for a footprint).
    pub markers: usize,
    /// Objects folded into the density grid.
    pub clustered: usize,
    /// Density cells drawn.
    pub cells: usize,
    /// Pylons and poles drawn as symbols.
    pub supports: usize,
    /// Buildings and depots drawn as a thin outline only (over the satellite photograph, whose
    /// roofs show through).
    pub outlines: usize,
}

/// `conductors`: join the towers by their likely conductors (when the map layers do not carry the
/// real power lines). `over_photo`: the satellite photograph is the ground, so buildings and depots
/// are thin outlines (no fill, no density cells) and the roofs in the photo show through.
fn draw_entities(
    d: &Draw<'_>,
    world: &World,
    sel: Option<&Selection>,
    labels: bool,
    conductors: bool,
    over_photo: bool,
) -> EntityDrawStats {
    let mut stats = EntityDrawStats::default();
    if conductors {
        draw_power_lines(d, world);
    }
    let mpp = d.cam.m_per_pt;
    // Pass 1: supports and big footprints now; the small ones are collected for the density grid.
    let mut small: Vec<(&gor_core::entity::Entity, bool)> = Vec::new();
    for e in world.entities.values() {
        let (ex, ey) = (m(e.pos.x_mm), m(e.pos.y_mm));
        let r_m = m(e.bounding_radius_mm());
        if !d.visible(ex, ey, r_m + d.margin(14.0)) {
            continue;
        }
        let selected = matches!(sel, Some(Selection::Entity(id)) if *id == e.id);
        let centre = d.pt(ex, ey);
        if e.kind == EntityKind::UtilityTower {
            if is_pole(e) {
                // Poles: a small dot, only when the map is zoomed in far enough to tell them apart.
                if mpp <= 12.0 || selected {
                    let rad = (1.4 + 2.0 / (mpp as f32).max(0.5)).clamp(1.4, 3.0);
                    d.painter.circle(centre, rad, theme::entity_color(EntityKind::UtilityTower), Stroke::new(1.0, theme::MARKER_OUTLINE));
                    stats.supports += 1;
                }
                if selected {
                    d.painter.circle_stroke(centre, 7.0, Stroke::new(2.0, theme::SELECTION));
                }
            } else {
                // Pylons scale with zoom, between a legible small glyph and the full symbol.
                let k = ((20.0 / mpp) as f32 / 7.0).clamp(0.55, 1.0);
                draw_tower_symbol(d, e, centre, k, selected);
                stats.supports += 1;
                if labels && mpp < 6.0 && !e.name.is_empty() {
                    d.label(3, centre + vec2(0.0, 12.0 * k), Align2::CENTER_TOP, &e.name, 11.0, theme::MAP_LABEL);
                }
            }
            continue;
        }
        let size_pt = (r_m / mpp) as f32;
        if over_photo && matches!(e.kind, EntityKind::Building | EntityKind::Depot) {
            // The roof is in the photograph: an outline marks the mapped footprint, nothing hides it
            // (zoomed far out, small houses are left to the photograph).
            if size_pt >= PHOTO_OUTLINE_MIN_PT {
                let corners: Vec<Pos2> = entity_footprint_m(e).iter().map(|c| d.pt(c[0], c[1])).collect();
                let stroke = match e.status {
                    EntityStatus::Damaged => Stroke::new(1.6, theme::WARN),
                    _ => Stroke::new(1.0, PHOTO_OUTLINE),
                };
                d.painter.add(Shape::closed_line(corners.clone(), stroke));
                if selected {
                    d.painter.add(Shape::closed_line(corners, Stroke::new(2.5, theme::SELECTION)));
                }
                stats.outlines += 1;
                if labels && mpp < 0.6 && !e.name.is_empty() {
                    d.label(4, centre + vec2(0.0, size_pt.max(5.0) + 4.0), Align2::CENTER_TOP, &e.name, 11.0, theme::MAP_LABEL);
                }
            } else if selected {
                d.painter.circle_stroke(centre, 8.0, Stroke::new(2.0, theme::SELECTION));
            }
            continue;
        }
        if size_pt >= FOOTPRINT_MIN_PT {
            draw_footprint(d, e, size_pt, selected, centre);
            stats.footprints += 1;
            if labels && mpp < 0.6 && !e.name.is_empty() {
                d.label(4, centre + vec2(0.0, size_pt.max(5.0) + 4.0), Align2::CENTER_TOP, &e.name, 11.0, theme::MAP_LABEL);
            }
        } else {
            small.push((e, selected));
        }
    }
    // Pass 2: the small ones go to a cheap cell grid; sparse cells keep a marker, dense cells become a heat cell.
    let cell_m = f64::from(DENSITY_CELL_PT) * mpp;
    let key_of = |e: &gor_core::entity::Entity| ((m(e.pos.x_mm) / cell_m).floor() as i64, (m(e.pos.y_mm) / cell_m).floor() as i64);
    let mut grid: std::collections::HashMap<(i64, i64), u32> = std::collections::HashMap::new();
    for (e, _) in &small {
        *grid.entry(key_of(e)).or_insert(0) += 1;
    }
    // One mesh for all cells: no anti-aliased edge between neighbouring cells (a feathered
    // rectangle per cell drew a faint grid of seams), no hatching.
    let mut cells = egui::Mesh::default();
    for ((cx, cy), n) in &grid {
        if *n <= SPARSE_CELL_MAX {
            continue;
        }
        let min = d.pt(*cx as f64 * cell_m, *cy as f64 * cell_m);
        let max = d.pt((*cx + 1) as f64 * cell_m, (*cy + 1) as f64 * cell_m);
        let heat = (*n as f32 / 24.0).min(1.0);
        cells.add_colored_rect(Rect::from_two_pos(min, max), theme::HOUSE_FILL.gamma_multiply((60.0 + 150.0 * heat) / 255.0));
        stats.cells += 1;
        stats.clustered += *n as usize;
    }
    if !cells.is_empty() {
        d.painter.add(Shape::mesh(cells));
    }
    for (e, selected) in &small {
        let n = grid.get(&key_of(e)).copied().unwrap_or(0);
        let centre = d.pt(m(e.pos.x_mm), m(e.pos.y_mm));
        if n <= SPARSE_CELL_MAX {
            let k = 3.4;
            let diamond = vec![centre + vec2(0.0, -k), centre + vec2(k, 0.0), centre + vec2(0.0, k), centre + vec2(-k, 0.0)];
            d.painter.add(Shape::convex_polygon(diamond, footprint_fill(e.kind), Stroke::new(1.0, theme::entity_outline(e.status))));
            stats.markers += 1;
        }
        if *selected {
            d.painter.circle_stroke(centre, 8.0, Stroke::new(2.0, theme::SELECTION));
        }
    }
    stats
}

/// One object as its real oriented footprint: a filled quadrilateral with a thin outline.
fn draw_footprint(d: &Draw<'_>, e: &gor_core::entity::Entity, size_pt: f32, selected: bool, centre: Pos2) {
    let fill = footprint_fill(e.kind);
    let outline = Stroke::new(if e.status == EntityStatus::Damaged { 1.5 } else { 1.0 }, theme::entity_outline(e.status));
    let corners: Vec<Pos2> = entity_footprint_m(e).iter().map(|c| d.pt(c[0], c[1])).collect();
    let round = matches!(e.shape, EntityShape::Pile { .. })
        || (matches!(e.shape, EntityShape::Mast { .. }) && e.status != EntityStatus::Fallen);
    if round {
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
        if round {
            d.painter.circle_stroke(centre, (size_pt / std::f32::consts::SQRT_2).max(4.5) + 5.0, Stroke::new(2.0, theme::SELECTION));
        } else {
            d.painter.add(Shape::closed_line(corners, Stroke::new(2.5, theme::SELECTION)));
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
        if labels && d.cam.m_per_pt < 3.0 {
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

    #[test]
    fn chains_follow_the_line_not_the_id_order() {
        // Four supports on a line, given in a scrambled order, plus one far away.
        let pts = [[0.0, 0.0], [300.0, 0.0], [100.0, 0.0], [200.0, 0.0], [5_000.0, 0.0]];
        let mut links: Vec<(usize, usize)> = chain_links(&pts, 700.0).into_iter().map(|(a, b)| (a.min(b), a.max(b))).collect();
        links.sort();
        assert_eq!(links, vec![(0, 2), (1, 3), (2, 3)], "neighbours along the line, nothing to the far one");
        // No support has more than two links and a ring is never closed.
        let ring: Vec<[f64; 2]> = (0..6).map(|i| [f64::from(i).cos() * 100.0, f64::from(i).sin() * 100.0]).collect();
        assert_eq!(chain_links(&ring, 1_000.0).len(), 5);
    }

    /// A world of `n` small houses on a grid plus a few pylons and poles.
    fn built_up_world(n: i64) -> World {
        use gor_core::entity::{Entity, Shape as S};
        use gor_core::ids::EntityId;
        use gor_core::world::WorldData;
        let base = fixture_world();
        let mut entities = Vec::new();
        for i in 0..n {
            entities.push(Entity {
                id: EntityId::new(format!("house-{i}")).unwrap(),
                kind: EntityKind::Building,
                name: String::new(),
                pos: PointMm::from_m(20 + (i % 30) * 14, 20 + (i / 30) * 14),
                yaw_mdeg: ((i * 37) % 90) as i32 * 1_000,
                shape: S::Box { length_mm: 11_000, width_mm: 9_000, height_mm: 6_000 },
                status: EntityStatus::Intact,
            });
        }
        for i in 0..4 {
            entities.push(Entity {
                id: EntityId::new(format!("tower-{i}")).unwrap(),
                kind: EntityKind::UtilityTower,
                name: String::new(),
                pos: PointMm::from_m(30 + i * 120, 700),
                yaw_mdeg: 0,
                shape: S::Mast { height_mm: 30_000, radius_mm: 400 },
                status: EntityStatus::Standing,
            });
            entities.push(Entity {
                id: EntityId::new(format!("pole-{i}")).unwrap(),
                kind: EntityKind::UtilityTower,
                name: String::new(),
                pos: PointMm::from_m(30 + i * 40, 600),
                yaw_mdeg: 0,
                shape: S::Mast { height_mm: 9_000, radius_mm: 150 },
                status: EntityStatus::Standing,
            });
        }
        let data = WorldData { entities, ..WorldData::default() };
        World::from_parts(base.exercise.clone(), "Built up".into(), base.kind, base.terrain.clone(), data).unwrap()
    }

    fn draw_once(world: World, camera: Camera2d) -> (EntityDrawStats, f64) {
        let snapshot = WorldSnapshot { vehicles: Vec::new(), ..fixture_snapshot(&fixture_world()) };
        let view = ViewState { camera, fit_pending: false, ..ViewState::default() };
        let mut h = Harness::builder().with_size(egui::vec2(800.0, 800.0)).build_ui_state(
            |ui, s: &mut State| {
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    let a = canvas_2d(ui, &s.world, &s.snapshot, &mut s.view, &mut s.relief);
                    s.actions.extend(a);
                });
            },
            State { world, snapshot, view, relief: ReliefCache::default(), actions: Vec::new() },
        );
        h.run_steps(2);
        (h.state().view.entity_stats, 0.0)
    }

    #[test]
    fn houses_are_footprints_when_zoomed_in_and_a_density_grid_when_zoomed_out() {
        // Close: 0.5 m per point, 11 x 9 m houses are about 12 points across.
        let (close, _) = draw_once(built_up_world(300), Camera2d::new([100.0, 100.0], 0.5));
        assert!(close.footprints > 10, "{close:?}");
        assert_eq!(close.cells, 0, "no density cells while footprints are drawn: {close:?}");
        // Far: 5 m per point, a house is 1 to 2 points: folded into cells, hardly any glyphs.
        let (far, _) = draw_once(built_up_world(300), Camera2d::new([200.0, 200.0], 5.0));
        assert_eq!(far.footprints, 0, "{far:?}");
        assert!(far.cells > 0 && far.clustered >= 250, "dense houses become heat cells: {far:?}");
        assert!(far.markers <= 20, "and not 300 identical glyphs: {far:?}");
        assert_eq!(far.supports, 4 + 4, "pylons and poles stay as symbols at this zoom");
        // Very far: poles are left to the line, pylons remain.
        let (whole, _) = draw_once(built_up_world(300), Camera2d::new([200.0, 200.0], 40.0));
        assert_eq!(whole.supports, 4, "{whole:?}");
    }

    #[test]
    fn a_tower_pole_is_a_thin_mast() {
        let w = built_up_world(1);
        assert!(w.entities.values().any(is_pole));
        assert!(w.entities.values().filter(|e| e.kind == EntityKind::UtilityTower).any(|e| !is_pole(e)));
    }

    #[test]
    fn following_keeps_the_vehicle_centred_and_a_drag_turns_it_off() {
        let mut view = ViewState { camera: Camera2d::new([0.0, 0.0], 9.0), ..ViewState::default() };
        view.start_following();
        assert!(view.camera.m_per_pt <= 2.0 + 1e-9, "zoomed in far enough to see the vehicle");
        let mut h = harness(view);
        h.run_steps(3);
        let drone = h.state().snapshot.vehicles[0].pos;
        let c = h.state().view.camera.centre_m;
        assert!((c[0] - m(drone.x_mm)).abs() < 1e-6 && (c[1] - m(drone.y_mm)).abs() < 1e-6, "centred on the drone: {c:?}");
        assert!(h.state().view.follow_vehicle);
        // The vehicle moves: the camera goes with it.
        h.state_mut().snapshot.vehicles[0].pos.x_mm += 25_000;
        h.run_steps(2);
        let c2 = h.state().view.camera.centre_m;
        assert!((c2[0] - c[0] - 25.0).abs() < 1e-6, "{c:?} -> {c2:?}");
        // A manual drag hands the camera back.
        let rect = h.state().view.canvas_rect.unwrap();
        let start = rect.center() + vec2(-250.0, 200.0);
        h.event(egui::Event::PointerMoved(start));
        press(&h, start, true);
        for i in 1..=6 {
            h.event(egui::Event::PointerMoved(start + vec2(10.0 * i as f32, 0.0)));
        }
        press(&h, start + vec2(60.0, 0.0), false);
        h.run();
        assert!(!h.state().view.follow_vehicle, "panning turns following off");
        let panned = h.state().view.camera.centre_m;
        h.state_mut().snapshot.vehicles[0].pos.x_mm += 25_000;
        h.run_steps(2);
        assert_eq!(h.state().view.camera.centre_m, panned, "and the camera stays where the user put it");
    }

    #[test]
    fn trails_grow_with_time_and_are_cut_back_on_a_rewind() {
        let world = fixture_world();
        let mut snap = fixture_snapshot(&world);
        let mut trails = std::collections::BTreeMap::new();
        let x0 = snap.vehicles[0].pos.x_mm;
        for tick in 1..=5u64 {
            snap.tick = tick;
            snap.vehicles[0].pos.x_mm = x0 + tick as i64 * 8_000;
            record_trails(&mut trails, &snap);
        }
        let id = snap.vehicles[0].id.clone();
        assert_eq!(trails[&id].len(), 5);
        snap.tick = 3;
        snap.vehicles[0].pos.x_mm = x0 + 24_000;
        record_trails(&mut trails, &snap);
        assert_eq!(trails[&id].last().unwrap().0, 3, "the future part of the track is dropped");
        assert_eq!(trails[&id].len(), 3);
    }
}
