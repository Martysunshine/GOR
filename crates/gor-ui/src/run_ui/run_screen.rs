//! The run screen: replay, dashboard, event log and metrics beside the existing canvas.
//!
//! ```text
//! +----------------------------------------------------------------------------+
//! | Ridge Road  Baseline   [2D] [3D] [Split]          [Save run] [Open run v]  |
//! | Indicative simulation ... | Fictional exercise in local metres     banner  |
//! +----------------------------------------------+-----------------------------+
//! |                                              | [Observations][Events]      |
//! |      2D canvas | 3D view                     | [Metrics][Inspector]        |
//! |   (the RECORDED snapshot at the cursor)      |                             |
//! |                                              |   dashboard / log / ...     |
//! +----------------------------------------------+-----------------------------+
//! | Play  Prev event  -1  [====o=======]  +1  Next event   Replay tick 25 / 40 |
//! | timeline strip: outages, per-vehicle markers and mode bars                 |
//! | scenario revision and pinned profile versions; vehicle position readouts   |
//! +----------------------------------------------------------------------------+
//! | Resume Step Reset  speed  Tick 40 / 40 (the live run controller)           |
//! +----------------------------------------------------------------------------+
//! ```
//!
//! The canvas, the inspector and the 3D view show `recording[cursor]` ([`RunView::snapshot`]):
//! the state the engine recorded, **not** a re-computation, so the user sees exactly what they
//! saw while the run was computed. `exercise_screen` is untouched; this calls its public
//! building blocks (`canvas_2d`, `inspector_panel`, `playback_panel`, `banner`, `view3d_panel`).

use super::RunAction;
use super::dashboard::{DashboardState, dashboard_panel};
use super::event_log::{EventLogState, event_log_panel};
use super::metrics_panel::{MetricsState, metrics_panel};
use super::replay::{ReplayState, replay_panel};
use super::run_view::RunView;
use crate::actions::UiAction;
use crate::banner::world_banner;
use crate::canvas2d::canvas_2d;
use crate::exercise_screen::revision_label;
use crate::inspector::inspector_panel;
use crate::playback::{PlaybackStatus, playback_panel};
use crate::relief::ReliefCache;
use crate::theme;
use crate::view::{ViewMode, ViewState};
use crate::view3d_panel::{View3dPanelState, view3d_panel};
use egui::{Align, Button, CentralPanel, ComboBox, Layout, Panel, Rangef, RichText, ScrollArea, Ui};
use gor_core::ids::RunId;
use gor_core::world::World;

/// The tabs of the right-hand panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunTab {
    #[default]
    Observations,
    Events,
    Metrics,
    Inspector,
}

impl RunTab {
    pub const ALL: [RunTab; 4] = [RunTab::Observations, RunTab::Events, RunTab::Metrics, RunTab::Inspector];

    pub fn label(self) -> &'static str {
        match self {
            RunTab::Observations => "Observations",
            RunTab::Events => "Events",
            RunTab::Metrics => "Metrics",
            RunTab::Inspector => "Inspector",
        }
    }
}

/// Label of the follow toggle in the run screen's top bar.
pub const FOLLOW_LABEL: &str = "Follow vehicle";

/// View state of the run screen: nothing here is canonical.
#[derive(Clone, Debug, Default)]
pub struct RunUiState {
    pub tab: RunTab,
    pub replay: ReplayState,
    pub dashboard: DashboardState,
    pub events: EventLogState,
    pub metrics: MetricsState,
}

impl RunUiState {
    /// Apply the view-state part of an action ([`RunAction::Filter`], [`RunAction::ClearFilter`]).
    /// The screen has already applied the ones it emitted; calling this again is harmless.
    pub fn apply(&mut self, action: &RunAction) -> bool {
        self.events.apply(action)
    }
}

/// A run in the store that can be opened for replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRunEntry {
    pub id: RunId,
    /// What the list shows, e.g. the plan title and tick count.
    pub label: String,
}

/// What the host gives the run screen each frame (read-only).
#[derive(Clone, Copy)]
pub struct RunScreenInputs<'a> {
    pub world: &'a World,
    pub run: &'a RunView<'a>,
    pub playback: &'a dyn PlaybackStatus,
    pub view3d: &'a View3dPanelState,
    pub saved_runs: &'a [SavedRunEntry],
}

/// What the run screen asks for: the existing [`UiAction`]s (playback, selection, view mode, 3D)
/// and the Stage 3 [`RunAction`]s (cursor, filter, save/open).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunScreenOutput {
    pub ui: Vec<UiAction>,
    pub run: Vec<RunAction>,
}

/// Draw the run screen in all the space `ui` has left. See the module documentation.
pub fn run_exercise_screen(
    ui: &mut Ui,
    inputs: &RunScreenInputs<'_>,
    view: &mut ViewState,
    relief: &mut ReliefCache,
    state: &mut RunUiState,
) -> RunScreenOutput {
    let mut out = RunScreenOutput::default();
    let (world, run) = (inputs.world, inputs.run);
    Panel::top("gor.run.top").show(ui, |ui| top_bar(ui, inputs, view, &mut out));
    Panel::top("gor.run.banner").show(ui, |ui| world_banner(ui, world));
    Panel::bottom("gor.run.playback").show(ui, |ui| out.ui.extend(playback_panel(ui, inputs.playback)));
    // A bottom panel is sized by its content, so the replay panel has no scroll area: the strip
    // compresses its lanes when there are many vehicles instead.
    Panel::bottom("gor.run.replay").show(ui, |ui| out.run.extend(replay_panel(ui, run, &mut state.replay)));
    Panel::right("gor.run.right").default_size(crate::view::side_width(ui.available_width(), 600.0, 0.45)).size_range(Rangef::new(240.0, 900.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            for tab in RunTab::ALL {
                if ui.add(Button::selectable(state.tab == tab, tab.label())).accessible_name(format!("{} tab", tab.label())).clicked() {
                    state.tab = tab;
                }
            }
        });
        ui.separator();
        match state.tab {
            RunTab::Observations => out.run.extend(dashboard_panel(ui, run, &mut state.dashboard)),
            RunTab::Events => out.run.extend(event_log_panel(ui, run, &mut state.events)),
            RunTab::Metrics => {
                let metric_actions = metrics_panel(ui, run, &mut state.metrics);
                for a in &metric_actions {
                    if matches!(a, RunAction::Filter(_)) {
                        state.events.apply(a);
                        state.events.pushed_label = state.metrics.last.as_ref().map(|(label, _)| label.clone());
                    }
                }
                if !metric_actions.is_empty() {
                    // Show the evidence the click asked for.
                    state.tab = RunTab::Events;
                }
                out.run.extend(metric_actions);
            }
            RunTab::Inspector => {
                if let Some(snapshot) = run.snapshot() {
                    ScrollArea::vertical().id_salt("gor.run.inspector").auto_shrink([false, false]).show(ui, |ui| {
                        out.ui.extend(inspector_panel(ui, world, snapshot, view.selection.as_ref(), inputs.view3d.frame.as_ref()));
                    });
                }
            }
        }
    });
    CentralPanel::no_frame().show(ui, |ui| centre(ui, inputs, view, relief, &mut out));

    if !out.ui.is_empty() || !out.run.is_empty() {
        ui.ctx().request_repaint();
    }
    out
}

fn top_bar(ui: &mut Ui, inputs: &RunScreenInputs<'_>, view: &mut ViewState, out: &mut RunScreenOutput) {
    ui.horizontal(|ui| {
        ui.heading(inputs.world.title.as_str());
        ui.label(RichText::new(revision_label(inputs.world)).color(theme::ACCENT).strong());
        ui.label(RichText::new(inputs.run.manifest.plan.title.as_str()).color(theme::TEXT_WEAK));
        ui.separator();
        for mode in ViewMode::ALL {
            let r = ui.add(Button::selectable(view.mode == mode, mode.label()));
            if r.clicked() && view.mode != mode {
                out.ui.push(UiAction::SetView(mode));
            }
        }
        if view.mode.shows_2d() {
            let before = view.follow_vehicle;
            ui.checkbox(&mut view.follow_vehicle, FOLLOW_LABEL)
                .on_hover_text("Keep the selected (else the first) vehicle in the centre of the 2D map. Dragging the map turns this off.");
            if view.follow_vehicle && !before {
                view.start_following();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let finished = inputs.run.is_finished();
            if ui
                .add_enabled(finished, Button::new("Save run"))
                .on_hover_text("Store this run so it can be replayed later.")
                .on_disabled_hover_text("The run can be saved when it has finished.")
                .clicked()
            {
                out.run.push(RunAction::SaveRun);
            }
            if !inputs.saved_runs.is_empty() {
                let mut chosen = None;
                ComboBox::from_id_salt("gor.run.open")
                    .selected_text("Open saved run")
                    .show_ui(ui, |ui| {
                        for s in inputs.saved_runs {
                            if ui.selectable_label(false, s.label.as_str()).clicked() {
                                chosen = Some(s.id.clone());
                            }
                        }
                    })
                    .response
                    .accessible_name("Open saved run");
                if let Some(id) = chosen {
                    out.run.push(RunAction::OpenRun(id));
                }
            }
        });
    });
}

fn centre(ui: &mut Ui, inputs: &RunScreenInputs<'_>, view: &mut ViewState, relief: &mut ReliefCache, out: &mut RunScreenOutput) {
    let Some(snapshot) = inputs.run.snapshot() else {
        ui.label(RichText::new("Nothing has been recorded yet.").color(theme::TEXT_WEAK));
        return;
    };
    let world = inputs.world;
    let mode = view.mode;
    let digest = mode.shows_3d().then(|| snapshot.digest());
    if !mode.shows_3d() {
        view.view3d_rect = None;
    }
    match mode {
        ViewMode::TwoD => out.ui.extend(canvas_2d(ui, world, snapshot, view, relief)),
        ViewMode::ThreeD => {
            out.ui.extend(view3d_panel(ui, inputs.view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
        }
        ViewMode::Split => {
            let width = ui.available_width();
            Panel::right("gor.run.split3d")
                .default_size(crate::view::split_3d_width(width))
                .size_range(Rangef::new(200.0, (width - 200.0).max(200.0)))
                .show(ui, |ui| {
                    out.ui.extend(view3d_panel(ui, inputs.view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
                });
            CentralPanel::no_frame().show(ui, |ui| out.ui.extend(canvas_2d(ui, world, snapshot, view, relief)));
        }
    }
}
