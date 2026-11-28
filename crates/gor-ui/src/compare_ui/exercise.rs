//! The compare screen composed around the existing 2D canvas.
//!
//! ```text
//! +-----------------------------------------------------------------+
//! | Compare runs                                           [Close]  |
//! | Indicative simulation ... | Fictional exercise in local metres  |
//! | pickers, lock box, banner, every changed input                  |
//! +------------------+--------------------------------+-------------+
//! | Metrics          |  2D canvas (recorded state at  | Causes      |
//! | (click a metric) |  the cursor tick)              | Answers     |
//! |                  |                                | Inspector   |
//! |                  |                                | Bundle      |
//! +------------------+--------------------------------+-------------+
//! ```

use super::answers_panel::answers_panel;
use super::bundle_panel::bundle_panel;
use super::cause_panel::cause_panel;
use super::compare_screen::compare_screen;
use super::metrics_table::metrics_table;
use super::state::{CompareAction, CompareTab, CompareUiState};
use super::views::{BundleView, CompareView};
use crate::actions::UiAction;
use crate::banner::{BannerScope, banner};
use crate::canvas2d::canvas_2d;
use crate::inspector::inspector_panel;
use crate::relief::ReliefCache;
use crate::theme;
use crate::view::ViewState;
use egui::{Align, Button, CentralPanel, Layout, Panel, Rangef, RichText, ScrollArea, Ui};
use gor_core::snapshot::WorldSnapshot;
use gor_core::world::{ExerciseKind, World};

/// Draw the compare screen in all the space `ui` has left.
///
/// `recorded` is the **recorded** snapshot at the replay cursor (the host reads it from the
/// variant's `RunRecord`, never from a live engine), so scrubbing shows what the user saw.
/// Returns the view-level actions of the 2D canvas and inspector (selection) and the compare
/// actions; rendering alone never emits any.
#[allow(clippy::too_many_arguments)]
pub fn compare_exercise_screen(
    ui: &mut Ui,
    world: &World,
    recorded: &WorldSnapshot,
    compare: &CompareView<'_>,
    bundle: &BundleView<'_>,
    view: &mut ViewState,
    relief: &mut ReliefCache,
    state: &mut CompareUiState,
) -> (Vec<UiAction>, Vec<CompareAction>) {
    let mut ui_actions = Vec::new();
    let mut actions = Vec::new();
    let scope = match world.kind {
        ExerciseKind::Authored => BannerScope::AuthoredExercise,
        ExerciseKind::RealTerrain => BannerScope::General,
    };

    Panel::top("gor.compare.top").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading("Compare runs");
            ui.label(RichText::new(format!("Recorded state at tick {}", recorded.tick)).color(theme::ACCENT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    actions.push(CompareAction::Close);
                }
            });
        });
    });
    // The indicative-label banner is always visible.
    Panel::top("gor.compare.banner").show(ui, |ui| banner(ui, scope));
    Panel::top("gor.compare.inputs").resizable(true).default_size(210.0).size_range(Rangef::new(90.0, 420.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.compare.inputs.scroll").auto_shrink([false, false]).show(ui, |ui| {
            actions.extend(compare_screen(ui, compare, state));
        });
    });
    Panel::left("gor.compare.left").default_size(430.0).size_range(Rangef::new(280.0, 640.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.compare.metrics.scroll").auto_shrink([false, false]).show(ui, |ui| {
            actions.extend(metrics_table(ui, compare, state));
        });
    });
    Panel::right("gor.compare.right").default_size(400.0).size_range(Rangef::new(260.0, 640.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            for tab in CompareTab::ALL {
                if ui.add(Button::selectable(state.tab == tab, tab.label())).clicked() {
                    state.tab = tab;
                }
            }
        });
        ui.separator();
        ScrollArea::vertical().id_salt("gor.compare.right.scroll").auto_shrink([false, false]).show(ui, |ui| match state.tab {
            CompareTab::Causes => actions.extend(cause_panel(ui, compare)),
            CompareTab::Answers => actions.extend(answers_panel(ui, compare)),
            CompareTab::Inspector => ui_actions.extend(inspector_panel(ui, world, recorded, view.selection.as_ref(), None)),
            CompareTab::Bundle => actions.extend(bundle_panel(ui, bundle, state)),
        });
    });
    CentralPanel::no_frame().show(ui, |ui| ui_actions.extend(canvas_2d(ui, world, recorded, view, relief)));

    if !actions.is_empty() || !ui_actions.is_empty() {
        // The host applies the actions after this frame; show the result without waiting for input.
        ui.ctx().request_repaint();
    }
    (ui_actions, actions)
}
