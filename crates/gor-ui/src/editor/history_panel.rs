//! The undo history: one line per applied command, a marker for the current
//! position and the undone commands below it, greyed.

use super::EditorView;
use crate::theme;
use egui::{RichText, Ui};

/// The marker line between applied and undone commands.
pub const CURRENT_MARKER: &str = "-- current state --";

/// Draw the history. It only displays; Undo and Redo live in the toolbar.
pub fn history_panel(ui: &mut Ui, ev: &EditorView) {
    super::glyphs::install(ui.ctx());
    ui.heading("History");
    if ev.history.is_empty() && ev.redo_history.is_empty() {
        ui.label(RichText::new("No edits yet.").color(theme::TEXT_WEAK));
        return;
    }
    for h in ev.history {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}.", h.step + 1)).small().color(theme::TEXT_WEAK));
            ui.label(h.summary.as_str());
        });
    }
    ui.label(RichText::new(CURRENT_MARKER).small().strong().color(theme::ACCENT));
    for h in ev.redo_history {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}.", h.step + 1)).small().color(theme::TEXT_WEAK));
            ui.label(RichText::new(h.summary.as_str()).color(theme::TEXT_WEAK).italics());
        });
    }
    if !ev.redo_history.is_empty() {
        ui.label(RichText::new("Greyed entries were undone; Redo brings them back.").small().color(theme::TEXT_WEAK));
    }
}
