//! The editing toolbar and the options of the active tool.

use super::fields::{errors_beside, errors_elsewhere};
use super::state::PendingOpen;
use super::{EditorAction, EditorState, EditorTool, EditorView};
use crate::format;
use crate::theme;
use egui::{Button, ComboBox, RichText, TextEdit, Ui};
use gor_core::entity::EntityKind;
use gor_scenario::Falloff;

/// Text of the marker shown while there are unsaved edits.
pub const DIRTY_MARKER: &str = "Unsaved changes";

/// Accessible names of the toolbar buttons that are not tools.
pub const UNDO_LABEL: &str = "Undo";
pub const REDO_LABEL: &str = "Redo";
pub const SAVE_LABEL: &str = "Save as revision...";
pub const DISCARD_LABEL: &str = "Discard changes";
pub const CONFIRM_DISCARD_LABEL: &str = "Confirm discard";
pub const KEEP_EDITING_LABEL: &str = "Keep editing";

/// The toolbar: tools, Undo, Redo, Save, Discard and the dirty marker.
/// Choosing a tool only changes [`EditorState::tool`]; the other buttons emit
/// actions (Save opens the dialog and emits nothing yet).
pub fn toolbar(ui: &mut Ui, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    let mut actions = Vec::new();
    ui.horizontal_wrapped(|ui| {
        for tool in EditorTool::ALL {
            let r = ui.add(Button::selectable(st.tool == tool, tool.label())).on_hover_text(tool.hint());
            if r.clicked() {
                st.set_tool(tool);
            }
        }
        ui.separator();
        let undo_tip = ev.history.last().map_or("Nothing to undo.".to_string(), |h| format!("Undo: {}", h.summary));
        if ui.add_enabled(ev.can_undo, Button::new(UNDO_LABEL)).on_hover_text(undo_tip).on_disabled_hover_text("Nothing to undo.").clicked() {
            actions.push(EditorAction::Undo);
        }
        let redo_tip = ev.redo_history.first().map_or("Nothing to redo.".to_string(), |h| format!("Redo: {}", h.summary));
        if ui.add_enabled(ev.can_redo, Button::new(REDO_LABEL)).on_hover_text(redo_tip).on_disabled_hover_text("Nothing to redo.").clicked() {
            actions.push(EditorAction::Redo);
        }
        ui.separator();
        if ui
            .add_enabled(ev.dirty, Button::new(SAVE_LABEL))
            .on_hover_text("Review the changes and save them as a new revision.")
            .on_disabled_hover_text("There is nothing new to save.")
            .clicked()
        {
            st.open_save_dialog();
        }
        if st.confirm_discard && ev.dirty {
            ui.label(RichText::new("Throw away every unsaved edit?").color(theme::WARN));
            if ui.button(CONFIRM_DISCARD_LABEL).clicked() {
                st.confirm_discard = false;
                st.errors.clear();
                actions.push(EditorAction::DiscardDraft);
            }
            if ui.button(KEEP_EDITING_LABEL).clicked() {
                st.confirm_discard = false;
            }
        } else {
            st.confirm_discard = false;
            if ui
                .add_enabled(ev.dirty, Button::new(DISCARD_LABEL))
                .on_hover_text("Go back to the revision you opened.")
                .on_disabled_hover_text("There are no unsaved changes.")
                .clicked()
            {
                st.confirm_discard = true;
            }
        }
        if ev.dirty {
            ui.label(RichText::new(DIRTY_MARKER).strong().color(theme::WARN));
        }
    });
    actions
}

/// Fields some widget of the editor shows an error beside. Any other error is
/// listed under the tool options so that no error is ever invisible.
const OWNED_FIELDS: &[&str] = &[
    "entity_id", "id", "shape", "pos", "yaw_mdeg", "status", "radius_mm", "delta_mm", "center", "changes", "segment_id", "label",
];

/// The options of the active tool (kind, size, brush, hints) with the errors
/// of the last attempt beside the fields they name.
pub fn tool_options(ui: &mut Ui, ev: &EditorView, st: &mut EditorState) {
    ui.heading("Tool options");
    ui.label(RichText::new(st.tool.hint()).color(theme::TEXT_WEAK));
    match st.tool {
        EditorTool::AddObject => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Kind");
                let mut kind = st.add_kind;
                ComboBox::from_id_salt("gor.editor.add_kind")
                    .selected_text(kind.label())
                    .show_ui(ui, |ui| {
                        for k in EntityKind::ALL {
                            ui.selectable_value(&mut kind, k, k.label());
                        }
                    })
                    .response
                    .accessible_name("Object kind");
                if kind != st.add_kind {
                    st.add_kind = kind;
                    st.errors.clear();
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Height (m)");
                ui.add(TextEdit::singleline(&mut st.add_height_text).hint_text("default").desired_width(70.0))
                    .accessible_name("Object height (m)");
                errors_beside(ui, st, &["shape"]);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Position");
                let text = match st.last_point {
                    Some(p) => format!("x {} m, y {} m", format::mm_as_m3(p.x_mm), format::mm_as_m3(p.y_mm)),
                    None => "click the map".to_string(),
                };
                ui.label(RichText::new(text).monospace());
                errors_beside(ui, st, &["pos"]);
            });
            ui.label(RichText::new(format!("Next ID: {}", (ev.next_entity_id)(st.add_kind))).small().color(theme::TEXT_WEAK));
        }
        EditorTool::Move | EditorTool::SetStatus | EditorTool::Delete => {
            ui.horizontal_wrapped(|ui| {
                match st.tool {
                    EditorTool::Move => ui.label("Position"),
                    EditorTool::Delete => ui.label("Object"),
                    _ => ui.label("Status"),
                };
                errors_beside(ui, st, &["pos", "entity_id"]);
            });
        }
        EditorTool::CloseSegment | EditorTool::ReopenSegment => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Segment");
                let text = match &st.selected_segment {
                    Some(id) => match ev.world.route_of_segment(id) {
                        Some((route, index)) => {
                            let (a, b) = route.segment_range_um(index);
                            format!("{id} ({}\u{2013}{} km, {})", gor_core::units::um_as_km(a), gor_core::units::um_as_km(b), if ev.world.is_segment_closed(id) { "closed" } else { "open" })
                        }
                        None => id.to_string(),
                    },
                    None => "click the road".to_string(),
                };
                ui.label(RichText::new(text).monospace());
                errors_beside(ui, st, &["segment_id"]);
            });
        }
        EditorTool::RaiseTerrain | EditorTool::LowerTerrain => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Radius (m)");
                ui.add(TextEdit::singleline(&mut st.brush_radius_text).desired_width(60.0)).accessible_name("Brush radius (m)");
                errors_beside(ui, st, &["radius_mm"]);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Strength (m)");
                ui.add(TextEdit::singleline(&mut st.brush_delta_text).desired_width(60.0)).accessible_name("Brush strength (m)");
                errors_beside(ui, st, &["delta_mm"]);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Falloff");
                let mut falloff = st.brush_falloff;
                ComboBox::from_id_salt("gor.editor.falloff")
                    .selected_text(falloff.label())
                    .show_ui(ui, |ui| {
                        for f in [Falloff::Flat, Falloff::Linear, Falloff::Smooth] {
                            ui.selectable_value(&mut falloff, f, f.label());
                        }
                    })
                    .response
                    .accessible_name("Brush falloff");
                st.brush_falloff = falloff;
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Centre");
                let text = match st.last_point {
                    Some(p) => format!("x {} m, y {} m", format::mm_as_m3(p.x_mm), format::mm_as_m3(p.y_mm)),
                    None => "point at the map".to_string(),
                };
                ui.label(RichText::new(text).monospace());
                errors_beside(ui, st, &["center", "changes"]);
            });
        }
        EditorTool::Select => {}
    }
    errors_elsewhere(ui, st, OWNED_FIELDS);
}

/// Confirmation row shown by the revisions panel when opening another
/// revision would lose unsaved edits. Returns the action when confirmed.
pub fn pending_open_row(ui: &mut Ui, st: &mut EditorState) -> Option<EditorAction> {
    let pending = st.pending_open.clone()?;
    let mut out = None;
    let target = match &pending {
        PendingOpen::Baseline => "the baseline".to_string(),
        PendingOpen::Revision(id) => format!("revision {id}"),
    };
    ui.label(RichText::new(format!("Unsaved changes will be lost if you open {target}.")).color(theme::WARN));
    ui.horizontal_wrapped(|ui| {
        if ui.button("Open anyway").clicked() {
            out = Some(match &pending {
                PendingOpen::Baseline => EditorAction::OpenBaseline,
                PendingOpen::Revision(id) => EditorAction::OpenRevision(id.clone()),
            });
        }
        if ui.button("Cancel opening").clicked() {
            st.pending_open = None;
        }
    });
    if out.is_some() {
        st.pending_open = None;
    }
    out
}
