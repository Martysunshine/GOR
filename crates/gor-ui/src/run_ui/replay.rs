//! Replay: the scrubber and the timeline strip over the **recorded** run.
//!
//! The scrubber (slider 0..=final tick, Play/Pause, step by one tick, previous/next event) emits
//! [`RunAction::SeekTick`] / [`RunAction::SetReplay`]; the host moves its [`ReplayCursor`] and the
//! screens read `recording[cursor]`, so the canvas shows exactly what the user saw.
//!
//! Above the slider the **timeline strip** shows, on one tick axis:
//!
//! * the scheduled outages `[start, end)` as shaded bands,
//! * per vehicle, in two rows: what happened to each observation on board (a **dot** for a
//!   capture that was sent at once, a **hollow circle** for one held on board, a **cross** for one
//!   lost to a full buffer) and when each reached the dashboard (a **check mark** at the delivery
//!   tick),
//! * per vehicle, a thin bar coloured by mode (paused, blocked and exhausted stand out).
//!
//! Hovering shows a tooltip for the tick under the pointer; clicking or dragging seeks.

use super::RunAction;
use super::palette;
use super::run_view::{RunView, mm_ss};
use crate::format;
use crate::theme;
use egui::{Align2, Button, FontId, Pos2, Rect, RichText, Sense, Slider, Stroke, Ui, pos2, vec2};
use gor_analysis::Interval;
use gor_core::event::EventKind;
use gor_core::snapshot::VehicleMode;
use gor_sim::TimedEventKind;

/// The host's replay cursor: which recorded tick is shown and whether it advances by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayCursor {
    pub tick: u64,
    pub playing: bool,
}

impl ReplayCursor {
    /// Apply the cursor part of an action. Returns whether the action was one of them.
    pub fn apply(&mut self, action: &RunAction, final_tick: u64) -> bool {
        match action {
            RunAction::SeekTick(t) => {
                self.tick = (*t).min(final_tick);
                true
            }
            RunAction::SetReplay(on) => {
                self.playing = *on;
                true
            }
            _ => false,
        }
    }

    /// Advance by `ticks_per_frame` while playing; stops at the last tick.
    pub fn advance(&mut self, ticks_per_frame: u32, final_tick: u64) {
        if !self.playing {
            return;
        }
        self.tick = self.tick.saturating_add(u64::from(ticks_per_frame)).min(final_tick);
        if self.tick >= final_tick {
            self.playing = false;
        }
    }
}

/// What a marker on a vehicle's lane means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerKind {
    /// Captured and sent at once (dot).
    Captured,
    /// Captured and held on board because the service was unavailable (hollow circle).
    Queued,
    /// Captured and lost: the buffer was full (cross).
    Lost,
    /// Reached the dashboard (check mark), at its delivery tick.
    Delivered,
}

/// One marker on a lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub tick: u64,
    pub kind: MarkerKind,
    pub observation: String,
    /// The capture tick (equal to `tick` except for a flushed delivery).
    pub capture_tick: u64,
}

/// A run of consecutive ticks in one mode (`end_tick` inclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeSegment {
    pub start_tick: u64,
    pub end_tick: u64,
    pub mode: VehicleMode,
}

/// One vehicle's lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    pub vehicle: String,
    /// Capture-time markers (dot, hollow circle, cross), in tick order.
    pub captures: Vec<Marker>,
    /// Delivery markers (check marks), in tick order.
    pub deliveries: Vec<Marker>,
    pub modes: Vec<ModeSegment>,
}

/// Everything the strip draws, derived from the recorded run only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineModel {
    pub final_tick: u64,
    pub tick_ms: u32,
    /// The scheduled outages, merged and clipped to the run: `[start, end)`.
    pub outages: Vec<Interval>,
    pub lanes: Vec<Lane>,
}

/// Build the timeline model of a run.
pub fn timeline_model(run: &RunView<'_>) -> TimelineModel {
    let final_tick = run.final_tick();
    let mut raw: Vec<Interval> = run
        .manifest
        .events
        .iter()
        .filter(|e| e.kind == TimedEventKind::TelemetryOutage)
        .map(|e| Interval { start_tick: e.start_tick, end_tick: e.end_tick.min(final_tick) })
        .filter(|i| i.start_tick < i.end_tick)
        .collect();
    raw.sort();
    let mut outages: Vec<Interval> = Vec::new();
    for i in raw {
        match outages.last_mut() {
            Some(last) if i.start_tick <= last.end_tick => last.end_tick = last.end_tick.max(i.end_tick),
            _ => outages.push(i),
        }
    }

    let mut lanes = Vec::new();
    for a in &run.manifest.vehicles {
        let id = a.vehicle_id.as_str();
        let mut captures: Vec<Marker> = Vec::new();
        let mut deliveries: Vec<Marker> = Vec::new();
        for e in run.events.iter().filter(|e| e.entity == id) {
            let Some(obs) = e.observation_id.as_ref().map(ToString::to_string) else { continue };
            match e.kind {
                EventKind::ObservationCaptured => {
                    captures.push(Marker { tick: e.tick, kind: MarkerKind::Captured, observation: obs, capture_tick: e.tick });
                }
                EventKind::ObservationQueued => {
                    if let Some(m) = captures.iter_mut().rev().find(|m| m.observation == obs) {
                        m.kind = MarkerKind::Queued;
                    }
                }
                EventKind::ObservationOverflow => {
                    if let Some(m) = captures.iter_mut().rev().find(|m| m.observation == obs) {
                        m.kind = MarkerKind::Lost;
                    }
                }
                EventKind::ObservationDelivered => {
                    let capture_tick = e.capture_tick.unwrap_or(e.tick);
                    deliveries.push(Marker {
                        tick: e.delivery_tick.unwrap_or(e.tick),
                        kind: MarkerKind::Delivered,
                        observation: obs,
                        capture_tick,
                    });
                }
                _ => {}
            }
        }
        let mut modes: Vec<ModeSegment> = Vec::new();
        for s in run.recording {
            let Some(v) = s.vehicles.iter().find(|v| v.id == a.vehicle_id) else { continue };
            match modes.last_mut() {
                Some(seg) if seg.mode == v.mode && seg.end_tick + 1 == s.tick => seg.end_tick = s.tick,
                _ => modes.push(ModeSegment { start_tick: s.tick, end_tick: s.tick, mode: v.mode }),
            }
        }
        lanes.push(Lane { vehicle: id.to_string(), captures, deliveries, modes });
    }
    TimelineModel { final_tick, tick_ms: run.tick_ms(), outages, lanes }
}

/// Width of the vehicle-name gutter left of the plot.
pub const GUTTER: f32 = 100.0;
/// Height of the tick axis row.
pub const AXIS_HEIGHT: f32 = 18.0;
/// Tallest a vehicle lane is (capture row, delivery row, mode bar).
pub const LANE_HEIGHT: f32 = 40.0;
/// Shortest a lane gets when there are many vehicles.
pub const MIN_LANE_HEIGHT: f32 = 26.0;
/// The lanes together aim for at most this height before they compress.
const LANES_BUDGET: f32 = 180.0;

/// The height of one lane when `lanes` of them share the strip.
pub fn lane_height(lanes: usize) -> f32 {
    (LANES_BUDGET / lanes.max(1) as f32).clamp(MIN_LANE_HEIGHT, LANE_HEIGHT)
}

/// The strip's height for a number of lanes.
pub fn strip_height(lanes: usize) -> f32 {
    AXIS_HEIGHT + lanes as f32 * lane_height(lanes) + 6.0
}

/// The plotting area of a strip (right of the gutter, with a margin for the last tick).
pub fn plot_rect(strip: Rect) -> Rect {
    Rect::from_min_max(pos2(strip.min.x + GUTTER, strip.min.y), pos2((strip.max.x - 10.0).max(strip.min.x + GUTTER + 1.0), strip.max.y))
}

/// Screen x of a tick.
pub fn tick_to_x(plot: Rect, tick: u64, final_tick: u64) -> f32 {
    if final_tick == 0 {
        return plot.min.x;
    }
    plot.min.x + (tick.min(final_tick) as f64 / final_tick as f64) as f32 * plot.width()
}

/// The tick nearest to a screen x.
pub fn x_to_tick(plot: Rect, x: f32, final_tick: u64) -> u64 {
    if final_tick == 0 || plot.width() <= 0.0 {
        return 0;
    }
    let f = f64::from(((x - plot.min.x) / plot.width()).clamp(0.0, 1.0));
    (f * final_tick as f64).round() as u64
}

/// Whether `tick` lies in a shaded outage.
pub fn in_outage(model: &TimelineModel, tick: u64) -> bool {
    model.outages.iter().any(|i| i.contains(tick))
}

/// The tooltip for a tick: time, service state, each vehicle's mode and the observations that
/// were captured or delivered at exactly that tick.
pub fn timeline_tooltip(run: &RunView<'_>, model: &TimelineModel, tick: u64) -> String {
    let mut lines = vec![format!("Tick {tick} ({})", mm_ss(tick, model.tick_ms))];
    let service = run.recording.get(tick as usize).map(|s| s.service_available);
    lines.push(match service {
        Some(false) => "Telemetry service: unavailable".to_string(),
        Some(true) => "Telemetry service: available".to_string(),
        None => "Not recorded yet".to_string(),
    });
    if in_outage(model, tick) {
        lines.push("Scheduled outage [start, end) in effect".to_string());
    }
    for lane in &model.lanes {
        if let Some(seg) = lane.modes.iter().find(|m| m.start_tick <= tick && tick <= m.end_tick) {
            lines.push(format!("{}: {}", lane.vehicle, seg.mode.label()));
        }
        for m in lane.captures.iter().filter(|m| m.tick == tick) {
            let what = match m.kind {
                MarkerKind::Captured => "captured and sent",
                MarkerKind::Queued => "captured, held on board",
                MarkerKind::Lost => "captured, lost (buffer full)",
                MarkerKind::Delivered => "delivered",
            };
            lines.push(format!("  {} {what}", m.observation));
        }
        for m in lane.deliveries.iter().filter(|m| m.tick == tick) {
            lines.push(format!("  {} delivered (captured at tick {})", m.observation, m.capture_tick));
        }
    }
    lines.join("\n")
}

/// One line per vehicle at the cursor: its position exactly as recorded
/// (`drone-1: x 154.000 m y 100.000 m z 100.000 m`).
pub fn vehicle_readouts(run: &RunView<'_>) -> Vec<String> {
    let Some(s) = run.snapshot() else { return Vec::new() };
    s.vehicles
        .iter()
        .map(|v| {
            let [x, y, z] = format::position_lines(v.pos);
            format!("{}: {x} {y} {z}", v.id)
        })
        .collect()
}

/// One line per vehicle at the cursor: its mode (`drone-1 mode: paused_outage`).
pub fn vehicle_mode_lines(run: &RunView<'_>) -> Vec<String> {
    let Some(s) = run.snapshot() else { return Vec::new() };
    s.vehicles.iter().map(|v| format!("{} mode: {}", v.id, v.mode.key())).collect()
}

/// The scenario revision and the pinned profile versions, shown beside the timeline.
pub fn run_input_lines(run: &RunView<'_>) -> Vec<String> {
    let plan = &run.manifest.plan;
    let revision = match &plan.exercise.revision_id {
        None => "Baseline".to_string(),
        Some(id) => format!("Revision {id}"),
    };
    let mut lines =
        vec![format!("Scenario: {} - {revision} (base {})", plan.exercise.exercise_id, format::short_hash(&plan.exercise.base_hash))];
    let profiles: Vec<String> = plan
        .vehicles
        .iter()
        .map(|v| format!("{}: {} ({})", v.vehicle_id, v.profile_id, v.profile_hash.get(..12).unwrap_or(&v.profile_hash)))
        .collect();
    if !profiles.is_empty() {
        lines.push(format!("Profile versions: {}", profiles.join("; ")));
    }
    lines.push(format!(
        "Weather {} - seed {} - tick {} ms - model {}",
        plan.weather.key(),
        plan.seed,
        plan.tick_ms,
        run.manifest.model_version
    ));
    lines
}

/// Cached strip model. Not canonical.
#[derive(Clone, Debug, Default)]
pub struct ReplayState {
    cache: Option<(CacheKey, TimelineModel)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CacheKey {
    plan_id: String,
    world_hash: String,
    states: usize,
    events: usize,
}

impl ReplayState {
    /// The model of `run`, rebuilt only when the run grew or changed.
    pub fn model(&mut self, run: &RunView<'_>) -> &TimelineModel {
        let key = CacheKey {
            plan_id: run.manifest.plan.plan_id.to_string(),
            world_hash: run.manifest.world_hash.clone(),
            states: run.recording.len(),
            events: run.events.len(),
        };
        if self.cache.as_ref().is_none_or(|(k, _)| *k != key) {
            self.cache = Some((key, timeline_model(run)));
        }
        &self.cache.as_ref().expect("just set").1
    }
}

/// Accessible name of the strip.
pub const TIMELINE_LABEL: &str = "Timeline";
/// Accessible name of the scrubber.
pub const SCRUBBER_LABEL: &str = "Replay tick";

/// The replay panel: controls, scrubber, timeline strip, run inputs and vehicle readouts.
pub fn replay_panel(ui: &mut Ui, run: &RunView<'_>, state: &mut ReplayState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let final_tick = run.final_tick();
    let cursor = run.cursor();
    ui.horizontal_wrapped(|ui| {
        let (label, on) = if run.replaying { ("Pause replay", false) } else { ("Play replay", true) };
        if ui.add_enabled(final_tick > 0, Button::new(label)).clicked() {
            if on && cursor >= final_tick {
                actions.push(RunAction::SeekTick(0));
            }
            actions.push(RunAction::SetReplay(on));
        }
        let ticks = run.event_ticks();
        let previous = ticks.iter().rev().find(|t| **t < cursor).copied();
        let next = ticks.iter().find(|t| **t > cursor).copied();
        if ui.add_enabled(previous.is_some(), Button::new("Previous event")).clicked()
            && let Some(t) = previous
        {
            actions.push(RunAction::SeekTick(t));
        }
        if ui.add_enabled(cursor > 0, Button::new("-1")).accessible_name("Step back 1 tick").clicked() {
            actions.push(RunAction::SeekTick(cursor - 1));
        }
        let mut t = cursor;
        ui.spacing_mut().slider_width = (ui.available_width() - 420.0).clamp(120.0, 700.0);
        let slider = Slider::new(&mut t, 0..=final_tick).text(SCRUBBER_LABEL).show_value(false);
        let r = ui.add_enabled(final_tick > 0, slider);
        if r.changed() && t != cursor {
            actions.push(RunAction::SeekTick(t));
        }
        if ui.add_enabled(cursor < final_tick, Button::new("+1")).accessible_name("Step forward 1 tick").clicked() {
            actions.push(RunAction::SeekTick(cursor + 1));
        }
        if ui.add_enabled(next.is_some(), Button::new("Next event")).clicked()
            && let Some(t) = next
        {
            actions.push(RunAction::SeekTick(t));
        }
        ui.label(RichText::new(format!("Replay tick {cursor} / {final_tick} ({})", mm_ss(cursor, run.tick_ms()))).monospace());
    });

    let model = state.model(run).clone();
    actions.extend(strip(ui, run, &model));

    for line in run_input_lines(run) {
        ui.label(RichText::new(line).small().color(theme::TEXT_WEAK));
    }
    ui.horizontal_wrapped(|ui| {
        for (position, mode) in vehicle_readouts(run).into_iter().zip(vehicle_mode_lines(run)) {
            ui.label(RichText::new(position).monospace());
            ui.label(RichText::new(mode).small().color(theme::TEXT_WEAK));
            ui.add_space(12.0);
        }
    });
    actions
}

fn nice_step(final_tick: u64, width: f32) -> u64 {
    let max_labels = (width / 70.0).max(2.0) as u64;
    [1u64, 2, 5, 10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000, 1_000_000]
        .into_iter()
        .find(|s| final_tick / s <= max_labels)
        .unwrap_or(1_000_000)
}

fn strip(ui: &mut Ui, run: &RunView<'_>, model: &TimelineModel) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let size = vec2(ui.available_width().max(GUTTER + 40.0), strip_height(model.lanes.len()));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let response = response.accessible_name(TIMELINE_LABEL);
    let plot = plot_rect(rect);
    let final_tick = model.final_tick;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, palette::STRIP_BG);

    // Outages: shaded from the start tick up to (not including) the end tick.
    for i in &model.outages {
        let band = Rect::from_min_max(
            pos2(tick_to_x(plot, i.start_tick, final_tick), plot.min.y),
            pos2(tick_to_x(plot, i.end_tick, final_tick), plot.max.y),
        );
        painter.rect_filled(band, 0.0, palette::OUTAGE_SHADE);
        painter.line_segment([band.left_top(), band.left_bottom()], Stroke::new(1.0, palette::OUTAGE_EDGE));
        painter.line_segment([band.right_top(), band.right_bottom()], Stroke::new(1.0, palette::OUTAGE_EDGE));
    }

    // Tick axis.
    let step = nice_step(final_tick, plot.width());
    let mut t = 0u64;
    while t <= final_tick {
        let x = tick_to_x(plot, t, final_tick);
        painter
            .line_segment([pos2(x, rect.min.y + AXIS_HEIGHT - 4.0), pos2(x, rect.min.y + AXIS_HEIGHT)], Stroke::new(1.0, theme::TEXT_WEAK));
        painter.text(pos2(x, rect.min.y + 1.0), Align2::CENTER_TOP, t.to_string(), FontId::proportional(10.0), theme::TEXT_WEAK);
        t += step;
    }

    // Lanes.
    let lane_h = lane_height(model.lanes.len());
    for (n, lane) in model.lanes.iter().enumerate() {
        let top = rect.min.y + AXIS_HEIGHT + n as f32 * lane_h;
        let (capture_y, delivery_y, mode_y) = (top + 0.22 * lane_h, top + 0.6 * lane_h, top + 0.86 * lane_h);
        painter.text(
            pos2(rect.min.x + 6.0, capture_y),
            Align2::LEFT_CENTER,
            lane.vehicle.as_str(),
            FontId::proportional(11.0),
            theme::TEXT,
        );
        painter.text(
            pos2(rect.min.x + 6.0, delivery_y),
            Align2::LEFT_CENTER,
            "sent / delivered",
            FontId::proportional(9.0),
            theme::TEXT_WEAK,
        );
        for seg in &lane.modes {
            let x0 = tick_to_x(plot, seg.start_tick, final_tick);
            let x1 = tick_to_x(plot, (seg.end_tick + 1).min(final_tick), final_tick).max(x0 + 1.0);
            let notable = palette::is_notable_mode(seg.mode);
            let h = if notable { 5.0 } else { 2.0 };
            painter.rect_filled(Rect::from_min_max(pos2(x0, mode_y), pos2(x1, mode_y + h)), 0.0, palette::mode_color(seg.mode));
        }
        for m in &lane.captures {
            draw_marker(&painter, pos2(tick_to_x(plot, m.tick, final_tick), capture_y), m.kind);
        }
        for m in &lane.deliveries {
            draw_marker(&painter, pos2(tick_to_x(plot, m.tick, final_tick), delivery_y), m.kind);
        }
    }

    // The replay cursor.
    let cx = tick_to_x(plot, run.cursor(), final_tick);
    painter.line_segment([pos2(cx, rect.min.y), pos2(cx, rect.max.y)], Stroke::new(1.5, palette::CURSOR));

    // Tooltip and seeking.
    if let Some(p) = response.hover_pos()
        && plot.expand2(vec2(4.0, 0.0)).contains(p)
    {
        let tick = x_to_tick(plot, p.x, final_tick);
        response.clone().on_hover_text_at_pointer(timeline_tooltip(run, model, tick));
    }
    if (response.clicked() || response.dragged())
        && let Some(p) = response.interact_pointer_pos()
    {
        let tick = x_to_tick(plot, p.x, final_tick);
        if tick != run.cursor() {
            actions.push(RunAction::SeekTick(tick));
        }
    }
    actions
}

fn draw_marker(painter: &egui::Painter, at: Pos2, kind: MarkerKind) {
    match kind {
        MarkerKind::Captured => {
            painter.circle_filled(at, 3.0, palette::MARK_CAPTURED);
        }
        MarkerKind::Queued => {
            painter.circle_stroke(at, 3.5, Stroke::new(1.6, palette::MARK_QUEUED));
        }
        MarkerKind::Lost => {
            let s = Stroke::new(1.8, palette::MARK_LOST);
            painter.line_segment([at + vec2(-3.5, -3.5), at + vec2(3.5, 3.5)], s);
            painter.line_segment([at + vec2(-3.5, 3.5), at + vec2(3.5, -3.5)], s);
        }
        MarkerKind::Delivered => {
            let s = Stroke::new(1.8, palette::MARK_DELIVERED);
            painter.line(vec![at + vec2(-3.5, 0.0), at + vec2(-1.0, 3.0), at + vec2(4.0, -3.5)], s);
        }
    }
}
