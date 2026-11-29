//! The layer list: the original map layers plus the editor-only overlays and
//! the list of closed segments.

use super::fields::{emit_validated, errors_beside, range_text};
use super::{EditorAction, EditorState, EditorView};
use crate::theme;
use crate::view::ViewState;
use egui::{Button, RichText, Ui};
use gor_core::ids::SegmentId;
use gor_scenario::EditCommand;

/// Label of the layer that outlines everything that differs from the baseline.
pub const CHANGED_LAYER: &str = "Changed since baseline";

/// The original toggles (they stay exactly as in the plain exercise screen),
/// then "Changed since baseline" and the closed segments with a Reopen button.
pub fn layers_panel(ui: &mut Ui, view: &mut ViewState, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    ui.heading("Layers");
    for (name, flag) in view.layers.entries_mut() {
        ui.checkbox(flag, name);
    }
    crate::map_layers::map_layer_panel(ui, ev.world, view);
    ui.separator();
    ui.label(RichText::new("Editor overlays").small().color(theme::TEXT_WEAK));
    ui.checkbox(&mut st.show_changed, CHANGED_LAYER)
        .on_hover_text("Outline every object, segment and terrain patch that differs from the baseline.");
    closed_segments(ui, ev, st)
}

/// Closed segments of the draft, each with a Reopen button. Reopening is an
/// explicit command, like closing.
fn closed_segments(ui: &mut Ui, ev: &EditorView, st: &mut EditorState) -> Vec<EditorAction> {
    let mut out = Vec::new();
    ui.add_space(4.0);
    ui.label(RichText::new(format!("Closed segments ({})", ev.world.closed_segments.len())).small().color(theme::TEXT_WEAK));
    if ev.world.closed_segments.is_empty() {
        ui.label(RichText::new("The whole road is open.").color(theme::TEXT_WEAK));
    }
    let ids: Vec<SegmentId> = ev.world.closed_segments.iter().cloned().collect();
    for id in ids {
        ui.horizontal_wrapped(|ui| {
            let mut text = id.to_string();
            if let Some((route, index)) = ev.world.route_of_segment(&id) {
                let (a, b) = route.segment_range_um(index);
                text = format!("{id} {}", range_text(a, b));
            }
            ui.label(text);
            if !ev.baseline.is_segment_closed(&id) {
                ui.label(RichText::new("(closed by an edit)").small().color(theme::WARN));
            }
            let reopen = ui.add(Button::new("Reopen")).accessible_name(format!("Reopen {id}"));
            if reopen.clicked() {
                let cmd = EditCommand::ReopenSegment { command_id: (ev.next_command_id)(0), segment_id: id.clone() };
                emit_validated(ev, st, cmd, &mut out);
            }
        });
    }
    // The Close/Reopen tool options show this error themselves.
    if !matches!(st.tool, super::EditorTool::CloseSegment | super::EditorTool::ReopenSegment) {
        errors_beside(ui, st, &["segment_id"]);
    }
    out
}
