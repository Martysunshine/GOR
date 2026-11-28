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
//! The camera lives in the pack's own projection (kilometres, x east, y north,
//! see [`gor_atlas::Projection`]); on screen east is right and north is up.
//! `km_per_pt` is the number of kilometres in one logical screen point.

use egui::{Pos2, Rect, TextureHandle, Vec2, pos2};
use gor_atlas::{AtlasPack, Bounds, LonLat, Projection, ShadeStyle};
use std::collections::BTreeMap;

/// Closest zoom: 0.1 km per point (the relief cells are 1.9 km wide, so this is
/// already far finer than the data).
pub const MIN_KM_PER_PT: f64 = 0.1;
/// Space kept free around the region by "Fit region", in points.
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
    /// Fit the whole region on the next map frame (true until the first frame).
    pub fit_pending: bool,

    identity: (String, String),
    projection: Projection,
    bounds: Bounds,
    bounds_km: ([f64; 2], [f64; 2]),
    relief_texture: Option<TextureHandle>,
    relief_builds: u32,
    /// Indices into the place layer, most prominent first.
    place_order: Vec<usize>,
    /// Country name of each place (by index) per variant, by point-in-polygon.
    place_countries: BTreeMap<String, Vec<Option<String>>>,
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
    /// A fresh state for `atlas`: default variant, every layer on, the whole
    /// region fitted on the first frame.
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
        Self {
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
            identity: (m.pack_id.clone(), m.content_hash.clone()),
            projection,
            bounds: m.bounds,
            bounds_km,
            relief_texture: None,
            relief_builds: 0,
            place_order,
            place_countries: BTreeMap::new(),
        }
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

    /// Show the whole region.
    pub fn fit_region(&mut self, viewport: Rect) {
        let (lo, hi) = self.bounds_km;
        self.camera.centre_km = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5];
        self.camera.km_per_pt = self.fit_km_per_pt(viewport);
        self.clamp(viewport);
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

    /// The country of place number `index` under the active variant, by
    /// point-in-polygon (`None` if the cache is not filled yet, or the place is
    /// outside every outline).
    pub fn place_country_name(&self, index: usize) -> Option<&str> {
        self.place_countries.get(&self.variant)?.get(index)?.as_deref()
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
        assert_eq!(lines[2], "country: Ukraine");
        assert_eq!(lines[3], "nearest place: Kyiv (2 km)");
    }
}
