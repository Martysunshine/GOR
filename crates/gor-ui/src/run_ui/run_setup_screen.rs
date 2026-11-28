//! The run-setup screen: build a [`RunPlan`] interactively beside the 2D map.
//!
//! ```text
//! +----------------------------------------------------------------------------+
//! | Run setup   Ridge Road   Baseline                                          |
//! | Indicative simulation ...                                          banner  |
//! +-----------------------------------+----------------------------------------+
//! | Plan, Vehicles (profile, departure,|                                        |
//! |  authored path or custom waypoints |   the 2D canvas with the waypoint     |
//! |  or route + stops), Telemetry      |   overlay (click to place, drag to    |
//! |  outages [start, end), Weather,    |   move)                               |
//! |  Seed, Duration, Tick length, Run  |                                        |
//! +-----------------------------------+----------------------------------------+
//! ```
//!
//! Every problem is shown **beside the field it is about**: the ones found while parsing the form
//! ([`RunSetupState::build_plan`]) and the `PlanError`s the host got back from
//! `RunManifest::compile` ([`SetupContext::plan_errors`]), both by their field path
//! (`vehicles[1].task.stops[2]` is the third checked stop of the second vehicle).
//! **Run** emits [`RunAction::CompilePlan`] only when the form parses.

use super::RunAction;
use super::plan_draft::{
    AirSource, ErrorSet, GroundCheck, HALF_OPEN_NOTE, RAIN_EFFECT_TEXT, RunSetupState, VehicleDraft, WaypointDraft, duration_hint, outage_event_id,
};
use super::profiles_screen::{runnable_versions, version_label};
use super::run_overlay::run_canvas_overlay;
use super::widgets::{combo, combo_row_named, error_cell, note, text_row, text_row_named};
use crate::banner::world_banner;
use crate::canvas2d::canvas_2d;
use crate::exercise_screen::revision_label;
use crate::format;
use crate::relief::ReliefCache;
use crate::theme;
use crate::view::ViewState;
use egui::{Button, CentralPanel, Grid, Panel, Rangef, RichText, ScrollArea, TextEdit, Ui};
use gor_core::ids::{AirPathId, RouteId, StopId, VehicleId};
use gor_core::snapshot::{MotionKind, WorldSnapshot};
use gor_core::units::format_decimal;
use gor_core::world::World;
use gor_profiles::{ProfileDraft, ProfileRegistry};
use gor_sim::{PlanError, Weather};

/// What the host gives the setup screen each frame (read-only).
#[derive(Clone, Copy, Debug)]
pub struct SetupContext<'a> {
    pub world: &'a World,
    pub registry: &'a ProfileRegistry,
    /// Stored drafts; none of them can be assigned (only stored versions run).
    pub drafts: &'a [(String, ProfileDraft)],
    /// What `RunManifest::compile` returned for the last `CompilePlan`.
    pub plan_errors: &'a [PlanError],
}

/// A snapshot with no vehicles, for drawing the map without a run. View only, never hashed.
fn empty_snapshot(world: &World) -> WorldSnapshot {
    WorldSnapshot {
        exercise: world.exercise.clone(),
        world_hash: String::new(),
        tick: 0,
        tick_ms: 1_000,
        service_available: true,
        vehicles: Vec::new(),
    }
}

/// The run-setup screen. See the module documentation.
pub fn run_setup_screen(
    ui: &mut Ui,
    ctx: &SetupContext<'_>,
    state: &mut RunSetupState,
    view: &mut ViewState,
    relief: &mut ReliefCache,
) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let world = ctx.world;
    Panel::top("gor.setup.top").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading("Run setup");
            ui.label(RichText::new(world.title.as_str()).strong());
            ui.label(RichText::new(revision_label(world)).color(theme::ACCENT).strong());
        });
    });
    Panel::top("gor.setup.banner").show(ui, |ui| {
        world_banner(ui, world);
    });
    Panel::left("gor.setup.form").default_size(640.0).size_range(Rangef::new(420.0, 900.0)).show(ui, |ui| {
        actions.extend(form(ui, ctx, state));
    });
    CentralPanel::no_frame().show(ui, |ui| {
        let snapshot = empty_snapshot(world);
        for a in canvas_2d(ui, world, &snapshot, view, relief) {
            view.apply(&a);
        }
        if let Some(rect) = view.canvas_rect {
            actions.extend(run_canvas_overlay(ui, world, rect, view, state));
        }
    });
    if !actions.is_empty() {
        ui.ctx().request_repaint();
    }
    actions
}

fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).heading());
}

/// The form: the Run bar stays at the bottom of the column, the fields scroll above it.
fn form(ui: &mut Ui, ctx: &SetupContext<'_>, state: &mut RunSetupState) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let local = state.build_plan(ctx.world, ctx.registry).err().unwrap_or_default();
    let errors = ErrorSet::new(&local, ctx.plan_errors);
    let before = state.clone();
    Panel::bottom("gor.setup.runbar").show(ui, |ui| actions.extend(run_bar(ui, ctx, state, &local)));
    ScrollArea::vertical().id_salt("gor.setup.form.scroll").auto_shrink([false, false]).show(ui, |ui| {
        body(ui, ctx, state, &errors);
        let rest = errors.unclaimed();
        if !rest.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("Other problems").strong().color(theme::ERROR));
            for e in rest {
                ui.label(RichText::new(format!("{}: {}", e.field, e.message)).small().color(theme::ERROR));
            }
        }
    });
    if *state != before {
        actions.insert(0, RunAction::PlanEdited);
    }
    actions
}

fn run_bar(ui: &mut Ui, ctx: &SetupContext<'_>, state: &RunSetupState, local: &[PlanError]) -> Vec<RunAction> {
    let mut actions = Vec::new();
    let can_run = local.is_empty();
    ui.horizontal(|ui| {
        let run = ui
            .add_enabled(can_run, Button::new("Run").min_size(egui::vec2(96.0, 28.0)))
            .on_disabled_hover_text("Fix the problems marked in red first.");
        if run.clicked()
            && let Ok(plan) = state.build_plan(ctx.world, ctx.registry)
        {
            actions.push(RunAction::CompilePlan(plan));
        }
        if !can_run {
            ui.label(
                RichText::new(format!("Cannot run yet: {} problem{} to fix.", local.len(), if local.len() == 1 { "" } else { "s" }))
                    .color(theme::WARN),
            );
        }
    });
    actions
}

fn body(ui: &mut Ui, ctx: &SetupContext<'_>, state: &mut RunSetupState, errors: &ErrorSet) {
    let world = ctx.world;

    // --- the plan ---
    ui.label(RichText::new(format!("Exercise: {} (base {})", world.title, format::short_hash(&world.exercise.base_hash))));
    ui.label(format!("Scenario revision: {}", revision_label(world)));
    note(ui, "The exercise and revision are fixed by what is open; reopen another revision to run on it.");
    Grid::new("gor.setup.plan").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        text_row(ui, "Run ID", &mut state.plan_id, "e.g. run-1", &errors.at("plan_id"));
        text_row(ui, "Title", &mut state.title, "what this run tests", &errors.at("title"));
    });

    // --- vehicles ---
    section(ui, "Vehicles");
    error_cell(ui, &errors.exact("vehicles"));
    if state.vehicles.is_empty() {
        ui.label(RichText::new("No vehicles yet. Add one below.").color(theme::TEXT_WEAK));
    }
    let mut remove_vehicle = None;
    {
        let RunSetupState { vehicles, placing, new_waypoint_clearance_m, .. } = &mut *state;
        for (i, v) in vehicles.iter_mut().enumerate() {
            ui.push_id(("gor.setup.vehicle", i), |ui| {
                ui.group(|ui| {
                    if vehicle_editor(ui, ctx, errors, i, v, placing) {
                        remove_vehicle = Some(i);
                    }
                });
            });
        }
        if !vehicles.is_empty() {
            Grid::new("gor.setup.height").num_columns(3).show(ui, |ui| {
                text_row(ui, "New waypoint clearance above ground (m)", new_waypoint_clearance_m, "e.g. 60", &[]);
            });
        }
    }
    if let Some(i) = remove_vehicle {
        state.vehicles.remove(i);
        state.placing = match state.placing {
            Some(p) if p == i => None,
            Some(p) if p > i => Some(p - 1),
            other => other,
        };
    }
    add_vehicle_form(ui, ctx, state);
    for note_text in draft_notes(ctx) {
        note(ui, &note_text);
    }

    // --- outages ---
    section(ui, "Telemetry outages");
    let mut remove_outage = None;
    for (k, o) in state.outages.iter_mut().enumerate() {
        ui.push_id(("gor.setup.outage", k), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(outage_event_id(k)).monospace());
                small_edit(ui, &mut o.start, 60.0, "start", &format!("Outage {} start tick", k + 1));
                small_edit(ui, &mut o.end, 60.0, "end", &format!("Outage {} end tick", k + 1));
                if let (Ok(s), Ok(e)) = (o.start.trim().parse::<u64>(), o.end.trim().parse::<u64>()) {
                    ui.label(RichText::new(format!("[{s}, {e})")).monospace());
                }
                if ui.small_button("Remove").accessible_name(format!("Remove outage {}", k + 1)).clicked() {
                    remove_outage = Some(k);
                }
                let base = format!("events[{k}]");
                let mut msgs = errors.at(&format!("{base}.start_tick"));
                msgs.extend(errors.at(&format!("{base}.end_tick")));
                msgs.extend(errors.exact(&base));
                msgs.extend(errors.at(&format!("{base}.id")));
                error_cell(ui, &msgs);
            });
        });
    }
    if let Some(k) = remove_outage {
        state.outages.remove(k);
    }
    if ui.button("Schedule telemetry outage").clicked() {
        state.add_outage();
    }
    note(ui, HALF_OPEN_NOTE);

    // --- weather, seed, duration ---
    section(ui, "Weather and timing");
    ui.horizontal(|ui| {
        ui.label("Weather");
        for w in Weather::ALL {
            let name = match w {
                Weather::Clear => "Clear",
                Weather::Rain => "Rain",
            };
            if ui.add(Button::selectable(state.weather == w, name)).accessible_name(format!("Weather: {name}")).clicked() {
                state.weather = w;
            }
        }
    });
    match state.weather {
        Weather::Clear => note(ui, "Clear: no effect on inspections."),
        Weather::Rain => {
            ui.label(RichText::new(format!("Rain (fictional): {RAIN_EFFECT_TEXT}")).small().color(theme::WARN));
        }
    }
    Grid::new("gor.setup.timing").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        text_row(ui, "Seed", &mut state.seed, "e.g. 1", &errors.at("seed"));
        let hint = duration_hint(&state.duration, &state.tick_ms);
        let mut msgs = errors.at("duration_ticks");
        if let Some(h) = hint {
            msgs.insert(0, h);
        }
        // The hint is information, not an error: draw it in the third cell in the normal colour.
        let l = ui.label("Duration (ticks)");
        ui.add(TextEdit::singleline(&mut state.duration).desired_width(super::widgets::FIELD_WIDTH))
            .labelled_by(l.id)
            .accessible_name("Duration (ticks)");
        ui.vertical(|ui| {
            for m in &msgs {
                let is_hint = m.starts_with("= ");
                let t = RichText::new(m.as_str()).small();
                ui.label(if is_hint { t.color(theme::TEXT_WEAK) } else { t.color(theme::ERROR) });
            }
        });
        ui.end_row();
        text_row(ui, "Tick length (ms)", &mut state.tick_ms, "e.g. 1000", &errors.at("tick_ms"));
    });
}

/// A small text field with an accessible name; returns whether it changed.
fn small_edit(ui: &mut Ui, text: &mut String, width: f32, hint: &str, name: &str) -> bool {
    ui.add(TextEdit::singleline(text).desired_width(width).hint_text(hint)).accessible_name(name).changed()
}

fn draft_notes(ctx: &SetupContext<'_>) -> Vec<String> {
    let unknown = ctx.drafts.iter().filter(|(_, d)| d.is_unknown()).count();
    let n = ctx.drafts.len();
    if n == 0 {
        return Vec::new();
    }
    let mut notes =
        vec![format!("{n} saved draft{} not offered: only stored profile versions can run.", if n == 1 { " is" } else { "s are" })];
    if unknown > 0 {
        notes.push(format!(
            "{unknown} of them {} 'unknown' characteristics and cannot run until filled in.",
            if unknown == 1 { "has" } else { "have" }
        ));
    }
    notes
}

fn add_vehicle_form(ui: &mut Ui, ctx: &SetupContext<'_>, state: &mut RunSetupState) {
    ui.add_space(4.0);
    ui.label(RichText::new("New vehicle").strong());
    let id_problem = if state.add_id.trim().is_empty() {
        Some("enter a vehicle ID".to_string())
    } else if let Err(e) = VehicleId::new(state.add_id.trim()) {
        Some(e.to_string())
    } else if state.vehicles.iter().any(|v| v.id.trim() == state.add_id.trim()) {
        Some("a vehicle with this ID is already in the run".to_string())
    } else {
        None
    };
    let mut chosen = None;
    Grid::new("gor.setup.add").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        let shown_problem = if state.add_id.trim().is_empty() { Vec::new() } else { id_problem.iter().cloned().collect() };
        text_row(ui, "New vehicle ID", &mut state.add_id, "e.g. drone-1", &shown_problem);
        text_row(ui, "New vehicle name", &mut state.add_name, "e.g. Ridge camera", &[]);
        let options: Vec<(MotionKind, String)> = MotionKind::ALL.iter().map(|m| (*m, m.label().to_string())).collect();
        chosen = combo_row_named(
            ui,
            "gor.setup.add.motion",
            "New vehicle motion",
            "New vehicle motion",
            state.add_motion.label(),
            Some(&state.add_motion),
            &options,
            &[],
        );
    });
    if let Some(m) = chosen {
        state.add_motion = m;
    }
    let ok = id_problem.is_none() && !state.add_name.trim().is_empty();
    if ui.add_enabled(ok, Button::new("Add vehicle")).on_disabled_hover_text("Give the vehicle a valid ID and a name.").clicked() {
        state.add_vehicle(ctx.world);
    }
}

fn km_text(um: i64) -> String {
    format_decimal(um / 1_000_000, 3, 0)
}

/// Draw one vehicle. Returns `true` when "Remove vehicle" was clicked.
fn vehicle_editor(
    ui: &mut Ui,
    ctx: &SetupContext<'_>,
    errors: &ErrorSet,
    i: usize,
    v: &mut VehicleDraft,
    placing: &mut Option<usize>,
) -> bool {
    let vn = i + 1;
    let base = format!("vehicles[{i}]");
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Vehicle {vn}: {}", v.id)).strong());
        ui.label(RichText::new(v.motion.label()).small().color(theme::TEXT_WEAK));
        if ui.small_button("Remove vehicle").accessible_name(format!("Remove vehicle {vn}")).clicked() {
            remove = true;
        }
    });

    // The profile combo offers stored, valid versions of the right motion; nothing else.
    let versions = runnable_versions(ctx.registry, Some(v.motion));
    let options: Vec<(String, String)> =
        versions.iter().map(|(r, _)| (r.hash.clone(), version_label(&r.profile_id, r.version, &r.hash))).collect();
    let shown = v
        .profile_hash
        .as_ref()
        .map(|h| match ctx.registry.get_by_hash(h) {
            Some(pv) => version_label(&pv.profile.profile_id, pv.version, h),
            None => format!("unknown version {}", h.get(..8).unwrap_or(h)),
        })
        .unwrap_or_else(|| "(assign a profile version)".to_string());
    let mut profile_errors = errors.at(&format!("{base}.profile_hash"));
    profile_errors.extend(errors.at(&format!("{base}.profile_id")));
    let mut chosen_profile = None;
    Grid::new("gor.setup.vehicle.grid").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        text_row_named(ui, "Vehicle ID", &format!("Vehicle {vn} ID"), &mut v.id, "e.g. drone-1", &errors.at(&format!("{base}.vehicle_id")));
        text_row_named(ui, "Name", &format!("Vehicle {vn} name"), &mut v.name, "display name", &errors.at(&format!("{base}.name")));
        chosen_profile = combo_row_named(
            ui,
            "gor.setup.profile",
            "Assign profile",
            &format!("Vehicle {vn} profile"),
            &shown,
            v.profile_hash.as_ref(),
            &options,
            &profile_errors,
        );
        text_row_named(
            ui,
            "Departure tick",
            &format!("Vehicle {vn} departure tick"),
            &mut v.depart,
            "0 = at the start",
            &errors.at(&format!("{base}.depart_tick")),
        );
    });
    if let Some(h) = chosen_profile {
        v.profile_hash = Some(h);
    }
    if options.is_empty() {
        ui.label(
            RichText::new(format!("No stored {} profile can run yet. Save a valid version on the profiles screen.", v.motion.key()))
                .small()
                .color(theme::WARN),
        );
    }
    // Only the first 'task' message is attached here; the children below claim their own.
    let task_errors = errors.exact(&format!("{base}.task"));
    error_cell(ui, &task_errors);

    match v.motion {
        MotionKind::AerialWaypoints => aerial_editor(ui, ctx, errors, i, v, placing),
        MotionKind::GroundRoad => ground_editor(ui, ctx, errors, i, v),
    }
    remove
}

fn aerial_editor(ui: &mut Ui, ctx: &SetupContext<'_>, errors: &ErrorSet, i: usize, v: &mut VehicleDraft, placing: &mut Option<usize>) {
    let vn = i + 1;
    let base = format!("vehicles[{i}].task");
    ui.horizontal(|ui| {
        ui.label("Path");
        for (source, name, access) in [
            (AirSource::Authored, "Authored air path", format!("Vehicle {vn}: authored air path")),
            (AirSource::Custom, "Custom waypoints", format!("Vehicle {vn}: custom waypoints")),
        ] {
            if ui.add(Button::selectable(v.aerial.source == source, name)).accessible_name(access).clicked() {
                v.aerial.source = source;
                if source == AirSource::Authored && *placing == Some(i) {
                    *placing = None;
                }
            }
        }
    });
    match v.aerial.source {
        AirSource::Authored => {
            let options: Vec<(AirPathId, String)> =
                ctx.world.air_paths.values().map(|p| (p.id().clone(), format!("{} ({})", p.name(), p.id()))).collect();
            let shown = v
                .aerial
                .path_id
                .as_ref()
                .and_then(|id| options.iter().find(|(o, _)| o == id).map(|(_, t)| t.clone()))
                .unwrap_or_else(|| "(choose an air path)".to_string());
            let mut chosen = None;
            Grid::new("gor.setup.airpath").num_columns(3).show(ui, |ui| {
                chosen = combo_row_named(
                    ui,
                    "gor.setup.airpath.combo",
                    "Air path",
                    &format!("Vehicle {vn} air path"),
                    &shown,
                    v.aerial.path_id.as_ref(),
                    &options,
                    &errors.at(&format!("{base}.path_id")),
                );
            });
            if let Some(p) = chosen {
                v.aerial.path_id = Some(p);
            }
            let closed = v.aerial.path_id.as_ref().and_then(|id| ctx.world.air_paths.get(id)).is_some_and(|p| p.is_closed());
            if closed {
                laps_row(ui, errors, i, v);
            } else if v.aerial.path_id.is_some() {
                note(ui, "An open path is flown once.");
            }
        }
        AirSource::Custom => custom_waypoints(ui, ctx, errors, i, v, placing),
    }
    // Anything below `task` that no widget above claimed (for example `task.waypoints`).
    error_cell(ui, &errors.exact(&format!("{base}.waypoints")));
}

fn laps_row(ui: &mut Ui, errors: &ErrorSet, i: usize, v: &mut VehicleDraft) {
    let vn = i + 1;
    ui.horizontal(|ui| {
        ui.label("Laps");
        small_edit(ui, &mut v.aerial.laps, 50.0, "1", &format!("Vehicle {vn} laps"));
        error_cell(ui, &errors.at(&format!("vehicles[{i}].task.laps")));
    });
}

fn custom_waypoints(ui: &mut Ui, ctx: &SetupContext<'_>, errors: &ErrorSet, i: usize, v: &mut VehicleDraft, placing: &mut Option<usize>) {
    let vn = i + 1;
    let base = format!("vehicles[{i}].task");
    let active = *placing == Some(i);
    ui.horizontal(|ui| {
        let label = if active { "Stop placing on map" } else { "Place waypoints on map" };
        if ui
            .add(Button::selectable(active, label))
            .accessible_name(format!("Vehicle {vn}: {}", if active { "stop placing waypoints" } else { "place waypoints on the map" }))
            .on_hover_text("While this is on, a click on the map adds a waypoint and dragging a numbered handle moves it.")
            .clicked()
        {
            *placing = if active { None } else { Some(i) };
        }
        if ui.button("Add waypoint").accessible_name(format!("Vehicle {vn}: add waypoint")).clicked() {
            v.aerial.waypoints.push(WaypointDraft {
                x_m: String::new(),
                y_m: String::new(),
                z_m: String::new(),
                dwell: "0".into(),
                stop: None,
            });
        }
    });
    if v.aerial.waypoints.is_empty() {
        note(ui, "No waypoints yet. A path needs at least two.");
    }
    let stop_options: Vec<(Option<StopId>, String)> = std::iter::once((None, "no stop".to_string()))
        .chain(ctx.world.stops.values().map(|s| (Some(s.id.clone()), format!("{} ({})", s.name, s.id))))
        .collect();
    let mut remove = None;
    let mut swap = None;
    let count = v.aerial.waypoints.len();
    for (j, w) in v.aerial.waypoints.iter_mut().enumerate() {
        let wn = j + 1;
        ui.push_id(("waypoint", j), |ui| {
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("{wn}")).strong());
                    small_edit(ui, &mut w.x_m, 78.0, "x (m)", &format!("Vehicle {vn} waypoint {wn} x (m)"));
                    small_edit(ui, &mut w.y_m, 78.0, "y (m)", &format!("Vehicle {vn} waypoint {wn} y (m)"));
                    small_edit(ui, &mut w.z_m, 60.0, "height (m)", &format!("Vehicle {vn} waypoint {wn} height (m, absolute)"));
                    if let Some(check) = GroundCheck::of(ctx.world, w) {
                        ui.label(RichText::new(check.ground_text()).small().color(theme::TEXT_WEAK));
                        if let Some(warning) = check.warning() {
                            let color = if check.clearance_mm < 0 { theme::ERROR } else { theme::WARN };
                            ui.label(RichText::new(warning).small().color(color));
                        }
                    }
                    small_edit(ui, &mut w.dwell, 40.0, "dwell", &format!("Vehicle {vn} waypoint {wn} dwell (ticks)"));
                    let shown = stop_options.iter().find(|(s, _)| *s == w.stop).map_or_else(|| "no stop".to_string(), |(_, t)| t.clone());
                    let mut chosen = None;
                    combo(
                        ui,
                        "gor.setup.wp.stop",
                        &format!("Vehicle {vn} waypoint {wn} stop"),
                        &shown,
                        Some(&w.stop),
                        &stop_options,
                        &mut chosen,
                    );
                    if let Some(s) = chosen {
                        w.stop = s;
                    }
                    if ui
                        .add_enabled(j > 0, Button::new("Up").small())
                        .accessible_name(format!("Vehicle {vn}: move waypoint {wn} up"))
                        .clicked()
                    {
                        swap = Some((j - 1, j));
                    }
                    if ui
                        .add_enabled(j + 1 < count, Button::new("Down").small())
                        .accessible_name(format!("Vehicle {vn}: move waypoint {wn} down"))
                        .clicked()
                    {
                        swap = Some((j, j + 1));
                    }
                    if ui.small_button("Delete").accessible_name(format!("Vehicle {vn}: delete waypoint {wn}")).clicked() {
                        remove = Some(j);
                    }
                });
                let mut msgs = errors.at(&format!("{base}.waypoints[{j}]"));
                msgs.dedup();
                error_cell(ui, &msgs);
            });
        });
    }
    if let Some((a, b)) = swap {
        v.aerial.waypoints.swap(a, b);
    }
    if let Some(j) = remove {
        v.aerial.waypoints.remove(j);
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut v.aerial.closed, "Closed loop")
            .accessible_name(format!("Vehicle {vn} closed loop"))
            .on_hover_text("Fly back from the last waypoint to the first and repeat.");
    });
    if v.aerial.closed {
        laps_row(ui, errors, i, v);
    }
}

fn ground_editor(ui: &mut Ui, ctx: &SetupContext<'_>, errors: &ErrorSet, i: usize, v: &mut VehicleDraft) {
    let vn = i + 1;
    let base = format!("vehicles[{i}].task");
    let routes: Vec<(RouteId, String)> =
        ctx.world.routes.values().map(|r| (r.id().clone(), format!("{} ({})", r.name(), r.id()))).collect();
    let shown = v
        .ground
        .route
        .as_ref()
        .and_then(|id| routes.iter().find(|(o, _)| o == id).map(|(_, t)| t.clone()))
        .unwrap_or_else(|| "(choose a route)".to_string());
    let mut chosen = None;
    Grid::new("gor.setup.route").num_columns(3).spacing([12.0, 6.0]).show(ui, |ui| {
        chosen = combo_row_named(
            ui,
            "gor.setup.route.combo",
            "Route",
            &format!("Vehicle {vn} route"),
            &shown,
            v.ground.route.as_ref(),
            &routes,
            &errors.at(&format!("{base}.route_id")),
        );
        text_row_named(
            ui,
            "Start chainage (km)",
            &format!("Vehicle {vn} start (km)"),
            &mut v.ground.start_km,
            "e.g. 0",
            &errors.at(&format!("{base}.start_um")),
        );
        text_row_named(
            ui,
            "End chainage (km)",
            &format!("Vehicle {vn} end (km)"),
            &mut v.ground.end_km,
            "e.g. 1.2",
            &errors.at(&format!("{base}.end_um")),
        );
    });
    if let Some(r) = chosen {
        if let Some(route) = ctx.world.routes.get(&r) {
            v.ground.start_km = "0".to_string();
            v.ground.end_km = km_text(route.length_um());
        }
        let keep: Vec<StopId> =
            v.ground.stops.iter().filter(|s| ctx.world.stops.get(*s).is_some_and(|st| st.route_id == r)).cloned().collect();
        v.ground.stops = keep;
        v.ground.route = Some(r);
    }
    if let Some(route) = v.ground.route.as_ref().and_then(|r| ctx.world.routes.get(r)) {
        note(ui, &format!("Chainage runs from 0 to {} km along {}.", km_text(route.length_um()), route.name()));
    }
    // The stops checklist: the stops on this route. `stops[k]` in an error is the k-th checked stop.
    ui.label("Stops to inspect");
    let mut stops_on_route: Vec<&gor_core::world::Stop> =
        ctx.world.stops.values().filter(|s| Some(&s.route_id) == v.ground.route.as_ref()).collect();
    stops_on_route.sort_by_key(|s| (s.chainage_um, s.id.clone()));
    if stops_on_route.is_empty() {
        note(ui, "This route has no stops.");
    }
    let mut checked_ids: Vec<StopId> = Vec::new();
    for s in &stops_on_route {
        let mut on = v.ground.stops.contains(&s.id);
        ui.horizontal(|ui| {
            let text = format!("{} ({}) at {} km", s.name, s.id, km_text(s.chainage_um));
            let r = ui.checkbox(&mut on, text).accessible_name(format!("Vehicle {vn} stop {}", s.id));
            let _ = r;
            if on {
                let k = checked_ids.len();
                checked_ids.push(s.id.clone());
                error_cell(ui, &errors.at(&format!("{base}.stops[{k}]")));
            }
        });
    }
    // Keep the order of the checklist (travel order), which is also the order of the plan's stops.
    v.ground.stops = checked_ids;
    error_cell(ui, &errors.exact(&format!("{base}.stops")));
}
