//! View state: 2D camera, 3D orbit camera, selection, layers, view mode and
//! the hover readout.
//!
//! None of this is canonical. Changing the camera, the layers or the view mode
//! never touches simulation time; the engine never reads any of it.
//!
//! ## 2D frame of reference
//!
//! Exercise `x` is east and `y` is north. On screen, east is to the right and
//! north is **up** (screen `y` grows downwards, so world `y` is flipped).

use crate::actions::UiAction;
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use gor_core::geom::PointMm;
use gor_core::route::Route;
use gor_core::scene3d::OrbitCamera;
use gor_core::snapshot::Selection;

/// Which views the centre of the exercise screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewMode {
    /// The 2D canvas only.
    TwoD,
    /// The 3D view only.
    ThreeD,
    /// Both side by side (2D left, 3D right).
    #[default]
    Split,
}

impl ViewMode {
    /// All modes in toolbar order.
    pub const ALL: [ViewMode; 3] = [ViewMode::TwoD, ViewMode::ThreeD, ViewMode::Split];

    /// Toolbar label.
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::TwoD => "2D",
            ViewMode::ThreeD => "3D",
            ViewMode::Split => "Split",
        }
    }
    /// Whether the 2D canvas is visible.
    pub fn shows_2d(self) -> bool {
        matches!(self, ViewMode::TwoD | ViewMode::Split)
    }
    /// Whether the 3D view is visible.
    pub fn shows_3d(self) -> bool {
        matches!(self, ViewMode::ThreeD | ViewMode::Split)
    }
}

/// Layer visibility on the 2D canvas. Hidden layers are also not pickable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layers {
    pub relief: bool,
    pub route: bool,
    pub km_markers: bool,
    pub stops: bool,
    pub landmarks: bool,
    pub entities: bool,
    pub air_paths: bool,
    pub vehicles: bool,
    pub labels: bool,
    /// Map layers of a real-terrain pack (shown in the panel only when the world has layers).
    /// Land cover on the map (without the photograph).
    pub land_cover: bool,
    /// Land cover drawn as a tint over the satellite photograph: off by default, the photograph
    /// is the ground. The "Land cover" toggle stands for this one while the photograph is shown.
    pub land_cover_photo: bool,
    pub water: bool,
    pub roads_rail: bool,
    pub power_lines: bool,
    /// The satellite photograph under the map layers (shown only when the pack has imagery).
    pub satellite: bool,
}

impl Default for Layers {
    fn default() -> Self {
        Self {
            relief: true,
            route: true,
            km_markers: true,
            stops: true,
            landmarks: true,
            entities: true,
            air_paths: true,
            vehicles: true,
            labels: true,
            land_cover: true,
            land_cover_photo: false,
            water: true,
            roads_rail: true,
            power_lines: true,
            satellite: true,
        }
    }
}

impl Layers {
    /// Every layer with its display name, in panel order.
    pub fn entries_mut(&mut self) -> [(&'static str, &mut bool); 9] {
        [
            ("Shaded relief", &mut self.relief),
            ("Road", &mut self.route),
            ("Kilometre markers", &mut self.km_markers),
            ("Stops", &mut self.stops),
            ("Landmarks", &mut self.landmarks),
            ("Objects", &mut self.entities),
            ("Air paths", &mut self.air_paths),
            ("Vehicles", &mut self.vehicles),
            ("Labels", &mut self.labels),
        ]
    }

    /// The map-layer toggles of a real-terrain pack, in panel order. `over_photo`: the satellite
    /// photograph is shown, and "Land cover" is then its tint over the photograph.
    pub fn map_entries_mut(&mut self, over_photo: bool) -> [(&'static str, &mut bool); 4] {
        let cover = if over_photo { &mut self.land_cover_photo } else { &mut self.land_cover };
        [
            (crate::map_layers::LAND_COVER_LABEL, cover),
            (crate::map_layers::WATER_LABEL, &mut self.water),
            (crate::map_layers::ROADS_RAIL_LABEL, &mut self.roads_rail),
            (crate::map_layers::POWER_LINES_LABEL, &mut self.power_lines),
        ]
    }
}

/// How the 3D view colours the ground of a real-terrain pack. View state: the host sends it with
/// the scene and the worker repaints the terrain texture when it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ground3d {
    /// The satellite photograph (when the pack has imagery); otherwise the land-cover painting.
    pub satellite: bool,
    /// Roads, rail and water drawn lightly over the photograph (off by default: the photograph
    /// shows them).
    pub roads_over_photo: bool,
}

impl Default for Ground3d {
    fn default() -> Self {
        Self { satellite: true, roads_over_photo: false }
    }
}

/// The 2D camera: a centre in exercise metres and a zoom in metres per screen point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera2d {
    /// Exercise coordinates (east, north) at the centre of the canvas, metres.
    pub centre_m: [f64; 2],
    /// Metres per logical screen point. Clamped to
    /// [`Camera2d::MIN_M_PER_PT`]..=[`Camera2d::MAX_M_PER_PT`].
    pub m_per_pt: f64,
}

impl Default for Camera2d {
    fn default() -> Self {
        Self { centre_m: [0.0, 0.0], m_per_pt: 1.0 }
    }
}

impl Camera2d {
    /// Closest zoom: 5 mm per point.
    pub const MIN_M_PER_PT: f64 = 0.005;
    /// Farthest zoom: 1 km per point (an 80 km road is 80 points long).
    pub const MAX_M_PER_PT: f64 = 1_000.0;

    /// A camera with a clamped zoom.
    pub fn new(centre_m: [f64; 2], m_per_pt: f64) -> Self {
        let mut c = Self { centre_m, m_per_pt };
        c.clamp();
        c
    }

    fn clamp(&mut self) {
        if !self.m_per_pt.is_finite() {
            self.m_per_pt = 1.0;
        }
        self.m_per_pt = self.m_per_pt.clamp(Self::MIN_M_PER_PT, Self::MAX_M_PER_PT);
        for v in &mut self.centre_m {
            if !v.is_finite() {
                *v = 0.0;
            }
        }
    }

    /// Screen position of an exercise point given in metres.
    pub fn to_screen(&self, viewport: Rect, x_m: f64, y_m: f64) -> Pos2 {
        let c = viewport.center();
        pos2(
            c.x + ((x_m - self.centre_m[0]) / self.m_per_pt) as f32,
            c.y - ((y_m - self.centre_m[1]) / self.m_per_pt) as f32,
        )
    }

    /// Screen position of an exercise point given in millimetres.
    pub fn mm_to_screen(&self, viewport: Rect, p: PointMm) -> Pos2 {
        self.to_screen(viewport, p.x_mm as f64 / 1_000.0, p.y_mm as f64 / 1_000.0)
    }

    /// Exercise coordinates (metres) under a screen position.
    pub fn to_world(&self, viewport: Rect, p: Pos2) -> [f64; 2] {
        let c = viewport.center();
        [
            self.centre_m[0] + f64::from(p.x - c.x) * self.m_per_pt,
            self.centre_m[1] - f64::from(p.y - c.y) * self.m_per_pt,
        ]
    }

    /// The exercise rectangle visible in `viewport`, as `(min, max)` metres.
    pub fn visible_world_rect(&self, viewport: Rect) -> ([f64; 2], [f64; 2]) {
        let half = [f64::from(viewport.width()) * 0.5 * self.m_per_pt, f64::from(viewport.height()) * 0.5 * self.m_per_pt];
        (
            [self.centre_m[0] - half[0], self.centre_m[1] - half[1]],
            [self.centre_m[0] + half[0], self.centre_m[1] + half[1]],
        )
    }

    /// Show the whole exercise rectangle `min..max` (metres) with `margin_pt` points to spare.
    pub fn fit_rect(&mut self, viewport: Rect, min_m: [f64; 2], max_m: [f64; 2], margin_pt: f32) {
        let w = (max_m[0] - min_m[0]).abs();
        let h = (max_m[1] - min_m[1]).abs();
        let vw = f64::from((viewport.width() - 2.0 * margin_pt).max(1.0));
        let vh = f64::from((viewport.height() - 2.0 * margin_pt).max(1.0));
        self.centre_m = [(min_m[0] + max_m[0]) * 0.5, (min_m[1] + max_m[1]) * 0.5];
        self.m_per_pt = (w / vw).max(h / vh).max(0.05);
        self.clamp();
    }

    /// Fit every vertex of `route`.
    pub fn fit_route(&mut self, viewport: Rect, route: &Route) {
        if let Some((min, max)) = route_bounds_m(route) {
            self.fit_rect(viewport, min, max, 24.0);
        }
    }

    /// Centre on the point at `chainage_um` along `route`, keeping the zoom.
    pub fn jump_to_chainage(&mut self, route: &Route, chainage_um: i64) {
        let p = route.point_at(chainage_um);
        self.centre_on(p.x_mm as f64 / 1_000.0, p.y_mm as f64 / 1_000.0);
    }

    /// Centre on an exercise point in metres.
    pub fn centre_on(&mut self, x_m: f64, y_m: f64) {
        self.centre_m = [x_m, y_m];
        self.clamp();
    }

    /// Zoom by `factor` (> 1 zooms in) keeping the exercise point under
    /// `screen_point` fixed on screen.
    pub fn zoom_about(&mut self, viewport: Rect, screen_point: Pos2, factor: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        let anchor = self.to_world(viewport, screen_point);
        self.m_per_pt /= factor;
        self.clamp();
        let c = viewport.center();
        self.centre_m = [
            anchor[0] - f64::from(screen_point.x - c.x) * self.m_per_pt,
            anchor[1] + f64::from(screen_point.y - c.y) * self.m_per_pt,
        ];
        self.clamp();
    }

    /// Move the content by `delta_pt` screen points (as a drag does).
    pub fn pan(&mut self, delta_pt: Vec2) {
        self.centre_m[0] -= f64::from(delta_pt.x) * self.m_per_pt;
        self.centre_m[1] += f64::from(delta_pt.y) * self.m_per_pt;
        self.clamp();
    }
}

/// Bounding rectangle of a route's vertices, metres.
pub fn route_bounds_m(route: &Route) -> Option<([f64; 2], [f64; 2])> {
    let mut it = route.vertices().iter();
    let first = it.next()?;
    let mut min = [first.x_mm, first.y_mm];
    let mut max = min;
    for v in it {
        min = [min[0].min(v.x_mm), min[1].min(v.y_mm)];
        max = [max[0].max(v.x_mm), max[1].max(v.y_mm)];
    }
    let m = |v: i64| v as f64 / 1_000.0;
    Some(([m(min[0]), m(min[1])], [m(max[0]), m(max[1])]))
}

/// What the cursor is over on the 2D canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverReadout {
    pub x_m: f64,
    pub y_m: f64,
    /// Terrain height under the cursor (bilinear, integer mm), if loaded.
    pub ground_mm: Option<i64>,
}

impl HoverReadout {
    /// `"x 41.512 km, y 3.204 km, ground 102.4 m"`.
    pub fn text(&self) -> String {
        let ground = match self.ground_mm {
            Some(mm) => crate::format::mm_rounded_m(mm, 1),
            None => "\u{2014} (no terrain)".to_string(),
        };
        format!(
            "x {} km, y {} km, ground {ground}",
            crate::format::km_from_m(self.x_m),
            crate::format::km_from_m(self.y_m)
        )
    }
}

/// Everything about *how* the exercise is being looked at.
#[derive(Clone, Debug)]
pub struct ViewState {
    pub camera: Camera2d,
    /// The 3D camera; the host copies it into each `Scene3dRequest`.
    pub orbit: OrbitCamera,
    /// How the 3D view colours the ground (satellite photograph or map).
    pub ground3d: Ground3d,
    /// Shared by both views. Changed by the host applying [`UiAction::Select`]
    /// (see [`ViewState::apply`]); screens only emit the action.
    pub selection: Option<Selection>,
    pub layers: Layers,
    /// Changed by applying [`UiAction::SetView`].
    pub mode: ViewMode,
    pub hover: Option<HoverReadout>,
    /// Text in the object-list filter.
    pub object_filter: String,
    /// Text in the "jump to km" field.
    pub jump_km_text: String,
    /// Where the 2D canvas was drawn last frame (for camera operations
    /// triggered outside it, e.g. from the object list).
    pub canvas_rect: Option<Rect>,
    /// Where the 3D image area was last frame, in points. Multiply by
    /// `pixels_per_point` to get the size the host should request from the worker.
    pub view3d_rect: Option<Rect>,
    /// Fit the whole exercise on the next canvas frame (set on open).
    pub fit_pending: bool,
    /// Canvas frames left in which a change of the canvas rectangle (the side panels and the 3D
    /// pane are still settling) re-fits the road. Set by the first fit, cleared by any user
    /// camera input; never re-arms by itself.
    pub fit_settle_frames: u32,
    /// The camera (centre, metres per point) the last fit produced: a settling re-fit happens only
    /// while the camera still equals it, so a selection that moved the camera is never undone.
    pub fit_camera: Option<([f64; 2], f64)>,
    /// The 2D map keeps the selected (else first) vehicle in the centre. On by default in Run and
    /// Replay (the host calls [`ViewState::start_following`]); any manual pan or double-click
    /// centring turns it off, the "Follow vehicle" checkbox turns it back on.
    pub follow_vehicle: bool,
    /// Where each vehicle has been, as `(tick, position)`, kept by the canvas from the snapshots it
    /// draws: a rewind drops the part of the track in the future, a new run clears it.
    pub trails: std::collections::BTreeMap<gor_core::ids::VehicleId, Vec<(u64, PointMm)>>,
    /// What the canvas drew for objects last frame (footprints, markers, density cells).
    pub entity_stats: crate::canvas2d::EntityDrawStats,
    /// What the canvas drew of the map layers last frame.
    pub layer_stats: crate::map_layers::LayerDrawStats,
    /// The canvas drew the satellite photograph last frame (with its attribution).
    pub photo_shown: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            camera: Camera2d::default(),
            // Close enough to read pylons and houses from the followed drone (the shared default
            // is 400 m at -35 degrees).
            orbit: OrbitCamera { distance_m: 220.0, elevation_deg: -25.0, ..OrbitCamera::default() },
            ground3d: Ground3d::default(),
            selection: None,
            layers: Layers::default(),
            mode: ViewMode::default(),
            hover: None,
            object_filter: String::new(),
            jump_km_text: String::new(),
            canvas_rect: None,
            view3d_rect: None,
            fit_pending: true,
            fit_settle_frames: 0,
            fit_camera: None,
            follow_vehicle: false,
            trails: std::collections::BTreeMap::new(),
            entity_stats: crate::canvas2d::EntityDrawStats::default(),
            layer_stats: crate::map_layers::LayerDrawStats::default(),
            photo_shown: false,
        }
    }
}

/// Zoom (metres per point) a vehicle is followed at when the map was zoomed out further than
/// [`FOLLOW_ZOOM_ABOVE`].
pub const FOLLOW_M_PER_PT: f64 = 2.0;
/// Coarser than this (metres per point) the map is zoomed in when following starts.
pub const FOLLOW_ZOOM_ABOVE: f64 = 4.0;

/// Viewport assumed for camera operations before the canvas has been drawn once.
const FALLBACK_VIEWPORT: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 800.0, y: 600.0 } };

impl ViewState {
    /// Apply the view-only part of an action (selection, view mode). Atlas selection
    /// ([`UiAction::AtlasSelect`]) belongs to [`crate::AtlasState::apply`], not to this state.
    /// Returns `true` if the action changed view state. The host calls this for
    /// every returned action and handles the engine-facing ones itself.
    pub fn apply(&mut self, action: &UiAction) -> bool {
        match action {
            UiAction::Select(sel) => {
                self.selection = sel.clone();
                true
            }
            UiAction::SetView(mode) => {
                self.mode = *mode;
                true
            }
            _ => false,
        }
    }

    /// Follow the vehicle from now on, zoomed in far enough to see it (a whole-pack zoom shows a
    /// vehicle as a dot): coarser than [`FOLLOW_ZOOM_ABOVE`] metres per point becomes [`FOLLOW_M_PER_PT`].
    pub fn start_following(&mut self) {
        self.follow_vehicle = true;
        self.fit_pending = false;
        self.fit_settle_frames = 0;
        if self.camera.m_per_pt > FOLLOW_ZOOM_ABOVE {
            self.camera.m_per_pt = FOLLOW_M_PER_PT;
        }
    }

    /// The canvas viewport from the last frame (or a fallback before the first).
    pub fn viewport(&self) -> Rect {
        self.canvas_rect.unwrap_or(FALLBACK_VIEWPORT)
    }

    /// Fit the exercise rectangle `min..max` (metres) in the canvas.
    pub fn fit_rect(&mut self, min_m: [f64; 2], max_m: [f64; 2]) {
        let vp = self.viewport();
        self.camera.fit_rect(vp, min_m, max_m, 24.0);
    }

    /// Fit a whole route in the canvas.
    pub fn fit_route(&mut self, route: &Route) {
        let vp = self.viewport();
        self.camera.fit_route(vp, route);
    }

    /// Centre the canvas on a chainage along a route (zoom unchanged).
    pub fn jump_to_chainage(&mut self, route: &Route, chainage_um: i64) {
        self.camera.jump_to_chainage(route, chainage_um);
    }

    /// Zoom about a screen point of the canvas.
    pub fn zoom_about(&mut self, screen_point: Pos2, factor: f64) {
        let vp = self.viewport();
        self.camera.zoom_about(vp, screen_point, factor);
    }

    /// Pan the canvas by a screen delta.
    pub fn pan(&mut self, delta_pt: Vec2) {
        self.camera.pan(delta_pt);
    }

    /// Size in physical pixels the host should request for the 3D image.
    pub fn view3d_size_px(&self, pixels_per_point: f32) -> Option<[u32; 2]> {
        let r = self.view3d_rect?;
        let s = r.size() * pixels_per_point;
        (s.x >= 1.0 && s.y >= 1.0).then(|| [s.x.round() as u32, s.y.round() as u32])
    }
}

/// Default width of a side panel: the preferred width, but never more than `frac` of `total`, so
/// the map keeps room on a narrow window (900 px wide still leaves the 2D map readable).
pub fn side_width(total: f32, preferred: f32, frac: f32) -> f32 {
    preferred.min(total * frac).max(150.0)
}

/// Default width of the 3D pane in Split mode, given the width the central area has: 55% of it,
/// never less than half, leaving the 2D map at least 250 points where that still leaves half.
pub fn split_3d_width(central: f32) -> f32 {
    (central * 0.55).min(central - 250.0).max(central * 0.5)
}

/// A rect of the given size at the origin (handy for tests and fallbacks).
pub fn viewport_of_size(w: f32, h: f32) -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture_world;
    use gor_core::ids::RouteId;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn north_is_up_and_east_is_right() {
        let cam = Camera2d::new([400.0, 400.0], 1.0);
        let vp = viewport_of_size(800.0, 800.0);
        let origin = cam.to_screen(vp, 400.0, 400.0);
        let north = cam.to_screen(vp, 400.0, 450.0);
        let east = cam.to_screen(vp, 450.0, 400.0);
        assert!(north.y < origin.y, "larger y (north) is drawn higher");
        assert!(east.x > origin.x, "larger x (east) is drawn further right");
        assert!(approx(origin.x, 400.0) && approx(origin.y, 400.0));
        let back = cam.to_world(vp, north);
        assert!((back[0] - 400.0).abs() < 1e-6 && (back[1] - 450.0).abs() < 1e-6);
    }

    #[test]
    fn fit_route_contains_every_vertex() {
        let world = fixture_world();
        let route = &world.routes[&RouteId::new("road").unwrap()];
        let vp = Rect::from_min_size(pos2(100.0, 50.0), vec2(640.0, 360.0));
        let mut cam = Camera2d::new([-5_000.0, 9_000.0], 500.0);
        cam.fit_route(vp, route);
        for v in route.vertices() {
            let p = cam.mm_to_screen(vp, *v);
            assert!(vp.contains(p), "vertex {v:?} drawn at {p:?} outside {vp:?}");
        }
    }

    #[test]
    fn jump_to_chainage_centres_on_the_route_point() {
        let world = fixture_world();
        let route = &world.routes[&RouteId::new("road").unwrap()];
        let mut cam = Camera2d::new([0.0, 0.0], 2.0);
        cam.jump_to_chainage(route, 300_000_000);
        let p = route.point_at(300_000_000);
        assert!((cam.centre_m[0] - p.x_mm as f64 / 1_000.0).abs() < 1e-9);
        assert!((cam.centre_m[1] - p.y_mm as f64 / 1_000.0).abs() < 1e-9);
        assert_eq!(cam.m_per_pt, 2.0, "zoom unchanged");
        let vp = viewport_of_size(800.0, 600.0);
        let s = cam.mm_to_screen(vp, p);
        assert!(approx(s.x, 400.0) && approx(s.y, 300.0));
    }

    #[test]
    fn zoom_about_keeps_the_point_under_the_cursor() {
        let vp = viewport_of_size(800.0, 600.0);
        let mut cam = Camera2d::new([1_000.0, 2_000.0], 3.0);
        let cursor = pos2(123.0, 456.0);
        let before = cam.to_world(vp, cursor);
        cam.zoom_about(vp, cursor, 2.5);
        assert!((cam.m_per_pt - 1.2).abs() < 1e-9);
        let after = cam.to_world(vp, cursor);
        assert!((before[0] - after[0]).abs() < 1e-6 && (before[1] - after[1]).abs() < 1e-6);
        // Clamped zoom still keeps the point fixed.
        cam.zoom_about(vp, cursor, 1e9);
        assert_eq!(cam.m_per_pt, Camera2d::MIN_M_PER_PT);
        let clamped = cam.to_world(vp, cursor);
        assert!((before[0] - clamped[0]).abs() < 1e-6 && (before[1] - clamped[1]).abs() < 1e-6);
    }

    #[test]
    fn pan_moves_content_with_the_drag() {
        let vp = viewport_of_size(800.0, 600.0);
        let mut cam = Camera2d::new([0.0, 0.0], 2.0);
        let p = cam.to_screen(vp, 10.0, 10.0);
        cam.pan(vec2(30.0, -20.0));
        let q = cam.to_screen(vp, 10.0, 10.0);
        assert!(approx(q.x - p.x, 30.0) && approx(q.y - p.y, -20.0));
    }

    #[test]
    fn apply_changes_only_view_state() {
        let mut v = ViewState::default();
        assert_eq!(v.mode, ViewMode::Split);
        assert!(v.apply(&UiAction::SetView(ViewMode::TwoD)));
        assert_eq!(v.mode, ViewMode::TwoD);
        let sel = Selection::Landmark(gor_core::ids::LandmarkId::new("mast-hill").unwrap());
        assert!(v.apply(&UiAction::Select(Some(sel.clone()))));
        assert_eq!(v.selection, Some(sel));
        assert!(!v.apply(&UiAction::Step));
    }

    #[test]
    fn the_split_gives_the_3d_pane_at_least_half_and_side_panels_shrink_on_narrow_windows() {
        for central in [500.0f32, 800.0, 1200.0, 2000.0] {
            let w = split_3d_width(central);
            assert!(w >= central * 0.5 - 1e-3, "{central}: {w}");
            assert!(central - w >= (central * 0.45).min(250.0) - 1e-3, "{central}: the map keeps room, got {w}");
        }
        assert_eq!(side_width(1600.0, 270.0, 0.2), 270.0);
        assert!(side_width(900.0, 270.0, 0.2) < 200.0);
    }

    #[test]
    fn hover_readout_text() {
        let h = HoverReadout { x_m: 41_512.3, y_m: 3_204.0, ground_mm: Some(102_449) };
        assert_eq!(h.text(), "x 41.512 km, y 3.204 km, ground 102.4 m");
    }
}
