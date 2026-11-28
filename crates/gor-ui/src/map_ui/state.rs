//! View state of the street-level map and the "Convert to field" flow.
//!
//! Nothing here does I/O. The screen reads and writes [`MapState`]; the host (which owns the
//! `gor-area` process) drains [`MapState::take_outbox`] every frame, starts what it asks for
//! and reports back with the `viewport_*`, `hillshade_ready` and `build_*` methods. The
//! screen therefore stays a pure function of state, and every transition below is testable.
//!
//! ## Viewport requests
//!
//! Below [`VECTOR_MAX_KM`] (the larger side of the visible area) the map wants real vector
//! data. [`MapState::update_view`] is called once per frame with the visible box: it
//! debounces ([`DEBOUNCE_S`] after the last change of the view), asks for one request at a
//! time (a newer request replaces a stale one in the host), and does not ask again for a view
//! it already asked for (a failure is shown with Retry instead of being retried every frame).
//! Data that already covers the view is simply drawn.
//!
//! ## Convert flow
//!
//! `Closed -> Confirm -> Running -> Done | Failed | Cancelled`, see [`Convert`].

use super::data::ViewportData;
use super::field::{FieldErrors, FieldInputs, FieldRect, UKRAINE};
use super::progress::ProgressLine;
use egui::{ColorImage, TextureHandle};
use gor_core::ids::ExerciseId;
use std::sync::Arc;

/// Vector data is requested when the larger side of the visible area is at most this many km.
pub const VECTOR_MAX_KM: f64 = 12.0;
/// Seconds to wait after the last pan or zoom before a request is made.
pub const DEBOUNCE_S: f64 = 0.4;
/// The requested box is the visible box grown by this fraction on every side.
pub const REQUEST_MARGIN: f64 = 0.15;
/// The tool refuses a viewport wider than 16 km; stay below.
pub const MAX_REQUEST_KM: f64 = 15.9;
/// Data requested for a view this many times wider than the current one is too coarse.
const MAX_ZOOM_IN_RATIO: f64 = 3.5;
/// Pixel size of the hillshade picture.
pub const HILLSHADE_PX: u32 = 1024;
/// Longest id the tool accepts.
pub const MAX_ID_LEN: usize = 64;
/// Longest title.
pub const MAX_TITLE_LEN: usize = 80;

/// What a drag on the map does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Drag pans, scroll zooms.
    #[default]
    Pan,
    /// Drag draws, moves or resizes the field rectangle.
    Select,
}

/// The visible part of the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Visible {
    /// West, south, east, north in degrees.
    pub bbox: (f64, f64, f64, f64),
    pub width_km: f64,
    pub height_km: f64,
}

impl Visible {
    pub fn max_side_km(&self) -> f64 {
        self.width_km.max(self.height_km)
    }
}

/// A request for viewport data.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewportRequest {
    pub id: u64,
    /// West, south, east, north in degrees (inside Ukraine's box, at most 16 km a side).
    pub bbox: (f64, f64, f64, f64),
    /// Width of the box in km (sets the tool's simplification).
    pub zoom_km: f64,
}

/// A request for the shaded-relief picture of a box.
#[derive(Clone, Debug, PartialEq)]
pub struct HillshadeRequest {
    pub bbox: (f64, f64, f64, f64),
    pub size_px: u32,
}

/// A request to build a field.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildRequest {
    pub id: String,
    pub title: String,
    pub rect: FieldRect,
}

/// Everything the screen wants the host to do, drained by [`MapState::take_outbox`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outbox {
    pub viewport: Option<ViewportRequest>,
    /// Stop the viewport request in flight (the view left the street-level range).
    pub cancel_viewport: bool,
    pub hillshade: Option<HillshadeRequest>,
    pub build: Option<BuildRequest>,
    pub cancel_build: bool,
    /// Ask the tool for the cache size (`gor-area cache status`).
    pub cache_status: bool,
    /// Empty the map cache (`gor-area cache clear`).
    pub clear_cache: bool,
}

impl Outbox {
    pub fn is_empty(&self) -> bool {
        *self == Outbox::default()
    }
}

/// What `gor-area cache status` reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CacheInfo {
    pub size_bytes: u64,
    pub limit_mb: u64,
    /// Last message (error or "cleared").
    pub note: Option<String>,
    pub known: bool,
}

/// A failure reported by the tool, with what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolFailure {
    pub message: String,
    pub remedy: String,
    /// The data is not cached and the network could not be reached.
    pub offline: bool,
}

impl ToolFailure {
    /// Classify a tool error: network and cache wording means the one-time download did not happen.
    pub fn from_tool(message: impl Into<String>, remedy: impl Into<String>) -> Self {
        let (message, remedy) = (message.into(), remedy.into());
        let lower = format!("{message} {remedy}").to_ascii_lowercase();
        let offline = ["offline", "network", "internet", "connect", "resolve", "dns", "timed out", "timeout", "not cached", "no cached", "mirror"]
            .iter()
            .any(|w| lower.contains(w));
        Self { message, remedy, offline }
    }
}

/// Where a viewport request stands.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadStatus {
    Idle,
    Loading { id: u64, done: u64, total: u64, detail: String },
    Failed(ToolFailure),
}

/// The shaded-relief picture of the viewport box.
#[derive(Clone)]
pub struct HillshadeLayer {
    pub bbox: (f64, f64, f64, f64),
    pub image: Option<ColorImage>,
    pub texture: Option<TextureHandle>,
}

/// One row of the build progress list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRow {
    pub step: String,
    pub detail: String,
    pub done: u64,
    pub total: u64,
}

/// The editable id and title in the confirm panel.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfirmForm {
    pub id: String,
    pub title: String,
    pub rect: FieldRect,
}

/// A build in progress.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildRun {
    pub form: ConfirmForm,
    /// One row per step, in the order the steps first appeared.
    pub steps: Vec<StepRow>,
    /// Cancel was pressed; waiting for the tool to stop.
    pub cancelling: bool,
}

impl BuildRun {
    /// Share of the work done, `0.0..=1.0`: steps are equal parts of the known step list.
    pub fn fraction(&self) -> f32 {
        const STEPS: f32 = 9.0;
        let finished = self.steps.iter().filter(|s| s.done >= s.total).count() as f32;
        let current = self.steps.iter().rev().find(|s| s.done < s.total).map_or(0.0, |s| s.done as f32 / s.total.max(1) as f32);
        ((finished + current) / STEPS).clamp(0.0, 0.99)
    }
}

/// The convert flow.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Convert {
    #[default]
    Closed,
    /// The panel with name, sources and the Start button.
    Confirm(ConfirmForm),
    Running(BuildRun),
    /// The field exists; `id` can be opened.
    Done { id: String, title: String, pack_dir: String },
    Failed { form: ConfirmForm, failure: ToolFailure, failed_step: String },
    /// Cancelled; nothing was written.
    Cancelled { form: ConfirmForm },
}

/// The message beside the id field, if the id cannot be used.
pub fn check_id(id: &str, known: &[String]) -> Option<String> {
    let id = id.trim();
    if id.is_empty() {
        return Some("The id cannot be empty. Use lowercase letters, digits, - . _".into());
    }
    if id.len() > MAX_ID_LEN {
        return Some(format!("The id is at most {MAX_ID_LEN} characters."));
    }
    if !id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_')) {
        return Some("The id may use only lowercase letters a-z, digits, - . and _ (no spaces or capitals).".into());
    }
    if ExerciseId::new(id).is_err() {
        return Some("This is not a valid exercise id: start with a letter or digit.".into());
    }
    if known.iter().any(|k| k == id) {
        return Some(format!("A field or exercise with the id {id} already exists. Choose another id."));
    }
    None
}

/// The message beside the title field, if the title cannot be used.
pub fn check_title(title: &str) -> Option<String> {
    let t = title.trim();
    if t.is_empty() {
        return Some("The title cannot be empty.".into());
    }
    if t.chars().count() > MAX_TITLE_LEN {
        return Some(format!("The title is at most {MAX_TITLE_LEN} characters."));
    }
    if t.chars().any(char::is_control) {
        return Some("The title cannot contain control characters.".into());
    }
    None
}

/// A lowercase ASCII slug of a place name ("Bila Tserkva" becomes "bila-tserkva").
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(30).collect::<String>().trim_matches('-').to_owned()
}

/// A suggested id and title from the nearest place name (if any) and the centre.
pub fn suggest_name(place: Option<&str>, lat: f64, lon: f64) -> (String, String) {
    let slug = place.map(slug).filter(|s| !s.is_empty()).unwrap_or_else(|| "field".into());
    let coord = |v: f64| format!("{:.0}", (v * 100.0).abs());
    let id = format!("ukraine-{slug}-{}n-{}e", coord(lat), coord(lon));
    let name = place.map(str::trim).filter(|s| !s.is_empty() && s.chars().all(|c| !c.is_control())).unwrap_or("Field");
    let title = format!("{name} area ({lat:.2} N, {lon:.2} E)");
    (id, title)
}

/// How many 1-degree elevation tiles a box touches (the tool downloads whole tiles).
pub fn dem_tiles(rect: &FieldRect) -> u32 {
    let span = |lo: f64, hi: f64| ((hi - 1e-9).floor() - lo.floor() + 1.0).max(1.0) as u32;
    span(rect.west, rect.east) * span(rect.south, rect.north)
}

/// The honest size estimate shown before downloading.
pub fn download_estimate(rect: &FieldRect) -> String {
    let tiles = dem_tiles(rect);
    format!(
        "About {} to {} MB in total: {tiles} elevation tile{} of roughly 15 to 30 MB each (shared with other fields in the same degree square), plus 2 to 10 MB of OpenStreetMap data.",
        tiles * 15 + 2,
        tiles * 30 + 10,
        if tiles == 1 { "" } else { "s" }
    )
}

/// Quantised identity of a view, so tiny jitter is not a new view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ViewKey(i64, i64, i64);

impl ViewKey {
    fn of(v: &Visible) -> Self {
        let (w, s, e, n) = v.bbox;
        let (cw, ch) = ((e - w).max(1e-9), (n - s).max(1e-9));
        let q = |x: f64, step: f64| (x / step).round() as i64;
        ViewKey(q((w + e) * 0.5, cw * 0.05), q((s + n) * 0.5, ch * 0.05), (v.width_km.max(1e-6).log2() * 8.0).round() as i64)
    }
}

/// Street-level map state: viewport data, the select tool and the convert flow.
#[derive(Clone)]
pub struct MapState {
    pub cache: CacheInfo,
    pub tool: Tool,
    /// The latest viewport data (drawn while a newer request is loading).
    pub data: Option<Arc<ViewportData>>,
    pub load: LoadStatus,
    /// `gor-area` cannot be used at all (missing, not runnable): message and remedy.
    pub tool_problem: Option<ToolFailure>,
    pub hillshade: Option<HillshadeLayer>,
    /// The field rectangle, if one is selected.
    pub field: Option<FieldRect>,
    /// The numeric fields beside the map.
    pub inputs: FieldInputs,
    pub errors: FieldErrors,
    /// Why the rectangle was changed from what was asked (shown beside the fields).
    pub field_note: Option<String>,
    pub convert: Convert,
    /// Ids that already exist (bundled exercises and fields).
    pub known_ids: Vec<String>,
    /// Name of the nearest known place, for the suggested field name (set by the screen).
    pub nearest_place: Option<String>,
    /// The help panel is open.
    pub help_open: bool,
    /// Text of the id and title boxes of the confirm panel while editing.
    pub(crate) drag: Option<Drag>,
    outbox: Outbox,
    seen: Option<ViewKey>,
    changed_at: f64,
    requested: Option<ViewKey>,
    next_id: u64,
    /// Number of viewport requests ever issued (tests and the self-test script read it).
    pub requests_issued: u64,
}

/// An in-progress drag with the select tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Drag {
    /// Drawing a new rectangle from this fixed corner (lon, lat).
    New { anchor: (f64, f64) },
    /// Resizing: the opposite corner is fixed.
    Resize { anchor: (f64, f64) },
    /// Moving: pointer offset from the rectangle centre in degrees (lon, lat).
    Move { grab: (f64, f64) },
}

impl Default for MapState {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for MapState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapState").field("tool", &self.tool).field("load", &self.load).field("field", &self.field).field("convert", &self.convert).finish_non_exhaustive()
    }
}

impl MapState {
    pub fn new() -> Self {
        Self {
            cache: CacheInfo::default(),
            tool: Tool::Pan,
            data: None,
            load: LoadStatus::Idle,
            tool_problem: None,
            hillshade: None,
            field: None,
            inputs: FieldInputs::default(),
            errors: FieldErrors::default(),
            field_note: None,
            convert: Convert::Closed,
            known_ids: Vec::new(),
            nearest_place: None,
            help_open: false,
            drag: None,
            outbox: Outbox::default(),
            seen: None,
            changed_at: 0.0,
            requested: None,
            next_id: 1,
            requests_issued: 0,
        }
    }

    // ------------------------------------------------------------------ outbox

    /// What the screen asked the host for since the last call.
    pub fn take_outbox(&mut self) -> Outbox {
        std::mem::take(&mut self.outbox)
    }

    /// Whether anything is waiting for the host.
    pub fn has_outbox(&self) -> bool {
        !self.outbox.is_empty()
    }

    // ------------------------------------------------------------------ viewport data

    /// Whether the street-level layers are wanted at this view.
    pub fn vector_wanted(&self, vis: &Visible) -> bool {
        vis.max_side_km() <= VECTOR_MAX_KM
    }

    /// Whether vector data is drawn: wanted, and there is data covering at least part of the view.
    pub fn vector_visible(&self, vis: &Visible) -> bool {
        self.vector_wanted(vis) && self.data.as_ref().is_some_and(|d| overlaps(d, vis.bbox))
    }

    /// The request box for a view: grown by [`REQUEST_MARGIN`], kept inside Ukraine's box and
    /// below [`MAX_REQUEST_KM`] a side.
    pub fn request_box(vis: &Visible) -> ((f64, f64, f64, f64), f64) {
        let (w, s, e, n) = vis.bbox;
        let (dw, dh) = (e - w, n - s);
        let (cx, cy) = ((w + e) * 0.5, (s + n) * 0.5);
        let km_per_deg_lon = vis.width_km / dw.max(1e-12);
        let km_per_deg_lat = vis.height_km / dh.max(1e-12);
        let max_dw = MAX_REQUEST_KM / km_per_deg_lon;
        let max_dh = MAX_REQUEST_KM / km_per_deg_lat;
        let (hw, hh) = ((dw * (1.0 + 2.0 * REQUEST_MARGIN)).min(max_dw) * 0.5, (dh * (1.0 + 2.0 * REQUEST_MARGIN)).min(max_dh) * 0.5);
        let (uw, us, ue, un) = UKRAINE;
        let (mut x0, mut x1, mut y0, mut y1) = (cx - hw, cx + hw, cy - hh, cy + hh);
        // Clip to Ukraine's box (the tool refuses anything outside it).
        x0 = x0.max(uw);
        y0 = y0.max(us);
        x1 = x1.min(ue);
        y1 = y1.min(un);
        ((x0, y0, x1, y1), (x1 - x0) * km_per_deg_lon)
    }

    /// Whether `data` already serves this view.
    fn covered(&self, vis: &Visible) -> bool {
        let Some(d) = &self.data else { return false };
        let (uw, us, ue, un) = UKRAINE;
        let (w, s, e, n) = vis.bbox;
        let want = (w.max(uw), s.max(us), e.min(ue), n.min(un));
        d.covers(want) && d.zoom_km <= vis.width_km * MAX_ZOOM_IN_RATIO
    }

    /// Per-frame view bookkeeping. Returns the seconds after which the screen should be drawn
    /// again (a debounce is pending), or `None`.
    pub fn update_view(&mut self, now: f64, vis: &Visible) -> Option<f64> {
        if !self.vector_wanted(vis) {
            if matches!(self.load, LoadStatus::Loading { .. }) {
                self.outbox.cancel_viewport = true;
                self.load = LoadStatus::Idle;
            }
            self.seen = None;
            self.requested = None;
            return None;
        }
        if self.tool_problem.is_some() {
            return None;
        }
        let key = ViewKey::of(vis);
        if self.seen != Some(key) {
            self.seen = Some(key);
            self.changed_at = now;
        }
        if self.requested == Some(key) || self.covered(vis) {
            return None;
        }
        let waited = now - self.changed_at;
        if waited < DEBOUNCE_S {
            return Some(DEBOUNCE_S - waited + 0.01);
        }
        self.request(vis, key);
        None
    }

    fn request(&mut self, vis: &Visible, key: ViewKey) {
        let (bbox, zoom_km) = Self::request_box(vis);
        let id = self.next_id;
        self.next_id += 1;
        self.requests_issued += 1;
        self.requested = Some(key);
        self.load = LoadStatus::Loading { id, done: 0, total: 0, detail: String::new() };
        self.outbox.viewport = Some(ViewportRequest { id, bbox, zoom_km });
    }

    /// "Retry" after a failure: ask again for the current view on the next frame.
    pub fn retry_viewport(&mut self) {
        self.requested = None;
        self.load = LoadStatus::Idle;
        self.changed_at = f64::NEG_INFINITY;
    }

    /// Tool progress for request `id` (ignored when stale).
    pub fn viewport_progress(&mut self, id: u64, done: u64, total: u64, detail: &str) {
        if let LoadStatus::Loading { id: cur, done: d, total: t, detail: dt } = &mut self.load
            && *cur == id
        {
            *d = done;
            *t = total;
            *dt = detail.to_owned();
        }
    }

    /// The result of request `id`. A stale answer is ignored.
    pub fn viewport_done(&mut self, id: u64, result: Result<ViewportData, ToolFailure>) {
        let LoadStatus::Loading { id: cur, .. } = &self.load else { return };
        if *cur != id {
            return;
        }
        match result {
            Ok(data) => {
                let bbox = (
                    super::data::deg(data.bbox_e7[0]),
                    super::data::deg(data.bbox_e7[1]),
                    super::data::deg(data.bbox_e7[2]),
                    super::data::deg(data.bbox_e7[3]),
                );
                let have_relief = self.hillshade.as_ref().is_some_and(|h| {
                    h.bbox.0 <= bbox.0 + 1e-9 && h.bbox.1 <= bbox.1 + 1e-9 && h.bbox.2 >= bbox.2 - 1e-9 && h.bbox.3 >= bbox.3 - 1e-9
                });
                self.data = Some(Arc::new(data));
                self.load = LoadStatus::Idle;
                if !have_relief {
                    self.outbox.hillshade = Some(HillshadeRequest { bbox, size_px: HILLSHADE_PX });
                }
            }
            Err(failure) => self.load = LoadStatus::Failed(failure),
        }
    }

    /// The shaded-relief picture for `bbox` arrived (the host decoded the PNG).
    pub fn hillshade_ready(&mut self, bbox: (f64, f64, f64, f64), image: ColorImage) {
        self.hillshade = Some(HillshadeLayer { bbox, image: Some(image), texture: None });
    }

    /// The tool cannot be started at all.
    pub fn set_tool_problem(&mut self, problem: Option<ToolFailure>) {
        self.tool_problem = problem;
    }

    // ------------------------------------------------------------------ field selection

    /// Select a rectangle (after a drag, a click or the numeric fields).
    pub fn set_field(&mut self, rect: FieldRect, note: Option<String>) {
        self.inputs = FieldInputs::of(&rect);
        self.errors = FieldErrors::default();
        self.field_note = note;
        self.field = Some(rect);
    }

    /// Select the default square (6 km) centred on `(lat, lon)`.
    pub fn select_default_at(&mut self, lat: f64, lon: f64) {
        let r = FieldRect::square(lat, lon, super::field::DEFAULT_KM);
        let note = (!is_centred(&r, lat, lon)).then(|| "The field was moved to stay inside Ukraine.".to_string());
        self.set_field(r, note);
    }

    /// Apply the numeric fields. On an error the rectangle is unchanged and `errors` says why.
    pub fn apply_inputs(&mut self) -> bool {
        match self.inputs.parse() {
            Ok(r) => {
                let typed = self.inputs.clone();
                let note = {
                    let want = (typed.lat.trim().parse::<f64>().ok(), typed.lon.trim().parse::<f64>().ok());
                    match want {
                        (Some(lat), Some(lon)) if !is_centred(&r, lat, lon) => Some("The field was moved to stay inside Ukraine.".to_string()),
                        _ => None,
                    }
                };
                self.field = Some(r);
                self.errors = FieldErrors::default();
                self.field_note = note;
                true
            }
            Err(errors) => {
                self.errors = errors;
                false
            }
        }
    }

    pub fn clear_field(&mut self) {
        self.field = None;
        self.errors = FieldErrors::default();
        self.field_note = None;
        self.drag = None;
    }

    /// `"5.8 x 5.8 km - ~2,200 buildings, ~110 towers in view"`, from the loaded data.
    pub fn counts_label(&self) -> Option<String> {
        let r = self.field.as_ref()?;
        let size = r.size_label();
        let Some(d) = &self.data else {
            return Some(format!("{size} - street-level data not loaded here yet"));
        };
        if !d.covers(r.bbox()) {
            return Some(format!("{size} - counts need the map data of this area (zoom in on it)"));
        }
        let c = d.counts_in(r.bbox());
        Some(format!(
            "{size} - ~{} buildings, ~{} towers, {} substations in view",
            group(c.buildings),
            group(c.towers),
            group(c.substations)
        ))
    }

    // ------------------------------------------------------------------ convert flow

    /// Open the confirm panel for the selected field. Returns `false` when there is no valid field
    /// or the tool is unusable.
    pub fn open_confirm(&mut self) -> bool {
        let Some(rect) = self.field else { return false };
        if self.errors.any() || self.tool_problem.is_some() {
            return false;
        }
        let (lat, lon) = rect.centre();
        let (id, title) = suggest_name(self.nearest_place.as_deref(), lat, lon);
        self.convert = Convert::Confirm(ConfirmForm { id: unique_id(&id, &self.known_ids), title, rect });
        true
    }

    /// Validation messages of the confirm form: (id, title).
    pub fn form_errors(&self, form: &ConfirmForm) -> (Option<String>, Option<String>) {
        (check_id(&form.id, &self.known_ids), check_title(&form.title))
    }

    /// "Convert" in the confirm panel: validate, then ask the host to build.
    pub fn start_build(&mut self) -> bool {
        let form = match &self.convert {
            Convert::Confirm(f) | Convert::Failed { form: f, .. } | Convert::Cancelled { form: f } => f.clone(),
            _ => return false,
        };
        if self.tool_problem.is_some() || self.form_errors(&form).0.is_some() || self.form_errors(&form).1.is_some() {
            return false;
        }
        let form = ConfirmForm { id: form.id.trim().to_owned(), title: form.title.trim().to_owned(), rect: form.rect };
        self.outbox.build = Some(BuildRequest { id: form.id.clone(), title: form.title.clone(), rect: form.rect });
        self.convert = Convert::Running(BuildRun { form, steps: Vec::new(), cancelling: false });
        true
    }

    /// One parsed line of the running build.
    pub fn build_line(&mut self, line: ProgressLine) {
        let Convert::Running(run) = &mut self.convert else { return };
        match line {
            ProgressLine::Step { step, detail, done, total } => {
                if let Some(row) = run.steps.iter_mut().find(|r| r.step == step) {
                    row.detail = detail;
                    row.done = done;
                    row.total = total;
                } else {
                    run.steps.push(StepRow { step, detail, done, total });
                }
            }
            ProgressLine::Done { detail, pack, .. } => {
                let (id, title) = (run.form.id.clone(), run.form.title.clone());
                self.convert = Convert::Done { id, title, pack_dir: pack.unwrap_or(detail) };
            }
            ProgressLine::Error { failed_step, message, remedy } => {
                let form = run.form.clone();
                if run.cancelling || message.trim().eq_ignore_ascii_case("cancelled") {
                    self.convert = Convert::Cancelled { form };
                } else {
                    self.convert = Convert::Failed { form, failure: ToolFailure::from_tool(message, remedy), failed_step };
                }
            }
        }
    }

    /// The tool process ended without a closing line (crash, killed, cannot start).
    pub fn build_ended_without_result(&mut self, message: &str, remedy: &str) {
        let Convert::Running(run) = &self.convert else { return };
        let form = run.form.clone();
        if run.cancelling {
            self.convert = Convert::Cancelled { form };
        } else {
            self.convert = Convert::Failed { form, failure: ToolFailure::from_tool(message, remedy), failed_step: String::new() };
        }
    }

    /// Cancel button.
    pub fn cancel_build(&mut self) {
        if let Convert::Running(run) = &mut self.convert
            && !run.cancelling
        {
            run.cancelling = true;
            self.outbox.cancel_build = true;
        }
    }

    /// Retry after a failure or a cancel: back to the confirm panel with the same name.
    pub fn retry_build(&mut self) {
        match std::mem::take(&mut self.convert) {
            Convert::Failed { form, .. } | Convert::Cancelled { form } => self.convert = Convert::Confirm(form),
            other => self.convert = other,
        }
    }

    /// Close the convert panel (not while a build runs).
    pub fn close_convert(&mut self) {
        if !matches!(self.convert, Convert::Running(_)) {
            self.convert = Convert::Closed;
        }
    }

    /// Whether a build is running.
    pub fn building(&self) -> bool {
        matches!(self.convert, Convert::Running(_))
    }
}

fn overlaps(d: &ViewportData, bbox: (f64, f64, f64, f64)) -> bool {
    let (w, s, e, n) = (
        super::data::deg(d.bbox_e7[0]),
        super::data::deg(d.bbox_e7[1]),
        super::data::deg(d.bbox_e7[2]),
        super::data::deg(d.bbox_e7[3]),
    );
    w <= bbox.2 && e >= bbox.0 && s <= bbox.3 && n >= bbox.1
}

fn is_centred(r: &FieldRect, lat: f64, lon: f64) -> bool {
    let (clat, clon) = r.centre();
    (clat - lat).abs() < 1e-6 && (clon - lon).abs() < 1e-6
}

/// `base`, or `base-2`, `base-3`... when it is taken.
pub fn unique_id(base: &str, known: &[String]) -> String {
    if !known.iter().any(|k| k == base) {
        return base.to_owned();
    }
    (2..1000).map(|n| format!("{base}-{n}")).find(|c| !known.iter().any(|k| k == c)).unwrap_or_else(|| base.to_owned())
}

/// `2200` as `"2,200"`.
pub fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map_ui::data::parse_viewport;
    use serde_json::json;

    fn vis(lon: f64, lat: f64, km: f64) -> Visible {
        let dlon = km / (111.195 * lat.to_radians().cos());
        let dlat = km / 111.195;
        Visible { bbox: (lon - dlon / 2.0, lat - dlat / 2.0, lon + dlon / 2.0, lat + dlat / 2.0), width_km: km, height_km: km }
    }

    fn data_for(v: &Visible, buildings: usize) -> ViewportData {
        let (b, zoom) = MapState::request_box(v);
        let e7 = |x: f64| (x * 1e7).round() as i64;
        let blds: Vec<_> = (0..buildings)
            .map(|i| {
                let x = e7(b.0) + 100_000 + i as i64 * 10;
                let y = e7(b.1) + 100_000;
                json!({"id": i.to_string(), "kind": "building", "ring": [[x, y], [x + 5, y], [x + 5, y + 5], [x, y + 5]]})
            })
            .collect();
        parse_viewport(&json!({
            "bbox_e7": [e7(b.0), e7(b.1), e7(b.2), e7(b.3)], "zoom_km": zoom, "buildings": blds,
            "towers": [[e7(b.0) + 200_000, e7(b.1) + 200_000, 1]],
        }))
        .unwrap()
    }

    #[test]
    fn wide_views_never_ask_for_data() {
        let mut m = MapState::new();
        for t in [0.0, 1.0, 5.0] {
            assert_eq!(m.update_view(t, &vis(30.5, 50.4, 40.0)), None);
        }
        assert!(m.take_outbox().is_empty());
        assert_eq!(m.requests_issued, 0);
    }

    #[test]
    fn a_street_view_requests_once_after_the_debounce() {
        let mut m = MapState::new();
        let v = vis(30.5, 50.4, 8.0);
        let wait = m.update_view(10.0, &v).expect("debounce pending");
        assert!(wait > 0.0 && wait <= DEBOUNCE_S + 0.02);
        assert!(m.take_outbox().viewport.is_none());
        assert!(m.update_view(10.3, &v).is_some(), "still inside the 400 ms");
        assert!(m.take_outbox().viewport.is_none());
        assert_eq!(m.update_view(10.41, &v), None);
        let out = m.take_outbox();
        let req = out.viewport.expect("the request is made after 400 ms");
        assert!(req.zoom_km > 8.0 && req.zoom_km <= MAX_REQUEST_KM + 1e-6, "{}", req.zoom_km);
        assert!(matches!(m.load, LoadStatus::Loading { id, .. } if id == req.id));
        // Nothing more for the same view, however often the frame runs.
        for t in [10.5, 11.0, 12.0] {
            m.update_view(t, &v);
        }
        assert!(m.take_outbox().viewport.is_none());
        assert_eq!(m.requests_issued, 1);
    }

    #[test]
    fn panning_restarts_the_debounce_and_replaces_the_stale_request() {
        let mut m = MapState::new();
        let a = vis(30.5, 50.4, 8.0);
        m.update_view(0.0, &a);
        m.update_view(0.5, &a);
        let first = m.take_outbox().viewport.unwrap();
        // The user pans far while the first request is in flight.
        let b = vis(30.9, 50.4, 8.0);
        assert!(m.update_view(0.6, &b).is_some());
        assert!(m.take_outbox().viewport.is_none());
        m.update_view(1.05, &b);
        let second = m.take_outbox().viewport.expect("a new request for the new view");
        assert!(second.id > first.id);
        // The first answer is stale and is ignored.
        m.viewport_done(first.id, Ok(data_for(&a, 1)));
        assert!(m.data.is_none());
        m.viewport_done(second.id, Ok(data_for(&b, 1)));
        assert!(m.data.is_some());
    }

    #[test]
    fn data_that_covers_the_view_means_no_new_request() {
        let mut m = MapState::new();
        let v = vis(30.5, 50.4, 8.0);
        m.update_view(0.0, &v);
        m.update_view(0.5, &v);
        let req = m.take_outbox().viewport.unwrap();
        m.viewport_done(req.id, Ok(data_for(&v, 3)));
        let out = m.take_outbox();
        assert!(out.hillshade.is_some(), "the relief picture is asked for once the vectors are in");
        // A small pan stays inside the 15 % margin.
        let moved = vis(30.5 + 0.01, 50.4, 8.0);
        for t in [1.0, 2.0] {
            assert_eq!(m.update_view(t, &moved), None);
        }
        assert!(m.take_outbox().viewport.is_none());
        // Zooming in a little is served by the same data too.
        assert_eq!(m.update_view(3.0, &vis(30.5, 50.4, 4.0)), None);
        assert!(m.take_outbox().viewport.is_none());
        assert_eq!(m.update_view(3.5, &vis(30.5, 50.4, 4.0)), None);
        assert!(m.take_outbox().viewport.is_none(), "8 km data is fine for a 4 km view");
        // Zooming far in asks for finer data.
        let close = vis(30.5, 50.4, 1.0);
        m.update_view(4.0, &close);
        m.update_view(4.5, &close);
        assert!(m.take_outbox().viewport.is_some());
    }

    #[test]
    fn leaving_the_street_range_cancels_the_request_in_flight() {
        let mut m = MapState::new();
        let v = vis(30.5, 50.4, 8.0);
        m.update_view(0.0, &v);
        m.update_view(0.5, &v);
        let _ = m.take_outbox();
        m.update_view(1.0, &vis(30.5, 50.4, 60.0));
        assert!(m.take_outbox().cancel_viewport);
        assert_eq!(m.load, LoadStatus::Idle);
    }

    #[test]
    fn a_failure_is_shown_and_not_retried_every_frame() {
        let mut m = MapState::new();
        let v = vis(30.5, 50.4, 8.0);
        m.update_view(0.0, &v);
        m.update_view(0.5, &v);
        let req = m.take_outbox().viewport.unwrap();
        m.viewport_progress(req.id, 3, 12, "tile 1_2 (downloaded)");
        assert!(matches!(m.load, LoadStatus::Loading { done: 3, total: 12, .. }));
        m.viewport_done(req.id, Err(ToolFailure::from_tool("no network: the server could not be reached", "connect to the internet once")));
        let LoadStatus::Failed(f) = m.load.clone() else { panic!("{:?}", m.load) };
        assert!(f.offline);
        for t in [1.0, 2.0, 3.0] {
            m.update_view(t, &v);
        }
        assert!(m.take_outbox().viewport.is_none());
        m.retry_viewport();
        m.update_view(4.0, &v);
        assert!(m.take_outbox().viewport.is_some(), "Retry asks again at once");
    }

    #[test]
    fn a_missing_tool_makes_no_requests() {
        let mut m = MapState::new();
        m.set_tool_problem(Some(ToolFailure { message: "gor-area was not found".into(), remedy: "pass --area-tool".into(), offline: false }));
        let v = vis(30.5, 50.4, 8.0);
        for t in [0.0, 1.0, 2.0] {
            assert_eq!(m.update_view(t, &v), None);
        }
        assert!(m.take_outbox().is_empty());
        m.select_default_at(50.4, 30.5);
        assert!(!m.open_confirm(), "no convert without the tool");
    }

    #[test]
    fn request_boxes_stay_inside_the_tool_limits() {
        for v in [vis(30.5, 50.4, 12.0), vis(22.05, 44.05, 12.0), vis(40.45, 52.55, 12.0), vis(30.5, 50.4, 0.5)] {
            let (b, zoom) = MapState::request_box(&v);
            assert!(b.0 >= 22.0 && b.1 >= 44.0 && b.2 <= 40.5 && b.3 <= 52.6, "{b:?}");
            assert!(b.0 < b.2 && b.1 < b.3);
            assert!(zoom <= MAX_REQUEST_KM + 1e-6, "{zoom}");
        }
    }

    #[test]
    fn the_counts_label_uses_the_loaded_data() {
        let mut m = MapState::new();
        let v = vis(30.5, 50.4, 8.0);
        m.select_default_at(50.4, 30.5);
        assert!(m.counts_label().unwrap().contains("not loaded"));
        let mut d = data_for(&v, 0);
        d.density = vec![[305_000_000, 504_000_000, 2_200]];
        d.towers = vec![[305_000_000, 504_000_000]; 110];
        m.data = Some(Arc::new(d));
        let label = m.counts_label().unwrap();
        assert!(label.starts_with("6.0 x 6.0 km - ~2,200 buildings, ~110 towers"), "{label}");
        m.field = Some(FieldRect::square(52.0, 39.0, 6.0));
        assert!(m.counts_label().unwrap().contains("zoom in"));
    }

    #[test]
    fn numeric_fields_validate_and_keep_the_old_rectangle_on_error() {
        let mut m = MapState::new();
        m.select_default_at(50.4, 30.5);
        let before = m.field;
        m.inputs.size = "40".into();
        assert!(!m.apply_inputs());
        assert!(m.errors.size.as_ref().unwrap().contains("1 to 12"));
        assert_eq!(m.field, before);
        m.inputs.size = "3".into();
        assert!(m.apply_inputs());
        assert!(m.errors.size.is_none());
        assert!((m.field.unwrap().size_km().0 - 3.0).abs() < 0.01);
        m.inputs.lat = "44.0".into();
        m.inputs.lon = "22.0".into();
        assert!(m.apply_inputs());
        assert!(m.field.unwrap().is_inside_ukraine());
        assert!(m.field_note.as_deref().unwrap().contains("inside Ukraine"));
    }

    // ---- convert flow

    fn ready() -> MapState {
        let mut m = MapState::new();
        m.known_ids = vec!["ridge-road".into(), "ukraine-fastiv-power".into()];
        m.nearest_place = Some("Vasylkiv".into());
        m.select_default_at(50.18, 30.32);
        m
    }

    #[test]
    fn suggested_names_come_from_the_nearest_place_and_the_coordinates() {
        let (id, title) = suggest_name(Some("Bila Tserkva"), 49.8, 30.12);
        assert_eq!(id, "ukraine-bila-tserkva-4980n-3012e");
        assert_eq!(title, "Bila Tserkva area (49.80 N, 30.12 E)");
        let (id, _) = suggest_name(None, 50.0, 30.0);
        assert_eq!(id, "ukraine-field-5000n-3000e");
        let (id, _) = suggest_name(Some("\u{412}\u{456}\u{43d}\u{43d}\u{438}\u{446}\u{44f}"), 49.2, 28.5);
        assert!(check_id(&id, &[]).is_none(), "{id}");
    }

    #[test]
    fn ids_and_titles_are_validated_beside_their_fields() {
        let known = vec!["ridge-road".to_owned()];
        assert!(check_id("ukraine-x-1n-2e", &known).is_none());
        assert!(check_id("", &known).is_some());
        assert!(check_id("Has Space", &known).unwrap().contains("lowercase"));
        assert!(check_id("ridge-road", &known).unwrap().contains("already exists"));
        assert!(check_id(&"a".repeat(65), &known).unwrap().contains("64"));
        assert!(check_id("-leading", &known).is_some());
        assert!(check_title("Vasylkiv area").is_none());
        assert!(check_title("   ").is_some());
        assert!(check_title(&"x".repeat(81)).unwrap().contains("80"));
        assert_eq!(unique_id("a", &["a".into(), "a-2".into()]), "a-3");
    }

    #[test]
    fn confirm_to_done_through_the_progress_lines() {
        let mut m = ready();
        assert!(m.open_confirm());
        let Convert::Confirm(form) = m.convert.clone() else { panic!() };
        assert!(form.id.starts_with("ukraine-vasylkiv-"));
        assert!(m.start_build());
        let out = m.take_outbox();
        let b = out.build.expect("the host is asked to build");
        assert_eq!(b.id, form.id);
        assert!(m.building());
        m.build_line(ProgressLine::Step { step: "plan".into(), detail: "1 tile".into(), done: 1, total: 1 });
        m.build_line(ProgressLine::Step { step: "dem".into(), detail: "tile N50E030".into(), done: 0, total: 1 });
        m.build_line(ProgressLine::Step { step: "dem".into(), detail: "tile N50E030".into(), done: 1, total: 1 });
        m.build_line(ProgressLine::Step { step: "osm-power".into(), detail: "class".into(), done: 1, total: 4 });
        let Convert::Running(run) = &m.convert else { panic!() };
        assert_eq!(run.steps.len(), 3, "one row per step");
        assert!(run.fraction() > 0.2 && run.fraction() < 0.5, "{}", run.fraction());
        m.build_line(ProgressLine::Done { detail: "x".into(), pack: Some("P/areas/x".into()), downloaded_bytes: Some(5) });
        assert_eq!(m.convert, Convert::Done { id: b.id, title: b.title, pack_dir: "P/areas/x".into() });
        m.close_convert();
        assert_eq!(m.convert, Convert::Closed);
    }

    #[test]
    fn cancel_leaves_nothing_and_offers_a_retry() {
        let mut m = ready();
        m.open_confirm();
        m.start_build();
        let _ = m.take_outbox();
        m.cancel_build();
        assert!(m.take_outbox().cancel_build);
        m.cancel_build();
        assert!(!m.take_outbox().cancel_build, "cancel is asked once");
        m.build_line(ProgressLine::Error { failed_step: "dem".into(), message: "cancelled".into(), remedy: String::new() });
        assert!(matches!(m.convert, Convert::Cancelled { .. }));
        assert!(!m.building());
        m.retry_build();
        assert!(matches!(m.convert, Convert::Confirm(_)));
        assert!(m.start_build());
    }

    #[test]
    fn an_error_shows_the_tools_message_and_remedy_and_retry_restarts() {
        let mut m = ready();
        m.open_confirm();
        m.start_build();
        let _ = m.take_outbox();
        m.build_line(ProgressLine::Error {
            failed_step: "osm-roads".into(),
            message: "all Overpass mirrors are busy".into(),
            remedy: "wait a few minutes and press Retry".into(),
        });
        let Convert::Failed { failure, failed_step, .. } = &m.convert else { panic!("{:?}", m.convert) };
        assert_eq!(failure.message, "all Overpass mirrors are busy");
        assert_eq!(failure.remedy, "wait a few minutes and press Retry");
        assert_eq!(failed_step, "osm-roads");
        // Retry goes through the confirm panel and builds again.
        assert!(m.start_build(), "Retry from the failure starts the build again");
        assert!(m.take_outbox().build.is_some());
    }

    #[test]
    fn a_process_that_dies_without_a_closing_line_is_a_failure() {
        let mut m = ready();
        m.open_confirm();
        m.start_build();
        m.build_ended_without_result("gor-area stopped unexpectedly (exit code 3)", "run gor-area by hand to see its messages");
        assert!(matches!(m.convert, Convert::Failed { .. }));
    }

    #[test]
    fn an_invalid_form_cannot_start_a_build() {
        let mut m = ready();
        m.open_confirm();
        if let Convert::Confirm(f) = &mut m.convert {
            f.id = "ridge-road".into();
        }
        assert!(!m.start_build());
        assert!(m.take_outbox().build.is_none());
        if let Convert::Confirm(f) = &mut m.convert {
            f.id = "my-field".into();
            f.title = String::new();
        }
        assert!(!m.start_build());
        if let Convert::Confirm(f) = &mut m.convert {
            f.title = "My field".into();
        }
        assert!(m.start_build());
    }

    #[test]
    fn the_estimate_counts_elevation_tiles() {
        let one = FieldRect::square(50.5, 30.5, 6.0);
        assert_eq!(dem_tiles(&one), 1);
        assert!(download_estimate(&one).contains("1 elevation tile "));
        let corner = FieldRect::square(50.0, 30.0, 6.0);
        assert_eq!(dem_tiles(&corner), 4);
        assert!(download_estimate(&corner).contains("4 elevation tiles"));
    }

    #[test]
    fn grouping_digits() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(2200), "2,200");
        assert_eq!(group(1_234_567), "1,234,567");
    }
}

impl MapState {
    /// Ask the host for the cache size (also done once when the atlas opens).
    pub fn request_cache_status(&mut self) {
        self.outbox.cache_status = true;
    }

    /// "Clear map cache" button.
    pub fn request_clear_cache(&mut self) {
        self.outbox.clear_cache = true;
    }

    /// The tool's answer to `cache status` / `cache clear`.
    pub fn cache_result(&mut self, r: Result<(u64, u64), ToolFailure>, note: Option<&str>) {
        match r {
            Ok((size_bytes, limit_mb)) => {
                self.cache = CacheInfo { size_bytes, limit_mb, note: note.map(str::to_owned), known: true };
            }
            Err(f) => self.cache.note = Some(format!("{} {}", f.message, f.remedy).trim().to_owned()),
        }
    }
}

/// `"312 MB"` / `"1.4 GB"`.
pub fn mb_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn cache_requests_and_results() {
        let mut m = MapState::new();
        m.request_cache_status();
        m.request_clear_cache();
        let o = m.take_outbox();
        assert!(o.cache_status && o.clear_cache);
        m.cache_result(Ok((312 * 1_048_576, 2048)), None);
        assert!(m.cache.known && m.cache.limit_mb == 2048);
        assert_eq!(mb_text(m.cache.size_bytes), "312 MB");
        assert_eq!(mb_text(1_503_238_554), "1.4 GB");
        m.cache_result(Err(ToolFailure::from_tool("x", "y")), None);
        assert_eq!(m.cache.note.as_deref(), Some("x y"));
    }
}
