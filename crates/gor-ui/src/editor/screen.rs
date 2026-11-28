//! [`editor_exercise_screen`]: the exercise screen with the editor around it.
//!
//! ```text
//! +-------------------------------------------------------------------------+
//! | Ridge Road  After storm   [2D] [3D] [Split]                    [Atlas]  |
//! | [Select][Add object][Move]...  Undo Redo  Save as revision...  Unsaved  |  top bar + toolbar
//! | Indicative simulation ... | Fictional exercise in local metres          |  banner
//! +-----------+---------------------------------------+---------------------+
//! | Layers    |                                       | Inspector           |
//! | Revisions |  2D map + editor overlay | 3D view    | Edit object         |
//! | Objects   |                                       | Tool options        |
//! |           |                                       | History  Compare    |
//! +-----------+---------------------------------------+---------------------+
//! | Resume  Step +1 tick  Reset ...                                         |  playback
//! | Revision: After storm . Unsaved changes | Units: metres (m) ...         |  status bar
//! +-------------------------------------------------------------------------+
//! ```
//!
//! It composes the public building blocks of the plain exercise screen
//! (`canvas_2d`, `object_list`, `inspector_panel`, `playback_panel`,
//! `view3d_panel`, `banner`) and leaves [`crate::exercise_screen`] untouched.

use super::{
    EditorAction, EditorState, EditorTool, EditorView, compare_panel, editor_canvas_overlay, history_panel, inspector_editor,
    layers_panel, revisions_panel, save_dialog, toolbar,
};
use crate::actions::UiAction;
use crate::banner::{BannerScope, banner};
use crate::canvas2d::{canvas_2d, fit_world};
use crate::exercise_screen::{JUMP_LABEL, parse_jump_km};
use crate::inspector::inspector_panel;
use crate::objects::object_list;
use crate::playback::{PlaybackStatus, playback_panel};
use crate::relief::ReliefCache;
use crate::theme;
use crate::view::{ViewMode, ViewState};
use crate::view3d_panel::{View3dPanelState, view3d_panel};
use egui::{Align, Button, CentralPanel, Key, Layout, Panel, Rangef, RichText, ScrollArea, TextEdit, Ui};
use gor_core::snapshot::{Selection, WorldSnapshot};
use gor_core::world::{ExerciseKind, World};
use gor_scenario::EditCommand;

/// The units line of the status bar.
pub const UNITS_TEXT: &str = "Units: metres (m); distance along the road in kilometres (km)";

/// Draw the editable exercise screen in all the space `ui` has left.
///
/// Returns the plain [`UiAction`]s (view mode, selection, playback, atlas) and
/// the [`EditorAction`]s of this frame. `world` is what the map and 3D view
/// draw (the draft's current world); `ev` is the host's mirror of the draft.
/// Drawing alone returns nothing.
#[allow(clippy::too_many_arguments)]
pub fn editor_exercise_screen(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    playback: &dyn PlaybackStatus,
    view: &mut ViewState,
    view3d: &View3dPanelState,
    relief: &mut ReliefCache,
    ev: &EditorView,
    st: &mut EditorState,
) -> (Vec<UiAction>, Vec<EditorAction>) {
    super::glyphs::install(ui.ctx());
    let mut ui_actions: Vec<UiAction> = Vec::new();
    let mut editor_actions: Vec<EditorAction> = Vec::new();
    let scope = match world.kind {
        ExerciseKind::Authored => BannerScope::AuthoredExercise,
        ExerciseKind::RealTerrain => BannerScope::General,
    };

    Panel::top("gor.editor.top").show(ui, |ui| {
        ui_actions.extend(top_bar(ui, world, ev, view));
        editor_actions.extend(toolbar(ui, ev, st));
    });
    Panel::top("gor.editor.banner").show(ui, |ui| banner(ui, scope));
    Panel::bottom("gor.editor.status").show(ui, |ui| status_bar(ui, ev, st));
    Panel::bottom("gor.editor.playback").show(ui, |ui| ui_actions.extend(playback_panel(ui, playback)));
    Panel::left("gor.editor.left").default_size(280.0).size_range(Rangef::new(220.0, 480.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.editor.left.scroll").auto_shrink([false, false]).show(ui, |ui| {
            editor_actions.extend(left_panel(ui, world, snapshot, view, ev, st, &mut ui_actions));
        });
    });
    Panel::right("gor.editor.right").default_size(360.0).size_range(Rangef::new(260.0, 620.0)).show(ui, |ui| {
        ScrollArea::vertical().id_salt("gor.editor.right.scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui_actions.extend(inspector_panel(ui, world, snapshot, view.selection.as_ref(), view3d.frame.as_ref()));
            ui.separator();
            editor_actions.extend(inspector_editor(ui, ev, view.selection.as_ref(), st));
            ui.separator();
            crate::editor::toolbar::tool_options(ui, ev, st);
            ui.separator();
            history_panel(ui, ev);
            ui.separator();
            editor_actions.extend(compare_panel(ui, ev, st));
        });
    });
    CentralPanel::no_frame().show(ui, |ui| {
        centre(ui, world, snapshot, view, view3d, relief, ev, st, &mut ui_actions, &mut editor_actions);
    });
    editor_actions.extend(save_dialog(ui.ctx(), ev, st));

    // Removing the selected object clears the selection (the host applies the
    // command; the selection must not keep pointing at a deleted ID).
    for a in &editor_actions {
        if let EditorAction::Command(EditCommand::RemoveEntity { entity_id, .. }) = a
            && matches!(&view.selection, Some(Selection::Entity(id)) if id == entity_id)
        {
            ui_actions.push(UiAction::Select(None));
        }
    }
    if !ui_actions.is_empty() || !editor_actions.is_empty() {
        ui.ctx().request_repaint();
    }
    (ui_actions, editor_actions)
}

fn top_bar(ui: &mut Ui, world: &World, ev: &EditorView, view: &ViewState) -> Vec<UiAction> {
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.heading(world.title.as_str());
        ui.label(RichText::new(ev.revision_name()).color(theme::ACCENT).strong());
        ui.separator();
        for mode in ViewMode::ALL {
            let r = ui.add(Button::selectable(view.mode == mode, mode.label()));
            if r.clicked() && view.mode != mode {
                actions.push(UiAction::SetView(mode));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Atlas").on_hover_text("Open the regional atlas.").clicked() {
                actions.push(UiAction::OpenAtlas);
            }
        });
    });
    actions
}

fn status_bar(ui: &mut Ui, ev: &EditorView, st: &EditorState) {
    ui.horizontal_wrapped(|ui| {
        let text = RichText::new(ev.status_text());
        ui.label(if ev.dirty { text.color(theme::WARN) } else { text });
        ui.separator();
        ui.label(RichText::new(UNITS_TEXT).color(theme::TEXT_WEAK));
        ui.separator();
        ui.label(RichText::new(format!("Tool: {}", st.tool.label())).color(theme::TEXT_WEAK));
    });
}

fn left_panel(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    view: &mut ViewState,
    ev: &EditorView,
    st: &mut EditorState,
    ui_actions: &mut Vec<UiAction>,
) -> Vec<EditorAction> {
    let mut out = layers_panel(ui, view, ev, st);
    ui.add_space(4.0);
    if ui.button("Fit whole road").on_hover_text("Show the whole exercise in the 2D map.").clicked() {
        fit_world(view, world);
    }
    jump_row(ui, world, view);
    ui.separator();
    out.extend(revisions_panel(ui, ev, st));
    ui.separator();
    ui.heading("Objects");
    ui_actions.extend(object_list(ui, world, snapshot, view));
    out
}

/// "Jump to km": centre the 2D map on a chainage of the first route. View only.
fn jump_row(ui: &mut Ui, world: &World, view: &mut ViewState) {
    let Some(route) = world.routes.values().next() else { return };
    let parsed = parse_jump_km(&view.jump_km_text);
    ui.horizontal(|ui| {
        let label = ui.label("Jump to km");
        let edit = ui
            .add(TextEdit::singleline(&mut view.jump_km_text).hint_text("e.g. 41.5").desired_width(70.0))
            .labelled_by(label.id)
            .accessible_name(JUMP_LABEL);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let go = ui.add_enabled(parsed.is_ok(), Button::new("Go"));
        if let Ok(um) = &parsed
            && (go.clicked() || enter)
        {
            view.jump_to_chainage(route, *um);
        }
    });
    if let Err(message) = &parsed
        && !view.jump_km_text.trim().is_empty()
    {
        ui.label(RichText::new(message.as_str()).small().color(theme::WARN));
    }
}

/// The 2D map with its overlay.
#[allow(clippy::too_many_arguments)]
fn map(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    view: &mut ViewState,
    relief: &mut ReliefCache,
    ev: &EditorView,
    st: &mut EditorState,
    ui_actions: &mut Vec<UiAction>,
    editor_actions: &mut Vec<EditorAction>,
) {
    let centre_before = view.camera.centre_m;
    let mut actions = canvas_2d(ui, world, snapshot, view, relief);
    if !st.tool.selects_on_click() {
        // A click with a placing tool is the tool's, not a pick.
        actions.retain(|a| !matches!(a, UiAction::Select(_)));
    }
    ui_actions.extend(actions);
    if let Some(rect) = view.canvas_rect {
        editor_actions.extend(editor_canvas_overlay(ui, rect, view, ev, st));
    }
    if st.tool == EditorTool::Move && st.drag.is_some() {
        // Dragging an object must not pan the map under it.
        view.camera.centre_m = centre_before;
    }
}

#[allow(clippy::too_many_arguments)]
fn centre(
    ui: &mut Ui,
    world: &World,
    snapshot: &WorldSnapshot,
    view: &mut ViewState,
    view3d: &View3dPanelState,
    relief: &mut ReliefCache,
    ev: &EditorView,
    st: &mut EditorState,
    ui_actions: &mut Vec<UiAction>,
    editor_actions: &mut Vec<EditorAction>,
) {
    let mode = view.mode;
    let digest = mode.shows_3d().then(|| snapshot.digest());
    if !mode.shows_3d() {
        view.view3d_rect = None;
    }
    match mode {
        ViewMode::TwoD => map(ui, world, snapshot, view, relief, ev, st, ui_actions, editor_actions),
        ViewMode::ThreeD => {
            ui_actions.extend(view3d_panel(ui, view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
        }
        ViewMode::Split => {
            let width = ui.available_width();
            Panel::right("gor.editor.split3d")
                .default_size((width * 0.5).max(240.0))
                .size_range(Rangef::new(200.0, (width - 200.0).max(200.0)))
                .show(ui, |ui| {
                    ui_actions.extend(view3d_panel(ui, view3d, snapshot, digest.as_deref().unwrap_or_default(), view));
                });
            CentralPanel::no_frame().show(ui, |ui| map(ui, world, snapshot, view, relief, ev, st, ui_actions, editor_actions));
        }
    }
}
