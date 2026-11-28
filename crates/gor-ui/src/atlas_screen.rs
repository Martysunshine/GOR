//! The atlas screen: a bird's-eye map of Ukraine, with its neighbours as dimmed context.
//!
//! ```text
//! +-----------------------------------------------------------------------+
//! | [Back] Ukraine atlas | [Ukraine]  Region  Kyiv | Go to coordinate ..   |  top bar
//! | Indicative simulation ...                                             |  banner
//! +----------------+--------------------------------------+---------------+
//! | Layers         |                                      | Details       |
//! | Boundaries     |        map (relief, countries,       | (selection)   |
//! | Relief label   |         rivers, places, graticule)   | Places        |
//! | Sources        |   scale bar              readout     | (list)        |
//! +----------------+--------------------------------------+---------------+
//! ```
//!
//! ## Contract
//!
//! `atlas_screen(ui, &atlas, &mut state)` is a pure function of the opened
//! [`AtlasPack`] and the view state in [`AtlasState`]; it does no I/O. Per frame
//! the host passes the same `AtlasPack` (opened once, read-only) and a
//! persistent `AtlasState` made with [`AtlasState::new`]. The shaded-relief
//! texture is built once from `Relief::shaded_rgba` by the screen itself, on the
//! first frame that shows the relief layer, and kept in the state
//! ([`AtlasState::relief_texture`]).
//!
//! Dragging pans, scrolling zooms about the cursor, a double click centres.
//! Clicking a place or a country **selects** it (shown in the details panel and
//! announced as [`UiAction::AtlasSelect`]); an atlas click never opens an
//! exercise. The only other actions are [`UiAction::BackToStart`] from the
//! Back button. Merely rendering emits nothing.
//!
//! ## Ukraine first
//!
//! * The first frame fits Ukraine ("Ukraine" is the primary button, "Region" shows the
//!   whole atlas). A pack without a Ukraine falls back to the whole region.
//! * Neighbouring countries are drawn dimmed (muted veil and outline); their places are
//!   hidden unless "Show neighbouring countries" is ticked (default off). Ukraine's own
//!   border stays prominent. "Neighbour" is decided by point-in-polygon under the active
//!   boundary variant, so Crimea follows the convention.
//! * Oblast borders and names (layer "Oblasts", default on) and coarse highways are drawn
//!   over Ukraine. The oblast layer follows the `ukr` convention: its Crimea and
//!   Sevastopol features are hidden when the active variant does not show them as Ukraine.
//! * The 30 arc-second detail relief is blended over the 60 arc-second context relief; the
//!   hover readout reads the finest relief under the cursor and says which resolution it is.
//!
//! ## What the map says about itself
//!
//! * Countries come from the active boundary variant; the convention sentence
//!   from the pack is shown under the selector. A place's country is always
//!   [`AtlasPack::place_country`] (point-in-polygon), never the source's
//!   `adm0name`, which is wrong for Crimean towns.
//! * The relief is a 30 arc-second (Ukraine) and 60 arc-second (region) overview of a
//!   3 arc-second surface model (vegetation and buildings included); the manifest's relief
//!   labels are shown in full and the map legend never names the native sampling alone.
//! * The projection is equirectangular and true along its standard parallel and
//!   along meridians; the scale bar says so.

use crate::actions::UiAction;
use crate::atlas_state::{AtlasHover, AtlasSelection, AtlasState, ReliefReadout};
use crate::banner::{BannerScope, banner};
use crate::canvas2d::nice_length_m;
use crate::theme;
use egui::epaint::{Vertex, WHITE_UV};
use egui::{
    Align2, Button, CentralPanel, Color32, FontId, Key, Mesh, Painter, Panel, Pos2, Rangef, Rect, RichText, ScrollArea,
    Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2,
};
use gor_atlas::{AtlasPack, LonLat, PointFeature, PolygonFeature, Projection};

/// Accessible name of the map widget.
pub const MAP_LABEL: &str = "Regional map";
/// Accessible name of the "Go to coordinate" field.
pub const GOTO_LABEL: &str = "Go to coordinate";
/// Accessible name of the place-list filter.
pub const FILTER_LABEL: &str = "Filter places";
/// Shown in the details panel when nothing is selected.
pub const NOTHING_SELECTED: &str = "Nothing selected. Click a country or a place on the map.";
/// Checkbox that shows the places of neighbouring countries.
pub const SHOW_NEIGHBOURS_LABEL: &str = "Show neighbouring countries";
/// Checkbox of the oblast layer.
pub const OBLASTS_LABEL: &str = "Oblasts";
/// Checkbox of the highway layer.
pub const HIGHWAYS_LABEL: &str = "Highways (coarse)";
/// Checkbox of the detail relief.
pub const DETAIL_RELIEF_LABEL: &str = "Ukraine detail relief (30 arc-second)";
/// Legend of the place markers.
pub const MARKER_LEGEND: &str = "Square: national capital. Ring: regional capital. Dot: other place.";

/// Radius within which a click picks a place marker, points.
const PICK_RADIUS_PT: f32 = 10.0;
/// Most place markers drawn in one frame.
const MAX_MARKERS: usize = 400;
/// Below this zoom (km per point) every Ukrainian regional capital gets a marker and a label.
const OBLAST_CAPITAL_ZOOM: f64 = 1.6;
/// Oblast names are drawn below this zoom (km per point).
const OBLAST_NAME_ZOOM: f64 = 3.2;
/// Highways are drawn below this zoom (km per point).
const HIGHWAY_ZOOM: f64 = 2.8;

/// Colours that belong to the atlas map only.
mod palette {
    use egui::Color32;
    /// Sea inside the pack bounds when the relief is hidden.
    pub const SEA: Color32 = Color32::from_rgb(0x1c, 0x2a, 0x36);
    /// River lines.
    pub const RIVER: Color32 = Color32::from_rgb(0x2f, 0x6f, 0xa8);
    /// Lake fill.
    pub const LAKE: Color32 = Color32::from_rgba_premultiplied(0x2e, 0x5f, 0x8d, 0xd2);
    /// Country outlines over the (light) relief.
    pub const OUTLINE_ON_RELIEF: Color32 = Color32::from_rgb(0x2a, 0x33, 0x40);
    /// Country outlines over the plain dark background.
    pub const OUTLINE_PLAIN: Color32 = Color32::from_rgb(0x9f, 0xb0, 0xc0);
    /// Graticule over the relief.
    pub const GRATICULE_ON_RELIEF: Color32 = Color32::from_rgba_premultiplied(0x0a, 0x0c, 0x10, 0x5a);
    /// Graticule over the plain background.
    pub const GRATICULE_PLAIN: Color32 = Color32::from_rgba_premultiplied(0x30, 0x34, 0x38, 0x30);
    /// Veil over neighbouring countries on the relief (they are context, not the subject).
    pub const NEIGHBOUR_VEIL: Color32 = Color32::from_rgba_premultiplied(0x0a, 0x0c, 0x0f, 0x8c);
    /// Veil over neighbouring countries on the plain background.
    pub const NEIGHBOUR_VEIL_PLAIN: Color32 = Color32::from_rgba_premultiplied(0x18, 0x1a, 0x1c, 0x40);
    /// Outline of a neighbouring country.
    pub const NEIGHBOUR_OUTLINE: Color32 = Color32::from_rgba_premultiplied(0x78, 0x80, 0x88, 0x96);
    /// Faint tint inside Ukraine.
    pub const UKRAINE_TINT: Color32 = Color32::from_rgba_premultiplied(0x1e, 0x1a, 0x0a, 0x1c);
    /// Halo under Ukraine's border.
    pub const UKRAINE_HALO: Color32 = Color32::from_rgba_premultiplied(0x80, 0x80, 0x80, 0x80);
    /// Oblast borders over the relief.
    pub const OBLAST_ON_RELIEF: Color32 = Color32::from_rgba_premultiplied(0x3a, 0x20, 0x48, 0xc0);
    /// Oblast borders over the plain background.
    pub const OBLAST_PLAIN: Color32 = Color32::from_rgba_premultiplied(0x98, 0x7a, 0xac, 0x96);
    /// Highways.
    pub const HIGHWAY: Color32 = Color32::from_rgba_premultiplied(0xb4, 0x64, 0x20, 0xd0);
    /// Muted country tints (unmultiplied RGB); the alpha is chosen at draw time.
    pub const COUNTRY_TINTS: [[u8; 3]; 8] = [
        [0xd9, 0x8e, 0x6b],
        [0x6b, 0xa8, 0xd9],
        [0xd9, 0xc4, 0x6b],
        [0x8f, 0xc9, 0x7f],
        [0xc2, 0x8f, 0xd9],
        [0x6b, 0xd9, 0xc4],
        [0xd9, 0x6b, 0x9a],
        [0xa8, 0xa8, 0xa8],
    ];
}

/// Draw the atlas screen in all the space `ui` has left and return what the
/// user asked for. See the module documentation for the layout and contract.
pub fn atlas_screen(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) -> Vec<UiAction> {
    if !state.is_for(atlas) {
        *state = AtlasState::new(atlas);
    }
    state.ensure_place_countries(atlas);
    let mut actions = Vec::new();

    Panel::top("gor.atlas.top").show(ui, |ui| actions.extend(top_bar(ui, atlas, state)));
    Panel::top("gor.atlas.banner").show(ui, |ui| banner(ui, BannerScope::General));
    Panel::left("gor.atlas.left").default_size(310.0).size_range(Rangef::new(240.0, 520.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.atlas.left.scroll").auto_shrink([false, false]).show(ui, |ui| {
            left_panel(ui, atlas, state);
        });
    });
    Panel::right("gor.atlas.right").default_size(300.0).size_range(Rangef::new(220.0, 520.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.atlas.right.scroll").auto_shrink([false, false]).show(ui, |ui| {
            actions.extend(right_panel(ui, atlas, state));
        });
    });
    CentralPanel::no_frame().show(ui, |ui| actions.extend(map(ui, atlas, state)));
    actions.extend(crate::map_ui::panel::convert_window(ui.ctx(), &mut state.map));
    if !actions.is_empty() {
        // The host observes the actions after this frame was drawn; make sure
        // the result shows without waiting for the next input event.
        ui.ctx().request_repaint();
    }
    actions
}

// ---------------------------------------------------------------------------
// Top bar
// ---------------------------------------------------------------------------

fn top_bar(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Back").on_hover_text("Return to the start screen.").clicked() {
            actions.push(UiAction::BackToStart);
        }
        ui.heading("Ukraine atlas");
        ui.separator();
        let viewport = state.viewport();
        let primary = Button::new(RichText::new("Ukraine").strong().color(theme::PANEL_BG)).fill(theme::ACCENT);
        let clicked = ui
            .add_enabled(state.has_ukraine(), primary)
            .on_hover_text("Fit Ukraine (the default view).")
            .clicked();
        if clicked {
            state.fit_ukraine(viewport);
        }
        if ui.button("Kharkiv").on_hover_text("Kharkiv and its surroundings (about 40 km wide); selects a 6 km square at the city centre.").clicked() {
            let c = LonLat::new(36.2304, 49.9935);
            state.camera.km_per_pt = 0.05;
            state.centre_on(viewport, c, Some(0.05));
            state.zoom_to(viewport, 0.05);
            state.map.select_default_at(c.lat, c.lon);
        }
        for (name, kmpp, tip) in [("Oblast", 0.3, "About 200 km across."), ("District", 0.05, "About 40 km across."), ("Street", 0.01, "About 8 km across: roads, buildings and power lines load.")] {
            if ui.button(name).on_hover_text(tip).clicked() {
                state.zoom_to(viewport, kmpp);
            }
        }
        if ui.button("Region").on_hover_text("Show the whole atlas region, with the neighbouring countries.").clicked() {
            state.fit_region(viewport);
        }
        let kyiv = atlas.places().features.iter().find(|p| p.name == "Kyiv");
        let clicked = ui.add_enabled(kyiv.is_some(), Button::new("Kyiv")).on_hover_text("Centre on Kyiv.").clicked();
        if clicked && let Some(p) = kyiv {
            state.centre_on(viewport, p.at, Some(0.4));
        }
        ui.separator();
        let label = ui.label("Go to coordinate");
        let hint = "lat, lon  e.g. 50.45, 30.52";
        let edit = ui
            .add(TextEdit::singleline(&mut state.goto_text).hint_text(hint).desired_width(170.0))
            .labelled_by(label.id)
            .accessible_name(GOTO_LABEL);
        if edit.changed() {
            state.goto_error = None;
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let go = ui.button("Go").on_hover_text("Centre the map on this latitude and longitude.");
        if go.clicked() || enter {
            state.submit_goto();
        }
        if let Some(message) = &state.goto_error {
            ui.label(RichText::new(message.as_str()).small().color(theme::ERROR));
        }
    });
    actions
}

/// Whether an oblast is drawn under the active boundary variant. The oblast layer follows
/// the `ukr` convention: a feature the source files under another country (Crimea and
/// Sevastopol, `source_adm0_a3` not `UKR`) is shown only when the variant puts it in Ukraine.
fn oblast_shown(atlas: &AtlasPack, state: &AtlasState, f: &PolygonFeature) -> bool {
    f.props.get("source_adm0_a3").is_none_or(|a| a == gor_atlas::UKRAINE_ID)
        || atlas.country_at(&state.variant, f.label_anchor).is_some_and(|c| atlas.is_ukraine(c))
}

/// The oblast name under `at`, if the pack has oblasts and the active variant shows it.
fn oblast_name_at(atlas: &AtlasPack, state: &AtlasState, at: LonLat) -> Option<String> {
    let f = atlas.oblast_at(at)?;
    oblast_shown(atlas, state, f).then(|| f.name.clone())
}

/// Arc-seconds per cell of a relief grid.
fn relief_arcsec(relief: &gor_atlas::Relief) -> u32 {
    (relief.georef.cell_deg * 3600.0).round() as u32
}

/// The hover readout lines for the current hover (empty when the cursor is off the map).
/// The elevation line names the resolution of the relief it was read from: the 30 arc-second
/// detail inside Ukraine's box, the 60 arc-second regional relief elsewhere.
fn readout_lines(atlas: &AtlasPack, state: &AtlasState) -> Vec<String> {
    let Some(h) = &state.hover else { return Vec::new() };
    let mut lines = h.lines(relief_arcsec(atlas.best_relief_at(h.at)));
    if let Some(name) = &state.hover_oblast {
        lines.insert(3, format!("oblast: {name}"));
    }
    lines
}

// ---------------------------------------------------------------------------
// Left panel: layers, boundaries, relief, sources
// ---------------------------------------------------------------------------

fn left_panel(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) {
    ui.heading("Layers");
    for (name, flag) in state.layers.entries_mut() {
        ui.checkbox(flag, name);
    }
    if atlas.oblasts().is_some() {
        ui.checkbox(&mut state.show_oblasts, OBLASTS_LABEL);
    }
    if atlas.roads().is_some() {
        ui.checkbox(&mut state.show_roads, HIGHWAYS_LABEL);
    }
    if atlas.relief_detail().is_some() {
        ui.checkbox(&mut state.show_detail_relief, DETAIL_RELIEF_LABEL);
    }
    if state.has_ukraine() {
        ui.checkbox(&mut state.show_neighbours, SHOW_NEIGHBOURS_LABEL)
            .on_hover_text("Show the places of the neighbouring countries. Their outlines are always drawn, dimmed.");
    }
    ui.label(RichText::new(MARKER_LEGEND).small().color(theme::TEXT_WEAK));

    ui.separator();
    ui.heading("Boundaries");
    let variants = ordered_variants(atlas);
    ui.horizontal_wrapped(|ui| {
        for (id, _) in &variants {
            if ui.add(Button::selectable(state.variant == *id, id.as_str())).clicked() && state.variant != *id {
                state.variant = id.clone();
                state.ensure_place_countries(atlas);
            }
        }
    });
    if let Some((_, sentence)) = variants.iter().find(|(id, _)| *id == state.variant) {
        ui.label(RichText::new(sentence.as_str()).color(theme::TEXT_WEAK));
    }

    ui.separator();
    ui.heading("Relief");
    if let Some(detail) = atlas.relief_detail() {
        ui.label(RichText::new("Ukraine detail").strong());
        ui.label(detail.label());
        ui.label(
            RichText::new(format!(
                "{} overview of the same surface model over Ukraine only, blended over the regional relief at its edge.",
                arcsec(relief_arcsec(detail))
            ))
            .small()
            .color(theme::TEXT_WEAK),
        );
        ui.add_space(4.0);
        ui.label(RichText::new("Regional context").strong());
    }
    let relief = &atlas.manifest().relief;
    ui.label(atlas.relief().label());
    ui.label(
        RichText::new(format!(
            "{} overview of a surface model: {}. Native sampling {}.",
            arcsec(relief.cell_arcsec),
            relief.kind,
            relief.native_sampling
        ))
        .small()
        .color(theme::TEXT_WEAK),
    );

    ui.separator();
    ui.heading("Sources");
    for s in &atlas.manifest().sources {
        ui.add_space(2.0);
        ui.label(RichText::new(s.title.as_str()).strong());
        ui.label(RichText::new(format!("Version {}, dated {}", s.version, s.date)).small().color(theme::TEXT_WEAK));
        ui.label(RichText::new(format!("Licence: {}", s.licence)).small().color(theme::TEXT_WEAK));
        for line in s.credit.iter().chain(s.notice.iter()).filter(|t| !t.trim().is_empty()) {
            ui.label(RichText::new(line.as_str()).small());
        }
        if let Some(doi) = &s.doi {
            ui.label(RichText::new(format!("DOI {doi}")).small().color(theme::TEXT_WEAK));
        }
    }
    ui.add_space(4.0);
    let m = atlas.manifest();
    ui.label(format!("Map data as of {}, retrieved {}.", m.pack_version, m.retrieved));
}

/// `"60 arc-second"`.
fn arcsec(n: u32) -> String {
    format!("{n} arc-second")
}

/// `(variant, convention sentence)` with the pack's default variant first.
fn ordered_variants(atlas: &AtlasPack) -> Vec<(String, String)> {
    let mut v = atlas.variants();
    let default = atlas.default_variant().to_string();
    v.sort_by_key(|(id, _)| *id != default);
    v
}

// ---------------------------------------------------------------------------
// Right panel: details of the selection and the place list
// ---------------------------------------------------------------------------

fn right_panel(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    crate::map_ui::panel::field_panel(ui, &mut state.map);
    ui.separator();
    crate::map_ui::panel::cache_panel(ui, &mut state.map);
    crate::map_ui::panel::help_panel(ui, &mut state.map);
    ui.separator();
    ui.heading("Details");
    details(ui, atlas, state, &mut actions);
    ui.separator();
    ui.heading("Place list");
    actions.extend(place_list(ui, atlas, state));
    actions
}

fn details(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState, actions: &mut Vec<UiAction>) {
    let selection = state.selection.clone();
    match selection {
        None => {
            ui.label(RichText::new(NOTHING_SELECTED).color(theme::TEXT_WEAK));
        }
        Some(AtlasSelection::Country(id)) => {
            let found = atlas.countries(&state.variant).and_then(|l| l.feature(&id));
            let Some(c) = found else {
                // The selected country does not exist under this variant (e.g. Kosovo).
                state.selection = None;
                actions.push(UiAction::AtlasSelect(None));
                ui.label(RichText::new(NOTHING_SELECTED).color(theme::TEXT_WEAK));
                return;
            };
            ui.label(RichText::new(c.name.as_str()).heading());
            let prop = |k: &str| c.props.get(k).filter(|v| !v.is_empty()).cloned();
            egui::Grid::new("gor.atlas.details.country").num_columns(2).show(ui, |ui| {
                row(ui, "Kind", "Country");
                row(ui, "Boundaries", &format!("{} convention", state.variant));
                if let Some(v) = prop("iso_a3") {
                    row(ui, "ISO code", &v);
                }
                if let Some(v) = prop("pop_est") {
                    row(ui, "Population (estimate)", &group_thousands(&v));
                }
                if let Some(v) = prop("continent") {
                    row(ui, "Continent", &v);
                }
                if let Some(v) = prop("type") {
                    row(ui, "Status", &v);
                }
            });
            if ui.button("Clear selection").clicked() {
                state.selection = None;
                actions.push(UiAction::AtlasSelect(None));
            }
        }
        Some(AtlasSelection::Place(id)) => {
            let found = atlas.places().features.iter().position(|p| p.id == id);
            let Some(index) = found else {
                state.selection = None;
                actions.push(UiAction::AtlasSelect(None));
                return;
            };
            let p = &atlas.places().features[index];
            ui.label(RichText::new(p.name.as_str()).heading());
            let country = state.place_country_name(index).unwrap_or("outside every outline").to_string();
            let role = if p.capital {
                "National capital"
            } else if p.regional_capital {
                "Regional capital"
            } else {
                "Populated place"
            };
            egui::Grid::new("gor.atlas.details.place").num_columns(2).show(ui, |ui| {
                row(ui, "Kind", role);
                row(ui, "Country", &format!("{country} ({} boundaries)", state.variant));
                if let Some(oblast) = oblast_name_at(atlas, state, p.at) {
                    row(ui, "Oblast", &oblast);
                }
                row(ui, "Population (largest estimate)", &group_thousands(&p.pop_max.to_string()));
                row(ui, "Rank", &format!("{} (0 is the most prominent)", p.rank));
                row(ui, "Position", &format!("lat {:.4}, lon {:.4}", p.at.lat, p.at.lon));
            });
            ui.horizontal(|ui| {
                if ui.button("Centre on map").clicked() {
                    let vp = state.viewport();
                    state.centre_on(vp, p.at, Some(0.8));
                }
                if ui.button("Clear selection").clicked() {
                    state.selection = None;
                    actions.push(UiAction::AtlasSelect(None));
                }
            });
        }
    }
}

fn row(ui: &mut Ui, key: &str, value: &str) {
    ui.label(RichText::new(key).color(theme::TEXT_WEAK));
    ui.label(value);
    ui.end_row();
}

/// Digits grouped in thousands: `"2709000" -> "2,709,000"`. Anything that is
/// not a plain run of digits is returned as it is.
fn group_thousands(digits: &str) -> String {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return digits.to_string();
    }
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn place_list(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let places = &atlas.places().features;
    let label = ui.label("Filter");
    ui.add(TextEdit::singleline(&mut state.place_filter).hint_text("name").desired_width(f32::INFINITY))
        .labelled_by(label.id)
        .accessible_name(FILTER_LABEL);
    let needle = state.place_filter.trim().to_lowercase();
    let shown: Vec<usize> = state
        .place_order()
        .iter()
        .copied()
        .filter(|&i| needle.is_empty() || places.get(i).is_some_and(|p| p.name.to_lowercase().contains(&needle)))
        .collect();
    ui.label(RichText::new(format!("{} of {} places", shown.len(), places.len())).small().color(theme::TEXT_WEAK));
    let row_height = ui.spacing().interact_size.y;
    let mut clicked: Option<usize> = None;
    ScrollArea::vertical().id_salt("gor.atlas.places").max_height(360.0).auto_shrink([false, true]).show_rows(
        ui,
        row_height,
        shown.len(),
        |ui, range| {
            for &i in &shown[range] {
                let p = &places[i];
                let country = state.place_country_name(i).unwrap_or("no country");
                let selected = state.selection == Some(AtlasSelection::Place(p.id.clone()));
                let text = format!("{} - {country}", p.name);
                if ui.add(Button::selectable(selected, text)).clicked() {
                    clicked = Some(i);
                }
            }
        },
    );
    if let Some(i) = clicked {
        let p = &places[i];
        let sel = Some(AtlasSelection::Place(p.id.clone()));
        let vp = state.viewport();
        state.centre_on(vp, p.at, Some(0.8));
        if state.selection != sel {
            state.selection = sel.clone();
            actions.push(UiAction::AtlasSelect(sel));
        }
    }
    actions
}

// ---------------------------------------------------------------------------
// The map
// ---------------------------------------------------------------------------

/// Painting context for one frame.
struct Draw<'a> {
    painter: &'a Painter,
    cam: crate::atlas_state::AtlasCamera,
    rect: Rect,
    proj: Projection,
}

impl Draw<'_> {
    fn pt(&self, km: [f64; 2]) -> Pos2 {
        self.cam.to_screen(self.rect, km)
    }
    fn ll(&self, p: LonLat) -> Pos2 {
        self.pt(self.proj.project(p))
    }
    /// Whether a lon/lat box (south-west, north-east) touches the visible rectangle.
    fn box_visible(&self, sw: LonLat, ne: LonLat) -> bool {
        let (a, b) = (self.proj.project(sw), self.proj.project(ne));
        let (vmin, vmax) = self.cam.visible_km(self.rect);
        b[0] >= vmin[0] && a[0] <= vmax[0] && b[1] >= vmin[1] && a[1] <= vmax[1]
    }
    /// Text with a dark halo so it reads on any relief.
    fn label(&self, pos: Pos2, anchor: Align2, text: &str, size: f32, color: Color32) {
        let font = FontId::proportional(size);
        self.painter.text(pos + vec2(1.0, 1.0), anchor, text, font.clone(), theme::MARKER_OUTLINE);
        self.painter.text(pos, anchor, text, font, color);
    }
    /// Lines of text in one translucent box anchored at `pos`.
    fn boxed(&self, pos: Pos2, anchor: Align2, lines: &[(String, Color32)], size: f32) {
        let galleys: Vec<_> = lines
            .iter()
            .map(|(t, c)| self.painter.layout_no_wrap(t.clone(), FontId::proportional(size), *c))
            .collect();
        let width = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
        let height: f32 = galleys.iter().map(|g| g.size().y).sum();
        let r = anchor.anchor_size(pos, vec2(width, height));
        self.painter.rect_filled(r.expand(5.0), 3.0, theme::OVERLAY_BG);
        let mut y = r.min.y;
        for (g, (_, c)) in galleys.into_iter().zip(lines) {
            let h = g.size().y;
            self.painter.galley(pos2(r.min.x, y), g, *c);
            y += h;
        }
    }
}

fn map(ui: &mut Ui, atlas: &AtlasPack, state: &mut AtlasState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let size = ui.available_size().max(vec2(64.0, 64.0));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.make_persistent_id("gor.atlas.map");
    let response = ui.interact(rect, id, Sense::click_and_drag()).accessible_name(MAP_LABEL);
    state.map_rect = Some(rect);
    if state.fit_pending {
        state.fit_initial(rect);
        state.fit_pending = false;
    } else {
        state.clamp(rect);
    }
    if state.layers.relief {
        state.ensure_relief_texture(ui.ctx(), atlas);
        if state.show_detail_relief {
            let _ = state.ensure_detail_texture(ui.ctx(), atlas);
        }
    }

    // --- input: camera changes are view state only ---
    let tool_used = crate::map_ui::select::handle_input(ui, &response, rect, state);
    if response.dragged() && !tool_used {
        state.pan(rect, response.drag_delta());
    }
    if response.hovered() {
        let (scroll, zoom) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = f64::from(zoom) * (f64::from(scroll) * 0.0015).exp();
        if (factor - 1.0).abs() > 1e-6
            && let Some(hp) = response.hover_pos()
        {
            state.zoom_about(rect, hp, factor);
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }
    }
    if tool_used {
        // The select tool handled the pointer.
    } else if response.double_clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            let at = state.screen_to_lonlat(rect, p);
            state.centre_on(rect, at, None);
        }
    } else if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        let picked = pick(atlas, state, rect, p);
        if picked != state.selection {
            state.selection = picked.clone();
            actions.push(UiAction::AtlasSelect(picked));
        }
    }
    state.hover = response.hover_pos().map(|hp| hover_at(atlas, state, rect, hp));
    state.hover_oblast = state.hover.as_ref().and_then(|h| oblast_name_at(atlas, state, h.at));

    let vis = visible_of(state, rect);
    let now = ui.input(|i| i.time);
    if let Some(wait) = state.map.update_view(now, &vis) {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait.max(0.05)));
    }
    state.map.nearest_place = state.map.field.and_then(|f| {
        let (lat, lon) = f.centre();
        atlas.nearest_place(LonLat::new(lon, lat), 60.0).map(|p| p.name.clone())
    });
    let street = state.map.vector_visible(&vis);
    if street {
        ensure_hillshade_texture(ui.ctx(), &mut state.map);
    }
    // --- drawing ---
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::CANVAS_BG);
    let d = Draw { painter: &painter, cam: state.camera, rect, proj: *state.projection() };
    if street {
        draw_street(&d, state);
    } else {
    draw_background(&d, atlas, state);
    if state.layers.countries {
        draw_country_fills(&d, atlas, state);
    }
    if state.layers.lakes {
        draw_lakes(&d, atlas);
    }
    if state.layers.rivers {
        draw_rivers(&d, atlas);
    }
    if state.show_roads {
        draw_highways(&d, atlas);
    }
    if state.show_oblasts {
        draw_oblast_outlines(&d, atlas, state);
    }
    if state.layers.countries {
        draw_country_outlines(&d, atlas, state);
    }
    if state.layers.graticule {
        draw_graticule(&d, state);
    }
    if state.layers.countries && state.layers.labels {
        draw_country_names(&d, atlas, state);
    }
    if state.show_oblasts && state.layers.labels {
        draw_oblast_names(&d, atlas, state);
    }
    if state.layers.places {
        draw_places(&d, atlas, state);
    }
    }
    draw_goto_marker(&d, state);
    draw_scale_bar(&d, state);
    draw_north_arrow(&d);
    if !state.map.vector_wanted(&vis) {
        draw_legend_note(&d, atlas, state);
    }
    crate::map_ui::select::draw_field(&painter, state, rect);
    crate::map_ui::panel::status_strip(ui.ctx(), rect, &mut state.map, &vis);
    if state.hover.is_some() {
        let lines: Vec<(String, Color32)> = readout_lines(atlas, state)
            .into_iter()
            .enumerate()
            .map(|(i, t)| (t, if i == 0 { theme::TEXT } else { theme::TEXT_WEAK }))
            .collect();
        d.boxed(rect.right_bottom() + vec2(-14.0, -14.0), Align2::RIGHT_BOTTOM, &lines, 12.0);
    }
    actions
}

/// The visible box and its size in km.
fn visible_of(state: &AtlasState, rect: Rect) -> crate::map_ui::Visible {
    let sw = state.screen_to_lonlat(rect, rect.left_bottom());
    let ne = state.screen_to_lonlat(rect, rect.right_top());
    crate::map_ui::Visible {
        bbox: (sw.lon, sw.lat, ne.lon, ne.lat),
        width_km: f64::from(rect.width()) * state.camera.km_per_pt,
        height_km: f64::from(rect.height()) * state.camera.km_per_pt,
    }
}

/// Upload the shaded-relief picture of the street map once.
fn ensure_hillshade_texture(ctx: &egui::Context, map: &mut crate::map_ui::MapState) {
    if let Some(h) = &mut map.hillshade
        && h.texture.is_none()
        && let Some(img) = h.image.take()
    {
        h.texture = Some(ctx.load_texture("gor.map.hillshade", img, egui::TextureOptions::LINEAR));
    }
}

/// The street-level vector map in place of the overview layers.
fn draw_street(d: &Draw<'_>, state: &AtlasState) {
    use crate::map_ui::draw::{VectorLayers, Xf, draw_attribution, draw_vector_map};
    let Some(data) = state.map.data.as_deref() else { return };
    let xf = Xf { proj: d.proj, cam: d.cam, rect: d.rect };
    let hillshade = state.map.hillshade.as_ref().and_then(|h| h.texture.as_ref().map(|t| (t, h.bbox)));
    let _ = draw_vector_map(d.painter, &xf, &VectorLayers { data, hillshade });
    draw_attribution(d.painter, d.rect, &data.osm_timestamp);
}

/// What is under the cursor at `pos`.
fn hover_at(atlas: &AtlasPack, state: &AtlasState, rect: Rect, pos: Pos2) -> AtlasHover {
    let at = state.screen_to_lonlat(rect, pos);
    // The finest relief with a cell here: the 30 arc-second detail inside its box.
    let relief = atlas.best_relief_at(at);
    let sample = relief.sample(at);
    let relief_readout = if relief.cell_of(at).is_none() {
        ReliefReadout::Outside
    } else if !sample.land {
        ReliefReadout::Sea
    } else {
        sample.elevation_m.map_or(ReliefReadout::NoData, ReliefReadout::Surface)
    };
    let country = atlas.country_at(&state.variant, at).map(|c| c.name.clone());
    let max_km = (30.0 * state.camera.km_per_pt).max(5.0);
    let nearest = atlas.nearest_place(at, max_km).map(|p| (p.name.clone(), p.at.distance_km(at)));
    AtlasHover { at, relief: relief_readout, country, nearest }
}

/// Number of the highest (least prominent) place rank labelled at this zoom.
fn label_rank_limit(km_per_pt: f64) -> i32 {
    if km_per_pt >= 2.0 {
        2
    } else if km_per_pt >= 1.2 {
        4
    } else if km_per_pt >= 0.7 {
        6
    } else if km_per_pt >= 0.4 {
        8
    } else {
        i32::MAX
    }
}

/// Whether place `i` is prominent enough for a marker (and label) at `limit`: national
/// capitals always, places up to the rank limit, and (zoomed in on Ukraine) every Ukrainian
/// regional capital.
fn prominent(state: &AtlasState, p: &PointFeature, i: usize, limit: i32) -> bool {
    p.capital
        || p.rank <= limit
        || (p.regional_capital && state.camera.km_per_pt < OBLAST_CAPITAL_ZOOM && state.has_ukraine() && !state.place_is_neighbour(i))
}

/// Places that have a marker at this zoom and lie on screen, most prominent
/// first. National capitals always have one. Places of neighbouring countries are left
/// out unless [`AtlasState::show_neighbours`] is set.
fn visible_places(atlas: &AtlasPack, state: &AtlasState, rect: Rect) -> Vec<usize> {
    let limit = label_rank_limit(state.camera.km_per_pt).saturating_add(2);
    let places = &atlas.places().features;
    let inside = rect.expand(20.0);
    state
        .place_order()
        .iter()
        .copied()
        .filter(|&i| {
            state.place_shown(i)
                && places.get(i).is_some_and(|p| prominent(state, p, i, limit) && inside.contains(state.lonlat_to_screen(rect, p.at)))
        })
        .take(MAX_MARKERS)
        .collect()
}

/// A click: the nearest place marker within [`PICK_RADIUS_PT`], else the
/// country under the point, else nothing.
fn pick(atlas: &AtlasPack, state: &AtlasState, rect: Rect, pos: Pos2) -> Option<AtlasSelection> {
    if state.layers.places {
        let places = &atlas.places().features;
        let best = visible_places(atlas, state, rect)
            .into_iter()
            .filter_map(|i| {
                let p = places.get(i)?;
                let d = state.lonlat_to_screen(rect, p.at).distance(pos);
                (d <= PICK_RADIUS_PT).then_some((d, p))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, p)) = best {
            return Some(AtlasSelection::Place(p.id.clone()));
        }
    }
    if state.layers.countries {
        let at = state.screen_to_lonlat(rect, pos);
        if let Some(c) = atlas.country_at(&state.variant, at) {
            return Some(AtlasSelection::Country(c.id.clone()));
        }
    }
    None
}

fn draw_background(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let cfg = atlas.manifest().bounds;
    let sw = d.ll(LonLat::new(cfg.west_deg, cfg.south_deg));
    let ne = d.ll(LonLat::new(cfg.east_deg, cfg.north_deg));
    let bounds = Rect::from_two_pos(sw, ne);
    d.painter.rect_filled(bounds, 0.0, palette::SEA);
    if state.layers.relief
        && let Some(tex) = state.relief_texture()
    {
        let (rsw, rne) = atlas.relief().bounds();
        let r = Rect::from_two_pos(d.ll(rsw), d.ll(rne));
        d.painter.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
        // The Ukraine detail relief, blended over the regional one (its edge fades out).
        if state.show_detail_relief
            && let Some(detail) = atlas.relief_detail()
        {
            let g = detail.georef;
            for tile in state.detail_tiles() {
                let corner = |c: usize, r: usize| {
                    d.ll(LonLat::new(g.west_deg + c as f64 * g.cell_deg, g.north_deg - r as f64 * g.cell_deg))
                };
                let rect = Rect::from_two_pos(corner(tile.cols.start, tile.rows.start), corner(tile.cols.end, tile.rows.end));
                d.painter.image(tile.texture.id(), rect, tile.uv, Color32::WHITE);
            }
        }
    }
    d.painter.rect_stroke(bounds, 0.0, Stroke::new(1.0, Color32::from_white_alpha(70)), StrokeKind::Outside);
}

/// A triangle mesh of `f` in screen space, in one colour.
fn fill_mesh(d: &Draw<'_>, f: &PolygonFeature, color: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.vertices.extend(f.mesh.vertices_km.iter().map(|v| Vertex { pos: d.pt(*v), uv: WHITE_UV, color }));
    mesh.indices.extend_from_slice(&f.mesh.indices);
    mesh
}

fn country_tint(id: &str, alpha: u8) -> Color32 {
    let k = id.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(usize::from(b)));
    let [r, g, b] = palette::COUNTRY_TINTS[k % palette::COUNTRY_TINTS.len()];
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

fn draw_country_fills(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let Some(layer) = atlas.countries(&state.variant) else { return };
    let alpha = if state.layers.relief { 52 } else { 120 };
    let focus = state.has_ukraine();
    for f in &layer.features {
        if !d.box_visible(f.bbox.0, f.bbox.1) {
            continue;
        }
        let selected = state.selection == Some(AtlasSelection::Country(f.id.clone()));
        let color = if selected {
            country_tint(&f.id, alpha + 60)
        } else if !focus {
            country_tint(&f.id, alpha)
        } else if atlas.is_ukraine(f) {
            palette::UKRAINE_TINT
        } else if state.layers.relief {
            palette::NEIGHBOUR_VEIL
        } else {
            palette::NEIGHBOUR_VEIL_PLAIN
        };
        let mesh = fill_mesh(d, f, color);
        if !mesh.is_empty() {
            d.painter.add(Shape::mesh(mesh));
        }
    }
}

fn draw_lakes(d: &Draw<'_>, atlas: &AtlasPack) {
    for f in &atlas.lakes().features {
        if !d.box_visible(f.bbox.0, f.bbox.1) {
            continue;
        }
        let mesh = fill_mesh(d, f, palette::LAKE);
        if !mesh.is_empty() {
            d.painter.add(Shape::mesh(mesh));
        }
        for ring in &f.outline_km {
            for run in runs(d, ring) {
                d.painter.add(Shape::line(run, Stroke::new(0.8, palette::RIVER)));
            }
        }
    }
}

fn draw_rivers(d: &Draw<'_>, atlas: &AtlasPack) {
    // Lines get thinner towards less prominent rivers and when zoomed out.
    let width = if d.cam.km_per_pt < 1.0 { 1.6 } else { 1.0 };
    for f in &atlas.rivers().features {
        for line in &f.lines_km {
            for run in runs(d, line) {
                d.painter.add(Shape::line(run, Stroke::new(width, palette::RIVER)));
            }
        }
    }
}

fn draw_country_outlines(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let Some(layer) = atlas.countries(&state.variant) else { return };
    let colour = if state.layers.relief { palette::OUTLINE_ON_RELIEF } else { palette::OUTLINE_PLAIN };
    let focus = state.has_ukraine();
    // Neighbours first, Ukraine last, so that Ukraine's border is on top of shared borders.
    for pass_ukraine in [false, true] {
        for f in layer.features.iter().filter(|f| atlas.is_ukraine(f) == pass_ukraine) {
            if !d.box_visible(f.bbox.0, f.bbox.1) {
                continue;
            }
            let selected = state.selection == Some(AtlasSelection::Country(f.id.clone()));
            let stroke = if selected {
                Stroke::new(2.6, theme::ACCENT)
            } else if !focus {
                Stroke::new(1.1, colour)
            } else if pass_ukraine {
                Stroke::new(2.4, colour)
            } else {
                Stroke::new(0.9, palette::NEIGHBOUR_OUTLINE)
            };
            for ring in &f.outline_km {
                for run in runs(d, ring) {
                    if focus && pass_ukraine && !selected {
                        d.painter.add(Shape::line(run.clone(), Stroke::new(4.6, palette::UKRAINE_HALO)));
                    }
                    d.painter.add(Shape::line(run, stroke));
                }
            }
        }
    }
}

fn draw_oblast_outlines(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let Some(layer) = atlas.oblasts() else { return };
    let colour = if state.layers.relief { palette::OBLAST_ON_RELIEF } else { palette::OBLAST_PLAIN };
    let width = if d.cam.km_per_pt < 1.5 { 1.2 } else { 0.9 };
    for f in &layer.features {
        if !d.box_visible(f.bbox.0, f.bbox.1) || !oblast_shown(atlas, state, f) {
            continue;
        }
        for ring in &f.outline_km {
            for run in runs(d, ring) {
                d.painter.add(Shape::line(run, Stroke::new(width, colour)));
            }
        }
    }
}

fn draw_oblast_names(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let Some(layer) = atlas.oblasts() else { return };
    if d.cam.km_per_pt > OBLAST_NAME_ZOOM {
        return;
    }
    for f in &layer.features {
        if !d.box_visible(f.bbox.0, f.bbox.1) || !oblast_shown(atlas, state, f) {
            continue;
        }
        let at = d.ll(f.label_anchor);
        if !d.rect.contains(at) {
            continue;
        }
        let (a, b) = (d.ll(f.bbox.0), d.ll(f.bbox.1));
        let galley = d.painter.layout_no_wrap(f.name.clone(), FontId::proportional(11.0), theme::MAP_LABEL);
        if galley.size().x * 1.15 > (b.x - a.x).abs() {
            continue;
        }
        d.label(at + vec2(0.0, 12.0), Align2::CENTER_CENTER, &f.name, 11.0, Color32::from_rgba_unmultiplied(0xe8, 0xdc, 0xf4, 210));
    }
}

fn draw_highways(d: &Draw<'_>, atlas: &AtlasPack) {
    let Some(layer) = atlas.roads() else { return };
    if d.cam.km_per_pt > HIGHWAY_ZOOM {
        return;
    }
    let width = if d.cam.km_per_pt < 0.8 { 1.6 } else { 1.0 };
    for f in &layer.features {
        for line in &f.lines_km {
            for run in runs(d, line) {
                d.painter.add(Shape::line(run, Stroke::new(width, palette::HIGHWAY)));
            }
        }
    }
}

/// Screen polylines of the visible parts of a projected polyline: segments off
/// screen are dropped and vertices closer than one point to the previous one
/// are skipped (the end vertex is always kept).
fn runs(d: &Draw<'_>, pts: &[[f64; 2]]) -> Vec<Vec<Pos2>> {
    fn flush(run: &mut Vec<Pos2>, skipped: &mut Option<Pos2>, out: &mut Vec<Vec<Pos2>>) {
        if let Some(p) = skipped.take() {
            run.push(p);
        }
        if run.len() >= 2 {
            out.push(std::mem::take(run));
        }
        run.clear();
    }
    let margin = 8.0 * d.cam.km_per_pt;
    let (vmin, vmax) = d.cam.visible_km(d.rect);
    let mut out = Vec::new();
    let mut run: Vec<Pos2> = Vec::new();
    let mut skipped: Option<Pos2> = None;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let visible = a[0].max(b[0]) + margin >= vmin[0]
            && a[0].min(b[0]) - margin <= vmax[0]
            && a[1].max(b[1]) + margin >= vmin[1]
            && a[1].min(b[1]) - margin <= vmax[1];
        if !visible {
            flush(&mut run, &mut skipped, &mut out);
            continue;
        }
        let (pa, pb) = (d.pt(a), d.pt(b));
        if run.is_empty() {
            run.push(pa);
        }
        if (pb - run[run.len() - 1]).length() >= 1.0 {
            run.push(pb);
            skipped = None;
        } else {
            skipped = Some(pb);
        }
    }
    flush(&mut run, &mut skipped, &mut out);
    out
}

/// `"30\u{b0}E"`, `"10\u{b0}W"`, `"0\u{b0}"`.
fn lon_label(deg: i32) -> String {
    match deg {
        0 => "0\u{b0}".to_string(),
        d if d > 0 => format!("{d}\u{b0}E"),
        d => format!("{}\u{b0}W", -d),
    }
}

/// `"50\u{b0}N"`, `"10\u{b0}S"`, `"0\u{b0}"`.
fn lat_label(deg: i32) -> String {
    match deg {
        0 => "0\u{b0}".to_string(),
        d if d > 0 => format!("{d}\u{b0}N"),
        d => format!("{}\u{b0}S", -d),
    }
}

/// Graticule spacing, degrees.
const GRATICULE_STEP: i32 = 5;

fn draw_graticule(d: &Draw<'_>, state: &AtlasState) {
    let b = state.bounds();
    let colour = if state.layers.relief { palette::GRATICULE_ON_RELIEF } else { palette::GRATICULE_PLAIN };
    let stroke = Stroke::new(1.0, colour);
    let first = |v: f64| (v / f64::from(GRATICULE_STEP)).ceil() as i32 * GRATICULE_STEP;
    let mut lon = first(b.west_deg);
    while f64::from(lon) <= b.east_deg {
        let (top, bottom) = (d.ll(LonLat::new(f64::from(lon), b.north_deg)), d.ll(LonLat::new(f64::from(lon), b.south_deg)));
        d.painter.line_segment([top, bottom], stroke);
        if top.x > d.rect.left() + 20.0 && top.x < d.rect.right() - 20.0 {
            d.label(pos2(top.x, d.rect.top().max(top.y) + 4.0), Align2::CENTER_TOP, &lon_label(lon), 11.0, theme::TEXT);
        }
        lon += GRATICULE_STEP;
    }
    let mut lat = first(b.south_deg);
    while f64::from(lat) <= b.north_deg {
        let (left, right) = (d.ll(LonLat::new(b.west_deg, f64::from(lat))), d.ll(LonLat::new(b.east_deg, f64::from(lat))));
        d.painter.line_segment([left, right], stroke);
        if left.y > d.rect.top() + 20.0 && left.y < d.rect.bottom() - 20.0 {
            d.label(pos2(d.rect.left().max(left.x) + 4.0, left.y - 2.0), Align2::LEFT_BOTTOM, &lat_label(lat), 11.0, theme::TEXT);
        }
        lat += GRATICULE_STEP;
    }
}

fn draw_country_names(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let Some(layer) = atlas.countries(&state.variant) else { return };
    for f in &layer.features {
        if !d.box_visible(f.bbox.0, f.bbox.1) {
            continue;
        }
        let at = d.ll(f.label_anchor);
        if !d.rect.contains(at) {
            continue;
        }
        // Only where the name fits inside the country's own bounding box.
        let (a, b) = (d.ll(f.bbox.0), d.ll(f.bbox.1));
        let galley = d.painter.layout_no_wrap(f.name.clone(), FontId::proportional(14.0), theme::MAP_LABEL);
        if galley.size().x * 1.2 > (b.x - a.x).abs() {
            continue;
        }
        if state.has_ukraine() {
            if atlas.is_ukraine(f) {
                d.label(at, Align2::CENTER_CENTER, &f.name, 18.0, Color32::from_white_alpha(240));
            } else {
                d.label(at, Align2::CENTER_CENTER, &f.name, 13.0, Color32::from_white_alpha(120));
            }
        } else {
            d.label(at, Align2::CENTER_CENTER, &f.name, 14.0, Color32::from_white_alpha(215));
        }
    }
}

fn draw_places(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    let places = &atlas.places().features;
    let visible = visible_places(atlas, state, d.rect);
    let rank_limit = label_rank_limit(state.camera.km_per_pt);
    let marker_rect = |p: &PointFeature| {
        let r = if p.capital { 6.0 } else { 4.0 };
        Rect::from_center_size(d.ll(p.at), vec2(2.0 * r, 2.0 * r))
    };
    // Labels are placed greedily, most prominent first; a label that would
    // touch an earlier label or any marker (its own excepted) is left out.
    let mut taken: Vec<Rect> = Vec::new();
    let mut labels: Vec<(Rect, &PointFeature)> = Vec::new();
    if state.layers.labels {
        let obstacles: Vec<(usize, Rect)> = visible.iter().map(|&i| (i, marker_rect(&places[i]))).collect();
        for &i in &visible {
            let p = &places[i];
            if !prominent(state, p, i, rank_limit) {
                continue;
            }
            let font_size = if p.capital { 13.0 } else { 12.0 };
            let galley = d.painter.layout_no_wrap(p.name.clone(), FontId::proportional(font_size), theme::MAP_LABEL);
            let anchor = d.ll(p.at) + vec2(8.0, 0.0);
            let r = Rect::from_min_size(pos2(anchor.x, anchor.y - galley.size().y * 0.5), galley.size()).expand(2.0);
            let clear = !taken.iter().any(|t| t.intersects(r))
                && !obstacles.iter().any(|(j, m)| *j != i && m.intersects(r))
                && d.rect.contains_rect(r);
            if clear {
                taken.push(r);
                labels.push((r, p));
            }
        }
    }
    let selected = match &state.selection {
        Some(AtlasSelection::Place(id)) => Some(id.as_str()),
        _ => None,
    };
    for &i in &visible {
        let p = &places[i];
        let c = d.ll(p.at);
        let outline = Stroke::new(1.5, theme::MARKER_OUTLINE);
        if p.capital {
            d.painter.rect(Rect::from_center_size(c, vec2(9.0, 9.0)), 1.0, theme::MAP_LABEL, outline, StrokeKind::Outside);
        } else if p.regional_capital {
            d.painter.circle_stroke(c, 4.0, Stroke::new(3.0, theme::MARKER_OUTLINE));
            d.painter.circle_stroke(c, 4.0, Stroke::new(1.4, theme::MAP_LABEL));
        } else {
            let radius = if p.rank <= 4 { 3.5 } else { 2.5 };
            d.painter.circle(c, radius, theme::MAP_LABEL, outline);
        }
        if selected == Some(p.id.as_str()) {
            d.painter.circle_stroke(c, 10.0, Stroke::new(2.5, theme::SELECTION));
        }
    }
    for (r, p) in labels {
        let size = if p.capital { 13.0 } else { 12.0 };
        let colour = if p.capital { theme::KM_MARKER } else { theme::MAP_LABEL };
        d.label(pos2(r.min.x + 2.0, r.center().y), Align2::LEFT_CENTER, &p.name, size, colour);
    }
}

fn draw_goto_marker(d: &Draw<'_>, state: &AtlasState) {
    let Some(p) = state.goto_marker else { return };
    let c = d.ll(p);
    if !d.rect.expand(20.0).contains(c) {
        return;
    }
    for (width, color) in [(4.0, theme::MARKER_OUTLINE), (1.8, theme::STOP)] {
        let s = Stroke::new(width, color);
        d.painter.line_segment([c + vec2(-12.0, 0.0), c + vec2(-4.0, 0.0)], s);
        d.painter.line_segment([c + vec2(4.0, 0.0), c + vec2(12.0, 0.0)], s);
        d.painter.line_segment([c + vec2(0.0, -12.0), c + vec2(0.0, -4.0)], s);
        d.painter.line_segment([c + vec2(0.0, 4.0), c + vec2(0.0, 12.0)], s);
    }
}

/// Length in kilometres of the scale bar and the width of the bar in points.
fn scale_bar_km(km_per_pt: f64) -> (f64, f32) {
    let len_km = nice_length_m(110.0 * km_per_pt * 1_000.0) / 1_000.0;
    (len_km, (len_km / km_per_pt) as f32)
}

fn draw_scale_bar(d: &Draw<'_>, state: &AtlasState) {
    let (len_km, len_pt) = scale_bar_km(d.cam.km_per_pt);
    let origin = d.rect.left_bottom() + vec2(16.0, -34.0);
    let caption = format!("true along {}\u{b0}N and along meridians", state.projection().standard_parallel_deg);
    let caption_galley = d.painter.layout_no_wrap(caption.clone(), FontId::proportional(10.0), theme::TEXT_WEAK);
    let width = len_pt.max(caption_galley.size().x);
    let bg = Rect::from_min_max(origin + vec2(-8.0, -30.0), origin + vec2(width + 8.0, 22.0));
    d.painter.rect_filled(bg, 3.0, theme::OVERLAY_BG);
    let end = origin + vec2(len_pt, 0.0);
    let stroke = Stroke::new(2.0, theme::TEXT);
    d.painter.line_segment([origin, end], stroke);
    d.painter.line_segment([origin, origin + vec2(0.0, -6.0)], stroke);
    d.painter.line_segment([end, end + vec2(0.0, -6.0)], stroke);
    d.painter.text(
        origin + vec2(len_pt * 0.5, -9.0),
        Align2::CENTER_BOTTOM,
        crate::format::scale_label(len_km * 1_000.0),
        FontId::proportional(12.0),
        theme::TEXT,
    );
    d.painter.galley(origin + vec2(0.0, 6.0), caption_galley, theme::TEXT_WEAK);
}

fn draw_north_arrow(d: &Draw<'_>) {
    let c = d.rect.right_top() + vec2(-26.0, 40.0);
    d.painter.circle_filled(c, 17.0, theme::OVERLAY_BG);
    let tri = vec![c + vec2(0.0, -12.0), c + vec2(6.0, 6.0), c + vec2(-6.0, 6.0)];
    d.painter.add(Shape::convex_polygon(tri, theme::TEXT, Stroke::NONE));
    d.painter.text(c + vec2(0.0, 18.0), Align2::CENTER_TOP, "N", FontId::proportional(12.0), theme::TEXT);
}

/// What the relief layer is, in a box on the map (so a screenshot of the map
/// alone never shows the relief without its nature and resolution).
fn draw_legend_note(d: &Draw<'_>, atlas: &AtlasPack, state: &AtlasState) {
    if !state.layers.relief {
        return;
    }
    let r = &atlas.manifest().relief;
    let head = match &atlas.manifest().relief_detail {
        Some(detail) if state.show_detail_relief => format!(
            "Shaded relief: {} overview over Ukraine, {} elsewhere",
            arcsec(detail.cell_arcsec),
            arcsec(r.cell_arcsec)
        ),
        _ => format!("Shaded relief: {} overview", arcsec(r.cell_arcsec)),
    };
    let lines = [
        (head, theme::TEXT),
        (format!("{}; native {}", r.kind, r.native_sampling), theme::TEXT_WEAK),
    ];
    d.boxed(d.rect.left_top() + vec2(14.0, 36.0), Align2::LEFT_TOP, &lines, 11.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atlas_state::{AtlasLayers, AtlasHover, MIN_KM_PER_PT};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::INDICATIVE_LABEL;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    /// The real atlas pack, if the repository has it (the tests print
    /// `SKIPPED` and pass without it).
    fn real_pack() -> Option<&'static AtlasPack> {
        static REAL: OnceLock<Option<AtlasPack>> = OnceLock::new();
        REAL.get_or_init(|| {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/atlas/ukraine-region");
            root.join("manifest.json").is_file().then(|| AtlasPack::open(&root).expect("the bundled atlas pack opens"))
        })
        .as_ref()
    }

    /// Run `body` on the real pack, or print `SKIPPED` and pass.
    fn with_real_pack(name: &str, body: impl FnOnce(&'static AtlasPack)) {
        match real_pack() {
            Some(p) => body(p),
            None => println!("SKIPPED {name}: assets/atlas/ukraine-region is not present"),
        }
    }

    /// The small synthetic pack of `gor_atlas::fixture`.
    fn fixture_pack() -> &'static AtlasPack {
        static FIXTURE: OnceLock<AtlasPack> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("gor-ui-atlas-fixture-{}", std::process::id()));
            gor_atlas::fixture::write_fixture_pack(&dir).unwrap();
            let pack = AtlasPack::open(&dir).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            pack
        })
    }

    /// The real pack when present, else the synthetic one.
    fn any_pack() -> &'static AtlasPack {
        real_pack().unwrap_or_else(fixture_pack)
    }

    struct State {
        pack: &'static AtlasPack,
        atlas: AtlasState,
        /// Every action returned, in order.
        actions: Vec<UiAction>,
    }

    fn harness(pack: &'static AtlasPack) -> Harness<'static, State> {
        harness_sized(pack, egui::vec2(1600.0, 900.0), 0.25)
    }

    fn harness_sized(pack: &'static AtlasPack, size: egui::Vec2, step_dt: f32) -> Harness<'static, State> {
        Harness::builder().with_size(size).with_step_dt(step_dt).with_context_setup(crate::theme::apply).build_ui_state(
            |ui, s: &mut State| {
                let a = atlas_screen(ui, s.pack, &mut s.atlas);
                // Behave like the host: apply the view part of every action.
                for action in &a {
                    s.atlas.apply(action);
                }
                s.actions.extend(a);
            },
            State { pack, atlas: AtlasState::new(pack), actions: Vec::new() },
        )
    }

    fn map_rect(h: &Harness<'_, State>) -> Rect {
        h.state().atlas.map_rect.expect("the map has been drawn")
    }

    fn place<'a>(pack: &'a AtlasPack, name: &str) -> &'a PointFeature {
        pack.places().features.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no place {name}"))
    }

    fn move_to(h: &Harness<'_, State>, pos: Pos2) {
        h.event(egui::Event::PointerMoved(pos));
    }

    fn press(h: &Harness<'_, State>, pos: Pos2, pressed: bool) {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        });
    }

    fn click_at(h: &mut Harness<'_, State>, pos: Pos2) {
        move_to(h, pos);
        press(h, pos, true);
        press(h, pos, false);
        h.run();
    }

    /// Hover over a longitude/latitude and return what the readout says.
    fn hover_over(h: &mut Harness<'_, State>, at: LonLat) -> AtlasHover {
        let pos = h.state().atlas.lonlat_to_screen(map_rect(h), at);
        move_to(h, pos);
        h.run();
        h.state().atlas.hover.clone().expect("the cursor is over the map")
    }

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn renders_three_frames_at_1600_by_900_without_actions() {
        for pack in [any_pack(), fixture_pack()] {
            let mut h = harness(pack);
            h.run_steps(3);
            let rect = map_rect(&h);
            assert!(rect.width() > 600.0 && rect.height() > 500.0, "{rect:?}");
            h.get_by_label(INDICATIVE_LABEL);
            h.get_by_label(MAP_LABEL);
            h.get_by_label("Back");
            assert!(h.state().actions.is_empty(), "rendering emits nothing: {:?}", h.state().actions);
            assert_eq!(h.state().atlas.relief_build_count(), 1, "the relief image is built once");
            assert_eq!(h.state().atlas.detail_build_count(), u32::from(pack.relief_detail().is_some()));
            let s = &h.state().atlas;
            let fit = s.fit_km_per_pt(rect);
            if s.has_ukraine() {
                // The first frame fits Ukraine (changed default: it used to fit the whole region).
                let b = pack.ukraine_bounds().unwrap();
                for corner in [LonLat::new(b.west_deg, b.south_deg), LonLat::new(b.east_deg, b.north_deg)] {
                    assert!(rect.contains(s.lonlat_to_screen(rect, corner)), "Ukraine's box is on screen");
                }
                assert!(s.camera.km_per_pt < fit, "closer than the whole region");
            } else {
                // A pack without a Ukraine still fits the whole region.
                assert!(approx(s.camera.km_per_pt, fit, 1e-9));
            }
        }
    }

    #[test]
    fn the_relief_texture_is_built_once_and_kept() {
        let mut h = harness(any_pack());
        h.run_steps(3);
        assert_eq!(h.state().atlas.relief_build_count(), 1);
        h.get_by_label("Shaded relief").click();
        h.run();
        assert!(!h.state().atlas.layers.relief);
        h.get_by_label("Shaded relief").click();
        h.run_steps(3);
        assert!(h.state().atlas.layers.relief);
        assert_eq!(h.state().atlas.relief_build_count(), 1, "hiding and showing does not rebuild it");
        assert!(h.state().atlas.relief_texture().is_some());
    }

    #[test]
    fn a_state_made_for_another_pack_is_replaced() {
        let mut h = harness(fixture_pack());
        h.run_steps(2);
        let Some(real) = real_pack() else {
            println!("SKIPPED a_state_made_for_another_pack_is_replaced: no real pack");
            return;
        };
        h.state_mut().pack = real;
        h.run_steps(2);
        assert!(h.state().atlas.is_for(real));
    }

    #[test]
    fn east_is_right_and_north_is_up() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        let (s, rect) = (&h.state().atlas, map_rect(&h));
        let b = *s.bounds();
        let north_west = LonLat::new(b.west_deg + 1.0, b.north_deg - 1.0);
        let south_east = LonLat::new(b.east_deg - 1.0, b.south_deg + 1.0);
        let (nw, se) = (s.lonlat_to_screen(rect, north_west), s.lonlat_to_screen(rect, south_east));
        assert!(se.x > nw.x, "larger longitude is drawn further right");
        assert!(se.y > nw.y, "larger latitude is drawn higher");
        let back = s.screen_to_lonlat(rect, se);
        assert!(approx(back.lon, south_east.lon, 1e-5) && approx(back.lat, south_east.lat, 1e-5));
    }

    #[test]
    fn kyiv_is_drawn_east_of_warsaw_and_south_of_it() {
        with_real_pack("kyiv_is_drawn_east_of_warsaw_and_south_of_it", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            // Warsaw is outside the default Ukraine view: show the whole region.
            let rect = map_rect(&h);
            h.state_mut().atlas.fit_region(rect);
            h.run();
            let s = &h.state().atlas;
            let kyiv = s.lonlat_to_screen(rect, place(pack, "Kyiv").at);
            let warsaw = s.lonlat_to_screen(rect, place(pack, "Warsaw").at);
            assert!(kyiv.x > warsaw.x, "Kyiv {kyiv:?} is east of Warsaw {warsaw:?}");
            assert!(kyiv.y > warsaw.y, "Kyiv {kyiv:?} is south of Warsaw {warsaw:?}");
            assert!(rect.contains(kyiv) && rect.contains(warsaw));
        });
    }

    #[test]
    fn zooming_about_a_point_keeps_the_lon_lat_under_it_fixed() {
        let mut s = AtlasState::new(any_pack());
        let rect = Rect::from_min_size(pos2(300.0, 60.0), vec2(1000.0, 760.0));
        s.fit_region(rect);
        let cursor = rect.center() + vec2(150.0, -90.0);
        for factor in [1.5, 2.0, 1.25] {
            let before = s.screen_to_lonlat(rect, cursor);
            let scale = s.camera.km_per_pt;
            s.zoom_about(rect, cursor, factor);
            let after = s.screen_to_lonlat(rect, cursor);
            assert!(s.camera.km_per_pt < scale, "zoomed in");
            assert!(approx(before.lon, after.lon, 1e-6) && approx(before.lat, after.lat, 1e-6), "{before:?} {after:?}");
        }
        // The limits hold.
        s.zoom_about(rect, cursor, 1e9);
        assert_eq!(s.camera.km_per_pt, MIN_KM_PER_PT);
        s.zoom_about(rect, cursor, 1e-9);
        assert!(approx(s.camera.km_per_pt, s.fit_km_per_pt(rect), 1e-12), "never farther out than the whole region");
        // Nonsense factors are ignored.
        let kept = s.camera;
        s.zoom_about(rect, cursor, f64::NAN);
        s.zoom_about(rect, cursor, -1.0);
        assert_eq!(s.camera, kept);
    }

    #[test]
    fn the_camera_cannot_leave_the_pack() {
        let mut s = AtlasState::new(any_pack());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0));
        s.fit_region(rect);
        s.zoom_about(rect, rect.center(), 8.0);
        s.pan(rect, vec2(1.0e6, -1.0e6));
        let b = *s.bounds();
        let c = s.screen_to_lonlat(rect, rect.center());
        assert!(c.lon >= b.west_deg - 1e-9 && c.lon <= b.east_deg + 1e-9, "{c:?}");
        assert!(c.lat >= b.south_deg - 1e-9 && c.lat <= b.north_deg + 1e-9, "{c:?}");
        s.camera.centre_km = [f64::NAN, 1.0e12];
        s.camera.km_per_pt = f64::NAN;
        s.clamp(rect);
        assert!(s.camera.km_per_pt.is_finite() && s.camera.centre_km.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn scrolling_zooms_about_the_cursor_without_actions() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        let rect = map_rect(&h);
        let cursor = rect.center() + vec2(120.0, -60.0);
        let before = h.state().atlas.screen_to_lonlat(rect, cursor);
        let scale = h.state().atlas.camera.km_per_pt;
        move_to(&h, cursor);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 240.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::default(),
        });
        h.run();
        let s = &h.state().atlas;
        assert!(s.camera.km_per_pt < scale, "scrolling up zooms in");
        let after = s.screen_to_lonlat(rect, cursor);
        assert!(approx(before.lon, after.lon, 1e-4) && approx(before.lat, after.lat, 1e-4), "{before:?} {after:?}");
        assert!(h.state().actions.is_empty());
    }

    #[test]
    fn dragging_pans_and_double_click_centres_without_actions() {
        let mut h = harness_sized(any_pack(), egui::vec2(1600.0, 900.0), 0.05);
        h.run_steps(2);
        let rect = map_rect(&h);
        h.state_mut().atlas.zoom_about(rect, rect.center(), 3.0);
        h.run();
        let before = h.state().atlas.camera;
        let start = rect.center() + vec2(-200.0, 150.0);
        let probe = h.state().atlas.screen_to_lonlat(rect, start);
        move_to(&h, start);
        press(&h, start, true);
        for i in 1..=6 {
            move_to(&h, start + vec2(10.0 * i as f32, 6.0 * i as f32));
        }
        press(&h, start + vec2(60.0, 36.0), false);
        h.run();
        let s = &h.state().atlas;
        assert_eq!(s.camera.km_per_pt, before.km_per_pt, "panning keeps the zoom");
        let moved = s.screen_to_lonlat(rect, start + vec2(60.0, 36.0));
        assert!(approx(moved.lon, probe.lon, 0.2) && approx(moved.lat, probe.lat, 0.2), "{moved:?} {probe:?}");
        assert!(s.camera.centre_km[0] < before.centre_km[0] && s.camera.centre_km[1] > before.centre_km[1]);
        assert!(h.state().actions.is_empty(), "a drag is not a click: {:?}", h.state().actions);

        // Double click: the point under the cursor becomes the centre; zoom unchanged.
        let at = rect.center() + vec2(180.0, -140.0);
        let target = h.state().atlas.screen_to_lonlat(rect, at);
        let zoom = h.state().atlas.camera.km_per_pt;
        h.state_mut().actions.clear();
        move_to(&h, at);
        for pressed in [true, false, true, false] {
            press(&h, at, pressed);
        }
        h.step(); // one frame per event
        let s = &h.state().atlas;
        let c = s.screen_to_lonlat(rect, rect.center());
        assert!(approx(c.lon, target.lon, 1e-4) && approx(c.lat, target.lat, 1e-4), "{c:?} vs {target:?}");
        assert_eq!(s.camera.km_per_pt, zoom);
        assert!(!h.state().actions.iter().any(|a| matches!(a, UiAction::OpenExercise(_))));
    }

    // ----------------------------------------------------------------- go to

    fn type_goto(h: &mut Harness<'_, State>, text: &str) {
        h.state_mut().atlas.goto_text.clear();
        h.get_by_label(GOTO_LABEL).click();
        h.run();
        h.get_by_label(GOTO_LABEL).type_text(text);
        h.run();
        h.get_by_label("Go").click();
        h.run();
    }

    #[test]
    fn go_to_coordinate_accepts_decimal_degrees() {
        let pack = any_pack();
        let b = pack.manifest().bounds;
        let (text, lat, lon) = if real_pack().is_some() {
            ("50.45, 30.52".to_string(), 50.45, 30.52)
        } else {
            let (lat, lon) = ((b.south_deg + b.north_deg) / 2.0, (b.west_deg + b.east_deg) / 2.0);
            (format!("{lat}, {lon}"), lat, lon)
        };
        let mut h = harness(pack);
        h.run_steps(2);
        type_goto(&mut h, &text);
        let s = &h.state().atlas;
        assert_eq!(s.goto_error, None);
        let rect = map_rect(&h);
        let centre = s.screen_to_lonlat(rect, rect.center());
        assert!(approx(centre.lat, lat, 1e-4) && approx(centre.lon, lon, 1e-4), "{centre:?}");
        assert!(s.camera.km_per_pt <= 1.0 + 1e-9, "zoomed in to see the point");
        assert_eq!(s.goto_marker, Some(LonLat::new(lon, lat)));
        assert!(h.state().actions.is_empty(), "going to a coordinate is not an action");
    }

    #[test]
    fn go_to_coordinate_shows_the_reason_beside_the_field() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        let before = h.state().atlas.camera;
        for (text, reason) in [
            ("95, 30", "-90 to 90"),
            ("50, 200", "-180 to 180"),
            ("abc", "Expected two numbers"),
            ("abc, 30", "is not a number"),
        ] {
            type_goto(&mut h, text);
            h.get_by_label_contains(reason);
            assert_eq!(h.state().atlas.camera, before, "a refused coordinate does not move the map: {text}");
            assert_eq!(h.state().atlas.goto_marker, None);
        }
        // Editing the text clears the stale message.
        h.get_by_label(GOTO_LABEL).click();
        h.run();
        h.get_by_label(GOTO_LABEL).type_text("1");
        h.run();
        assert_eq!(h.state().atlas.goto_error, None);
    }

    #[test]
    fn go_to_coordinate_names_the_allowed_range_outside_the_pack() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        // 10 N, 5 E is a valid coordinate but not on this atlas.
        type_goto(&mut h, "10, 5");
        let b = any_pack().manifest().bounds;
        h.get_by_label_contains(&format!("latitude {} to {}", b.south_deg, b.north_deg));
        h.get_by_label_contains(&format!("longitude {} to {}", b.west_deg, b.east_deg));
        assert_eq!(h.state().atlas.goto_marker, None);
    }

    #[test]
    fn the_quick_buttons_centre_and_fit() {
        with_real_pack("the_quick_buttons_centre_and_fit", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            let rect = map_rect(&h);
            let fit = h.state().atlas.camera; // the default view fits Ukraine
            assert!(fit.km_per_pt < h.state().atlas.fit_km_per_pt(rect), "closer than the whole region");
            h.get_by_label("Kyiv").click();
            h.run();
            let s = &h.state().atlas;
            let c = s.screen_to_lonlat(rect, rect.center());
            let kyiv = place(pack, "Kyiv").at;
            assert!(approx(c.lon, kyiv.lon, 1e-4) && approx(c.lat, kyiv.lat, 1e-4), "{c:?}");
            assert!(s.camera.km_per_pt < fit.km_per_pt);

            h.get_by_label("Region").click();
            h.run();
            assert!(approx(h.state().atlas.camera.km_per_pt, h.state().atlas.fit_km_per_pt(rect), 1e-9));

            h.get_by_label("Ukraine").click();
            h.run();
            let s = &h.state().atlas;
            let ukraine = pack.countries("ukr").unwrap().features.iter().find(|f| pack.is_ukraine(f)).unwrap();
            for corner in [ukraine.bbox.0, ukraine.bbox.1] {
                assert!(rect.contains(s.lonlat_to_screen(rect, corner)), "Ukraine's bounding box is on screen");
            }
            assert!(approx(s.camera.km_per_pt, fit.km_per_pt, 1e-9), "back to the default view");
            assert!(h.state().actions.is_empty());
        });
    }

    // ----------------------------------------------------------------- hover

    #[test]
    fn hovering_reads_out_lon_lat_elevation_country_and_nearest_place() {
        with_real_pack("hovering_reads_out_lon_lat_elevation_country_and_nearest_place", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            let rect = map_rect(&h);
            h.state_mut().atlas.fit_region(rect); // the sea south of Crimea is outside the Ukraine view
            h.run();
            let kyiv = place(pack, "Kyiv").at;
            let hover = hover_over(&mut h, kyiv);
            assert!(approx(hover.at.lon, kyiv.lon, 1e-4) && approx(hover.at.lat, kyiv.lat, 1e-4));
            assert_eq!(hover.country.as_deref(), Some("Ukraine"));
            assert_eq!(hover.nearest.as_ref().map(|n| n.0.as_str()), Some("Kyiv"));
            let ReliefReadout::Surface(m) = hover.relief else { panic!("land with a height: {hover:?}") };
            assert!((50..250).contains(&m), "Kyiv's surface height is {m} m");
            // Over Ukraine the readout reads the 30 arc-second detail relief and says so
            // (changed from 60: the regional relief is now only the context layer).
            let lines = readout_lines(pack, &h.state().atlas);
            assert_eq!(lines[0], format!("lat {:.4}, lon {:.4}", hover.at.lat, hover.at.lon));
            assert!(lines[1].contains("30 arc-second overview"), "the readout names the resolution: {lines:?}");
            assert!(lines.iter().any(|l| l == "oblast: Kyiv City"), "{lines:?}");
            let detail = pack.relief_detail().unwrap().sample(kyiv).elevation_m;
            assert_eq!(hover.relief, ReliefReadout::Surface(detail.unwrap()), "read from the detail relief");

            // Poland is inside the region but outside the detail box: the regional relief.
            let poland = hover_over(&mut h, LonLat::new(18.0, 52.0));
            assert!(matches!(poland.relief, ReliefReadout::Surface(_)));
            let lines = readout_lines(pack, &h.state().atlas);
            assert!(lines[1].contains("60 arc-second overview"), "{lines:?}");
            assert!(!lines.iter().any(|l| l.starts_with("oblast")), "{lines:?}");

            // The Black Sea south of Crimea: no country, no land elevation.
            let sea = hover_over(&mut h, LonLat::new(33.5, 43.6));
            assert_eq!(sea.country, None);
            assert_eq!(sea.relief, ReliefReadout::Sea);

            // Leaving the map clears the readout.
            move_to(&h, pos2(5.0, 5.0));
            h.run();
            assert!(h.state().atlas.hover.is_none());
        });
    }

    #[test]
    fn switching_to_defacto_moves_crimea_to_russia_and_changes_the_sentence() {
        with_real_pack("switching_to_defacto_moves_crimea_to_russia_and_changes_the_sentence", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            let simferopol = place(pack, "Simferopol").at;
            let variants = pack.variants();
            let sentence = |v: &str| variants.iter().find(|(id, _)| id == v).unwrap().1.clone();
            h.get_by_label(&sentence("ukr"));
            assert!(h.query_by_label(&sentence("defacto")).is_none());
            assert_eq!(hover_over(&mut h, simferopol).country.as_deref(), Some("Ukraine"));

            h.get_by_label("defacto").click();
            h.run();
            assert_eq!(h.state().atlas.variant, "defacto");
            h.get_by_label(&sentence("defacto"));
            assert!(h.query_by_label(&sentence("ukr")).is_none(), "only the selected convention is stated");
            let country = hover_over(&mut h, simferopol).country.expect("Crimea belongs to a country");
            assert!(country.contains("Russia"), "{country}");

            h.get_by_label("pol").click();
            h.run();
            h.get_by_label(&sentence("pol"));
            assert_eq!(hover_over(&mut h, simferopol).country.as_deref(), Some("Ukraine"));
            assert!(h.state().actions.is_empty(), "changing the boundary convention is view state");
        });
    }

    // ----------------------------------------------------------------- places

    #[test]
    fn the_place_list_never_shows_adm0name() {
        with_real_pack("the_place_list_never_shows_adm0name", |pack| {
            let simferopol = place(pack, "Simferopol");
            assert_eq!(simferopol.props.get("adm0name").map(String::as_str), Some("Russia"), "the source is wrong here");
            let mut h = harness(pack);
            h.run_steps(2);
            h.state_mut().atlas.place_filter = "Simferopol".into();
            h.run();
            h.get_by_label("Simferopol - Ukraine");
            assert!(h.query_by_label_contains("Russia").is_none(), "adm0name is not displayed");
            h.get_by_label("defacto").click();
            h.run();
            h.get_by_label_contains("Simferopol - Russia");
            assert!(h.query_by_label("Simferopol - Ukraine").is_none());

            // Every cached country is the point-in-polygon one, under every variant.
            for (variant, _) in pack.variants() {
                h.state_mut().atlas.variant = variant.clone();
                h.run();
                for (i, p) in pack.places().features.iter().enumerate() {
                    let expected = pack.place_country(&variant, p).map(|c| c.name.as_str());
                    assert_eq!(h.state().atlas.place_country_name(i), expected, "{} under {variant}", p.name);
                }
            }
        });
    }

    #[test]
    fn the_synthetic_pack_shows_the_geometric_country_not_adm0name() {
        let pack = fixture_pack();
        let gamma = place(pack, "Gamma Port");
        assert_eq!(gamma.props.get("adm0name").map(String::as_str), Some("Cccstan"));
        let mut h = harness(pack);
        h.run_steps(2);
        h.state_mut().atlas.place_filter = "Gamma".into();
        h.run();
        h.get_by_label("Gamma Port - Bbbia");
        assert!(h.query_by_label_contains("Cccstan").is_none());
        h.get_by_label("defacto").click();
        h.run();
        h.get_by_label("Gamma Port - Cccstan");
    }

    #[test]
    fn clicking_a_place_selects_it_and_never_opens_an_exercise() {
        with_real_pack("clicking_a_place_selects_it_and_never_opens_an_exercise", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            h.get_by_label(NOTHING_SELECTED);
            let kyiv = place(pack, "Kyiv");
            let at = h.state().atlas.lonlat_to_screen(map_rect(&h), kyiv.at);
            click_at(&mut h, at);
            assert_eq!(h.state().actions, vec![UiAction::AtlasSelect(Some(AtlasSelection::Place(kyiv.id.clone())))]);
            assert_eq!(h.state().atlas.selection, Some(AtlasSelection::Place(kyiv.id.clone())));
            // The quick button and the details heading.
            assert_eq!(h.get_all_by_label("Kyiv").count(), 2);
            h.get_by_label("National capital");
            h.get_by_label("Ukraine (ukr boundaries)");
            h.get_by_label("2,709,000");
            h.get_by_label("1 (0 is the most prominent)");
            assert!(h.query_by_label(NOTHING_SELECTED).is_none());

            // Clearing from the panel announces it.
            h.state_mut().actions.clear();
            h.get_by_label("Clear selection").click();
            h.run();
            assert_eq!(h.state().actions, vec![UiAction::AtlasSelect(None)]);
            assert_eq!(h.state().atlas.selection, None);
        });
    }

    #[test]
    fn clicking_a_country_selects_it_and_empty_sea_clears_the_selection() {
        with_real_pack("clicking_a_country_selects_it_and_empty_sea_clears_the_selection", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            let rect = map_rect(&h);
            h.state_mut().atlas.fit_region(rect); // Belarus and the Black Sea are outside the Ukraine view
            h.run();
            // Open country well away from any marker: central Belarus.
            let at = h.state().atlas.lonlat_to_screen(map_rect(&h), LonLat::new(27.9, 53.4));
            click_at(&mut h, at);
            assert_eq!(h.state().atlas.selection, Some(AtlasSelection::Country("BLR".into())));
            assert_eq!(h.state().actions, vec![UiAction::AtlasSelect(Some(AtlasSelection::Country("BLR".into())))]);
            h.get_by_label("Belarus");
            h.get_by_label("Country");
            h.get_by_label("BLR");
            h.get_by_label("Population (estimate)");

            h.state_mut().actions.clear();
            let sea = h.state().atlas.lonlat_to_screen(map_rect(&h), LonLat::new(33.5, 43.6));
            click_at(&mut h, sea);
            assert_eq!(h.state().atlas.selection, None);
            assert_eq!(h.state().actions, vec![UiAction::AtlasSelect(None)]);
            assert!(!h.state().actions.iter().any(|a| matches!(a, UiAction::OpenExercise(_))));
        });
    }

    #[test]
    fn a_selected_country_missing_from_the_variant_is_dropped() {
        with_real_pack("a_selected_country_missing_from_the_variant_is_dropped", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            h.state_mut().atlas.variant = "defacto".into();
            h.state_mut().atlas.selection = Some(AtlasSelection::Country("KOS".into()));
            h.run();
            assert_eq!(h.state().atlas.selection, Some(AtlasSelection::Country("KOS".into())));
            h.state_mut().atlas.variant = "ukr".into();
            h.run_steps(2);
            assert_eq!(h.state().atlas.selection, None, "Kosovo is not a country under the ukr variant");
        });
    }

    #[test]
    fn choosing_from_the_place_list_selects_and_centres() {
        with_real_pack("choosing_from_the_place_list_selects_and_centres", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            h.state_mut().atlas.place_filter = "Lviv".into();
            h.run();
            h.get_by_label("Lviv - Ukraine").click();
            h.run();
            let lviv = place(pack, "Lviv");
            assert_eq!(h.state().actions, vec![UiAction::AtlasSelect(Some(AtlasSelection::Place(lviv.id.clone())))]);
            let rect = map_rect(&h);
            let c = h.state().atlas.screen_to_lonlat(rect, rect.center());
            assert!(approx(c.lon, lviv.at.lon, 1e-4) && approx(c.lat, lviv.at.lat, 1e-4));
        });
    }

    #[test]
    fn place_markers_are_decluttered_by_rank_and_zoom() {
        with_real_pack("place_markers_are_decluttered_by_rank_and_zoom", |pack| {
            let rect = Rect::from_min_size(pos2(300.0, 60.0), vec2(1000.0, 760.0));
            let mut s = AtlasState::new(pack);
            s.fit_region(rect);
            let far = visible_places(pack, &s, rect);
            let places = &pack.places().features;
            assert!(
                far.len() < places.len() / 2,
                "the whole region shows far fewer than all {} places: {}",
                places.len(),
                far.len()
            );
            assert!(far.iter().any(|&i| places[i].name == "Kyiv"), "capitals are always marked");
            let limit = label_rank_limit(s.camera.km_per_pt).saturating_add(2);
            assert!(far.iter().all(|&i| places[i].capital || places[i].rank <= limit));
            assert!(places[far[0]].capital, "most prominent first");

            s.fit_box(rect, LonLat::new(29.0, 49.5), LonLat::new(32.0, 51.5));
            let near = visible_places(pack, &s, rect);
            assert!(near.iter().any(|&i| places[i].rank >= 7), "zoomed in, minor places appear");
            assert!(label_rank_limit(0.2) > label_rank_limit(3.0));
            assert!(near.len() <= MAX_MARKERS);
        });
    }

    // ----------------------------------------------------------------- panels

    #[test]
    fn the_sources_section_shows_every_credit_and_notice() {
        for pack in [any_pack(), fixture_pack()] {
            let mut h = harness(pack);
            h.run_steps(2);
            h.get_by_label("Sources");
            for s in &pack.manifest().sources {
                h.get_by_label(s.title.as_str());
                h.get_by_label(&format!("Version {}, dated {}", s.version, s.date));
                h.get_by_label(&format!("Licence: {}", s.licence));
                for line in s.credit.iter().chain(s.notice.iter()) {
                    h.get_by_label(line.as_str());
                }
            }
            let m = pack.manifest();
            h.get_by_label(&format!("Map data as of {}, retrieved {}.", m.pack_version, m.retrieved));
        }
        with_real_pack("the_sources_section_shows_every_credit_and_notice", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            h.get_by_label("Made with Natural Earth. Free vector and raster map data @ naturalearthdata.com.");
            h.get_by_label_contains("The organisations in charge of the Copernicus programme");
            h.get_by_label_contains("do not incur any liability");
            // Every credit line the pack itself says to show is on screen.
            for line in pack.attribution_lines() {
                if !line.ends_with(')') || !line.contains(" (") {
                    h.get_by_label(&line);
                }
            }
        });
    }

    #[test]
    fn the_relief_label_is_on_screen_and_never_names_the_native_sampling_alone() {
        for pack in [any_pack(), fixture_pack()] {
            let mut h = harness(pack);
            h.run_steps(2);
            let label = pack.relief().label();
            h.get_by_label(label);
            assert!(label.contains("resampled"), "{label}");
            h.get_by_label_contains("overview of a surface model");
        }
        with_real_pack("the_relief_label_is_on_screen_and_never_names_the_native_sampling_alone", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            h.get_by_label_contains("resampled to 60");
            h.get_by_label_contains("60 arc-second overview of a surface model");
            h.get_by_label_contains("digital surface model (includes vegetation and structures)");
            assert!(pack.relief().label().contains("native 3"));
        });
    }

    #[test]
    fn layer_toggles_change_only_view_state() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        let before = h.state().atlas.camera;
        assert_eq!(h.state().atlas.layers, AtlasLayers::default());
        for name in ["Shaded relief", "Countries", "Lakes", "Rivers", "Places", "Graticule (5 degrees)", "Labels"] {
            h.get_by_label(name).click();
            h.run();
        }
        let l = h.state().atlas.layers;
        assert!(!(l.relief || l.countries || l.lakes || l.rivers || l.places || l.graticule || l.labels), "{l:?}");
        h.run_steps(2);
        assert_eq!(h.state().atlas.camera, before);
        assert_eq!(h.state().atlas.selection, None);
        assert!(h.state().actions.is_empty(), "layer toggles are not actions: {:?}", h.state().actions);
        // With everything hidden a click picks nothing.
        let at = map_rect(&h).center();
        click_at(&mut h, at);
        assert!(h.state().actions.is_empty());
    }

    #[test]
    fn back_emits_back_to_start() {
        let mut h = harness(any_pack());
        h.run_steps(2);
        h.get_by_label("Back").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::BackToStart]);
    }

    // ----------------------------------------------------------------- Ukraine first

    #[test]
    fn the_default_view_is_ukraine_with_neighbours_dimmed_and_their_places_hidden() {
        with_real_pack("the_default_view_is_ukraine", |pack| {
            let mut h = harness(pack);
            h.run_steps(3);
            let s = &h.state().atlas;
            assert!(s.has_ukraine() && !s.show_neighbours && s.show_oblasts && s.show_detail_relief);
            assert!(s.camera.km_per_pt < s.fit_km_per_pt(map_rect(&h)));
            let rect = map_rect(&h);
            let places = &pack.places().features;
            let shown = visible_places(pack, s, rect);
            assert!(!shown.is_empty());
            assert!(
                shown.iter().all(|&i| pack.place_is_ukraine("ukr", &places[i])),
                "no neighbouring country's place is drawn by default"
            );
            assert!(shown.iter().any(|&i| places[i].name == "Kyiv"));
            // With the checkbox on (whole region in view), Warsaw and Minsk appear.
            h.get_by_label(SHOW_NEIGHBOURS_LABEL).click();
            h.run();
            assert!(h.state().atlas.show_neighbours);
            let rect = map_rect(&h);
            h.state_mut().atlas.fit_region(rect);
            h.run();
            let names: Vec<&str> =
                visible_places(pack, &h.state().atlas, rect).into_iter().map(|i| places[i].name.as_str()).collect();
            assert!(names.contains(&"Warsaw") && names.contains(&"Minsk") && names.contains(&"Kyiv"), "{names:?}");
            // The place list is never filtered by it.
            assert_eq!(h.state().atlas.place_order().len(), places.len());
            assert!(h.state().actions.is_empty(), "view state only");
        });
    }

    #[test]
    fn neighbour_status_follows_the_boundary_variant() {
        with_real_pack("neighbour_status_follows_the_boundary_variant", |pack| {
            let mut s = AtlasState::new(pack);
            let index = |n: &str| pack.places().features.iter().position(|p| p.name == n).unwrap();
            let (simferopol, kyiv, warsaw) = (index("Simferopol"), index("Kyiv"), index("Warsaw"));
            assert!(!s.place_is_neighbour(kyiv) && !s.place_is_neighbour(simferopol) && s.place_is_neighbour(warsaw));
            s.variant = "defacto".into();
            s.ensure_place_countries(pack);
            assert!(s.place_is_neighbour(simferopol), "Crimea is Russian under the de facto convention");
            assert!(!s.place_shown(simferopol) && s.place_shown(kyiv));
            s.show_neighbours = true;
            assert!(s.place_shown(simferopol) && s.place_shown(warsaw));
            // No Ukraine in the synthetic pack: nothing is a neighbour, nothing is hidden.
            let fx = AtlasState::new(fixture_pack());
            assert!(!fx.has_ukraine());
            assert!((0..fixture_pack().places().features.len()).all(|i| !fx.place_is_neighbour(i) && fx.place_shown(i)));
        });
    }

    #[test]
    fn oblasts_and_relief_layers_are_on_by_default_and_toggle_without_actions() {
        with_real_pack("oblasts_and_relief_layers_are_on_by_default", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            assert!(h.state().atlas.show_oblasts && h.state().atlas.show_roads);
            let before = h.state().atlas.camera;
            for label in [OBLASTS_LABEL, HIGHWAYS_LABEL, DETAIL_RELIEF_LABEL] {
                h.get_by_label(label).click();
                h.run();
            }
            let s = &h.state().atlas;
            assert!(!s.show_oblasts && !s.show_roads && !s.show_detail_relief);
            assert_eq!(s.camera, before);
            assert!(h.state().actions.is_empty());
            // Drawing with them off and on again must not rebuild the textures.
            for label in [OBLASTS_LABEL, HIGHWAYS_LABEL, DETAIL_RELIEF_LABEL] {
                h.get_by_label(label).click();
                h.run();
            }
            h.run_steps(2);
            assert_eq!(h.state().atlas.detail_build_count(), 1, "the detail image is built once");
            // The 2220-wide image is cut into tiles that fit the 2048-pixel texture limit
            // and cover every cell exactly once.
            let tiles = h.state().atlas.detail_tiles();
            assert!(tiles.len() >= 2, "{} tiles", tiles.len());
            let detail = pack.relief_detail().unwrap();
            let covered: usize = tiles.iter().map(|t| t.cols.len() * t.rows.len()).sum();
            assert_eq!(covered, detail.cols as usize * detail.rows as usize);
            assert!(tiles.iter().all(|t| t.cols.len() <= 2046 && t.rows.len() <= 2046));
            assert_eq!(h.state().atlas.relief_build_count(), 1);
        });
    }

    #[test]
    fn the_sources_panel_shows_both_relief_labels_and_the_convention_sentence() {
        with_real_pack("the_sources_panel_shows_both_relief_labels", |pack| {
            let mut h = harness(pack);
            h.run_steps(2);
            let detail = pack.relief_detail().unwrap();
            h.get_by_label(detail.label());
            h.get_by_label(pack.relief().label());
            assert!(detail.label().contains("resampled to 30") && detail.label().contains("Ukraine detail"));
            h.get_by_label_contains("30 arc-second overview of the same surface model");
            let variants = pack.variants();
            h.get_by_label(&variants.iter().find(|(id, _)| id == "ukr").unwrap().1);
        });
    }

    #[test]
    fn oblasts_are_hidden_where_the_variant_does_not_put_them_in_ukraine() {
        with_real_pack("oblasts_are_hidden_where_the_variant_does_not_put_them_in_ukraine", |pack| {
            let mut s = AtlasState::new(pack);
            let simferopol = place(pack, "Simferopol").at;
            let lviv = place(pack, "Lviv").at;
            assert_eq!(oblast_name_at(pack, &s, simferopol).as_deref(), Some("Crimea"));
            assert_eq!(oblast_name_at(pack, &s, lviv).as_deref(), Some("Lviv"));
            s.variant = "defacto".into();
            assert_eq!(oblast_name_at(pack, &s, simferopol), None, "Crimea is not Ukrainian under de facto");
            assert_eq!(oblast_name_at(pack, &s, lviv).as_deref(), Some("Lviv"));
            assert_eq!(oblast_name_at(pack, &s, LonLat::new(21.0, 52.2)), None, "Warsaw is in no oblast");
        });
    }

    #[test]
    fn the_whole_ukraine_first_map_draws_in_every_state() {
        with_real_pack("the_whole_ukraine_first_map_draws_in_every_state", |pack| {
            let mut h = harness(pack);
            h.run_steps(3);
            let rect = map_rect(&h);
            for zoom in [1.0, 4.0, 8.0] {
                h.state_mut().atlas.zoom_about(rect, rect.center(), zoom);
                h.run();
            }
            h.state_mut().atlas.fit_region(rect);
            h.state_mut().atlas.show_neighbours = true;
            h.run_steps(2);
            h.state_mut().atlas.variant = "defacto".into();
            h.state_mut().atlas.layers.relief = false;
            h.run_steps(2);
            assert!(h.state().actions.is_empty());
        });
    }

    #[test]
    fn graticule_labels_and_scale_bar_helpers() {
        assert_eq!(lon_label(30), "30\u{b0}E");
        assert_eq!(lon_label(-10), "10\u{b0}W");
        assert_eq!(lon_label(0), "0\u{b0}");
        assert_eq!(lat_label(50), "50\u{b0}N");
        assert_eq!(lat_label(-5), "5\u{b0}S");
        let (km, pt) = scale_bar_km(2.0);
        assert_eq!(km, 200.0);
        assert!((90.0..=110.0).contains(&pt), "{pt}");
        let (km, _) = scale_bar_km(0.1);
        assert_eq!(km, 10.0);
        assert_eq!(group_thousands("2709000"), "2,709,000");
        assert_eq!(group_thousands("999"), "999");
        assert_eq!(group_thousands("1000"), "1,000");
        assert_eq!(group_thousands("n/a"), "n/a");
    }

    #[test]
    fn every_text_from_the_pack_can_be_drawn() {
        // egui's bundled fonts lack some glyphs; a missing one panics under kittest.
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Panic);
        for pack in [any_pack(), fixture_pack()] {
            let mut texts: Vec<String> = pack.places().features.iter().map(|p| p.name.clone()).collect();
            for (variant, sentence) in pack.variants() {
                texts.push(sentence);
                texts.extend(pack.countries(&variant).unwrap().features.iter().map(|f| f.name.clone()));
            }
            texts.extend(pack.lakes().features.iter().map(|f| f.name.clone()));
            texts.extend(pack.oblasts().into_iter().flat_map(|l| l.features.iter().map(|f| f.name.clone())));
            texts.extend(pack.relief_detail().map(|r| r.label().to_string()));
            texts.extend(pack.attribution_lines());
            texts.push(pack.relief().label().to_string());
            for s in &pack.manifest().sources {
                texts.extend([s.title.clone(), s.licence.clone(), s.version.clone()]);
            }
            let text: String = texts.join("\n");
            let mut out = ctx.run_ui(Default::default(), |ui| {
                ui.label(text.as_str());
            });
            out.textures_delta.clear();
        }
    }
}
