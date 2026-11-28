//! The panels of the street-level map: the field tool, the convert window, the help text and the
//! status strip over the map. Pure functions of [`MapState`]; they return [`UiAction`]s
//! (only `OpenExercise` for "Open this field") and change nothing but the map state.

#![allow(deprecated)] // egui 0.37 deprecates Id::new; a fixed string id is what these areas need

use super::state::{
    ConfirmForm, Convert, LoadStatus, MapState, Tool, ToolFailure, VECTOR_MAX_KM, Visible, download_estimate,
};
use crate::actions::UiAction;
use crate::theme;
use egui::{Align2, Area, Button, Color32, Context, Frame, Id, Margin, Order, ProgressBar, Rect, RichText, TextEdit, Ui, Window, pos2};
use gor_core::ids::ExerciseId;

pub const PAN_TOOL_LABEL: &str = "Pan";
pub const SELECT_TOOL_LABEL: &str = "Select field";
pub const LAT_LABEL: &str = "Field centre latitude";
pub const LON_LABEL: &str = "Field centre longitude";
pub const SIZE_LABEL: &str = "Field size (km)";
pub const CONVERT_LABEL: &str = "Convert to field";
pub const CLEAR_LABEL: &str = "Clear field";
pub const ID_LABEL: &str = "Field id";
pub const TITLE_LABEL: &str = "Field title";
pub const START_LABEL: &str = "Download and convert";
pub const CANCEL_LABEL: &str = "Cancel";
pub const CLOSE_LABEL: &str = "Close";
pub const OPEN_FIELD_LABEL: &str = "Open this field";
pub const RETRY_LABEL: &str = "Retry";
pub const CONVERT_TITLE: &str = "Convert to field";
pub const LOADING_PREFIX: &str = "Loading map data for this area...";
pub const OFFLINE_NOTICE: &str = "Street-level data needs a one-time download for this area.";
pub const ZOOM_HINT: &str = "Zoom in further to see streets and buildings.";
pub const HELP_HEADING: &str = "About this map";

/// What is real and what is not, in plain ASCII.
pub const HELP_LINES: [&str; 6] = [
    "Real: the terrain is the Copernicus GLO-30 surface model (30 m posts; it includes trees and buildings).",
    "Real: roads, buildings, power lines, towers, water and place names are OpenStreetMap as of the download date.",
    "Not real: buildings are footprints with default heights; there is no land cover (forest, fields).",
    "Not real: positions are as mapped by volunteers; nothing here is for navigation or engineering.",
    "Street-level data needs a one-time download per area; afterwards it works offline.",
    "Features tagged military (and a 150 m buffer) are left out. This is a civilian infrastructure-inspection sandbox.",
];

/// The sources and licences, shown before anything is downloaded.
pub const LICENCE_LINES: [&str; 2] = [
    "Copernicus DEM GLO-30: (c) DLR e.V. 2010-2014 and (c) Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the European Union and ESA. Free of charge, attribution required.",
    "OpenStreetMap: (c) OpenStreetMap contributors, Open Database Licence (ODbL) 1.0. Attribution and share-alike apply to the map data.",
];

fn error_text(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::ERROR));
}

/// The "Field" section of the right panel: tool choice, numeric fields, counts and the Convert button.
pub fn field_panel(ui: &mut Ui, map: &mut MapState) {
    ui.heading("Field");
    ui.horizontal(|ui| {
        if ui.selectable_label(map.tool == Tool::Pan, PAN_TOOL_LABEL).on_hover_text("Drag to move the map, scroll to zoom.").clicked() {
            map.tool = Tool::Pan;
        }
        if ui
            .selectable_label(map.tool == Tool::Select, SELECT_TOOL_LABEL)
            .on_hover_text("Drag a rectangle on the map (or click for a 6 km square) to choose where the exercise field will be.")
            .clicked()
        {
            map.tool = Tool::Select;
        }
    });
    if map.tool == Tool::Select && map.field.is_none() {
        ui.label(RichText::new("Drag a rectangle on the map, or click once for a 6 km square.").small().color(theme::TEXT_WEAK));
    }
    if map.field.is_none() && map.tool == Tool::Pan {
        ui.label(RichText::new("Choose Select field, then drag a rectangle over any spot in Ukraine.").small().color(theme::TEXT_WEAK));
    }
    let mut changed = false;
    let mut row = |ui: &mut Ui, label: &str, text: &mut String, err: &Option<String>, width: f32| {
        ui.horizontal_wrapped(|ui| {
            let l = ui.label(label);
            let r = ui.add(TextEdit::singleline(text).desired_width(width)).labelled_by(l.id).accessible_name(label);
            changed |= r.changed();
            if let Some(e) = err {
                error_text(ui, e);
            }
        });
    };
    let errors = map.errors.clone();
    row(ui, LAT_LABEL, &mut map.inputs.lat, &errors.lat, 90.0);
    row(ui, LON_LABEL, &mut map.inputs.lon, &errors.lon, 90.0);
    row(ui, SIZE_LABEL, &mut map.inputs.size, &errors.size, 50.0);
    if changed {
        if map.inputs.lat.trim().is_empty() && map.inputs.lon.trim().is_empty() && map.inputs.size.trim().is_empty() {
            map.errors = Default::default();
        } else {
            map.apply_inputs();
        }
    }
    if let Some(note) = &map.field_note {
        ui.label(RichText::new(note.as_str()).small().color(theme::WARN));
    }
    if let Some(label) = map.counts_label() {
        ui.label(RichText::new(label).strong());
    }
    ui.horizontal(|ui| {
        let ok = map.field.is_some() && !map.errors.any() && map.tool_problem.is_none() && !map.building();
        let b = Button::new(RichText::new(CONVERT_LABEL).strong().color(theme::PANEL_BG)).fill(theme::ACCENT);
        let r = ui.add_enabled(ok, b).on_hover_text("Download the real terrain and map data of this rectangle and make an exercise from it.");
        if r.clicked() {
            map.open_confirm();
        }
        if ui.add_enabled(map.field.is_some(), Button::new(CLEAR_LABEL)).clicked() {
            map.clear_field();
        }
    });
    if let Some(p) = &map.tool_problem {
        ui.label(RichText::new("Converting is not available: the map tool cannot be started.").small().color(theme::ERROR));
        ui.label(RichText::new(p.message.as_str()).small().color(theme::TEXT_WEAK));
        ui.label(RichText::new(format!("Remedy: {}", p.remedy)).small().color(theme::WARN));
    }
    if map.building() {
        ui.label(RichText::new("A field is being converted (see the Convert window).").small().color(theme::TEXT_WEAK));
    }
}

/// The help text (one short panel).
pub fn help_panel(ui: &mut Ui, map: &mut MapState) {
    let r = egui::CollapsingHeader::new(HELP_HEADING).default_open(map.help_open).show(ui, |ui| {
        for line in HELP_LINES {
            ui.label(RichText::new(line).small().color(theme::TEXT_WEAK));
        }
    });
    map.help_open = r.openness > 0.5;
}

/// The confirm / progress / result window of the convert flow. Returns `OpenExercise` for
/// "Open this field".
pub fn convert_window(ctx: &Context, map: &mut MapState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    if matches!(map.convert, Convert::Closed) {
        return actions;
    }
    let mut keep_open = true;
    Window::new(CONVERT_TITLE)
        .id(Id::new("gor.map.convert"))
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .open(&mut keep_open)
        .show(ctx, |ui| {
            let state = map.convert.clone();
            match state {
                Convert::Closed => {}
                Convert::Confirm(form) => confirm_body(ui, map, form),
                Convert::Running(run) => {
                    ui.label(RichText::new(format!("Converting {} ...", run.form.title)).strong());
                    ui.add(ProgressBar::new(run.fraction()).desired_width(ui.available_width()).show_percentage());
                    for row in &run.steps {
                        let finished = row.done >= row.total;
                        let mark = if finished { "[x]" } else { "[>]" };
                        let counts = if row.total > 1 { format!(" ({}/{})", row.done, row.total) } else { String::new() };
                        let text = format!("{mark} {}{counts}  {}", super::progress::step_title(&row.step), row.detail);
                        ui.label(RichText::new(text).color(if finished { theme::TEXT_WEAK } else { theme::TEXT }));
                    }
                    if run.steps.is_empty() {
                        ui.label(RichText::new("Starting the map tool...").color(theme::TEXT_WEAK));
                    }
                    ui.label(RichText::new("Stopping leaves no partial field behind. Downloaded tiles are kept for the next try.").small().color(theme::TEXT_WEAK));
                    let label = if run.cancelling { "Cancelling..." } else { CANCEL_LABEL };
                    if ui.add_enabled(!run.cancelling, Button::new(label)).clicked() {
                        map.cancel_build();
                    }
                }
                Convert::Done { id, title, pack_dir } => {
                    ui.label(RichText::new(format!("The field \"{title}\" is ready.")).strong().color(theme::OK));
                    ui.label(RichText::new(format!("Saved in {pack_dir}")).small().color(theme::TEXT_WEAK));
                    ui.label("It is on the start screen under Your fields, and it works offline.");
                    ui.horizontal(|ui| {
                        if ui.add(Button::new(RichText::new(OPEN_FIELD_LABEL).strong().color(theme::PANEL_BG)).fill(theme::ACCENT)).clicked()
                            && let Ok(eid) = ExerciseId::new(id.clone())
                        {
                            actions.push(UiAction::OpenExercise(eid));
                            map.close_convert();
                        }
                        if ui.button(CLOSE_LABEL).clicked() {
                            map.close_convert();
                        }
                    });
                }
                Convert::Failed { form, failure, failed_step } => {
                    ui.label(RichText::new("The field could not be made.").strong().color(theme::ERROR));
                    failure_text(ui, &failure, &failed_step);
                    ui.horizontal(|ui| {
                        if ui.button(RETRY_LABEL).clicked() {
                            map.retry_build();
                            map.start_build();
                        }
                        if ui.button("Change name").clicked() {
                            map.retry_build();
                        }
                        if ui.button(CLOSE_LABEL).clicked() {
                            map.close_convert();
                        }
                    });
                    let _ = form;
                }
                Convert::Cancelled { .. } => {
                    ui.label(RichText::new("Cancelled. Nothing was saved.").strong());
                    ui.horizontal(|ui| {
                        if ui.button(RETRY_LABEL).clicked() {
                            map.retry_build();
                        }
                        if ui.button(CLOSE_LABEL).clicked() {
                            map.close_convert();
                        }
                    });
                }
            }
        });
    if !keep_open {
        map.close_convert();
    }
    actions
}

fn failure_text(ui: &mut Ui, f: &ToolFailure, failed_step: &str) {
    if !failed_step.is_empty() {
        ui.label(RichText::new(format!("Step: {}", super::progress::step_title(failed_step))).small().color(theme::TEXT_WEAK));
    }
    ui.label(RichText::new(f.message.as_str()).color(theme::ERROR));
    if !f.remedy.is_empty() {
        ui.label(RichText::new(format!("What to do: {}", f.remedy)).color(theme::WARN));
    }
}

fn confirm_body(ui: &mut Ui, map: &mut MapState, mut form: ConfirmForm) {
    let (lat, lon) = form.rect.centre();
    ui.label(RichText::new(format!("{} around {lat:.4} N, {lon:.4} E", form.rect.size_label())).strong());
    ui.add_space(4.0);
    let (id_err, title_err) = map.form_errors(&form);
    ui.horizontal_wrapped(|ui| {
        let l = ui.label("Id");
        ui.add(TextEdit::singleline(&mut form.id).desired_width(280.0)).labelled_by(l.id).accessible_name(ID_LABEL);
        if let Some(e) = &id_err {
            error_text(ui, e);
        }
    });
    ui.horizontal_wrapped(|ui| {
        let l = ui.label("Title");
        ui.add(TextEdit::singleline(&mut form.title).desired_width(280.0)).labelled_by(l.id).accessible_name(TITLE_LABEL);
        if let Some(e) = &title_err {
            error_text(ui, e);
        }
    });
    ui.add_space(4.0);
    ui.label(RichText::new("What will be downloaded").strong());
    ui.label("Elevation: the Copernicus 30 m surface model tiles that cover the rectangle.");
    ui.label("Map data from OpenStreetMap: power towers, poles, lines and substations, buildings, roads and place names.");
    ui.label(download_estimate(&form.rect));
    ui.label(RichText::new("Needs the internet once. The field works offline afterwards.").strong());
    ui.add_space(4.0);
    ui.label(RichText::new("Sources and licences").strong());
    for l in super::panel::LICENCE_LINES {
        ui.label(RichText::new(l).small().color(theme::TEXT_WEAK));
    }
    ui.label(RichText::new("Anything tagged military, and a 150 m buffer around it, is excluded. Civilian infrastructure inspection only.").small().color(theme::TEXT_WEAK));
    ui.add_space(6.0);
    let ok = id_err.is_none() && title_err.is_none();
    ui.horizontal(|ui| {
        let b = Button::new(RichText::new(START_LABEL).strong().color(theme::PANEL_BG)).fill(theme::ACCENT);
        let go = ui.add_enabled(ok, b).clicked();
        if ui.button(CANCEL_LABEL).clicked() {
            map.close_convert();
        }
        if go {
            map.convert = Convert::Confirm(form.clone());
            map.start_build();
        }
    });
    if matches!(map.convert, Convert::Confirm(_)) {
        map.convert = Convert::Confirm(form);
    }
}

/// The status strip at the top of the map: loading, offline, tool problem, or a zoom hint.
pub fn status_strip(ctx: &Context, rect: Rect, map: &mut MapState, vis: &Visible) {
    let strip = |ctx: &Context, id: &str, add: &mut dyn FnMut(&mut Ui)| {
        Area::new(Id::new(id)).order(Order::Foreground).fixed_pos(pos2(rect.left() + 12.0, rect.top() + 8.0)).show(ctx, |ui| {
            Frame::new().fill(Color32::from_rgba_unmultiplied(0x10, 0x14, 0x18, 0xe6)).corner_radius(4).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_max_width((rect.width() - 40.0).max(200.0));
                add(ui);
            });
        });
    };
    if !map.vector_wanted(vis) {
        if vis.max_side_km() <= VECTOR_MAX_KM * 4.0 {
            strip(ctx, "gor.map.strip.hint", &mut |ui| {
                ui.label(RichText::new(ZOOM_HINT).color(theme::TEXT));
            });
        }
        return;
    }
    if let Some(p) = map.tool_problem.clone() {
        strip(ctx, "gor.map.strip.tool", &mut |ui| {
            ui.label(RichText::new("Street-level map data is not available.").color(theme::ERROR).strong());
            ui.label(RichText::new(p.message.as_str()).color(theme::TEXT));
            ui.label(RichText::new(format!("Remedy: {}", p.remedy)).color(theme::WARN));
        });
        return;
    }
    match map.load.clone() {
        LoadStatus::Loading { done, total, .. } => {
            strip(ctx, "gor.map.strip.loading", &mut |ui| {
                let text = if total > 0 { format!("{LOADING_PREFIX} {done}/{total} tiles") } else { LOADING_PREFIX.to_string() };
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(text).color(theme::TEXT));
                });
            });
        }
        LoadStatus::Failed(f) => {
            let mut retry = false;
            strip(ctx, "gor.map.strip.failed", &mut |ui| {
                if f.offline {
                    ui.label(RichText::new(OFFLINE_NOTICE).strong().color(theme::WARN));
                } else {
                    ui.label(RichText::new("Map data could not be loaded.").strong().color(theme::ERROR));
                }
                ui.label(RichText::new(f.message.as_str()).color(theme::TEXT));
                if !f.remedy.is_empty() {
                    ui.label(RichText::new(format!("What to do: {}", f.remedy)).color(theme::WARN));
                }
                if ui.button(RETRY_LABEL).clicked() {
                    retry = true;
                }
            });
            if retry {
                map.retry_viewport();
            }
        }
        LoadStatus::Idle => {}
    }
}

pub const CACHE_HEADING: &str = "Map data";
pub const CLEAR_CACHE_LABEL: &str = "Clear map cache";
pub const CACHE_EXPLANATION: &str =
    "Street-level data is downloaded for the places you visit and cached; nothing is stored for places you never open.";

/// The "Map data" panel: what the cache holds, its limit and a clear button.
pub fn cache_panel(ui: &mut Ui, map: &mut MapState) {
    ui.heading(CACHE_HEADING);
    ui.label(RichText::new(CACHE_EXPLANATION).small().color(theme::TEXT_WEAK));
    let line = if map.cache.known {
        format!("Cache: {} of {} MB limit", super::state::mb_text(map.cache.size_bytes), map.cache.limit_mb)
    } else {
        "Cache: size not known yet".to_string()
    };
    ui.label(line);
    if let Some(n) = &map.cache.note {
        ui.label(RichText::new(n.as_str()).small().color(theme::WARN));
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(map.tool_problem.is_none() && !map.building(), Button::new(CLEAR_CACHE_LABEL)).on_hover_text("Delete the downloaded map tiles. Fields you converted are not touched.").clicked() {
            map.request_clear_cache();
        }
        if ui.small_button("Refresh").clicked() {
            map.request_cache_status();
        }
    });
}
