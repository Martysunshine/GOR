//! View state of the regional atlas screen.
//!
//! Nothing here is canonical and nothing here is persisted: the camera, the
//! layer toggles, the boundary variant, the selection and the go-to field are
//! all *view* state. The host creates one [`AtlasState`] per opened
//! [`AtlasPack`] ([`AtlasState::new`]) and passes it to
//! [`crate::atlas_screen::atlas_screen`] every frame.
//!
//! ## Frame of reference
//!
//! ## Ukraine first
//!
//! When the pack has a Ukraine ([`AtlasPack::ukraine_bounds`]) the first frame fits
//! Ukraine rather than the whole region ([`AtlasState::fit_initial`]), the other
//! countries are drawn dimmed, and places in neighbouring countries are hidden
//! unless [`AtlasState::show_neighbours`] is set. A pack without a Ukraine (the
//! synthetic test pack, an older pack) behaves as before: the whole region is
//! fitted and every place is shown.
//!
//! The camera lives in the pack's own projection (kilometres, x east, y north,
//! see [`gor_atlas::Projection`]); on screen east is right and north is up.
//! `km_per_pt` is the number of kilometres in one logical screen point.

use egui::{Pos2, Rect, TextureHandle, Vec2, pos2};
use gor_atlas::{AtlasPack, Bounds, LonLat, Projection, ShadeStyle};
use std::collections::BTreeMap;

/// Closest zoom: 2 m per point (street level; the 30 m relief is far coarser, the map vectors are not).
pub const MIN_KM_PER_PT: f64 = 0.002;
/// Space kept free around the region (or Ukraine) by the fit operations, in points.
pub const FIT_MARGIN_PT: f32 = 12.0;
/// Viewport assumed for camera operations before the map has been drawn once.
const FALLBACK_VIEWPORT: Rect = Rect { min: Pos2::ZERO, max: Pos2 { x: 800.0, y: 600.0 } };

/// What a click on the atlas selected. Atlas selections only *explore* the
/// atlas; they never open an exercise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AtlasSelection {
    /// A country, by feature id (e.g. `"UKR"`), under the active boundary variant.
    Country(String),
    /// A populated place, by feature id.
    Place(String),
}

/// Which layers the map draws. Hidden layers are not pickable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasLayers {
    pub relief: bool,
    pub countries: bool,
    pub lakes: bool,
    pub rivers: bool,
    pub places: bool,
    pub graticule: bool,
    pub labels: bool,
}

impl Default for AtlasLayers {
    fn default() -> Self {
        Self { relief: true, countries: true, lakes: true, rivers: true, places: true, graticule: true, labels: true }
    }
}

impl AtlasLayers {
    /// Every layer with its display name, in panel order.
    pub fn entries_mut(&mut self) -> [(&'static str, &mut bool); 7] {
        [
            ("Shaded relief", &mut self.relief),
            ("Countries", &mut self.countries),
            ("Lakes", &mut self.lakes),
            ("Rivers", &mut self.rivers),
            ("Places", &mut self.places),
            ("Graticule (5 degrees)", &mut self.graticule),
            ("Labels", &mut self.labels),
        ]
    }
}

/// The camera: the projected point (km) at the middle of the map and the zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasCamera {
    /// Projected kilometres (east, north) at the centre of the map.
    pub centre_km: [f64; 2],
    /// Kilometres per logical screen point.
    pub km_per_pt: f64,
}

impl AtlasCamera {
    /// Screen position of a projected point.
    pub fn to_screen(&self, viewport: Rect, km: [f64; 2]) -> Pos2 {
        let c = viewport.center();
        pos2(
            c.x + ((km[0] - self.centre_km[0]) / self.km_per_pt) as f32,
            c.y - ((km[1] - self.centre_km[1]) / self.km_per_pt) as f32,
        )
    }

    /// Projected point under a screen position.
    pub fn to_km(&self, viewport: Rect, p: Pos2) -> [f64; 2] {
        let c = viewport.center();
        [
            self.centre_km[0] + f64::from(p.x - c.x) * self.km_per_pt,
            self.centre_km[1] - f64::from(p.y - c.y) * self.km_per_pt,
        ]
    }

    /// The projected rectangle visible in `viewport`: `(min, max)`.
    pub fn visible_km(&self, viewport: Rect) -> ([f64; 2], [f64; 2]) {
        let half = [
            f64::from(viewport.width()) * 0.5 * self.km_per_pt,
            f64::from(viewport.height()) * 0.5 * self.km_per_pt,
        ];
        (
            [self.centre_km[0] - half[0], self.centre_km[1] - half[1]],
            [self.centre_km[0] + half[0], self.centre_km[1] + half[1]],
        )
    }
}

/// Why the hover readout says what it says; see [`AtlasHover::lines`].
#[derive(Clone, Debug, PartialEq)]
pub struct AtlasHover {
    /// Position under the cursor.
    pub at: LonLat,
    /// What the relief grid says there.
    pub relief: ReliefReadout,
    /// Country under the cursor by point-in-polygon, under the active variant.
    pub country: Option<String>,
    /// Nearest named place and its great-circle distance in km.
    pub nearest: Option<(String, f64)>,
}

/// The relief part of the hover readout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReliefReadout {
    /// Land with a finite surface height, metres.
    Surface(i16),
    /// Sea or other water: no land elevation is shown.
    Sea,
    /// Land whose source tile is missing or has no data.
    NoData,
    /// Outside the relief grid.
    Outside,
}

impl AtlasHover {
    /// The readout lines, in display order.
    pub fn lines(&self, relief_cell_arcsec: u32) -> Vec<String> {
        let elevation = match self.relief {
            ReliefReadout::Surface(m) => {
                format!("elevation {m} m (surface model, {relief_cell_arcsec} arc-second overview cell)")
            }
            ReliefReadout::Sea => "sea or water: no land elevation".to_string(),
            ReliefReadout::NoData => "no elevation data here (source tile missing)".to_string(),
            ReliefReadout::Outside => "outside the atlas".to_string(),
        };
        let country = match &self.country {
            Some(name) => format!("country: {name}"),
            None => "country: none (sea or outside the outlines)".to_string(),
        };
        let nearest = match &self.nearest {
            Some((name, km)) => format!("nearest place: {name} ({} km)", km.round() as i64),
            None => "nearest place: none in range".to_string(),
        };
        vec![format!("lat {:.4}, lon {:.4}", self.at.lat, self.at.lon), elevation, country, nearest]
    }
}

/// Parse the "Go to coordinate" text: `latitude, longitude` in decimal degrees
/// (`"50.45, 30.52"`; the separator is a comma, a semicolon or white space and
/// a trailing degree sign is allowed).
///
/// The error is the message shown beside the field. A point outside the pack's
/// `bounds` is rejected with the allowed range.
pub fn parse_coordinate(text: &str, bounds: &Bounds) -> Result<LonLat, String> {
    const EXAMPLE: &str = "Enter latitude, longitude in decimal degrees, for example 50.45, 30.52.";
    let parts: Vec<&str> = text.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if parts.len() != 2 {
        return Err(if parts.is_empty() {
            format!("Nothing entered. {EXAMPLE}")
        } else {
            format!("Expected two numbers, found {}. {EXAMPLE}", parts.len())
        });
    }
    let number = |part: &str, what: &str| -> Result<f64, String> {
        part.trim_end_matches('\u{b0}')
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("The {what} \"{part}\" is not a number. {EXAMPLE}"))
    };
    let lat = number(parts[0], "latitude")?;
    let lon = number(parts[1], "longitude")?;
    if !(-90.0..=90.0).contains(&lat) {
        return Err(format!("Latitude {lat} is outside the valid range -90 to 90 degrees."));
    }
    if !(-180.0..=180.0).contains(&lon) {
        return Err(format!("Longitude {lon} is outside the valid range -180 to 180 degrees."));
    }
    if !((bounds.south_deg..=bounds.north_deg).contains(&lat) && (bounds.west_deg..=bounds.east_deg).contains(&lon)) {
        return Err(format!(
            "{lat}, {lon} is outside this atlas. Allowed: latitude {} to {} degrees, longitude {} to {} degrees.",
            bounds.south_deg, bounds.north_deg, bounds.west_deg, bounds.east_deg
        ));
    }
    Ok(LonLat::new(lon, lat))
}

/// Everything about *how* the atlas is being looked at.
///
/// Tied to one pack: [`crate::atlas_screen::atlas_screen`] replaces it with a
/// fresh state if the pack it is given is not the one it was made for.
#[derive(Clone)]
pub struct AtlasState {
    pub camera: AtlasCamera,
    pub layers: AtlasLayers,
    /// Active boundary variant (`"ukr"`, `"pol"`, `"defacto"`).
    pub variant: String,
    pub selection: Option<AtlasSelection>,
    /// Text of the "Go to coordinate" field.
    pub goto_text: String,
    /// Why the last "Go" was refused; shown beside the field until the text changes.
    pub goto_error: Option<String>,
    /// Where the last successful "Go" went (drawn as a cross-hair).
    pub goto_marker: Option<LonLat>,
    /// Text of the place-list filter.
    pub place_filter: String,
    /// What is under the cursor now (`None` when the cursor is off the map).
    pub hover: Option<AtlasHover>,
    /// Where the map was drawn last frame.
    pub map_rect: Option<Rect>,
    /// Fit Ukraine (the whole region when the pack has no Ukraine) on the next map frame
    /// (true until the first frame).
    pub fit_pending: bool,
    /// Draw the oblast borders and names (default on; only when the pack has oblasts).
    pub show_oblasts: bool,
    /// Draw the coarse highways of Ukraine (default on; only when the pack has them).
    pub show_roads: bool,
    /// Draw the 30 arc-second Ukraine detail relief over the regional relief (default on).
    pub show_detail_relief: bool,
    /// Show places of neighbouring countries on the map (default off). The neighbours'
    /// outlines are always drawn, dimmed.
    pub show_neighbours: bool,
    /// The oblast under the cursor (name), if the pack has oblasts.
    pub hover_oblast: Option<String>,
    /// Street-level map, field selection and the convert flow.
    pub map: crate::map_ui::MapState,

    identity: (String, String),
    projection: Projection,
    bounds: Bounds,
    bounds_km: ([f64; 2], [f64; 2]),
    relief_texture: Option<TextureHandle>,
    relief_builds: u32,
    detail_tiles: Vec<DetailTile>,
    detail_builds: u32,
    /// Ukraine's bounding box (south-west, north-east) in the default convention.
    ukraine_box: Option<(LonLat, LonLat)>,
    /// Indices into the place layer, most prominent first.
    place_order: Vec<usize>,
    /// Country name of each place (by index) per variant, by point-in-polygon.
    place_countries: BTreeMap<String, Vec<Option<String>>>,
    /// Whether each place (by index) lies in Ukraine per variant, by point-in-polygon.
    place_ukraine: BTreeMap<String, Vec<bool>>,
}

impl std::fmt::Debug for AtlasState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AtlasState")
            .field("camera", &self.camera)
            .field("layers", &self.layers)
            .field("variant", &self.variant)
            .field("selection", &self.selection)
            .field("relief_texture_built", &self.relief_texture.is_some())
            .finish_non_exhaustive()
    }
}

impl AtlasState {
    /// A fresh state for `atlas`: default variant, every layer on, Ukraine (or the
    /// whole region if the pack has none) fitted on the first frame, neighbouring
    /// countries' places hidden.
    pub fn new(atlas: &AtlasPack) -> Self {
        let m = atlas.manifest();
        let projection = *atlas.projection();
        let bounds_km = projection.bounds_km(m);
        let places = &atlas.places().features;
        let mut place_order: Vec<usize> = (0..places.len()).collect();
        place_order.sort_by(|&a, &b| {
            let (pa, pb) = (&places[a], &places[b]);
            pb.capital
                .cmp(&pa.capital)
                .then(pa.rank.cmp(&pb.rank))
                .then(pb.pop_max.cmp(&pa.pop_max))
                .then_with(|| pa.id.cmp(&pb.id))
        });
        let ukraine_box = atlas
            .ukraine_bounds()
            .map(|b| (LonLat::new(b.west_deg, b.south_deg), LonLat::new(b.east_deg, b.north_deg)));
        let mut state = Self {
            camera: AtlasCamera {
                centre_km: [(bounds_km.0[0] + bounds_km.1[0]) * 0.5, (bounds_km.0[1] + bounds_km.1[1]) * 0.5],
                km_per_pt: 1.0,
            },
            layers: AtlasLayers::default(),
            variant: atlas.default_variant().to_string(),
            selection: None,
            goto_text: String::new(),
            goto_error: None,
            goto_marker: None,
            place_filter: String::new(),
            hover: None,
            map_rect: None,
            fit_pending: true,
            show_oblasts: true,
            show_roads: true,
            show_detail_relief: true,
            show_neighbours: false,
            hover_oblast: None,
            map: crate::map_ui::MapState::new(),
            identity: (m.pack_id.clone(), m.content_hash.clone()),
            projection,
            bounds: m.bounds,
            bounds_km,
            relief_texture: None,
            relief_builds: 0,
            detail_tiles: Vec::new(),
            detail_builds: 0,
            ukraine_box,
            place_order,
            place_countries: BTreeMap::new(),
            place_ukraine: BTreeMap::new(),
        };
        state.ensure_place_countries(atlas);
        state
    }

    /// Whether this state was made for `atlas`.
    pub fn is_for(&self, atlas: &AtlasPack) -> bool {
        let m = atlas.manifest();
        self.identity.0 == m.pack_id && self.identity.1 == m.content_hash
    }

    /// Apply the view part of an action. Returns `true` if it changed state.
    /// The screen has already applied its own actions; a host may call this
    /// for every returned action and it is harmless.
    pub fn apply(&mut self, action: &crate::UiAction) -> bool {
        match action {
            crate::UiAction::AtlasSelect(sel) => {
                let changed = self.selection != *sel;
                self.selection = sel.clone();
                changed
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------------ projection

    /// The pack's projection.
    pub fn projection(&self) -> &Projection {
        &self.projection
    }

    /// The pack's bounds in degrees.
    pub fn bounds(&self) -> &Bounds {
        &self.bounds
    }

    /// Screen position of a longitude/latitude.
    pub fn lonlat_to_screen(&self, viewport: Rect, p: LonLat) -> Pos2 {
        self.camera.to_screen(viewport, self.projection.project(p))
    }

    /// Longitude/latitude under a screen position.
    pub fn screen_to_lonlat(&self, viewport: Rect, p: Pos2) -> LonLat {
        self.projection.unproject(self.camera.to_km(viewport, p))
    }

    /// The map viewport from the last frame (or a fallback before the first).
    pub fn viewport(&self) -> Rect {
        self.map_rect.unwrap_or(FALLBACK_VIEWPORT)
    }

    // ------------------------------------------------------------------ camera

    /// The zoom at which the whole region just fits in `viewport`: the
    /// farthest the camera may go.
    pub fn fit_km_per_pt(&self, viewport: Rect) -> f64 {
        let (lo, hi) = self.bounds_km;
        let vw = f64::from((viewport.width() - 2.0 * FIT_MARGIN_PT).max(1.0));
        let vh = f64::from((viewport.height() - 2.0 * FIT_MARGIN_PT).max(1.0));
        ((hi[0] - lo[0]) / vw).max((hi[1] - lo[1]) / vh).max(MIN_KM_PER_PT)
    }

    /// Keep the zoom between [`MIN_KM_PER_PT`] and the fit zoom, and the
    /// centre inside the pack bounds.
    pub fn clamp(&mut self, viewport: Rect) {
        let (lo, hi) = self.bounds_km;
        if !self.camera.km_per_pt.is_finite() {
            self.camera.km_per_pt = self.fit_km_per_pt(viewport);
        }
        self.camera.km_per_pt = self.camera.km_per_pt.clamp(MIN_KM_PER_PT, self.fit_km_per_pt(viewport));
        for axis in 0..2 {
            let v = self.camera.centre_km[axis];
            self.camera.centre_km[axis] = if v.is_finite() { v.clamp(lo[axis], hi[axis]) } else { (lo[axis] + hi[axis]) * 0.5 };
        }
    }

    /// Show the whole region ("Region" button).
    pub fn fit_region(&mut self, viewport: Rect) {
        let (lo, hi) = self.bounds_km;
        self.camera.centre_km = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
        self.camera.km_per_pt = self.fit_km_per_pt(viewport);
        self.clamp(viewport);
    }

    /// Whether the pack has a Ukraine to focus on.
    pub fn has_ukraine(&self) -> bool {
        self.ukraine_box.is_some()
    }

    /// Show Ukraine's bounding box (default convention). Returns `false`, changing
    /// nothing, when the pack has no Ukraine.
    pub fn fit_ukraine(&mut self, viewport: Rect) -> bool {
        let Some((sw, ne)) = self.ukraine_box else { return false };
        self.fit_box(viewport, sw, ne);
        true
    }

    /// The first-frame camera: Ukraine, or the whole region when there is none.
    pub fn fit_initial(&mut self, viewport: Rect) {
        if !self.fit_ukraine(viewport) {
            self.fit_region(viewport);
        }
    }

    /// Show a longitude/latitude box (south-west, north-east corner) with a margin.
    pub fn fit_box(&mut self, viewport: Rect, sw: LonLat, ne: LonLat) {
        let (a, b) = (self.projection.project(sw), self.projection.project(ne));
        let vw = f64::from((viewport.width() - 2.0 * FIT_MARGIN_PT).max(1.0));
        let vh = f64::from((viewport.height() - 2.0 * FIT_MARGIN_PT).max(1.0));
        self.camera.centre_km = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
        self.camera.km_per_pt = ((b[0] - a[0]).abs() / vw).max((b[1] - a[1]).abs() / vh);
        self.clamp(viewport);
    }

    /// Centre on a position; with `km_per_pt` also zoom to it (never farther
    /// out than the current zoom).
    pub fn centre_on(&mut self, viewport: Rect, p: LonLat, km_per_pt: Option<f64>) {
        self.camera.centre_km = self.projection.project(p);
        if let Some(z) = km_per_pt {
            self.camera.km_per_pt = self.camera.km_per_pt.min(z);
        }
        self.clamp(viewport);
    }

    /// Zoom by `factor` (> 1 zooms in) keeping the longitude/latitude under
    /// `screen_point` fixed on screen (as far as the limits allow).
    pub fn zoom_about(&mut self, viewport: Rect, screen_point: Pos2, factor: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        let anchor = self.camera.to_km(viewport, screen_point);
        self.camera.km_per_pt = (self.camera.km_per_pt / factor).clamp(MIN_KM_PER_PT, self.fit_km_per_pt(viewport));
        let c = viewport.center();
        self.camera.centre_km = [
            anchor[0] - f64::from(screen_point.x - c.x) * self.camera.km_per_pt,
            anchor[1] + f64::from(screen_point.y - c.y) * self.camera.km_per_pt,
        ];
        self.clamp(viewport);
    }

    /// Zoom to `km_per_pt` about the centre of the map.
    pub fn zoom_to(&mut self, viewport: Rect, km_per_pt: f64) {
        self.camera.km_per_pt = km_per_pt;
        self.clamp(viewport);
    }

    /// Move the content by `delta_pt` screen points (as a drag does).
    pub fn pan(&mut self, viewport: Rect, delta_pt: Vec2) {
        self.camera.centre_km[0] -= f64::from(delta_pt.x) * self.camera.km_per_pt;
        self.camera.centre_km[1] += f64::from(delta_pt.y) * self.camera.km_per_pt;
        self.clamp(viewport);
    }

    // ------------------------------------------------------------------ go to

    /// Try the text of the "Go to coordinate" field. On success the map is
    /// centred on the point (zooming in to at most 1 km per point) and a marker
    /// is set; otherwise [`AtlasState::goto_error`] says why. Returns whether it went.
    pub fn submit_goto(&mut self) -> bool {
        match parse_coordinate(&self.goto_text, &self.bounds) {
            Ok(p) => {
                self.goto_error = None;
                self.goto_marker = Some(p);
                let vp = self.viewport();
                self.centre_on(vp, p, Some(1.0));
                true
            }
            Err(message) => {
                self.goto_error = Some(message);
                false
            }
        }
    }

    // ------------------------------------------------------------------ relief texture

    /// The shaded-relief texture, if it has been built or supplied.
    pub fn relief_texture(&self) -> Option<&TextureHandle> {
        self.relief_texture.as_ref()
    }

    /// Supply the shaded-relief texture yourself (for a host that renders it
    /// off the UI thread). Normally the screen builds it, once, on the first
    /// frame that shows the relief layer.
    pub fn set_relief_texture(&mut self, texture: TextureHandle) {
        self.relief_texture = Some(texture);
    }

    /// How many times the shaded-relief image has been rendered from the grid
    /// (1 after the first frame with the relief layer on, then never again).
    pub fn relief_build_count(&self) -> u32 {
        self.relief_builds
    }

    /// Build the shaded-relief texture from `Relief::shaded_rgba` once and keep it.
    pub fn ensure_relief_texture(&mut self, ctx: &egui::Context, atlas: &AtlasPack) -> &TextureHandle {
        self.relief_texture.get_or_insert_with(|| {
            self.relief_builds += 1;
            let relief = atlas.relief();
            let rgba = relief.shaded_rgba(&ShadeStyle::default());
            let image = egui::ColorImage::from_rgba_unmultiplied([relief.cols as usize, relief.rows as usize], &rgba);
            ctx.load_texture("gor.atlas.relief", image, egui::TextureOptions::LINEAR)
        })
    }

    /// The tiles of the Ukraine detail-relief image (empty until built). The image is
    /// split because it is wider than the smallest texture size a GPU must support.
    pub fn detail_tiles(&self) -> &[DetailTile] {
        &self.detail_tiles
    }

    /// How many times the detail relief image has been rendered (0 or 1).
    pub fn detail_build_count(&self) -> u32 {
        self.detail_builds
    }

    /// Build the detail-relief textures once; returns whether the pack has a detail relief.
    ///
    /// The image is the same shaded relief as the regional one, with its outer
    /// [`DETAIL_FEATHER_CELLS`] cells fading to transparent so the detail blends into the
    /// regional relief underneath instead of ending in a hard edge. It is cut into tiles no
    /// larger than the context's maximum texture side (2048 by default), each carrying one
    /// extra row/column of its neighbours so linear filtering shows no seam.
    pub fn ensure_detail_texture(&mut self, ctx: &egui::Context, atlas: &AtlasPack) -> bool {
        let Some(relief) = atlas.relief_detail() else { return false };
        if self.detail_tiles.is_empty() {
            self.detail_builds += 1;
            let (cols, rows) = (relief.cols as usize, relief.rows as usize);
            let mut rgba = relief.shaded_rgba(&ShadeStyle::default());
            feather_edges(&mut rgba, cols, rows, DETAIL_FEATHER_CELLS);
            let side = ctx.input(|i| i.max_texture_side).max(64) - 2;
            let (nx, ny) = (cols.div_ceil(side), rows.div_ceil(side));
            for j in 0..ny {
                for i in 0..nx {
                    let (c0, c1) = (i * cols / nx, (i + 1) * cols / nx);
                    let (r0, r1) = (j * rows / ny, (j + 1) * rows / ny);
                    let (e0, e1) = (c0.saturating_sub(1), (c1 + 1).min(cols));
                    let (f0, f1) = (r0.saturating_sub(1), (r1 + 1).min(rows));
                    let (w, h) = (e1 - e0, f1 - f0);
                    let mut buf = Vec::with_capacity(w * h * 4);
                    for r in f0..f1 {
                        buf.extend_from_slice(&rgba[(r * cols + e0) * 4..(r * cols + e1) * 4]);
                    }
                    let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &buf);
                    let texture = ctx.load_texture(
                        format!("gor.atlas.relief.detail.{i}.{j}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    let uv = Rect::from_min_max(
                        pos2((c0 - e0) as f32 / w as f32, (r0 - f0) as f32 / h as f32),
                        pos2((c1 - e0) as f32 / w as f32, (r1 - f0) as f32 / h as f32),
                    );
                    self.detail_tiles.push(DetailTile { texture, cols: c0..c1, rows: r0..r1, uv });
                }
            }
        }
        true
    }

    // ------------------------------------------------------------------ places

    /// Indices into `atlas.places().features`, national capitals first, then by
    /// rank (smaller is more prominent) and population.
    pub fn place_order(&self) -> &[usize] {
        &self.place_order
    }

    /// Fill the per-variant country-of-place cache for the active variant
    /// (point-in-polygon, never `adm0name`). Called by the screen every frame;
    /// does work only once per variant.
    pub fn ensure_place_countries(&mut self, atlas: &AtlasPack) {
        if !self.place_ukraine.contains_key(&self.variant) {
            let flags = atlas.places().features.iter().map(|p| atlas.place_is_ukraine(&self.variant, p)).collect();
            self.place_ukraine.insert(self.variant.clone(), flags);
        }
        if !self.place_countries.contains_key(&self.variant) {
            let names = atlas
                .places()
                .features
                .iter()
                .map(|p| atlas.place_country(&self.variant, p).map(|c| c.name.clone()))
                .collect();
            self.place_countries.insert(self.variant.clone(), names);
        }
    }

    /// Whether place number `index` is a neighbour's: the pack has a Ukraine and the place
    /// is not in it under the active variant (by point-in-polygon). `false` when the pack
    /// has no Ukraine or the cache is not filled yet, so such places are never hidden.
    pub fn place_is_neighbour(&self, index: usize) -> bool {
        self.ukraine_box.is_some()
            && self.place_ukraine.get(&self.variant).and_then(|v| v.get(index)).is_some_and(|in_ukraine| !in_ukraine)
    }

    /// Whether place number `index` may be drawn: Ukrainian places always, neighbours'
    /// only with [`AtlasState::show_neighbours`].
    pub fn place_shown(&self, index: usize) -> bool {
        self.show_neighbours || !self.place_is_neighbour(index)
    }

    /// The country of place number `index` under the active variant, by
    /// point-in-polygon (`None` if the cache is not filled yet, or the place is
    /// outside every outline).
    pub fn place_country_name(&self, index: usize) -> Option<&str> {
        self.place_countries.get(&self.variant)?.get(index)?.as_deref()
    }
}

/// One texture of the detail relief: the cells `cols × rows` of the grid, drawn from `uv`.
#[derive(Clone)]
pub struct DetailTile {
    pub texture: TextureHandle,
    /// Columns of the detail grid this tile shows (west to east).
    pub cols: std::ops::Range<usize>,
    /// Rows of the detail grid this tile shows (north to south).
    pub rows: std::ops::Range<usize>,
    /// The part of the texture to draw (the texture holds one more cell on interior sides).
    pub uv: Rect,
}

/// Cells at the edge of the detail relief image that fade out (about 11 km at 30 arc-seconds).
pub const DETAIL_FEATHER_CELLS: usize = 12;

/// Scale the alpha of an RGBA image to nearly 0 at its outer edge and back to 255 `cells` cells in.
fn feather_edges(rgba: &mut [u8], cols: usize, rows: usize, cells: usize) {
    if cells == 0 || cols == 0 || rows == 0 {
        return;
    }
    for r in 0..rows {
        let dr = r.min(rows - 1 - r);
        for c in 0..cols {
            let d = dr.min(c).min(cols - 1 - c);
            if d < cells {
                let a = &mut rgba[(r * cols + c) * 4 + 3];
                *a = ((u32::from(*a) * (d as u32 * 2 + 1)) / (cells as u32 * 2)).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Bounds {
        Bounds { west_deg: 13.0, east_deg: 45.0, south_deg: 43.0, north_deg: 57.0 }
    }

    #[test]
    fn coordinates_are_parsed_and_validated() {
        let b = bounds();
        let p = parse_coordinate("50.45, 30.52", &b).unwrap();
        assert_eq!((p.lat, p.lon), (50.45, 30.52));
        assert_eq!(parse_coordinate("  50.45 ; 30.52 ", &b), Ok(p));
        assert_eq!(parse_coordinate("50.45 30.52", &b), Ok(p));
        assert_eq!(parse_coordinate("50.45\u{b0}, 30.52\u{b0}", &b), Ok(p));
        assert!(parse_coordinate("95, 30", &b).unwrap_err().contains("-90 to 90"));
        assert!(parse_coordinate("50, 200", &b).unwrap_err().contains("-180 to 180"));
        assert!(parse_coordinate("abc", &b).unwrap_err().contains("Expected two numbers"));
        assert!(parse_coordinate("abc, 30", &b).unwrap_err().contains("not a number"));
        assert!(parse_coordinate("nan, 30", &b).unwrap_err().contains("not a number"));
        assert!(parse_coordinate("", &b).unwrap_err().contains("Nothing entered"));
        assert!(parse_coordinate("50,45 30,52", &b).unwrap_err().contains("Expected two numbers"));
        let outside = parse_coordinate("10, 5", &b).unwrap_err();
        assert!(outside.contains("latitude 43 to 57") && outside.contains("longitude 13 to 45"), "{outside}");
    }

    #[test]
    fn the_detail_image_fades_at_its_edge_only() {
        let (cols, rows) = (40, 30);
        let mut img = vec![255u8; cols * rows * 4];
        feather_edges(&mut img, cols, rows, 12);
        let alpha = |c: usize, r: usize| img[(r * cols + c) * 4 + 3];
        assert!(alpha(0, 15) < 20 && alpha(20, 0) < 20, "the outermost cells are nearly transparent");
        assert_eq!(alpha(20, 15), 255, "the middle is untouched");
        assert!(alpha(3, 15) > alpha(0, 15) && alpha(11, 15) > alpha(3, 15), "alpha ramps up");
        assert_eq!(alpha(12, 15), 255);
        assert_eq!(img[0], 255, "colour channels are not touched");
    }

    #[test]
    fn hover_lines_say_what_the_data_says() {
        let h = AtlasHover {
            at: LonLat::new(30.5234, 50.4501),
            relief: ReliefReadout::Surface(187),
            country: Some("Ukraine".into()),
            nearest: Some(("Kyiv".into(), 2.4)),
        };
        let lines = h.lines(60);
        assert_eq!(lines[0], "lat 50.4501, lon 30.5234");
        assert_eq!(lines[1], "elevation 187 m (surface model, 60 arc-second overview cell)");
        assert_eq!(h.lines(30)[1], "elevation 187 m (surface model, 30 arc-second overview cell)");
        assert_eq!(lines[2], "country: Ukraine");
        assert_eq!(lines[3], "nearest place: Kyiv (2 km)");
    }
}
