//! The start screen: what GOR is, the way into the regional atlas and the list
//! of installed exercises.
//!
//! ```text
//!   Indicative simulation ... (banner)
//!
//!        GOR - Game of Robots - Bullet Proof
//!        <one sentence of what it is>
//!        [Open the regional atlas]
//!
//!        Exercises
//!        +-----------------------------------------------+
//!        | Ridge Road                                    |
//!        | Fictional exercise in local metres ...        |
//!        | <description>                       [Open Ridge Road]
//!        +-----------------------------------------------+
//!        | Broken pack: reason / remedy (no open button) |
//!        +-----------------------------------------------+
//!        [Exit]
//! ```
//!
//! The screen is a pure function of the list the host passes in: the host
//! builds one [`ExerciseListEntry`] per directory `list_exercises` reported
//! (an `Ok` listing becomes [`ExerciseStatus::Ok`], a `PackError` becomes
//! [`ExerciseStatus::Broken`] with its reason and remedy). Nothing is read or
//! verified here. Merely rendering emits no action.

use crate::actions::UiAction;
use crate::banner::{BannerScope, banner};
use crate::theme;
use egui::{Align, Button, CentralPanel, Frame, Layout, Margin, Panel, RichText, ScrollArea, Ui};
use gor_core::FICTIONAL_LOCATION_LABEL;
use gor_core::ids::ExerciseId;
use gor_core::world::ExerciseKind;

/// The product name shown as the title.
pub const PRODUCT_TITLE: &str = "GOR - Game of Robots - Bullet Proof";
/// One sentence of what the product is.
pub const PRODUCT_SENTENCE: &str = "A sandbox for planning robot inspection runs on civilian infrastructure and reading the indicative results of a deterministic simulation.";
/// Text of the atlas button.
pub const OPEN_ATLAS_LABEL: &str = "Open Ukraine map";
/// Shown instead of the list when the host found no exercise at all.
pub const NO_EXERCISES: &str = "No exercises are installed.";
/// Width of the content column, points.
const COLUMN_WIDTH: f32 = 760.0;

/// Whether an exercise can be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExerciseStatus {
    /// The pack passed its checks.
    Ok,
    /// The pack cannot be opened: what is wrong and what to do about it.
    Broken { reason: String, remedy: String },
}

/// One row of the "Exercises" list, built by the host from `list_exercises`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExerciseListEntry {
    pub id: ExerciseId,
    /// Title from the manifest; for a broken pack, whatever names it (its folder).
    pub title: String,
    pub kind: ExerciseKind,
    pub description: String,
    /// The first characters of the pack's content hash.
    pub content_hash_short: String,
    pub status: ExerciseStatus,
    /// The pack lives in the user's `<profile>/areas` folder (a converted field), not in the installed assets.
    pub user_field: bool,
}

/// Heading of the group of fictional exercises.
pub const GROUP_FICTIONAL: &str = "Fictional exercise";
/// Heading of the group of bundled real-terrain samples.
pub const GROUP_SAMPLES: &str = "Sample real areas (bundled)";
/// Heading of the group of converted fields.
pub const GROUP_FIELDS: &str = "Your fields";
/// Text of the primary button.
pub const OPEN_MAP_LABEL: &str = "Open Ukraine map";

/// Which group an entry is listed under: 0 fictional, 1 bundled sample, 2 your fields.
pub fn group_of(e: &ExerciseListEntry) -> u8 {
    if e.user_field {
        2
    } else if e.kind == ExerciseKind::RealTerrain {
        1
    } else {
        0
    }
}

/// The entries of group `g` in display order: Kharkiv packs first, then by id.
pub fn group_entries(exercises: &[ExerciseListEntry], g: u8) -> Vec<&ExerciseListEntry> {
    let mut v: Vec<&ExerciseListEntry> = exercises.iter().filter(|e| group_of(e) == g).collect();
    v.sort_by_key(|e| (!e.id.as_str().starts_with("ukraine-kharkiv"), e.id.to_string()));
    v
}

/// Text of the open button of an exercise.
pub fn open_label(title: &str) -> String {
    format!("Open {title}")
}

/// Draw the start screen in all the space `ui` has left and return what the
/// user asked for: [`UiAction::OpenAtlas`], [`UiAction::OpenExercise`] or
/// [`UiAction::Exit`].
pub fn start_screen(ui: &mut Ui, exercises: &[ExerciseListEntry]) -> Vec<UiAction> {
    let mut actions = Vec::new();
    Panel::top("gor.start.banner").show(ui, |ui| banner(ui, BannerScope::General));
    CentralPanel::default().show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.start.scroll").auto_shrink([false, false]).show(ui, |ui| {
            let width = COLUMN_WIDTH.min(ui.available_width());
            let side = ((ui.available_width() - width) * 0.5).max(0.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    actions.extend(content(ui, exercises));
                });
            });
        });
    });
    if !actions.is_empty() {
        ui.ctx().request_repaint();
    }
    actions
}

fn content(ui: &mut Ui, exercises: &[ExerciseListEntry]) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.add_space(36.0);
    ui.label(RichText::new(PRODUCT_TITLE).size(30.0).strong().color(theme::TEXT));
    ui.add_space(6.0);
    ui.label(RichText::new(PRODUCT_SENTENCE).size(15.0).color(theme::TEXT_WEAK));
    ui.add_space(20.0);
    if ui.add(Button::new(RichText::new(OPEN_ATLAS_LABEL).size(16.0)).min_size(egui::vec2(240.0, 34.0))).clicked() {
        actions.push(UiAction::OpenAtlas);
    }
    ui.label(RichText::new("A zoomable map of Ukraine: zoom to any street, drag a rectangle and convert it into a working exercise field.").small().color(theme::TEXT_WEAK));

    ui.add_space(24.0);
    ui.heading("Exercises");
    ui.add_space(4.0);
    if exercises.is_empty() {
        ui.label(RichText::new(NO_EXERCISES).color(theme::TEXT_WEAK));
    }
    for (g, title) in [(0u8, GROUP_FICTIONAL), (1, GROUP_SAMPLES), (2, GROUP_FIELDS)] {
        let list = group_entries(exercises, g);
        if list.is_empty() {
            if g == 2 {
                ui.label(RichText::new(GROUP_FIELDS).strong());
                ui.label(RichText::new("None yet. Open the Ukraine map, drag a rectangle and press Convert to field.").small().color(theme::TEXT_WEAK));
            }
            continue;
        }
        ui.label(RichText::new(title).strong());
        ui.add_space(2.0);
        for entry in list {
            actions.extend(exercise_row(ui, entry));
            ui.add_space(6.0);
        }
    }

    ui.add_space(24.0);
    ui.separator();
    if ui.button("Exit").clicked() {
        actions.push(UiAction::Exit);
    }
    ui.add_space(24.0);
    actions
}

fn exercise_row(ui: &mut Ui, entry: &ExerciseListEntry) -> Vec<UiAction> {
    let mut actions = Vec::new();
    let broken = matches!(entry.status, ExerciseStatus::Broken { .. });
    let stroke = egui::Stroke::new(1.0, if broken { theme::ERROR } else { theme::SURFACE_HOVER });
    Frame::new().fill(theme::SURFACE).stroke(stroke).corner_radius(6).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(entry.title.as_str()).size(18.0).strong());
            ui.label(RichText::new(format!("({})", entry.id)).small().color(theme::TEXT_WEAK));
        });
        match &entry.status {
            ExerciseStatus::Ok => {
                match entry.kind {
                    ExerciseKind::Authored => {
                        ui.label(RichText::new(FICTIONAL_LOCATION_LABEL).small().color(theme::BANNER_TEXT));
                    }
                    ExerciseKind::RealTerrain => {
                        let text = if entry.user_field {
                            "Your field: real Copernicus terrain and OpenStreetMap data of the area you chose; works offline"
                        } else {
                            "Sample area: real Copernicus terrain and OpenStreetMap data of one place (not the whole map)"
                        };
                        ui.label(RichText::new(text).small().color(theme::TEXT_WEAK));
                    }
                }
                if !entry.description.trim().is_empty() {
                    ui.label(entry.description.as_str());
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Content hash {}", entry.content_hash_short)).small().color(theme::TEXT_WEAK));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(open_label(&entry.title)).clicked() {
                            actions.push(UiAction::OpenExercise(entry.id.clone()));
                        }
                    });
                });
            }
            ExerciseStatus::Broken { reason, remedy } => {
                ui.label(RichText::new("This exercise cannot be opened.").color(theme::ERROR).strong());
                ui.label(format!("Reason: {reason}"));
                ui.label(RichText::new(format!("Remedy: {remedy}")).color(theme::WARN));
            }
        }
    });
    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use gor_core::INDICATIVE_LABEL;

    pub(crate) fn ridge_road() -> ExerciseListEntry {
        ExerciseListEntry {
            id: ExerciseId::new("ridge-road").unwrap(),
            title: "Ridge Road".into(),
            kind: ExerciseKind::Authored,
            description: "An 80 km ridge road with one stop, one closed segment and two vehicles.".into(),
            content_hash_short: "ab12cd34".into(),
            status: ExerciseStatus::Ok,
            user_field: false,
        }
    }

    fn broken() -> ExerciseListEntry {
        ExerciseListEntry {
            id: ExerciseId::new("old-bridge").unwrap(),
            title: "Old Bridge".into(),
            kind: ExerciseKind::Authored,
            description: "Never shown.".into(),
            content_hash_short: "00000000".into(),
            user_field: false,
            status: ExerciseStatus::Broken {
                reason: "terrain.bin: SHA-256 does not match the manifest".into(),
                remedy: "Reinstall the exercise from assets/exercises/old-bridge.".into(),
            },
        }
    }

    struct State {
        exercises: Vec<ExerciseListEntry>,
        actions: Vec<UiAction>,
    }

    fn harness(exercises: Vec<ExerciseListEntry>, size: egui::Vec2) -> Harness<'static, State> {
        Harness::builder().with_size(size).with_context_setup(crate::theme::apply).build_ui_state(
            |ui, s: &mut State| {
                let a = start_screen(ui, &s.exercises);
                s.actions.extend(a);
            },
            State { exercises, actions: Vec::new() },
        )
    }

    #[test]
    fn shows_the_product_the_banner_and_the_ridge_road_entry() {
        let h = harness(vec![ridge_road()], egui::vec2(1600.0, 900.0));
        h.get_by_label(PRODUCT_TITLE);
        h.get_by_label(PRODUCT_SENTENCE);
        h.get_by_label(INDICATIVE_LABEL);
        h.get_by_label("Exercises");
        h.get_by_label("Ridge Road");
        h.get_by_label("Open Ridge Road");
        h.get_by_label(FICTIONAL_LOCATION_LABEL);
        h.get_by_label("Content hash ab12cd34");
        h.get_by_label(OPEN_ATLAS_LABEL);
        h.get_by_label("Exit");
        assert!(h.state().actions.is_empty(), "rendering emits nothing: {:?}", h.state().actions);
    }

    #[test]
    fn open_ridge_road_emits_open_exercise() {
        let mut h = harness(vec![ridge_road()], egui::vec2(1600.0, 900.0));
        h.get_by_label("Open Ridge Road").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::OpenExercise(ExerciseId::new("ridge-road").unwrap())]);
    }

    #[test]
    fn open_the_regional_atlas_and_exit_emit_their_actions() {
        let mut h = harness(vec![ridge_road()], egui::vec2(1600.0, 900.0));
        h.get_by_label(OPEN_ATLAS_LABEL).click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::OpenAtlas]);
        h.state_mut().actions.clear();
        h.get_by_label("Exit").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::Exit]);
    }

    #[test]
    fn a_broken_entry_shows_reason_and_remedy_and_has_no_open_button() {
        let mut h = harness(vec![broken(), ridge_road()], egui::vec2(1600.0, 900.0));
        h.get_by_label("Old Bridge");
        h.get_by_label("Reason: terrain.bin: SHA-256 does not match the manifest");
        h.get_by_label("Remedy: Reinstall the exercise from assets/exercises/old-bridge.");
        assert!(h.query_by_label("Open Old Bridge").is_none(), "a broken pack cannot be opened");
        assert!(h.query_by_label("Never shown.").is_none());
        // The healthy entry next to it still opens.
        h.get_by_label("Open Ridge Road").click();
        h.run();
        assert_eq!(h.state().actions, vec![UiAction::OpenExercise(ExerciseId::new("ridge-road").unwrap())]);
    }

    #[test]
    fn real_terrain_entries_do_not_claim_to_be_fictional() {
        let mut entry = ridge_road();
        entry.kind = ExerciseKind::RealTerrain;
        let h = harness(vec![entry], egui::vec2(1600.0, 900.0));
        assert!(h.query_by_label(FICTIONAL_LOCATION_LABEL).is_none());
        h.get_by_label("Open Ridge Road");
    }

    #[test]
    fn an_empty_list_says_so_and_still_offers_the_atlas() {
        let h = harness(Vec::new(), egui::vec2(1200.0, 700.0));
        h.get_by_label(NO_EXERCISES);
        h.get_by_label(OPEN_ATLAS_LABEL);
    }

    #[test]
    fn renders_three_frames_at_a_small_window_without_panicking() {
        let mut h = harness(vec![ridge_road(), broken()], egui::vec2(640.0, 420.0));
        h.run_steps(3);
        assert!(h.state().actions.is_empty());
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn entry(id: &str, kind: ExerciseKind, user_field: bool) -> ExerciseListEntry {
        ExerciseListEntry {
            id: ExerciseId::new(id).unwrap(),
            title: format!("Title {id}"),
            kind,
            description: String::new(),
            content_hash_short: "ab12cd34".into(),
            status: ExerciseStatus::Ok,
            user_field,
        }
    }

    fn all() -> Vec<ExerciseListEntry> {
        vec![
            entry("ukraine-fastiv-power", ExerciseKind::RealTerrain, false),
            entry("ukraine-kharkiv-power", ExerciseKind::RealTerrain, false),
            entry("ridge-road", ExerciseKind::Authored, false),
            entry("ukraine-mine-5000n-3000e", ExerciseKind::RealTerrain, true),
        ]
    }

    #[test]
    fn entries_are_grouped_and_kharkiv_samples_come_first() {
        let v = all();
        let ids = |g| group_entries(&v, g).iter().map(|e| e.id.to_string()).collect::<Vec<_>>();
        assert_eq!(ids(0), ["ridge-road"]);
        assert_eq!(ids(1), ["ukraine-kharkiv-power", "ukraine-fastiv-power"]);
        assert_eq!(ids(2), ["ukraine-mine-5000n-3000e"]);
    }

    #[test]
    fn the_screen_shows_the_group_headings_and_the_map_button() {
        let v = all();
        let h = Harness::builder()
            .with_size(egui::vec2(1400.0, 1200.0))
            .with_context_setup(crate::theme::apply)
            .build_ui(move |ui| {
                start_screen(ui, &v);
            });
        h.get_by_label(GROUP_FICTIONAL);
        h.get_by_label(GROUP_SAMPLES);
        h.get_by_label(GROUP_FIELDS);
        h.get_by_label(OPEN_MAP_LABEL);
        assert!(h.query_by_label("Open the regional atlas").is_none());
    }

    #[test]
    fn without_fields_the_screen_says_how_to_make_one() {
        let v = vec![entry("ridge-road", ExerciseKind::Authored, false)];
        let h = Harness::builder()
            .with_size(egui::vec2(1400.0, 900.0))
            .with_context_setup(crate::theme::apply)
            .build_ui(move |ui| {
                start_screen(ui, &v);
            });
        h.get_by_label(GROUP_FIELDS);
        assert!(h.query_by_label_contains("Convert to field").is_some());
    }
}
